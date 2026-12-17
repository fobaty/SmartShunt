# Open Questions and Decisions Needed

Each item lists the recommended default until confirmed. Update this file as
decisions are made.

## Hardware

1. **ESP32-C6 board/module.** Prototype on ESP32-C6-DevKitC-1 vs custom board
   with ESP32-C6-WROOM-1/WROOM-1U. Affects pinout, antenna placement, and
   available GPIOs. *Default:* DevKitC-1 for M0/M1 bench, custom board for
   vehicle.
2. **Power option A vs B.** Option A (always-on LDO + deep sleep + RTC timer +
   GPIO ignition) is recommended because it detects door-open wake-up and gives
   periodic polling. Option B (power gating) needs an external timer or current
   comparator to keep periodic polling. Which option should the first board
   implement? *Default:* option A, with a load switch footprint/jumper for B.
3. **Ignition/ACC signal availability.** Is an ignition/ACC 12 V wire easily
   accessible at the installation location? *Default:* assume yes; provide
   `WAKE_IGN` input; firmware also works without it via polling.
4. **Battery model and capacity.** Exact Toyota Corolla battery (e.g. 45 Ah or
   55 Ah), age/condition, terminal layout. *Default:* 45 Ah design capacity,
   configurable.
5. **Temperature sensor.** Internal BQ sensor (TS to VSS) or external 10 kΩ NTC
   on battery negative terminal? *Default:* internal for prototype; external NTC
   recommended for production accuracy.
6. **Shunt integration.** Location, cable length, Kelvin sense routing, and
   whether the vehicle has a separate BMS/charge path (not applicable to
   Corolla, but verify ground path to chassis). *Default:* low-side in negative
   battery cable at chassis ground; star ground as in [`hardware.md`](hardware.md).
7. **Shunt 0.25 mΩ compatibility.** Does BQ34Z100-G1 accept `CC Gain ≈ 19.072`
   and provide usable accuracy/resolution? If not, is a different shunt or
   signal conditioning acceptable? *Decision after M0 bench test.*
8. **Enclosure/connectors.** Automotive-grade enclosure, connector types, and
   mounting location under hood vs cabin. *Default:* cabin, fused 12 V tap.

## BQ34Z100-G1

9. **PbA ChemID.** Exact chemistry ID from TI chemistry database selected in
   bqStudio. Must be recorded after M1.
10. **Capacity/energy scaling.** Whether 45,000 mAh capacity fields are accepted
    directly or need scaling; which `Design Energy Scale` value is valid.
    *Verify in bqStudio/TRM at M1.*
11. **DF offsets/fields.** Confirm `Flash Update OK Cell Volt` offset, IT
    thresholds (`Dsg/Chg Current Threshold`, `Quit Current`), and whether an
    explicit IT-enable command is required for the tested firmware version.
12. **Provisioning owner.** Initial provisioning in bqStudio on the bench (ESP
    only updates on request), or full provisioning from the iOS app? *Default:*
    bench provisioning in bqStudio + ESP update/calibration commands with
    read-back.

## Firmware / BLE

13. **BLE stack.** Confirm `trouble-host` + `esp-radio` can provide LE Secure
    Connections with Passkey Entry, bonding, and MTU 247 on ESP32-C6; otherwise
    use esp-idf-svc + NimBLE. *Decision at M0.*
14. **Security model.** Static 6-digit Passkey (label) with LE Secure Connections
    is planned. Is app-level unlock PIN plus Just Works bonding acceptable as a
    fallback? *Default:* passkey, fallback unlock PIN.
15. **Power-gated flag.** Should `power.power_gated` be fixed by hardware
    capability (read-only in config) or user-configurable? *Default:* hardware
    capability read-only.
16. **DFU.** Include OTA/DFU in v1 or defer? *Default:* defer; flash via USB,
    protocol reserves `dfu_enter` and capabilities bit.
17. **Diagnostics log storage.** RAM ring buffer only, or persist last N boot/error
    records? *Default:* RAM ring buffer + persisted boot/reset reason.

## iOS

18. **Minimum iOS version.** iOS 17 assumed (SwiftUI features/SwiftData). Accept
    iOS 16 compatibility? *Default:* iOS 17.
19. **Bundle ID, team, device names.** Needed for building/signing on a physical
    iPhone. *To be provided by user before M5.*
20. **App language.** Documentation and UI in English per global rules; Russian
    localization can be added later if required. *Default:* English.
21. **Background alert behavior.** Suppress repeat local notifications for the
    same alert bit for a cooldown (e.g. 6 h) or notify on every reconnect?
    *Default:* suppress repeats, notify on escalation/reconnect with data age.*

## Product / UX

22. **Threshold tuning.** Final SOC/voltage/dark-current thresholds and SLEEP poll
    interval after real vehicle measurements. *Default values in
    [`power-modes.md`](power-modes.md) and [`ble-protocol.md`](ble-protocol.md).*
23. **"Charge from home charger" UX.** Banner only, or also a local notification
    on next connection? *Default:* both (local notification on next connect if
    not already acknowledged).
24. **Session definition.** Confirm that parking discharge (dashcam) should be
    attributed to the preceding session rather than shown as a separate
    "parking" record. *Default:* attributed to previous session with
    `ended_by_sleep_delta` flag.
