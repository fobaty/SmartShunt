//! Alert engine with per-bit latching, hysteresis and clear debounce
//! (`docs/algorithms.md` section 4).

use crate::config::Config;
use crate::protocol::{AlertFlags, Mode};

pub const CLEAR_DEBOUNCE_S: u64 = 60;
pub const SOC_HYSTERESIS_PCT: u16 = 5;
pub const VOLTAGE_HYSTERESIS_MV: u16 = 200;
pub const TEMP_HYSTERESIS_C: i8 = 5;
pub const CAPACITY_FADE_HYSTERESIS_PCT: u8 = 5;
pub const CAPACITY_FADE_MIN_CONFIDENCE: u8 = 50;
pub const WEAK_CRANKS_THRESHOLD: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CrankEvent {
    #[default]
    None,
    Weak,
    Good,
}

/// Everything the alert rules need for one evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertInput {
    pub voltage_mv: u16,
    pub soc_pct: u8,
    pub temp_c: i8,
    pub mode: Mode,
    /// True while charging is detected or latched for the current cycle.
    pub charging: bool,
    pub sensor_fault: bool,
    pub config_error: bool,
    pub gauge_unconfigured: bool,
    pub time_valid: bool,
    pub now_unix: u32,
    /// 0 when no full charge has been recorded yet.
    pub last_full_charge_unix: u32,
    pub capacity_est_mah: u16,
    pub capacity_confidence_pct: u8,
    pub design_capacity_mah: u16,
    /// Sum(charged) < Sum(discharged) by >5 % design over the last 3 sessions.
    pub net_balance_negative: bool,
    pub avg_end_soc_pct: u8,
    pub weak_cranks_in_last5: u8,
    /// SLEEP dark current exceeded `dark_current_ma` for the configured duration.
    pub dark_current_sustained: bool,
    pub crank_event: CrankEvent,
}

impl Default for AlertInput {
    fn default() -> Self {
        Self {
            voltage_mv: 12_800,
            soc_pct: 80,
            temp_c: 25,
            mode: Mode::Sleep,
            charging: false,
            sensor_fault: false,
            config_error: false,
            gauge_unconfigured: false,
            time_valid: true,
            now_unix: 1_700_000_000,
            last_full_charge_unix: 1_700_000_000,
            capacity_est_mah: 45_000,
            capacity_confidence_pct: 0,
            design_capacity_mah: 45_000,
            net_balance_negative: false,
            avg_end_soc_pct: 70,
            weak_cranks_in_last5: 0,
            dark_current_sustained: false,
            crank_event: CrankEvent::None,
        }
    }
}

pub struct AlertEngine {
    flags: AlertFlags,
    clear_since: [Option<u64>; 16],
    /// Good-crank events arrive once; the 60 s clear window they start must
    /// survive idle samples, and a new weak crank cancels it.
    good_crank_since: Option<u64>,
}

impl Default for AlertEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AlertEngine {
    pub const fn new() -> Self {
        Self {
            flags: AlertFlags::NONE,
            clear_since: [None; 16],
            good_crank_since: None,
        }
    }

    pub const fn flags(&self) -> AlertFlags {
        self.flags
    }

    /// Restores latched flags from the state region after a wake or reset.
    pub fn restore(&mut self, flags: AlertFlags) {
        self.flags = flags;
        self.clear_since = [None; 16];
        self.good_crank_since = None;
    }

    pub fn clear_all(&mut self) {
        self.flags = AlertFlags::NONE;
        self.clear_since = [None; 16];
        self.good_crank_since = None;
    }

    /// Sets or clears one alert bit. A bit sets immediately when `set` holds
    /// and clears only after `clear` has held continuously for 60 s. While
    /// neither holds (hysteresis band) the latch stays and the timer resets.
    fn update(&mut self, bit: AlertFlags, set: bool, clear: bool, now_s: u64) {
        let idx = bit.bits().trailing_zeros() as usize;
        if set {
            self.flags.insert(bit);
            self.clear_since[idx] = None;
            return;
        }
        if !self.flags.contains(bit) {
            self.clear_since[idx] = None;
            return;
        }
        if clear {
            match self.clear_since[idx] {
                Some(since) if now_s.saturating_sub(since) >= CLEAR_DEBOUNCE_S => {
                    self.flags.remove(bit);
                    self.clear_since[idx] = None;
                }
                Some(_) => {}
                None => self.clear_since[idx] = Some(now_s),
            }
        } else {
            self.clear_since[idx] = None;
        }
    }

    /// Evaluates all rules for one sample and returns the resulting bitmask.
    /// Callers should sample at least once per 60 s so clear debounce expires.
    pub fn evaluate(
        &mut self,
        input: &AlertInput,
        cfg: &Config,
        now_s: u64,
    ) -> AlertFlags {
        let a = &cfg.alerts;
        let v = input.voltage_mv;
        let soc = input.soc_pct;

        self.update(
            AlertFlags::LOW_SOC_WARN,
            soc <= a.soc_warn_pct,
            soc_cleared(soc, a.soc_warn_pct),
            now_s,
        );
        self.update(
            AlertFlags::LOW_SOC_CRIT,
            soc <= a.soc_crit_pct,
            soc_cleared(soc, a.soc_crit_pct),
            now_s,
        );

        let low_voltage_warn_set = !input.charging && v <= a.voltage_warn_mv;
        let low_voltage_warn_clear =
            input.charging || v > a.voltage_warn_mv.saturating_add(VOLTAGE_HYSTERESIS_MV);
        self.update(
            AlertFlags::LOW_VOLTAGE_WARN,
            low_voltage_warn_set,
            low_voltage_warn_clear,
            now_s,
        );

        let low_voltage_crit_set = !input.charging && v <= a.voltage_crit_mv;
        let low_voltage_crit_clear =
            input.charging || v > a.voltage_crit_mv.saturating_add(VOLTAGE_HYSTERESIS_MV);
        self.update(
            AlertFlags::LOW_VOLTAGE_CRIT,
            low_voltage_crit_set,
            low_voltage_crit_clear,
            now_s,
        );

        let no_full_charge_due = no_full_charge_due(input, cfg);
        self.update(
            AlertFlags::NO_FULL_CHARGE,
            no_full_charge_due,
            soc >= a.full_charge_soc_pct,
            now_s,
        );

        self.update(
            AlertFlags::HIGH_TEMP,
            input.temp_c > a.temp_high_c,
            input.temp_c < a.temp_high_c.saturating_sub(TEMP_HYSTERESIS_C),
            now_s,
        );
        self.update(
            AlertFlags::LOW_TEMP,
            input.temp_c < a.temp_low_c,
            input.temp_c > a.temp_low_c.saturating_add(TEMP_HYSTERESIS_C),
            now_s,
        );

        let charge_recommended_set = soc <= a.soc_crit_pct
            || self.flags.contains(AlertFlags::LOW_VOLTAGE_CRIT)
            || input.net_balance_negative
            || self.flags.contains(AlertFlags::NO_FULL_CHARGE)
            || input.weak_cranks_in_last5 >= WEAK_CRANKS_THRESHOLD;
        let charge_recommended_clear = input.charging && soc >= a.full_charge_soc_pct;
        self.update(
            AlertFlags::CHARGE_RECOMMENDED,
            charge_recommended_set,
            charge_recommended_clear,
            now_s,
        );

        let weak_crank = input.crank_event == CrankEvent::Weak
            || input.weak_cranks_in_last5 >= WEAK_CRANKS_THRESHOLD;
        if weak_crank {
            self.flags.insert(AlertFlags::CRANK_SAG_WEAK);
            self.good_crank_since = None;
        } else {
            if input.crank_event == CrankEvent::Good
                && self.flags.contains(AlertFlags::CRANK_SAG_WEAK)
                && self.good_crank_since.is_none()
            {
                self.good_crank_since = Some(now_s);
            }
            if let Some(since) = self.good_crank_since {
                if now_s.saturating_sub(since) >= CLEAR_DEBOUNCE_S {
                    self.flags.remove(AlertFlags::CRANK_SAG_WEAK);
                    self.good_crank_since = None;
                }
            }
        }

        self.update(
            AlertFlags::HIGH_DARK_CURRENT,
            input.mode == Mode::Sleep && input.dark_current_sustained,
            !input.dark_current_sustained,
            now_s,
        );

        self.update(
            AlertFlags::OVERVOLTAGE,
            v > a.overvoltage_mv,
            v < a.overvoltage_mv.saturating_sub(VOLTAGE_HYSTERESIS_MV),
            now_s,
        );
        self.update(
            AlertFlags::DEEP_DISCHARGE,
            v < a.deep_discharge_mv,
            v > a.deep_discharge_mv.saturating_add(VOLTAGE_HYSTERESIS_MV),
            now_s,
        );

        let fade_set = input.capacity_confidence_pct >= CAPACITY_FADE_MIN_CONFIDENCE
            && (input.capacity_est_mah as u32) * 100
                < (input.design_capacity_mah as u32) * a.capacity_fade_warn_pct as u32;
        let fade_clear = input.capacity_confidence_pct < CAPACITY_FADE_MIN_CONFIDENCE
            || (input.capacity_est_mah as u32) * 100
                >= (input.design_capacity_mah as u32)
                    * (a.capacity_fade_warn_pct as u32 + CAPACITY_FADE_HYSTERESIS_PCT as u32);
        self.update(AlertFlags::CAPACITY_FADE, fade_set, fade_clear, now_s);

        self.update(
            AlertFlags::SENSOR_FAULT,
            input.sensor_fault,
            !input.sensor_fault,
            now_s,
        );
        self.update(
            AlertFlags::GAUGE_UNCONFIGURED,
            input.gauge_unconfigured,
            !input.gauge_unconfigured,
            now_s,
        );
        self.update(
            AlertFlags::CONFIG_ERROR,
            input.config_error,
            !input.config_error,
            now_s,
        );

        self.flags
    }
}

/// SOC hysteresis: clear once SOC reaches `threshold + 5 %` (capped at 100 %).
fn soc_cleared(soc: u8, threshold: u8) -> bool {
    let level = (threshold as u16 + SOC_HYSTERESIS_PCT).min(100) as u8;
    soc >= level && soc > threshold
}

/// True when a full charge (FC or SOC >= threshold) has not been seen for
/// longer than `no_full_charge_days` while time is valid.
pub fn no_full_charge_due(input: &AlertInput, cfg: &Config) -> bool {
    let a = &cfg.alerts;
    if !input.time_valid || input.last_full_charge_unix == 0 {
        return false;
    }
    let limit_s = a.no_full_charge_days as u32 * 86_400;
    input.now_unix.saturating_sub(input.last_full_charge_unix) > limit_s
        && input.soc_pct < a.full_charge_soc_pct
}

/// Dark-current hysteresis: trip above `dark_current_ma`, release below 70 %.
pub fn dark_current_tripped(current_ma: i32, cfg: &Config, latched: bool) -> bool {
    let threshold = cfg.alerts.dark_current_ma as i32;
    let magnitude = current_ma.unsigned_abs().min(i32::MAX as u32) as i32;
    if latched {
        magnitude > threshold * 70 / 100
    } else {
        magnitude > threshold
    }
}
