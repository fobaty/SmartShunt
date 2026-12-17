//! Session accounting: 40-byte records, integrator and retention ring
//! (`docs/algorithms.md` section 2, `docs/ble-protocol.md` 5.4).

use alloc::vec::Vec;

pub const SESSION_RECORD_LEN: usize = 40;
pub const MAX_SESSIONS: usize = 32;
pub const MIN_RETENTION: u8 = 8;
pub const MAX_RETENTION: u8 = 32;
pub const SNAPSHOT_INTERVAL_MS: u64 = 5 * 60 * 1000;

const MA_MS_PER_MAH: u64 = 3_600_000;

/// Session record flags (`docs/algorithms.md` 2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionFlags(u8);

impl SessionFlags {
    pub const NONE: Self = Self(0);
    pub const TIME_VALID: Self = Self(1 << 0);
    pub const CRANKING_SEEN: Self = Self(1 << 1);
    pub const ENDED_BY_SLEEP_DELTA: Self = Self(1 << 2);
    pub const ENDED_BY_REBOOT: Self = Self(1 << 3);
    pub const WEAK_CRANK: Self = Self(1 << 4);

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
}

impl core::ops::BitOr for SessionFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl core::ops::BitOrAssign for SessionFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// 40-byte packed session record (little-endian, no implicit padding).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionRecord {
    pub session_id: u32,
    pub start_unix: u32,
    pub end_unix: u32,
    pub duration_s: u32,
    pub charged_mah: u32,
    pub discharged_mah: u32,
    pub v_min_mv: u16,
    pub v_max_mv: u16,
    pub fcc_mah: u16,
    pub capacity_est_mah: u16,
    pub soc_start: u8,
    pub soc_end: u8,
    pub min_soc: u8,
    pub flags: SessionFlags,
    pub cranking_count: u8,
    pub temp_min_c: i8,
    pub temp_max_c: i8,
}

impl SessionRecord {
    pub fn encode(&self) -> [u8; SESSION_RECORD_LEN] {
        let mut out = [0u8; SESSION_RECORD_LEN];
        out[0..4].copy_from_slice(&self.session_id.to_le_bytes());
        out[4..8].copy_from_slice(&self.start_unix.to_le_bytes());
        out[8..12].copy_from_slice(&self.end_unix.to_le_bytes());
        out[12..16].copy_from_slice(&self.duration_s.to_le_bytes());
        out[16..20].copy_from_slice(&self.charged_mah.to_le_bytes());
        out[20..24].copy_from_slice(&self.discharged_mah.to_le_bytes());
        out[24..26].copy_from_slice(&self.v_min_mv.to_le_bytes());
        out[26..28].copy_from_slice(&self.v_max_mv.to_le_bytes());
        out[28..30].copy_from_slice(&self.fcc_mah.to_le_bytes());
        out[30..32].copy_from_slice(&self.capacity_est_mah.to_le_bytes());
        out[32] = self.soc_start;
        out[33] = self.soc_end;
        out[34] = self.min_soc;
        out[35] = self.flags.bits();
        out[36] = self.cranking_count;
        out[37] = self.temp_min_c as u8;
        out[38] = self.temp_max_c as u8;
        out[39] = 0;
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != SESSION_RECORD_LEN {
            return None;
        }
        Some(Self {
            session_id: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            start_unix: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            end_unix: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            duration_s: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            charged_mah: u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            discharged_mah: u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
            v_min_mv: u16::from_le_bytes([bytes[24], bytes[25]]),
            v_max_mv: u16::from_le_bytes([bytes[26], bytes[27]]),
            fcc_mah: u16::from_le_bytes([bytes[28], bytes[29]]),
            capacity_est_mah: u16::from_le_bytes([bytes[30], bytes[31]]),
            soc_start: bytes[32],
            soc_end: bytes[33],
            min_soc: bytes[34],
            flags: SessionFlags::from_bits(bytes[35]),
            cranking_count: bytes[36],
            temp_min_c: bytes[37] as i8,
            temp_max_c: bytes[38] as i8,
        })
    }
}

/// Running accumulator for the active session. Integration uses mA·ms so
/// sub-mAh fractions survive across samples.
#[derive(Debug, Clone)]
pub struct SessionAccumulator {
    record: SessionRecord,
    charge_ma_ms: u64,
    discharge_ma_ms: u64,
    duration_ms: u64,
    last_ms: Option<u64>,
    last_snapshot_ms: u64,
    open: bool,
}

impl SessionAccumulator {
    pub fn start(
        id: u32,
        now_ms: u64,
        unix_start: Option<u32>,
        soc_pct: u8,
        voltage_mv: u16,
        temp_c: i8,
    ) -> Self {
        let mut flags = SessionFlags::NONE;
        let start_unix = match unix_start {
            Some(unix) => {
                flags |= SessionFlags::TIME_VALID;
                unix
            }
            None => 0,
        };
        Self {
            record: SessionRecord {
                session_id: id,
                start_unix,
                end_unix: 0,
                duration_s: 0,
                charged_mah: 0,
                discharged_mah: 0,
                v_min_mv: voltage_mv,
                v_max_mv: voltage_mv,
                fcc_mah: 0,
                capacity_est_mah: 0,
                soc_start: soc_pct,
                soc_end: soc_pct,
                min_soc: soc_pct,
                flags,
                cranking_count: 0,
                temp_min_c: temp_c,
                temp_max_c: temp_c,
            },
            charge_ma_ms: 0,
            discharge_ma_ms: 0,
            duration_ms: 0,
            last_ms: Some(now_ms),
            last_snapshot_ms: now_ms,
            open: true,
        }
    }

    /// Resumes the active session from a snapshot persisted before a reset.
    pub fn resume(record: SessionRecord, now_ms: u64) -> Self {
        Self {
            record,
            charge_ma_ms: record.charged_mah as u64 * MA_MS_PER_MAH,
            discharge_ma_ms: record.discharged_mah as u64 * MA_MS_PER_MAH,
            duration_ms: record.duration_s as u64 * 1000,
            last_ms: Some(now_ms),
            last_snapshot_ms: now_ms,
            open: true,
        }
    }

    pub fn record(&self) -> &SessionRecord {
        &self.record
    }

    pub fn record_mut(&mut self) -> &mut SessionRecord {
        &mut self.record
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn charged_mah(&self) -> u32 {
        (self.charge_ma_ms / MA_MS_PER_MAH).min(u32::MAX as u64) as u32
    }

    pub fn discharged_mah(&self) -> u32 {
        (self.discharge_ma_ms / MA_MS_PER_MAH).min(u32::MAX as u64) as u32
    }

    pub fn duration_s(&self) -> u32 {
        (self.duration_ms / 1000).min(u32::MAX as u64) as u32
    }

    /// Integrates one sample. `current_ma` is signed: positive = charging.
    pub fn sample(
        &mut self,
        now_ms: u64,
        current_ma: i32,
        voltage_mv: u16,
        soc_pct: u8,
        temp_c: i8,
    ) {
        if !self.open {
            return;
        }
        let Some(last) = self.last_ms else {
            self.last_ms = Some(now_ms);
            return;
        };
        let dt_ms = now_ms.saturating_sub(last);
        if dt_ms == 0 {
            return;
        }
        self.last_ms = Some(now_ms);
        let current = current_ma as i64;
        if current > 0 {
            self.charge_ma_ms = self
                .charge_ma_ms
                .saturating_add(current as u64 * dt_ms);
        } else if current < 0 {
            self.discharge_ma_ms = self
                .discharge_ma_ms
                .saturating_add((-current) as u64 * dt_ms);
        }
        self.duration_ms = self.duration_ms.saturating_add(dt_ms);

        self.record.duration_s = self.duration_s();
        self.record.charged_mah = self.charged_mah();
        self.record.discharged_mah = self.discharged_mah();
        self.record.v_min_mv = self.record.v_min_mv.min(voltage_mv);
        self.record.v_max_mv = self.record.v_max_mv.max(voltage_mv);
        self.record.min_soc = self.record.min_soc.min(soc_pct);
        self.record.soc_end = soc_pct;
        self.record.temp_min_c = self.record.temp_min_c.min(temp_c);
        self.record.temp_max_c = self.record.temp_max_c.max(temp_c);
    }

    pub fn note_cranking(&mut self) {
        self.record.flags |= SessionFlags::CRANKING_SEEN;
        self.record.cranking_count = self.record.cranking_count.saturating_add(1);
    }

    pub fn note_weak_crank(&mut self) {
        self.record.flags |= SessionFlags::CRANKING_SEEN | SessionFlags::WEAK_CRANK;
        self.record.cranking_count = self.record.cranking_count.saturating_add(1);
    }

    /// True when an active snapshot should be persisted (at most every 5 minutes).
    pub fn needs_snapshot(&self, now_ms: u64) -> bool {
        self.open && now_ms.saturating_sub(self.last_snapshot_ms) >= SNAPSHOT_INTERVAL_MS
    }

    fn refresh_totals(&mut self) {
        self.record.duration_s = self.duration_s();
        self.record.charged_mah = self.charged_mah();
        self.record.discharged_mah = self.discharged_mah();
    }

    /// Snapshot of the still-open session for flash persistence.
    pub fn snapshot(&mut self, now_ms: u64) -> SessionRecord {
        self.last_snapshot_ms = now_ms;
        self.refresh_totals();
        self.record
    }

    /// Closes the session and returns the final record.
    pub fn close(&mut self, unix_end: Option<u32>) -> SessionRecord {
        if let Some(unix) = unix_end {
            self.record.end_unix = unix;
            self.record.flags |= SessionFlags::TIME_VALID;
        }
        self.refresh_totals();
        self.open = false;
        self.record
    }

    /// Marks a snapshot as interrupted by reset and closes it with `ended_by_reboot`.
    pub fn close_interrupted(mut self) -> SessionRecord {
        self.record.flags |= SessionFlags::ENDED_BY_REBOOT;
        self.refresh_totals();
        self.open = false;
        self.record
    }
}

/// Result of attributing the SLEEP coulomb delta to the previous session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepDelta {
    pub session_id: u32,
    /// Positive: charge added during sleep; negative: discharge added.
    pub delta_mah: i32,
}

/// Applies the `RemainingCapacity` delta accumulated while asleep to the last
/// stored session (`docs/algorithms.md` 2.2).
pub fn reconcile_sleep_delta(
    log: &mut SessionLog,
    sleep_remaining_mah: u16,
    wake_remaining_mah: u16,
    elapsed_s: u32,
) -> Option<SleepDelta> {
    let delta = wake_remaining_mah as i32 - sleep_remaining_mah as i32;
    if delta == 0 {
        return None;
    }
    let record = log.last_mut()?;
    if delta > 0 {
        record.charged_mah = record.charged_mah.saturating_add(delta as u32);
    } else {
        record.discharged_mah = record.discharged_mah.saturating_add((-delta) as u32);
    }
    record.duration_s = record.duration_s.saturating_add(elapsed_s);
    if record.flags.contains(SessionFlags::TIME_VALID) && record.end_unix != 0 {
        record.end_unix = record.end_unix.wrapping_add(elapsed_s);
    }
    record.flags |= SessionFlags::ENDED_BY_SLEEP_DELTA;
    Some(SleepDelta {
        session_id: record.session_id,
        delta_mah: delta,
    })
}

/// Retention ring of closed sessions, oldest first.
#[derive(Debug, Clone)]
pub struct SessionLog {
    records: [SessionRecord; MAX_SESSIONS],
    head: usize,
    len: usize,
    retention: u8,
    next_id: u32,
}

impl SessionLog {
    pub const fn new(retention: u8) -> Self {
        Self {
            records: [SessionRecord::EMPTY; MAX_SESSIONS],
            head: 0,
            len: 0,
            retention,
            next_id: 1,
        }
    }

    /// Rebuilds a log from persisted records (oldest first).
    pub fn restore(retention: u8, next_id: u32, records: &[SessionRecord]) -> Self {
        let mut log = Self::new(retention.clamp(MIN_RETENTION, MAX_RETENTION));
        let stored_next_id = next_id.max(1);
        for record in records {
            log.push(*record);
        }
        for record in records {
            log.note_id(record.session_id);
        }
        if stored_next_id > log.next_id {
            log.next_id = stored_next_id;
        }
        log
    }

    pub fn retention(&self) -> u8 {
        self.retention
    }

    pub fn set_retention(&mut self, retention: u8) {
        self.retention = retention.clamp(MIN_RETENTION, MAX_RETENTION);
        while self.len > self.retention as usize {
            self.pop_oldest();
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn next_id(&self) -> u32 {
        self.next_id
    }

    /// Allocates the next monotonic session ID, skipping 0.
    pub fn allocate_id(&mut self) -> u32 {
        let id = self.next_id.max(1);
        self.next_id = id.wrapping_add(1).max(1);
        id
    }

    pub fn note_id(&mut self, id: u32) {
        let next = id.wrapping_add(1).max(1);
        if next > self.next_id {
            self.next_id = next;
        }
    }

    pub fn get(&self, index: usize) -> Option<&SessionRecord> {
        if index >= self.len {
            return None;
        }
        Some(&self.records[(self.head + index) % MAX_SESSIONS])
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut SessionRecord> {
        if index >= self.len {
            return None;
        }
        Some(&mut self.records[(self.head + index) % MAX_SESSIONS])
    }

    pub fn iter(&self) -> impl Iterator<Item = &SessionRecord> + '_ {
        (0..self.len).map(move |i| &self.records[(self.head + i) % MAX_SESSIONS])
    }

    pub fn last(&self) -> Option<&SessionRecord> {
        self.len.checked_sub(1).and_then(|i| self.get(i))
    }

    pub fn last_mut(&mut self) -> Option<&mut SessionRecord> {
        self.len.checked_sub(1).and_then(|i| self.get_mut(i))
    }

    pub fn push(&mut self, record: SessionRecord) {
        self.note_id(record.session_id);
        let retention = self.retention.clamp(1, MAX_RETENTION as u8) as usize;
        if self.len == retention {
            let idx = (self.head + self.len) % MAX_SESSIONS;
            self.records[idx] = record;
            self.head = (self.head + 1) % MAX_SESSIONS;
        } else {
            let idx = (self.head + self.len) % MAX_SESSIONS;
            self.records[idx] = record;
            self.len += 1;
        }
    }

    fn pop_oldest(&mut self) {
        if self.len > 0 {
            self.head = (self.head + 1) % MAX_SESSIONS;
            self.len -= 1;
        }
    }

    /// Clears stored records but keeps the monotonic ID counter.
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    /// Closed sessions with `id > from_id`, ascending, up to `limit`.
    pub fn page(&self, from_id: u32, limit: u8) -> (Vec<SessionRecord>, bool) {
        let limit = limit.clamp(1, 8) as usize;
        let mut out = Vec::new();
        let mut has_more = false;
        for record in self.iter() {
            if record.session_id <= from_id {
                continue;
            }
            if out.len() < limit {
                out.push(*record);
            } else {
                has_more = true;
                break;
            }
        }
        (out, has_more)
    }
}

impl SessionRecord {
    pub const EMPTY: Self = Self {
        session_id: 0,
        start_unix: 0,
        end_unix: 0,
        duration_s: 0,
        charged_mah: 0,
        discharged_mah: 0,
        v_min_mv: 0,
        v_max_mv: 0,
        fcc_mah: 0,
        capacity_est_mah: 0,
        soc_start: 0,
        soc_end: 0,
        min_soc: 0,
        flags: SessionFlags::NONE,
        cranking_count: 0,
        temp_min_c: 0,
        temp_max_c: 0,
    };
}
