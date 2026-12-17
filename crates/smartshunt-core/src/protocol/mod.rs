//! BLE protocol: telemetry, device info, flags, framed JSON channel.

mod crc;
pub mod frame;
mod json;
mod telemetry;
mod types;

pub use crc::{bq_block_checksum, crc32_ieee};
pub use frame::{
    chunk_capacity, encode_chunk, Assembler, FrameHeader, FrameType, ASSEMBLY_TIMEOUT_MS,
    ATT_OVERHEAD, FRAME_HEADER_LEN, FRAME_VERSION, MAX_PAYLOAD,
};
pub use json::{
    attach_id, error_json, ok_json, parse_request, CalibrationKind, Command, CommandError,
    ErrorCode, ParsedRequest, PROTOCOL_VERSION,
};
pub use telemetry::{StatusBits, Telemetry, DEVICE_INFO_LEN, TELEMETRY_LEN, TELEMETRY_VERSION};
pub use types::{
    AlertFlags, BootReason, Capabilities, DeviceInfo, Mode, ProtocolError,
};

pub use crate::config::Config;
