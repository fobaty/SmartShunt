//! TI BQ34Z100-G1 driver over I²C (`docs/bq34z100.md`).
//!
//! Register and Data Flash access follow the sequences verified on the bench in
//! the `xbot` project: a register pointer write is always issued as a separate
//! I²C transaction from the following read, and every accounting register is
//! little-endian.

pub mod df;
pub mod provisioning;

pub use df::{DfField, BLOCK_LEN};
pub use provisioning::{ProvisionField, ProvisioningPlan};

/// 7-bit I²C address of the fuel gauge.
pub const BQ_ADDRESS: u8 = 0x55;

/// Standard register addresses.
pub mod reg {
    pub const CONTROL: u8 = 0x00;
    pub const STATE_OF_CHARGE: u8 = 0x02;
    pub const REMAINING_CAPACITY: u8 = 0x04;
    pub const FULL_CHARGE_CAPACITY: u8 = 0x06;
    pub const VOLTAGE: u8 = 0x08;
    pub const AVERAGE_CURRENT: u8 = 0x0A;
    pub const TEMPERATURE: u8 = 0x0C;
    pub const FLAGS: u8 = 0x0E;
    pub const CURRENT: u8 = 0x10;
    pub const FLAGS_B: u8 = 0x12;
    pub const DATA_FLASH_CLASS: u8 = 0x3E;
    pub const DATA_FLASH_BLOCK: u8 = 0x3F;
    pub const BLOCK_DATA: u8 = 0x40;
    pub const BLOCK_DATA_CHECKSUM: u8 = 0x60;
    pub const BLOCK_DATA_CONTROL: u8 = 0x61;
}

/// Control subcommands (written as u16 to `CONTROL`).
pub mod control {
    pub const DEVICE_TYPE: u16 = 0x0001;
    pub const FIRMWARE_VERSION: u16 = 0x0002;
    pub const HARDWARE_VERSION: u16 = 0x0003;
    pub const SEAL: u16 = 0x0020;
    pub const RESET: u16 = 0x0041;
    pub const UNSEAL_STEP_1: u16 = 0x0414;
    pub const UNSEAL_STEP_2: u16 = 0x3672;
}

/// Data Flash subclass IDs.
pub mod subclass {
    pub const CONFIG_DATA: u8 = 48;
    pub const CONFIG_REGISTERS: u8 = 64;
    pub const IT_CFG: u8 = 80;
    pub const STATE: u8 = 82;
    pub const CALIBRATION_DATA: u8 = 104;
}

/// `Flags()` register bits. Positions follow the TRM field order listed in
/// `docs/bq34z100.md`; confirm against the TRM during M1 before relying on
/// anything beyond FC/CHG/DSG.
pub mod flags {
    pub const DSG: u16 = 1 << 0;
    pub const SOCF: u16 = 1 << 1;
    pub const SOC1: u16 = 1 << 2;
    pub const CF: u16 = 1 << 3;
    pub const OCVTAKEN: u16 = 1 << 4;
    pub const CHG: u16 = 1 << 5;
    pub const FC: u16 = 1 << 6;
    pub const XCHG: u16 = 1 << 7;
    pub const CHG_INH: u16 = 1 << 8;
    pub const BATLOW: u16 = 1 << 9;
    pub const BATHI: u16 = 1 << 10;
    pub const OTD: u16 = 1 << 11;
    pub const OTC: u16 = 1 << 12;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GaugeError {
    /// Underlying I²C transfer failed (NACK, timeout, bus error).
    Bus,
    InvalidArgument,
    /// Data Flash block checksum read back did not match.
    ChecksumMismatch,
    OutOfRange,
}

/// Minimal I²C bus abstraction so the driver is host-testable.
///
/// The trait intentionally uses native async fns: the firmware runs a single
/// executor on one core and never needs `Send` futures.
#[allow(async_fn_in_trait)]
pub trait I2cBus {
    type Error;
    async fn write(&mut self, address: u8, bytes: &[u8]) -> Result<(), Self::Error>;
    async fn read(&mut self, address: u8, bytes: &mut [u8]) -> Result<(), Self::Error>;
}

/// Raw register snapshot used by the gauge validity layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RawGauge {
    pub state_of_charge_pct: u16,
    pub remaining_capacity_mah: u16,
    pub full_charge_capacity_mah: u16,
    pub voltage_mv: u16,
    pub average_current_ma: i16,
    pub temperature_raw_dk: u16,
    pub flags: u16,
    pub current_ma: i16,
    pub flags_b: u16,
}

impl RawGauge {
    /// Standard register burst `0x02..=0x13` (18 bytes).
    pub fn from_burst(bytes: &[u8; 18]) -> Self {
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let i16_at = |i: usize| i16::from_le_bytes([bytes[i], bytes[i + 1]]);
        Self {
            state_of_charge_pct: u16_at(0),
            remaining_capacity_mah: u16_at(2),
            full_charge_capacity_mah: u16_at(4),
            voltage_mv: u16_at(6),
            average_current_ma: i16_at(8),
            temperature_raw_dk: u16_at(10),
            flags: u16_at(12),
            current_ma: i16_at(14),
            flags_b: u16_at(16),
        }
    }

    pub fn to_burst(&self) -> [u8; 18] {
        let mut out = [0u8; 18];
        out[0..2].copy_from_slice(&self.state_of_charge_pct.to_le_bytes());
        out[2..4].copy_from_slice(&self.remaining_capacity_mah.to_le_bytes());
        out[4..6].copy_from_slice(&self.full_charge_capacity_mah.to_le_bytes());
        out[6..8].copy_from_slice(&self.voltage_mv.to_le_bytes());
        out[8..10].copy_from_slice(&self.average_current_ma.to_le_bytes());
        out[10..12].copy_from_slice(&self.temperature_raw_dk.to_le_bytes());
        out[12..14].copy_from_slice(&self.flags.to_le_bytes());
        out[14..16].copy_from_slice(&self.current_ma.to_le_bytes());
        out[16..18].copy_from_slice(&self.flags_b.to_le_bytes());
        out
    }
}

pub struct Bq34z100<B: I2cBus> {
    bus: B,
    address: u8,
}

impl<B: I2cBus> Bq34z100<B> {
    pub fn new(bus: B) -> Self {
        Self {
            bus,
            address: BQ_ADDRESS,
        }
    }

    pub fn with_address(bus: B, address: u8) -> Self {
        Self { bus, address }
    }

    pub fn release(self) -> B {
        self.bus
    }

    pub async fn write_u8(&mut self, register: u8, value: u8) -> Result<(), GaugeError> {
        self.bus
            .write(self.address, &[register, value])
            .await
            .map_err(|_| GaugeError::Bus)
    }

    pub async fn write_u16(&mut self, register: u8, value: u16) -> Result<(), GaugeError> {
        let le = value.to_le_bytes();
        self.bus
            .write(self.address, &[register, le[0], le[1]])
            .await
            .map_err(|_| GaugeError::Bus)
    }

    pub async fn write_regs(&mut self, register: u8, data: &[u8]) -> Result<(), GaugeError> {
        // Small stack buffer keeps a single I²C transaction for a 32-byte block.
        let mut buf = [0u8; 1 + 32];
        if data.is_empty() || data.len() > 32 {
            return Err(GaugeError::InvalidArgument);
        }
        buf[0] = register;
        buf[1..1 + data.len()].copy_from_slice(data);
        self.bus
            .write(self.address, &buf[..1 + data.len()])
            .await
            .map_err(|_| GaugeError::Bus)
    }

    pub async fn read_u8(&mut self, register: u8) -> Result<u8, GaugeError> {
        let mut out = [0u8; 1];
        self.read_regs(register, &mut out).await?;
        Ok(out[0])
    }

    pub async fn read_u16(&mut self, register: u8) -> Result<u16, GaugeError> {
        let mut out = [0u8; 2];
        self.read_regs(register, &mut out).await?;
        Ok(u16::from_le_bytes(out))
    }

    /// Pointer write followed by a separate read transaction, as required by
    /// the gauge on some masters (confirmed on `xbot`).
    pub async fn read_regs(&mut self, register: u8, out: &mut [u8]) -> Result<(), GaugeError> {
        if out.is_empty() || out.len() > 32 {
            return Err(GaugeError::InvalidArgument);
        }
        self.bus
            .write(self.address, &[register])
            .await
            .map_err(|_| GaugeError::Bus)?;
        self.bus
            .read(self.address, out)
            .await
            .map_err(|_| GaugeError::Bus)
    }

    /// Reads the 18-byte standard register burst in one transaction pair.
    pub async fn read_raw(&mut self) -> Result<RawGauge, GaugeError> {
        let mut buf = [0u8; 18];
        self.read_regs(reg::STATE_OF_CHARGE, &mut buf).await?;
        Ok(RawGauge::from_burst(&buf))
    }

    pub async fn control(&mut self, command: u16) -> Result<(), GaugeError> {
        self.write_u16(reg::CONTROL, command).await
    }

    async fn control_query(&mut self, command: u16) -> Result<u16, GaugeError> {
        self.control(command).await?;
        self.read_u16(reg::CONTROL).await
    }

    pub async fn device_type(&mut self) -> Result<u16, GaugeError> {
        self.control_query(control::DEVICE_TYPE).await
    }

    pub async fn firmware_version(&mut self) -> Result<u16, GaugeError> {
        self.control_query(control::FIRMWARE_VERSION).await
    }

    pub async fn hardware_version(&mut self) -> Result<u16, GaugeError> {
        self.control_query(control::HARDWARE_VERSION).await
    }

    pub async fn unseal(&mut self) -> Result<(), GaugeError> {
        self.control(control::UNSEAL_STEP_1).await?;
        self.control(control::UNSEAL_STEP_2).await
    }

    pub async fn seal(&mut self) -> Result<(), GaugeError> {
        self.control(control::SEAL).await
    }

    pub async fn reset(&mut self) -> Result<(), GaugeError> {
        self.control(control::RESET).await
    }
}

/// Decodes `Temperature()` (0.1 K) into 0.1 °C, rounded to nearest.
pub fn temperature_raw_to_dc(raw_dk: u16) -> i16 {
    let numerator = raw_dk as i32 * 10 - 27315;
    let dc = if numerator >= 0 {
        (numerator + 5) / 10
    } else {
        (numerator - 5) / 10
    };
    dc.clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

/// Converts 0.1 °C to whole °C for session/alerts (rounded half away from zero).
pub fn dc_to_celsius(temperature_dc: i16) -> i8 {
    let dc = temperature_dc as i32;
    let c = if dc >= 0 {
        (dc + 5) / 10
    } else {
        (dc - 5) / 10
    };
    c.clamp(i8::MIN as i32, i8::MAX as i32) as i8
}

/// New `VoltageDivider` from a reference measurement (round half up).
pub fn calibrated_voltage_divider(
    old_divider: u16,
    reference_mv: u16,
    reported_mv: u16,
) -> Option<u16> {
    if reference_mv == 0 || reported_mv == 0 {
        return None;
    }
    let value =
        (old_divider as u64 * reference_mv as u64 + reported_mv as u64 / 2) / reported_mv as u64;
    if value == 0 || value > u16::MAX as u64 {
        None
    } else {
        Some(value as u16)
    }
}

/// Gain ratio `I_ref / I_bq`; rejects zero or opposite-sign readings.
fn gain_ratio(reference_ma: i32, reported_ma: i32) -> Option<f64> {
    if reference_ma == 0 || reported_ma == 0 || (reference_ma < 0) != (reported_ma < 0) {
        return None;
    }
    Some(reference_ma as f64 / reported_ma as f64)
}

/// New `CC Gain` from a reference current, keeping the same ratio rule as
/// `CC Delta` (`docs/bq34z100.md` 5.2).
pub fn calibrated_cc_gain(old_gain: f32, reference_ma: i32, reported_ma: i32) -> Option<f32> {
    let ratio = gain_ratio(reference_ma, reported_ma)?;
    let value = old_gain as f64 * ratio;
    if !value.is_finite() || !(0.1..=1000.0).contains(&value) {
        return None;
    }
    Some(value as f32)
}

/// New `CC Delta` computed with the same ratio as `CC Gain`.
pub fn calibrated_cc_delta(old_delta: u32, reference_ma: i32, reported_ma: i32) -> Option<u32> {
    let ratio = gain_ratio(reference_ma, reported_ma)?;
    let value = old_delta as f64 * ratio + 0.5;
    if !value.is_finite() || value < 1.0 || value > u32::MAX as f64 {
        return None;
    }
    Some(value as u32)
}

/// Safety precondition for any Data Flash write (`docs/bq34z100.md` section 9):
/// gauge healthy, vehicle stationary (not cranking), and cell voltage at or
/// above `Flash Update OK Cell Volt`.
pub fn flash_write_allowed(
    voltage_mv: u16,
    cells_series: u8,
    flash_update_cell_mv: u16,
    cranking: bool,
) -> bool {
    if cranking || cells_series == 0 {
        return false;
    }
    voltage_mv / cells_series as u16 >= flash_update_cell_mv
}
