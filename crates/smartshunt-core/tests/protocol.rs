//! Host tests for telemetry encoding, framing/reassembly and JSON commands.

use smartshunt_core::config::Config;
use smartshunt_core::protocol::*;

#[test]
fn crc32_known_vectors() {
    assert_eq!(crc32_ieee(b""), 0x0000_0000);
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    assert_eq!(
        crc32_ieee(b"The quick brown fox jumps over the lazy dog"),
        0x414F_A339
    );
}

#[test]
fn telemetry_round_trip_and_offsets() {
    let telemetry = Telemetry {
        mode: Mode::Discharging,
        alert_flags: AlertFlags::LOW_SOC_WARN | AlertFlags::CHARGE_RECOMMENDED,
        gauge_flags: 0x1234,
        temperature_dc: -55,
        voltage_mv: 12_345,
        soc_pct: 62,
        status_bits: StatusBits::SESSION_ACTIVE | StatusBits::TIME_SYNCED,
        current_ma: -12_345,
        avg_current_ma: 678,
        remaining_capacity_mah: 27_900,
        full_charge_capacity_mah: 44_000,
        design_capacity_mah: 45_000,
        capacity_est_mah: 43_500,
        capacity_confidence_pct: 75,
        cranking_count: 2,
        qmax_mah: 45_000,
        seq: 0xBEEF,
        uptime_s: 86_400,
        unix_time_s: 1_700_000_000,
        session_id: 42,
        session_charged_mah: 12_500,
        session_discharged_mah: 3_400,
        session_duration_s: 3_600,
    };
    let bytes = telemetry.encode();
    assert_eq!(bytes.len(), TELEMETRY_LEN);
    assert_eq!(bytes.len(), 60);
    assert_eq!(bytes[0], 1);
    assert_eq!(bytes[1], 2);
    assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 12_345);
    assert_eq!(
        i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
        -12_345
    );
    assert_eq!(bytes[34], 0);
    assert_eq!(bytes[35], 0);
    assert_eq!(Telemetry::decode(&bytes).unwrap(), telemetry);
}

#[test]
fn telemetry_rejects_bad_frames() {
    let mut bytes = [0u8; TELEMETRY_LEN];
    assert_eq!(
        Telemetry::decode(&bytes[..TELEMETRY_LEN - 1]).unwrap_err(),
        ProtocolError::InvalidLength
    );
    assert_eq!(
        Telemetry::decode(&bytes).unwrap_err(),
        ProtocolError::UnsupportedVersion
    );
    bytes[0] = 1;
    bytes[1] = 9;
    assert_eq!(
        Telemetry::decode(&bytes).unwrap_err(),
        ProtocolError::InvalidArgument
    );
}

#[test]
fn alert_and_mode_helpers() {
    let flags = AlertFlags::LOW_SOC_CRIT | AlertFlags::SENSOR_FAULT;
    assert!(flags.has_critical());
    assert!(flags.contains(AlertFlags::LOW_SOC_CRIT));
    assert_eq!(
        flags.newly_set(AlertFlags::LOW_SOC_CRIT).bits(),
        AlertFlags::SENSOR_FAULT.bits()
    );
    assert_eq!(
        (AlertFlags::LOW_SOC_WARN | AlertFlags::DEEP_DISCHARGE)
            .changed(AlertFlags::LOW_SOC_WARN)
            .bits(),
        AlertFlags::DEEP_DISCHARGE.bits()
    );
    assert_eq!(Mode::from_u8(4), Some(Mode::Sleep));
    assert_eq!(Mode::from_u8(7), None);
    assert!(!Mode::Sleep.is_active());
    assert!(Mode::Charging.is_active());
}

#[test]
fn device_info_round_trip() {
    let info = DeviceInfo {
        fw_major: 0,
        fw_minor: 1,
        fw_patch: 2,
        hw_rev: 3,
        bq_device_type: 0x0421,
        bq_fw_version: 0x0100,
        boot_reason: BootReason::IgnitionGpio,
        reset_reason: 5,
        uptime_s: 1234,
        unix_time_s: 1_700_000_000,
        config_version: 7,
        session_count: 16,
        max_sessions: 16,
        capabilities: Capabilities::POWER_GATED,
        device_uid: [1, 2, 3, 4, 5, 6, 7, 8],
    };
    let bytes = info.encode();
    assert_eq!(bytes.len(), DEVICE_INFO_LEN);
    assert_eq!(bytes[0], 1);
    assert_eq!(bytes[10], 2);
    assert_eq!(DeviceInfo::decode(&bytes).unwrap(), info);
    assert_eq!(
        DeviceInfo::decode(&bytes[..31]).unwrap_err(),
        ProtocolError::InvalidLength
    );
}

#[test]
fn frame_header_and_example_layout() {
    let payload = br#"{"op":"time_sync","unix_time":1700000000}"#;
    assert_eq!(payload.len(), 41);
    let mut out = [0u8; 64];
    let n = encode_chunk(payload, 0, 1, FrameType::Request, 247, &mut out).unwrap();
    assert_eq!(n, 12 + 41);
    assert_eq!(out[0], 1);
    assert_eq!(out[1], 0);
    assert_eq!(out[2], 1);
    assert_eq!(out[3], 0);
    assert_eq!(u16::from_le_bytes([out[4], out[5]]), 0);
    assert_eq!(u16::from_le_bytes([out[6], out[7]]), 41);
    assert_eq!(
        u32::from_le_bytes([out[8], out[9], out[10], out[11]]),
        crc32_ieee(payload)
    );
    assert_eq!(&out[12..n], payload);
}

fn round_trip_fragmented(payload: &[u8], mtu: u16) {
    let mut assembler = Assembler::new();
    let mut out = [0u8; 512];
    let mut offset = 0;
    let mut now = 0u64;
    let capacity = chunk_capacity(mtu);
    assert!(capacity > 0);
    let mut completed = false;
    while offset < payload.len() {
        let n = encode_chunk(payload, offset, 9, FrameType::Response, mtu, &mut out).unwrap();
        let header = FrameHeader::decode(&out[..n]).unwrap();
        assert_eq!(header.msg_id, 9);
        assert_eq!(header.frame_type, FrameType::Response);
        assert_eq!(header.offset as usize, offset);
        assert_eq!(header.total_len as usize, payload.len());
        now += 1;
        match assembler.push(&header, &out[12..n], now).unwrap() {
            Some(complete) => {
                completed = true;
                assert_eq!(complete, payload);
                assert_eq!(assembler.message_id(), 9);
            }
            None => assert!(!completed),
        }
        offset += capacity;
    }
    assert!(completed);
    assert!(!assembler.is_active());
}

#[test]
fn chunk_capacity_respects_mtu() {
    assert_eq!(chunk_capacity(23), 8);
    assert_eq!(chunk_capacity(247), 232);
    assert_eq!(chunk_capacity(15), 0);
}

#[test]
fn fragmentation_round_trips_edge_sizes() {
    round_trip_fragmented(b"x", 23);
    round_trip_fragmented(&[0xAB; 232], 247);
    round_trip_fragmented(&[0x5A; 233], 247);
    let max = vec![0x3C; MAX_PAYLOAD];
    round_trip_fragmented(&max, 247);
    round_trip_fragmented(&max, 23);
}

#[test]
fn frame_errors_are_detected() {
    let short = vec![7u8; 100];
    let mut out = [0u8; 300];

    // Corrupted payload byte must fail CRC once the single chunk completes.
    let mut assembler = Assembler::new();
    let n = encode_chunk(&short, 0, 1, FrameType::Request, 247, &mut out).unwrap();
    let header = FrameHeader::decode(&out[..n]).unwrap();
    let mut chunk = [0u8; 100];
    chunk.copy_from_slice(&out[12..n]);
    chunk[0] ^= 0xFF;
    assert_eq!(
        assembler.push(&header, &chunk, 0).unwrap_err(),
        ProtocolError::CrcMismatch
    );
    // Assembler resets after a CRC failure and is reusable.
    assert!(!assembler.is_active());

    // Chunk metadata mismatch against an active message.
    let payload = vec![7u8; 600];
    let n = encode_chunk(&payload, 0, 2, FrameType::Request, 247, &mut out).unwrap();
    let h1 = FrameHeader::decode(&out[..n]).unwrap();
    assert_eq!(assembler.push(&h1, &out[12..n], 0).unwrap(), None);
    let n_other = encode_chunk(&payload, 232, 3, FrameType::Request, 247, &mut out).unwrap();
    let h_other = FrameHeader::decode(&out[..n_other]).unwrap();
    assert_eq!(
        assembler.push(&h_other, &out[12..n_other], 10).unwrap_err(),
        ProtocolError::MessageMismatch
    );
    assembler.reset();

    // Out-of-order chunk.
    let n1 = encode_chunk(&payload, 0, 2, FrameType::Request, 247, &mut out).unwrap();
    let h1 = FrameHeader::decode(&out[..n1]).unwrap();
    assert_eq!(assembler.push(&h1, &out[12..n1], 0).unwrap(), None);
    let n2 = encode_chunk(&payload, 464, 2, FrameType::Request, 247, &mut out).unwrap();
    let h2 = FrameHeader::decode(&out[..n2]).unwrap();
    assert_eq!(
        assembler.push(&h2, &out[12..n2], 10).unwrap_err(),
        ProtocolError::OffsetMismatch
    );

    // Incomplete message times out after 5 s.
    let mut assembler = Assembler::new();
    let n1 = encode_chunk(&payload, 0, 3, FrameType::Request, 247, &mut out).unwrap();
    let h1 = FrameHeader::decode(&out[..n1]).unwrap();
    assert_eq!(assembler.push(&h1, &out[12..n1], 1000).unwrap(), None);
    assert!(assembler.is_active());
    let n2 = encode_chunk(&payload, 232, 3, FrameType::Request, 247, &mut out).unwrap();
    let h2 = FrameHeader::decode(&out[..n2]).unwrap();
    assert_eq!(
        assembler.push(&h2, &out[12..n2], 6000).unwrap_err(),
        ProtocolError::Timeout
    );
}

#[test]
fn frame_rejects_oversized_and_empty_payloads() {
    let mut out = [0u8; 64];
    assert_eq!(
        encode_chunk(&[], 0, 1, FrameType::Request, 247, &mut out).unwrap_err(),
        ProtocolError::PayloadTooLarge
    );
    let big = vec![0u8; MAX_PAYLOAD + 1];
    assert_eq!(
        encode_chunk(&big, 0, 1, FrameType::Request, 247, &mut out).unwrap_err(),
        ProtocolError::PayloadTooLarge
    );
    let header = FrameHeader {
        frame_type: FrameType::Request,
        msg_id: 1,
        flags: 0,
        offset: 0,
        total_len: MAX_PAYLOAD as u16 + 1,
        crc32: 0,
    };
    assert_eq!(
        Assembler::new().push(&header, &[1], 0).unwrap_err(),
        ProtocolError::PayloadTooLarge
    );
}

#[test]
fn parse_all_command_shapes() {
    let cfg = Config::default();
    let cfg_json = serde_json::to_string(&cfg).unwrap();

    let samples = [
        r#"{"op":"ping"}"#.to_string(),
        r#"{"op":"get_config"}"#.to_string(),
        format!(r#"{{"op":"set_config","config":{cfg_json}}}"#),
        r#"{"op":"get_sessions","from_id":0,"limit":8}"#.to_string(),
        r#"{"op":"get_sessions"}"#.to_string(),
        r#"{"op":"clear_sessions","confirm":true}"#.to_string(),
        r#"{"op":"time_sync","unix_time":1700000000}"#.to_string(),
        r#"{"op":"apply_gauge_config","confirm":true,"fields":["battery","shunt","calibration"]}"#
            .to_string(),
        r#"{"op":"calibrate","kind":"voltage","reference_mv":12345}"#.to_string(),
        r#"{"op":"calibrate","kind":"current_gain","reference_ma":5000}"#.to_string(),
        r#"{"op":"calibrate","kind":"current_zero"}"#.to_string(),
        r#"{"op":"read_gauge_raw"}"#.to_string(),
        r#"{"op":"read_gauge_df","subclass":64,"offset":0,"length":32}"#.to_string(),
        r#"{"op":"read_gauge_info"}"#.to_string(),
        r#"{"op":"change_pin","old_pin":"123456","new_pin":"654321"}"#.to_string(),
        r#"{"op":"unlock","pin":"123456"}"#.to_string(),
        r#"{"op":"reboot","confirm":true}"#.to_string(),
        r#"{"op":"factory_reset","confirm":true,"keep_bonds":false}"#.to_string(),
        r#"{"op":"dfu_enter"}"#.to_string(),
    ];
    for sample in &samples {
        parse_request(sample.as_bytes()).unwrap_or_else(|e| panic!("{sample}: {e:?}"));
    }

    let parsed = parse_request(br#"{"op":"get_sessions"}"#).unwrap();
    assert_eq!(
        parsed.command,
        Command::GetSessions {
            from_id: 0,
            limit: 8
        }
    );
    assert!(parsed.id.is_none());

    let parsed = parse_request(br#"{"op":"ping","id":"abc-1"}"#).unwrap();
    assert_eq!(parsed.id, Some(serde_json::json!("abc-1")));
    assert_eq!(parsed.command, Command::Ping {});
}

#[test]
fn parse_command_errors_and_auth_matrix() {
    assert_eq!(
        parse_request(b"not json").unwrap_err(),
        CommandError::InvalidJson
    );
    assert_eq!(
        parse_request(br#"{"op":"nope"}"#).unwrap_err(),
        CommandError::UnsupportedOp
    );
    assert_eq!(
        parse_request(br#"{"op":"set_config"}"#).unwrap_err(),
        CommandError::InvalidArgument
    );
    assert_eq!(CommandError::UnsupportedOp.code(), ErrorCode::UnsupportedOp);

    let ping = parse_request(br#"{"op":"ping"}"#).unwrap().command;
    assert!(!ping.requires_auth());
    let time_sync = parse_request(br#"{"op":"time_sync","unix_time":1}"#)
        .unwrap()
        .command;
    assert!(!time_sync.requires_auth());
    assert_eq!(time_sync.op_name(), "time_sync");
    let reboot = parse_request(br#"{"op":"reboot","confirm":true}"#)
        .unwrap()
        .command;
    assert!(reboot.requires_auth());
    assert_eq!(reboot.op_name(), "reboot");
    let dfu = parse_request(br#"{"op":"dfu_enter"}"#).unwrap().command;
    assert!(dfu.requires_auth());
    assert_eq!(dfu.op_name(), "dfu_enter");
}

#[test]
fn response_helpers_keep_contract() {
    let ok = ok_json(serde_json::json!({"proto": 1, "uptime_s": 12}));
    let value: serde_json::Value = serde_json::from_str(&ok).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["proto"], 1);
    assert_eq!(value["uptime_s"], 12);

    let err = error_json("set_config", ErrorCode::ValidationFailed, "bad field");
    let value: serde_json::Value = serde_json::from_str(&err).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["op"], "set_config");
    assert_eq!(value["error"]["code"], "VALIDATION_FAILED");
    assert_eq!(value["error"]["message"], "bad field");

    let with_id = attach_id(&ok, Some(&serde_json::json!(7)));
    let value: serde_json::Value = serde_json::from_str(&with_id).unwrap();
    assert_eq!(value["id"], 7);
    assert_eq!(value["ok"], true);
    assert_eq!(attach_id(&ok, None), ok);
}
