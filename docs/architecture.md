# SmartShunt Architecture

## 1. System Overview

```
                 +------------- 12 V vehicle rail (Toyota Corolla) -------------+
                 |       fuse / TVS / reverse protection / filter             |
                 |                                                            |
      +----------+-----------+  +---------------------+  +---------------------+--+
      | LDO1 always-on 3.3 V |  | LDO2 3.3 V (EN/HOLD)|  | Divider 330k/20k -> BAT|
      +----------+-----------+  +----------+----------+  +---------------------+--+
                 |                         |                          |
          +------+-------+        +--------+---------+       +--------+---------+
          | BQ34Z100-G1  |<-I2C-->| ESP32-C6         |       | Shunt 0.25 mΩ    |
          | 0x55         |        | RISC-V, BLE 5.3  |       | low side (neg)   |
          | SRP/SRN<-filter<- shunt (Kelvin)          |       +--------+---------+
          +--------------+        +--------+---------+                |
                                           | BLE               +------+------+
                                     +-----+------+            | Starter /   |
                                     | iPhone     |            | car loads / |
                                     | SmartShunt |            | dashcam     |
                                     +------------+            +-------------+
```

- **BQ34Z100-G1** is always powered, continuously counts coulombs, measures
  voltage/current/temperature, and maintains `RemainingCapacity`,
  `FullChargeCapacity`, `StateOfCharge`, `Qmax`.
- **ESP32-C6** is the BLE bridge, statistics keeper, and mode controller. In
  SLEEP it is in deep sleep (option A) or fully powered down (option B).
- **iPhone** displays data, configures the device, calibrates, and raises
  notifications.

Details: hardware — [`hardware.md`](hardware.md), BQ — [`bq34z100.md`](bq34z100.md),
modes — [`power-modes.md`](power-modes.md), algorithms — [`algorithms.md`](algorithms.md),
protocol — [`ble-protocol.md`](ble-protocol.md).

## 2. Software Stack Selection

### 2.1 Primary Option: Rust `no_std` + Embassy + esp-hal + esp-radio + trouble-host

| Component | Crate / role |
|---|---|
| HAL | `esp-hal` (ESP32-C6 GPIO, I²C, RNG, RTC, sleep) |
| Radio | `esp-radio` (C6 BLE controller, feature `ble`) |
| BLE host | `trouble-host` (GATT/GAP, LE Secure Connections, bonding) |
| Async | `embassy-executor`, `embassy-time`, `embassy-sync`, `embassy-futures` |
| Errors/logging | `defmt` + RTT/USB Serial/JTAG, `heapless` |
| Serialization | JSON commands/config via `serde` + `serde_json` with `alloc`; telemetry and sessions are binary |
| Storage | flash partition: `sequential-storage` or a custom CRC-protected log, binary records |

Pros: minimal sleep current, direct access to deep sleep and RTC/GPIO wake-up,
full control over power, compact image.

Risks: maturity of `esp-radio` + `trouble-host` BLE on ESP32-C6 (security,
bonding, MTU behavior). Retired in milestone M0 by building a minimal BLE
peripheral with notify and bonding on the real board; if limitations are
unacceptable, switch to the alternative.

### 2.2 Alternative: Rust `std` + esp-idf-svc + NimBLE

| Component | Crate |
|---|---|
| Runtime | `esp-idf-svc`, `esp-idf-hal` (ESP-IDF 5.x, NimBLE) |
| Application | `std`, async tasks or threads |
| Storage | NVS (NimBLE bonds), custom partitions/files |

Pros: mature BLE stack with bonding/secure connections out of the box, easier
debugging. Cons: higher consumption and image size, more complex deep-sleep and
wake-up handling, less control over timing.

**Decision:** start with the primary option; record the BLE verification result
at M0. If trouble-host does not provide required bonding/stability, move to
esp-idf-svc + NimBLE while keeping the portable business logic (protocol,
sessions, state machine) independent of HAL.

## 3. Firmware Architecture

### 3.1 Layers and Modules

```
src/
  main.rs               - init, boot/wake scenario selection
  board/                - pinout, HAL init, power, I2C, clocks
  bq34z100/             - BQ34Z100-G1 driver (registers, DF, unseal, calibration)
  gauge/                - polling, filtering, validation, zero-offset
  power/                - CHARGING..WAKE state machine, sleep policy
  session/              - session accumulator, integrator, ring buffer
  capacity/             - real capacity estimation
  alerts/               - alert bitmask computation
  config/               - config model, validation, defaults
  storage/              - config, sessions, metadata, CRC, flash wear
  ble/
    gatt.rs             - GATT service and characteristics
    protocol.rs         - frames, fragmentation, CRC32, JSON commands
    telemetry.rs        - binary telemetry structure
    security.rs         - bonding, PIN, command authorization
  app/                  - Embassy tasks, timers, event queues
  time/                 - uptime, Unix time, phone time sync
```

Rules:

- `bq34z100`, `session`, `capacity`, `alerts`, `config`, and `ble::protocol`
  do not depend on HAL and are tested on the host (`cargo test`).
- The BQ driver works through an `I2cBus` trait (async); host tests use a mock.
- All code, identifiers, logs, comments, JSON keys, and field names are in
  English.

### 3.2 Tasks and Data Flow

```
            +----------------+        +------------------+
 I2C 1 Hz ->| gauge sampler  |------->| state machine    |----> mode, events
            +----------------+        +--------+---------+
                                              |
                    +-------------------------+----------------------+
                    v                         v                      v
            +---------------+        +----------------+     +----------------+
            | session store |        | alerts engine  |     | BLE service    |
            +-------+-------+        +-------+--------+     +-------+--------+
                    |                        |                      |
                    v                        v                      v
            +---------------+        +----------------+     +----------------+
            | flash (ring)  |        | alert flags    |     | telemetry/evt  |
            +---------------+        +----------------+     +----------------+
```

- In active modes the sampler reads BQ every second, updates session
  integrators, capacity estimate, and alerts, and publishes a telemetry frame
  (notify if subscribed).
- The mode state machine consumes filtered currents, voltage, and
  ignition/wake events and decides transitions; when entering SLEEP it persists
  state and calls the sleep routine.
- The BLE task handles connections, framed commands, and notifications. Config
  changing commands are serialized through an application queue to avoid
  conflicts with I²C polling.

### 3.3 Boot and Wake Scenario

1. Reset/deep-sleep wake; firmware determines `wake_reason`: cold boot, timer,
   GPIO ignition, GPIO aux, watchdog, brownout.
2. Init power/GPIO/I²C; read BQ with retries.
3. Load configuration and metadata from flash (two copies, CRC).
4. Fast classification:
   - timer wake in SLEEP -> read BQ, compare with baseline/last state; if no
     activity, go back to sleep without BLE;
   - ignition/activity wake -> start BLE, open/continue a session, run in active
     mode.
5. In active mode: BLE advertising, 1 Hz polling, command handling.
6. Before sleep: close/persist the session (if any), save baseline and wake
   reason, arm wake sources, enter deep sleep (or release `PWR_HOLD` in option B).

### 3.4 Data Storage

Flash partitions (exact addresses depend on the selected board/module partition
table):

| Region | Content | Strategy |
|---|---|---|
| Config A/B | Full configuration + version + CRC32 | Two alternating copies; a new copy is written only after validation |
| Sessions | Ring log of N records + header (head, count, CRC) | Written on session close; active session snapshot no more than once per 5 min |
| State | Last sleep baseline, last_remaining_mah, alert flags, Unix offset | Updated on sleep entry/exit and significant events |
| Bonds | Bonded device keys (trouble-host storage) | Separate region, not erased by configuration updates |

Requirements: CRC32 per record; boot-time read falls back to the previous valid
copy/defaults; wear control (no more than one write per sector per
session/event); struct alignment, little-endian.

### 3.5 Time

- Monotonic time: system timer/uptime; sleep time is accounted for via persisted
  wall-clock offset and wake counters.
- Wall-clock time: no RTC backup battery; Unix time is synced from the phone on
  connect (`time_sync`). Before sync, sessions have `time_valid = false` and
  relative timestamps; after sync, new sessions get valid timestamps.
- Unix offset and `uptime` are periodically persisted to flash.

### 3.6 Error Handling

| Situation | Reaction |
|---|---|
| I²C NACK/timeout | Up to 3 retries with delay; bus recovery (9 SCL pulses); on failure — `SENSOR_FAULT` |
| Implausible BQ values | Plausibility checks (voltage 8–16 V, current within limits, temperature −40…+125 °C); reject and set flag |
| Config CRC error | Fall back to second copy or defaults; `CONFIG_ERROR` flag |
| BQ DF write failure | Abort operation, read back, report to application; restore consistent BQ state (retry/reset per procedure) |
| Watchdog | Reboot; reason saved; classified as cold boot |
| Brown-out | Reset; if repeated, avoid BLE startup, sleep/alert |
| Command queue overflow | `BUSY` response, application retries |

### 3.7 Security

- BLE: LE Secure Connections + bonding; static passkey (printed on the enclosure
  by default, configurable), PIN hash in configuration; `set_config`,
  `apply_gauge_config`, `calibrate`, `factory_reset` are allowed only on an
  encrypted/authenticated link.
- PIN attempt throttling (delay, temporary lockout).
- BQ DF writes are allowed only when safety preconditions hold (see
  [`bq34z100.md`](bq34z100.md)) and the user confirms.
- DFU (if implemented) runs in a separate mode with image signature/CRC
  verification and explicit confirmation.

### 3.8 Testability and Tooling

- Host tests: `cargo test` for protocol (CRC, fragmentation, JSON schemas), mode
  state machine (transition table), session integrators, capacity estimation, DF
  calculations (CC Gain/Delta, Voltage Divider), and alerts.
- Firmware: `cargo build --release`, `cargo clippy -- -D warnings`,
  `cargo fmt --check`; flashing via `espflash`/`cargo-espflash`.
- Logging: `defmt` over RTT/USB Serial/JTAG; ring buffer of recent events in RAM
  with export through the application (diagnostics).
- CI: build, host tests, clippy, formatting; reference firmware artifact.

Expected commands once the project is created:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo build --release
cargo espflash flash --monitor
```
