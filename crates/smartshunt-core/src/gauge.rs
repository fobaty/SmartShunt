//! Gauge sample validation, polarity handling, current filtering and error
//! tracking (`docs/algorithms.md` sections 1 and 4).

use crate::bq34z100::{dc_to_celsius, flags, temperature_raw_to_dc, RawGauge};

pub const SENSOR_FAULT_THRESHOLD: u8 = 3;
pub const MIN_VOLTAGE_MV: u16 = 8_000;
pub const MAX_VOLTAGE_MV: u16 = 16_000;
pub const MIN_TEMPERATURE_C: i8 = -40;
pub const MAX_TEMPERATURE_C: i8 = 125;
pub const CURRENT_SATURATION_MA: i32 = 32_767;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleError {
    VoltageOutOfRange,
    TemperatureOutOfRange,
    SocOutOfRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GaugeSample {
    pub voltage_mv: u16,
    /// Instantaneous current, mA, positive = charging (after `current_invert`).
    pub current_ma: i32,
    /// Average current, mA, positive = charging (after `current_invert`).
    pub avg_current_ma: i32,
    pub soc_pct: u8,
    pub remaining_capacity_mah: u16,
    pub full_charge_capacity_mah: u16,
    /// 0.1 °C.
    pub temperature_dc: i16,
    pub temperature_c: i8,
    pub flags: u16,
    pub flags_b: u16,
    /// `Current()` is at the BQ saturation limit, so magnitude is understated.
    pub current_clamped: bool,
}

impl GaugeSample {
    pub const fn is_full_charge(&self) -> bool {
        self.flags & flags::FC != 0
    }

    pub const fn is_charging_flag(&self) -> bool {
        self.flags & flags::CHG != 0
    }

    pub const fn is_discharging_flag(&self) -> bool {
        self.flags & flags::DSG != 0
    }
}

fn signed(value: i16, invert: bool) -> i32 {
    let value = value as i32;
    if invert {
        -value
    } else {
        value
    }
}

/// Validates raw registers against plausibility limits and converts units.
/// A failed sample must be rejected entirely: callers keep the last valid
/// telemetry and feed `GaugeHealth::on_error`.
pub fn validate_raw(raw: &RawGauge, invert: bool) -> Result<GaugeSample, SampleError> {
    if !(MIN_VOLTAGE_MV..=MAX_VOLTAGE_MV).contains(&raw.voltage_mv) {
        return Err(SampleError::VoltageOutOfRange);
    }
    if raw.state_of_charge_pct > 100 {
        return Err(SampleError::SocOutOfRange);
    }
    let temperature_dc = temperature_raw_to_dc(raw.temperature_raw_dk);
    let temperature_c = dc_to_celsius(temperature_dc);
    if !(MIN_TEMPERATURE_C..=MAX_TEMPERATURE_C).contains(&temperature_c) {
        return Err(SampleError::TemperatureOutOfRange);
    }
    let current_clamped = raw.current_ma.saturating_abs() >= i16::MAX
        || raw.average_current_ma.saturating_abs() >= i16::MAX;
    Ok(GaugeSample {
        voltage_mv: raw.voltage_mv,
        current_ma: signed(raw.current_ma, invert),
        avg_current_ma: signed(raw.average_current_ma, invert),
        soc_pct: raw.state_of_charge_pct as u8,
        remaining_capacity_mah: raw.remaining_capacity_mah,
        full_charge_capacity_mah: raw.full_charge_capacity_mah,
        temperature_dc,
        temperature_c,
        flags: raw.flags,
        flags_b: raw.flags_b,
        current_clamped,
    })
}

/// Fixed-point EMA (Q8) over `AverageCurrent`, used for mode decisions so a
/// noisy instantaneous reading cannot flap the state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CurrentFilter {
    ema_q8: i32,
    initialized: bool,
}

impl CurrentFilter {
    pub const fn new() -> Self {
        Self {
            ema_q8: 0,
            initialized: false,
        }
    }

    /// Weight 1/4 on the new sample; the first sample seeds the filter.
    pub fn update(&mut self, current_ma: i32) -> i32 {
        let input_q8 = current_ma.saturating_mul(256);
        if !self.initialized {
            self.ema_q8 = input_q8;
            self.initialized = true;
        } else {
            self.ema_q8 = self
                .ema_q8
                .saturating_add((input_q8 - self.ema_q8) / 4);
        }
        self.value_ma()
    }

    pub fn value_ma(&self) -> i32 {
        self.ema_q8 / 256
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

/// Consecutive-failure tracker; `faulty` rises on the third consecutive error
/// and clears as soon as a valid sample is accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GaugeHealth {
    consecutive_errors: u8,
    total_errors: u32,
    faulty: bool,
}

impl GaugeHealth {
    pub const fn new() -> Self {
        Self {
            consecutive_errors: 0,
            total_errors: 0,
            faulty: false,
        }
    }

    pub fn on_error(&mut self) {
        self.consecutive_errors = self.consecutive_errors.saturating_add(1);
        self.total_errors = self.total_errors.saturating_add(1);
        if self.consecutive_errors >= SENSOR_FAULT_THRESHOLD {
            self.faulty = true;
        }
    }

    pub fn on_success(&mut self) {
        self.consecutive_errors = 0;
        self.faulty = false;
    }

    pub const fn is_faulty(&self) -> bool {
        self.faulty
    }

    pub const fn consecutive_errors(&self) -> u8 {
        self.consecutive_errors
    }

    pub const fn total_errors(&self) -> u32 {
        self.total_errors
    }
}
