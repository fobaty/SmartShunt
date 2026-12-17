# SmartShunt Technical Specification (TZ)

## 1. General Information

| Field | Value |
|---|---|
| Name | SmartShunt — vehicle starter battery monitoring |
| Target | Toyota Corolla, 12 V lead-acid starter battery (PbA, 6 cells) |
| Hardware platform | ESP32-C6 + TI BQ34Z100-G1 + shunt 75 mV / 300 A (0.25 mΩ) |
| Software | ESP32-C6 firmware in Rust; iOS application (SwiftUI) |
| Document status | Design version 1.0 (before implementation) |

## 2. Purpose and Problem Statement

Short trips do not let the battery recover its charge, while a parking-mode
dashcam keeps draining it. The owner needs to see the real battery state and
receive a warning when the battery should be charged with a home charger.

The system shall:

1. Measure battery voltage, charge/discharge current, temperature, SOC,
   remaining and full-charge capacity using the BQ34Z100-G1.
2. Accumulate session statistics: how much charge the battery received and how
   much it delivered over the last several sessions.
3. Estimate the real (actual) battery capacity and its degradation.
4. Allow configuring battery, shunt, thresholds, and calibration parameters.
5. Expose data over BLE to the iOS application and raise alerts.
6. Minimize its own quiescent consumption so it does not drain the car battery.

The BQ34Z100-G1 performs coulomb counting and fuel gauging; ESP32-C6 is the BLE
bridge, statistics keeper, and power-mode controller.

## 3. System Composition

| Component | Purpose |
|---|---|
| 12 V PbA battery (6 cells) | Monitored object |
| Shunt 75 mV / 300 A (0.25 mΩ, class 0.5) | Current measurement, low side (negative path) |
| BQ34Z100-G1 | Coulomb counter, V/I/T measurement, SOC and capacity calculation |
| LDO #1 (always-on) | Powers BQ34Z100-G1 from the vehicle rail |
| LDO #2 / load switch | Powers ESP32-C6, controls power and sleep |
| ESP32-C6 | Polls BQ over I²C, runs mode state machine, session accounting, BLE bridge, configuration |
| iPhone (iOS app) | Telemetry, history, settings, alerts |

Wiring and board requirements are in [`hardware.md`](hardware.md).

## 4. Terms, Conventions, Units

| Term | Meaning |
|---|---|
| PbA | Lead-acid battery |
| SOC | State of Charge, percent (0–100) |
| FCC / Qmax | Full Charge Capacity / chemical capacity reported by BQ, mAh |
| Session | Continuous period of vehicle activity (charge/discharge/trip) |
| CHARGING | Charging mode (alternator/charger) |
| DISCHARGING | Discharging mode (electronics, starter, parking load) |
| SETTLING | Transition mode while current decays before sleep |
| SLEEP | Vehicle is asleep; ESP32-C6 is in deep sleep with periodic wake-ups |
| WAKE | Wake-up: activity detected after sleep |
| FAULT | Sensor/bus/configuration error |

Conventions:

- **Current sign:** positive current means charging (current flows into the
  battery), negative means discharging. The BQ34Z100-G1 is wired so that
  `Current()` is positive during charging; if polarity is reversed, set
  `current_invert` in configuration.
- **Units:** voltage — mV, current — mA, capacity — mAh (Ah in UI), temperature —
  °C (`temperature_dc` on BLE, 0.1 °C), time — UTC Unix seconds or durations in
  seconds.
- **Modes (enum Mode):** 0 BOOT, 1 CHARGING, 2 DISCHARGING, 3 SETTLING,
  4 SLEEP, 5 WAKE, 6 FAULT. Definitions are in [`power-modes.md`](power-modes.md).

## 5. Functional Requirements

### 5.1 FR-01. Telemetry

ESP32-C6 shall poll the BQ34Z100-G1 over I²C (1 Hz in active modes) and provide:

- battery voltage, mV;
- instantaneous and average current, mA (sign: + charge, − discharge);
- SOC, %;
- RemainingCapacity and FullChargeCapacity, mAh;
- BQ temperature, °C;
- BQ Flags/FlagsB, `Qmax`, operating mode (`Mode`);
- current session counters: charged, discharged, duration, cranking events;
- estimated real capacity and estimation confidence;
- active alert bitmask and status bits.

Telemetry shall be available over BLE (Read/Notify), in the application, and in
diagnostic logs. On unreliable data (I²C error, out-of-range values) the
firmware sets `SENSOR_FAULT` and marks the last valid data as stale.

### 5.2 FR-02. Session Accounting

- A session starts when moving from SLEEP/BOOT into an active mode
  (CHARGING/DISCHARGING/WAKE with confirmed activity) and closes when entering
  SLEEP.
- Each session separately accumulates `charged_mah` and `discharged_mah`
  (current integration over time with sign), duration, start/end/minimum SOC,
  minimum/maximum voltage, temperature, cranking event count, and end reason.
- Charge/discharge during SLEEP (parking load, home charger) is accounted from
  the `RemainingCapacity` delta reported by BQ at the next wake-up and added to
  the previous session (see [`algorithms.md`](algorithms.md)).
- Keep the last **N = 16** sessions (configurable 8–32) in non-volatile memory;
  records survive power loss. Access via BLE (paginated/one by one) and in the
  iOS application.
- Session time: if time was synced with a phone, store Unix time; otherwise store
  relative timestamps and a "time invalid" flag.

### 5.3 FR-03. Real Capacity Estimation

- Display `FullChargeCapacity` and `Qmax` from the BQ34Z100-G1 (primary source).
- In addition, ESP32-C6 maintains its own estimate of actual capacity
  `capacity_est_mah`:
  - from charge delivered between a known SOC and full charge (FC flag / SOC
    100 %);
  - from discharge between two known SOC levels (ΔSOC ≥ 30 %).
- Estimates are updated with a weighted moving average (EMA), keeping
  confidence 0–100 % and the number of accepted samples; BQ parameters are not
  changed automatically without an explicit user command.
- Raise a degradation alert when the estimate is below 60 % of design capacity
  (configurable).

### 5.4 FR-04. Configuration

Through the iOS application (BLE), the user shall be able to:

- set battery parameters: chemistry PbA, series cells (6), design voltage
  (12,000 mV), design capacity (default 45,000 mAh), charge and cutoff voltage;
- set shunt parameters: resistance (250 µΩ), rated current 300 A, rated drop
  75 mV, current sign inversion;
- set mode thresholds and alert thresholds, SLEEP poll interval, session
  retention;
- read/write ESP configuration (stored in flash);
- calibrate voltage and current, write parameters into BQ34Z100-G1 Data Flash
  (separate explicit command with confirmation, precondition checks, and
  read-back verification);
- reset session statistics and perform factory reset.

Requirements: range validation, write protection while driving or cranking,
backup of ESP configuration before changes, operation result log. Parameters
written to BQ: Design Capacity, Design Voltage, Number of Series Cells, Design
Energy/Scale, Cell Terminate Voltage, Flash Update OK Cell Volt, CC Gain, CC
Delta, Voltage Divider, Pack Configuration, ChemID (procedure in
[`bq34z100.md`](bq34z100.md)).

### 5.5 FR-05. Alerts

ESP32-C6 computes and exposes a 16-bit alert bitmask (full list in
[`ble-protocol.md`](ble-protocol.md)):

- low SOC: warning ≤ 50 %, critical ≤ 30 %;
- low rest voltage: warning ≤ 12.2 V, critical ≤ 11.9 V;
- aggregate "charge from home charger required" (low SOC/voltage, negative
  balance over recent sessions, long time without full charge);
- no full charge (SOC ≥ 95 %) for more than 14 days;
- cranking voltage sag below 9.5 V and/or repeated sags;
- excessive discharge current in SLEEP (e.g. dashcam) above threshold;
- over-temperature > 60 °C, low temperature < −20 °C;
- over-voltage > 15.0 V, deep discharge < 10.5 V;
- capacity degradation (< 60 % of design capacity);
- BQ sensor/bus/configuration fault.

All thresholds are configurable. When a critical alert is detected in SLEEP,
ESP32-C6 shall open an alert window (BLE advertising with the alert flag for a
limited time, rate-limited repeats).

### 5.6 FR-06. BLE Communication

- Custom GATT service: telemetry (Read/Notify), device information (Read),
  command/response/event channel (Write/Notify with fragmentation), alert
  events.
- Advertising only in active modes (CHARGING/DISCHARGING/SETTLING/WAKE, plus
  the alert window in SLEEP); radio is off in deep sleep.
- Advertising data: service UUID, name `SmartShunt-XXXX`, mode, alert flag.
- Connection: one central device; on connect — time sync, telemetry/config
  read, notification subscription.
- Security: LE Secure Connections, bonding, encryption; configuration and
  calibration commands only on an authenticated encrypted link with PIN/Passkey
  confirmation (see [`ble-protocol.md`](ble-protocol.md)).
- While a phone is connected, ESP32-C6 shall not sleep; after disconnect, hold
  the link for `ble_linger_s` (default 30 s) and return to the mode policy.

### 5.7 FR-07. Modes and Power Saving

ESP32-C6 shall implement the following state machine:

- **CHARGING** — charging is in progress (alternator/charger): ESP active, BLE
  advertising, 1 Hz polling; after charging stops, hold for `post_charge_hold_s`.
- **DISCHARGING** — discharging (electronics, starter): ESP active, BLE
  advertising; cranking events are recorded.
- **SETTLING** — current dropped below the activity threshold: ESP stays active
  for `settle_s` (default 60 s) to confirm sleep, then SLEEP.
- **SLEEP** — vehicle asleep: ESP32-C6 in deep sleep, radio off, wake-up by RTC
  timer every `sleep_poll_s` (default 60 s) and by an external ignition/ACC
  signal. On wake-up: fast BQ poll without BLE; if no activity is detected, go
  back to sleep. An adaptive quiescent-current baseline prevents wake-ups from a
  constant dashcam load.
- **WAKE** — on wake-up, current/voltage change or ignition signal detected: ESP
  stays active, advertises BLE, classifies the mode, and opens a session.
- **FAULT** — BQ/I²C/configuration error: retries, error flag, safe sleep
  schedule.

Two hardware power options are supported (selected by board assembly/config):

- **A (recommended):** separate always-on LDOs for BQ and ESP; ESP uses deep
  sleep with RTC timer and GPIO wake-up from ignition.
- **B (power gating):** ESP LDO is controlled by a load switch (`PWR_HOLD` from
  ESP OR external wake sources: ignition, external timer/comparator); periodic
  polling in SLEEP is possible only with an external timer.

Exact transition conditions, hysteresis, and power budgets are in
[`power-modes.md`](power-modes.md).

### 5.8 FR-08. iOS Application

Simple native application (SwiftUI, CoreBluetooth, iOS 17+):

- scan and connect to SmartShunt, show cached data when disconnected;
- dashboard: SOC, voltage, current (charge/discharge), mode, capacities,
  temperature, alerts, current session;
- history of recent sessions (charged/discharged per session, duration, minima);
- settings and BQ configuration (battery, shunt, capacity, thresholds,
  calibration);
- diagnostics (raw BQ registers, versions, errors);
- local notifications for alerts; iOS background limitations are explained to
  the user;
- time synchronization with ESP on connect.

Details are in [`ios-app.md`](ios-app.md).

## 6. Non-Functional Requirements

### 6.1 NFR-01. Power Consumption

- Average current in SLEEP (option A, 60 s poll interval, BLE off): **no more
  than 0.5 mA**; at 300 s interval — no more than 0.3 mA (target 0.25 mA).
- Total quiescent consumption of the system (BQ + divider + LDO + ESP) shall
  not noticeably affect a 45 Ah battery: target budget ≤ 12 mAh/day.
- In active modes power is supplied by the alternator/engine; allowable average
  ESP current while advertising/connected is up to 40 mA.
- In SLEEP ESP shall not advertise BLE and shall not hold a connection (except
  for the alert window or an allowed connection).

### 6.2 NFR-02. Reliability and Safety

- Recovery after I²C faults (NACK, timeout, stuck SDA), watchdog, brown-out
  detection.
- Configuration and sessions are stored with CRC and version; a corrupted record
  does not block boot (last valid copy/defaults are used).
- BQ Data Flash writes are forbidden when voltage is below `Flash Update OK
  Cell Volt`, during cranking, and while driving; after a write — BQ reset,
  read-back and verification.
- Protection against draining the battery by the device itself: below 10.5 V
  when charging is impossible, enter the lowest-power mode and raise an alert.
- Automotive power protection: fuse, TVS, reverse polarity protection,
  filtering; see [`hardware.md`](hardware.md).

### 6.3 NFR-03. Software Security

- BLE: LE Secure Connections + bonding; configuration and calibration commands
  require authentication; PIN brute-force protection (delay/lockout).
- No secrets/keys sent in plain text; PIN stored as a hash.
- Firmware update (DFU) is optional, via a separate protected mode (see
  [`roadmap.md`](roadmap.md)); without DFU, flashing is done over USB.

### 6.4 NFR-04. Performance and Usability

- Time from ignition wake-up to BLE advertising: ≤ 2 s.
- Detection latency of vehicle wake-up (door opening, current rise) at 60 s poll
  interval: average ≤ 60 s, maximum ≤ 120 s (option A).
- Telemetry update rate while connected: 1 Hz.
- Application UI in English (primary); units understandable to a car owner
  without special training.

### 6.5 NFR-05. Maintainability

- Rust firmware: `no_std` + Embassy + esp-hal/esp-radio + trouble-host (primary;
  alternative esp-idf-svc + NimBLE, see [`architecture.md`](architecture.md));
  business logic is isolated from hardware and covered by host tests.
- Single source of truth for protocol and configuration is the documentation in
  `docs/`.
- All code, identifiers, logs, and comments are in English.

## 7. Limitations and Assumptions

1. **BQ34Z100-G1 current range:** `Current()`/`AverageCurrent()` registers are
   signed 16-bit in mA, i.e. ±32.767 A. At 200–500 A cranking current the
   readings saturate; the integral over a 1–3 s crank is underestimated, but its
   contribution to a 45 Ah capacity is small (< 0.2 %). Accurate cranking current
   measurement is not a goal; detecting the event and voltage sag is.
2. **0.25 mΩ shunt:** at 50 mA the sense voltage is only 12.5 µV; BQ resolution
   and noise may prevent reliable measurement below 0.2–0.5 A. This affects
   SLEEP/WAKE thresholds and the parking-current alert; bench verification is
   required, and thresholds/circuit may need adjustment. `CC Gain ≈ 19.072` must
   be verified against BQ limits.
3. **PbA and Impedance Track:** accurate SOC and capacity learning require a
   suitable ChemID (PbA), proper charge termination voltage/current settings,
   and periodic full charges; short trips may cause SOC error. ESP maintains an
   independent coulomb-based capacity estimate.
4. **Phone connectivity:** alerts reach the user only when ESP is active and the
   phone is within BLE range (or on the next connection, from stored data).
   There is no GSM/LTE modem in the system.
5. **iOS:** background BLE is restricted by iOS policies; the application does
   not guarantee permanent background connectivity (details in
   [`ios-app.md`](ios-app.md)).
6. **Automotive rail:** the 12 V rail contains load-dump transients; protection
   ratings and LDOs must have adequate margin.

## 8. Acceptance Criteria

| ID | Criterion | Verification |
|---|---|---|
| AC-01 | BQ34Z100-G1 responds at 0x55, all registers are readable, values are plausible | [`testing.md`](testing.md), bench |
| AC-02 | Voltage calibrated: error ≤ ±0.5 % over 10–15 V | Multimeter + calibration |
| AC-03 | Current calibrated: error ≤ ±1 % at current ≥ 1 A and ≤ ±0.05 A at zero | Load + ammeter |
| AC-04 | Mode state machine correctly distinguishes CHARGING, DISCHARGING, SETTLING, SLEEP, WAKE on bench and in vehicle | testing.md scenarios |
| AC-05 | Sessions persist (at least 16), per-session charge/discharge match a reference meter within ±5 % | Bench with calibrated current |
| AC-06 | Real capacity estimate updates after a full cycle and shows confidence | Bench charge/discharge |
| AC-07 | iOS application reads/writes battery, shunt, and threshold parameters; BQ write is verified by read-back | App + bench |
| AC-08 | Alerts are raised when thresholds are crossed and shown in the application (including SLEEP alert window) | Bench/vehicle |
| AC-09 | Average SLEEP current ≤ 0.5 mA at 60 s poll (≤ 0.3 mA at 300 s) | Current consumption measurement |
| AC-10 | Ignition/ACC wake-up: BLE advertising ≤ 2 s; activity detection in SLEEP ≤ 2 poll periods | Bench/vehicle |
| AC-11 | Firmware builds without warnings; host tests and clippy pass | CI / `cargo test`, `cargo clippy` |
| AC-12 | Configuration and sessions survive power removal; a corrupted record does not break boot | Reset/corruption test |
| AC-13 | Device runs in the vehicle for 2 weeks without excess battery drain or hangs | Long-term vehicle test |

## 9. Milestones

1. **M0. Prototype and risk retirement:** ESP32-C6 board selection, Rust BLE
   stack (trouble-host/esp-radio) on C6, BQ I²C reads, bench validation of the
   0.25 mΩ shunt and `CC Gain` range.
2. **M1. BQ34Z100-G1 driver and calibration:** registers, Data Flash,
   Unseal/Seal, calculation and writing of 12 V PbA parameters, voltage/current
   calibration.
3. **M2. Mode state machine and power:** states, SLEEP/WAKE, deep sleep, current
   consumption measurement, GPIO wake-up.
4. **M3. Session accounting, capacity, alerts, storage.**
5. **M4. BLE service, protocol, security.**
6. **M5. iOS application.**
7. **M6. Bench and vehicle testing, acceptance.**

Details are in [`roadmap.md`](roadmap.md).

## 10. Open Questions

See [`open-questions.md`](open-questions.md). Key items: ESP32-C6 board/module and
pinout, ESP LDO control scheme (option A/B), availability of ignition/ACC signal,
exact battery model and capacity, PbA ChemID, minimum iOS version, PIN/passkey
requirements.
