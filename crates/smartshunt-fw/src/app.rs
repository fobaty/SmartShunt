//! Application flow for the ESP32-C6 firmware: boot restoration, the 1 Hz
//! active loop, SLEEP timer polling, session/capacity/alerts persistence and
//! deep-sleep entry (`docs/architecture.md` 3.3, `docs/power-modes.md`).
//!
//! BLE is intentionally not wired here yet; the alert-window and connection
//! policy hooks are kept in clearly named places so the BLE service can be
//! attached without changing the lower layers.

use esp_hal::peripherals::Peripherals;
use esp_println::println;
use smartshunt_core::alerts::{
    dark_current_tripped, AlertEngine, AlertInput, CrankEvent, CLEAR_DEBOUNCE_S,
};
use smartshunt_core::bq34z100::Bq34z100;
use smartshunt_core::capacity::CapacityEstimator;
use smartshunt_core::config::Config;
use smartshunt_core::gauge::{validate_raw, CurrentFilter, GaugeHealth, GaugeSample};
use smartshunt_core::power::{Baseline, CrankDetector, PowerController, PowerInput};
use smartshunt_core::protocol::{AlertFlags, BootReason, Mode};
use smartshunt_core::session::{
    reconcile_sleep_delta, SessionAccumulator, SessionFlags, SessionLog, SessionRecord,
};
use smartshunt_core::storage::DeviceState;
use smartshunt_core::time::Clock;

use crate::board::{block_on, Board, EspI2c};
use crate::flash::ConfigLoad;

const BASELINE_PERSIST_INTERVAL_S: u32 = 15 * 60;
const CAPACITY_DECAY_PERIOD_S: u32 = 7 * 24 * 60 * 60;
const CAPACITY_MIN_DELTA_SOC_PCT: u8 = 30;
const CAPACITY_MIN_TEMP_C: i8 = 0;
const CAPACITY_MAX_TEMP_C: i8 = 45;
const FULL_CHARGE_STAMP_MIN_INTERVAL_S: u32 = 3600;
/// How long a persistent FAULT stays awake before the safe sleep schedule
/// takes over (there is no BLE alert window to keep it awake for yet).
const FAULT_SLEEP_HOLD_MS: u64 = 5_000;
const MAX_BALANCE_SESSIONS: usize = 3;
const WEAK_CRANK_WINDOW: usize = 5;

pub fn run(peripherals: Peripherals) -> ! {
    let (mut board, i2c) = Board::init(peripherals);
    let mut gauge = Bq34z100::new(i2c);
    let boot = board.boot;

    println!(
        "smartshunt boot reason={} reset={:#04x}",
        boot.reason.as_u8(),
        boot.reset_reason
    );

    let config_load = match board.storage.load_config() {
        Ok(load) => load,
        Err(_) => {
            println!("flash: config read failed, using defaults");
            failed_config_load()
        }
    };
    if config_load.config_error {
        println!("config: both slots invalid, using defaults");
    }
    let mut cfg = config_load.config;
    let mut config_error = config_load.config_error;
    if cfg.validate().is_err() {
        println!("config: validation failed, using defaults");
        cfg = Config::default();
        config_error = true;
    }

    let mut state = match board.storage.load_state() {
        Ok(state) => state,
        Err(_) => {
            println!("flash: state read failed, using defaults");
            DeviceState::default()
        }
    };

    let mut clock = Clock::restore(state.unix_offset_s, state.time_valid);
    let mut dirty_state = false;
    if board.power_on_reset() {
        // The RTC counter restarted with power-on, so every persisted value
        // anchored to RTC uptime is no longer comparable; without a backup
        // battery the Unix offset is equally unusable.
        let rtc_state_present = state.time_valid
            || state.unix_offset_s != 0
            || state.dark_start_rtc_s != 0
            || state.baseline_rtc_s != 0
            || state.last_alert_rtc_s != 0
            || state.sleep_start_rtc_s != 0
            || state.sleep_remaining_mah != 0;
        if rtc_state_present {
            clock.reset();
            state.time_valid = false;
            state.unix_offset_s = 0;
            state.dark_start_rtc_s = 0;
            state.baseline_rtc_s = 0;
            state.last_alert_rtc_s = 0;
            state.sleep_start_rtc_s = 0;
            state.sleep_remaining_mah = 0;
            if !state.session_open {
                state.open_session_id = 0;
            }
            dirty_state = true;
        }
    }

    let mut sessions = match board.storage.load_sessions(cfg.sessions.retention) {
        Ok(log) => log,
        Err(_) => {
            println!("flash: session log read failed, starting empty");
            SessionLog::new(cfg.sessions.retention)
        }
    };
    if sessions.retention() != cfg.sessions.retention {
        sessions.set_retention(cfg.sessions.retention);
        if board.storage.save_sessions(&sessions).is_err() {
            println!("flash: session retention save failed");
        }
    }

    let capacity = if state.capacity_ema_valid || state.capacity_sample_count > 0 {
        CapacityEstimator::restore(
            cfg.battery.design_capacity_mah,
            state.capacity_est_mah,
            state.capacity_confidence_pct,
            state.capacity_sample_count,
            state.capacity_last_sample_unix,
            state.capacity_ema_valid,
        )
    } else {
        CapacityEstimator::new(cfg.battery.design_capacity_mah)
    };
    let mut alerts = AlertEngine::new();
    alerts.restore(AlertFlags::from_bits(state.last_alert_flags));

    let mut app = App {
        cfg,
        config_error,
        clock,
        alerts,
        capacity,
        sessions,
        state,
        health: GaugeHealth::new(),
        filter: CurrentFilter::new(),
        crank: CrankDetector::new(),
        session: None,
        baseline: Baseline::new(state.baseline_ma, state.baseline_mv),
        last_valid: None,
        boot_reason: boot.reason,
        // Provisioning status is verified against BQ Data Flash in M1.
        gauge_unconfigured: false,
        charge_window: None,
        discharge_window: None,
        charging_prev: false,
        full_charge_latched: false,
    };

    if app.recover_stale_session(&mut board) {
        dirty_state = true;
    }
    if dirty_state {
        app.persist_state(&mut board);
    }

    match boot.reason {
        BootReason::Timer => {
            // Fast SLEEP path: read the gauge once and only enter the active
            // loop if the sample indicates vehicle activity.
            let sample = app.handle_sleep_poll(&mut board, &mut gauge);
            app.run_active(&mut board, &mut gauge, Some(sample), true)
        }
        BootReason::IgnitionGpio | BootReason::AuxGpio => {
            app.run_active(&mut board, &mut gauge, None, true)
        }
        BootReason::Cold | BootReason::Watchdog | BootReason::Brownout | BootReason::BleOrDfu => {
            app.run_active(&mut board, &mut gauge, None, false)
        }
    }
}

fn failed_config_load() -> ConfigLoad {
    ConfigLoad {
        config: Config::default(),
        seq: 0,
        from_default: true,
        config_error: true,
        a_valid: false,
        b_valid: false,
    }
}

#[derive(Debug, Clone, Copy)]
struct ChargeWindow {
    soc_start: u8,
    charged_start_mah: u32,
    started_ms: u64,
    last_ms: u64,
    saturated_ms: u64,
    temp_ok: bool,
    implausible: bool,
}

#[derive(Debug, Clone, Copy)]
struct DischargeWindow {
    soc_high: u8,
    discharged_start_mah: u32,
    started_ms: u64,
    last_ms: u64,
    saturated_ms: u64,
    temp_ok: bool,
    implausible: bool,
}

#[derive(Debug, Clone, Copy)]
enum SampleFailure {
    Bus,
    Invalid,
}

struct App {
    cfg: Config,
    config_error: bool,
    clock: Clock,
    alerts: AlertEngine,
    capacity: CapacityEstimator,
    sessions: SessionLog,
    state: DeviceState,
    health: GaugeHealth,
    filter: CurrentFilter,
    crank: CrankDetector,
    session: Option<SessionAccumulator>,
    baseline: Baseline,
    last_valid: Option<GaugeSample>,
    boot_reason: BootReason,
    gauge_unconfigured: bool,
    charge_window: Option<ChargeWindow>,
    discharge_window: Option<DischargeWindow>,
    charging_prev: bool,
    full_charge_latched: bool,
}

impl App {
    fn recover_stale_session(&mut self, board: &mut Board) -> bool {
        if !self.state.session_open {
            return false;
        }
        let id = self.state.open_session_id;
        let mut closed = None;
        for index in 0..self.sessions.len() {
            if let Some(record) = self.sessions.get(index) {
                if record.session_id == id {
                    let accumulator = SessionAccumulator::resume(*record, 0);
                    closed = Some((index, accumulator.close_interrupted()));
                    break;
                }
            }
        }
        if let Some((index, record)) = closed {
            if let Some(slot) = self.sessions.get_mut(index) {
                *slot = record;
            }
            println!("session: interrupted snapshot {} closed", id);
            self.persist_sessions(board);
        }
        self.session = None;
        self.state.session_open = false;
        self.state.open_session_id = 0;
        self.state.sleep_start_rtc_s = 0;
        self.state.sleep_remaining_mah = 0;
        true
    }

    fn sync_session_record(&mut self, record: SessionRecord) {
        for index in 0..self.sessions.len() {
            let matches = self
                .sessions
                .get(index)
                .map(|stored| stored.session_id == record.session_id)
                .unwrap_or(false);
            if matches {
                if let Some(slot) = self.sessions.get_mut(index) {
                    *slot = record;
                }
                return;
            }
        }
        self.sessions.push(record);
    }

    fn persist_sessions(&mut self, board: &mut Board) {
        if board.storage.save_sessions(&self.sessions).is_err() {
            println!("flash: session save failed");
        }
    }

    fn persist_state(&mut self, board: &mut Board) {
        self.state.time_valid = self.clock.is_valid();
        self.state.unix_offset_s = self.clock.offset();
        if let Some(session) = &self.session {
            self.state.session_open = true;
            self.state.open_session_id = session.record().session_id;
        } else {
            self.state.session_open = false;
        }
        self.state.baseline_ma = self.baseline.current_ma;
        self.state.baseline_mv = self.baseline.voltage_mv;
        self.state.last_alert_flags = self.alerts.flags().bits();
        self.state.capacity_est_mah = self.capacity.est_mah();
        self.state.capacity_confidence_pct = self.capacity.confidence_pct();
        self.state.capacity_ema_valid = self.capacity.ema_valid();
        self.state.capacity_sample_count = self.capacity.sample_count();
        self.state.capacity_last_sample_unix = self.capacity.last_sample_unix();
        self.state.last_wake_reason = self.boot_reason.as_u8();
        if board.storage.save_state(&self.state).is_err() {
            println!("flash: state save failed");
        }
    }

    fn session_stats(&self) -> (bool, u8, u8) {
        let closed_len = self
            .sessions
            .len()
            .saturating_sub(usize::from(self.session.is_some()));

        let mut weak_cranks = 0u8;
        for index in (0..closed_len).rev().take(WEAK_CRANK_WINDOW) {
            if let Some(record) = self.sessions.get(index) {
                if record.flags.contains(SessionFlags::WEAK_CRANK) {
                    weak_cranks = weak_cranks.saturating_add(1);
                }
            }
        }

        let mut charged = 0u64;
        let mut discharged = 0u64;
        let mut end_soc_sum = 0u32;
        let mut count = 0u32;
        for index in (0..closed_len).rev().take(MAX_BALANCE_SESSIONS) {
            if let Some(record) = self.sessions.get(index) {
                charged = charged.saturating_add(record.charged_mah as u64);
                discharged = discharged.saturating_add(record.discharged_mah as u64);
                end_soc_sum = end_soc_sum.saturating_add(record.soc_end as u32);
                count += 1;
            }
        }
        let avg_end_soc_pct = end_soc_sum.checked_div(count).unwrap_or(0) as u8;
        let design = self.cfg.battery.design_capacity_mah as u64;
        let imbalance = count > 0 && charged.saturating_add(design * 5 / 100) < discharged;
        // AlertInput only consumes this boolean for CHARGE_RECOMMENDED, so the
        // low average end-of-session SOC reason is folded in here as well.
        let net_balance_negative = imbalance || (count > 0 && avg_end_soc_pct < 60);
        (net_balance_negative, avg_end_soc_pct, weak_cranks)
    }

    #[allow(clippy::too_many_arguments)]
    fn alert_input(
        &self,
        sample: Option<GaugeSample>,
        mode: Mode,
        charging: bool,
        sensor_fault: bool,
        dark_current_sustained: bool,
        crank_event: CrankEvent,
        now_unix: Option<u32>,
    ) -> AlertInput {
        let mut input = match sample {
            Some(sample) => AlertInput {
                voltage_mv: sample.voltage_mv,
                soc_pct: sample.soc_pct,
                temp_c: sample.temperature_c,
                ..AlertInput::default()
            },
            None => AlertInput::default(),
        };
        let (net_balance_negative, avg_end_soc_pct, weak_cranks_in_last5) = self.session_stats();
        input.mode = mode;
        input.charging = charging;
        input.sensor_fault = sensor_fault;
        input.config_error = self.config_error;
        input.gauge_unconfigured = self.gauge_unconfigured;
        input.time_valid = self.clock.is_valid() && now_unix.is_some();
        input.now_unix = now_unix.unwrap_or(0);
        input.last_full_charge_unix = self.state.last_full_charge_unix;
        input.capacity_est_mah = self.capacity.est_mah();
        input.capacity_confidence_pct = self.capacity.confidence_pct();
        input.design_capacity_mah = self.cfg.battery.design_capacity_mah;
        input.net_balance_negative = net_balance_negative;
        input.avg_end_soc_pct = avg_end_soc_pct;
        input.weak_cranks_in_last5 = weak_cranks_in_last5;
        input.dark_current_sustained = dark_current_sustained;
        input.crank_event = crank_event;
        input
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_alerts(
        &mut self,
        sample: Option<GaugeSample>,
        mode: Mode,
        charging: bool,
        sensor_fault: bool,
        dark_current_sustained: bool,
        crank_event: CrankEvent,
        board: &Board,
        sleep_single_sample: bool,
    ) -> (AlertFlags, AlertFlags) {
        let rtc_s = board.rtc_seconds();
        let now_unix = self.clock.now_unix(rtc_s);
        let input = self.alert_input(
            sample,
            mode,
            charging,
            sensor_fault,
            dark_current_sustained,
            crank_event,
            now_unix,
        );
        let previous = self.alerts.flags();
        let flags = if sleep_single_sample {
            // The 60 s clear debounce cannot span a deep-sleep reset. Running
            // the same evaluation 60 s ahead clears a condition that is
            // already clear on this single wake sample.
            let _ = self.alerts.evaluate(&input, &self.cfg, rtc_s as u64);
            self.alerts
                .evaluate(&input, &self.cfg, rtc_s as u64 + CLEAR_DEBOUNCE_S)
        } else {
            self.alerts.evaluate(&input, &self.cfg, rtc_s as u64)
        };
        (previous, flags)
    }

    fn alert_window_due(&self, rtc_s: u32, previous: AlertFlags, flags: AlertFlags) -> bool {
        let newly = flags.newly_set(previous);
        if !newly.has_critical() {
            return false;
        }
        self.state.last_alert_rtc_s == 0
            || rtc_s.saturating_sub(self.state.last_alert_rtc_s)
                >= self.cfg.thresholds.alert_repeat_s
    }

    /// Records an alert-set change and requests an alert window from SLEEP.
    /// Returns true when persistent state should be written.
    fn process_alert_flags(
        &mut self,
        previous: AlertFlags,
        flags: AlertFlags,
        rtc_s: u32,
        sleep_context: bool,
    ) -> bool {
        if flags == previous {
            return false;
        }
        let newly = flags.newly_set(previous);
        if !newly.is_empty() {
            println!(
                "alerts: new={:#06x} flags={:#06x}",
                newly.bits(),
                flags.bits()
            );
        }
        if sleep_context && self.alert_window_due(rtc_s, previous, flags) {
            self.state.last_alert_rtc_s = rtc_s.max(1);
            // TODO(BLE): advertise with the alert flag for alert_advertise_s
            // once the BLE service exists; the rate limit is already tracked.
            println!("alerts: alert window requested");
        }
        true
    }

    fn decide_charging(&self, mode: Mode, sample: GaugeSample, filtered_current_ma: i32) -> bool {
        matches!(mode, Mode::Charging)
            || sample.is_charging_flag()
            || filtered_current_ma >= self.cfg.thresholds.chg_on_ma as i32
    }

    fn sleep_poll_interval(&self, sample: Option<GaugeSample>) -> u32 {
        let normal = (self.cfg.thresholds.sleep_poll_s as u32).max(1);
        let Some(sample) = sample else {
            return normal;
        };
        let not_charging = sample.avg_current_ma < self.cfg.thresholds.chg_on_ma as i32;
        if sample.voltage_mv < self.cfg.alerts.deep_discharge_mv && not_charging {
            normal.max((self.cfg.power.deep_discharge_sleep_poll_s as u32).max(1))
        } else {
            normal
        }
    }

    /// Fast timer wake path in SLEEP. Returns the valid sample only when the
    /// baseline comparison requests vehicle activity; otherwise persists any
    /// dirty state and goes back to deep sleep.
    fn handle_sleep_poll(
        &mut self,
        board: &mut Board,
        gauge: &mut Bq34z100<EspI2c>,
    ) -> GaugeSample {
        let rtc_s = board.rtc_seconds();
        let mut dirty_state = self.decay_capacity(self.clock.now_unix(rtc_s));

        match read_valid_sample(gauge, self.cfg.shunt.current_invert, board) {
            Ok(sample) => {
                self.health.on_success();
                self.last_valid = Some(sample);
                if self.state.baseline_mv == 0 {
                    self.baseline = Baseline::new(sample.avg_current_ma, sample.voltage_mv);
                    dirty_state = true;
                }

                let latched = self.state.dark_start_rtc_s != 0;
                let tripped = dark_current_tripped(sample.avg_current_ma, &self.cfg, latched);
                if tripped {
                    if self.state.dark_start_rtc_s == 0 {
                        self.state.dark_start_rtc_s = rtc_s.max(1);
                        dirty_state = true;
                    }
                } else if self.state.dark_start_rtc_s != 0 {
                    self.state.dark_start_rtc_s = 0;
                    dirty_state = true;
                }
                let sustained = self.state.dark_start_rtc_s != 0
                    && rtc_s.saturating_sub(self.state.dark_start_rtc_s)
                        >= self.cfg.alerts.dark_current_duration_s;

                let (previous, flags) = self.evaluate_alerts(
                    Some(sample),
                    Mode::Sleep,
                    false,
                    false,
                    sustained,
                    CrankEvent::None,
                    board,
                    true,
                );
                if self.process_alert_flags(previous, flags, rtc_s, true) {
                    dirty_state = true;
                }

                let decision = self.baseline.wake_decision(
                    sample.avg_current_ma,
                    sample.voltage_mv,
                    &self.cfg,
                );
                if decision.wake {
                    if dirty_state {
                        self.persist_state(board);
                    }
                    println!("sleep poll: activity detected, waking");
                    return sample;
                }

                self.baseline
                    .adapt(sample.avg_current_ma, sample.voltage_mv);
                if rtc_s.saturating_sub(self.state.baseline_rtc_s) >= BASELINE_PERSIST_INTERVAL_S {
                    self.state.baseline_rtc_s = rtc_s.max(1);
                    dirty_state = true;
                }
                if dirty_state {
                    self.persist_state(board);
                }
                let poll_s = self.sleep_poll_interval(Some(sample));
                board.sleep_deep(poll_s, self.cfg.power.power_gated)
            }
            Err(_) => {
                self.health.on_error();
                println!("sleep poll: gauge read failed");
                let (previous, flags) = self.evaluate_alerts(
                    self.last_valid,
                    Mode::Fault,
                    false,
                    true,
                    false,
                    CrankEvent::None,
                    board,
                    true,
                );
                if self.process_alert_flags(previous, flags, rtc_s, true) {
                    dirty_state = true;
                }
                if dirty_state {
                    self.persist_state(board);
                }
                let poll_s = self.sleep_poll_interval(None);
                board.sleep_deep(poll_s, self.cfg.power.power_gated)
            }
        }
    }

    fn decay_capacity(&mut self, now_unix: Option<u32>) -> bool {
        let Some(now_unix) = now_unix else {
            return false;
        };
        if self.state.capacity_decay_unix == 0 {
            self.state.capacity_decay_unix = now_unix;
            return true;
        }
        let elapsed = now_unix.saturating_sub(self.state.capacity_decay_unix);
        let weeks = elapsed / CAPACITY_DECAY_PERIOD_S;
        if weeks == 0 {
            return false;
        }
        self.capacity.decay_weeks(weeks);
        self.state.capacity_decay_unix = self
            .state
            .capacity_decay_unix
            .saturating_add(weeks.saturating_mul(CAPACITY_DECAY_PERIOD_S));
        true
    }

    fn update_full_charge(&mut self, sample: GaugeSample, now_unix: Option<u32>) -> bool {
        let threshold = self.cfg.alerts.full_charge_soc_pct;
        let at_full = sample.is_full_charge() || sample.soc_pct >= threshold;
        let below = !sample.is_full_charge() && sample.soc_pct.saturating_add(5) < threshold;
        if below {
            self.full_charge_latched = false;
        }
        if at_full && !self.full_charge_latched {
            let Some(unix) = now_unix else {
                return false;
            };
            let due = self.state.last_full_charge_unix == 0
                || unix.saturating_sub(self.state.last_full_charge_unix)
                    >= FULL_CHARGE_STAMP_MIN_INTERVAL_S;
            self.full_charge_latched = true;
            if due {
                self.state.last_full_charge_unix = unix;
                return true;
            }
        }
        false
    }

    /// Runs capacity sampling only for qualified spans. Returns true when the
    /// estimator or its decay anchor changed and state should be persisted.
    #[allow(clippy::too_many_arguments)]
    fn update_capacity(
        &mut self,
        sample: GaugeSample,
        mode: Mode,
        charging: bool,
        now_ms: u64,
        now_unix: Option<u32>,
        crank_active: bool,
    ) -> bool {
        let (charged_now, discharged_now) = match &self.session {
            Some(session) => (session.charged_mah(), session.discharged_mah()),
            None => (0, 0),
        };
        let saturated_now = sample.current_clamped || crank_active;
        let temp_ok_sample =
            (CAPACITY_MIN_TEMP_C..=CAPACITY_MAX_TEMP_C).contains(&sample.temperature_c);
        let data_ok = !self.health.is_faulty() && !self.config_error && mode != Mode::Fault;
        let mut changed = false;

        // Charge window: track from charge start until a full-charge event.
        if charging && !self.charging_prev {
            self.charge_window = Some(ChargeWindow {
                soc_start: sample.soc_pct,
                charged_start_mah: charged_now,
                started_ms: now_ms,
                last_ms: now_ms,
                saturated_ms: 0,
                temp_ok: temp_ok_sample,
                implausible: !data_ok,
            });
        } else if let Some(window) = &mut self.charge_window {
            let dt = now_ms.saturating_sub(window.last_ms);
            if saturated_now {
                window.saturated_ms = window.saturated_ms.saturating_add(dt);
            }
            window.last_ms = now_ms;
            window.temp_ok &= temp_ok_sample;
            if !data_ok {
                window.implausible = true;
            }
        }
        if !charging {
            self.charge_window = None;
        }
        let full_charge = sample.is_full_charge() || sample.soc_pct >= 100;
        if charging && full_charge {
            if let Some(window) = self.charge_window.take() {
                let elapsed = now_ms.saturating_sub(window.started_ms).max(1);
                let gate = window.temp_ok
                    && !window.implausible
                    && data_ok
                    && window.saturated_ms.saturating_mul(5) <= elapsed;
                let q_in = charged_now.saturating_sub(window.charged_start_mah);
                if gate
                    && q_in > 0
                    && 100u8.saturating_sub(window.soc_start) >= CAPACITY_MIN_DELTA_SOC_PCT
                    && self
                        .capacity
                        .on_charge_sample(window.soc_start, q_in)
                        .is_ok()
                {
                    if let Some(unix) = now_unix {
                        self.capacity.set_last_sample_unix(unix);
                        self.state.capacity_decay_unix = unix;
                    }
                    println!("capacity: charge sample accepted");
                    changed = true;
                }
            }
        }

        // Discharge window: track a stable discharge span between SOC points.
        let discharging = matches!(mode, Mode::Discharging) && !charging;
        if discharging {
            if let Some(window) = &mut self.discharge_window {
                let dt = now_ms.saturating_sub(window.last_ms);
                if saturated_now {
                    window.saturated_ms = window.saturated_ms.saturating_add(dt);
                }
                window.last_ms = now_ms;
                window.temp_ok &= temp_ok_sample;
                if !data_ok {
                    window.implausible = true;
                }
            }
            match self.discharge_window {
                None => {
                    self.discharge_window = Some(DischargeWindow {
                        soc_high: sample.soc_pct,
                        discharged_start_mah: discharged_now,
                        started_ms: now_ms,
                        last_ms: now_ms,
                        saturated_ms: 0,
                        temp_ok: temp_ok_sample,
                        implausible: !data_ok,
                    });
                }
                Some(window) => {
                    if sample.soc_pct > window.soc_high {
                        self.discharge_window = Some(DischargeWindow {
                            soc_high: sample.soc_pct,
                            discharged_start_mah: discharged_now,
                            started_ms: now_ms,
                            last_ms: now_ms,
                            saturated_ms: 0,
                            temp_ok: temp_ok_sample,
                            implausible: !data_ok,
                        });
                    } else if window.soc_high.saturating_sub(sample.soc_pct)
                        >= CAPACITY_MIN_DELTA_SOC_PCT
                    {
                        self.discharge_window = None;
                        let elapsed = now_ms.saturating_sub(window.started_ms).max(1);
                        let gate = window.temp_ok
                            && !window.implausible
                            && data_ok
                            && window.saturated_ms.saturating_mul(5) <= elapsed;
                        let q_out = discharged_now.saturating_sub(window.discharged_start_mah);
                        if gate
                            && q_out > 0
                            && self
                                .capacity
                                .on_discharge_sample(window.soc_high, sample.soc_pct, q_out)
                                .is_ok()
                        {
                            if let Some(unix) = now_unix {
                                self.capacity.set_last_sample_unix(unix);
                                self.state.capacity_decay_unix = unix;
                            }
                            println!("capacity: discharge sample accepted");
                            changed = true;
                        }
                        self.discharge_window = Some(DischargeWindow {
                            soc_high: sample.soc_pct,
                            discharged_start_mah: discharged_now,
                            started_ms: now_ms,
                            last_ms: now_ms,
                            saturated_ms: 0,
                            temp_ok: temp_ok_sample,
                            implausible: !data_ok,
                        });
                    }
                }
            }
        } else {
            self.discharge_window = None;
        }

        self.charging_prev = charging;
        changed
    }

    fn apply_sleep_delta(&mut self, sample: GaugeSample, rtc_s: u32) -> bool {
        if self.state.sleep_start_rtc_s == 0 || self.state.open_session_id == 0 {
            return false;
        }
        let elapsed = rtc_s.saturating_sub(self.state.sleep_start_rtc_s);
        let tail_matches = self
            .sessions
            .last()
            .map(|record| record.session_id == self.state.open_session_id)
            .unwrap_or(false);
        let mut updated = false;
        if tail_matches {
            if let Some(delta) = reconcile_sleep_delta(
                &mut self.sessions,
                self.state.sleep_remaining_mah,
                sample.remaining_capacity_mah,
                elapsed,
            ) {
                println!(
                    "session: sleep delta {} mAh -> session {}",
                    delta.delta_mah, delta.session_id
                );
                updated = true;
            }
        }
        self.state.sleep_start_rtc_s = 0;
        self.state.sleep_remaining_mah = 0;
        updated
    }

    fn reconcile_after_sleep(&mut self, sample: GaugeSample, rtc_s: u32) -> bool {
        self.apply_sleep_delta(sample, rtc_s)
    }

    fn ensure_session(
        &mut self,
        board: &mut Board,
        sample: GaugeSample,
        now_ms: u64,
        rtc_s: u32,
        now_unix: Option<u32>,
    ) {
        if self.session.is_some() {
            return;
        }
        let _ = self.reconcile_after_sleep(sample, rtc_s);
        let id = self.sessions.allocate_id();
        let mut accumulator = SessionAccumulator::start(
            id,
            now_ms,
            now_unix,
            sample.soc_pct,
            sample.voltage_mv,
            sample.temperature_c,
        );
        accumulator.record_mut().fcc_mah = sample.full_charge_capacity_mah;
        accumulator.record_mut().capacity_est_mah = self.capacity.est_mah();
        let record = *accumulator.record();
        self.session = Some(accumulator);
        self.sessions.push(record);
        self.persist_sessions(board);
        self.persist_state(board);
        println!("session: started {}", id);
    }

    fn enter_sleep(&mut self, board: &mut Board, sample: Option<GaugeSample>) -> ! {
        let rtc_s = board.rtc_seconds();
        let now_unix = self.clock.now_unix(rtc_s);
        let mut closed_id = 0u32;
        if let Some(mut session) = self.session.take() {
            let fcc = sample.map(|s| s.full_charge_capacity_mah).unwrap_or(0);
            session.record_mut().fcc_mah = fcc;
            session.record_mut().capacity_est_mah = self.capacity.est_mah();
            let record = session.close(now_unix);
            closed_id = record.session_id;
            self.sync_session_record(record);
            self.persist_sessions(board);
            println!("session: closed {} on sleep", closed_id);
        }

        if let Some(sample) = sample {
            self.baseline = Baseline::new(sample.avg_current_ma, sample.voltage_mv);
            self.state.baseline_rtc_s = rtc_s.max(1);
            if closed_id != 0 {
                self.state.sleep_remaining_mah = sample.remaining_capacity_mah;
                self.state.sleep_start_rtc_s = rtc_s.max(1);
                self.state.open_session_id = closed_id;
            } else {
                // No active session was closed, but a previous sleep delta may
                // still be unresolved (e.g. boot path returned to sleep without
                // opening a new session); settle it before overwriting state.
                if self.apply_sleep_delta(sample, rtc_s) {
                    self.persist_sessions(board);
                }
                self.state.sleep_remaining_mah = 0;
                self.state.sleep_start_rtc_s = 0;
                self.state.open_session_id = 0;
            }
        } else {
            self.state.sleep_remaining_mah = 0;
            self.state.sleep_start_rtc_s = 0;
            self.state.open_session_id = 0;
        }
        self.state.dark_start_rtc_s = 0;
        self.session = None;
        self.charge_window = None;
        self.discharge_window = None;
        self.charging_prev = false;
        self.full_charge_latched = false;
        self.filter.reset();
        self.crank = CrankDetector::new();
        self.persist_state(board);

        let poll_s = self.sleep_poll_interval(sample);
        board.sleep_deep(poll_s, self.cfg.power.power_gated)
    }

    fn run_active(
        &mut self,
        board: &mut Board,
        gauge: &mut Bq34z100<EspI2c>,
        pending: Option<GaugeSample>,
        wake_from_sleep: bool,
    ) -> ! {
        let start_ms = board.rtc_ms();
        let mut controller = PowerController::new(start_ms);
        if wake_from_sleep {
            controller.force_mode(Mode::Wake, start_ms);
        }
        let mut last_mode = controller.mode();
        let mut pending = pending;
        let mut next_tick_ms = start_ms;
        let mut fault_since_ms: Option<u64> = None;

        loop {
            let now_ms = board.rtc_ms();
            let rtc_s = board.rtc_seconds();
            let now_unix = self.clock.now_unix(rtc_s);
            let result = match pending.take() {
                Some(sample) => Ok(sample),
                None => read_valid_sample(gauge, self.cfg.shunt.current_invert, board),
            };

            match result {
                Ok(sample) => {
                    let was_faulty = self.health.is_faulty();
                    self.health.on_success();
                    if was_faulty {
                        println!("gauge: recovered");
                    }
                    self.last_valid = Some(sample);
                    let filtered_current = self.filter.update(sample.avg_current_ma);
                    let ignition = board.ignition_high();
                    let mode = controller.step(
                        PowerInput {
                            now_ms,
                            current_ma: filtered_current,
                            voltage_mv: sample.voltage_mv,
                            ignition,
                            ble_connected: false,
                            sensor_fault: false,
                            config_error: self.config_error,
                        },
                        &self.cfg,
                    );
                    if mode != last_mode {
                        println!("mode: {} -> {}", last_mode.as_u8(), mode.as_u8());
                        last_mode = mode;
                    }
                    let mut dirty_state = self.decay_capacity(now_unix);
                    if self.state.dark_start_rtc_s != 0 {
                        self.state.dark_start_rtc_s = 0;
                        dirty_state = true;
                    }
                    let charging = self.decide_charging(mode, sample, filtered_current);

                    if mode == Mode::Sleep {
                        let (previous, flags) = self.evaluate_alerts(
                            Some(sample),
                            mode,
                            charging,
                            self.health.is_faulty(),
                            false,
                            CrankEvent::None,
                            board,
                            false,
                        );
                        let _ = self.process_alert_flags(previous, flags, rtc_s, false);
                        self.enter_sleep(board, Some(sample));
                    }

                    let session_mode = matches!(
                        mode,
                        Mode::Charging | Mode::Discharging | Mode::Settling | Mode::Wake
                    );
                    if session_mode && self.session.is_none() {
                        self.ensure_session(board, sample, now_ms, rtc_s, now_unix);
                    }

                    let crank_outcome = self.crank.update(
                        now_ms,
                        sample.current_ma,
                        sample.voltage_mv,
                        sample.current_clamped,
                        &self.cfg,
                    );
                    let mut crank_event = CrankEvent::None;
                    if mode != Mode::Fault {
                        if let Some(outcome) = crank_outcome {
                            if let Some(session) = &mut self.session {
                                if outcome.weak {
                                    session.note_weak_crank();
                                } else {
                                    session.note_cranking();
                                }
                            }
                            crank_event = if outcome.weak {
                                CrankEvent::Weak
                            } else {
                                CrankEvent::Good
                            };
                            println!(
                                "crank: duration_ms={} min_mv={} weak={}",
                                outcome.duration_ms, outcome.min_voltage_mv, outcome.weak as u8
                            );
                        }
                        let capacity_est = self.capacity.est_mah();
                        if let Some(session) = &mut self.session {
                            session.sample(
                                now_ms,
                                filtered_current,
                                sample.voltage_mv,
                                sample.soc_pct,
                                sample.temperature_c,
                            );
                            session.record_mut().fcc_mah = sample.full_charge_capacity_mah;
                            session.record_mut().capacity_est_mah = capacity_est;
                        }
                        let crank_active = self.crank.is_active() || crank_outcome.is_some();
                        if self.update_capacity(
                            sample,
                            mode,
                            charging,
                            now_ms,
                            now_unix,
                            crank_active,
                        ) {
                            dirty_state = true;
                        }
                        if self.update_full_charge(sample, now_unix) {
                            dirty_state = true;
                        }
                    } else {
                        if let Some(window) = &mut self.charge_window {
                            window.implausible = true;
                        }
                        if let Some(window) = &mut self.discharge_window {
                            window.implausible = true;
                        }
                    }

                    let (previous, flags) = self.evaluate_alerts(
                        Some(sample),
                        mode,
                        charging,
                        self.health.is_faulty(),
                        false,
                        crank_event,
                        board,
                        false,
                    );
                    if self.process_alert_flags(previous, flags, rtc_s, false) {
                        dirty_state = true;
                    }

                    if mode == Mode::Fault {
                        if fault_since_ms.is_none() {
                            fault_since_ms = Some(now_ms);
                        }
                        if now_ms.saturating_sub(fault_since_ms.unwrap_or(now_ms))
                            >= FAULT_SLEEP_HOLD_MS
                        {
                            self.enter_sleep(board, Some(sample));
                        }
                    } else {
                        fault_since_ms = None;
                    }

                    let snapshot_due = self
                        .session
                        .as_ref()
                        .map(|session| session.needs_snapshot(now_ms))
                        .unwrap_or(false);
                    if snapshot_due {
                        if let Some(session) = self.session.as_mut() {
                            let record = session.snapshot(now_ms);
                            self.sync_session_record(record);
                            self.persist_sessions(board);
                            dirty_state = true;
                        }
                    }
                    if dirty_state {
                        self.persist_state(board);
                    }
                }
                Err(_) => {
                    let was_faulty = self.health.is_faulty();
                    self.health.on_error();
                    if let Some(window) = &mut self.charge_window {
                        window.implausible = true;
                    }
                    if let Some(window) = &mut self.discharge_window {
                        window.implausible = true;
                    }
                    let now_faulty = self.health.is_faulty();
                    let last = self.last_valid;
                    let current = last.map(|s| s.avg_current_ma).unwrap_or(0);
                    let voltage = last.map(|s| s.voltage_mv).unwrap_or(0);
                    let ignition = board.ignition_high();
                    let mode = controller.step(
                        PowerInput {
                            now_ms,
                            current_ma: current,
                            voltage_mv: voltage,
                            ignition,
                            ble_connected: false,
                            sensor_fault: now_faulty,
                            config_error: self.config_error,
                        },
                        &self.cfg,
                    );
                    if mode != last_mode {
                        println!("mode: {} -> {}", last_mode.as_u8(), mode.as_u8());
                        last_mode = mode;
                    }
                    if mode == Mode::Sleep {
                        self.enter_sleep(board, last);
                    }
                    if now_faulty {
                        if !was_faulty {
                            println!("gauge: read errors, entering fault");
                            let (previous, flags) = self.evaluate_alerts(
                                last,
                                mode,
                                false,
                                true,
                                false,
                                CrankEvent::None,
                                board,
                                false,
                            );
                            if self.process_alert_flags(previous, flags, rtc_s, false) {
                                self.persist_state(board);
                            }
                        }
                        if mode == Mode::Fault {
                            if fault_since_ms.is_none() {
                                fault_since_ms = Some(now_ms);
                            }
                            if now_ms.saturating_sub(fault_since_ms.unwrap_or(now_ms))
                                >= FAULT_SLEEP_HOLD_MS
                            {
                                self.enter_sleep(board, last);
                            }
                        }
                    }
                }
            }

            next_tick_ms = next_tick_ms.saturating_add(1000);
            let now_wait = board.rtc_ms();
            if now_wait > next_tick_ms.saturating_add(1000) {
                next_tick_ms = now_wait;
            }
            if next_tick_ms > now_wait {
                board.delay_millis((next_tick_ms - now_wait).min(u32::MAX as u64) as u32);
            }
        }
    }
}

fn read_valid_sample(
    gauge: &mut Bq34z100<EspI2c>,
    invert: bool,
    board: &mut Board,
) -> Result<GaugeSample, SampleFailure> {
    let mut last_failure = SampleFailure::Bus;
    for attempt in 0..3 {
        let outcome = match block_on(gauge.read_raw()) {
            Ok(raw) => validate_raw(&raw, invert).map_err(|_| SampleFailure::Invalid),
            Err(_) => Err(SampleFailure::Bus),
        };
        match outcome {
            Ok(sample) => return Ok(sample),
            Err(failure) => {
                last_failure = failure;
                if attempt < 2 {
                    board.delay_millis(20);
                }
            }
        }
    }
    Err(last_failure)
}
