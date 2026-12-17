//! Gauge sample validation, polarity inversion, EMA filtering and error
//! tracking (`docs/algorithms.md` section 1).

use smartshunt_core::bq34z100::{flags, RawGauge};
use smartshunt_core::gauge::*;

fn raw_valid() -> RawGauge {
    RawGauge {
        state_of_charge_pct: 70,
        remaining_capacity_mah: 31_500,
        full_charge_capacity_mah: 44_500,
        voltage_mv: 12_500,
        average_current_ma: -1_500,
        temperature_raw_dk: 2_981,
        flags: flags::FC | flags::CHG | flags::DSG,
        current_ma: -1_600,
        flags_b: 0x0042,
    }
}

#[test]
fn valid_sample_converts_units_and_flags() {
    let sample = validate_raw(&raw_valid(), false).unwrap();
    assert_eq!(sample.voltage_mv, 12_500);
    assert_eq!(sample.current_ma, -1_600);
    assert_eq!(sample.avg_current_ma, -1_500);
    assert_eq!(sample.soc_pct, 70);
    assert_eq!(sample.remaining_capacity_mah, 31_500);
    assert_eq!(sample.full_charge_capacity_mah, 44_500);
    assert_eq!(sample.temperature_dc, 250);
    assert_eq!(sample.temperature_c, 25);
    assert_eq!(sample.flags, flags::FC | flags::CHG | flags::DSG);
    assert_eq!(sample.flags_b, 0x0042);
    assert!(!sample.current_clamped);
    assert!(sample.is_full_charge());
    assert!(sample.is_charging_flag());
    assert!(sample.is_discharging_flag());
}

#[test]
fn current_invert_flips_instantaneous_and_average_current() {
    let sample = validate_raw(&raw_valid(), true).unwrap();
    assert_eq!(sample.current_ma, 1_600);
    assert_eq!(sample.avg_current_ma, 1_500);
    // Voltage/SOC/temperature are unaffected.
    assert_eq!(sample.voltage_mv, 12_500);
    assert_eq!(sample.soc_pct, 70);
    assert_eq!(sample.temperature_dc, 250);

    let mut raw = raw_valid();
    raw.current_ma = 1_600;
    raw.average_current_ma = 1_500;
    let sample = validate_raw(&raw, true).unwrap();
    assert_eq!(sample.current_ma, -1_600);
    assert_eq!(sample.avg_current_ma, -1_500);
}

#[test]
fn validation_boundaries() {
    // Voltage window 8,000..=16,000 mV.
    let mut raw = raw_valid();
    raw.voltage_mv = 8_000;
    assert!(validate_raw(&raw, false).is_ok());
    raw.voltage_mv = 16_000;
    assert!(validate_raw(&raw, false).is_ok());
    raw.voltage_mv = 7_999;
    assert_eq!(
        validate_raw(&raw, false).unwrap_err(),
        SampleError::VoltageOutOfRange
    );
    raw.voltage_mv = 16_001;
    assert_eq!(
        validate_raw(&raw, false).unwrap_err(),
        SampleError::VoltageOutOfRange
    );

    // SOC 0..=100 %.
    let mut raw = raw_valid();
    raw.state_of_charge_pct = 0;
    assert_eq!(validate_raw(&raw, false).unwrap().soc_pct, 0);
    raw.state_of_charge_pct = 100;
    assert_eq!(validate_raw(&raw, false).unwrap().soc_pct, 100);
    raw.state_of_charge_pct = 101;
    assert_eq!(
        validate_raw(&raw, false).unwrap_err(),
        SampleError::SocOutOfRange
    );

    // Temperature window -40..=125 C. raw 0.1 K = (C + 273.15) * 10.
    let mut raw = raw_valid();
    // 3981 -> 398.1 K = 124.95 C -> 125 C.
    raw.temperature_raw_dk = 3_982;
    assert_eq!(validate_raw(&raw, false).unwrap().temperature_c, 125);
    raw.temperature_raw_dk = 3_992;
    assert_eq!(
        validate_raw(&raw, false).unwrap_err(),
        SampleError::TemperatureOutOfRange
    );
    // 2331 -> 233.1 K = -40.05 C -> -40 C at whole-degree resolution? The
    // 0.1 C value is -401 dc, so -40.1 C rounds to -40 C, accepted.
    raw.temperature_raw_dk = 2_331;
    let sample = validate_raw(&raw, false).unwrap();
    assert_eq!(sample.temperature_dc, -401);
    assert_eq!(sample.temperature_c, -40);
    raw.temperature_raw_dk = 2_231; // -50 C
    assert_eq!(
        validate_raw(&raw, false).unwrap_err(),
        SampleError::TemperatureOutOfRange
    );
}

#[test]
fn saturation_flags_current_clamped() {
    let mut raw = raw_valid();
    raw.current_ma = i16::MAX;
    raw.average_current_ma = 0;
    assert!(validate_raw(&raw, false).unwrap().current_clamped);

    raw.current_ma = i16::MIN;
    assert!(validate_raw(&raw, false).unwrap().current_clamped);
    // Inverted saturation is still saturation.
    assert!(validate_raw(&raw, true).unwrap().current_clamped);

    raw.current_ma = 5_000;
    raw.average_current_ma = i16::MAX;
    assert!(validate_raw(&raw, false).unwrap().current_clamped);

    raw.average_current_ma = i16::MAX - 1;
    assert!(!validate_raw(&raw, false).unwrap().current_clamped);
}

#[test]
fn current_filter_is_quarter_ema() {
    let mut filter = CurrentFilter::new();
    assert_eq!(filter.update(1_000), 1_000);
    assert_eq!(filter.update(2_000), 1_250);
    // 1250 + (-2250/4) with Q8 truncation = 176000/256 = 687.5 -> 687.
    assert_eq!(filter.update(-1_000), 687);
    filter.reset();
    assert_eq!(filter.update(500), 500);
}

#[test]
fn current_filter_negative_values() {
    let mut filter = CurrentFilter::new();
    assert_eq!(filter.update(-2_000), -2_000);
    assert_eq!(filter.update(-4_000), -2_500);
    // (0 - (-2500))/4 = +625
    assert_eq!(filter.update(0), -1_875);
}

#[test]
fn health_faults_after_three_consecutive_errors() {
    let mut health = GaugeHealth::new();
    health.on_error();
    assert!(!health.is_faulty());
    assert_eq!(health.consecutive_errors(), 1);
    health.on_error();
    assert!(!health.is_faulty());
    health.on_error();
    assert!(health.is_faulty());
    assert_eq!(health.consecutive_errors(), 3);
    assert_eq!(health.total_errors(), 3);

    health.on_error();
    assert_eq!(health.consecutive_errors(), 4);
    health.on_success();
    assert!(!health.is_faulty());
    assert_eq!(health.consecutive_errors(), 0);
    assert_eq!(health.total_errors(), 4);

    // A success between errors breaks the consecutive run.
    health.on_error();
    health.on_error();
    health.on_success();
    health.on_error();
    health.on_error();
    assert!(!health.is_faulty());
}
