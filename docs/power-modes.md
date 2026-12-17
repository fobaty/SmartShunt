# Power Modes and State Machine

## 1. Mode Definitions

| Mode | Enum | Meaning | ESP32-C6 | BLE | Sampling |
|---|---:|---|---|---|---|
| BOOT | 0 | Reset / wake initialization | Active | Off until classified | Fast |
| CHARGING | 1 | Alternator or charger charges the battery | Active | Advertising/connected | 1 Hz |
| DISCHARGING | 2 | Electronics active, cranking, driving loads | Active | Advertising/connected | 1 Hz |
| SETTLING | 3 | Current decayed; confirming that the car goes to sleep | Active | Advertising/connected | 1 Hz |
| SLEEP | 4 | Car is asleep, only parking loads (dashcam, etc.) | Deep sleep (option A) / off (option B) | Off (except alert window) | Periodic poll |
| WAKE | 5 | Activity detected after sleep; classifying | Active | Advertising | 1 Hz |
| FAULT | 6 | BQ/I²C/config error | Active briefly, then safe sleep schedule | Advertising for alert window | Retry |

Mode is reported in telemetry (`mode` byte).

## 2. State Diagram

```
                 power-on / reset
                        |
                        v
                     +------+
                     | BOOT |----> FAULT (BQ/config error)
                     +--+---+
        charging active |  | discharging active   | ignition / activity
             +----------+  +----------+           +----------+
             v                        v                      v
       +-----------+           +--------------+        +--------+
       | CHARGING  |<--------->| DISCHARGING  |        |  WAKE  |
       +-----+-----+  current  +------+-------+        +---+----+
             |            sign flips   |                    |
             | charge stopped          | current decayed    | classified
             | (hold post_charge_hold) | for settle_s       |
             +-------------+-----------+--------------------+
                           v
                      +----------+
                      | SETTLING |<---- activity returns to CHARGING/DISCHARGING
                      +----+-----+
                           | settle_s elapsed, |I| < sleep_max
                           v
                      +----------+
                      |  SLEEP   |---- wake event (timer delta, |I|>wake, IGN) ---> WAKE
                      +----------+
```

`FAULT` can be entered from any state on persistent sensor/config errors; the
firmware retries and uses a safe sleep schedule with alert flags.

## 3. Transition Conditions

All thresholds are magnitudes in mA; the signed current `I` is positive for
charge, negative for discharge. Values are defaults from configuration and must
be tuned on the bench (low-current resolution of the 0.25 mΩ shunt may require
larger thresholds).

| From -> To | Condition |
|---|---|
| BOOT -> CHARGING | `I ≥ chg_on_ma` for `chg_debounce_s`, or `V > charge_voltage_mv` and `I ≥ chg_on_ma/2` |
| BOOT -> DISCHARGING | `I ≤ −dsg_on_ma` for `dsg_debounce_s`, or `WAKE_IGN` active |
| BOOT -> SLEEP | `|I| < sleep_max_ma` for `settle_s` and no ignition |
| CHARGING -> SETTLING | `I < chg_off_ma` continuously for `post_charge_hold_s` (default 120 s) and no ignition |
| CHARGING -> DISCHARGING | `I ≤ −dsg_on_ma` for `dsg_debounce_s` (loads exceed charging, e.g. charging stopped while electronics still on) |
| DISCHARGING -> CHARGING | `I ≥ chg_on_ma` for `chg_debounce_s` |
| DISCHARGING -> SETTLING | `I > −dsg_off_ma` continuously for `settle_s` |
| SETTLING -> CHARGING / DISCHARGING | `I ≥ chg_on_ma` / `I ≤ −dsg_on_ma` for debounce |
| SETTLING -> SLEEP | `settle_s` elapsed and `|I| < sleep_max_ma` (and no BLE connection; otherwise wait or disconnect after `conn_quiet_s`) |
| SLEEP -> WAKE | On timer poll: charge/discharge condition, or `|I − baseline_ma| ≥ wake_delta_ma`, or `|I| ≥ wake_on_ma`, or `|V − baseline_mv| ≥ wake_delta_mv`; or GPIO `WAKE_IGN`/`WAKE_AUX` (immediate) |
| WAKE -> CHARGING / DISCHARGING | Classification after debounce (`chg_debounce_s` / `dsg_debounce_s`) |
| WAKE -> SLEEP | No activity detected within `wake_timeout_s` (default 10 s) and no BLE connection |
| any -> FAULT | Persistent I²C/BQ error or invalid config; after alert window, periodic retry schedule |
| FAULT -> SLEEP | Retries exhausted; sleep with retry every `sleep_poll_s`; alert flags retained |

### 3.1 Cranking Detection

Detected in DISCHARGING/WAKE as an event, not a separate mode:

- `I ≤ −crank_current_ma` (default 20,000 mA; BQ saturates at 32.7 A, so a
  saturated reading also qualifies) for 0.1–5 s, **or**
- voltage sag `V < crank_voltage_mv` (default 10,000 mV) with discharging
  current.
- Record `cranking_count`, `crank_min_voltage_mv` and set alert if sag
  < `crank_sag_mv` (9,500 mV) or repeated weak cranks.
- Cooldown 10 s against double counting; after a crank, expect CHARGING.

### 3.2 Adaptive Quiescent Baseline in SLEEP

A constant dashcam load in parking mode must not wake the ESP on every poll:

- On entering SLEEP, after SETTLING with no ignition and no BLE connection,
  measure `baseline_ma` (EMA of current magnitude, slow) and `baseline_mv`.
- On each timer poll: read BQ; if `||I| − baseline_ma| < wake_delta_ma` and
  `|I| < wake_on_ma` and `|V − baseline_mv| < wake_delta_mv` and no charge
  condition, update baseline slowly (and persist it at most every 15 min) and
  go back to sleep.
- If the dashcam switches off/on or electronics wake, the step change exceeds
  `wake_delta_ma` (default 300 mA) or `wake_on_ma` (default 1,000 mA) -> WAKE.
- Because 0.25 mΩ low-current readings may be noisy, the baseline filter uses
  `AverageCurrent()` and clips implausible values; if noise exceeds thresholds,
  reliable wake-up requires ignition signal or relaxed thresholds.
- In SLEEP, the BQ keeps integrating coulombs; on the next session start the
  `RemainingCapacity` delta since sleep entry is attributed to the previous
  session (see [`algorithms.md`](algorithms.md)).

## 4. Sleep and Wake Implementation

### 4.1 Option A — Deep Sleep (Recommended)

- Wake sources: RTC timer `sleep_poll_s` (default 60 s; range 30–300 s) and GPIO
  wake on `WAKE_IGN` (high level) / optional `WAKE_AUX`.
- Timer-poll wake path (no BLE): init minimal clocks/I²C, read BQ registers,
  compare with baseline, update RTC-retained state; if no activity, call
  deep sleep again. Target awake time ≤ 0.5–1 s per poll (budget ≤ 1.5 s).
  Persist state to flash only when changed significantly (baseline every
  15 min, alerts on change, session on close) to limit flash wear.
- Activity/ignition wake path: full boot/classification, enable BLE, open or
  continue session, stay awake until SETTLING->SLEEP.
- Before deep sleep: configure wake pins with correct pull and level, stop BLE
  and peripherals, save baseline/alert state, log wake reason.
- After ~60 s of BLE inactivity in an otherwise sleeping car (connection ended
  or `conn_quiet_s` elapsed), return to SLEEP.

### 4.2 Option B — Power Gating

- `power.power_gated = true`: the firmware does not rely on RTC timer wake; on
  boot it sets `PWR_HOLD` high, does the work, and releases `PWR_HOLD` when
  entering SLEEP (hardware cuts LDO2/ESP).
- Wake reasons: `WAKE_IGN`, `WAKE_AUX` (timer/comparator/door), cold boot. The
  external timer (if fitted) determines polling interval independently.
- Ensure `PWR_HOLD` is set as early as possible in boot and released only after
  all flash writes/BLE disconnect are complete.

### 4.3 BLE Connection Policy

- Advertise in active modes; stop advertising in SLEEP.
- While connected: stay awake; telemetry notify 1 Hz.
- On disconnect: keep advertising for `ble_linger_s` (30 s); if nothing
  connects, follow mode policy.
- In a quiescent state (SETTLING/SLEEP-like with only parking load) an external
  phone connection is time-limited: after `conn_quiet_s` (120 s) without
  significant current/voltage change or commands, disconnect gracefully and
  sleep to protect the battery. Any command/activity resets the timer.
- One central device at a time; a new connection request while connected is
  rejected or replaces after disconnect (implementation choice).

### 4.4 Alert Window in SLEEP

- When a new critical alert appears (e.g. low SOC/voltage, sensor fault), on
  the next poll stay awake and advertise with the alert flag in manufacturer
  data for `alert_advertise_s` (default 180 s), allow connection/notify, then
  sleep.
- Do not repeat the alert window more often than `alert_repeat_s` (default
  6 h) for the same unchanged alert set; a new escalation may open a window
  earlier.
- Non-critical alerts are delivered on the next normal connection from stored
  flags.

## 5. Default Thresholds

| Config key | Default | Unit | Notes |
|---|---:|---|---|
| `thresholds.chg_on_ma` | 500 | mA | Charge detection on |
| `thresholds.chg_off_ma` | 200 | mA | Charge ended |
| `thresholds.dsg_on_ma` | 300 | mA | Discharge detection on |
| `thresholds.dsg_off_ma` | 100 | mA | Discharge ended |
| `thresholds.sleep_max_ma` | 100 | mA | Max quiescent current after settle (may need tuning) |
| `thresholds.wake_on_ma` | 1000 | mA | Absolute wake threshold in SLEEP |
| `thresholds.wake_delta_ma` | 300 | mA | Wake on deviation from baseline |
| `thresholds.wake_delta_mv` | 200 | mV | Wake on voltage step |
| `thresholds.chg_debounce_s` | 3 | s | |
| `thresholds.dsg_debounce_s` | 3 | s | |
| `thresholds.settle_s` | 60 | s | |
| `thresholds.post_charge_hold_s` | 120 | s | |
| `thresholds.wake_timeout_s` | 10 | s | |
| `thresholds.crank_current_ma` | 20000 | mA | BQ saturation qualifies |
| `thresholds.crank_voltage_mv` | 10000 | mV | |
| `thresholds.sleep_poll_s` | 60 | s | 30–300 |
| `thresholds.ble_linger_s` | 30 | s | |
| `thresholds.conn_quiet_s` | 120 | s | |
| `thresholds.alert_advertise_s` | 180 | s | |
| `thresholds.alert_repeat_s` | 21600 | s | 6 h |

## 6. Power Budget (Estimates to Be Measured)

| Consumer | Estimate | Notes |
|---|---:|---|
| BQ34Z100-G1 + divider | 0.15–0.25 mA | BQ operating current + 34–45 µA divider; measure |
| LDOs quiescent (2×) | 0.005–0.03 mA | Ultra-low-Iq LDOs |
| ESP deep sleep | ~0.007 mA | Datasheet typical; measure |
| Periodic poll (option A, 60 s, awake 1 s @ 15 mA) | ~0.25 mA | No BLE; scales linearly with awake time; at 300 s ≈ 0.05 mA |
| **Total SLEEP target** | **≤ 0.5 mA at 60 s; ≤ 0.3 mA at 300 s** | ≤ 12 mAh/day target |
| Active advertising | 15–40 mA | While driving/charging (alternator supplies) |

Measurement procedure: high-resolution current meter or sense resistor +
oscilloscope/logging over ≥ 24 h; include periodic poll bursts.

## 7. Edge Cases

- **Home charger connected while parked:** current > `chg_on_ma` detected on
  poll -> WAKE -> CHARGING; after charge ends and hold expires -> SETTLING ->
  SLEEP.
- **Dashcam constant drain:** baseline adaptation prevents wake storms; the
  coulomb delta is attributed to the previous session at next session start.
- **Door opened (electronics wake) before ignition:** current/voltage step above
  baseline -> WAKE; DEBOUNCE -> DISCHARGING; session opens. Latency bounded by
  `sleep_poll_s`.
- **Cranking from sleep:** ignition wake -> DISCHARGING; crank event recorded;
  then CHARGING.
- **Phone connected in parked car:** `conn_quiet_s` disconnect prevents
  indefinite wake; user can perform commands to extend.
- **Low battery protection:** below `deep_discharge_mv` (10,500 mV) and no
  charging, minimize wake frequency (e.g. poll every 300 s), raise critical
  alert, avoid BLE except alert window.
- **BQ not responding:** retries, FAULT, sleep schedule with retries; alert on
  next connection.
- **Clock not synced:** sessions get `time_valid = false`; durations remain
  accurate.
