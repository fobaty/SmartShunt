//! Portable SmartShunt logic shared by the ESP32-C6 firmware and host tests.
//!
//! Everything in this crate is HAL-independent: it must build for the host and
//! for `riscv32imac-unknown-none-elf` without any board-specific code.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod alerts;
pub mod bq34z100;
pub mod capacity;
pub mod config;
pub mod gauge;
pub mod power;
pub mod protocol;
pub mod session;
pub mod storage;
pub mod time;
