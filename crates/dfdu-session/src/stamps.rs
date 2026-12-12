//! Created, changed and accessed times, looked up on this machine for the rows of the list when the time
//! column or the sort asks for them. The scan records only the modified time, which rescans,
//! cleanup rules and the map need over the whole tree; the other two are only ever shown for
//! one directory at a time, so they are read when needed ([`fill`]).

use std::collections::HashMap;
use std::path::Path;

use dfdu_tree::HostPath;

use crate::order::SortKey;
use crate::snapshot::Times;
use crate::state::SessionState;

/// What has been looked up, and whether the front end shows a time column that needs it.
#[derive(Debug, Default)]
pub struct Stamps {
    /// The front end's time column shows changed or accessed times.
    pub want: bool,
    /// The times read in the directory shown, by device and inode, so a scan streaming in does
    /// not read them again. Entering another directory starts over, so coming back reads them
    /// fresh.
    cache: HashMap<(u64, u64), Times>,
    dir: Option<HostPath>,
}

/// Fills in the times of the rows, when the time column or the sort asks for them and the scan
/// is of this machine: the cached ones, and the others read now.
pub fn fill(s: &mut SessionState) {
    let sorted = matches!(s.sort.key, SortKey::Btime | SortKey::Ctime | SortKey::Atime);
    if !(s.stamps.want || sorted) || !s.outside.local || s.from_file.is_some() {
        return;
    }
    if s.stamps.dir.as_ref() != Some(&s.snap.dir_path) {
        s.stamps.cache.clear();
        s.stamps.dir = Some(s.snap.dir_path.clone());
    }
    for i in 0..s.snap.entries.len() {
        let e = &s.snap.entries[i];
        if e.pseudo {
            continue;
        }
        let key = e.dev_ino;
        let times = match s.stamps.cache.get(&key) {
            Some(&t) if key != (0, 0) => t,
            _ => {
                let t = read(&crate::tree::path_of(&s.snap, i).to_local());
                if key != (0, 0) {
                    s.stamps.cache.insert(key, t);
                }
                t
            }
        };
        s.snap.entries[i].times = times;
    }
}

/// Seconds since the Unix epoch of `t`; 0 when not known or before 1970.
fn secs(t: std::io::Result<std::time::SystemTime>) -> i64 {
    t.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// The times of `path` itself (a link is not followed); unknown ones 0. Windows has no inode
/// change time, and some Linux filesystems keep no birth time.
fn read(path: &Path) -> Times {
    let Ok(m) = std::fs::symlink_metadata(path) else {
        return Times::default();
    };
    let btime = secs(m.created());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Times {
            btime,
            ctime: m.ctime().max(0),
            atime: m.atime().max(0),
        }
    }
    #[cfg(not(unix))]
    {
        Times {
            btime,
            ctime: 0,
            atime: secs(m.accessed()),
        }
    }
}

#[cfg(test)]
mod tests;
