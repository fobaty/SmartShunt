//! Host tests for configuration validation, slot CRC fallback and state records.

use smartshunt_core::config::*;
use smartshunt_core::protocol::{AlertFlags, StatusBits};
use smartshunt_core::session::{SessionAccumulator, SessionFlags, SessionLog, SessionRecord};
use smartshunt_core::storage::*;
use smartshunt_core::time::Clock;

#[test]
fn defaults_validate_and_round_trip_json() {
    let cfg = Config::default();
    assert!(cfg.validate().is_ok());
    let json = serde_json::to_string(&cfg).unwrap();
    let parsed: Config = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, cfg);
    // Calibration gain keeps its documented precision.
    assert!((parsed.calibration.cc_gain - 19.072).abs() < 1e-5);
    assert_eq!(parsed.calibration.cc_delta, 22_709_780);
    assert_eq!(parsed.calibration.voltage_divider, 20_800);
    assert_eq!(parsed.battery.design_capacity_mah, 45_000);
    assert_eq!(parsed.shunt.resistance_uohm, 250);
    assert_eq!(parsed.thresholds.sleep_poll_s, 60);
    assert_eq!(parsed.sessions.retention, 16);
    assert_eq!(parsed.device.name, "SmartShunt");
    assert!(parsed.device.pin_set);
    assert!(parsed.device.config_locked);
}

#[test]
fn validation_rejects_key_invariants() {
    let base = Config::default();

    let mut cfg = base.clone();
    cfg.schema_version = 2;
    assert_eq!(cfg.validate().unwrap_err().field, "schema_version");

    let mut cfg = base.clone();
    cfg.battery.cells_series = 0;
    assert_eq!(cfg.validate().unwrap_err().field, "battery.cells_series");

    let mut cfg = base.clone();
    cfg.battery.design_capacity_mah = 19_999;
    assert_eq!(
        cfg.validate().unwrap_err().field,
        "battery.design_capacity_mah"
    );

    let mut cfg = base.clone();
    cfg.shunt.resistance_uohm = 49;
    assert_eq!(cfg.validate().unwrap_err().field, "shunt.resistance_uohm");

    let mut cfg = base.clone();
    cfg.thresholds.chg_off_ma = 501;
    assert_eq!(cfg.validate().unwrap_err().field, "thresholds.chg_off_ma");

    let mut cfg = base.clone();
    cfg.thresholds.dsg_off_ma = 301;
    assert_eq!(cfg.validate().unwrap_err().field, "thresholds.dsg_off_ma");

    let mut cfg = base.clone();
    cfg.thresholds.sleep_poll_s = 29;
    assert_eq!(cfg.validate().unwrap_err().field, "thresholds.sleep_poll_s");

    let mut cfg = base.clone();
    cfg.thresholds.sleep_poll_s = 301;
    assert_eq!(cfg.validate().unwrap_err().field, "thresholds.sleep_poll_s");

    // Power-gated boards may poll externally with any non-zero interval.
    let mut cfg = base.clone();
    cfg.power.power_gated = true;
    cfg.thresholds.sleep_poll_s = 0;
    assert_eq!(cfg.validate().unwrap_err().field, "thresholds.sleep_poll_s");
    cfg.thresholds.sleep_poll_s = 5;
    assert!(cfg.validate().is_ok());

    let mut cfg = base.clone();
    cfg.sessions.retention = 7;
    assert_eq!(cfg.validate().unwrap_err().field, "sessions.retention");
    cfg.sessions.retention = 33;
    assert_eq!(cfg.validate().unwrap_err().field, "sessions.retention");

    let mut cfg = base.clone();
    cfg.alerts.soc_crit_pct = 50;
    assert_eq!(cfg.validate().unwrap_err().field, "alerts.soc_crit_pct");

    let mut cfg = base.clone();
    cfg.alerts.voltage_crit_mv = 12_200;
    assert_eq!(cfg.validate().unwrap_err().field, "alerts.voltage_crit_mv");

    let mut cfg = base.clone();
    cfg.alerts.overvoltage_mv = 14_000;
    assert_eq!(cfg.validate().unwrap_err().field, "alerts.overvoltage_mv");

    let mut cfg = base.clone();
    cfg.device.name = String::new();
    assert_eq!(cfg.validate().unwrap_err().field, "device.name");

    let mut cfg = base.clone();
    cfg.calibration.cc_gain = 0.0;
    assert_eq!(cfg.validate().unwrap_err().field, "calibration.cc_gain");

    let mut cfg = base.clone();
    cfg.calibration.voltage_divider = 500;
    assert_eq!(
        cfg.validate().unwrap_err().field,
        "calibration.voltage_divider"
    );
}

#[test]
fn set_config_cannot_change_calibration_or_pin_flag() {
    let current = Config::default();
    let mut updated = current.clone();
    updated.thresholds.sleep_poll_s = 120;
    assert!(updated.validate_update(&current).is_ok());

    let mut bad = current.clone();
    bad.calibration.cc_gain = 20.0;
    assert_eq!(
        bad.validate_update(&current).unwrap_err().field,
        "calibration"
    );

    let mut bad = current.clone();
    bad.device.pin_set = false;
    assert_eq!(
        bad.validate_update(&current).unwrap_err().field,
        "device.pin_set"
    );
}

#[test]
fn config_slots_round_trip_and_fallback() {
    let mut cfg = Config::default();
    cfg.thresholds.sleep_poll_s = 90;
    let slot_a = encode_config_slot(5, &cfg).unwrap();
    let decoded = decode_config_slot(&slot_a).unwrap();
    assert_eq!(decoded.seq, 5);
    assert_eq!(decoded.config, cfg);

    // Newer sequence wins.
    cfg.thresholds.sleep_poll_s = 120;
    let slot_b = encode_config_slot(6, &cfg).unwrap();
    let sel = select_config(Some(&slot_a), Some(&slot_b));
    assert_eq!(sel.config.thresholds.sleep_poll_s, 120);
    assert_eq!(sel.seq, 6);
    assert!(sel.a_valid && sel.b_valid && !sel.from_default);

    // Corrupted copy falls back to the other slot.
    let mut corrupt = slot_b.clone();
    let mid = corrupt.len() - 10;
    corrupt[mid] ^= 0x01;
    assert_eq!(
        decode_config_slot(&corrupt).unwrap_err(),
        StorageError::CrcMismatch
    );
    let sel = select_config(Some(&slot_a), Some(&corrupt));
    assert_eq!(sel.config.thresholds.sleep_poll_s, 90);
    assert_eq!(sel.seq, 5);
    assert!(sel.a_valid && !sel.b_valid && !sel.from_default);

    // Both invalid -> defaults with CONFIG_ERROR signal.
    let sel = select_config(Some(&corrupt), Some(b"garbage"));
    assert!(sel.from_default);
    assert_eq!(sel.config, Config::default());
    assert!(!sel.a_valid && !sel.b_valid);

    // Truncated and bad magic.
    assert_eq!(
        decode_config_slot(&slot_a[..10]).unwrap_err(),
        StorageError::InvalidLength
    );
    let mut bad_magic = slot_a.clone();
    bad_magic[0] = 0;
    assert_eq!(
        decode_config_slot(&bad_magic).unwrap_err(),
        StorageError::InvalidMagic
    );
}

#[test]
fn device_state_round_trip_and_crc() {
    let state = DeviceState {
        time_valid: true,
        sleep_remaining_mah: 31_500,
        baseline_ma: -180,
        baseline_mv: 12_450,
        last_alert_flags: AlertFlags::LOW_SOC_WARN.bits(),
        unix_offset_s: 1_700_000_000,
        last_full_charge_unix: 1_699_900_000,
        capacity_est_mah: 43_200,
        capacity_confidence_pct: 75,
        dark_start_rtc_s: 1_600_000,
        capacity_ema_valid: true,
        capacity_sample_count: 3,
        capacity_last_sample_unix: 1_699_800_000,
        sleep_start_rtc_s: 1_650_000,
        last_alert_rtc_s: 1_600_100,
        last_wake_reason: 1,
        open_session_id: 42,
        session_open: true,
        baseline_rtc_s: 1_600_500,
        capacity_decay_unix: 1_699_800_000,
    };
    let bytes = state.encode();
    assert_eq!(bytes.len(), STATE_LEN);
    assert_eq!(DeviceState::decode(&bytes).unwrap(), state);

    let mut corrupt = bytes;
    corrupt[20] ^= 0x80;
    assert_eq!(
        DeviceState::decode(&corrupt).unwrap_err(),
        StorageError::CrcMismatch
    );
    assert_eq!(
        DeviceState::decode(&bytes[..STATE_LEN - 1]).unwrap_err(),
        StorageError::InvalidLength
    );
}

#[test]
fn session_log_storage_round_trip() {
    let mut log = SessionLog::new(8);
    for id in 1..=10u32 {
        let mut acc =
            SessionAccumulator::start(id, 0, Some(1_700_000_000 + id * 1000), 80, 12_600, 20);
        acc.sample(
            3_600_000,
            if id % 2 == 0 { 1000 } else { -500 },
            12_400,
            70,
            22,
        );
        let record = acc.close(Some(1_700_003_600 + id * 1000));
        log.push(record);
    }
    // Retention 8: ids 3..=10 remain, oldest first.
    assert_eq!(log.len(), 8);
    assert_eq!(log.get(0).unwrap().session_id, 3);
    assert_eq!(log.last().unwrap().session_id, 10);
    assert_eq!(log.next_id(), 11);

    let bytes = encode_session_log(&log);
    let restored = decode_session_log(&bytes).unwrap();
    assert_eq!(restored.len(), 8);
    assert_eq!(restored.retention(), 8);
    assert_eq!(restored.next_id(), 11);
    for i in 0..8 {
        assert_eq!(restored.get(i), log.get(i));
    }

    let mut corrupt = bytes.clone();
    corrupt[14] ^= 0x55;
    assert_eq!(
        decode_session_log(&corrupt).unwrap_err(),
        StorageError::CrcMismatch
    );
    assert_eq!(
        decode_session_log(&bytes[..bytes.len() - 1]).unwrap_err(),
        StorageError::InvalidLength
    );
}

#[test]
fn clock_sync_and_flags() {
    let mut clock = Clock::new();
    assert!(!clock.is_valid());
    assert_eq!(clock.now_unix(100), None);
    clock.sync(1_700_000_000, 100);
    assert!(clock.is_valid());
    assert_eq!(clock.offset(), 1_699_999_900);
    assert_eq!(clock.now_unix(100), Some(1_700_000_000));
    assert_eq!(clock.now_unix(160), Some(1_700_000_060));

    let restored = Clock::restore(clock.offset(), true);
    assert_eq!(restored.now_unix(100), Some(1_700_000_000));

    // Bits used by session records stay consistent.
    let flags = SessionFlags::TIME_VALID | SessionFlags::ENDED_BY_SLEEP_DELTA;
    assert!(flags.contains(SessionFlags::TIME_VALID));
    assert_eq!(SessionFlags::from_bits(flags.bits()), flags);
    let rec = SessionRecord::EMPTY;
    assert_eq!(rec.session_id, 0);
    let _ = StatusBits::CONFIG_VALID;
}
