# SmartShunt Hardware

## 1. Block Diagram

```
12V battery (+) -- F1 (0.5-1 A) -- D1/TVS --+-- LDO1 (always-on, 3.3V, Iq<10uA) -- BQ34Z100-G1 REGIN/CE
                                            |
                                            +-- LDO2/load-switch (3.3V, >=500mA, EN) -- ESP32-C6 3V3
                                            |        EN = PWR_HOLD OR WAKE_IGN OR WAKE_AUX
                                            |
                                            +-- R_top 330k -- BAT (pin 4) -- R_bot 20k -- VSS (star)
                                                                  |
                                                            C_BAT 0.1uF

Battery (-) -- SHUNT 0.25 mOhm (75 mV / 300 A) -- STAR GND (chassis/load ground)
                   |  battery side: SRP via 100 Ohm
                   |  star side:    SRN via 100 Ohm + 0.1uF across SRP/SRN at BQ
```

**Important:** the shunt is installed in the negative path between the battery
negative post and chassis/load ground (low side). Board ground (`VSS` of BQ,
ESP GND, LDO grounds) must connect only on the STAR GND side of the shunt. Never
connect board ground to battery negative before the shunt or via USB/debugger/
enclosure, as that bypasses the shunt. USB debugging in the vehicle is allowed
only with ground on STAR GND; when in doubt, disconnect the battery power leads.

## 2. BQ34Z100-G1 Connections

| Pin | Signal | Connection | Notes |
|---:|---|---|---|
| 1 | P2 | VSS | LED output unused |
| 2 | VEN | VSS | Voltage translation enable unused |
| 3 | P1 | VSS | LED output unused |
| 4 | BAT | divider midpoint 330k/20k | ADC input 0.05–1 V, absolute max 5.5 V; never connect battery directly |
| 5 | CE | 3.3 V (LDO1) | Chip enable, always on |
| 6 | REGIN | 3.3 V (LDO1) + 0.1 µF to VSS | Supply |
| 7 | REG25 | 1 µF to VSS | Internal 2.5 V LDO; do not load |
| 8 | VSS | STAR GND | Star point after shunt |
| 9 | SRP | battery side of shunt via 100 Ω | Kelvin pair to shunt |
| 10 | SRN | STAR GND side of shunt via 100 Ω | 0.1 µF differentially across SRP/SRN at IC |
| 11 | TS | VSS (or 10k NTC to VSS) | `TEMPS=0` internal sensor; `TEMPS=1` external NTC (verify in TRM) |
| 12 | HDQ | NC | Unused |
| 13 | SCL | ESP GPIO + 4.7k to 3.3 V | I²C up to 100 kHz (100 kHz preferred for noise immunity) |
| 14 | SDA | ESP GPIO + 4.7k to 3.3 V | Same 3.3 V domain as ESP |

Additional passives: C_REGIN = 0.1 µF, C_REG25 = 1 µF, C_BAT = 0.1 µF (X7R
ceramic, close to the IC). SRP/SRN traces form a twisted pair, as short as
possible, away from power/switching signals.

### 2.1 BAT Voltage Divider

TI recommendations: bottom leg 15–25 kΩ, top leg selected so that maximum pack
voltage at BAT is about 0.9 V; the ADC input loads the bottom leg with roughly
100 kΩ.

Selected values: **R_top = 330 kΩ**, **R_bot = 20 kΩ**, 0.1 % / 25 ppm or
better, C = 0.1 µF.

- Effective bottom leg: `R_bot_eff = 20k || 100k = 16.667 kΩ`.
- At 15 V: `V_BAT = 15 × 16.667 / (330 + 16.667) ≈ 0.721 V` (within 0.05–1 V).
- At 10.5 V: `≈ 0.505 V`; at 16 V: `≈ 0.769 V`.
- Divider current: ≈ 34–45 µA at 12–15 V.
- Theoretical `Voltage Divider`:
  `1000 × (R_top + R_bot_eff) / R_bot_eff = 1000 × 346.667 / 16.667 = 20,800`.
  Refined by multimeter calibration (see [`bq34z100.md`](bq34z100.md)).

Divider drift is not compensated by calibration; use 0.1 % / 25 ppm resistors.

## 3. Shunt and Current Measurement

| Parameter | Value |
|---|---|
| Type | Shunt class 0.5, 75 mV at 300 A |
| Resistance | `R = 0.075 / 300 = 0.00025 Ω = 0.25 mΩ = 250 µΩ` |
| Rated current | 300 A (short-term cranking currents; verify datasheet overload rating) |
| Power dissipation | 2.5 W at 100 A; 22.5 W at 300 A (short-term) |
| Connection | Low side, 4-wire (Kelvin) preferred |

TI starting calibration formulas (must be verified on the bench):

- `CC Gain = 4.768 / R_mΩ = 4.768 / 0.25 = 19.072`
- `CC Delta = 5,677,445 / R_mΩ = 5,677,445 / 0.25 = 22,709,780`

These are calculated starting values only. For 0.25 mΩ, `CC Gain` is far above
typical values (0.9536 for 5 mΩ). The allowed range of `CC Gain`/`CC Delta` and
measurement accuracy must be verified on the bench (see risks in
[`bq34z100.md`](bq34z100.md)).

Sense wiring: SRP on the battery side, SRN on the STAR GND side (this polarity
should report positive current during charging; if the sign is inverted, check
wiring or set `current_invert`). R_SRP = R_SRN = 100 Ω ±1 %, C_SR = 0.1 µF
differential at BQ.

Limitations:

- BQ `Current()`/`AverageCurrent()` are i16 mA, max ±32.767 A; cranking current
  readings saturate.
- At 0.25 mΩ, 50 mA produces 12.5 µV, close to noise/offset; SLEEP/WAKE
  thresholds and the parking-current alert are tuned on the bench. A threshold
  of 0.3–1 A and/or the ignition signal may be required for reliable wake-up
  detection.

## 4. Power Supply

### 4.1 LDO1 — Always-On for BQ34Z100-G1

| Requirement | Value |
|---|---|
| Output | 3.3 V, current ≥ 50 mA (actual need is a few mA) |
| Input | Protected 12 V rail (load-dump margin, ≥ 40 V) |
| Quiescent current | ≤ 10 µA (target ≤ 5 µA) |
| Protection | Reverse polarity, TVS, filter |

### 4.2 LDO2 / Load Switch for ESP32-C6

| Requirement | Value |
|---|---|
| Output | 3.3 V, ≥ 500 mA (BLE TX peaks) |
| Quiescent current | ≤ 10–20 µA (option A) |
| Control | EN: `PWR_HOLD` (ESP GPIO) OR external wake signals |
| Input | Same protected 12 V rail |

## 5. ESP32-C6 Power Control Options

### Option A (Recommended) — Dedicated Always-On LDO + ESP Deep Sleep

- LDO2 stays enabled (EN tied to VIN); ESP32-C6 uses deep sleep with RTC timer
  wake-up every `sleep_poll_s` and GPIO wake-up (`WAKE_IGN` from ignition/ACC,
  optionally `WAKE_AUX`).
- In SLEEP, ESP draws ≈ 7 µA (datasheet typical, measure); LDO2 adds its
  quiescent current.
- Pros: detects vehicle wake-up by current rise without extra wiring; simple
  installation; RTC timer works.
- Cons: LDO2 and ESP remain powered in SLEEP (about 10–20 µA total).

### Option B — Power Gating (ESP Fully Switched Off)

- High-side switch (P-MOSFET) at the LDO2 input; EN is active when:
  - `PWR_HOLD` (ESP GPIO) = 1 — ESP holds its own power after boot;
  - `WAKE_IGN` (ignition/ACC via divider/transistor) = 1;
  - `WAKE_AUX` (external source: low-power timer such as TPL5110/TPL5111, shunt
    current comparator, or door-open signal) = 1.
- After finishing work, ESP releases `PWR_HOLD`; ESP and LDO2 are fully off.
- Without an external timer/comparator, periodic polling in SLEEP is impossible:
  door-open wake-up is only possible via ignition or an external signal. For
  full coverage, add a nano-timer (wake every 1–5 min) or a shunt current
  comparator.
- Note: a shunt current comparator at 0.25 mΩ needs microvolt-level offset and
  adds complexity; option A or a nano-timer is preferred.

The option is fixed by board assembly and the config flag
`power.power_gated` (affects policy: in option B firmware does not arm the RTC
timer wake-up and releases `PWR_HOLD` after work).

## 6. ESP32-C6 Pinout (Proposed, to Be Confirmed for the Selected Module)

| Function | GPIO | Direction | Notes |
|---|---|---|---|
| I2C_SDA | GPIO0 | Bidirectional | 4.7k pull-up to 3.3 V; BQ at 0x55 |
| I2C_SCL | GPIO1 | Output | 4.7k pull-up to 3.3 V |
| PWR_HOLD | GPIO2 | Output | Drives load switch (option B); unused/NC in option A |
| WAKE_IGN | GPIO3 | Input | Ignition/ACC detector output (3.3 V logic), active high; RTC GPIO for deep-sleep wake |
| WAKE_AUX | GPIO4 | Input | Optional external wake/timer/comparator, active high; RTC GPIO |
| STATUS_LED | GPIO5 | Output | Optional heartbeat/status LED |
| USB D-/D+ | GPIO12/13 | — | Native USB Serial/JTAG on modules that expose it |

Avoid strapping pins (GPIO8, GPIO9, GPIO15 on ESP32-C6) for power/wake outputs;
GPIO8/9 are also onboard LED/BOOT button on common DevKitC boards. GPIO4–7 are
JTAG pins; using GPIO4 for WAKE_AUX disables external JTAG, while the built-in
USB Serial/JTAG remains available. Confirm pin availability against the selected
module/board datasheet (in-package flash may reserve pins on some modules).

### 6.1 Ignition/ACC Wake Input

- 12 V ignition/ACC signal -> series resistor (e.g. 100 kΩ) -> divider/clamp
  (e.g. 33 kΩ to GND + 5.1 V Zener or transistor stage) -> 3.3 V logic input.
- Must survive load-dump/transients (TVS, series resistor, clamp) and reverse
  polarity.
- Alternatively use an optocoupler or small N-MOSFET with gate protection; input
  is only a wake/classification signal, not a precision measurement.
- If the vehicle has no easily accessible ACC line, leave `WAKE_IGN` tied low
  and rely on option A periodic polling.

## 7. Protection and Filtering

| Item | Requirement |
|---|---|
| Fuse F1 | 0.5–1 A, on the 12 V tap to the board |
| TVS D1 | Automotive transient/load-dump protection; stand-off > 16 V, clamp < LDO absolute max (LDO rating ≥ 40 V recommended) |
| Reverse polarity | P-MOSFET or series Schottky on the board supply; low-leakage for always-on path |
| EMI filter | Ferrite bead / RC on the 12 V input; 0.1 µF + 10 µF near LDOs |
| ESD | TVS/ESD diodes on wake inputs and external connectors |
| I²C | Short traces, pull-ups near ESP/BQ, optional 33–100 Ω series resistors and ESD protection |
| Grounding | Star point at STAR GND side of shunt; BQ VSS, LDO GND, ESP GND, shield return meet at STAR GND |

## 8. Bill of Materials (Key Items)

| Ref | Part / Class | Qty | Notes |
|---|---|---:|---|
| U1 | ESP32-C6 module/board | 1 | Exact module/board TBD (e.g. ESP32-C6-WROOM-1 or DevKitC-1 for prototype) |
| U2 | TI BQ34Z100-G1 | 1 | TSSOP-14 |
| U3 | LDO1 3.3 V, ultra-low Iq, ≥ 40 V input | 1 | BQ supply |
| U4 | LDO2 3.3 V, ≥ 500 mA, low Iq, ≥ 40 V input | 1 | ESP supply (option A) |
| Q1 | P-MOSFET high-side switch + gate network | 1 | Option B power gating |
| R_shunt | 0.25 mΩ (75 mV / 300 A), class 0.5 | 1 | Low-side, Kelvin |
| R_SRP, R_SRN | 100 Ω ±1 % | 2 | Current sense filter |
| C_SR | 0.1 µF | 1 | Across SRP/SRN at BQ |
| R_top, R_bot | 330 kΩ / 20 kΩ, 0.1 % 25 ppm | 1+1 | BAT divider |
| C_BAT, C_REGIN, C_REG25 | 0.1 µF, 0.1 µF, 1 µF | 3 | BQ passives |
| R_I2C | 4.7 kΩ ±1 % | 2 | I²C pull-ups to 3.3 V |
| F1, D1, Q_rev | Fuse, TVS, reverse-polarity protection | 1 each | Automotive protection |
| C_in | 10 µF + 0.1 µF | 2 | LDO input decoupling |
| C_out | 1 µF + 0.1 µF per LDO | 4 | LDO output decoupling |
| Connectors | Battery +/-, shunt sense JST/terminal, wake input | — | Automotive-grade, keyed |
| NTC (optional) | 10 kΩ NTC on battery negative terminal | 1 | External temperature, `TEMPS=1` |
| R/NTC TS | 10 kΩ (if external NTC) | 1 | Verify TI recommended network |

## 9. Bench Bring-Up Checklist

1. Inspect polarity, fuse, TVS, and grounds; verify no path from board GND to
   battery negative except through the shunt.
2. Power from a current-limited lab supply at 12.0 V (limit 100 mA): measure
   LDO1/LDO2 outputs (3.3 V), total quiescent current, and BQ `REG25` (2.5 V).
3. Verify BQ I²C at 0x55, read `Voltage()` and compare with a multimeter at the
   battery positive terminal; calibrate divider if needed.
4. Apply a known current through the shunt (e.g. 1 A, 5 A, 10 A using a
   calibrated load); check sign and magnitude of `Current()`; calibrate
   `CC Gain`/`CC Delta`.
5. Check low-current behavior (50 mA, 100 mA, 300 mA, 1 A) to assess noise and
   choose SLEEP/WAKE thresholds.
6. Verify voltage divider input stays within 0.05–1 V from 10.5 V to 16 V at
   BAT; verify no overshoot during load-dump simulation.
7. Verify WAKE_IGN input thresholds and deep-sleep wake-up (≤ 2 s to BLE
   advertising).
8. Measure SLEEP current in option A: ESP deep sleep + LDO2 + BQ + divider;
   compare with the 0.5 mA budget.
9. Verify BQ P1/P2/TS/HDQ handling and `TEMPS` configuration.
10. Verify flash write/read and power-cycle retention.

## 10. Risks and Open Hardware Questions

- Exact ESP32-C6 board/module and free GPIOs (see [`open-questions.md`](open-questions.md)).
- Availability of ignition/ACC wire in the vehicle and installation location.
- Option A vs option B power control.
- BQ `CC Gain` validity and low-current resolution with the 0.25 mΩ shunt.
- Heat dissipation/placement of the 300 A shunt under the hood and Kelvin sense
  routing.
- Load-dump level of the specific vehicle and choice of TVS/LDO ratings.
