//! Framed JSON channel: 12-byte header, chunking, reassembly and CRC32.

use super::crc::crc32_ieee;
use super::types::ProtocolError;

pub const FRAME_VERSION: u8 = 1;
pub const FRAME_HEADER_LEN: usize = 12;
pub const MAX_PAYLOAD: usize = 4096;
pub const ASSEMBLY_TIMEOUT_MS: u64 = 5_000;
/// ATT notification/write overhead counted against the negotiated MTU.
pub const ATT_OVERHEAD: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameType {
    Request = 0,
    Response = 1,
    Event = 2,
}

impl FrameType {
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Request),
            1 => Some(Self::Response),
            2 => Some(Self::Event),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub frame_type: FrameType,
    pub msg_id: u8,
    pub flags: u8,
    pub offset: u16,
    pub total_len: u16,
    pub crc32: u32,
}

impl FrameHeader {
    pub fn encode(&self) -> [u8; FRAME_HEADER_LEN] {
        let mut out = [0u8; FRAME_HEADER_LEN];
        out[0] = FRAME_VERSION;
        out[1] = self.frame_type.as_u8();
        out[2] = self.msg_id;
        out[3] = self.flags;
        out[4..6].copy_from_slice(&self.offset.to_le_bytes());
        out[6..8].copy_from_slice(&self.total_len.to_le_bytes());
        out[8..12].copy_from_slice(&self.crc32.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < FRAME_HEADER_LEN {
            return Err(ProtocolError::InvalidLength);
        }
        if bytes[0] != FRAME_VERSION {
            return Err(ProtocolError::UnsupportedVersion);
        }
        let frame_type =
            FrameType::from_u8(bytes[1]).ok_or(ProtocolError::InvalidFrameType)?;
        Ok(Self {
            frame_type,
            msg_id: bytes[2],
            flags: bytes[3],
            offset: u16::from_le_bytes([bytes[4], bytes[5]]),
            total_len: u16::from_le_bytes([bytes[6], bytes[7]]),
            crc32: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        })
    }
}

/// Maximum payload bytes carried by a single frame for the negotiated MTU.
pub fn chunk_capacity(mtu: u16) -> usize {
    (mtu as usize).saturating_sub(ATT_OVERHEAD + FRAME_HEADER_LEN)
}

/// Encodes one chunk of `payload` beginning at `offset` into `out` (header + bytes).
/// Returns the number of bytes written.
pub fn encode_chunk(
    payload: &[u8],
    offset: usize,
    msg_id: u8,
    frame_type: FrameType,
    mtu: u16,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    if payload.is_empty() || payload.len() > MAX_PAYLOAD {
        return Err(ProtocolError::PayloadTooLarge);
    }
    let capacity = chunk_capacity(mtu);
    if capacity == 0 {
        return Err(ProtocolError::InvalidArgument);
    }
    if offset >= payload.len() {
        return Err(ProtocolError::OffsetMismatch);
    }
    let end = (offset + capacity).min(payload.len());
    let chunk = &payload[offset..end];
    let total_len = payload.len() as u16;
    if total_len as usize > MAX_PAYLOAD || total_len == u16::MAX {
        return Err(ProtocolError::PayloadTooLarge);
    }
    let header = FrameHeader {
        frame_type,
        msg_id,
        flags: 0,
        offset: offset as u16,
        total_len,
        crc32: crc32_ieee(payload),
    };
    if out.len() < FRAME_HEADER_LEN + chunk.len() {
        return Err(ProtocolError::InvalidLength);
    }
    out[..FRAME_HEADER_LEN].copy_from_slice(&header.encode());
    out[FRAME_HEADER_LEN..FRAME_HEADER_LEN + chunk.len()].copy_from_slice(chunk);
    Ok(FRAME_HEADER_LEN + chunk.len())
}

/// Reassembles one payload from in-order chunks and enforces the 5 s timeout.
pub struct Assembler {
    buffer: [u8; MAX_PAYLOAD],
    active: bool,
    frame_type: FrameType,
    msg_id: u8,
    flags: u8,
    total_len: u16,
    crc32: u32,
    filled: u16,
    started_ms: u64,
}

impl Default for Assembler {
    fn default() -> Self {
        Self::new()
    }
}

impl Assembler {
    pub const fn new() -> Self {
        Self {
            buffer: [0u8; MAX_PAYLOAD],
            active: false,
            frame_type: FrameType::Request,
            msg_id: 0,
            flags: 0,
            total_len: 0,
            crc32: 0,
            filled: 0,
            started_ms: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Drops a partial payload if it has been incomplete for longer than 5 s.
    pub fn expire(&mut self, now_ms: u64) -> bool {
        if self.active && now_ms.saturating_sub(self.started_ms) >= ASSEMBLY_TIMEOUT_MS {
            self.reset();
            true
        } else {
            false
        }
    }

    pub fn reset(&mut self) {
        self.active = false;
        self.total_len = 0;
        self.filled = 0;
    }

    pub fn message_id(&self) -> u8 {
        self.msg_id
    }

    pub fn message_type(&self) -> FrameType {
        self.frame_type
    }

    /// Feeds one chunk. Returns `Some(payload)` when the message is complete and CRC-valid.
    pub fn push(
        &mut self,
        header: &FrameHeader,
        chunk: &[u8],
        now_ms: u64,
    ) -> Result<Option<&[u8]>, ProtocolError> {
        let total = header.total_len as usize;
        if total == 0 || total > MAX_PAYLOAD {
            return Err(ProtocolError::PayloadTooLarge);
        }
        let offset = header.offset as usize;
        let end = offset
            .checked_add(chunk.len())
            .ok_or(ProtocolError::OffsetMismatch)?;
        if end > total {
            return Err(ProtocolError::OffsetMismatch);
        }

        if !self.active {
            self.active = true;
            self.frame_type = header.frame_type;
            self.msg_id = header.msg_id;
            self.flags = header.flags;
            self.total_len = header.total_len;
            self.crc32 = header.crc32;
            self.filled = 0;
            self.started_ms = now_ms;
        } else {
            if self.expire(now_ms) {
                return Err(ProtocolError::Timeout);
            }
            if self.msg_id != header.msg_id
                || self.frame_type != header.frame_type
                || self.total_len != header.total_len
                || self.crc32 != header.crc32
            {
                return Err(ProtocolError::MessageMismatch);
            }
        }

        // Chunks must arrive in order with no gaps or overlaps.
        if offset != self.filled as usize {
            return Err(ProtocolError::OffsetMismatch);
        }
        self.buffer[offset..end].copy_from_slice(chunk);
        self.filled = end as u16;

        if self.filled == self.total_len {
            let len = self.total_len as usize;
            if crc32_ieee(&self.buffer[..len]) != self.crc32 {
                self.reset();
                return Err(ProtocolError::CrcMismatch);
            }
            self.active = false;
            return Ok(Some(&self.buffer[..len]));
        }
        Ok(None)
    }
}
