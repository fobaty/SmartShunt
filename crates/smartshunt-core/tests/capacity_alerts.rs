//! Capacity estimator and alert engine tests with hysteresis and debounce.

use smartshunt_core::alerts::*;
use smartshunt_core::capacity::*;
use smartshunt_core::config::Config;
use smartshunt_core::protocol::{AlertFlags, Mode};

// ---------------------------------------------------------------------------
// Capacity estimator
// ---------------------------------------------------------------------------

#[test]
fn charge_sample_from_20_percent_to_full() {
    let mut est = CapacityEstimator::new(45_000);
    assert_eq!(est.est_mah(), 45_000);
    assert_eq!(est.confidence_pct(), 0);
    // soc_start 20 %, Q_in 36 Ah -> 36 / 0.8 = 45 Ah.
    let updated = est.on_charge_sample(20, 36_000).unwrap();
    assert_eq!(updated, 45_000);
    assert_eq!(est.est_mah(), 45_000);
    assert_eq!(est.confidence_pct(), 65); // 25 + 80/2
    assert_eq!(est.sample_count(), 1);
    assert!(est.ema_valid());
}

#[test]
fn ema_update_and_confidence_accumulation() {
    let mut est = CapacityEstimator::new(45_000);
    est.on_charge_sample(20, 36_000).unwrap(); // 45,000, conf 65
                                               // second sample: 80 % -> 32.4 Ah => 40,500 mAh
    let updated = est.on_charge_sample(20, 32_400).unwrap();
    assert_eq!(updated, 43_650); // round(0.7*45000 + 0.3*40500)
    assert_eq!(est.confidence_pct(), 100);
    assert_eq!(est.sample_count(), 2);

    // 90 % -> 50 % is 40 %, confidence gain is 25 + 40/2 = 45.
    let mut est = CapacityEstimator::new(45_000);
    assert_eq!(est.on_discharge_sample(90, 50, 16_000).unwrap(), 40_000);
    assert_eq!(est.confidence_pct(), 45);
}

#[test]
fn estimator_rejects_bad_samples() {
    let mut est = CapacityEstimator::new(45_000);
    assert_eq!(
        est.on_charge_sample(80, 9_000),
        Err(RejectReason::DeltaSocTooSmall)
    );
    assert_eq!(
        est.on_charge_sample(101, 36_000),
        Err(RejectReason::SocOutOfRange)
    );
    // 7,000 mAh over 80 % implies 8,750 mAh, below 20 % of 45 Ah design.
    assert_eq!(
        est.on_charge_sample(20, 7_000),
        Err(RejectReason::OutOfRange)
    );
    // Implausibly large sample.
    assert_eq!(
        est.on_charge_sample(20, 90_000),
        Err(RejectReason::OutOfRange)
    );
    assert_eq!(
        est.on_discharge_sample(90, 70, 9_000),
        Err(RejectReason::DeltaSocTooSmall)
    );
    assert_eq!(
        est.on_discharge_sample(90, 50, 1_000),
        Err(RejectReason::OutOfRange)
    );
    assert_eq!(
        est.on_discharge_sample(90, 50, 100_000),
        Err(RejectReason::OutOfRange)
    );
    assert_eq!(est.sample_count(), 0);
    assert!(!est.ema_valid());
    assert_eq!(est.est_mah(), 45_000);
}

#[test]
fn estimator_decay_set_time_and_reset() {
    let mut est = CapacityEstimator::new(45_000);
    est.on_charge_sample(20, 36_000).unwrap();
    est.set_last_sample_unix(1_700_000_000);
    assert_eq!(est.last_sample_unix(), 1_700_000_000);
    est.decay_weeks(3);
    assert_eq!(est.confidence_pct(), 62);
    est.decay_weeks(100);
    assert_eq!(est.confidence_pct(), 0);

    let mut est = CapacityEstimator::restore(45_000, 42_000, 80, 4, 123, true);
    assert_eq!(est.est_mah(), 42_000);
    assert_eq!(est.confidence_pct(), 80);
    assert_eq!(est.sample_count(), 4);
    est.reset(50_000);
    assert_eq!(est.est_mah(), 50_000);
    assert_eq!(est.confidence_pct(), 0);
    assert_eq!(est.sample_count(), 0);
    assert!(!est.ema_valid());
}

// ---------------------------------------------------------------------------
// Alert engine
// ---------------------------------------------------------------------------

fn healthy() -> AlertInput {
    AlertInput::default()
}

#[test]
fn low_soc_sets_critical_and_recommends_charge() {
    let cfg = Config::default();
    let mut engine = AlertEngine::new();
    let mut input = healthy();
    input.soc_pct = 25;
    let flags = engine.evaluate(&input, &cfg, 1000);
    assert!(flags.contains(AlertFlags::LOW_SOC_WARN));
    assert!(flags.contains(AlertFlags::LOW_SOC_CRIT));
    assert!(flags.contains(AlertFlags::CHARGE_RECOMMENDED));
    assert!(!flags.contains(AlertFlags::LOW_VOLTAGE_CRIT));
    assert!(flags.has_critical());
}

#[test]
fn soc_hysteresis_and_clear_debounce() {
    let cfg = Config::default();
    let mut engine = AlertEngine::new();
    let mut input = healthy();
    input.soc_pct = 45; // warn (<=50), not critical
    let flags = engine.evaluate(&input, &cfg, 0);
    assert!(flags.contains(AlertFlags::LOW_SOC_WARN));
    assert!(!flags.contains(AlertFlags::LOW_SOC_CRIT));
    assert!(!flags.contains(AlertFlags::CHARGE_RECOMMENDED));

    // 52 % is inside the 5 % hysteresis band: stays latched.
    input.soc_pct = 52;
    assert!(engine
        .evaluate(&input, &cfg, 100)
        .contains(AlertFlags::LOW_SOC_WARN));
    assert!(engine
        .evaluate(&input, &cfg, 200)
        .contains(AlertFlags::LOW_SOC_WARN));
    assert!(engine
        .evaluate(&input, &cfg, 300)
        .contains(AlertFlags::LOW_SOC_WARN));

    // 56 % satisfies the clear condition, but only after 60 s continuously.
    input.soc_pct = 56;
    assert!(engine
        .evaluate(&input, &cfg, 1000)
        .contains(AlertFlags::LOW_SOC_WARN));
    assert!(engine
        .evaluate(&input, &cfg, 1059)
        .contains(AlertFlags::LOW_SOC_WARN));
    assert!(!engine
        .evaluate(&input, &cfg, 1060)
        .contains(AlertFlags::LOW_SOC_WARN));

    // A dip back into the band restarts the debounce.
    input.soc_pct = 30;
    assert!(engine
        .evaluate(&input, &cfg, 2000)
        .contains(AlertFlags::LOW_SOC_WARN));
    input.soc_pct = 56;
    assert!(engine
        .evaluate(&input, &cfg, 2100)
        .contains(AlertFlags::LOW_SOC_WARN));
    input.soc_pct = 52;
    engine.evaluate(&input, &cfg, 2150);
    input.soc_pct = 56;
    assert!(engine
        .evaluate(&input, &cfg, 2200)
        .contains(AlertFlags::LOW_SOC_WARN));
    assert!(engine
        .evaluate(&input, &cfg, 2259)
        .contains(AlertFlags::LOW_SOC_WARN));
    assert!(!engine
        .evaluate(&input, &cfg, 2260)
        .contains(AlertFlags::LOW_SOC_WARN));
}

#[test]
fn low_voltage_only_when_not_charging() {
    let cfg = Config::default();
    let mut engine = AlertEngine::new();
    let mut input = healthy();
    input.voltage_mv = 11_850;
    input.charging = true;
    let flags = engine.evaluate(&input, &cfg, 0);
    assert!(!flags.contains(AlertFlags::LOW_VOLTAGE_WARN));
    assert!(!flags.contains(AlertFlags::LOW_VOLTAGE_CRIT));

    input.charging = false;
    let flags = engine.evaluate(&input, &cfg, 1);
    assert!(flags.contains(AlertFlags::LOW_VOLTAGE_WARN));
    assert!(flags.contains(AlertFlags::LOW_VOLTAGE_CRIT));
    assert!(flags.contains(AlertFlags::CHARGE_RECOMMENDED));

    // Voltage inside hysteresis band (11,900..12,000 for crit) stays latched.
    input.voltage_mv = 11_950;
    assert!(engine
        .evaluate(&input, &cfg, 10)
        .contains(AlertFlags::LOW_VOLTAGE_CRIT));
    assert!(engine
        .evaluate(&input, &cfg, 100)
        .contains(AlertFlags::LOW_VOLTAGE_CRIT));

    // 12,250 mV is above crit + 200 mV but inside the warn hysteresis band
    // (12,200..12,400 mV): crit clears after 60 s, warn stays latched.
    input.voltage_mv = 12_250;
    assert!(engine
        .evaluate(&input, &cfg, 200)
        .contains(AlertFlags::LOW_VOLTAGE_WARN));
    assert!(engine
        .evaluate(&input, &cfg, 200)
        .contains(AlertFlags::LOW_VOLTAGE_CRIT));
    assert!(engine
        .evaluate(&input, &cfg, 259)
        .contains(AlertFlags::LOW_VOLTAGE_CRIT));
    assert!(!engine
        .evaluate(&input, &cfg, 260)
        .contains(AlertFlags::LOW_VOLTAGE_CRIT));
    assert!(engine
        .evaluate(&input, &cfg, 260)
        .contains(AlertFlags::LOW_VOLTAGE_WARN));

    // Above warn + 200 mV for 60 s clears the warn latch.
    input.voltage_mv = 12_450;
    assert!(engine
        .evaluate(&input, &cfg, 300)
        .contains(AlertFlags::LOW_VOLTAGE_WARN));
    assert!(engine
        .evaluate(&input, &cfg, 359)
        .contains(AlertFlags::LOW_VOLTAGE_WARN));
    assert!(!engine
        .evaluate(&input, &cfg, 360)
        .contains(AlertFlags::LOW_VOLTAGE_WARN));

    // A fresh critical latch clears while charging after the debounce.
    input.voltage_mv = 11_000;
    assert!(engine
        .evaluate(&input, &cfg, 400)
        .contains(AlertFlags::LOW_VOLTAGE_CRIT));
    input.voltage_mv = 14_200;
    input.charging = true;
    assert!(engine
        .evaluate(&input, &cfg, 500)
        .contains(AlertFlags::LOW_VOLTAGE_CRIT));
    assert!(!engine
        .evaluate(&input, &cfg, 560)
        .contains(AlertFlags::LOW_VOLTAGE_CRIT));
    // CHARGE_RECOMMENDED stays until a full charge while charging.
    assert!(engine
        .evaluate(&input, &cfg, 561)
        .contains(AlertFlags::CHARGE_RECOMMENDED));
    input.soc_pct = 96;
    assert!(engine
        .evaluate(&input, &cfg, 600)
        .contains(AlertFlags::CHARGE_RECOMMENDED));
    assert!(!engine
        .evaluate(&input, &cfg, 660)
        .contains(AlertFlags::CHARGE_RECOMMENDED));
}

#[test]
fn temperature_and_voltage_window_alerts() {
    let cfg = Config::default();
    let mut engine = AlertEngine::new();
    let mut input = healthy();

    input.temp_c = 61;
    assert!(engine
        .evaluate(&input, &cfg, 0)
        .contains(AlertFlags::HIGH_TEMP));
    input.temp_c = 55; // band 55..=60 stays latched
    assert!(engine
        .evaluate(&input, &cfg, 100)
        .contains(AlertFlags::HIGH_TEMP));
    input.temp_c = 54;
    assert!(engine
        .evaluate(&input, &cfg, 200)
        .contains(AlertFlags::HIGH_TEMP));
    assert!(!engine
        .evaluate(&input, &cfg, 260)
        .contains(AlertFlags::HIGH_TEMP));

    input.temp_c = -21;
    assert!(engine
        .evaluate(&input, &cfg, 300)
        .contains(AlertFlags::LOW_TEMP));
    input.temp_c = -15; // band -20..=-15 stays latched
    assert!(engine
        .evaluate(&input, &cfg, 400)
        .contains(AlertFlags::LOW_TEMP));
    input.temp_c = -14;
    engine.evaluate(&input, &cfg, 500);
    assert!(!engine
        .evaluate(&input, &cfg, 560)
        .contains(AlertFlags::LOW_TEMP));
    input.temp_c = 25;

    input.voltage_mv = 15_100;
    assert!(engine
        .evaluate(&input, &cfg, 600)
        .contains(AlertFlags::OVERVOLTAGE));
    input.voltage_mv = 14_900;
    assert!(engine
        .evaluate(&input, &cfg, 700)
        .contains(AlertFlags::OVERVOLTAGE));
    input.voltage_mv = 14_750;
    engine.evaluate(&input, &cfg, 800);
    assert!(!engine
        .evaluate(&input, &cfg, 860)
        .contains(AlertFlags::OVERVOLTAGE));

    input.voltage_mv = 10_400;
    let flags = engine.evaluate(&input, &cfg, 900);
    assert!(flags.contains(AlertFlags::DEEP_DISCHARGE));
    input.voltage_mv = 10_600;
    assert!(engine
        .evaluate(&input, &cfg, 1000)
        .contains(AlertFlags::DEEP_DISCHARGE));
    input.voltage_mv = 10_750;
    engine.evaluate(&input, &cfg, 1100);
    assert!(!engine
        .evaluate(&input, &cfg, 1160)
        .contains(AlertFlags::DEEP_DISCHARGE));
}

#[test]
fn no_full_charge_and_charge_recommended_aggregation() {
    let cfg = Config::default();
    let mut engine = AlertEngine::new();
    let mut input = healthy();
    let day = 86_400u32;
    input.now_unix = 1_700_000_000;
    input.last_full_charge_unix = input.now_unix - 15 * day;
    input.soc_pct = 80;
    let flags = engine.evaluate(&input, &cfg, 0);
    assert!(flags.contains(AlertFlags::NO_FULL_CHARGE));
    assert!(flags.contains(AlertFlags::CHARGE_RECOMMENDED));
    assert!(!flags.contains(AlertFlags::LOW_SOC_WARN));

    // Full charge clears both after the debounce.
    input.soc_pct = 96;
    assert!(engine
        .evaluate(&input, &cfg, 100)
        .contains(AlertFlags::NO_FULL_CHARGE));
    assert!(engine
        .evaluate(&input, &cfg, 159)
        .contains(AlertFlags::NO_FULL_CHARGE));
    assert!(!engine
        .evaluate(&input, &cfg, 160)
        .contains(AlertFlags::NO_FULL_CHARGE));
    // CHARGE_RECOMMENDED requires charging and SOC >= threshold.
    assert!(engine
        .evaluate(&input, &cfg, 161)
        .contains(AlertFlags::CHARGE_RECOMMENDED));
    input.charging = true;
    assert!(engine
        .evaluate(&input, &cfg, 200)
        .contains(AlertFlags::CHARGE_RECOMMENDED));
    assert!(!engine
        .evaluate(&input, &cfg, 260)
        .contains(AlertFlags::CHARGE_RECOMMENDED));

    // Never had a full charge / time invalid -> no alert.
    let mut engine = AlertEngine::new();
    input.last_full_charge_unix = 0;
    input.charging = false;
    assert!(!engine
        .evaluate(&input, &cfg, 0)
        .contains(AlertFlags::NO_FULL_CHARGE));
    input.last_full_charge_unix = 1_000;
    input.time_valid = false;
    assert!(!engine
        .evaluate(&input, &cfg, 1)
        .contains(AlertFlags::NO_FULL_CHARGE));

    // Negative balance over last 3 sessions triggers recommendation.
    let mut input = healthy();
    input.net_balance_negative = true;
    let mut engine = AlertEngine::new();
    assert!(engine
        .evaluate(&input, &cfg, 0)
        .contains(AlertFlags::CHARGE_RECOMMENDED));
    input.net_balance_negative = false;
    input.soc_pct = 96;
    input.charging = true;
    engine.evaluate(&input, &cfg, 100);
    assert!(!engine
        .evaluate(&input, &cfg, 160)
        .contains(AlertFlags::CHARGE_RECOMMENDED));
}

#[test]
fn crank_weak_latch_and_good_crank_clear() {
    let cfg = Config::default();
    let mut engine = AlertEngine::new();
    let mut input = healthy();
    input.crank_event = CrankEvent::Weak;
    assert!(engine
        .evaluate(&input, &cfg, 0)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::None;
    assert!(engine
        .evaluate(&input, &cfg, 100)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::Good;
    assert!(engine
        .evaluate(&input, &cfg, 200)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::None;
    assert!(engine
        .evaluate(&input, &cfg, 259)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    assert!(!engine
        .evaluate(&input, &cfg, 260)
        .contains(AlertFlags::CRANK_SAG_WEAK));

    // A good crank starts a 60 s clear window that idle samples do not reset.
    input.crank_event = CrankEvent::Weak;
    assert!(engine
        .evaluate(&input, &cfg, 300)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::Good;
    assert!(engine
        .evaluate(&input, &cfg, 350)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::None;
    assert!(engine
        .evaluate(&input, &cfg, 370)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::Good;
    assert!(engine
        .evaluate(&input, &cfg, 400)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::None;
    assert!(engine
        .evaluate(&input, &cfg, 409)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    assert!(!engine
        .evaluate(&input, &cfg, 410)
        .contains(AlertFlags::CRANK_SAG_WEAK));

    // A new weak crank cancels a pending good-crank clear window.
    input.crank_event = CrankEvent::Weak;
    assert!(engine
        .evaluate(&input, &cfg, 500)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::Good;
    assert!(engine
        .evaluate(&input, &cfg, 550)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::Weak;
    assert!(engine
        .evaluate(&input, &cfg, 580)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    input.crank_event = CrankEvent::None;
    assert!(engine
        .evaluate(&input, &cfg, 640)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    assert!(engine
        .evaluate(&input, &cfg, 700)
        .contains(AlertFlags::CRANK_SAG_WEAK));

    // Two weak cranks in the last five sessions also latch the alert.
    input.crank_event = CrankEvent::None;
    input.weak_cranks_in_last5 = 2;
    let flags = engine.evaluate(&input, &cfg, 800);
    assert!(flags.contains(AlertFlags::CRANK_SAG_WEAK));
    assert!(flags.contains(AlertFlags::CHARGE_RECOMMENDED));

    // A good crank cannot clear while the history still shows two weak cranks.
    input.crank_event = CrankEvent::Good;
    input.weak_cranks_in_last5 = 0;
    engine.evaluate(&input, &cfg, 900);
    assert!(engine
        .evaluate(&input, &cfg, 959)
        .contains(AlertFlags::CRANK_SAG_WEAK));
    assert!(!engine
        .evaluate(&input, &cfg, 960)
        .contains(AlertFlags::CRANK_SAG_WEAK));
}

#[test]
fn dark_current_capacity_fade_fault_and_config_alerts() {
    let cfg = Config::default();
    let mut engine = AlertEngine::new();
    let mut input = healthy();

    input.mode = Mode::Charging;
    input.dark_current_sustained = true;
    assert!(!engine
        .evaluate(&input, &cfg, 0)
        .contains(AlertFlags::HIGH_DARK_CURRENT));
    input.mode = Mode::Sleep;
    assert!(engine
        .evaluate(&input, &cfg, 1)
        .contains(AlertFlags::HIGH_DARK_CURRENT));
    input.dark_current_sustained = false;
    assert!(engine
        .evaluate(&input, &cfg, 10)
        .contains(AlertFlags::HIGH_DARK_CURRENT));
    assert!(!engine
        .evaluate(&input, &cfg, 70)
        .contains(AlertFlags::HIGH_DARK_CURRENT));

    // Capacity fade: below 60 % of 45 Ah with confidence >= 50.
    input.capacity_est_mah = 26_000;
    input.capacity_confidence_pct = 50;
    assert!(engine
        .evaluate(&input, &cfg, 100)
        .contains(AlertFlags::CAPACITY_FADE));
    input.capacity_est_mah = 26_500; // inside hysteresis (60..65 % of design)
    assert!(engine
        .evaluate(&input, &cfg, 200)
        .contains(AlertFlags::CAPACITY_FADE));
    input.capacity_confidence_pct = 49;
    assert!(engine
        .evaluate(&input, &cfg, 300)
        .contains(AlertFlags::CAPACITY_FADE));
    assert!(!engine
        .evaluate(&input, &cfg, 360)
        .contains(AlertFlags::CAPACITY_FADE));

    // Sensor fault latches until 60 s of valid samples.
    input.sensor_fault = true;
    let flags = engine.evaluate(&input, &cfg, 400);
    assert!(flags.contains(AlertFlags::SENSOR_FAULT));
    assert!(flags.has_critical());
    input.sensor_fault = false;
    assert!(engine
        .evaluate(&input, &cfg, 500)
        .contains(AlertFlags::SENSOR_FAULT));
    assert!(!engine
        .evaluate(&input, &cfg, 560)
        .contains(AlertFlags::SENSOR_FAULT));

    input.config_error = true;
    assert!(engine
        .evaluate(&input, &cfg, 600)
        .contains(AlertFlags::CONFIG_ERROR));
    input.config_error = false;
    assert!(engine
        .evaluate(&input, &cfg, 700)
        .contains(AlertFlags::CONFIG_ERROR));
    assert!(!engine
        .evaluate(&input, &cfg, 760)
        .contains(AlertFlags::CONFIG_ERROR));

    input.gauge_unconfigured = true;
    assert!(engine
        .evaluate(&input, &cfg, 800)
        .contains(AlertFlags::GAUGE_UNCONFIGURED));
    input.gauge_unconfigured = false;
    assert!(engine
        .evaluate(&input, &cfg, 900)
        .contains(AlertFlags::GAUGE_UNCONFIGURED));
    assert!(!engine
        .evaluate(&input, &cfg, 960)
        .contains(AlertFlags::GAUGE_UNCONFIGURED));
}

#[test]
fn restore_and_dark_current_hysteresis_helper() {
    let cfg = Config::default();
    let mut engine = AlertEngine::new();
    engine.restore(AlertFlags::LOW_SOC_WARN);
    assert_eq!(engine.flags(), AlertFlags::LOW_SOC_WARN);
    engine.clear_all();
    assert!(engine.flags().is_empty());

    // 150 mA threshold, latched release below 70 % (105 mA).
    assert!(dark_current_tripped(151, &cfg, false));
    assert!(!dark_current_tripped(150, &cfg, false));
    assert!(!dark_current_tripped(-149, &cfg, false));
    assert!(dark_current_tripped(-160, &cfg, false));
    assert!(dark_current_tripped(106, &cfg, true));
    assert!(!dark_current_tripped(105, &cfg, true));
}
