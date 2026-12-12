//! A slave's queue of the master's selections, worked through in order: each is shown until
//! its verdict settles, then for [`DWELL`], so a tranche sent by key repeat can be watched hit
//! by hit instead of only its last selection.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use dfdu_peer::{Nav, NavHash};

/// The most selections waiting; past it the oldest go, counted in [`Backlog::dropped`].
pub(crate) const CAP: usize = 200;
/// How long a settled verdict stays on screen before the next selection.
pub(crate) const DWELL: Duration = Duration::from_millis(50);
/// How long to wait for a verdict that does not settle (no hash from the master).
pub(crate) const PATIENCE: Duration = Duration::from_secs(1);

#[derive(Default, Debug)]
pub(crate) struct Backlog {
    navs: VecDeque<Nav>,
    /// The master's hashes for selections still waiting.
    hashes: HashMap<u64, String>,
    /// Selections dropped because the queue was full, since it was last empty.
    pub dropped: usize,
    /// When the selection now shown was applied, and when its verdict was seen settled.
    applied: Option<Instant>,
    settled: Option<Instant>,
}

impl Backlog {
    /// Queues `nav` behind the others.
    pub fn push(&mut self, nav: Nav) {
        if self.navs.is_empty() {
            self.dropped = 0;
        }
        self.navs.push_back(nav);
        if self.navs.len() > CAP
            && let Some(old) = self.navs.pop_front()
        {
            self.hashes.remove(&old.seq);
            self.dropped += 1;
        }
    }

    /// Keeps the master's hash until its selection is applied.
    pub fn hash(&mut self, hash: NavHash) {
        if self.navs.iter().any(|n| n.seq == hash.seq) {
            self.hashes.insert(hash.seq, hash.hash);
        }
    }

    /// Selections waiting.
    pub fn len(&self) -> usize {
        self.navs.len()
    }

    /// The next selection to apply, with its hash if it came: once the one shown has settled
    /// (or [`PATIENCE`] ran out) and stayed for [`DWELL`]. `settled` says whether the shown
    /// selection's verdict is final.
    pub fn next(&mut self, now: Instant, settled: bool) -> Option<(Nav, Option<String>)> {
        if let Some(applied) = self.applied {
            if self.settled.is_none() && (settled || now >= applied + PATIENCE) {
                self.settled = Some(now);
            }
            if self.settled.is_none_or(|at| now < at + DWELL) {
                return None;
            }
        }
        let nav = self.navs.pop_front()?;
        let hash = self.hashes.remove(&nav.seq);
        self.applied = Some(now);
        self.settled = None;
        Some((nav, hash))
    }

    /// When [`Backlog::next`] may have one ready, for the loop's wake.
    pub fn wake_at(&self) -> Option<Instant> {
        if self.navs.is_empty() {
            return None;
        }
        match (self.applied, self.settled) {
            (_, Some(at)) => Some(at + DWELL),
            (Some(at), None) => Some(at + PATIENCE),
            (None, None) => Some(Instant::now()),
        }
    }
}

/// A buffer gauge for `n` selections waiting, out of [`CAP`].
pub(crate) fn bar(n: usize) -> String {
    const CELLS: usize = 8;
    let full = n.saturating_mul(CELLS).div_ceil(CAP).min(CELLS);
    format!(
        "▕{}{}▏ {n} queued",
        "█".repeat(full),
        "░".repeat(CELLS - full)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nav(seq: u64) -> Nav {
        Nav {
            seq,
            path: format!("/source/{seq}"),
            name: seq.to_string(),
            kind: dfdu_peer::NavKind::File,
            size: 1,
            mtime: 0,
            parents: Vec::new(),
        }
    }
    fn seq(next: Option<(Nav, Option<String>)>) -> Option<u64> {
        next.map(|(nav, _)| nav.seq)
    }
    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn selections_go_one_at_a_time_after_each_settles_and_dwells() {
        let t = Instant::now();
        let mut b = Backlog::default();
        for s in 1..=3 {
            b.push(nav(s));
        }
        assert_eq!(b.len(), 3);
        assert_eq!(seq(b.next(t, true)), Some(1), "nothing shown yet: at once");
        assert_eq!(b.len(), 2);
        assert_eq!(seq(b.next(t + 10 * MS, false)), None, "still hashing");
        assert_eq!(
            seq(b.next(t + 20 * MS, true)),
            None,
            "settled: dwell starts"
        );
        assert_eq!(b.wake_at(), Some(t + 20 * MS + DWELL));
        assert_eq!(seq(b.next(t + 20 * MS + DWELL - MS, true)), None);
        let second = t + 20 * MS + DWELL;
        assert_eq!(seq(b.next(second, true)), Some(2));
        // A verdict that never settles waits out PATIENCE, then dwells as well.
        assert_eq!(b.wake_at(), Some(second + PATIENCE));
        assert_eq!(seq(b.next(second + PATIENCE - MS, false)), None);
        assert_eq!(seq(b.next(second + PATIENCE, false)), None);
        assert_eq!(seq(b.next(second + PATIENCE + DWELL, false)), Some(3));
        assert_eq!(b.len(), 0);
        assert_eq!(b.wake_at(), None);
    }

    #[test]
    fn a_selection_after_a_quiet_spell_goes_at_once() {
        let t = Instant::now();
        let mut b = Backlog::default();
        b.push(nav(1));
        assert_eq!(seq(b.next(t, true)), Some(1));
        assert_eq!(seq(b.next(t + 10 * MS, true)), None);
        b.push(nav(2));
        assert_eq!(seq(b.next(t + 5000 * MS, true)), Some(2));
    }

    #[test]
    fn a_hash_waits_with_its_selection() {
        let t = Instant::now();
        let mut b = Backlog::default();
        b.push(nav(1));
        b.push(nav(2));
        b.hash(NavHash {
            seq: 2,
            hash: "two".into(),
        });
        let (first, hash) = b.next(t, true).unwrap();
        assert_eq!((first.seq, hash), (1, None));
        assert!(b.next(t + MS, true).is_none(), "settled: dwell starts");
        let (second, hash) = b.next(t + MS + DWELL, true).unwrap();
        assert_eq!((second.seq, hash.as_deref()), (2, Some("two")));
    }

    #[test]
    fn a_full_queue_drops_the_oldest_and_counts_them() {
        let mut b = Backlog::default();
        for s in 0..CAP as u64 + 5 {
            b.push(nav(s));
        }
        assert_eq!(b.len(), CAP);
        assert_eq!(b.dropped, 5);
        assert_eq!(seq(b.next(Instant::now(), true)), Some(5));
    }
}
