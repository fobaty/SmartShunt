//! Device configuration model, defaults and validation (`docs/ble-protocol.md` 5.3).

use alloc::string::String;
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u8 = 1;
pub const MIN_RETENTION: u8 = 8;
pub const MAX_RETENTION: u8 = 32;
pub const MIN_SLEEP_POLL_S: u16 = 30;
pub const MAX_SLEEP_POLL_S: u16 = 300;
pub const MIN_DESIGN_CAPACITY_MAH: u16 = 20_000;
pub const MAX_DESIGN_CAPACITY_MAH: u16 = 65_000;
pub const MIN_SHUNT_UOHM: u16 = 50;
pub const MAX_SHUNT_UOHM: u16 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Chemistry {
    Pba,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: u8,
    pub battery: BatteryConfig,
    pub shunt: ShuntConfig,
    pub calibration: CalibrationConfig,
    pub thresholds: ThresholdConfig,
    pub alerts: AlertConfig,
    pub sessions: SessionsConfig,
    pub power: PowerConfig,
    pub device: DeviceConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatteryConfig {
    pub chemistry: Chemistry,
    pub cells_series: u8,
    pub design_voltage_mv: u16,
    pub design_capacity_mah: u16,
    pub charge_voltage_mv: u16,
    pub float_voltage_mv: u16,
    pub terminate_voltage_mv: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShuntConfig {
    pub resistance_uohm: u16,
    pub rated_current_a: u16,
    pub rated_drop_mv: u16,
    pub current_invert: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalibrationConfig {
    pub cc_gain: f32,
    pub cc_delta: u32,
    pub voltage_divider: u16,
    pub flash_update_cell_mv: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThresholdConfig {
    pub chg_on_ma: u16,
    pub chg_off_ma: u16,
    pub dsg_on_ma: u16,
    pub dsg_off_ma: u16,
    pub sleep_max_ma: u16,
    pub wake_on_ma: u16,
    pub wake_delta_ma: u16,
    pub wake_delta_mv: u16,
    pub chg_debounce_s: u16,
    pub dsg_debounce_s: u16,
    pub settle_s: u16,
    pub post_charge_hold_s: u16,
    pub wake_timeout_s: u16,
    pub crank_current_ma: u16,
    pub crank_voltage_mv: u16,
    pub sleep_poll_s: u16,
    pub ble_linger_s: u16,
    pub conn_quiet_s: u16,
    pub alert_advertise_s: u16,
    pub alert_repeat_s: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AlertConfig {
    pub soc_warn_pct: u8,
    pub soc_crit_pct: u8,
    pub voltage_warn_mv: u16,
    pub voltage_crit_mv: u16,
    pub overvoltage_mv: u16,
    pub deep_discharge_mv: u16,
    pub temp_high_c: i8,
    pub temp_low_c: i8,
    pub no_full_charge_days: u16,
    pub full_charge_soc_pct: u8,
    pub dark_current_ma: u16,
    pub dark_current_duration_s: u32,
    pub capacity_fade_warn_pct: u8,
    pub crank_sag_mv: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionsConfig {
    pub retention: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerConfig {
    pub power_gated: bool,
    pub deep_discharge_sleep_poll_s: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceConfig {
    pub name: String,
    pub config_locked: bool,
    /// Read-only in `set_config`; changed only through `change_pin`.
    pub pin_set: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            battery: BatteryConfig {
                chemistry: Chemistry::Pba,
                cells_series: 6,
                design_voltage_mv: 12_000,
                design_capacity_mah: 45_000,
                charge_voltage_mv: 14_400,
                float_voltage_mv: 13_600,
                terminate_voltage_mv: 10_500,
            },
            shunt: ShuntConfig {
                resistance_uohm: 250,
                rated_current_a: 300,
                rated_drop_mv: 75,
                current_invert: false,
            },
            calibration: CalibrationConfig {
                cc_gain: 19.072,
                cc_delta: 22_709_780,
                voltage_divider: 20_800,
                flash_update_cell_mv: 1800,
            },
            thresholds: ThresholdConfig {
                chg_on_ma: 500,
                chg_off_ma: 200,
                dsg_on_ma: 300,
                dsg_off_ma: 100,
                sleep_max_ma: 100,
                wake_on_ma: 1000,
                wake_delta_ma: 300,
                wake_delta_mv: 200,
                chg_debounce_s: 3,
                dsg_debounce_s: 3,
                settle_s: 60,
                post_charge_hold_s: 120,
                wake_timeout_s: 10,
                crank_current_ma: 20_000,
                crank_voltage_mv: 10_000,
                sleep_poll_s: 60,
                ble_linger_s: 30,
                conn_quiet_s: 120,
                alert_advertise_s: 180,
                alert_repeat_s: 21_600,
            },
            alerts: AlertConfig {
                soc_warn_pct: 50,
                soc_crit_pct: 30,
                voltage_warn_mv: 12_200,
                voltage_crit_mv: 11_900,
                overvoltage_mv: 15_000,
                deep_discharge_mv: 10_500,
                temp_high_c: 60,
                temp_low_c: -20,
                no_full_charge_days: 14,
                full_charge_soc_pct: 95,
                dark_current_ma: 150,
                dark_current_duration_s: 1800,
                capacity_fade_warn_pct: 60,
                crank_sag_mv: 9500,
            },
            sessions: SessionsConfig { retention: 16 },
            power: PowerConfig {
                power_gated: false,
                deep_discharge_sleep_poll_s: 300,
            },
            device: DeviceConfig {
                name: String::from("SmartShunt"),
                config_locked: true,
                pin_set: true,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    pub field: &'static str,
    pub message: &'static str,
}

impl ValidationError {
    const fn new(field: &'static str, message: &'static str) -> Self {
        Self { field, message }
    }
}

impl core::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(ValidationError::new(
                "schema_version",
                "unsupported schema version",
            ));
        }
        let b = &self.battery;
        if !(1..=16).contains(&b.cells_series) {
            return Err(ValidationError::new(
                "battery.cells_series",
                "must be 1..=16",
            ));
        }
        if !(MIN_DESIGN_CAPACITY_MAH..=MAX_DESIGN_CAPACITY_MAH).contains(&b.design_capacity_mah) {
            return Err(ValidationError::new(
                "battery.design_capacity_mah",
                "must be 20000..=65000",
            ));
        }
        if b.terminate_voltage_mv >= b.charge_voltage_mv {
            return Err(ValidationError::new(
                "battery.terminate_voltage_mv",
                "must be below charge_voltage_mv",
            ));
        }
        if b.float_voltage_mv > b.charge_voltage_mv {
            return Err(ValidationError::new(
                "battery.float_voltage_mv",
                "must not exceed charge_voltage_mv",
            ));
        }

        let s = &self.shunt;
        if !(MIN_SHUNT_UOHM..=MAX_SHUNT_UOHM).contains(&s.resistance_uohm) {
            return Err(ValidationError::new(
                "shunt.resistance_uohm",
                "must be 50..=10000",
            ));
        }
        if s.rated_current_a == 0 || s.rated_drop_mv == 0 {
            return Err(ValidationError::new(
                "shunt.rated_current_a",
                "rated current and drop must be non-zero",
            ));
        }

        let t = &self.thresholds;
        if t.chg_off_ma > t.chg_on_ma {
            return Err(ValidationError::new(
                "thresholds.chg_off_ma",
                "must not exceed chg_on_ma",
            ));
        }
        if t.dsg_off_ma > t.dsg_on_ma {
            return Err(ValidationError::new(
                "thresholds.dsg_off_ma",
                "must not exceed dsg_on_ma",
            ));
        }
        if t.chg_on_ma == 0 || t.dsg_on_ma == 0 {
            return Err(ValidationError::new(
                "thresholds.chg_on_ma",
                "must be non-zero",
            ));
        }
        let poll = t.sleep_poll_s;
        let poll_valid = (MIN_SLEEP_POLL_S..=MAX_SLEEP_POLL_S).contains(&poll)
            || (self.power.power_gated && poll > 0);
        if !poll_valid {
            return Err(ValidationError::new(
                "thresholds.sleep_poll_s",
                "must be 30..=300 (or external in power-gated mode)",
            ));
        }
        if self.power.power_gated
            && !(MIN_SLEEP_POLL_S..=MAX_SLEEP_POLL_S)
                .contains(&self.power.deep_discharge_sleep_poll_s)
        {
            return Err(ValidationError::new(
                "power.deep_discharge_sleep_poll_s",
                "must be 30..=300",
            ));
        }

        let a = &self.alerts;
        if a.soc_warn_pct > 100 || a.soc_crit_pct > 100 || a.soc_crit_pct >= a.soc_warn_pct {
            return Err(ValidationError::new(
                "alerts.soc_crit_pct",
                "must be below soc_warn_pct and at most 100",
            ));
        }
        if a.voltage_crit_mv >= a.voltage_warn_mv {
            return Err(ValidationError::new(
                "alerts.voltage_crit_mv",
                "must be below voltage_warn_mv",
            ));
        }
        if a.deep_discharge_mv >= a.voltage_crit_mv {
            return Err(ValidationError::new(
                "alerts.deep_discharge_mv",
                "must be below voltage_crit_mv",
            ));
        }
        if a.overvoltage_mv <= b.charge_voltage_mv {
            return Err(ValidationError::new(
                "alerts.overvoltage_mv",
                "must be above charge_voltage_mv",
            ));
        }
        if a.temp_low_c >= a.temp_high_c {
            return Err(ValidationError::new(
                "alerts.temp_low_c",
                "must be below temp_high_c",
            ));
        }
        if a.full_charge_soc_pct > 100 || a.full_charge_soc_pct <= a.soc_warn_pct {
            return Err(ValidationError::new(
                "alerts.full_charge_soc_pct",
                "must be above soc_warn_pct and at most 100",
            ));
        }
        if a.capacity_fade_warn_pct > 100 {
            return Err(ValidationError::new(
                "alerts.capacity_fade_warn_pct",
                "must be at most 100",
            ));
        }

        if !(MIN_RETENTION..=MAX_RETENTION).contains(&self.sessions.retention) {
            return Err(ValidationError::new("sessions.retention", "must be 8..=32"));
        }

        let d = &self.device;
        if d.name.is_empty() || d.name.len() > 24 || !d.name.is_ascii() {
            return Err(ValidationError::new(
                "device.name",
                "must be 1..=24 ASCII characters",
            ));
        }

        let c = &self.calibration;
        if !(0.1..=1000.0).contains(&c.cc_gain) || !c.cc_gain.is_finite() {
            return Err(ValidationError::new("calibration.cc_gain", "out of range"));
        }
        if c.cc_delta == 0 {
            return Err(ValidationError::new(
                "calibration.cc_delta",
                "must be non-zero",
            ));
        }
        if !(1000..=65_535).contains(&c.voltage_divider) {
            return Err(ValidationError::new(
                "calibration.voltage_divider",
                "must be 1000..=65535",
            ));
        }
        if c.flash_update_cell_mv == 0 {
            return Err(ValidationError::new(
                "calibration.flash_update_cell_mv",
                "must be non-zero",
            ));
        }
        Ok(())
    }

    /// Validates a `set_config` request. Calibration and PIN state are read-only
    /// here; they change only via `calibrate` / `change_pin`.
    pub fn validate_update(&self, current: &Config) -> Result<(), ValidationError> {
        self.validate()?;
        if self.calibration != current.calibration {
            return Err(ValidationError::new(
                "calibration",
                "read-only in set_config, use calibrate",
            ));
        }
        if self.device.pin_set != current.device.pin_set {
            return Err(ValidationError::new(
                "device.pin_set",
                "read-only in set_config, use change_pin",
            ));
        }
        Ok(())
    }

    /// BQ fields that depend only on battery/shunt/calibration settings.
    pub fn gauge_config_fields(&self) -> Vec<&'static str> {
        Vec::from([
            "battery.chemistry",
            "battery.cells_series",
            "battery.design_voltage_mv",
            "battery.design_capacity_mah",
            "shunt",
            "calibration",
        ])
    }
}
