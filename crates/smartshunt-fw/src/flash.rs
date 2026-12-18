//! Fixed four-sector flash layout inside the `storage` partition:
//! config A, config B, device state and the session log ring
//! (`docs/architecture.md` 3.4).
//!
//! Every save rewrites one whole 4096-byte sector with 0xFF padding so each
//! update is exactly one erase/program cycle on the affected sector, keeping
//! wear predictable and never touching the other copies.

use alloc::vec;
use alloc::vec::Vec;
use embedded_storage::{ReadStorage, Storage};

use smartshunt_core::config::Config;
use smartshunt_core::session::{
    SessionLog, MAX_RETENTION, MAX_SESSIONS, MIN_RETENTION, SESSION_RECORD_LEN,
};
use smartshunt_core::storage::{
    decode_session_log, encode_config_slot, encode_session_log, select_config, DeviceState,
    CONFIG_HEADER_LEN, CONFIG_MAGIC, CONFIG_MAX_PAYLOAD, CONFIG_RECORD_VERSION,
    SESSION_LOG_HEADER_LEN, SESSION_LOG_MAGIC, SESSION_LOG_VERSION, STATE_LEN,
};

pub const SECTOR_SIZE: u32 = 4096;
pub const CONFIG_A_OFFSET: u32 = 0;
pub const CONFIG_B_OFFSET: u32 = SECTOR_SIZE;
pub const STATE_OFFSET: u32 = 2 * SECTOR_SIZE;
pub const SESSION_OFFSET: u32 = 3 * SECTOR_SIZE;
/// Minimum partition length required by the layout (4 x 4 KB sectors inside
/// the 64 KB `storage` partition).
pub const REQUIRED_LEN: u32 = 4 * SECTOR_SIZE;

const CRC_LEN: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashError {
    /// Partition window is misaligned, too small, or outside flash.
    OutOfRange,
    ConfigTooLarge,
    SessionLogTooLarge,
    Storage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigSlot {
    A,
    B,
}

impl ConfigSlot {
    pub const fn offset(self) -> u32 {
        match self {
            Self::A => CONFIG_A_OFFSET,
            Self::B => CONFIG_B_OFFSET,
        }
    }
}

/// Result of reading both configuration slots.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigLoad {
    pub config: Config,
    pub seq: u32,
    /// True when both slots failed and defaults are in use.
    pub from_default: bool,
    /// True only when stored configuration is corrupt: both slots unusable and
    /// at least one of them is not a blank erased sector (T-CFG-03).
    pub config_error: bool,
    pub a_valid: bool,
    pub b_valid: bool,
}

/// Bounded view of the `storage` partition implementing the record layout.
pub struct FlashStore<F> {
    flash: F,
    base: u32,
    len: u32,
}

impl<F: ReadStorage + Storage> FlashStore<F> {
    pub fn new(flash: F, base: u32, len: u32) -> Result<Self, FlashError> {
        if len < REQUIRED_LEN || !base.is_multiple_of(SECTOR_SIZE) {
            return Err(FlashError::OutOfRange);
        }
        let end = base as u64 + len as u64;
        if end > flash.capacity() as u64 {
            return Err(FlashError::OutOfRange);
        }
        Ok(Self { flash, base, len })
    }

    pub const fn base(&self) -> u32 {
        self.base
    }

    pub const fn len(&self) -> u32 {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Direct access for tests and diagnostics only.
    pub fn flash_mut(&mut self) -> &mut F {
        &mut self.flash
    }

    fn read_at(&mut self, offset: u32, buf: &mut [u8]) -> Result<(), FlashError> {
        if offset as u64 + buf.len() as u64 > self.len as u64 {
            return Err(FlashError::OutOfRange);
        }
        let addr = self
            .base
            .checked_add(offset)
            .ok_or(FlashError::OutOfRange)?;
        self.flash.read(addr, buf).map_err(|_| FlashError::Storage)
    }

    fn read_sector(&mut self, offset: u32) -> Result<Vec<u8>, FlashError> {
        let mut buf = vec![0u8; SECTOR_SIZE as usize];
        self.read_at(offset, &mut buf)?;
        Ok(buf)
    }

    fn write_sector(&mut self, offset: u32, data: &[u8]) -> Result<(), FlashError> {
        if data.len() > SECTOR_SIZE as usize
            || !offset.is_multiple_of(SECTOR_SIZE)
            || offset as u64 + SECTOR_SIZE as u64 > self.len as u64
        {
            return Err(FlashError::OutOfRange);
        }
        let mut sector = vec![0xFFu8; SECTOR_SIZE as usize];
        sector[..data.len()].copy_from_slice(data);
        let addr = self
            .base
            .checked_add(offset)
            .ok_or(FlashError::OutOfRange)?;
        self.flash
            .write(addr, &sector)
            .map_err(|_| FlashError::Storage)
    }

    /// Reads both config slots and picks the newest CRC-valid copy.
    pub fn load_config(&mut self) -> Result<ConfigLoad, FlashError> {
        let a = self.read_sector(CONFIG_A_OFFSET)?;
        let b = self.read_sector(CONFIG_B_OFFSET)?;
        let a_blank = is_blank(&a);
        let b_blank = is_blank(&b);
        let selection = select_config(extract_config_record(&a), extract_config_record(&b));
        let config_error = selection.from_default && !(a_blank && b_blank);
        Ok(ConfigLoad {
            config: selection.config,
            seq: selection.seq,
            from_default: selection.from_default,
            config_error,
            a_valid: selection.a_valid,
            b_valid: selection.b_valid,
        })
    }

    /// Writes a new configuration into one slot. Callers alternate slots so
    /// the other copy remains valid if power fails mid-write.
    pub fn save_config(
        &mut self,
        slot: ConfigSlot,
        seq: u32,
        config: &Config,
    ) -> Result<(), FlashError> {
        let record = encode_config_slot(seq, config).map_err(|_| FlashError::ConfigTooLarge)?;
        if record.len() > SECTOR_SIZE as usize {
            return Err(FlashError::ConfigTooLarge);
        }
        self.write_sector(slot.offset(), &record)
    }

    /// Loads state; erased or corrupt state falls back to defaults because
    /// state loss must never block booting.
    pub fn load_state(&mut self) -> Result<DeviceState, FlashError> {
        let mut bytes = [0u8; STATE_LEN];
        self.read_at(STATE_OFFSET, &mut bytes)?;
        Ok(DeviceState::decode(&bytes).unwrap_or_default())
    }

    pub fn save_state(&mut self, state: &DeviceState) -> Result<(), FlashError> {
        self.write_sector(STATE_OFFSET, &state.encode())
    }

    /// Loads the session ring; an erased or corrupt sector yields an empty log
    /// with `default_retention` so valid boots continue (T-SES-05).
    pub fn load_sessions(&mut self, default_retention: u8) -> Result<SessionLog, FlashError> {
        let sector = self.read_sector(SESSION_OFFSET)?;
        match decode_session_sector(&sector) {
            Some(log) => Ok(log),
            None => Ok(SessionLog::new(
                default_retention.clamp(MIN_RETENTION, MAX_RETENTION),
            )),
        }
    }

    pub fn save_sessions(&mut self, log: &SessionLog) -> Result<(), FlashError> {
        let bytes = encode_session_log(log);
        if bytes.len() > SECTOR_SIZE as usize {
            return Err(FlashError::SessionLogTooLarge);
        }
        self.write_sector(SESSION_OFFSET, &bytes)
    }
}

fn is_blank(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0xFF)
}

/// Returns the exact-length config record from a full sector for
/// `decode_config_slot`, which rejects trailing bytes.
fn extract_config_record(sector: &[u8]) -> Option<&[u8]> {
    if sector.len() < CONFIG_HEADER_LEN {
        return None;
    }
    let magic = u32::from_le_bytes([sector[0], sector[1], sector[2], sector[3]]);
    if magic != CONFIG_MAGIC || sector[14] != CONFIG_RECORD_VERSION {
        return None;
    }
    let len = u16::from_le_bytes([sector[8], sector[9]]) as usize;
    if len == 0 || len > CONFIG_MAX_PAYLOAD {
        return None;
    }
    let total = CONFIG_HEADER_LEN.checked_add(len)?;
    if total > sector.len() {
        return None;
    }
    Some(&sector[..total])
}

fn decode_session_sector(sector: &[u8]) -> Option<SessionLog> {
    if sector.len() < SESSION_LOG_HEADER_LEN + CRC_LEN {
        return None;
    }
    let magic = u32::from_le_bytes([sector[0], sector[1], sector[2], sector[3]]);
    if magic != SESSION_LOG_MAGIC || sector[4] != SESSION_LOG_VERSION {
        return None;
    }
    let retention = sector[5];
    if !(MIN_RETENTION..=MAX_RETENTION).contains(&retention) {
        return None;
    }
    let count = sector[6] as usize;
    if count > MAX_SESSIONS {
        return None;
    }
    let total = SESSION_LOG_HEADER_LEN + count * SESSION_RECORD_LEN + CRC_LEN;
    if total > sector.len() {
        return None;
    }
    decode_session_log(&sector[..total]).ok()
}
