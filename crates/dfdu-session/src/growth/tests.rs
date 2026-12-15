use std::path::PathBuf;
use std::sync::Arc;

use dfdu_store::history::{Growth, Sizes};

use super::*;
use crate::order::{SortKey, SortSpec};
use crate::snapshot::test_entry;
use crate::state::tests::browser;

fn sizes(disk: u64) -> Sizes {
    Sizes {
        disk,
        apparent: disk,
        entries: 1,
    }
}

/// Under the change sort each row gets its change since the last scan: a row the last scan
/// did not have counts as grown by all of its size.
#[test]
fn sorting_by_change_fills_in_each_rows_change() {
    let mut s = browser(vec![
        test_entry(0, "grew", 50),
        test_entry(1, "shrank", 10),
        test_entry(2, "new", 7),
    ]);
    s.growth = Some(Arc::new(Growth {
        root: PathBuf::from("/r"),
        at: 0,
        sizes: [
            (b"grew".to_vec(), sizes(20)),
            (b"shrank".to_vec(), sizes(40)),
        ]
        .into_iter()
        .collect(),
    }));
    fill(&mut s);
    assert_eq!(s.snap.entries[0].delta, 0, "not asked");
    s.sort = SortSpec::for_key(SortKey::Delta);
    fill(&mut s);
    let d: Vec<i64> = s.snap.entries.iter().map(|e| e.delta).collect();
    assert_eq!(d, [30, -30, 7]);
}
