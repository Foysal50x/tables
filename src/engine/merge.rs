//! Merged cells: a block that shows what its top left cell holds. The others hold nothing, so
//! nothing is ever out of sight.

use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::highlight::corners;
use super::refs::{Gone, MAX_COLS, MAX_ROWS, Rect, Splice};

/// The most merges a sheet can have. Looking for the one a cell is in goes through them all.
pub const MERGE_LIMIT: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Merge {
    #[serde(with = "corners")]
    pub range: Rect,
}

/// Merges behind an `Rc`, as a sheet keeps the rest of what it holds.
pub type Merges = Rc<Vec<Merge>>;

impl Merge {
    fn is_sound(&self) -> bool {
        let Rect { min, max } = self.range;
        min.col <= max.col
            && min.row <= max.row
            && max.col < MAX_COLS
            && max.row < MAX_ROWS
            && !self.range.is_single()
    }

    /// The merge after rows or columns are inserted or deleted. `None` once at most one of its
    /// cells is left.
    pub fn spliced(self, edit: Splice) -> Option<Self> {
        let range = self.range.block_spliced(edit)?;
        (!range.is_single()).then_some(Self { range })
    }

    /// The merge after rows are removed. `None` once at most one of its cells is left.
    pub fn without(self, gone: &Gone) -> Option<Self> {
        let range = self.range.block_without(gone)?;
        (!range.is_single()).then_some(Self { range })
    }
}

/// Whether a sheet can have these together: each more than a cell, and none over another.
pub fn are_sound(merges: &[Merge]) -> bool {
    merges.len() <= MERGE_LIMIT
        && merges.iter().enumerate().all(|(i, m)| {
            m.is_sound()
                && !merges[..i]
                    .iter()
                    .any(|before| before.range.meets(&m.range))
        })
}
