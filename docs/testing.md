# Test Plan

## 1. Test Levels

| Level | Scope | Environment |
|---|---|---|
| L1 Host unit tests | Protocol codec, state machine, integrators, capacity estimator, alerts, DF math | `cargo test` on development machine |
| L2 Firmware build quality | Build, clippy, fmt, size | CI / local toolchain |
| L3 Bench hardware | BQ registers/DF/calibration, I²C robustness, sleep current, GPIO wake, BLE radio | Lab bench with ESP32-C6 board, BQ34Z100-G1, shunt, lab supply, electronic load, DMM, scope, current probe |
| L4 iOS app tests | Codec, UI with mock peripheral, integration on real device | Simulator/iPhone |
| L5 Vehicle tests | Real modes, cranking, charging, dashcam, parking, BLE range, long-term | Toyota Corolla |
| L6 Acceptance | AC-01…AC-13 | Combined evidence |

## 2. Equipment

- Lab power supply 0–30 V (automotive transient simulation if available),
  current-limited.
- Calibrated DMM (voltage/current), calibrated electronic load (up to ~20 A or
  shunt+load for > 30 A), reference ammeter.
- High-resolution current meter / current probe + oscilloscope or logging DMM
  for SLEEP current (µA–mA range, 24 h logging).
- Second ESP/phone or nRF Connect-style BLE sniffer for protocol checks (optional).
- Logic analyzer for I²C timing/debug.
- Vehicle: fused test harness, ignition/ACC tap, battery charger, dashcam load
  test, USB power bank/laptop isolation as needed.

**Safety:** bench BQ configuration writes only with a fused, current-limited
supply; PbA charge/discharge tests in a ventilated area; never bypass the shunt
with instrument grounds; verify wiring polarity before applying power.

## 3. Requirement-to-Test Matrix

| Requirement | Tests |
|---|---|
| FR-01 Telemetry | T-TLM-01…05, L1 decode, L4 decode fixtures |
| FR-02 Sessions | T-SES-01…05, L1 integrator tests, L3 charge/discharge reference |
| FR-03 Capacity | T-CAP-01…03, L1 estimator tests |
| FR-04 Configuration | T-CFG-01…06, T-BQ-01…06 |
| FR-05 Alerts | T-ALR-01…08 |
| FR-06 BLE | T-BLE-01…08 |
| FR-07 Modes/Power | T-PWR-01…06, T-MODE-01…10 |
| FR-08 iOS app | T-APP-01…08 |
| NFR-01 Power | T-PWR-01…04 |
| NFR-02 Reliability | T-ERR-01…06, T-SOAK-01 |
| NFR-03 Security | T-SEC-01…04 |

## 4. Test Cases

### 4.1 Telemetry

| ID | Steps | Expected |
|---|---|---|
| T-TLM-01 | Apply 12.0 V, no load; connect BLE; read Telemetry | Voltage within ±0.5 % of DMM; SOC/capacity plausible; mode SLEEP or SETTLING per current; 60 bytes |
| T-TLM-02 | Apply 5 A discharge | Current ≈ −5 A (sign negative), discharged_mah increases ≈ 5 Ah/h; avg current tracks |
| T-TLM-03 | Apply 5 A charge (charging source) | Current positive; charged_mah increases; mode CHARGING |
| T-TLM-04 | Increase current above 32 A (pulse) | Reading clamps near ±32,767 mA; no wrap/overflow; cranking flag if voltage sag also met |
| T-TLM-05 | Disconnect I²C (pull SDA low / remove BQ) | `SENSOR_FAULT` set, stale telemetry, retries, recovery after reconnect |

### 4.2 Sessions and Capacity

| ID | Steps | Expected |
|---|---|---|
| T-SES-01 | Charge 10 A for 30 min, discharge 5 A for 30 min (awake modes), then sleep | Session record: charged ≈ 5,000 mAh, discharged ≈ 2,500 mAh (±5 %), duration/SOC/min/max populated |
| T-SES-02 | Create 20 sessions; read via `get_sessions` | Only last N (16 default) stored, ordered, newest preserved, ring wraps correctly |
| T-SES-03 | Enter SLEEP; apply 0.5 A load for 2 h via BQ-equipped load while ESP asleep; wake | RemainingCapacity delta ≈ −1,000 mAh attributed to previous session's discharged_mah |
| T-SES-04 | Power loss during active session | On reboot, snapshot session closed with `ended_by_reboot`, previous sessions intact |
| T-SES-05 | Corrupt session flash sector | Device boots, valid sessions readable, anomaly logged |
| T-CAP-01 | Full charge 45 Ah battery from SOC 20 %: Q_in ≈ 36 Ah | capacity_est ≈ 45 Ah (±10 %), confidence increases |
| T-CAP-02 | Discharge from 90 % to 40 % with 10 A | Sample accepted if ΔSOC ≥ 30 %; estimate updates with EMA weight 0.3 |
| T-CAP-03 | Feed synthetic samples in host tests | Rejection rules (ΔSOC, range, temp, fault) behave as specified |

### 4.3 Configuration and BQ

| ID | Steps | Expected |
|---|---|---|
| T-CFG-01 | `get_config` / `set_config` valid changes | Config version increments, persists across reboot, read-back identical |
| T-CFG-02 | `set_config` invalid values (capacity 0, negative thresholds, pin in config) | `VALIDATION_FAILED` with field details; device unchanged |
| T-CFG-03 | Double-write config while power loss between copies | Boot uses last valid copy; `CONFIG_ERROR` only if both invalid |
| T-CFG-04 | `set_config` on unauthenticated/not-bonded link | Rejected `UNAUTHENTICATED` |
| T-BQ-01 | Read all standard registers and Device Info on bench | Values match bqStudio/DMM |
| T-BQ-02 | Apply `apply_gauge_config` at 12.5 V bench | Unseal, write, verify, reset, read back, seal succeed; fields match table |
| T-BQ-03 | `apply_gauge_config` at cell voltage < 1800 mV/cell | Rejected `BQ_FLASH_VOLTAGE_LOW`; nothing written |
| T-BQ-04 | Calibrate voltage at 12.00 V and 14.40 V | Error ≤ ±0.5 % after calibration |
| T-BQ-05 | Calibrate current at 1 A, 5 A, 10 A | Error ≤ ±1 %; zero error ≤ ±0.05 A |
| T-BQ-06 | Interrupt DF write (power loss) / inject wrong checksum | Firmware detects verify failure, reports `BQ_VERIFY_FAILED`/`WRITE_FAILED`, never reports success |
| T-CFG-05 | Factory reset with `keep_bonds:false/true` | Config defaults restored; sessions cleared; bonds handled as requested |
| T-CFG-06 | Change PIN, throttle wrong PIN | Correct PIN works; wrong attempts trigger delay/lockout |

### 4.4 BLE and Security

| ID | Steps | Expected |
|---|---|---|
| T-BLE-01 | Scan in active mode | Device visible, name `SmartShunt-XXXX`, service UUID in advertising, manufacturer data contains mode/alerts |
| T-BLE-02 | Connect, subscribe Telemetry/Event | Telemetry notifications at 1 Hz; disconnect/reconnect works; `ble_linger_s` advertising after disconnect |
| T-BLE-03 | Transfer 4096-byte payload (large config/read response) | All chunks reassembled by CRC, no loss; 1-byte payload works |
| T-BLE-04 | Inject bad CRC/length/out-of-order chunk | Rejected, no crash, error/log reported |
| T-BLE-05 | Send two requests concurrently | Second returns `BUSY` or is queued per spec; no interleaving corruption |
| T-BLE-06 | Advertising in SLEEP | No advertising (except alert window) |
| T-SEC-01 | Pairing with correct/wrong passkey | Correct bond established; wrong rejected/throttled |
| T-SEC-02 | Config/calibration command on encrypted vs unencrypted link | Only authenticated encrypted link accepted |
| T-SEC-03 | 3/5 wrong PIN attempts | 30 s / 5 min lockout; PIN never returned via BLE |
| T-SEC-04 | Reconnect with stored bond after reboot | Bond persists; encrypted link re-established |

### 4.5 Alerts

| ID | Steps | Expected |
|---|---|---|
| T-ALR-01 | Set SOC threshold via config, simulate SOC crossing (host + bench) | Bit set with hysteresis; event and local notification in app |
| T-ALR-02 | Rest voltage < 12.2 V / < 11.9 V (bench supply) | WARN/CRIT bits; `CHARGE_RECOMMENDED` banner with reasons |
| T-ALR-03 | 14+ days no full charge (host time simulation / accelerated clock fixture) | `NO_FULL_CHARGE` and `CHARGE_RECOMMENDED` |
| T-ALR-04 | Weak crank simulation: voltage dips to 9.2 V during discharge pulse | `CRANK_SAG_WEAK`; cranking_count increments; flag in session |
| T-ALR-05 | SLEEP with 0.5 A load for > 30 min | `HIGH_DARK_CURRENT` (if above reliable measurement threshold); tune/disable if noisy |
| T-ALR-06 | Temperature < −20 °C / > 60 °C (host or environmental) | LOW_TEMP/HIGH_TEMP bits |
| T-ALR-07 | Critical alert during SLEEP | ESP wakes, advertises with alert flag ≤ `alert_advertise_s`, no repeat before `alert_repeat_s` |
| T-ALR-08 | Clear conditions | Bits clear after hysteresis/clear debounce; `alerts_changed` event |

### 4.6 Modes and Power

| ID | Steps | Expected |
|---|---|---|
| T-MODE-01 | 14.4 V + 10 A charge | CHARGING; BLE active; after charge stops, hold `post_charge_hold_s`, then SETTLING, then SLEEP |
| T-MODE-02 | 5 A discharge then stops, no BLE connection | DISCHARGING; current < dsg_off for `settle_s`; SETTLING -> SLEEP |
| T-MODE-03 | SLEEP, apply +10 A charge (simulated charger) | Next poll detects CHARGING/WAKE, opens session, advertises |
| T-MODE-04 | SLEEP, step load from 0.3 A baseline to 2 A | Wakes within 2 poll periods (≤ 120 s at 60 s poll), mode WAKE -> DISCHARGING |
| T-MODE-05 | SLEEP, constant 0.3 A dashcam load for 30 min | No wake storm; ≤ 1 initial wake to establish baseline, then sleep each poll |
| T-MODE-06 | IGN/WAKE_IGN high in SLEEP | Wake ≤ 2 s, BLE advertising ≤ 2 s, mode DISCHARGING/CHARGING classification |
| T-MODE-07 | Cranking pulse from IGN wake: 250 A for 1.5 s, voltage dips 9.4 V | `cranking_count = 1`, sag alert, then CHARGING when alternator current appears |
| T-MODE-08 | Phone connects while in SETTLING | ESP stays awake while connected; after disconnect + `ble_linger_s` returns to policy; `conn_quiet_s` in quiescent state disconnects |
| T-MODE-09 | BQ disconnected during SLEEP poll | FAULT, retry schedule, alert flag, recovers when BQ returns |
| T-PWR-01 | Option A: measure SLEEP average over 24 h with 60 s poll | ≤ 0.5 mA; at 300 s ≤ 0.3 mA |
| T-PWR-02 | Measure individual consumers (BQ+divider, LDOs, ESP deep sleep) | Match budget section; document actual values |
| T-PWR-03 | Measure wake burst duration/charge per poll | ≤ 1.5 s awake; energy per poll within budget |
| T-PWR-04 | Option B: release PWR_HOLD | ESP/LDO2 current ≈ 0; wake via IGN/AUX powers up correctly |

### 4.7 iOS Application

| ID | Steps | Expected |
|---|---|---|
| T-APP-01 | Fresh install: scan, connect, PIN, time sync | Device appears, bond succeeds, dashboard live |
| T-APP-02 | Disconnect / sleep device | Cached dashboard with data-age banner; no crash |
| T-APP-03 | Live telemetry 10 min | 1 Hz updates, alert banners, mode/session cards correct |
| T-APP-04 | Sessions list pagination, detail, clear | Matches device records; clear requires confirmation/auth |
| T-APP-05 | Config edit/save, invalid input | Validation messages; save persists after reconnect |
| T-APP-06 | BQ write wizard with bench BQ | Shows steps, result log, read-back; error for low voltage |
| T-APP-07 | Calibration wizard | Complete flow, values match firmware calibration response |
| T-APP-08 | Background: app backgrounded, alert event arrives | Local notification shown; reconnect-after-absence summary works |

## 5. Vehicle Tests (Toyota Corolla)

Preconditions: installation with fuse/TVS/reverse protection, shunt in negative
cable at STAR GND, ignition/ACC wake connected (if available), baseline current
measured with a clamp meter, phone app installed, time synced.

| ID | Scenario | Expected |
|---|---|---|
| T-VEH-01 | Unlock/open door with car parked and ESP in SLEEP | WAKE within 2 poll periods (≤ 120 s at 60 s); session opens; BLE advertising; dashboard reachable |
| T-VEH-02 | Start engine (cranking) | Cranking event recorded; crank min voltage captured; mode transitions DISCHARGING -> CHARGING; charging current visible |
| T-VEH-03 | Short city trip (10–20 min) | CHARGING session accumulates charged Ah; after engine off electronics discharge, then SETTLING -> SLEEP; session record closed |
| T-VEH-04 | Park with dashcam in parking mode overnight | ESP sleeps with baseline adaptation; no wake storms; next morning session shows attributed sleep discharge; `HIGH_DARK_CURRENT`/balance alerts behave as configured |
| T-VEH-05 | Home charger connected overnight | Charging detected on poll/ignition; CHARGING session, SOC reaches 100 %, FC flag, `CHARGE_RECOMMENDED` clears after full charge |
| T-VEH-06 | Two-week parking / normal use soak | No hangs, no lost config, battery voltage drop attributable to car loads (not SmartShunt), SLEEP current within budget |
| T-VEH-07 | Low battery warning scenario (bench supply or controlled discharge) | Alert raised in SLEEP window and/or on next connect; app shows "charge from home charger" with reasons |
| T-VEH-08 | BLE range/connection in cabin | Connect from driver seat; 1 Hz telemetry stable; reconnect after leaving/returning |

## 6. Robustness and Fault Injection

| ID | Fault | Expected |
|---|---|---|
| T-ERR-01 | I²C bus stuck (SDA low) | Recovery sequence, `SENSOR_FAULT`, no hang, watchdog recovers if needed |
| T-ERR-02 | Power brown-out during flash write | Valid old/new config or session preserved; boot OK |
| T-ERR-03 | Flash full / write failure | Error reported; device keeps running with RAM state; no boot loop |
| T-ERR-04 | BQ returns invalid/zero values | Implausible samples rejected; alert; no bogus integration |
| T-ERR-05 | Watchdog hang injection (test build) | Reboot, reason recorded, returns to proper state |
| T-ERR-06 | Stack/heap pressure with max BLE payload + sessions export | No panic; `BUSY` or proper error |
| T-SOAK-01 | 72 h bench cycling: charge/discharge/sleep/wake with BLE connects | No memory leaks/panics; flash wear bounded |

## 7. Test Evidence and Exit Criteria

- Each test case records: date, firmware commit, hardware revision, setup,
  measured values, pass/fail, log/screenshot.
- Entry to L6 acceptance: L1–L3 pass, L4 pass on physical iPhone, T-VEH-01…05,
  08 pass, NFR-01 measured within budget.
- AC-13 requires T-VEH-06 (2-week vehicle soak) with current/voltage logs.
- Known limitations from TZ section 7 (current saturation, low-current
  resolution, iOS background, PbA learning) must be re-verified and the final
  values documented in [`bq34z100.md`](bq34z100.md) and
  [`open-questions.md`](open-questions.md).
