//! Shared binary protocol types: modes, bitmasks, device info, errors.

use super::telemetry::DEVICE_INFO_LEN;

/// Operating mode reported in telemetry and manufacturer data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Mode {
    #[default]
    Boot = 0,
    Charging = 1,
    Discharging = 2,
    Settling = 3,
    Sleep = 4,
    Wake = 5,
    Fault = 6,
}

impl Mode {
    pub const ALL: [Mode; 7] = [
        Mode::Boot,
        Mode::Charging,
        Mode::Discharging,
        Mode::Settling,
        Mode::Sleep,
        Mode::Wake,
        Mode::Fault,
    ];

    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Mode::Boot),
            1 => Some(Mode::Charging),
            2 => Some(Mode::Discharging),
            3 => Some(Mode::Settling),
            4 => Some(Mode::Sleep),
            5 => Some(Mode::Wake),
            6 => Some(Mode::Fault),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// True while the ESP is expected to sample at 1 Hz and keep BLE available.
    pub const fn is_active(self) -> bool {
        !matches!(self, Mode::Sleep)
    }
}

/// Alert bitmask, see `docs/ble-protocol.md` section 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AlertFlags(u16);

impl AlertFlags {
    pub const NONE: Self = Self(0);
    pub const LOW_SOC_WARN: Self = Self(0x0001);
    pub const LOW_SOC_CRIT: Self = Self(0x0002);
    pub const LOW_VOLTAGE_WARN: Self = Self(0x0004);
    pub const LOW_VOLTAGE_CRIT: Self = Self(0x0008);
    pub const CHARGE_RECOMMENDED: Self = Self(0x0010);
    pub const NO_FULL_CHARGE: Self = Self(0x0020);
    pub const HIGH_TEMP: Self = Self(0x0040);
    pub const LOW_TEMP: Self = Self(0x0080);
    pub const CRANK_SAG_WEAK: Self = Self(0x0100);
    pub const HIGH_DARK_CURRENT: Self = Self(0x0200);
    pub const OVERVOLTAGE: Self = Self(0x0400);
    pub const DEEP_DISCHARGE: Self = Self(0x0800);
    pub const SENSOR_FAULT: Self = Self(0x1000);
    pub const GAUGE_UNCONFIGURED: Self = Self(0x2000);
    pub const CAPACITY_FADE: Self = Self(0x4000);
    pub const CONFIG_ERROR: Self = Self(0x8000);

    pub const CRITICAL: Self = Self(
        Self::LOW_SOC_CRIT.0
            | Self::LOW_VOLTAGE_CRIT.0
            | Self::DEEP_DISCHARGE.0
            | Self::SENSOR_FAULT.0
            | Self::CONFIG_ERROR.0,
    );

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn from_bits(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Bits set in `self` that are not set in `previous`.
    pub const fn newly_set(self, previous: Self) -> Self {
        Self(self.0 & !previous.0)
    }

    pub const fn changed(self, previous: Self) -> Self {
        Self(self.0 ^ previous.0)
    }

    pub const fn has_critical(self) -> bool {
        (self.0 & Self::CRITICAL.0) != 0
    }
}

impl core::ops::BitOr for AlertFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for AlertFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Reason for the most recent boot, reported in Device Info and log events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BootReason {
    Cold = 0,
    Timer = 1,
    IgnitionGpio = 2,
    AuxGpio = 3,
    Watchdog = 4,
    Brownout = 5,
    BleOrDfu = 6,
}

impl BootReason {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Cold),
            1 => Some(Self::Timer),
            2 => Some(Self::IgnitionGpio),
            3 => Some(Self::AuxGpio),
            4 => Some(Self::Watchdog),
            5 => Some(Self::Brownout),
            6 => Some(Self::BleOrDfu),
            _ => None,
        }
    }
}

/// Firmware capability bits for Device Info.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities(u8);

impl Capabilities {
    pub const NONE: Self = Self(0);
    pub const DFU: Self = Self(1 << 0);
    pub const POWER_GATED: Self = Self(1 << 1);
    pub const EXTERNAL_TEMP: Self = Self(1 << 2);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }
}

/// 32-byte Device Info characteristic payload, see `docs/ble-protocol.md` section 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceInfo {
    pub fw_major: u8,
    pub fw_minor: u8,
    pub fw_patch: u8,
    pub hw_rev: u16,
    pub bq_device_type: u16,
    pub bq_fw_version: u16,
    pub boot_reason: BootReason,
    pub reset_reason: u8,
    pub uptime_s: u32,
    pub unix_time_s: u32,
    pub config_version: u8,
    pub session_count: u8,
    pub max_sessions: u8,
    pub capabilities: Capabilities,
    pub device_uid: [u8; 8],
}

impl DeviceInfo {
    pub const VERSION: u8 = 1;

    pub fn encode(&self) -> [u8; DEVICE_INFO_LEN] {
        let mut out = [0u8; DEVICE_INFO_LEN];
        out[0] = Self::VERSION;
        out[1] = self.fw_major;
        out[2] = self.fw_minor;
        out[3] = self.fw_patch;
        out[4..6].copy_from_slice(&self.hw_rev.to_le_bytes());
        out[6..8].copy_from_slice(&self.bq_device_type.to_le_bytes());
        out[8..10].copy_from_slice(&self.bq_fw_version.to_le_bytes());
        out[10] = self.boot_reason.as_u8();
        out[11] = self.reset_reason;
        out[12..16].copy_from_slice(&self.uptime_s.to_le_bytes());
        out[16..20].copy_from_slice(&self.unix_time_s.to_le_bytes());
        out[20] = self.config_version;
        out[21] = self.session_count;
        out[22] = self.max_sessions;
        out[23] = self.capabilities.bits();
        out[24..32].copy_from_slice(&self.device_uid);
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() != DEVICE_INFO_LEN {
            return Err(ProtocolError::InvalidLength);
        }
        if bytes[0] != Self::VERSION {
            return Err(ProtocolError::UnsupportedVersion);
        }
        let boot_reason =
            BootReason::from_u8(bytes[10]).ok_or(ProtocolError::InvalidArgument)?;
        let mut device_uid = [0u8; 8];
        device_uid.copy_from_slice(&bytes[24..32]);
        Ok(Self {
            fw_major: bytes[1],
            fw_minor: bytes[2],
            fw_patch: bytes[3],
            hw_rev: u16::from_le_bytes([bytes[4], bytes[5]]),
            bq_device_type: u16::from_le_bytes([bytes[6], bytes[7]]),
            bq_fw_version: u16::from_le_bytes([bytes[8], bytes[9]]),
            boot_reason,
            reset_reason: bytes[11],
            uptime_s: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            unix_time_s: u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            config_version: bytes[20],
            session_count: bytes[21],
            max_sessions: bytes[22],
            capabilities: Capabilities::from_bits(bytes[23]),
            device_uid,
        })
    }
}

/// Errors produced when encoding or decoding binary protocol objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolError {
    InvalidLength,
    UnsupportedVersion,
    InvalidArgument,
    InvalidFrameType,
    PayloadTooLarge,
    CrcMismatch,
    OffsetMismatch,
    MessageMismatch,
    Busy,
    Timeout,
}
