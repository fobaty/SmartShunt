//! JSON command schemas and helpers for the framed Command/Event channel.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::Config;

pub const PROTOCOL_VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    InvalidJson,
    UnsupportedOp,
    InvalidArgument,
    ValidationFailed,
    Unauthenticated,
    NotAuthorized,
    Busy,
    BusyDriving,
    I2cError,
    BqNotResponding,
    BqFlashVoltageLow,
    BqWriteFailed,
    BqVerifyFailed,
    CalibrationOutOfRange,
    StorageError,
    NotSupported,
    Internal,
}

impl ErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidJson => "INVALID_JSON",
            Self::UnsupportedOp => "UNSUPPORTED_OP",
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::ValidationFailed => "VALIDATION_FAILED",
            Self::Unauthenticated => "UNAUTHENTICATED",
            Self::NotAuthorized => "NOT_AUTHORIZED",
            Self::Busy => "BUSY",
            Self::BusyDriving => "BUSY_DRIVING",
            Self::I2cError => "I2C_ERROR",
            Self::BqNotResponding => "BQ_NOT_RESPONDING",
            Self::BqFlashVoltageLow => "BQ_FLASH_VOLTAGE_LOW",
            Self::BqWriteFailed => "BQ_WRITE_FAILED",
            Self::BqVerifyFailed => "BQ_VERIFY_FAILED",
            Self::CalibrationOutOfRange => "CALIBRATION_OUT_OF_RANGE",
            Self::StorageError => "STORAGE_ERROR",
            Self::NotSupported => "NOT_SUPPORTED",
            Self::Internal => "INTERNAL",
        }
    }
}

/// Error type returned while parsing a command payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandError {
    InvalidJson,
    UnsupportedOp,
    InvalidArgument,
}

impl CommandError {
    pub const fn code(self) -> ErrorCode {
        match self {
            Self::InvalidJson => ErrorCode::InvalidJson,
            Self::UnsupportedOp => ErrorCode::UnsupportedOp,
            Self::InvalidArgument => ErrorCode::InvalidArgument,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalibrationKind {
    Voltage,
    CurrentGain,
    CurrentZero,
}

fn default_limit() -> u8 {
    8
}

/// Requests accepted on the Command characteristic (`docs/ble-protocol.md` 5.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    Ping {},
    GetConfig {},
    SetConfig {
        config: Config,
    },
    GetSessions {
        #[serde(default)]
        from_id: u32,
        #[serde(default = "default_limit")]
        limit: u8,
    },
    ClearSessions {
        confirm: bool,
    },
    TimeSync {
        unix_time: u32,
    },
    ApplyGaugeConfig {
        confirm: bool,
        #[serde(default)]
        fields: Vec<String>,
    },
    Calibrate {
        kind: CalibrationKind,
        #[serde(default)]
        reference_mv: Option<u16>,
        #[serde(default)]
        reference_ma: Option<i32>,
    },
    ReadGaugeRaw {},
    ReadGaugeDf {
        subclass: u8,
        offset: u16,
        length: u8,
    },
    ReadGaugeInfo {},
    ChangePin {
        old_pin: String,
        new_pin: String,
    },
    Unlock {
        pin: String,
    },
    Reboot {
        confirm: bool,
    },
    FactoryReset {
        confirm: bool,
        #[serde(default)]
        keep_bonds: bool,
    },
    DfuEnter {},
}

impl Command {
    pub const fn op_name(&self) -> &'static str {
        match self {
            Self::Ping {} => "ping",
            Self::GetConfig {} => "get_config",
            Self::SetConfig { .. } => "set_config",
            Self::GetSessions { .. } => "get_sessions",
            Self::ClearSessions { .. } => "clear_sessions",
            Self::TimeSync { .. } => "time_sync",
            Self::ApplyGaugeConfig { .. } => "apply_gauge_config",
            Self::Calibrate { .. } => "calibrate",
            Self::ReadGaugeRaw {} => "read_gauge_raw",
            Self::ReadGaugeDf { .. } => "read_gauge_df",
            Self::ReadGaugeInfo {} => "read_gauge_info",
            Self::ChangePin { .. } => "change_pin",
            Self::Unlock { .. } => "unlock",
            Self::Reboot { .. } => "reboot",
            Self::FactoryReset { .. } => "factory_reset",
            Self::DfuEnter {} => "dfu_enter",
        }
    }

    /// Whether this command changes device state and therefore requires an
    /// encrypted, authenticated link (`docs/ble-protocol.md` 1.2).
    pub const fn requires_auth(&self) -> bool {
        matches!(
            self,
            Self::SetConfig { .. }
                | Self::ClearSessions { .. }
                | Self::ApplyGaugeConfig { .. }
                | Self::Calibrate { .. }
                | Self::ReadGaugeDf { .. }
                | Self::ChangePin { .. }
                | Self::Reboot { .. }
                | Self::FactoryReset { .. }
                | Self::DfuEnter {}
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedRequest {
    pub command: Command,
    /// Optional application correlation value; echoed in the response.
    pub id: Option<Value>,
}

/// Parses and classifies a request payload.
pub fn parse_request(payload: &[u8]) -> Result<ParsedRequest, CommandError> {
    let text = core::str::from_utf8(payload).map_err(|_| CommandError::InvalidJson)?;
    let value: Value = serde_json::from_str(text).map_err(|_| CommandError::InvalidJson)?;
    let id = value.get("id").cloned();
    let command = serde_json::from_value::<Command>(value).map_err(|e| {
        let message = e.to_string();
        if message.contains("unknown variant") {
            CommandError::UnsupportedOp
        } else if message.contains("missing field") {
            CommandError::InvalidArgument
        } else {
            CommandError::InvalidJson
        }
    })?;
    Ok(ParsedRequest { command, id })
}

/// Serializes a success response, forcing `"ok": true`.
pub fn ok_json(body: Value) -> String {
    match body {
        Value::Object(mut map) => {
            map.insert(String::from("ok"), Value::Bool(true));
            Value::Object(map).to_string()
        }
        other => serde_json::json!({ "ok": true, "data": other }).to_string(),
    }
}

/// Serializes a standard error response.
pub fn error_json(op: &str, code: ErrorCode, message: &str) -> String {
    serde_json::json!({
        "ok": false,
        "op": op,
        "error": { "code": code.as_str(), "message": message }
    })
    .to_string()
}

/// Attaches the echoed request `id` to an already serialized response object.
pub fn attach_id(response_json: &str, id: Option<&Value>) -> String {
    let Some(id) = id else {
        return String::from(response_json);
    };
    match serde_json::from_str::<Value>(response_json) {
        Ok(Value::Object(mut map)) => {
            map.insert(String::from("id"), id.clone());
            Value::Object(map).to_string()
        }
        _ => String::from(response_json),
    }
}
