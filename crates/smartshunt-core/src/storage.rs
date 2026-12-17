//! CRC-protected binary records for flash: configuration slots, device state
//! and the session ring (`docs/architecture.md` 3.4, `docs/algorithms.md` 5).

use alloc::vec::Vec;

use crate::config::Config;
use crate::protocol::crc32_ieee;
use crate::session::{SessionLog, SessionRecord, MAX_RETENTION, MAX_SESSIONS, SESSION_RECORD_LEN};

pub const CONFIG_MAGIC: u32 = 0x4643_5353;
pub const CONFIG_HEADER_LEN: usize = 16;
pub const CONFIG_RECORD_VERSION: u8 = 1;
pub const CONFIG_MAX_PAYLOAD: usize = 4096;

const STATE_MAGIC: u32 = 0x5441_5453;
const STATE_VERSION: u8 = 2;
/// magic(4) + version(1) + flags(1) + fields(46) + crc32(4).
pub const STATE_LEN: usize = 56;

pub const SESSION_LOG_MAGIC: u32 = 0x474F_4C53;
pub const SESSION_LOG_VERSION: u8 = 1;
pub const SESSION_LOG_HEADER_LEN: usize = 12;
const CRC_LEN: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageError {
    TooLarge,
    InvalidLength,
    InvalidMagic,
    UnsupportedVersion,
    CrcMismatch,
    Malformed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredConfig {
    pub seq: u32,
    pub config: Config,
}

/// Serializes one configuration slot: header + JSON payload + no trailing bytes.
pub fn encode_config_slot(seq: u32, config: &Config) -> Result<Vec<u8>, StorageError> {
    let payload = serde_json::to_vec(config).map_err(|_| StorageError::Malformed)?;
    if payload.is_empty() || payload.len() > CONFIG_MAX_PAYLOAD {
        return Err(StorageError::TooLarge);
    }
    let mut out = Vec::with_capacity(CONFIG_HEADER_LEN + payload.len());
    out.extend_from_slice(&CONFIG_MAGIC.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(&crc32_ieee(&payload).to_le_bytes());
    out.push(CONFIG_RECORD_VERSION);
    out.push(0);
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_config_slot(bytes: &[u8]) -> Result<StoredConfig, StorageError> {
    if bytes.len() < CONFIG_HEADER_LEN {
        return Err(StorageError::InvalidLength);
    }
    let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if magic != CONFIG_MAGIC {
        return Err(StorageError::InvalidMagic);
    }
    let version = bytes[14];
    if version != CONFIG_RECORD_VERSION {
        return Err(StorageError::UnsupportedVersion);
    }
    let seq = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let len = u16::from_le_bytes([bytes[8], bytes[9]]) as usize;
    let crc = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
    if len == 0 || len > CONFIG_MAX_PAYLOAD || bytes.len() != CONFIG_HEADER_LEN + len {
        return Err(StorageError::InvalidLength);
    }
    let payload = &bytes[CONFIG_HEADER_LEN..];
    if crc32_ieee(payload) != crc {
        return Err(StorageError::CrcMismatch);
    }
    let config: Config = serde_json::from_slice(payload).map_err(|_| StorageError::Malformed)?;
    config.validate().map_err(|_| StorageError::Malformed)?;
    Ok(StoredConfig { seq, config })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigSelection {
    pub config: Config,
    pub seq: u32,
    pub from_default: bool,
    pub a_valid: bool,
    pub b_valid: bool,
}

/// Chooses the newer valid slot; falls back to the other slot, then defaults.
pub fn select_config(a: Option<&[u8]>, b: Option<&[u8]>) -> ConfigSelection {
    let slot_a = a.and_then(|bytes| decode_config_slot(bytes).ok());
    let slot_b = b.and_then(|bytes| decode_config_slot(bytes).ok());
    match (slot_a, slot_b) {
        (Some(a), Some(b)) => {
            let a_newer = (a.seq.wrapping_sub(b.seq) as i32) > 0;
            if a_newer {
                ConfigSelection {
                    config: a.config,
                    seq: a.seq,
                    from_default: false,
                    a_valid: true,
                    b_valid: true,
                }
            } else {
                ConfigSelection {
                    config: b.config,
                    seq: b.seq,
                    from_default: false,
                    a_valid: true,
                    b_valid: true,
                }
            }
        }
        (Some(a), None) => ConfigSelection {
            config: a.config,
            seq: a.seq,
            from_default: false,
            a_valid: true,
            b_valid: false,
        },
        (None, Some(b)) => ConfigSelection {
            config: b.config,
            seq: b.seq,
            from_default: false,
            a_valid: false,
            b_valid: true,
        },
        (None, None) => ConfigSelection {
            config: Config::default(),
            seq: 0,
            from_default: true,
            a_valid: false,
            b_valid: false,
        },
    }
}

/// Persistent state written on SLEEP entry/exit and significant events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceState {
    pub time_valid: bool,
    pub sleep_remaining_mah: u16,
    pub baseline_ma: i32,
    pub baseline_mv: u16,
    pub last_alert_flags: u16,
    pub unix_offset_s: u32,
    pub last_full_charge_unix: u32,
    pub capacity_est_mah: u16,
    pub capacity_confidence_pct: u8,
    /// RTC uptime seconds when the dark-current condition first tripped in
    /// SLEEP; 0 means not tripped. Using RTC time avoids a flash write per poll.
    pub dark_start_rtc_s: u32,
    pub capacity_ema_valid: bool,
    pub capacity_sample_count: u32,
    pub capacity_last_sample_unix: u32,
    /// RTC uptime seconds when the device entered SLEEP, used to attribute
    /// elapsed sleep time when reconciling RemainingCapacity.
    pub sleep_start_rtc_s: u32,
    /// RTC uptime seconds when the alert advertising window last opened.
    pub last_alert_rtc_s: u32,
    pub last_wake_reason: u8,
    pub open_session_id: u32,
}

impl Default for DeviceState {
    fn default() -> Self {
        Self {
            time_valid: false,
            sleep_remaining_mah: 0,
            baseline_ma: 0,
            baseline_mv: 0,
            last_alert_flags: 0,
            unix_offset_s: 0,
            last_full_charge_unix: 0,
            capacity_est_mah: 0,
            capacity_confidence_pct: 0,
            dark_start_rtc_s: 0,
            capacity_ema_valid: false,
            capacity_sample_count: 0,
            capacity_last_sample_unix: 0,
            sleep_start_rtc_s: 0,
            last_alert_rtc_s: 0,
            last_wake_reason: 0,
            open_session_id: 0,
        }
    }
}

impl DeviceState {
    pub fn encode(&self) -> [u8; STATE_LEN] {
        let mut out = [0u8; STATE_LEN];
        out[0..4].copy_from_slice(&STATE_MAGIC.to_le_bytes());
        out[4] = STATE_VERSION;
        let mut flags = 0u8;
        if self.time_valid {
            flags |= 1 << 0;
        }
        if self.capacity_ema_valid {
            flags |= 1 << 1;
        }
        out[5] = flags;
        out[6..8].copy_from_slice(&self.sleep_remaining_mah.to_le_bytes());
        out[8..12].copy_from_slice(&self.baseline_ma.to_le_bytes());
        out[12..14].copy_from_slice(&self.baseline_mv.to_le_bytes());
        out[14..16].copy_from_slice(&self.last_alert_flags.to_le_bytes());
        out[16..20].copy_from_slice(&self.unix_offset_s.to_le_bytes());
        out[20..24].copy_from_slice(&self.last_full_charge_unix.to_le_bytes());
        out[24..26].copy_from_slice(&self.capacity_est_mah.to_le_bytes());
        out[26] = self.capacity_confidence_pct;
        out[27..31].copy_from_slice(&self.dark_start_rtc_s.to_le_bytes());
        out[31..35].copy_from_slice(&self.capacity_sample_count.to_le_bytes());
        out[35..39].copy_from_slice(&self.capacity_last_sample_unix.to_le_bytes());
        out[39..43].copy_from_slice(&self.sleep_start_rtc_s.to_le_bytes());
        out[43..47].copy_from_slice(&self.last_alert_rtc_s.to_le_bytes());
        out[47..51].copy_from_slice(&self.open_session_id.to_le_bytes());
        out[51] = self.last_wake_reason;
        let crc = crc32_ieee(&out[..STATE_LEN - CRC_LEN]);
        out[STATE_LEN - CRC_LEN..].copy_from_slice(&crc.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, StorageError> {
        if bytes.len() != STATE_LEN {
            return Err(StorageError::InvalidLength);
        }
        let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if magic != STATE_MAGIC {
            return Err(StorageError::InvalidMagic);
        }
        if bytes[4] != STATE_VERSION {
            return Err(StorageError::UnsupportedVersion);
        }
        let crc = u32::from_le_bytes([
            bytes[STATE_LEN - 4],
            bytes[STATE_LEN - 3],
            bytes[STATE_LEN - 2],
            bytes[STATE_LEN - 1],
        ]);
        if crc32_ieee(&bytes[..STATE_LEN - CRC_LEN]) != crc {
            return Err(StorageError::CrcMismatch);
        }
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let u32_at = |i: usize| {
            u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]])
        };
        let i32_at = |i: usize| {
            i32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]])
        };
        Ok(Self {
            time_valid: bytes[5] & (1 << 0) != 0,
            capacity_ema_valid: bytes[5] & (1 << 1) != 0,
            sleep_remaining_mah: u16_at(6),
            baseline_ma: i32_at(8),
            baseline_mv: u16_at(12),
            last_alert_flags: u16_at(14),
            unix_offset_s: u32_at(16),
            last_full_charge_unix: u32_at(20),
            capacity_est_mah: u16_at(24),
            capacity_confidence_pct: bytes[26],
            dark_start_rtc_s: u32_at(27),
            capacity_sample_count: u32_at(31),
            capacity_last_sample_unix: u32_at(35),
            sleep_start_rtc_s: u32_at(39),
            last_alert_rtc_s: u32_at(43),
            open_session_id: u32_at(47),
            last_wake_reason: bytes[51],
        })
    }
}

/// Serializes the session ring: 12-byte header + 40-byte records + CRC32.
pub fn encode_session_log(log: &SessionLog) -> Vec<u8> {
    let count = log.len();
    let mut out =
        Vec::with_capacity(SESSION_LOG_HEADER_LEN + count * SESSION_RECORD_LEN + CRC_LEN);
    out.extend_from_slice(&SESSION_LOG_MAGIC.to_le_bytes());
    out.push(SESSION_LOG_VERSION);
    out.push(log.retention());
    out.push(count as u8);
    out.push(0);
    out.extend_from_slice(&log.next_id().to_le_bytes());
    for record in log.iter() {
        out.extend_from_slice(&record.encode());
    }
    let crc = crc32_ieee(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    out
}

pub fn decode_session_log(bytes: &[u8]) -> Result<SessionLog, StorageError> {
    if bytes.len() < SESSION_LOG_HEADER_LEN + CRC_LEN {
        return Err(StorageError::InvalidLength);
    }
    let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if magic != SESSION_LOG_MAGIC {
        return Err(StorageError::InvalidMagic);
    }
    if bytes[4] != SESSION_LOG_VERSION {
        return Err(StorageError::UnsupportedVersion);
    }
    let retention = bytes[5];
    if !(crate::session::MIN_RETENTION..=MAX_RETENTION).contains(&retention) {
        return Err(StorageError::Malformed);
    }
    let count = bytes[6] as usize;
    if count > MAX_SESSIONS {
        return Err(StorageError::Malformed);
    }
    let expected_len = SESSION_LOG_HEADER_LEN + count * SESSION_RECORD_LEN + CRC_LEN;
    if bytes.len() != expected_len {
        return Err(StorageError::InvalidLength);
    }
    let body = &bytes[..bytes.len() - CRC_LEN];
    let crc = u32::from_le_bytes([
        bytes[bytes.len() - 4],
        bytes[bytes.len() - 3],
        bytes[bytes.len() - 2],
        bytes[bytes.len() - 1],
    ]);
    if crc32_ieee(body) != crc {
        return Err(StorageError::CrcMismatch);
    }
    let next_id = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let mut records = Vec::with_capacity(count);
    for i in 0..count {
        let start = SESSION_LOG_HEADER_LEN + i * SESSION_RECORD_LEN;
        let record = SessionRecord::decode(&bytes[start..start + SESSION_RECORD_LEN])
            .ok_or(StorageError::Malformed)?;
        records.push(record);
    }
    Ok(SessionLog::restore(retention, next_id, &records))
}
