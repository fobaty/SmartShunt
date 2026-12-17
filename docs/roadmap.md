# Roadmap and Risks

## 1. Milestones

### M0 — Prototype and Risk Retirement

Deliverables:

- Select ESP32-C6 board/module and finalize pinout/power option.
- Create Rust workspace (`crates/` or single firmware crate + portable logic
  crate) with host-testable modules.
- Verify `esp-radio` + `trouble-host` BLE peripheral on ESP32-C6: advertising,
  custom service, notify, MTU 247, bonding/passkey; measure current.
- Verify BQ34Z100-G1 reads at 0x55 with esp-hal I²C.
- Bench-test the 0.25 mΩ shunt: `CC Gain`/`CC Delta` validity, low-current
  noise (50 mA–1 A), saturation at high current.
- Test vectors and CI skeleton (`cargo test`, clippy, fmt).

Exit criteria: BLE peripheral reliable; shack current and BQ readings
understood; go/no-go decision on primary BLE stack and shunt design.

### M1 — BQ34Z100-G1 Driver and Calibration

- Register read API, validation, retries, bus recovery.
- Data Flash read/write blocks with checksum, unseal/seal/reset.
- Parameter calculation for 12 V PbA 45 Ah and 0.25 mΩ: CC Gain/Delta, Voltage
  Divider, Design Energy/Scale, Flash Update OK Cell Volt.
- Calibration commands (voltage, current zero/gain) with read-back.
- Bench provisioning per [`bq34z100.md`](bq34z100.md); store final DF backup in
  project (non-secret artifact).
- Verify PbA ChemID, capacity field range, IT learning on a full cycle.

Exit criteria: AC-01…AC-03, T-BQ-01…06 pass; documented DF values.

### M2 — Mode State Machine and Power

- Portable state machine with transition table and host tests.
- Gauge sampler (1 Hz active, fast poll in SLEEP), adaptive baseline.
- Deep sleep with RTC timer, GPIO wake (`WAKE_IGN`, `WAKE_AUX`), wake reason.
- Option B support (`PWR_HOLD`, power-gated policy).
- SLEEP alert window; BLE linger/quiet disconnect.
- Power measurement procedure and tuning thresholds.

Exit criteria: AC-04, AC-09, AC-10, T-MODE-01…10, T-PWR-01…04 pass.

### M3 — Sessions, Capacity, Alerts, Storage

- Session integrator, ring buffer, sleep delta reconciliation, snapshots.
- Capacity estimator and confidence.
- Alert engine and hysteresis with unit tests.
- Two-copy config storage, state region, CRC, migration/versioning.
- Time sync and session timestamps.

Exit criteria: AC-05, AC-06, AC-08 (engine), AC-12 pass.

### M4 — BLE Service, Protocol, Security

- GATT service per [`ble-protocol.md`](ble-protocol.md): telemetry notify,
  device info, framed JSON command/event with fragmentation and CRC32.
- Commands: ping, config get/set, sessions, time sync, gauge config/calibration,
  raw diagnostics, PIN change, reboot, factory reset.
- Bonding/security and authorization enforcement.

Exit criteria: AC-07 (protocol part), T-BLE-01…06, T-SEC-01…04 pass; telemetry
decode verified with iOS fixtures.

### M5 — iOS Application

- SwiftUI app: onboarding/scan, dashboard, sessions, config + BQ write wizard,
  calibration wizard, diagnostics, notifications.
- Background BLE mode, cache store, error mapping.
- App unit tests with firmware-generated fixtures.

Exit criteria: AC-07, AC-08 (app part), T-APP-01…08 pass.

### M6 — Integration, Bench, Vehicle, Acceptance

- 72 h bench soak, fault injection.
- Vehicle tests T-VEH-01…08 including two-week soak.
- Final calibration values, thresholds, DF backup, release firmware tag.
- Acceptance evidence for AC-01…AC-13.

## 2. Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| `trouble-host`/`esp-radio` BLE security/MTU gaps | Schedule/security | M0 spike; fallback esp-idf-svc + NimBLE with portable logic |
| 0.25 mΩ shunt resolution / CC Gain range | SOC/mode accuracy | Bench characterization; adjust thresholds; fallback larger shunt/conditioning |
| BQ current saturation > 32.7 A | Cranking energy undercount | Detection via saturation + voltage sag; document small integration error |
| Capacity fields > 32,767 mAh | BQ config mismatch | Verify in bqStudio/TRM; choose scaling or validated capacity |
| PbA IT learning with short trips | SOC drift | Correct ChemID, full-charge alerts, ESP independent capacity estimate |
| iOS background limits | Missing alerts | Document limitation; local notifications when connected/reconnect; alert window |
| Flash wear from frequent state writes | Storage reliability | Rate-limit writes, wear-aware storage, snapshots only on events |
| Automotive transients/grounding | Hardware damage/incorrect current | Protection BOM, star ground, installation checklist, bench load-dump test |
| Power budget exceeded by polling | Battery drain | Option A/B choice; measured poll energy; 300 s interval fallback; option B external timer |
| Scope creep (DFU/LTE/cloud) | Delay | DFU optional/reserved only; no LTE/cloud in v1 |

## 3. Definition of Done (v1)

- Firmware builds warning-free, host tests/clippy/fmt pass.
- AC-01…AC-13 verified with evidence.
- Documentation updated: final BQ Data Flash values, calibrated coefficients,
  measured SLEEP current, known limitations.
- iOS app build instructions and a tagged version; firmware release binary and
  checksum.
- Installation and user guide (short) covering PIN, pairing, warnings,
  charging recommendation, and iOS background limitations.
