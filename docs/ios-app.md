# iOS Application Specification

## 1. Goals and Constraints

A simple native iPhone application to monitor and configure SmartShunt over BLE.
It is not a cloud product: no account, no server, no telemetry upload. All data
comes from ESP32-C6 over BLE and is cached locally.

| Item | Choice |
|---|---|
| Language / UI | Swift 6, SwiftUI |
| Minimum iOS | iOS 17 (confirm in [`open-questions.md`](open-questions.md)) |
| BLE | CoreBluetooth (`CBCentralManager`, `CBPeripheral`) |
| Notifications | UserNotifications (local only) |
| Persistence | SwiftData or a lightweight JSON file for cached telemetry/sessions; UserDefaults for app settings |
| Dependencies | None required (custom binary codec + `Foundation` JSON) |
| Localization | English primary (docs and UI in English) |

Role: central device; scans for the SmartShunt service UUID, connects, bonds,
discovers GATT, enables notifications, synchronizes time, reads status/config,
streams telemetry, sends framed JSON commands.

## 2. Screens

### 2.1 Onboarding / Device Scan

- Request Bluetooth permission with explanation.
- Scan for the service UUID `8f1d0001-...`; list devices: name, RSSI, mode, alert
  badge from manufacturer data.
- Connect: bond/passkey entry (6-digit PIN from the device label), then time sync
  and initial data load.
- Remember the last device UUID for reconnects; auto-reconnect while app is
  active/background-capable.

### 2.2 Dashboard

Shown immediately with cached data when disconnected (data age banner "Last
updated X min ago"). When connected, live at 1 Hz:

- Large SOC gauge/ring (0–100 %) with coloring: normal > 50 %, warning 30–50 %,
  critical < 30 %.
- Battery voltage (V, two decimals) and current (A, sign with "Charging" /
  "Discharging" label and arrow).
- Mode chip: BOOT / CHARGING / DISCHARGING / SETTLING / SLEEP / WAKE / FAULT.
- Capacity block: Remaining / Full Charge Capacity (BQ), ESP estimate with
  confidence, Design capacity; Qmax.
- Temperature (°C), cranking count in the current session.
- Active alert banners (critical first) with human-readable explanations and
  the reason(s) for "Charge from home charger".
- "Current session" card: charged Ah, discharged Ah, duration, SOC start/end,
  voltage min/max.
- Last full charge date, time since last sync.

### 2.3 Sessions History

- List of the last N sessions (newest first), fetched on demand via
  `get_sessions` (paginated 8 per request).
- Row: date/time (or "Before time sync"), duration, charged Ah, discharged Ah,
  SOC start -> end, min voltage, cranking count, weak-crank icon.
- Detail view with all fields and flags; "Clear sessions" action (auth,
  confirmation).
- No per-second history graph is stored on the device; a live chart may be drawn
  while connected from telemetry notifications only.

### 2.4 Configuration

Sections with forms, current device values prefilled, client-side validation
mirroring the firmware rules:

1. **Battery:** chemistry (PbA, fixed in v1), series cells, design voltage, design
   capacity (Ah, shown/edited in Ah, sent in mAh), charge/float/terminate
   voltages.
2. **Shunt:** resistance (µΩ), rated current, rated drop, current sign invert.
3. **Thresholds:** mode detection (advanced, collapsed by default) and alerts
   (SOC/voltage warn/crit, temperatures, dark current, crank sag, no-full-charge
   days, capacity fade).
4. **Sessions / power:** retention, SLEEP poll interval, power-gated flag
   (read-only if fixed by hardware capability).
5. **Device:** name, change PIN, factory reset.

Actions:

- **Save to device:** `set_config`, updates ESP flash only; shows diff and
  `config_version`.
- **Write to BQ34Z100-G1:** separate button, `apply_gauge_config` with
  `confirm:true`. Before sending, the app shows the exact fields to be written
  (design capacity/voltage/cells/energy, CC Gain/Delta, Voltage Divider, Pack
  Configuration, etc.), warnings that the gauge is reset, precondition that the
  vehicle is stationary and not cranking. Progress UI shows unseal -> write ->
  verify -> reset -> read back -> seal; result log is displayed and kept until
  dismissed. After `gauge_changed`, reload config and diagnostics.
- **Calibration:** voltage calibration (enter reference multimeter voltage ->
  `calibrate voltage`), current zero, current gain (enter reference current).
  Step-by-step wizard with instructions ("Apply 12.00 V...", "Apply 5.00 A
  discharge..."), precondition checks, result values and confirmation. Never
  allow calibration while driving/cranking; app warns if mode is active.
- **Danger zone:** clear sessions, factory reset (typed confirmation), reboot.

### 2.5 Diagnostics

- Raw BQ registers decoded: voltage, current, avg current, SOC, Remaining/FCC,
  temperature, Flags, FlagsB, Qmax, Device Type, FW version.
- ESP info: firmware version, config version, boot/reset reason, uptime, time
  sync state, wake reason history.
- Active alert bitmask with bit names.
- `read_gauge_df` limited viewer for maintenance (auth), export log as text.
- Link quality (RSSI) and last error code messages.

## 3. Background, Notifications, and Limitations

- Enable `UIBackgroundModes` -> `bluetooth-central`; use CoreBluetooth state
  restoration with the service UUID so a suspended app can be woken by a
  connection/notification while in range.
- Local notifications:
  - new warning/critical alert received in telemetry/event while connected;
  - reconnect after absence: if stored/critical alerts are present, show a
    summary notification with data age.
  - No notifications are possible while ESP is in SLEEP (radio off) or the phone
    is out of range; the app clearly explains this in onboarding and in the UI.
- Alert acknowledgment: the app may suppress repeat local notifications for the
  same alert bit until it clears or a cooldown passes (implementation setting);
  the firmware alert latch is independent.
- Scanning in background is limited by iOS; the app scans with the service UUID
  only and does not promise continuous background scanning.

## 4. Application Architecture

```
ios/SmartShunt/
  App/                SmartShuntApp.swift, AppState, navigation
  BLE/
    BleCentral.swift       CBCentralManager wrapper, scan/connect/reconnect
    GattProfile.swift      UUIDs, characteristic discovery, notify setup
    FrameCodec.swift       framing, fragmentation, CRC32, JSON encode/decode
    TelemetryDecoder.swift 60-byte binary telemetry decode
    DeviceInfoDecoder.swift 32-byte decode
  Models/              Telemetry, DeviceInfo, SessionRecord, DeviceConfig, AlertBit
  Features/
    Onboarding/        ScanView, ConnectView, PinEntryView
    Dashboard/         DashboardView, AlertBanner, SessionCard, LiveChart
    Sessions/          SessionListView, SessionDetailView
    Settings/          ConfigView sections, GaugeWriteView, CalibrationWizard
    Diagnostics/       DiagnosticsView, RawRegistersView
  Services/
    ClockSyncService.swift time_sync on connect
    NotificationService.swift permission, local notifications, suppression
    CacheStore.swift   persisted last telemetry/sessions/config
  Resources/           Assets, Localizable strings (English)
```

Key behaviors:

- On connect: discover service, enable notify on Telemetry/Event, subscribe,
  call `time_sync` with `Date().timeIntervalSince1970`, `ping`, `get_config`,
  `get_sessions` (initial page), read Device Info; handle disconnects with
  exponential backoff reconnect while app is active/background-capable.
- Telemetry decode validates length (60), version, and plausible ranges; bad
  frames are ignored and logged.
- Request queue: one framed request in flight; 5 s timeout with retry/error UI.
- Cache: persist last telemetry, device info, config, session list with
  timestamps; dashboard renders cached data offline with age.
- Accessibility: Dynamic Type, VoiceOver labels for gauges and alerts, color not
  the only alert indicator.
- Error presentation: human-readable messages mapped from protocol error codes
  (e.g. `BQ_FLASH_VOLTAGE_LOW` -> "Battery voltage is too low to write BQ data
  flash; charge the battery first").

## 5. Testing (App)

- Unit tests: `FrameCodec` reassembly/CRC/completeness, telemetry/device-info
  byte decoding with fixture vectors, JSON config validation, alert mapping.
- Mock BLE peripheral (in-process or macOS CoreBluetooth test rig) for UI tests
  without hardware.
- Device integration tests: connect, bond, time sync, live telemetry, config
  read/write, BQ write simulation/real bench, calibration, sessions fetch,
  background notification.
- Golden fixtures generated by Rust host tests to keep app and firmware codecs
  in sync.
