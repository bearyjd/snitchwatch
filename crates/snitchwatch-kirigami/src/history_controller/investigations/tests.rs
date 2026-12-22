use super::*;

const NOW: i64 = 1_800_000_000_000;

fn example(name: &str) -> Entry {
    Entry {
        name: name.into(),
        query: "host:example.test".into(),
        range: "day".into(),
        from_ms: 0,
        to_ms: 0,
    }
}

#[test]
fn explicit_saves_survive_reopen_and_removal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.json");
    assert!(read(&path).unwrap().is_empty());
    assert!(!path.exists());
    assert_eq!(save(&path, example("Service"), NOW).unwrap().len(), 1);
    let entries = read(&path).unwrap();
    assert_eq!(entries[0].query, "host:example.test");
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert!(save(&path, example("Service"), NOW).is_err());
    assert!(remove(&path, "Service").unwrap().is_empty());
    assert!(read(&path).unwrap().is_empty());
    let body = std::fs::read_to_string(path).unwrap();
    assert!(!body.contains("example.test"));
}

#[test]
fn presets_resolve_at_reopen_and_fixed_ranges_preserve_instants() {
    let entry = example("Relative");
    let span = |now| {
        resolve(check_bounds(&entry, now).unwrap(), now)
            .unwrap()
            .range
            .unwrap()
    };
    assert_eq!(span(NOW + 1_000).to_ms, span(NOW).to_ms + 1_000);
    let fixed = Entry {
        range: "custom".into(),
        from_ms: NOW - 3000,
        to_ms: NOW - 2000,
        ..entry
    };
    for now in [NOW, NOW + 86_400_000] {
        let range = resolve(check_bounds(&fixed, now).unwrap(), now)
            .unwrap()
            .range
            .unwrap();
        assert_eq!((range.from_ms, range.to_ms), (fixed.from_ms, fixed.to_ms));
    }
    assert!(check_bounds(&fixed, NOW - 86_400_000 * 2).is_err());
}

#[test]
fn bad_or_foreign_files_do_not_get_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.json");
    for body in [b"not JSON".as_slice(), br#"{"version":2,"entries":[]}"#] {
        crate::private_files::write_private(&path, body).unwrap();
        assert!(read(&path).is_err());
        assert!(save(&path, example("Keep"), NOW).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), body);
    }
    let symlink = dir.path().join("link.json");
    std::os::unix::fs::symlink(&path, &symlink).unwrap();
    assert!(read(&symlink).is_err());
    assert!(save(&symlink, example("Keep"), NOW).is_err());
}

#[test]
fn refuses_invalid_and_oversized_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.json");
    for index in 0..MAX_ENTRIES {
        save(&path, example(&format!("Search {index}")), NOW).unwrap();
    }
    assert!(save(&path, example("Extra"), NOW).is_err());
    assert!(example(&"x".repeat(MAX_NAME + 1)).validate().is_err());
    for query in ["port:nope".to_owned(), "x".repeat(MAX_QUERY + 1)] {
        let entry = Entry {
            query,
            ..example("Search")
        };
        assert!(entry.validate().is_err());
    }
    let entry = Entry {
        range: "unknown".into(),
        ..example("Search")
    };
    assert!(entry.validate().is_err());
}
