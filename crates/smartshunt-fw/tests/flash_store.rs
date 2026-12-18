//! Host tests for the four-sector flash record layout.

use embedded_storage::{ReadStorage, Storage};
use smartshunt_core::config::Config;
use smartshunt_core::session::{SessionAccumulator, SessionLog, SessionRecord};
use smartshunt_core::storage::DeviceState;
use smartshunt_fw::flash::{
    ConfigSlot, FlashError, FlashStore, CONFIG_A_OFFSET, CONFIG_B_OFFSET, REQUIRED_LEN,
    SECTOR_SIZE, SESSION_OFFSET, STATE_OFFSET,
};

const FLASH_LEN: u32 = 64 * 1024;
const PARTITION_BASE: u32 = 0x1F0000;

struct MockFlash {
    memory: Vec<u8>,
    writes: Vec<(u32, usize)>,
    fail_reads: bool,
    fail_writes: bool,
}

impl MockFlash {
    fn erased(capacity: u32) -> Self {
        Self {
            memory: vec![0xFF; capacity as usize],
            writes: Vec::new(),
            fail_reads: false,
            fail_writes: false,
        }
    }
}

impl ReadStorage for MockFlash {
    type Error = ();

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        if self.fail_reads {
            return Err(());
        }
        let start = offset as usize;
        let end = start.checked_add(bytes.len()).ok_or(())?;
        if end > self.memory.len() {
            return Err(());
        }
        bytes.copy_from_slice(&self.memory[start..end]);
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.memory.len()
    }
}

impl Storage for MockFlash {
    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        if self.fail_writes {
            return Err(());
        }
        let start = offset as usize;
        let end = start.checked_add(bytes.len()).ok_or(())?;
        if end > self.memory.len() {
            return Err(());
        }
        self.memory[start..end].copy_from_slice(bytes);
        self.writes.push((offset, bytes.len()));
        Ok(())
    }
}

fn store_with_memory(flash: MockFlash) -> FlashStore<MockFlash> {
    FlashStore::new(flash, PARTITION_BASE, FLASH_LEN).unwrap()
}

fn open() -> FlashStore<MockFlash> {
    store_with_memory(MockFlash::erased(0x40_0000))
}

fn sample() -> Config {
    let mut cfg = Config::default();
    cfg.battery.design_capacity_mah = 52_000;
    cfg.device.name = "Bench".into();
    cfg
}

#[test]
fn erased_store_loads_defaults_without_config_error() {
    let mut store = open();
    let loaded = store.load_config().unwrap();
    assert_eq!(loaded.config, Config::default());
    assert!(loaded.from_default);
    assert!(!loaded.config_error);
    assert!(!loaded.a_valid);
    assert!(!loaded.b_valid);
    assert_eq!(loaded.seq, 0);

    assert_eq!(store.load_state().unwrap(), DeviceState::default());
    let sessions = store.load_sessions(16).unwrap();
    assert!(sessions.is_empty());
    assert_eq!(sessions.retention(), 16);
}

#[test]
fn config_slots_round_trip_and_newest_wins() {
    let mut store = open();
    store.save_config(ConfigSlot::A, 1, &sample()).unwrap();
    let loaded = store.load_config().unwrap();
    assert_eq!(loaded.config, sample());
    assert_eq!(loaded.seq, 1);
    assert!(!loaded.from_default);
    assert!(!loaded.config_error);
    assert!(loaded.a_valid);
    assert!(!loaded.b_valid);

    let mut newer = sample();
    newer.battery.design_capacity_mah = 60_000;
    store.save_config(ConfigSlot::B, 2, &newer).unwrap();
    let loaded = store.load_config().unwrap();
    assert_eq!(loaded.config, newer);
    assert_eq!(loaded.seq, 2);
    assert!(loaded.a_valid);
    assert!(loaded.b_valid);
    assert!(!loaded.config_error);
}

#[test]
fn corrupt_newest_slot_falls_back_to_previous_copy() {
    let mut store = open();
    store.save_config(ConfigSlot::A, 1, &sample()).unwrap();
    let mut newer = sample();
    newer.battery.design_capacity_mah = 60_000;
    store.save_config(ConfigSlot::B, 2, &newer).unwrap();

    // Flip one payload byte in slot B so its CRC fails.
    store.flash_mut().memory[(PARTITION_BASE + CONFIG_B_OFFSET + 20) as usize] ^= 0x01;
    let loaded = store.load_config().unwrap();
    assert_eq!(loaded.config, sample());
    assert_eq!(loaded.seq, 1);
    assert!(loaded.a_valid);
    assert!(!loaded.b_valid);
    assert!(!loaded.from_default);
    assert!(!loaded.config_error);
}

#[test]
fn config_error_only_when_both_slots_unusable_and_not_blank() {
    let mut store = open();
    store.save_config(ConfigSlot::A, 1, &sample()).unwrap();
    store.flash_mut().memory[(PARTITION_BASE + CONFIG_A_OFFSET + 14) as usize] = 0xFF; // wrong version
    let loaded = store.load_config().unwrap();
    assert!(loaded.from_default);
    assert!(loaded.config_error);
    assert!(!loaded.a_valid);
    assert!(!loaded.b_valid);

    let mut both_corrupt = open();
    both_corrupt
        .save_config(ConfigSlot::A, 1, &sample())
        .unwrap();
    both_corrupt
        .save_config(ConfigSlot::B, 2, &sample())
        .unwrap();
    both_corrupt.flash_mut().memory[(PARTITION_BASE + CONFIG_A_OFFSET) as usize] = 0;
    both_corrupt.flash_mut().memory[(PARTITION_BASE + CONFIG_B_OFFSET) as usize] = 0;
    let loaded = both_corrupt.load_config().unwrap();
    assert!(loaded.from_default);
    assert!(loaded.config_error);
}

#[test]
fn state_round_trip_and_corrupt_fallback() {
    let mut store = open();
    let state = DeviceState {
        time_valid: true,
        sleep_remaining_mah: 31_500,
        baseline_ma: -180,
        baseline_mv: 12_450,
        last_alert_flags: 0x0040,
        unix_offset_s: 1_700_000_000,
        last_full_charge_unix: 1_699_900_000,
        capacity_est_mah: 43_200,
        capacity_confidence_pct: 75,
        dark_start_rtc_s: 1_600_000,
        capacity_ema_valid: true,
        capacity_sample_count: 3,
        capacity_last_sample_unix: 1_699_800_000,
        sleep_start_rtc_s: 1_650_000,
        last_alert_rtc_s: 1_600_100,
        last_wake_reason: 1,
        open_session_id: 42,
        session_open: true,
        baseline_rtc_s: 1_600_500,
        capacity_decay_unix: 1_699_800_000,
    };
    store.save_state(&state).unwrap();
    assert_eq!(store.load_state().unwrap(), state);

    let writes = store.flash_mut().writes.len();
    let state_offset = PARTITION_BASE + STATE_OFFSET;
    assert_eq!(
        store.flash_mut().writes.last().map(|w| w.0),
        Some(state_offset)
    );
    assert_eq!(writes, 1);

    store.flash_mut().memory[(state_offset + 10) as usize] ^= 0x40;
    assert_eq!(store.load_state().unwrap(), DeviceState::default());
}

#[test]
fn session_log_round_trip_full_and_partial() {
    let mut store = open();
    let empty = SessionLog::new(16);
    store.save_sessions(&empty).unwrap();
    let loaded = store.load_sessions(16).unwrap();
    assert!(loaded.is_empty());
    assert_eq!(loaded.retention(), 16);
    assert_eq!(loaded.next_id(), 1);

    let mut log = SessionLog::new(16);
    for i in 0..20u32 {
        let mut session = SessionAccumulator::start(
            log.allocate_id(),
            i as u64 * 1000,
            Some(1_700_000_000 + i * 100),
            80,
            12_400,
            22,
        );
        session.sample(i as u64 * 1000 + 500, 5_000, 12_500, 81, 23);
        let record: SessionRecord = session.close(Some(1_700_000_000 + i * 100 + 1));
        log.push(record);
    }
    assert_eq!(log.len(), 16);
    store.save_sessions(&log).unwrap();
    let loaded = store.load_sessions(16).unwrap();
    assert_eq!(loaded.len(), 16);
    assert_eq!(loaded.retention(), 16);
    assert_eq!(loaded.next_id(), log.next_id());
    for i in 0..16 {
        assert_eq!(loaded.get(i), log.get(i));
    }
}

#[test]
fn corrupt_or_full_session_sector_yields_empty_log() {
    let mut store = open();
    let mut log = SessionLog::new(8);
    let mut session = SessionAccumulator::start(1, 0, None, 60, 12_000, 20);
    log.push(session.close(None));
    store.save_sessions(&log).unwrap();
    let session_offset = PARTITION_BASE + SESSION_OFFSET;
    store.flash_mut().memory[(session_offset + 20) as usize] ^= 0x10;
    let loaded = store.load_sessions(16).unwrap();
    assert!(loaded.is_empty());
    assert_eq!(loaded.retention(), 16);

    let full = SessionLog::new(32);
    let bytes = smartshunt_core::storage::encode_session_log(&full);
    assert!(bytes.len() <= SECTOR_SIZE as usize);
}

#[test]
fn bounds_and_alignment_are_enforced() {
    let mut store = open();
    assert_eq!(
        FlashStore::new(
            MockFlash::erased(0x40_0000),
            PARTITION_BASE,
            REQUIRED_LEN - 1
        )
        .err(),
        Some(FlashError::OutOfRange)
    );
    assert_eq!(
        FlashStore::new(MockFlash::erased(0x40_0000), PARTITION_BASE + 1, FLASH_LEN).err(),
        Some(FlashError::OutOfRange)
    );
    assert_eq!(
        FlashStore::new(
            MockFlash::erased(PARTITION_BASE + REQUIRED_LEN - 1),
            PARTITION_BASE,
            REQUIRED_LEN
        )
        .err(),
        Some(FlashError::OutOfRange)
    );

    store.flash_mut().fail_reads = true;
    assert_eq!(store.load_config().err(), Some(FlashError::Storage));
    assert_eq!(store.load_state().err(), Some(FlashError::Storage));
    assert_eq!(store.load_sessions(16).err(), Some(FlashError::Storage));

    store.flash_mut().fail_reads = false;
    store.flash_mut().fail_writes = true;
    assert_eq!(
        store.save_state(&DeviceState::default()).err(),
        Some(FlashError::Storage)
    );
    assert_eq!(
        store.save_config(ConfigSlot::A, 1, &sample()).err(),
        Some(FlashError::Storage)
    );
    assert_eq!(
        store.save_sessions(&SessionLog::new(16)).err(),
        Some(FlashError::Storage)
    );
}

#[test]
fn each_save_touches_only_its_own_sector() {
    let mut store = open();
    store.save_config(ConfigSlot::A, 1, &sample()).unwrap();
    store.save_config(ConfigSlot::B, 2, &sample()).unwrap();
    store.save_state(&DeviceState::default()).unwrap();
    store.save_sessions(&SessionLog::new(16)).unwrap();
    let offsets: Vec<u32> = store.flash_mut().writes.iter().map(|w| w.0).collect();
    assert_eq!(
        offsets,
        vec![
            PARTITION_BASE + CONFIG_A_OFFSET,
            PARTITION_BASE + CONFIG_B_OFFSET,
            PARTITION_BASE + STATE_OFFSET,
            PARTITION_BASE + SESSION_OFFSET,
        ]
    );
    assert!(store
        .flash_mut()
        .writes
        .iter()
        .all(|w| w.1 == SECTOR_SIZE as usize));
}
