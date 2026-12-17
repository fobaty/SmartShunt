# Algorithms: Telemetry, Sessions, Capacity, Alerts

## 1. Telemetry Sampling and Validation

In active modes the gauge sampler runs at 1 Hz:

1. Read BQ registers: `Voltage`, `Current`, `AverageCurrent`, `StateOfCharge`,
   `RemainingCapacity`, `FullChargeCapacity`, `Temperature`, `Flags`, `FlagsB`
   (batch reads where possible; retry on I²C error).
2. Validate:
   - voltage 8,000–16,000 mV (vehicle rail; outside -> reject sample, increment
     error counter);
   - current within ±32,767 mA; if `Current` reads saturated, flag
     `CURRENT_CLAMPED` internally for cranking logic;
   - temperature −40…+125 °C;
   - SOC 0–100 %.
3. Filter current: use `AverageCurrent` for mode decisions (smoother) and
   `Current`/averaged value for integration; if the two disagree wildly, prefer
   `AverageCurrent` and mark suspect.
4. Apply `current_invert` if configured: `signed_current = invert ? -raw :
   raw`.
5. Update `gauge_flags`, `qmax`, `fcc`, `remaining`, temperature, alert engine,
   session integrator, capacity estimator, and publish telemetry.

On 3 consecutive I²C failures: set `SENSOR_FAULT`, stop integration,
keep last valid telemetry marked stale; retry with backoff; recover when valid
reads return.

## 2. Session Accounting

### 2.1 Active Session

Session starts when leaving BOOT/SLEEP into an active mode; while active, each
sample (timestamp `dt` seconds since previous sample, monotonic):

```
if signed_current > 0: charged_mah += signed_current * dt / 3600
if signed_current < 0: discharged_mah += -signed_current * dt / 3600
duration_s += dt
update min/max voltage, min SOC, SOC end, min/max temperature
```

Use filtered/smoothed current to reduce noise bias, but never subtract
estimated offsets from coulomb counters after calibration. The tracker is
persisted as an active snapshot at most once per 5 minutes (and on significant
events) to survive power loss; on cold boot a snapshot older than 15 minutes is
closed with flag `ended_by_reboot`.

### 2.2 Session Close and SLEEP Delta Reconciliation

On entering SLEEP (or power gate off):

1. Close the session record: `end_unix` (if time valid), `duration_s`,
   `soc_end`, min/max values, flags, `fcc_mah` snapshot, `capacity_est_mah`.
2. Save `sleep_remaining_mah = RemainingCapacity()` and current `session_id`
   (open tail) in the State region.
3. While asleep, BQ continues integrating. On the next wake:
   - if activity is detected and a new session starts, first read
     `RemainingCapacity()` = `R_now`.
   - `delta = R_now − sleep_remaining_mah` (mAh, signed).
   - if `delta > 0`, add to the previous session's `charged_mah`; if `delta < 0`,
     add `-delta` to `discharged_mah`; extend its end time/duration by elapsed
     time if known; persist the updated record once.
   - if the delta is zero/noise, ignore.
4. A long sleep with dashcam drain is thus attributed to the previous session's
   discharge; a home charge started while asleep is captured when charging wakes
   the ESP and a CHARGING session starts (BQ delta before that wake is added to
   the previous session; charging during the awake session is integrated at
   1 Hz).
5. Limit: if more than the ring capacity of sessions was lost due to repeated
   power cycles without BQ reads, report an anomaly flag on the oldest record.

### 2.3 Session Record

Binary layout (40 bytes, little-endian; also in [`ble-protocol.md`](ble-protocol.md)):

| Offset | Size | Field | Notes |
|---:|---:|---|---|
| 0 | 4 | `session_id` | Monotonic u32, starts at 1; 0 = none |
| 4 | 4 | `start_unix` | 0 if time unknown |
| 8 | 4 | `end_unix` | 0 if open/unknown |
| 12 | 4 | `duration_s` | Active + attributed sleep time |
| 16 | 4 | `charged_mah` | Signed current integral (>0) |
| 20 | 4 | `discharged_mah` | Magnitude of discharge (>0) |
| 24 | 2 | `v_min_mv` | |
| 26 | 2 | `v_max_mv` | |
| 28 | 2 | `fcc_mah` | BQ FCC snapshot at close |
| 30 | 2 | `capacity_est_mah` | ESP estimate at close |
| 32 | 1 | `soc_start` | % |
| 33 | 1 | `soc_end` | % |
| 34 | 1 | `min_soc` | % |
| 35 | 1 | `flags` | bit0 `time_valid`, bit1 `cranking_seen`, bit2 `ended_by_sleep_delta`, bit3 `ended_by_reboot`, bit4 `weak_crank` |
| 36 | 1 | `cranking_count` | |
| 37 | 1 | `temp_min_c` | i8 |
| 38 | 1 | `temp_max_c` | i8 |
| 39 | 1 | `reserved` | 0 |

Retention: ring buffer of N records (default 16, range 8–32); `clear_sessions`
resets the ring but keeps counters/state.

## 3. Real Capacity Estimation

Two sources are shown in telemetry:

- `full_charge_capacity_mah` and `qmax_mah` — BQ34Z100-G1 values (primary).
- `capacity_est_mah` + `capacity_confidence_pct` — ESP estimate.

ESP estimator:

- **Charge-based sample:** when a session ends with a full-charge indication
  (BQ `FC` flag set or SOC reached 100 %): `Q_in = charged_mah` (plus attributed
  sleep charge before FC, if any); `soc0 = soc_start` (or SOC at previous full
  charge). If `soc0 ≤ 70 %` (ΔSOC ≥ 30 %):
  `C_sample = Q_in / (1 − soc0/100)`.
- **Discharge-based sample:** when SOC decreased from `soc_high` to `soc_low`
  within a session with stable current sign and no charging, `ΔSOC = soc_high −
  soc_low ≥ 30 %`: `C_sample = discharged_mah / (ΔSOC/100)`.
- Reject sample if: sensor fault, significant time with implausible data,
  cranking events with saturation that overlap a large fraction (> 20 %) of
  charge, temperature outside 0–45 °C, or `C_sample` outside 20–150 % of design
  capacity.
- Update EMA: `capacity_est = round(0.7 × capacity_est + 0.3 × C_sample)`
  (first sample sets the estimate). Confidence: starts at 0; each accepted
  sample `confidence = min(100, confidence + 25 + ΔSOC/2)`; decays by 1 per
  week without samples; reset to 0 on config change/factory reset.
- Store `sample_count`, `last_sample_unix`, `capacity_est_mah`, and the EMA
  state in the State region.
- BQ `FullChargeCapacity`/`Qmax` are never modified automatically. The app can
  show both values and offer an explicit "sync design capacity" action through
  the normal confirmed BQ config write (optional, not automatic).

## 4. Alert Engine

Alert bitmask (u16, full bit list in [`ble-protocol.md`](ble-protocol.md)) is
recomputed every sample in active modes and on each wake in SLEEP; alerts are
latched until the condition clears (hysteresis) or are acknowledged where noted.
All thresholds come from configuration.

| Alert | Default condition | Notes |
|---|---|---|
| LOW_SOC_WARN / CRIT | SOC ≤ 50 % / ≤ 30 % | Active while not charging? Also shown during charging with hysteresis; critical still applies |
| LOW_VOLTAGE_WARN / CRIT | V ≤ 12,200 / 11,900 mV | Evaluated when not charging and after settle (avoid loaded voltage during cranking) |
| CHARGE_RECOMMENDED | Any of: LOW_SOC_CRIT, LOW_VOLTAGE_CRIT, negative net balance over last 3 sessions, no full charge > 14 days | Aggregate "charge from home charger" banner + notification |
| NO_FULL_CHARGE | SOC < 95 % for > `no_full_charge_days` (14) | Timestamp of last FC/SOC≥95 % |
| CRANK_SAG_WEAK | Min cranking voltage < 9,500 mV, or ≥ 2 weak cranks in last 5 sessions | Event-driven |
| HIGH_DARK_CURRENT | In SLEEP `|I| > dark_current_ma` (150 mA) sustained > `dark_current_duration_s` (1800 s) after baseline settle | Reliability depends on shunt resolution; tune/disable if noisy |
| HIGH_TEMP / LOW_TEMP | T > 60 °C / T < −20 °C | |
| OVERVOLTAGE | V > 15,000 mV | |
| DEEP_DISCHARGE | V < 10,500 mV | Critical |
| CAPACITY_FADE | `capacity_est_mah < 60 %` of design capacity with confidence ≥ 50 | |
| SENSOR_FAULT | I²C/BQ read error or implausible data | |
| GAUGE_UNCONFIGURED | BQ config not provisioned/validated (design capacity zero/unverified flag) | After M1 |
| CONFIG_ERROR | Corrupted config/CRC fallback | |

### 4.1 Hysteresis and Delivery

- Clear thresholds (hysteresis): SOC +5 %, voltage +200 mV, temperature ±5 °C,
  dark current below 70 % of threshold. Alerts clear only when the clear
  condition holds continuously for 60 s (or one wake sample in SLEEP).
- `alerts_changed` event is emitted on any bit change while connected; the app
  shows a local notification for newly set warning/critical bits.
- In SLEEP, new critical bits trigger the alert window (BLE advertising with
  alert flag for `alert_advertise_s`, rate-limited by `alert_repeat_s`); non-
  critical bits wait until the next connection.
- The app shows the data age and cached alert state when disconnected; on
  reconnect it fetches current telemetry and alert flags.
- Rule evaluation must be deterministic and unit-tested with a table of
  timestamped samples (host tests).

### 4.2 "Charge from Home Charger" Logic

`CHARGE_RECOMMENDED` is set when any condition holds (all configurable):

1. SOC ≤ `soc_crit_pct` (30 %) or rest voltage ≤ `voltage_crit_mv` (11,900 mV)
   in SLEEP/SETTLING context; or
2. net energy balance over last 3 closed sessions is negative: sum of
   `charged_mah` < sum of `discharged_mah` by more than 5 % of design capacity,
   or average end-of-session SOC < 60 %; or
3. no full charge (SOC ≥ 95 % / FC) for more than `no_full_charge_days`
   (14 days); or
4. two or more weak cranking events in the last 5 sessions.

The app displays a prominent card "Charge the battery with a home charger" with
the reasons that triggered it and the last full-charge date. The alert clears
after a qualifying full charge (SOC ≥ 95 % at end of a charging session) or
after the user acknowledges it in the app while conditions are no longer
critical.

## 5. Persistence and Time Handling

- Active session snapshot: written to flash at most every 5 minutes while
  active and on key events (mode change, cranking, full charge).
- Closed session: written immediately when entering SLEEP; if a sleep-delta
  reconciliation follows, one additional write updates the record.
- State region: baseline, last remaining capacity, last full-charge timestamp,
  capacity estimator state, alert latch, Unix time offset, wake reason; written
  on SLEEP entry/exit and on significant changes.
- Config region: two copies with sequence number and CRC32; latest valid copy
  wins; factory defaults if both invalid (`CONFIG_ERROR` set).
- Time: when phone sends `time_sync`, store `unix_offset = unix_time − uptime`;
  `time_valid = true`; persist offset; sessions created afterwards use it.
  Sessions created before sync keep `time_valid = false` and relative start
  times; the app shows them as "before sync".

## 6. Test Vectors (Host Tests)

- Integrator: constant +10 A for 1 h -> `charged_mah = 10,000`; constant −2 A
  for 30 min -> `discharged_mah = 1,000`; sign changes split correctly.
- Session close/reopen with sleep delta +500 mAh / −300 mAh updates previous
  record and counters.
- Capacity estimator: soc_start 20 %, Q_in 36 Ah -> 45 Ah sample; EMA update;
  reject ΔSOC < 30 %, reject out-of-range values.
- Alert thresholds with hysteresis and clear debounce.
- Config CRC corruption fallback to copy B/defaults.
- Telemetry encode/decode round-trip and CRC32/fragmentation edge cases
  (1-byte, max-size 4096-byte payload).
