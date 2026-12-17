//! Portable flash record storage for the firmware.
//!
//! Only the generic, HAL-independent storage layer is compiled on the host so
//! its tests run with `cargo test`. Board and application modules are RISC-V
//! only.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod flash;

#[cfg(target_arch = "riscv32")]
pub mod app;
#[cfg(target_arch = "riscv32")]
pub mod board;
