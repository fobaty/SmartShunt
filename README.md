# SmartShunt

Firmware (Rust, ESP32-C6) and iOS application for monitoring the 12 V lead-acid
starter battery of a Toyota Corolla through a **TI BQ34Z100-G1** fuel gauge and a
**75 mV / 300 A (0.25 mΩ)** shunt.

ESP32-C6 acts as a BLE bridge between the BQ34Z100-G1 and the phone, wakes
periodically to classify the vehicle state, and stays in deep sleep otherwise so
it does not drain the battery.

## Status

Design stage: full documentation set is prepared. Firmware and iOS application
source code are the next stage.

## Documentation

| Document | Content |
|---|---|
| [`docs/TZ.md`](docs/TZ.md) | Technical specification: goals, requirements, acceptance criteria |
| [`docs/architecture.md`](docs/architecture.md) | System and firmware architecture, stack choice, storage |
| [`docs/hardware.md`](docs/hardware.md) | Hardware: pinout, BQ34Z100-G1, LDOs, power control, protection, BOM |
| [`docs/bq34z100.md`](docs/bq34z100.md) | BQ34Z100-G1 configuration and calibration for 12 V PbA and 0.25 mΩ shunt |
| [`docs/power-modes.md`](docs/power-modes.md) | Operating modes, state machine, sleep and wake-up of ESP32-C6 |
| [`docs/algorithms.md`](docs/algorithms.md) | Telemetry, session accounting, capacity estimation, alerts |
| [`docs/ble-protocol.md`](docs/ble-protocol.md) | GATT service, binary telemetry, JSON commands, configuration |
| [`docs/ios-app.md`](docs/ios-app.md) | iOS application specification (SwiftUI + CoreBluetooth) |
| [`docs/testing.md`](docs/testing.md) | Test plan: bench, vehicle, power, BLE, application |
| [`docs/roadmap.md`](docs/roadmap.md) | Implementation milestones, risks, exit criteria |
| [`docs/open-questions.md`](docs/open-questions.md) | Open questions and decisions requiring confirmation |

## Default Key Parameters

| Parameter | Value |
|---|---|
| Battery | 12 V PbA, 6 cells, 45 Ah (configurable) |
| Charge / cutoff voltage | 14.4 V / 10.5 V |
| Shunt | 0.25 mΩ = 75 mV at 300 A, class 0.5, low side |
| BQ34Z100-G1 | I²C 0x55, CC Gain ≈ 19.072, CC Delta ≈ 22,709,780 |
| Voltage divider | 330 kΩ / 20 kΩ (theoretical `Voltage Divider` = 20,800) |
| Modes | CHARGING, DISCHARGING, SETTLING, SLEEP, WAKE, FAULT |
| SLEEP poll interval | 60 s (configurable 30–300 s) |
| Session retention | last 16 records (8–32) |

## Sources

- TI BQ34Z100-G1 datasheet and Technical Reference Manual (TRM).
- Previous bench work with BQ34Z100-G1 in the `xbot` project
  (`docs/bq34z100.md` in that repository): address 0x55, Unseal/Data Flash block
  procedure, formulas for `CC Gain`, `CC Delta`, and `Voltage Divider`. The
  10s pack values from `xbot` are not reused in SmartShunt; they are recalculated
  for 12 V PbA and 0.25 mΩ.
