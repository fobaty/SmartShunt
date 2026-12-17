# BLE Protocol

## 1. GATT Service

UUIDs use the base `8f1dXXXX-6b2a-4c3e-9a51-5d6e7f8091a2`.

| Object | UUID | Properties | Content |
|---|---|---|---|
| Service | `8f1d0001-6b2a-4c3e-9a51-5d6e7f8091a2` | — | SmartShunt service |
| Telemetry | `8f1d0002-6b2a-4c3e-9a51-5d6e7f8091a2` | Read, Notify | 60-byte binary frame (section 2) |
| Device Info | `8f1d0003-6b2a-4c3e-9a51-5d6e7f8091a2` | Read | 32-byte binary info (section 3) |
| Command | `8f1d0004-6b2a-4c3e-9a51-5d6e7f8091a2` | Write, Write With Response | Client -> device framed JSON |
| Event | `8f1d0005-6b2a-4c3e-9a51-5d6e7f8091a2` | Notify | Device -> client framed JSON (responses and events) |

- All multi-byte values are little-endian. Struct fields are packed with no
  implicit padding.
- Client enables notifications on Telemetry and Event after connecting and
  bonding.
- One central connection at a time. MTU: request 247 bytes; supported range
  23–247. Larger MTU is negotiated if available; chunk size adapts to
  `MTU − 3 − 12`.
- Telemetry notifications are sent at 1 Hz while connected and subscribed, plus
  immediately on any mode/alert change (rate-limited to 1 per 200 ms).

### 1.1 Advertising

- Advertising set: flags, 128-bit Service UUID, complete local name
  `SmartShunt-XXXX` (last 2 bytes of the device unique ID in hex).
- Scan response / manufacturer data (company ID `0xFFFF`, 6 bytes):
  `[version=1, mode, alert_flags_lo, alert_flags_hi, status_bits, reserved]`.
- Advertising intervals: fast 100–200 ms for the first 60 s after wake/connect
  loss, then 1–2 s while active; alert window uses fast interval for
  `alert_advertise_s`. Advertising stops in SLEEP (except the alert window).
- Advertising is restored after disconnect for `ble_linger_s`.

### 1.2 Security

- LE Secure Connections + bonding required. Passkey Entry with a static 6-digit
  PIN (default printed on the device label; configurable via `change_pin`).
  If the stack cannot support Passkey Entry, fall back to Just Works bonding
  plus authenticated application unlock (`unlock` command with PIN) for
  configuration commands; record the chosen mechanism in the app diagnostics.
- Command writes that change state (`set_config`, `apply_gauge_config`,
  `calibrate`, `clear_sessions`, `change_pin`, `reboot`, `factory_reset`) are
  accepted only on an encrypted, authenticated link. Read-only commands
  (`ping`, `get_config`, `get_sessions`, `read_gauge_raw`) may work on an
  encrypted link; the app requires bonding for all operations.
- PIN throttling: after 3 failed unlock attempts wait 30 s, after 5 wait 5 min;
  reset only by power cycle or valid PIN.
- PIN is stored as a salted hash (e.g. SHA-256); never returned via BLE.

## 2. Telemetry Characteristic (60 bytes)

| Offset | Size | Type | Field | Notes |
|---:|---:|---|---|---|
| 0 | 1 | u8 | `version` | 1 |
| 1 | 1 | u8 | `mode` | 0 BOOT, 1 CHARGING, 2 DISCHARGING, 3 SETTLING, 4 SLEEP, 5 WAKE, 6 FAULT |
| 2 | 2 | u16 | `alert_flags` | Bitmask, section 4 |
| 4 | 2 | u16 | `gauge_flags` | BQ Flags register |
| 6 | 2 | i16 | `temperature_dc` | 0.1 °C |
| 8 | 2 | u16 | `voltage_mv` | mV |
| 10 | 1 | u8 | `soc_pct` | 0–100 |
| 11 | 1 | u8 | `status_bits` | See below |
| 12 | 4 | i32 | `current_ma` | + charge, − discharge; saturates per BQ at ±32,767 mA |
| 16 | 4 | i32 | `avg_current_ma` | Filtered/average current, mA |
| 20 | 2 | u16 | `remaining_capacity_mah` | BQ RemainingCapacity |
| 22 | 2 | u16 | `full_charge_capacity_mah` | BQ FCC |
| 24 | 2 | u16 | `design_capacity_mah` | From ESP config |
| 26 | 2 | u16 | `capacity_est_mah` | ESP estimate |
| 28 | 1 | u8 | `capacity_confidence_pct` | 0–100 |
| 29 | 1 | u8 | `cranking_count` | Current session count |
| 30 | 2 | u16 | `qmax_mah` | BQ Qmax Cell 0 |
| 32 | 2 | u16 | `seq` | Telemetry sequence counter (u16, wraps) |
| 34 | 2 | u16 | `reserved` | 0 |
| 36 | 4 | u32 | `uptime_s` | Seconds since boot/wake |
| 40 | 4 | u32 | `unix_time_s` | 0 if time not synced |
| 44 | 4 | u32 | `session_id` | Current/last session ID; 0 none |
| 48 | 4 | u32 | `session_charged_mah` | Current/last session |
| 52 | 4 | u32 | `session_discharged_mah` | Current/last session |
| 56 | 4 | u32 | `session_duration_s` | Current/last session |

`status_bits`:

| Bit | Name | Meaning |
|---:|---|---|
| 0 | `SESSION_ACTIVE` | Session currently open |
| 1 | `CHARGING_SEEN` | Charge detected in current/last session |
| 2 | `FULL_CHARGE_FLAG` | BQ FC flag set |
| 3 | `TIME_SYNCED` | Unix time valid |
| 4 | `CONFIG_VALID` | ESP configuration valid (CRC) |
| 5 | `DF_WRITE_IN_PROGRESS` | BQ Data Flash write in progress |
| 6 | `CRANKING_NOW` | Cranking detection active |
| 7 | `ALERT_WINDOW` | SLEEP alert advertising window active |

Stale data: if `status_bits.CONFIG_VALID` is 0 or `alert_flags` has
`SENSOR_FAULT`, values may be last valid/stale; the app must show the data age
using `unix_time_s`/`uptime_s` and mark stale telemetry.

## 3. Device Info Characteristic (32 bytes)

| Offset | Size | Type | Field | Notes |
|---:|---:|---|---|---|
| 0 | 1 | u8 | `version` | 1 |
| 1 | 1 | u8 | `fw_major` | Semantic version |
| 2 | 1 | u8 | `fw_minor` | |
| 3 | 1 | u8 | `fw_patch` | |
| 4 | 2 | u16 | `hw_rev` | Board revision |
| 6 | 2 | u16 | `bq_device_type` | BQ Device Type register value |
| 8 | 2 | u16 | `bq_fw_version` | BQ Firmware Version register value |
| 10 | 1 | u8 | `boot_reason` | 0 cold, 1 timer, 2 ignition GPIO, 3 aux GPIO, 4 watchdog, 5 brownout, 6 BLE/DFU |
| 11 | 1 | u8 | `reset_reason` | Platform-specific code |
| 12 | 4 | u32 | `uptime_s` | |
| 16 | 4 | u32 | `unix_time_s` | 0 if not synced |
| 20 | 1 | u8 | `config_version` | Increments on each config change |
| 21 | 1 | u8 | `session_count` | Stored sessions (0..N) |
| 22 | 1 | u8 | `max_sessions` | Retention N |
| 23 | 1 | u8 | `capabilities` | bit0 DFU, bit1 power_gated, bit2 external_temp, bits3–7 reserved |
| 24 | 8 | u8[8] | `device_uid` | Truncated unique ID, hex ASCII or raw bytes (fixed raw bytes, app renders hex) |

## 4. Alert Flags (u16)

| Bit | Mask | Name | Meaning |
|---:|---|---|---|
| 0 | 0x0001 | LOW_SOC_WARN | SOC ≤ `soc_warn_pct` |
| 1 | 0x0002 | LOW_SOC_CRIT | SOC ≤ `soc_crit_pct` |
| 2 | 0x0004 | LOW_VOLTAGE_WARN | Rest voltage ≤ `voltage_warn_mv` |
| 3 | 0x0008 | LOW_VOLTAGE_CRIT | Rest voltage ≤ `voltage_crit_mv` |
| 4 | 0x0010 | CHARGE_RECOMMENDED | Aggregate "charge from home charger" |
| 5 | 0x0020 | NO_FULL_CHARGE | No FC/SOC ≥ 95 % for `no_full_charge_days` |
| 6 | 0x0040 | HIGH_TEMP | Temperature > `temp_high_c` |
| 7 | 0x0080 | LOW_TEMP | Temperature < `temp_low_c` |
| 8 | 0x0100 | CRANK_SAG_WEAK | Weak cranking voltage sag |
| 9 | 0x0200 | HIGH_DARK_CURRENT | Excessive SLEEP discharge current |
| 10 | 0x0400 | OVERVOLTAGE | Voltage > `overvoltage_mv` |
| 11 | 0x0800 | DEEP_DISCHARGE | Voltage < `deep_discharge_mv` |
| 12 | 0x1000 | SENSOR_FAULT | BQ/I²C/data error |
| 13 | 0x2000 | GAUGE_UNCONFIGURED | BQ not provisioned/validated |
| 14 | 0x4000 | CAPACITY_FADE | Capacity estimate < `capacity_fade_warn_pct` |
| 15 | 0x8000 | CONFIG_ERROR | ESP config corrupted/fallback |

## 5. Framed JSON Channel (Command / Event)

Request/response/events are UTF-8 JSON objects carried in frames. This channel
is used for configuration, sessions, calibration, and diagnostics.

### 5.1 Frame Format (12-byte header + payload)

| Offset | Size | Type | Field | Notes |
|---:|---:|---|---|---|
| 0 | 1 | u8 | `version` | 1 |
| 1 | 1 | u8 | `type` | 0 REQUEST (Command), 1 RESPONSE (Event), 2 EVENT (Event) |
| 2 | 1 | u8 | `msg_id` | 1–255, unique per request; response echoes it; events use 0 or incrementing ID |
| 3 | 1 | u8 | `flags` | Reserved, 0 |
| 4 | 2 | u16 | `offset` | Byte offset of this chunk in the payload |
| 6 | 2 | u16 | `total_len` | Total payload length in bytes (≤ 4096) |
| 8 | 4 | u32 | `crc32` | CRC-32/IEEE of the complete payload |
| 12 | N | bytes | `payload` | Chunk of the UTF-8 JSON; N ≤ `MTU − 3 − 12` |

Rules:

- A payload ≤ chunk capacity is sent in one frame with `offset = 0`,
  `total_len = payload_len`.
- For multi-frame payloads, chunks are sent in order with increasing `offset`;
  each frame is written to Command with Write With Response to pace the sender.
- Receiver reassembles by `(type, msg_id)`, validates `total_len ≤ 4096`,
  non-overlapping offsets, and CRC32; incomplete messages time out after 5 s.
- One request in flight at a time; a new request before completion returns
  `BUSY`.
- Responses may contain `{"ok":true,...}` or `{"ok":false,"op":"...",
  "error":{"code":"...","message":"..."}}`.
- Events are unsolicited (`type = 2`): `{"event":"...", ...}`.

### 5.2 Commands

Request payloads always include `"op"`. Requests with `"id"` echo it in the
response if present (optional app correlation).

| `op` | Auth | Payload | Response |
|---|---|---|---|
| `ping` | bond | `{}` | `{"ok":true,"proto":1,"uptime_s":...}` |
| `get_config` | bond | `{}` | `{"ok":true,"config_version":n,"config":{...}}` |
| `set_config` | auth | `{"config":{...}}` | `{"ok":true,"config_version":n}` or validation errors |
| `get_sessions` | bond | `{"from_id":0,"limit":8}` | `{"ok":true,"sessions":[{...}],"has_more":false}` — see 5.4 |
| `clear_sessions` | auth | `{"confirm":true}` | `{"ok":true}` |
| `time_sync` | bond | `{"unix_time":1700000000}` | `{"ok":true,"unix_time":...}` |
| `apply_gauge_config` | auth | `{"confirm":true,"fields":["battery","shunt","calibration"]}` | `{"ok":true,"steps":[...],"readback":{...}}` |
| `calibrate` | auth | `{"kind":"voltage","reference_mv":12345}` / `{"kind":"current_gain","reference_ma":5000}` / `{"kind":"current_zero"}` | `{"ok":true,"calibration":{...}}` |
| `read_gauge_raw` | bond | `{}` | `{"ok":true,"registers":{...}}` |
| `read_gauge_df` | auth | `{"subclass":64,"offset":0,"length":32}` | `{"ok":true,"data_hex":"..."}` |
| `read_gauge_info` | bond | `{}` | `{"ok":true,"device_type":...,"fw_version":...}` |
| `change_pin` | auth | `{"old_pin":"123456","new_pin":"654321"}` | `{"ok":true}` |
| `unlock` | bond | `{"pin":"123456"}` | `{"ok":true,"unlocked":true}` (if app-level unlock is used) |
| `reboot` | auth | `{"confirm":true}` | `{"ok":true}` then disconnect/reboot |
| `factory_reset` | auth | `{"confirm":true,"keep_bonds":false}` | `{"ok":true}` then reboot |
| `dfu_enter` | auth | reserved (optional, roadmap) | `{"ok":false,"error":"NOT_SUPPORTED"}` in v1 |

`auth` means the link is encrypted/authenticated (bonded + passkey/unlock as
described in 1.2). `bond` means at least bonded/encrypted.

### 5.3 Configuration Schema (JSON)

```json
{
  "schema_version": 1,
  "battery": {
    "chemistry": "pba",
    "cells_series": 6,
    "design_voltage_mv": 12000,
    "design_capacity_mah": 45000,
    "charge_voltage_mv": 14400,
    "float_voltage_mv": 13600,
    "terminate_voltage_mv": 10500
  },
  "shunt": {
    "resistance_uohm": 250,
    "rated_current_a": 300,
    "rated_drop_mv": 75,
    "current_invert": false
  },
  "calibration": {
    "cc_gain": 19.072,
    "cc_delta": 22709780,
    "voltage_divider": 20800,
    "flash_update_cell_mv": 1800
  },
  "thresholds": {
    "chg_on_ma": 500, "chg_off_ma": 200,
    "dsg_on_ma": 300, "dsg_off_ma": 100,
    "sleep_max_ma": 100, "wake_on_ma": 1000,
    "wake_delta_ma": 300, "wake_delta_mv": 200,
    "chg_debounce_s": 3, "dsg_debounce_s": 3,
    "settle_s": 60, "post_charge_hold_s": 120,
    "wake_timeout_s": 10,
    "crank_current_ma": 20000, "crank_voltage_mv": 10000,
    "sleep_poll_s": 60, "ble_linger_s": 30,
    "conn_quiet_s": 120, "alert_advertise_s": 180,
    "alert_repeat_s": 21600
  },
  "alerts": {
    "soc_warn_pct": 50, "soc_crit_pct": 30,
    "voltage_warn_mv": 12200, "voltage_crit_mv": 11900,
    "overvoltage_mv": 15000, "deep_discharge_mv": 10500,
    "temp_high_c": 60, "temp_low_c": -20,
    "no_full_charge_days": 14, "full_charge_soc_pct": 95,
    "dark_current_ma": 150, "dark_current_duration_s": 1800,
    "capacity_fade_warn_pct": 60, "crank_sag_mv": 9500
  },
  "sessions": { "retention": 16 },
  "power": { "power_gated": false, "deep_discharge_sleep_poll_s": 300 },
  "device": { "name": "SmartShunt", "config_locked": true, "pin_set": true }
}
```

Validation: `schema_version == 1`; `chemistry == "pba"` for v1; cells 1–16
(default 6); design capacity 20,000–65,000 mAh (also subject to BQ field range);
shunt resistance 50–10,000 µΩ; thresholds within 0–65,535 mA / 0–60,000 ms;
`chg_off_ma ≤ chg_on_ma`, `dsg_off_ma ≤ dsg_on_ma`; `sleep_poll_s` 30–300 (or
external in power-gated mode); retention 8–32; PIN 6 digits; `device.pin_set`
is read-only in `set_config` (`set_config` includes `pin` only in
`change_pin`). `calibration` values are read-only via `set_config`; they change
only through `calibrate`. `set_config` validates, writes a new config copy,
increments `config_version`, and persists; it does not write BQ Data Flash.

### 5.4 Session JSON Object

`get_sessions` returns closed sessions in ascending `id` order, `limit` 1–8 per
response, `has_more` when more remain:

```json
{"id": 42, "start_unix": 1700000000, "end_unix": 1700003600,
 "duration_s": 3600, "charged_mah": 12500, "discharged_mah": 3400,
 "v_min_mv": 11850, "v_max_mv": 14400, "fcc_mah": 45000,
 "capacity_est_mah": 44100, "soc_start": 62, "soc_end": 78, "min_soc": 60,
 "flags": 3, "cranking_count": 1, "temp_min_c": 18, "temp_max_c": 32}
```

`flags` bits: 0 `time_valid`, 1 `cranking_seen`, 2 `ended_by_sleep_delta`,
3 `ended_by_reboot`, 4 `weak_crank`.

### 5.5 Events (type = 2)

| `event` | Payload | When |
|---|---|---|
| `alert` | `{"alert_flags":...,"changed_bits":...,"mode":...,"unix_time_s":...}` | Alert bit change |
| `session` | `{"session":{...}}` | Session closed |
| `gauge_changed` | `{"reason":"config"\|"calibration"\|"reset"}` | After BQ DF write/reset |
| `config_changed` | `{"config_version":...}` | Config updated (e.g. from another connection) |
| `log` | `{"level":...,"message":"..."}` | Optional diagnostic event |

### 5.6 Error Codes

`INVALID_JSON`, `UNSUPPORTED_OP`, `INVALID_ARGUMENT`, `VALIDATION_FAILED`,
`UNAUTHENTICATED`, `NOT_AUTHORIZED`, `BUSY`, `BUSY_DRIVING`, `I2C_ERROR`,
`BQ_NOT_RESPONDING`, `BQ_FLASH_VOLTAGE_LOW`, `BQ_WRITE_FAILED`,
`BQ_VERIFY_FAILED`, `CALIBRATION_OUT_OF_RANGE`, `STORAGE_ERROR`, `NOT_SUPPORTED`,
`INTERNAL`.

### 5.7 Examples

Telemetry decode: `mode = bytes[1]`, `voltage_mv = le16(bytes[8..10])`,
`current_ma = le32(bytes[12..16])` as signed.

Request time sync:
`01 00 01 00 00 00 29 00 <crc32_le> {"op":"time_sync","unix_time":1700000000}`
(`version=1`, `type=0 REQUEST`, `msg_id=1`, `flags=0`, `offset=0`,
`total_len=41 = 0x29`; payload shown as text for clarity). Response arrives via
Event frames with `type=1` and the same `msg_id`.
