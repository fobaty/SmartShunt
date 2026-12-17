# AGENTS.md — SmartShunt

> Project-local layer. Global rules live in [`~/dev/global/AGENTS.md`](../global/AGENTS.md)
> and are loaded automatically in every OpenCode session through
> `~/.config/opencode/AGENTS.md`. Where both apply, global rules take precedence.

## 1. Global rules (always in effect)

- Engineering governance, token economy, execution pipeline, git discipline,
  and quality gates: `~/dev/global/AGENTS.md`.
- Skills: `~/dev/global/skills`; custom agents: `~/dev/global/agents`; commands:
  `~/dev/global/commands`.
- All project documentation (`README*`, `docs/**`, this file) is in English.
- Code, identifiers, logs, and code comments are in English; comments explain
  *why*, not *what*.
- Do not duplicate global rules here. Add only project-specific facts below.

## 2. Project scope containment (absolute)

- This directory is the only workspace. Never read, write, edit, create, move,
  or delete files outside it without explicit approval, and never `cd` or run
  commands against external paths.
- Resolve every target path (expand `~`, `..`, symlinks) before a filesystem or
  shell call; if it escapes this directory, stop and ask the user.
- Never inspect or modify sibling projects under `~/dev/`. Open a separate
  session for another project. Read-only reference material from `~/dev/xbot`
  was used during documentation only with explicit user permission; do not
  access it in future sessions without fresh approval.
- Subagents inherit this boundary.

## 3. Technical specification

- [`docs/TZ.md`](docs/TZ.md) — technical specification (requirements,
  acceptance criteria, milestones, open questions).
- Full documentation map: [`README.md`](README.md).
- Single source of truth for defaults, protocol, and BLE config schema:
  [`docs/ble-protocol.md`](docs/ble-protocol.md) and
  [`docs/power-modes.md`](docs/power-modes.md).

## 4. Project facts

- Purpose: monitor a 12 V PbA starter battery (Toyota Corolla) with
  TI BQ34Z100-G1 and a 75 mV / 300 A (0.25 mΩ) low-side shunt; ESP32-C6 is a
  BLE bridge, session/capacity tracker, and power-mode controller; iOS app is
  the user interface.
- Stack: Rust (`no_std` + Embassy + esp-hal + esp-radio + trouble-host primary;
  esp-idf-svc + NimBLE fallback), iOS SwiftUI + CoreBluetooth (iOS 17+).
- Documentation language: English (strict). Conversation language: user's choice.
- Stage: documentation complete; source code not created yet.
- Planned layout: firmware crate(s) with portable, host-testable logic modules
  (`bq34z100`, `session`, `capacity`, `alerts`, `config`, `ble::protocol`) and
  `ios/SmartShunt/` app sources.
- Expected commands once the project exists:
  - `cargo test --workspace`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo fmt --all -- --check`
  - `cargo build --release`
  - `cargo espflash flash --monitor`
- Key defaults: battery 12 V PbA, 6 cells, 45 Ah (45,000 mAh); shunt 0.25 mΩ;
  BQ at I²C 0x55; CC Gain 19.072; CC Delta 22,709,780; Voltage Divider 20,800
  (theoretical, calibrate); session retention 16; SLEEP poll 60 s; SLEEP current
  target ≤ 0.5 mA (60 s poll) / ≤ 0.3 mA (300 s poll).
- Important limitations: BQ current registers saturate at ±32.767 A; 0.25 mΩ
  shunt has poor low-current resolution (bench-verify thresholds and CC Gain);
  iOS background BLE is limited; no cellular connectivity.
- Git: repository is not initialized at documentation stage; follow global
  branch/push rules when it is.
