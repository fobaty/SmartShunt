//! Timekeeping: monotonic uptime plus a phone-synced Unix offset.
//!
//! There is no RTC backup battery, so wall-clock time is only valid after the
//! phone has sent `time_sync` since the last power loss; the offset is persisted
//! in the state region so normal deep-sleep wake-ups keep valid time.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Clock {
    unix_offset_s: u32,
    time_valid: bool,
}

impl Clock {
    pub const fn new() -> Self {
        Self {
            unix_offset_s: 0,
            time_valid: false,
        }
    }

    pub const fn restore(unix_offset_s: u32, time_valid: bool) -> Self {
        Self {
            unix_offset_s,
            time_valid,
        }
    }

    /// Records `unix_time` for the current uptime; later calls to `now_unix`
    /// remain valid across sleep because the offset is persisted separately.
    pub fn sync(&mut self, unix_time: u32, uptime_s: u32) {
        self.unix_offset_s = unix_time.wrapping_sub(uptime_s);
        self.time_valid = true;
    }

    pub const fn is_valid(&self) -> bool {
        self.time_valid
    }

    pub const fn offset(&self) -> u32 {
        self.unix_offset_s
    }

    pub const fn now_unix(&self, uptime_s: u32) -> Option<u32> {
        if self.time_valid {
            Some(self.unix_offset_s.wrapping_add(uptime_s))
        } else {
            None
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }
}
