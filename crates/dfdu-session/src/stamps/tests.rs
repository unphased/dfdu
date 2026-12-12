use std::time::Instant;

use dfdu_tree::HostPath;

use super::*;
use crate::order::{SortKey, SortSpec};
use crate::snapshot::test_entry;
use crate::state::tests::browser;

/// A local browser of a temporary directory with the files `a` and `b`.
fn local(dir: &tempfile::TempDir) -> SessionState {
    for name in ["a", "b"] {
        std::fs::write(dir.path().join(name), name).unwrap();
    }
    let mut s = browser(vec![test_entry(0, "a", 2), test_entry(1, "b", 1)]);
    s.snap.dir_path = HostPath::local(dir.path());
    s.outside.local = true;
    s
}

#[cfg(unix)]
fn on_disk(dir: &tempfile::TempDir, name: &str) -> Times {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(dir.path().join(name)).unwrap();
    Times {
        btime: m.created().map_or(0, |t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap())
        }),
        ctime: m.ctime(),
        atime: m.atime(),
    }
}

#[cfg(unix)]
#[test]
fn a_time_column_that_asks_fills_in_the_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = local(&dir);
    fill(&mut s);
    assert_eq!(s.snap.entries[0].times, Times::default(), "not asked");
    s.stamps.want = true;
    fill(&mut s);
    assert_eq!(s.snap.entries[0].times, on_disk(&dir, "a"));
    assert_eq!(s.snap.entries[1].times, on_disk(&dir, "b"));
    assert!(s.snap.entries[0].times.ctime > 0);
}

#[cfg(unix)]
#[test]
fn sorting_by_a_looked_up_time_fills_in_the_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = local(&dir);
    for key in [SortKey::Btime, SortKey::Ctime, SortKey::Atime] {
        s.sort = SortSpec::for_key(key);
        fill(&mut s);
        assert_eq!(s.snap.entries[1].times, on_disk(&dir, "b"), "{key:?}");
    }
}

#[test]
fn a_scan_of_another_machine_has_nothing_to_look_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = local(&dir);
    s.outside.local = false;
    s.stamps.want = true;
    fill(&mut s);
    assert_eq!(s.snap.entries[0].times, Times::default());
}

#[test]
fn rows_sort_by_changed_and_accessed_times() {
    let mut s = browser(vec![test_entry(0, "old", 2), test_entry(1, "new", 1)]);
    s.snap.entries[0].times = Times {
        btime: 40,
        ctime: 10,
        atime: 30,
    };
    s.snap.entries[1].times = Times {
        btime: 1,
        ctime: 20,
        atime: 5,
    };
    let first = |s: &mut SessionState, key| {
        s.sort = SortSpec::for_key(key);
        s.request_sort();
        let _ = s.reorder(Instant::now(), false);
        s.snap.entries[s.list.rows[0]].name.to_vec()
    };
    assert_eq!(first(&mut s, SortKey::Ctime), b"new");
    assert_eq!(first(&mut s, SortKey::Atime), b"old");
    assert_eq!(first(&mut s, SortKey::Btime), b"old");
}
