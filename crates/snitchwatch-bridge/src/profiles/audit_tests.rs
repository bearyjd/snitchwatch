use super::*;
use proptest::prelude::*;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::Path;

const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = 24 * 60 * 60 * 1000;

fn pref(id: &str, name: &str) -> ProfileRef {
    profile_ref(id, name).expect("a valid id")
}

fn rec(kind: Kind, trigger: Trigger, at_ms: i64) -> Record {
    Record {
        seq: 0,
        at_ms,
        kind,
        from: None,
        to: Some(pref("home", "At Home")),
        trigger,
        network: None,
        actor_uid: None,
        enforcement: None,
        dropped_before: None,
    }
}

fn act(at_ms: i64) -> Record {
    rec(Kind::Activated, Trigger::Manual, at_ms)
}

fn ring_of(n: usize) -> Ring {
    let mut ring = Ring::new();
    for i in 0..n {
        ring.push(act(NOW - 1000 + i as i64), NOW);
    }
    ring
}

fn file_json(v: u32, next_seq: u64, records: &str) -> String {
    format!(
        r#"{{"v":{v},"nextSeq":{next_seq},"networkIds":{{"enabled":false,"consentTextId":null,"acceptedMs":null,"acceptedByUid":null}},"records":[{records}]}}"#
    )
}

const ONE_RECORD: &str = r#"{"seq":7,"atMs":1799999999000,"kind":"activated","from":null,"to":{"id":"home","name":"At Home"},"trigger":"manual","network":null,"actorUid":1000,"enforcement":null}"#;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn seqs(ring: &Ring) -> Vec<u64> {
    ring.records().iter().map(|r| r.seq).collect()
}

fn is_root() -> bool {
    crate::state_file::effective_uid() == 0
}

// ---- values -------------------------------------------------------------

#[test]
fn a_profile_ref_needs_a_valid_id_and_gets_a_sanitised_cut_name() {
    assert!(profile_ref("home", "x").is_some());
    assert!(profile_ref("A_b-9", "x").is_some());
    assert!(profile_ref(&"a".repeat(64), "x").is_some());
    for bad in ["", "has space", "a/b", "caf\u{e9}", &"a".repeat(65)] {
        assert!(profile_ref(bad, "x").is_none(), "{bad:?}");
    }
    let name = format!("a\u{202e}b\u{0}c{}", "\u{1d4b3}".repeat(100));
    let got = profile_ref("home", &name).unwrap();
    assert_eq!(got.id(), "home");
    assert_eq!(got.name(), got.name);
    assert!(!got.name.contains('\u{202e}') && !got.name.contains('\0'));
    assert_eq!(got.name.chars().count(), MAX_NAME_CHARS);
    assert!(got.name.starts_with("abc"));
}

#[test]
fn network_ids_and_reasons_are_sanitised_then_cut() {
    let net = format!("Cafe\u{202e}\n{}", "w".repeat(100));
    let got = sanitise_network(&net);
    assert_eq!(got.chars().count(), MAX_NETWORK_CHARS);
    assert!(got.starts_with("Cafe") && !got.contains('\u{202e}') && !got.contains('\n'));
    let reason = format!("bad\u{200b}{}", "r".repeat(500));
    let got = sanitise_reason(&reason);
    assert_eq!(got.chars().count(), MAX_REASON_CHARS);
    assert!(got.starts_with("badr"));
}

#[test]
fn a_record_has_the_wire_shape_of_the_spec() {
    let mut ring = Ring::new();
    ring.push(act(NOW), NOW);
    let bytes = ring.to_bytes_within(MAX_FILE_BYTES as usize).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(json["v"], 1);
    assert_eq!(json["nextSeq"], 2);
    assert_eq!(json["networkIds"]["enabled"], false);
    let record = &json["records"][0];
    assert_eq!(record["kind"], "activated");
    assert_eq!(record["trigger"], "manual");
    assert_eq!(record["atMs"], NOW);
    assert!(record["from"].is_null() && record["network"].is_null());
    assert!(record["actorUid"].is_null() && record["enforcement"].is_null());
    assert_eq!(record["to"]["id"], "home");
    assert!(record.get("droppedBefore").is_none(), "only when non-zero");
    let mut with_drop = act(NOW);
    with_drop.kind = Kind::ManualChoiceCleared;
    with_drop.trigger = Trigger::ProfileDeleted;
    with_drop.dropped_before = Some(3);
    with_drop.enforcement = Some(EnforcementSummary {
        installed: 1,
        not_enforced: 2,
        pending: 3,
        reason_sample: Some("no".into()),
    });
    ring.push(with_drop, NOW);
    let json: serde_json::Value =
        serde_json::from_slice(&ring.to_bytes_within(MAX_FILE_BYTES as usize).unwrap()).unwrap();
    let second = &json["records"][1];
    assert_eq!(second["kind"], "manualChoiceCleared");
    assert_eq!(second["trigger"], "profileDeleted");
    assert_eq!(second["droppedBefore"], 3);
    assert_eq!(second["enforcement"]["notEnforced"], 2);
    assert_eq!(second["enforcement"]["reasonSample"], "no");
}

// ---- the ring -----------------------------------------------------------

#[test]
fn push_allocates_seqs_from_one_and_ignores_the_callers() {
    let mut ring = Ring::new();
    assert_eq!(ring.next_seq(), 1);
    let mut r = act(NOW);
    r.seq = 99;
    assert_eq!(ring.push(r, NOW), 1);
    assert_eq!(ring.push(act(NOW), NOW), 2);
    assert_eq!(seqs(&ring), [1, 2]);
    assert_eq!(ring.next_seq(), 3);
}

#[test]
fn two_hundred_and_one_records_leave_two_hundred() {
    let ring = ring_of(201);
    assert_eq!(ring.records().len(), MAX_RECORDS);
    assert_eq!(ring.records().first().unwrap().seq, 2, "the oldest went");
    assert_eq!(ring.records().last().unwrap().seq, 201);
    assert_eq!(ring.next_seq(), 202, "seqs are never reused");
}

#[test]
fn old_records_are_dropped_at_load_and_at_each_append() {
    let old = NOW - 91 * DAY;
    let kept = NOW - 89 * DAY;
    let json = file_json(
        1,
        3,
        &format!(
            "{},{}",
            ONE_RECORD
                .replace("\"seq\":7", "\"seq\":1")
                .replace("1799999999000", &old.to_string()),
            ONE_RECORD
                .replace("\"seq\":7", "\"seq\":2")
                .replace("1799999999000", &kept.to_string()),
        ),
    );
    let ring = Ring::parse(json.as_bytes(), NOW).unwrap();
    assert_eq!(
        seqs(&ring),
        [2],
        "the 91 day old record is gone, the 89 day one kept"
    );

    let mut ring = Ring::new();
    ring.push(act(NOW - 10 * DAY), NOW - 10 * DAY);
    ring.push(act(NOW), NOW + 81 * DAY);
    assert_eq!(
        seqs(&ring),
        [2],
        "an append drops what is now older than 90 days"
    );
}

#[test]
fn parse_ignores_unknown_fields_and_keeps_the_record() {
    let record = ONE_RECORD.replace("\"seq\":7", "\"seq\":7,\"future\":{\"x\":1}");
    let json = file_json(1, 8, &record).replace("\"v\":1", "\"v\":1,\"extra\":true");
    let ring = Ring::parse(json.as_bytes(), NOW).unwrap();
    assert_eq!(seqs(&ring), [7]);
    assert_eq!(ring.records()[0].actor_uid, Some(1000));
    assert_eq!(ring.next_seq(), 8);
}

#[test]
fn parse_refuses_a_higher_version_and_garbage() {
    for json in [
        file_json(2, 8, ONE_RECORD),
        file_json(0, 8, ONE_RECORD),
        "not json".to_string(),
        String::new(),
        "[]".to_string(),
    ] {
        assert!(Ring::parse(json.as_bytes(), NOW).is_err(), "{json}");
    }
}

#[test]
fn parse_refuses_a_bad_profile_id_and_out_of_order_seqs() {
    let bad_id = ONE_RECORD.replace("\"id\":\"home\"", "\"id\":\"ho me\"");
    assert!(Ring::parse(file_json(1, 8, &bad_id).as_bytes(), NOW).is_err());
    let a = ONE_RECORD.replace("\"seq\":7", "\"seq\":5");
    let json = file_json(1, 9, &format!("{ONE_RECORD},{a}"));
    assert!(Ring::parse(json.as_bytes(), NOW).is_err(), "seqs must rise");
    let json = file_json(1, 9, &format!("{ONE_RECORD},{ONE_RECORD}"));
    assert!(
        Ring::parse(json.as_bytes(), NOW).is_err(),
        "no duplicate seq"
    );
}

#[test]
fn parse_lifts_a_stale_next_seq_above_the_newest_record() {
    let ring = Ring::parse(file_json(1, 1, ONE_RECORD).as_bytes(), NOW).unwrap();
    assert_eq!(ring.next_seq(), 8);
}

#[test]
fn parse_cuts_and_sanitises_what_the_file_says() {
    let long = "n".repeat(500);
    let record = ONE_RECORD
        .replace("At Home", &format!("{long}\\u202e"))
        .replace("\"network\":null", &format!("\"network\":\"{long}\""))
        .replace(
            "\"enforcement\":null",
            &format!("\"enforcement\":{{\"installed\":1,\"notEnforced\":0,\"pending\":0,\"reasonSample\":\"{long}\"}}"),
        );
    let ring = Ring::parse(file_json(1, 8, &record).as_bytes(), NOW).unwrap();
    let r = &ring.records()[0];
    assert_eq!(r.to.as_ref().unwrap().name.chars().count(), MAX_NAME_CHARS);
    assert_eq!(
        r.network.as_ref().unwrap().chars().count(),
        MAX_NETWORK_CHARS
    );
    let sample = r
        .enforcement
        .as_ref()
        .unwrap()
        .reason_sample
        .as_ref()
        .unwrap();
    assert_eq!(sample.chars().count(), MAX_REASON_CHARS);
}

#[test]
fn parse_keeps_only_the_newest_two_hundred() {
    let records: Vec<String> = (1..=250)
        .map(|n| ONE_RECORD.replace("\"seq\":7", &format!("\"seq\":{n}")))
        .collect();
    let ring = Ring::parse(file_json(1, 251, &records.join(",")).as_bytes(), NOW).unwrap();
    assert_eq!(ring.records().len(), MAX_RECORDS);
    assert_eq!(ring.records()[0].seq, 51);
}

#[test]
fn insert_by_seq_places_a_late_record_in_order_and_refuses_a_repeat() {
    let mut ring = Ring::new();
    let late = |seq: u64| {
        let mut r = act(NOW);
        r.seq = seq;
        r
    };
    assert!(ring.insert_by_seq(late(5), NOW));
    assert!(ring.insert_by_seq(late(2), NOW));
    assert!(ring.insert_by_seq(late(9), NOW));
    assert!(ring.insert_by_seq(late(7), NOW));
    assert_eq!(seqs(&ring), [2, 5, 7, 9]);
    assert_eq!(ring.next_seq(), 10, "above the highest inserted");
    assert!(!ring.insert_by_seq(late(5), NOW), "seq 5 is already there");
    assert_eq!(ring.records().len(), 4);
    assert_eq!(ring.push(act(NOW), NOW), 10);
}

#[test]
fn strip_network_all_blanks_every_record_and_deletes_none() {
    let mut ring = Ring::new();
    for i in 0..3 {
        let mut r = act(NOW);
        r.network = Some(format!("net-{i}"));
        ring.push(r, NOW);
    }
    assert!(ring.records().iter().all(|r| r.network.is_some()));
    ring.strip_network_all();
    assert_eq!(ring.records().len(), 3);
    assert!(ring.records().iter().all(|r| r.network.is_none()));
}

#[test]
fn a_page_is_newest_first_with_a_cursor_to_the_next() {
    let ring = ring_of(10);
    let first = ring.page(None, 4);
    assert_eq!(
        first.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        [10, 9, 8, 7]
    );
    assert_eq!(first.next_before_seq, Some(7));
    let second = ring.page(first.next_before_seq, 4);
    assert_eq!(
        second.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        [6, 5, 4, 3]
    );
    let last = ring.page(second.next_before_seq, 4);
    assert_eq!(
        last.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
        [2, 1]
    );
    assert_eq!(last.next_before_seq, None, "nothing older");
    let exact = ring.page(Some(5), 4);
    assert_eq!(exact.records.len(), 4);
    assert_eq!(
        exact.next_before_seq, None,
        "record 1 is the last, none older than it"
    );
    assert!(ring.page(Some(1), 4).records.is_empty());
}

#[test]
fn a_page_limit_is_clamped_to_one_through_a_hundred() {
    let ring = ring_of(150);
    assert_eq!(ring.page(None, 0).records.len(), 1);
    assert_eq!(ring.page(None, 100).records.len(), 100);
    let page = ring.page(None, 5000);
    assert_eq!(page.records.len(), MAX_PAGE_LIMIT);
    assert_eq!(page.next_before_seq, Some(page.records.last().unwrap().seq));
}

// ---- the size rule ------------------------------------------------------

#[test]
fn over_the_cap_the_oldest_records_go_until_the_file_fits() {
    let mut ring = ring_of(50);
    let all = ring.clone().to_bytes_within(usize::MAX).unwrap().len();
    let cap = all / 2;
    let bytes = ring.to_bytes_within(cap).unwrap();
    assert!(bytes.len() <= cap);
    assert!(ring.records().len() < 50 && !ring.records().is_empty());
    assert_eq!(ring.records().last().unwrap().seq, 50, "the newest stays");
    let back = Ring::parse(&bytes, NOW).unwrap();
    assert_eq!(back.records(), ring.records());
    assert_eq!(back.next_seq(), 51, "dropping records never lowers nextSeq");
}

fn worst_record() -> Record {
    let name = "\u{1d4b3}".repeat(MAX_NAME_CHARS);
    let id = "a".repeat(64);
    Record {
        seq: 0,
        at_ms: NOW,
        kind: Kind::Enforced,
        from: Some(ProfileRef {
            id: id.clone(),
            name: name.clone(),
        }),
        to: Some(ProfileRef { id, name }),
        trigger: Trigger::Enforcement,
        network: Some("\u{1d4b3}".repeat(MAX_NETWORK_CHARS)),
        actor_uid: Some(u32::MAX),
        enforcement: Some(EnforcementSummary {
            installed: u32::MAX,
            not_enforced: u32::MAX,
            pending: u32::MAX,
            reason_sample: Some("\u{1d4b3}".repeat(MAX_REASON_CHARS)),
        }),
        dropped_before: Some(u64::MAX),
    }
}

#[test]
fn two_hundred_maximal_records_fit_the_cap_without_dropping_any() {
    let mut ring = Ring::new();
    for _ in 0..MAX_RECORDS {
        ring.push(worst_record(), NOW);
    }
    let bytes = ring.to_bytes_within(MAX_FILE_BYTES as usize).unwrap();
    assert!(
        bytes.len() as u64 <= MAX_FILE_BYTES,
        "{} bytes",
        bytes.len()
    );
    assert_eq!(ring.records().len(), MAX_RECORDS);
    assert_eq!(
        Ring::parse(&bytes, NOW).unwrap().records().len(),
        MAX_RECORDS
    );
}

fn text(max: usize) -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just('\u{1d4b3}'),
            Just('"'),
            Just('\\'),
            Just('a'),
            Just('\u{e9}'),
            Just('\u{202e}')
        ],
        0..=max,
    )
    .prop_map(|c| c.into_iter().collect())
}

proptest! {
    #[test]
    fn every_file_the_writer_produces_is_within_the_cap_and_loads_back(
        count in 0usize..260,
        name in text(100),
        net in text(100),
        reason in text(300),
        uid in proptest::option::of(any::<u32>()),
    ) {
        let mut ring = Ring::new();
        for i in 0..count {
            let mut r = worst_record();
            r.from = profile_ref("p", &name);
            r.to = profile_ref(&"b".repeat(64), &name);
            r.network = Some(net.clone());
            r.actor_uid = uid;
            r.enforcement.as_mut().unwrap().reason_sample = Some(reason.clone());
            r.at_ms = NOW - i as i64;
            ring.push(r, NOW);
        }
        let bytes = ring.to_bytes_within(MAX_FILE_BYTES as usize).unwrap();
        prop_assert!(bytes.len() as u64 <= MAX_FILE_BYTES);
        let back = Ring::parse(&bytes, NOW).expect("what save writes, load accepts");
        prop_assert_eq!(back.records(), ring.records());
    }
}

// ---- the store and the file ---------------------------------------------

#[test]
fn a_missing_file_starts_empty_and_is_persistent() {
    let d = dir();
    let store = AuditStore::load(d.path().join(AUDIT_FILE_NAME), NOW);
    assert!(store.ring().records().is_empty());
    assert_eq!(store.ring().next_seq(), 1);
    assert!(store.persistent() && store.reason().is_none());
}

#[test]
fn an_in_memory_store_is_not_persistent_and_keeps_its_ring() {
    let mut store = AuditStore::in_memory();
    assert!(!store.persistent());
    assert_eq!(store.append(act(NOW), NOW), 1);
    assert_eq!(store.ring().records().len(), 1);
}

#[test]
fn an_appended_record_is_saved_owner_only_and_loads_back() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    let mut store = AuditStore::load(path.clone(), NOW);
    store.append(act(NOW), NOW);
    store.append(act(NOW), NOW);
    assert!(store.persistent());
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let again = AuditStore::load(path, NOW);
    assert_eq!(seqs(again.ring()), [1, 2]);
    assert_eq!(again.ring().next_seq(), 3, "seqs continue after a restart");
    let leftovers: Vec<_> = fs::read_dir(d.path()).unwrap().collect();
    assert_eq!(leftovers.len(), 1, "no temp file left behind");
}

#[test]
fn a_saved_file_never_exceeds_the_cap() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    let mut store = AuditStore::load(path.clone(), NOW);
    for _ in 0..MAX_RECORDS + 20 {
        store.append(worst_record(), NOW);
    }
    assert!(fs::metadata(&path).unwrap().len() <= MAX_FILE_BYTES);
    assert_eq!(
        AuditStore::load(path, NOW).ring().records().len(),
        MAX_RECORDS
    );
}

fn assert_unreadable_and_untouched(path: &Path, snapshot: impl Fn() -> Vec<u8>) {
    let before = snapshot();
    let mut store = AuditStore::load(path.to_path_buf(), NOW);
    assert!(!store.persistent(), "{path:?}");
    assert_eq!(store.reason(), Some(UNREADABLE_REASON));
    assert!(store.ring().records().is_empty());
    assert_eq!(store.append(act(NOW), NOW), 1, "memory keeps working");
    assert_eq!(store.ring().records().len(), 1);
    assert!(!store.persistent(), "and nothing is written this run");
    assert_eq!(snapshot(), before, "the file is byte-identical");
}

#[test]
fn a_bad_file_is_kept_in_memory_only_and_left_byte_identical() {
    for (_label, contents) in [
        ("bad json", b"{ nope".to_vec()),
        ("higher v", file_json(2, 8, ONE_RECORD).into_bytes()),
        ("oversize", vec![b' '; MAX_FILE_BYTES as usize + 1]),
    ] {
        let d = dir();
        let path = d.path().join(AUDIT_FILE_NAME);
        fs::write(&path, &contents).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_unreadable_and_untouched(&path, || fs::read(&path).unwrap());
    }
}

#[test]
fn a_group_writable_file_is_unreadable_and_left_alone() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    fs::write(&path, file_json(1, 8, ONE_RECORD)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
    assert_unreadable_and_untouched(&path, || fs::read(&path).unwrap());
}

#[test]
fn a_hard_linked_file_is_unreadable_and_left_alone() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    fs::write(&path, file_json(1, 8, ONE_RECORD)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&path, d.path().join("other")).unwrap();
    assert_unreadable_and_untouched(&path, || fs::read(&path).unwrap());
    assert_eq!(fs::metadata(&path).unwrap().nlink(), 2);
}

#[test]
fn a_symlink_is_unreadable_and_neither_followed_nor_replaced() {
    let d = dir();
    let target = d.path().join("target");
    fs::write(&target, file_json(1, 8, ONE_RECORD)).unwrap();
    let path = d.path().join(AUDIT_FILE_NAME);
    symlink(&target, &path).unwrap();
    assert_unreadable_and_untouched(&path, || fs::read(&target).unwrap());
    assert_eq!(fs::read_link(&path).unwrap(), target, "still a link");
}

fn mkfifo(path: &Path) {
    let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

#[test]
fn a_fifo_is_unreadable_without_hanging_and_left_alone() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    mkfifo(&path);
    assert_unreadable_and_untouched(&path, Vec::new);
    assert!(fs::symlink_metadata(&path)
        .unwrap()
        .file_type()
        .is_fifo_like());
}

trait FifoLike {
    fn is_fifo_like(&self) -> bool;
}
impl FifoLike for fs::FileType {
    fn is_fifo_like(&self) -> bool {
        use std::os::unix::fs::FileTypeExt;
        self.is_fifo()
    }
}

// ---- crash atomicity ----------------------------------------------------

#[test]
fn a_stray_temp_file_from_a_crash_is_ignored() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    let mut store = AuditStore::load(path.clone(), NOW);
    store.append(act(NOW), NOW);
    let stray = d.path().join(".profile_audit.json.1.00000000deadbeef.tmp");
    fs::write(&stray, b"half a file").unwrap();
    let again = AuditStore::load(path, NOW);
    assert!(again.persistent());
    assert_eq!(seqs(again.ring()), [1]);
    assert!(stray.exists(), "left for whoever owns it");
}

#[test]
fn a_write_that_fails_before_the_rename_leaves_the_old_file_intact() {
    if is_root() {
        eprintln!("skipped: root ignores directory permissions");
        return;
    }
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    let mut store = AuditStore::load(path.clone(), NOW);
    store.append(act(NOW), NOW);
    let before = fs::read(&path).unwrap();

    fs::set_permissions(d.path(), fs::Permissions::from_mode(0o500)).unwrap();
    assert_eq!(
        store.append(act(NOW), NOW),
        2,
        "the record is kept in memory"
    );
    assert!(!store.persistent());
    assert_eq!(store.reason(), Some(SAVE_FAILED_REASON));
    fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(fs::read(&path).unwrap(), before, "the old file is intact");
    assert_eq!(
        fs::read_dir(d.path()).unwrap().count(),
        1,
        "and no temp file is left"
    );
    assert_eq!(seqs(AuditStore::load(path.clone(), NOW).ring()), [1]);

    store.append(act(NOW), NOW);
    assert!(
        store.persistent() && store.reason().is_none(),
        "recovers on the next write"
    );
    assert_eq!(seqs(AuditStore::load(path, NOW).ring()), [1, 2, 3]);
}

// ---- the replace primitive ----------------------------------------------

fn replaced_with_new(path: &Path) {
    replace_bridge_owned(path, b"NEW").expect("replaceable");
    assert_eq!(fs::read(path).unwrap(), b"NEW");
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn a_bridge_owned_unusable_file_is_replaced() {
    for contents in [
        vec![b' '; MAX_FILE_BYTES as usize + 1],
        b"{ nope".to_vec(),
        file_json(2, 8, ONE_RECORD).into_bytes(),
    ] {
        let d = dir();
        let path = d.path().join(AUDIT_FILE_NAME);
        fs::write(&path, contents).unwrap();
        replaced_with_new(&path);
    }
}

#[test]
fn a_group_writable_bridge_owned_file_is_replaced_too() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    fs::write(&path, b"old").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    replaced_with_new(&path);
}

#[test]
fn a_missing_file_is_created() {
    let d = dir();
    replaced_with_new(&d.path().join(AUDIT_FILE_NAME));
}

fn is_unsafe(result: Result<(), ReplaceError>) -> bool {
    matches!(result, Err(ReplaceError::Unsafe(_)))
}

#[test]
fn a_hard_linked_file_is_not_replaced() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    let other = d.path().join("other");
    fs::write(&path, b"precious").unwrap();
    fs::hard_link(&path, &other).unwrap();
    assert!(is_unsafe(replace_bridge_owned(&path, b"NEW")));
    assert_eq!(fs::read(&path).unwrap(), b"precious");
    assert_eq!(fs::read(&other).unwrap(), b"precious");
    assert_eq!(fs::metadata(&path).unwrap().nlink(), 2);
}

#[test]
fn a_file_of_another_user_is_not_replaced() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    fs::write(&path, b"precious").unwrap();
    let me = crate::state_file::effective_uid();
    assert!(
        is_unsafe(replace_as(&path, b"NEW", me + 1)),
        "another euid owns nothing here"
    );
    assert_eq!(fs::read(&path).unwrap(), b"precious");
    replace_as(&path, b"NEW", me).expect("the same check passes for the owner");
    assert_eq!(fs::read(&path).unwrap(), b"NEW");
}

#[test]
fn a_symlink_is_not_replaced_and_its_target_is_untouched() {
    let d = dir();
    let target = d.path().join("target");
    fs::write(&target, b"precious").unwrap();
    let path = d.path().join(AUDIT_FILE_NAME);
    symlink(&target, &path).unwrap();
    assert!(is_unsafe(replace_bridge_owned(&path, b"NEW")));
    assert_eq!(fs::read(&target).unwrap(), b"precious");
    assert_eq!(fs::read_link(&path).unwrap(), target);
}

#[test]
fn a_fifo_is_not_replaced_and_does_not_hang() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    mkfifo(&path);
    assert!(is_unsafe(replace_bridge_owned(&path, b"NEW")));
    assert!(fs::symlink_metadata(&path)
        .unwrap()
        .file_type()
        .is_fifo_like());
}

#[test]
fn save_replacing_writes_the_ring_over_an_unreadable_file_and_unblocks_saving() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    fs::write(&path, file_json(2, 8, ONE_RECORD)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut store = AuditStore::load(path.clone(), NOW);
    assert!(!store.persistent());
    store.append(act(NOW), NOW);
    assert!(store.save_replacing(NOW).is_ok());
    assert!(store.persistent() && store.reason().is_none());
    assert_eq!(seqs(AuditStore::load(path.clone(), NOW).ring()), [1]);
    store.append(act(NOW), NOW);
    assert_eq!(
        seqs(AuditStore::load(path, NOW).ring()),
        [1, 2],
        "saving works again"
    );
}

#[test]
fn save_replacing_leaves_an_unsafe_file_alone_and_stays_unpersistent() {
    let d = dir();
    let path = d.path().join(AUDIT_FILE_NAME);
    let other = d.path().join("other");
    fs::write(&path, b"precious").unwrap();
    fs::hard_link(&path, &other).unwrap();
    let mut store = AuditStore::load(path.clone(), NOW);
    store.append(act(NOW), NOW);
    assert!(is_unsafe(store.save_replacing(NOW)));
    assert!(!store.persistent());
    assert_eq!(fs::read(&path).unwrap(), b"precious");
    assert_eq!(store.ring().records().len(), 1, "memory is untouched");
}
