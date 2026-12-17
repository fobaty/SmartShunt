//! Operating mode state machine, SLEEP wake policy and cranking detection
//! (`docs/power-modes.md`).

use crate::config::Config;
use crate::protocol::Mode;

pub const CRANK_COOLDOWN_MS: u64 = 10_000;
pub const CRANK_MIN_DURATION_MS: u64 = 100;
pub const CRANK_MAX_DURATION_MS: u64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerInput {
    pub now_ms: u64,
    pub current_ma: i32,
    pub voltage_mv: u16,
    pub ignition: bool,
    pub ble_connected: bool,
    pub sensor_fault: bool,
    pub config_error: bool,
}

/// Debounced mode controller. Pure logic: the caller supplies time and
/// samples, and performs the actual sleep/wake actions when the mode changes.
pub struct PowerController {
    mode: Mode,
    mode_since_ms: u64,
    chg_since: Option<u64>,
    dsg_since: Option<u64>,
    quiet_since: Option<u64>,
    hold_since: Option<u64>,
    dsg_end_since: Option<u64>,
}

impl PowerController {
    pub const fn new(now_ms: u64) -> Self {
        Self {
            mode: Mode::Boot,
            mode_since_ms: now_ms,
            chg_since: None,
            dsg_since: None,
            quiet_since: None,
            hold_since: None,
            dsg_end_since: None,
        }
    }

    pub const fn mode(&self) -> Mode {
        self.mode
    }

    pub const fn mode_since_ms(&self) -> u64 {
        self.mode_since_ms
    }

    pub fn force_mode(&mut self, mode: Mode, now_ms: u64) {
        self.mode = mode;
        self.mode_since_ms = now_ms;
        self.clear_timers();
    }

    fn clear_timers(&mut self) {
        self.chg_since = None;
        self.dsg_since = None;
        self.quiet_since = None;
        self.hold_since = None;
        self.dsg_end_since = None;
    }

    fn enter(&mut self, mode: Mode, now_ms: u64) {
        self.mode = mode;
        self.mode_since_ms = now_ms;
        self.clear_timers();
    }

    /// Processes one sample (1 Hz in active modes) and returns the new mode.
    pub fn step(&mut self, input: PowerInput, cfg: &Config) -> Mode {
        let now = input.now_ms;
        let t = &cfg.thresholds;

        if input.sensor_fault || input.config_error {
            if self.mode != Mode::Fault {
                self.enter(Mode::Fault, now);
            }
            return self.mode;
        }
        if self.mode == Mode::Fault {
            self.enter(Mode::Wake, now);
        }

        let current = input.current_ma;
        let chg_on = t.chg_on_ma as i32;
        let dsg_on = t.dsg_on_ma as i32;
        let chg_off = t.chg_off_ma as i32;
        let dsg_off = t.dsg_off_ma as i32;
        let chg_debounce_ms = t.chg_debounce_s as u64 * 1000;
        let dsg_debounce_ms = t.dsg_debounce_s as u64 * 1000;
        let settle_ms = t.settle_s as u64 * 1000;
        let wake_timeout_ms = t.wake_timeout_s as u64 * 1000;
        let sleep_max = t.sleep_max_ma as i32;

        match self.mode {
            Mode::Boot | Mode::Wake => {
                let chg_cond = current >= chg_on
                    || (input.voltage_mv > cfg.battery.charge_voltage_mv
                        && current >= chg_on / 2);
                let chg_ready = debounce(&mut self.chg_since, chg_cond, now, chg_debounce_ms);
                let dsg_ready = debounce(
                    &mut self.dsg_since,
                    current <= -dsg_on,
                    now,
                    dsg_debounce_ms,
                );
                if chg_ready {
                    self.enter(Mode::Charging, now);
                } else if dsg_ready || input.ignition {
                    self.enter(Mode::Discharging, now);
                } else if self.mode == Mode::Wake {
                    if now.saturating_sub(self.mode_since_ms) >= wake_timeout_ms
                        && !input.ble_connected
                    {
                        self.enter(Mode::Sleep, now);
                    }
                } else {
                    let quiet_ready = debounce(
                        &mut self.quiet_since,
                        current.unsigned_abs() < sleep_max as u32,
                        now,
                        settle_ms,
                    );
                    if quiet_ready && !input.ignition && !input.ble_connected {
                        self.enter(Mode::Sleep, now);
                    }
                }
            }
            Mode::Charging => {
                let dsg_ready = debounce(
                    &mut self.dsg_since,
                    current <= -dsg_on,
                    now,
                    dsg_debounce_ms,
                );
                if dsg_ready {
                    self.enter(Mode::Discharging, now);
                } else {
                    let hold_ready = debounce(
                        &mut self.hold_since,
                        current < chg_off && !input.ignition,
                        now,
                        t.post_charge_hold_s as u64 * 1000,
                    );
                    if hold_ready {
                        self.enter(Mode::Settling, now);
                    }
                }
            }
            Mode::Discharging => {
                let chg_ready = debounce(&mut self.chg_since, current >= chg_on, now, chg_debounce_ms);
                if chg_ready {
                    self.enter(Mode::Charging, now);
                } else {
                    let end_ready = debounce(
                        &mut self.dsg_end_since,
                        current > -dsg_off,
                        now,
                        settle_ms,
                    );
                    if end_ready {
                        self.enter(Mode::Settling, now);
                    }
                }
            }
            Mode::Settling => {
                let chg_ready = debounce(&mut self.chg_since, current >= chg_on, now, chg_debounce_ms);
                let dsg_ready = debounce(
                    &mut self.dsg_since,
                    current <= -dsg_on,
                    now,
                    dsg_debounce_ms,
                );
                if chg_ready {
                    self.enter(Mode::Charging, now);
                } else if dsg_ready {
                    self.enter(Mode::Discharging, now);
                } else if now.saturating_sub(self.mode_since_ms) >= settle_ms
                    && current.unsigned_abs() < sleep_max as u32
                    && !input.ble_connected
                {
                    self.enter(Mode::Sleep, now);
                }
            }
            Mode::Sleep => {
                // Sleeping firmware is not running; the wake path is explicit.
            }
            Mode::Fault => unreachable!("fault handled above"),
        }
        self.mode
    }
}

/// Debounce helper: returns true once `cond` has held for `debounce_ms`.
fn debounce(since: &mut Option<u64>, cond: bool, now: u64, debounce_ms: u64) -> bool {
    if !cond {
        *since = None;
        return false;
    }
    match since {
        Some(start) => now.saturating_sub(*start) >= debounce_ms,
        None => {
            *since = Some(now);
            debounce_ms == 0
        }
    }
}

// ---------------------------------------------------------------------------
// SLEEP baseline and wake decision
// ---------------------------------------------------------------------------

/// Adaptive quiescent baseline persisted in SLEEP (`docs/power-modes.md` 3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Baseline {
    pub current_ma: i32,
    pub voltage_mv: u16,
}

impl Baseline {
    pub const fn new(current_ma: i32, voltage_mv: u16) -> Self {
        Self {
            current_ma,
            voltage_mv,
        }
    }

    /// Slow EMA (1/8 weight) applied only while the sample stayed below the
    /// wake thresholds.
    pub fn adapt(&mut self, current_ma: i32, voltage_mv: u16) {
        let cur_delta = (current_ma - self.current_ma) / 8;
        self.current_ma += cur_delta;
        let v_delta = (voltage_mv as i32 - self.voltage_mv as i32) / 8;
        self.voltage_mv = (self.voltage_mv as i32 + v_delta).clamp(0, u16::MAX as i32) as u16;
    }

    /// Decides whether a timer-poll sample should wake the ESP.
    pub fn wake_decision(&self, current_ma: i32, voltage_mv: u16, cfg: &Config) -> WakeDecision {
        let t = &cfg.thresholds;
        let chg_on = t.chg_on_ma as i32;
        let dsg_on = t.dsg_on_ma as i32;
        if current_ma >= chg_on {
            return WakeDecision::wake(WakeReason::Charge);
        }
        if current_ma <= -dsg_on {
            return WakeDecision::wake(WakeReason::Discharge);
        }
        if current_ma.unsigned_abs() >= t.wake_on_ma as u32 {
            return WakeDecision::wake(WakeReason::OverCurrent);
        }
        let delta_i = (current_ma - self.current_ma).unsigned_abs();
        if delta_i >= t.wake_delta_ma as u32 {
            return WakeDecision::wake(WakeReason::CurrentStep);
        }
        let delta_v = (voltage_mv as i32 - self.voltage_mv as i32).unsigned_abs();
        if delta_v >= t.wake_delta_mv as u32 {
            return WakeDecision::wake(WakeReason::VoltageStep);
        }
        WakeDecision::none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeReason {
    None,
    Charge,
    Discharge,
    OverCurrent,
    CurrentStep,
    VoltageStep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakeDecision {
    pub wake: bool,
    pub reason: WakeReason,
}

impl WakeDecision {
    const fn none() -> Self {
        Self {
            wake: false,
            reason: WakeReason::None,
        }
    }

    const fn wake(reason: WakeReason) -> Self {
        Self { wake: true, reason }
    }
}

// ---------------------------------------------------------------------------
// Cranking detection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrankOutcome {
    pub duration_ms: u64,
    pub min_voltage_mv: u16,
    pub weak: bool,
    pub saturated: bool,
}

/// Event detector (not a mode): a crank is a discharge pulse with either
/// current at/beyond the crank threshold (or a saturated BQ reading) or a
/// voltage sag below `crank_voltage_mv`. One event per 10 s cooldown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CrankDetector {
    active: bool,
    started_ms: u64,
    min_voltage_mv: u16,
    saturated: bool,
    last_trigger_ms: Option<u64>,
}

impl CrankDetector {
    pub const fn new() -> Self {
        Self {
            active: false,
            started_ms: 0,
            min_voltage_mv: u16::MAX,
            saturated: false,
            last_trigger_ms: None,
        }
    }

    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Feeds one sample. Returns an outcome on the sample where the crank ends.
    pub fn update(
        &mut self,
        now_ms: u64,
        current_ma: i32,
        voltage_mv: u16,
        saturated: bool,
        cfg: &Config,
    ) -> Option<CrankOutcome> {
        let t = &cfg.thresholds;
        let in_crank = current_ma <= -(t.crank_current_ma as i32)
            || saturated
            || (voltage_mv < t.crank_voltage_mv && current_ma < 0);

        if !self.active {
            if !in_crank {
                return None;
            }
            if let Some(last) = self.last_trigger_ms {
                if now_ms.saturating_sub(last) < CRANK_COOLDOWN_MS {
                    return None;
                }
            }
            self.active = true;
            self.started_ms = now_ms;
            self.min_voltage_mv = voltage_mv;
            self.saturated = saturated;
            self.last_trigger_ms = Some(now_ms);
            return None;
        }

        self.min_voltage_mv = self.min_voltage_mv.min(voltage_mv);
        self.saturated |= saturated;
        if in_crank {
            return None;
        }
        self.active = false;
        let duration_ms = now_ms.saturating_sub(self.started_ms);
        if !(CRANK_MIN_DURATION_MS..=CRANK_MAX_DURATION_MS).contains(&duration_ms) {
            return None;
        }
        Some(CrankOutcome {
            duration_ms,
            min_voltage_mv: self.min_voltage_mv,
            weak: self.min_voltage_mv < cfg.alerts.crank_sag_mv,
            saturated: self.saturated,
        })
    }
}
