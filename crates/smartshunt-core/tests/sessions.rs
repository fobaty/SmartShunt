//! Session integrator, records, ring retention and sleep-delta reconciliation.

use smartshunt_core::session::*;

#[test]
fn integrator_matches_documented_vectors() {
    let mut acc = SessionAccumulator::start(1, 0, None, 80, 12_600, 20);
    // +10 A for 1 h -> 10,000 mAh charged.
    acc.sample(3_600_000, 10_000, 12_800, 85, 24);
    assert_eq!(acc.charged_mah(), 10_000);
    assert_eq!(acc.discharged_mah(), 0);
    assert_eq!(acc.duration_s(), 3600);
    // -2 A for 30 min -> 1,000 mAh discharged.
    acc.sample(5_400_000, -2_000, 12_200, 82, 22);
    assert_eq!(acc.charged_mah(), 10_000);
    assert_eq!(acc.discharged_mah(), 1_000);
    assert_eq!(acc.duration_s(), 5400);

    let record = acc.close(Some(1_700_000_000));
    assert_eq!(record.session_id, 1);
    assert_eq!(record.charged_mah, 10_000);
    assert_eq!(record.discharged_mah, 1_000);
    assert_eq!(record.duration_s, 5400);
    assert_eq!(record.v_min_mv, 12_200);
    assert_eq!(record.v_max_mv, 12_800);
    assert_eq!(record.soc_start, 80);
    assert_eq!(record.soc_end, 82);
    assert_eq!(record.min_soc, 80);
    assert_eq!(record.temp_min_c, 20);
    assert_eq!(record.temp_max_c, 24);
    assert_eq!(record.end_unix, 1_700_000_000);
    assert!(record.flags.contains(SessionFlags::TIME_VALID));
    assert!(!record.flags.contains(SessionFlags::CRANKING_SEEN));
    assert!(!acc.is_open());
}

#[test]
fn integrator_splits_sign_changes_and_ignores_duplicate_time() {
    let mut acc = SessionAccumulator::start(7, 1000, None, 60, 12_500, 20);
    acc.sample(2000, 3_600, 12_600, 60, 20); // +1 A*s = 1 mAh
    acc.sample(2000, 3_600, 12_600, 60, 20); // same timestamp ignored
    acc.sample(3000, -3_600, 12_400, 61, 21); // -1 A*s = 1 mAh
    assert_eq!(acc.charged_mah(), 1);
    assert_eq!(acc.discharged_mah(), 1);
    assert_eq!(acc.duration_s(), 2);
    assert_eq!(acc.record().v_min_mv, 12_400);
    assert_eq!(acc.record().v_max_mv, 12_600);

    // Accumulate a full hour of +1 A in 1 s steps; sub-mAh fractions survive.
    let mut acc = SessionAccumulator::start(8, 0, None, 60, 12_500, 20);
    for t in 1..=3600u64 {
        acc.sample(t * 1000, 1000, 12_500, 60, 20);
    }
    assert_eq!(acc.charged_mah(), 1000);
    assert_eq!(acc.duration_s(), 3600);
}

#[test]
fn time_valid_flag_tracks_unix_start() {
    let acc = SessionAccumulator::start(1, 0, Some(1_700_000_000), 50, 12_500, 20);
    assert!(acc.record().flags.contains(SessionFlags::TIME_VALID));
    assert_eq!(acc.record().start_unix, 1_700_000_000);

    let mut acc = SessionAccumulator::start(2, 0, None, 50, 12_500, 20);
    assert!(!acc.record().flags.contains(SessionFlags::TIME_VALID));
    let closed = acc.close(None);
    assert_eq!(closed.start_unix, 0);
    assert_eq!(closed.end_unix, 0);
    assert!(!closed.flags.contains(SessionFlags::TIME_VALID));
}

#[test]
fn snapshots_are_due_every_five_minutes() {
    let mut acc = SessionAccumulator::start(3, 0, Some(100), 70, 12_500, 20);
    acc.sample(300_000, 7200, 12_600, 70, 20);
    assert!(!acc.needs_snapshot(299_999));
    assert!(acc.needs_snapshot(300_000));

    let snap = acc.snapshot(300_000);
    assert_eq!(snap.duration_s, 300);
    assert_eq!(snap.charged_mah, 600);
    assert!(!acc.needs_snapshot(300_000));
    assert!(!acc.needs_snapshot(599_999));
    assert!(acc.needs_snapshot(600_000));

    let mut resumed = SessionAccumulator::resume(snap, 0);
    assert!(resumed.is_open());
    resumed.sample(1000, 7200, 12_700, 71, 21);
    let closed = resumed.close(Some(1_000_000));
    assert_eq!(closed.charged_mah, 602);
    assert_eq!(closed.duration_s, 301);
}

#[test]
fn cranking_notes_update_record() {
    let mut acc = SessionAccumulator::start(9, 0, None, 60, 12_500, 20);
    acc.note_cranking();
    acc.note_cranking();
    assert_eq!(acc.record().cranking_count, 2);
    assert!(acc.record().flags.contains(SessionFlags::CRANKING_SEEN));
    acc.note_weak_crank();
    assert!(acc.record().flags.contains(SessionFlags::WEAK_CRANK));
    assert_eq!(acc.record().cranking_count, 3);
}

#[test]
fn interrupted_snapshot_closes_with_reboot_flag() {
    let snapshot = SessionRecord {
        session_id: 12,
        duration_s: 300,
        charged_mah: 50,
        discharged_mah: 75,
        ..SessionRecord::EMPTY
    };
    let acc = SessionAccumulator::resume(snapshot, 0);
    let closed = acc.close_interrupted();
    assert!(closed.flags.contains(SessionFlags::ENDED_BY_REBOOT));
    assert_eq!(closed.charged_mah, 50);
    assert_eq!(closed.discharged_mah, 75);
}

#[test]
fn sleep_delta_reconciles_into_previous_session() {
    let mut log = SessionLog::new(8);
    let mut acc = SessionAccumulator::start(1, 0, Some(1000), 80, 12_600, 20);
    acc.sample(600_000, -6000, 12_300, 70, 20);
    let record = acc.close(Some(1600));
    log.push(record);
    let before = *log.last().unwrap();

    // Dashcam drained 500 mAh over 600 s of sleep.
    let delta = reconcile_sleep_delta(&mut log, 30_000, 29_500, 600).unwrap();
    assert_eq!(delta.session_id, 1);
    assert_eq!(delta.delta_mah, -500);
    let updated = *log.last().unwrap();
    assert_eq!(updated.discharged_mah, before.discharged_mah + 500);
    assert_eq!(updated.duration_s, before.duration_s + 600);
    assert_eq!(updated.end_unix, before.end_unix + 600);
    assert!(updated.flags.contains(SessionFlags::ENDED_BY_SLEEP_DELTA));

    // Home charger added 700 mAh while asleep.
    let delta = reconcile_sleep_delta(&mut log, 30_000, 30_700, 300).unwrap();
    assert_eq!(delta.delta_mah, 700);
    let updated = *log.last().unwrap();
    assert!(updated.charged_mah >= 700);
    assert!(updated.flags.contains(SessionFlags::ENDED_BY_SLEEP_DELTA));

    // Zero delta is ignored.
    assert_eq!(reconcile_sleep_delta(&mut log, 30_000, 30_000, 300), None);

    // Empty log yields None.
    let mut empty = SessionLog::new(8);
    assert_eq!(reconcile_sleep_delta(&mut empty, 1, 2, 1), None);
}

#[test]
fn ring_retention_order_and_paging() {
    let mut log = SessionLog::new(8);
    assert_eq!(log.allocate_id(), 1);
    assert_eq!(log.allocate_id(), 2);
    log.clear();
    assert_eq!(log.allocate_id(), 3); // IDs stay monotonic after clear

    for id in 1..=12u32 {
        log.push(SessionRecord {
            session_id: id,
            duration_s: id * 10,
            ..SessionRecord::EMPTY
        });
    }
    assert_eq!(log.len(), 8);
    let ids: Vec<u32> = log.iter().map(|r| r.session_id).collect();
    assert_eq!(ids, vec![5, 6, 7, 8, 9, 10, 11, 12]);
    assert_eq!(log.last().unwrap().session_id, 12);

    let (page, has_more) = log.page(0, 3);
    assert_eq!(
        page.iter().map(|r| r.session_id).collect::<Vec<_>>(),
        vec![5, 6, 7]
    );
    assert!(has_more);
    let (page, has_more) = log.page(7, 3);
    assert_eq!(
        page.iter().map(|r| r.session_id).collect::<Vec<_>>(),
        vec![8, 9, 10]
    );
    assert!(has_more);
    let (page, has_more) = log.page(10, 8);
    assert_eq!(
        page.iter().map(|r| r.session_id).collect::<Vec<_>>(),
        vec![11, 12]
    );
    assert!(!has_more);
    let (page, has_more) = log.page(12, 8);
    assert!(page.is_empty());
    assert!(!has_more);

    // Limit is clamped to 1..=8.
    let (page, _) = log.page(0, 0);
    assert_eq!(page.len(), 1);
    let (page, _) = log.page(0, 200);
    assert_eq!(page.len(), 8);

    // Retention is clamped to 8..32; shrinking drops the oldest entries.
    log.set_retention(4);
    assert_eq!(log.retention(), 8);
    let ids: Vec<u32> = log.iter().map(|r| r.session_id).collect();
    assert_eq!(ids, vec![5, 6, 7, 8, 9, 10, 11, 12]);

    let mut wide = SessionLog::new(16);
    for id in 1..=12u32 {
        wide.push(SessionRecord {
            session_id: id,
            ..SessionRecord::EMPTY
        });
    }
    assert_eq!(wide.len(), 12);
    wide.set_retention(8);
    let ids: Vec<u32> = wide.iter().map(|r| r.session_id).collect();
    assert_eq!(ids, vec![5, 6, 7, 8, 9, 10, 11, 12]);
    wide.set_retention(40);
    assert_eq!(wide.retention(), 32);
}

#[test]
fn session_record_binary_layout() {
    let record = SessionRecord {
        session_id: 42,
        start_unix: 1_700_000_000,
        end_unix: 1_700_003_600,
        duration_s: 3600,
        charged_mah: 12_500,
        discharged_mah: 3_400,
        v_min_mv: 11_850,
        v_max_mv: 14_400,
        fcc_mah: 45_000,
        capacity_est_mah: 44_100,
        soc_start: 62,
        soc_end: 78,
        min_soc: 60,
        flags: SessionFlags::from_bits(3),
        cranking_count: 1,
        temp_min_c: -5,
        temp_max_c: 32,
    };
    let bytes = record.encode();
    assert_eq!(bytes.len(), 40);
    assert_eq!(bytes[0..4], 42u32.to_le_bytes());
    assert_eq!(bytes[35], 3);
    assert_eq!(bytes[37], (-5i8) as u8);
    assert_eq!(bytes[39], 0);
    assert_eq!(SessionRecord::decode(&bytes).unwrap(), record);
    assert!(SessionRecord::decode(&bytes[..39]).is_none());
}
