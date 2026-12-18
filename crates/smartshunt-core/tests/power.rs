//! Power mode state machine, SLEEP wake policy and cranking detection tests.

use smartshunt_core::config::Config;
use smartshunt_core::power::*;
use smartshunt_core::protocol::Mode;

fn input(now_ms: u64, current_ma: i32) -> PowerInput {
    PowerInput {
        now_ms,
        current_ma,
        voltage_mv: 12_800,
        ignition: false,
        ble_connected: false,
        sensor_fault: false,
        config_error: false,
    }
}

#[test]
fn boot_goes_to_sleep_when_quiet() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    assert_eq!(pc.step(input(0, 0), &cfg), Mode::Boot);
    assert_eq!(pc.step(input(59_000, 0), &cfg), Mode::Boot);
    assert_eq!(pc.step(input(60_000, 0), &cfg), Mode::Sleep);
    assert_eq!(pc.mode(), Mode::Sleep);
}

#[test]
fn boot_classifies_charging_with_debounce() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    assert_eq!(pc.step(input(0, 1_000), &cfg), Mode::Boot);
    assert_eq!(pc.step(input(2_999, 1_000), &cfg), Mode::Boot);
    assert_eq!(pc.step(input(3_000, 1_000), &cfg), Mode::Charging);
    assert_eq!(pc.mode_since_ms(), 3_000);
}

#[test]
fn boot_alternate_charge_condition_and_ignition() {
    let cfg = Config::default();
    // Above charge voltage with half the charge threshold is enough.
    let mut pc = PowerController::new(0);
    let mut sample = input(0, 300);
    sample.voltage_mv = 14_500;
    assert_eq!(pc.step(sample, &cfg), Mode::Boot);
    sample.now_ms = 3_000;
    assert_eq!(pc.step(sample, &cfg), Mode::Charging);

    // Ignition immediately classifies as DISCHARGING even without current.
    let mut pc = PowerController::new(0);
    let mut sample = input(0, 0);
    sample.ignition = true;
    assert_eq!(pc.step(sample, &cfg), Mode::Discharging);
}

#[test]
fn boot_debounces_discharge() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    assert_eq!(pc.step(input(0, -500), &cfg), Mode::Boot);
    assert_eq!(pc.step(input(1_000, 0), &cfg), Mode::Boot);
    assert_eq!(pc.step(input(2_000, -500), &cfg), Mode::Boot);
    assert_eq!(pc.step(input(4_999, -500), &cfg), Mode::Boot);
    assert_eq!(pc.step(input(5_000, -500), &cfg), Mode::Discharging);
}

#[test]
fn charging_to_settling_to_sleep() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    pc.step(input(0, 2_000), &cfg);
    assert_eq!(pc.step(input(3_000, 2_000), &cfg), Mode::Charging);

    // Charge stopped: hold for post_charge_hold_s (120 s) before settling.
    assert_eq!(pc.step(input(4_000, 100), &cfg), Mode::Charging);
    assert_eq!(pc.step(input(123_999, 100), &cfg), Mode::Charging);
    assert_eq!(pc.step(input(124_000, 100), &cfg), Mode::Settling);

    // Settling needs settle_s (60 s), |I| < sleep_max, and no BLE.
    assert_eq!(pc.step(input(124_001, 0), &cfg), Mode::Settling);
    assert_eq!(pc.step(input(183_999, 0), &cfg), Mode::Settling);
    assert_eq!(pc.step(input(184_000, 0), &cfg), Mode::Sleep);
}

#[test]
fn charging_with_ignition_does_not_settle() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    pc.step(input(0, 2_000), &cfg);
    assert_eq!(pc.step(input(3_000, 2_000), &cfg), Mode::Charging);
    let mut sample = input(4_000, 100);
    sample.ignition = true;
    assert_eq!(pc.step(sample, &cfg), Mode::Charging);
    sample.now_ms = 200_000;
    assert_eq!(pc.step(sample, &cfg), Mode::Charging);
}

#[test]
fn charging_can_flip_to_discharging_and_back() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    pc.step(input(0, 2_000), &cfg);
    assert_eq!(pc.step(input(3_000, 2_000), &cfg), Mode::Charging);
    assert_eq!(pc.step(input(4_000, -500), &cfg), Mode::Charging);
    assert_eq!(pc.step(input(6_999, -500), &cfg), Mode::Charging);
    assert_eq!(pc.step(input(7_000, -500), &cfg), Mode::Discharging);
    assert_eq!(pc.step(input(8_000, 1_000), &cfg), Mode::Discharging);
    assert_eq!(pc.step(input(11_000, 1_000), &cfg), Mode::Charging);
}

#[test]
fn discharging_debounced_end_and_charge_return() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    let mut sample = input(0, 0);
    sample.ignition = true;
    assert_eq!(pc.step(sample, &cfg), Mode::Discharging);
    // Ignition off, current decays above -dsg_off (100 mA) for settle_s.
    let mut sample = input(1_000, -50);
    assert_eq!(pc.step(sample, &cfg), Mode::Discharging);
    sample.now_ms = 60_999;
    assert_eq!(pc.step(sample, &cfg), Mode::Discharging);
    sample.now_ms = 61_000;
    assert_eq!(pc.step(sample, &cfg), Mode::Settling);

    // Activity returns from SETTLING after debounce.
    let mut sample = input(62_000, -1_000);
    assert_eq!(pc.step(sample, &cfg), Mode::Settling);
    sample.now_ms = 65_000;
    assert_eq!(pc.step(sample, &cfg), Mode::Discharging);

    let mut sample = input(66_000, 1_000);
    assert_eq!(pc.step(sample, &cfg), Mode::Discharging);
    sample.now_ms = 69_000;
    assert_eq!(pc.step(sample, &cfg), Mode::Charging);
}

#[test]
fn settling_does_not_sleep_while_ble_connected() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    pc.step(input(0, 2_000), &cfg);
    pc.step(input(3_000, 2_000), &cfg);
    pc.step(input(4_000, 100), &cfg);
    assert_eq!(pc.step(input(124_000, 100), &cfg), Mode::Settling);
    let mut sample = input(200_000, 0);
    sample.ble_connected = true;
    assert_eq!(pc.step(sample, &cfg), Mode::Settling);
    sample.ble_connected = false;
    sample.now_ms = 200_100;
    assert_eq!(pc.step(sample, &cfg), Mode::Sleep);
}

#[test]
fn wake_classifies_or_times_out() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    pc.force_mode(Mode::Wake, 0);
    let mut sample = input(0, 0);
    sample.ble_connected = true;
    assert_eq!(pc.step(sample, &cfg), Mode::Wake);
    sample.now_ms = 20_000;
    assert_eq!(pc.step(sample, &cfg), Mode::Wake);
    sample.ble_connected = false;
    assert_eq!(pc.step(sample, &cfg), Mode::Sleep);

    // Wake with discharge classifies as DISCHARGING.
    let mut pc = PowerController::new(0);
    pc.force_mode(Mode::Wake, 0);
    assert_eq!(pc.step(input(0, -1_000), &cfg), Mode::Wake);
    assert_eq!(pc.step(input(3_000, -1_000), &cfg), Mode::Discharging);
}

#[test]
fn fault_overrides_and_recovers_to_wake() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    pc.step(input(0, 0), &cfg);
    let mut sample = input(1_000, 0);
    sample.sensor_fault = true;
    assert_eq!(pc.step(sample, &cfg), Mode::Fault);
    sample.now_ms = 2_000;
    assert_eq!(pc.step(sample, &cfg), Mode::Fault);
    sample.sensor_fault = false;
    assert_eq!(pc.step(sample, &cfg), Mode::Wake);

    let mut pc = PowerController::new(0);
    let mut sample = input(0, 0);
    sample.config_error = true;
    assert_eq!(pc.step(sample, &cfg), Mode::Fault);
}

#[test]
fn sleep_mode_is_sticky_for_step() {
    let cfg = Config::default();
    let mut pc = PowerController::new(0);
    pc.force_mode(Mode::Sleep, 0);
    assert_eq!(pc.step(input(60_000, 5_000), &cfg), Mode::Sleep);
}

#[test]
fn baseline_wake_decision_and_adaptation() {
    let cfg = Config::default();
    let baseline = Baseline::new(-150, 12_500);
    assert!(!baseline.wake_decision(-100, 12_500, &cfg).wake);
    assert_eq!(
        baseline.wake_decision(200, 12_500, &cfg),
        WakeDecision {
            wake: true,
            reason: WakeReason::CurrentStep
        }
    );
    assert_eq!(
        baseline.wake_decision(0, 12_300, &cfg),
        WakeDecision {
            wake: true,
            reason: WakeReason::VoltageStep
        }
    );
    assert_eq!(
        baseline.wake_decision(600, 12_500, &cfg),
        WakeDecision {
            wake: true,
            reason: WakeReason::Charge
        }
    );
    assert_eq!(
        baseline.wake_decision(-350, 12_500, &cfg),
        WakeDecision {
            wake: true,
            reason: WakeReason::Discharge
        }
    );
    assert_eq!(
        baseline.wake_decision(-1_500, 12_500, &cfg),
        WakeDecision {
            wake: true,
            reason: WakeReason::Discharge
        }
    );
    // Absolute over-current takes precedence over the step magnitude.
    assert_eq!(
        baseline.wake_decision(1_200, 12_500, &cfg),
        WakeDecision {
            wake: true,
            reason: WakeReason::Charge
        }
    );
    // 200 mV delta is inclusive.
    assert!(baseline.wake_decision(-150, 12_700, &cfg).wake);
    assert!(!baseline.wake_decision(-150, 12_699, &cfg).wake);

    let mut adapted = Baseline::new(-160, 12_500);
    adapted.adapt(-152, 12_600);
    assert_eq!(adapted.current_ma, -159);
    assert_eq!(adapted.voltage_mv, 12_512);
}

#[test]
fn crank_detector_events_and_cooldown() {
    let cfg = Config::default();
    let mut detector = CrankDetector::new();

    // Current threshold pulse lasting 1 s.
    assert_eq!(detector.update(0, -25_000, 12_000, false, &cfg), None);
    assert!(detector.is_active());
    let outcome = detector.update(1_000, 0, 12_000, false, &cfg).unwrap();
    assert_eq!(outcome.duration_ms, 1_000);
    assert_eq!(outcome.min_voltage_mv, 12_000);
    assert!(!outcome.weak);
    assert!(!outcome.saturated);
    assert!(!detector.is_active());

    // Voltage sag pulse, then a second pulse ignored by the 10 s cooldown.
    assert_eq!(detector.update(20_000, -500, 9_800, false, &cfg), None);
    assert_eq!(
        detector
            .update(21_000, 0, 12_500, false, &cfg)
            .unwrap()
            .min_voltage_mv,
        9_800
    );
    assert_eq!(detector.update(22_000, -25_000, 9_300, false, &cfg), None);
    assert!(!detector.is_active());
    assert_eq!(detector.update(23_000, 0, 12_500, false, &cfg), None);

    // After the cooldown a weak crank is reported.
    assert_eq!(detector.update(31_000, -25_000, 9_300, false, &cfg), None);
    let outcome = detector.update(32_000, 0, 12_500, false, &cfg).unwrap();
    assert!(outcome.weak);
    assert_eq!(outcome.min_voltage_mv, 9_300);
}

#[test]
fn crank_detector_saturation_and_duration_bounds() {
    let cfg = Config::default();
    let mut detector = CrankDetector::new();
    // Saturated BQ reading with modest actual current still qualifies.
    assert_eq!(detector.update(0, -5_000, 11_000, true, &cfg), None);
    let outcome = detector.update(1_000, 0, 11_000, false, &cfg).unwrap();
    assert!(outcome.saturated);

    // Too long to be a cranking pulse (>5 s) -> rejected, cooldown applies.
    let mut detector = CrankDetector::new();
    assert_eq!(detector.update(0, -25_000, 12_000, false, &cfg), None);
    assert_eq!(detector.update(6_000, 0, 12_000, false, &cfg), None);
    // Retrying inside the 10 s cooldown is ignored as well.
    assert_eq!(detector.update(7_000, -25_000, 12_000, false, &cfg), None);
    assert!(!detector.is_active());
}
