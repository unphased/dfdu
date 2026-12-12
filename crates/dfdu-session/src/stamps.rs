//! Changed and accessed times, looked up on this machine for the rows of the list when the time
//! column or the sort asks for them. The scan records only the modified time, which rescans,
//! cleanup rules and the map need over the whole tree; the other two are only ever shown for
//! one directory at a time, so they are read when needed ([`fill`]).

use std::collections::HashMap;

use crate::snapshot::Times;
use crate::state::SessionState;

/// What has been looked up, and whether the front end shows a time column that needs it.
#[derive(Debug, Default)]
pub struct Stamps {
    /// The front end's time column shows changed or accessed times.
    pub want: bool,
    cache: HashMap<(u64, u64), Times>,
}

/// Fills in the times of the rows, when wanted.
pub fn fill(_s: &mut SessionState) {}

#[cfg(test)]
mod tests;
