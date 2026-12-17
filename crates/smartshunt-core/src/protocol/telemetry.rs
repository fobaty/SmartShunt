//! 60-byte telemetry frame and 32-byte device info size constants.

use super::types::{AlertFlags, Mode, ProtocolError};

pub const TELEMETRY_LEN: usize = 60;
pub const TELEMETRY_VERSION: u8 = 1;
pub const DEVICE_INFO_LEN: usize = 32;

/// Status bits byte in telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StatusBits(u8);

impl StatusBits {
    pub const NONE: Self = Self(0);
    pub const SESSION_ACTIVE: Self = Self(1 << 0);
    pub const CHARGING_SEEN: Self = Self(1 << 1);
    pub const FULL_CHARGE_FLAG: Self = Self(1 << 2);
    pub const TIME_SYNCED: Self = Self(1 << 3);
    pub const CONFIG_VALID: Self = Self(1 << 4);
    pub const DF_WRITE_IN_PROGRESS: Self = Self(1 << 5);
    pub const CRANKING_NOW: Self = Self(1 << 6);
    pub const ALERT_WINDOW: Self = Self(1 << 7);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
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

    pub fn set(&mut self, flag: Self, value: bool) {
        if value {
            self.insert(flag);
        } else {
            self.remove(flag);
        }
    }
}

impl core::ops::BitOr for StatusBits {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for StatusBits {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// Telemetry characteristic payload, little-endian, packed, 60 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Telemetry {
    pub mode: Mode,
    pub alert_flags: AlertFlags,
    pub gauge_flags: u16,
    /// Temperature in 0.1 °C.
    pub temperature_dc: i16,
    pub voltage_mv: u16,
    pub soc_pct: u8,
    pub status_bits: StatusBits,
    /// Instantaneous current, mA, positive = charging.
    pub current_ma: i32,
    pub avg_current_ma: i32,
    pub remaining_capacity_mah: u16,
    pub full_charge_capacity_mah: u16,
    pub design_capacity_mah: u16,
    pub capacity_est_mah: u16,
    pub capacity_confidence_pct: u8,
    pub cranking_count: u8,
    pub qmax_mah: u16,
    pub seq: u16,
    pub uptime_s: u32,
    pub unix_time_s: u32,
    pub session_id: u32,
    pub session_charged_mah: u32,
    pub session_discharged_mah: u32,
    pub session_duration_s: u32,
}

impl Telemetry {
    /// Next telemetry sequence number, wrapping at `u16::MAX`.
    pub fn advance_seq(&mut self) {
        self.seq = self.seq.wrapping_add(1);
    }

    pub fn encode(&self) -> [u8; TELEMETRY_LEN] {
        let mut out = [0u8; TELEMETRY_LEN];
        out[0] = TELEMETRY_VERSION;
        out[1] = self.mode.as_u8();
        out[2..4].copy_from_slice(&self.alert_flags.bits().to_le_bytes());
        out[4..6].copy_from_slice(&self.gauge_flags.to_le_bytes());
        out[6..8].copy_from_slice(&self.temperature_dc.to_le_bytes());
        out[8..10].copy_from_slice(&self.voltage_mv.to_le_bytes());
        out[10] = self.soc_pct;
        out[11] = self.status_bits.bits();
        out[12..16].copy_from_slice(&self.current_ma.to_le_bytes());
        out[16..20].copy_from_slice(&self.avg_current_ma.to_le_bytes());
        out[20..22].copy_from_slice(&self.remaining_capacity_mah.to_le_bytes());
        out[22..24].copy_from_slice(&self.full_charge_capacity_mah.to_le_bytes());
        out[24..26].copy_from_slice(&self.design_capacity_mah.to_le_bytes());
        out[26..28].copy_from_slice(&self.capacity_est_mah.to_le_bytes());
        out[28] = self.capacity_confidence_pct;
        out[29] = self.cranking_count;
        out[30..32].copy_from_slice(&self.qmax_mah.to_le_bytes());
        out[32..34].copy_from_slice(&self.seq.to_le_bytes());
        out[34..36].copy_from_slice(&0u16.to_le_bytes());
        out[36..40].copy_from_slice(&self.uptime_s.to_le_bytes());
        out[40..44].copy_from_slice(&self.unix_time_s.to_le_bytes());
        out[44..48].copy_from_slice(&self.session_id.to_le_bytes());
        out[48..52].copy_from_slice(&self.session_charged_mah.to_le_bytes());
        out[52..56].copy_from_slice(&self.session_discharged_mah.to_le_bytes());
        out[56..60].copy_from_slice(&self.session_duration_s.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() != TELEMETRY_LEN {
            return Err(ProtocolError::InvalidLength);
        }
        if bytes[0] != TELEMETRY_VERSION {
            return Err(ProtocolError::UnsupportedVersion);
        }
        let mode = Mode::from_u8(bytes[1]).ok_or(ProtocolError::InvalidArgument)?;
        Ok(Self {
            mode,
            alert_flags: AlertFlags::from_bits(u16::from_le_bytes([bytes[2], bytes[3]])),
            gauge_flags: u16::from_le_bytes([bytes[4], bytes[5]]),
            temperature_dc: i16::from_le_bytes([bytes[6], bytes[7]]),
            voltage_mv: u16::from_le_bytes([bytes[8], bytes[9]]),
            soc_pct: bytes[10],
            status_bits: StatusBits::from_bits(bytes[11]),
            current_ma: i32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            avg_current_ma: i32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            remaining_capacity_mah: u16::from_le_bytes([bytes[20], bytes[21]]),
            full_charge_capacity_mah: u16::from_le_bytes([bytes[22], bytes[23]]),
            design_capacity_mah: u16::from_le_bytes([bytes[24], bytes[25]]),
            capacity_est_mah: u16::from_le_bytes([bytes[26], bytes[27]]),
            capacity_confidence_pct: bytes[28],
            cranking_count: bytes[29],
            qmax_mah: u16::from_le_bytes([bytes[30], bytes[31]]),
            seq: u16::from_le_bytes([bytes[32], bytes[33]]),
            uptime_s: u32::from_le_bytes([bytes[36], bytes[37], bytes[38], bytes[39]]),
            unix_time_s: u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]),
            session_id: u32::from_le_bytes([bytes[44], bytes[45], bytes[46], bytes[47]]),
            session_charged_mah: u32::from_le_bytes([bytes[48], bytes[49], bytes[50], bytes[51]]),
            session_discharged_mah: u32::from_le_bytes([
                bytes[52], bytes[53], bytes[54], bytes[55],
            ]),
            session_duration_s: u32::from_le_bytes([bytes[56], bytes[57], bytes[58], bytes[59]]),
        })
    }
}
