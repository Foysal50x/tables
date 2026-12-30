//! Cell positions, rectangles, and A1-style references as they appear in formula text.

use std::fmt;
use std::rc::Rc;

/// The largest sheet a reference may name.
pub const MAX_ROWS: u32 = 100_000;
pub const MAX_COLS: u32 = 702;

/// A cell's zero-based position. Ordered by column first, so a column range is one contiguous
/// slice of a `BTreeMap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub col: u32,
    pub row: u32,
}

impl Pos {
    pub const fn new(col: u32, row: u32) -> Self {
        Self { col, row }
    }
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", col_name(self.col), self.row + 1)
    }
}

/// An inclusive rectangle of cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub min: Pos,
    pub max: Pos,
}

impl Rect {
    pub fn new(a: Pos, b: Pos) -> Self {
        Self {
            min: Pos::new(a.col.min(b.col), a.row.min(b.row)),
            max: Pos::new(a.col.max(b.col), a.row.max(b.row)),
        }
    }

    pub fn cell(p: Pos) -> Self {
        Self { min: p, max: p }
    }

    pub fn cols(&self) -> u32 {
        self.max.col - self.min.col + 1
    }

    pub fn rows(&self) -> u32 {
        self.max.row - self.min.row + 1
    }

    pub fn contains(&self, p: Pos) -> bool {
        (self.min.col..=self.max.col).contains(&p.col)
            && (self.min.row..=self.max.row).contains(&p.row)
    }

    /// Whether all of another is in it.
    pub fn holds(&self, other: &Self) -> bool {
        self.contains(other.min) && self.contains(other.max)
    }

    /// Whether any cell is in both.
    pub fn meets(&self, other: &Self) -> bool {
        self.min.col <= other.max.col
            && other.min.col <= self.max.col
            && self.min.row <= other.max.row
            && other.min.row <= self.max.row
    }

    pub fn is_single(&self) -> bool {
        self.min == self.max
    }

    /// Follows its cells as rows or columns are inserted or deleted. A side at the last row or
    /// column a sheet can have stays there. `None` when every cell is gone.
    pub fn spliced(&self, edit: Splice) -> Option<Self> {
        let is_open = if edit.cols {
            self.max.col + 1 == MAX_COLS
        } else {
            self.max.row + 1 == MAX_ROWS
        };
        self.remapped(edit, is_open)
    }

    /// The same for a block of cells, whose sides all move.
    pub fn block_spliced(&self, edit: Splice) -> Option<Self> {
        self.remapped(edit, false)
    }

    /// `is_open` keeps its far side where it is.
    fn remapped(&self, edit: Splice, is_open: bool) -> Option<Self> {
        let (lo, hi, max) = if edit.cols {
            (self.min.col, self.max.col, MAX_COLS)
        } else {
            (self.min.row, self.max.row, MAX_ROWS)
        };
        let first = if is_open && lo == 0 {
            0
        } else {
            edit.moved(lo).unwrap_or(edit.at)
        };
        let last = if is_open {
            hi
        } else {
            // Before the cells deleted with it, if any are left.
            (edit.moved(hi).or(edit.at.checked_sub(1))?).min(max - 1)
        };
        if first > last {
            return None;
        }
        let mut r = *self;
        if edit.cols {
            (r.min.col, r.max.col) = (first, last);
        } else {
            (r.min.row, r.max.row) = (first, last);
        }
        Some(r)
    }

    /// Follows its cells as rows are removed, as [`Rect::spliced`] does.
    pub fn without(&self, gone: &Gone) -> Option<Self> {
        if self.max.row + 1 < MAX_ROWS {
            return self.block_without(gone);
        }
        Some(Self {
            min: Pos::new(self.min.col, gone.before(self.min.row)),
            max: self.max,
        })
    }

    /// The same for a block of cells, whose sides all move.
    pub fn block_without(&self, gone: &Gone) -> Option<Self> {
        let (first, last) = gone.span(self.min.row, self.max.row)?;
        Some(Self {
            min: Pos::new(self.min.col, first),
            max: Pos::new(self.max.col, last),
        })
    }

    /// Every position, row by row.
    pub fn iter(&self) -> impl Iterator<Item = Pos> + use<> {
        let r = *self;
        (r.min.row..=r.max.row)
            .flat_map(move |row| (r.min.col..=r.max.col).map(move |col| Pos::new(col, row)))
    }
}

impl fmt::Display for Rect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_single() {
            write!(f, "{}", self.min)
        } else {
            write!(f, "{}:{}", self.min, self.max)
        }
    }
}

/// `0 -> A`, `25 -> Z`, `26 -> AA`.
pub fn col_name(mut col: u32) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (col % 26) as u8);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    out.iter().rev().map(|&b| b as char).collect()
}

pub fn col_index(name: &str) -> Option<u32> {
    if name.is_empty() || name.len() > 3 {
        return None;
    }
    let mut n = 0u32;
    for b in name.bytes() {
        if !b.is_ascii_alphabetic() {
            return None;
        }
        n = n * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1;
    }
    (n <= MAX_COLS).then(|| n - 1)
}

/// One coordinate of a reference: `$` makes it absolute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Axis {
    pub at: u32,
    pub abs: bool,
}

/// One corner of a reference. `A:A` has no rows and `1:1` has no columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Corner {
    pub col: Option<Axis>,
    pub row: Option<Axis>,
}

/// A reference as written: `B2`, `$B$2:C9`, `A:A`, or `3:4`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reference {
    pub start: Corner,
    pub end: Option<Corner>,
}

impl Reference {
    /// The cells it names, open sides running to the sheet's edge.
    pub fn rect(&self) -> Rect {
        let end = self.end.unwrap_or(self.start);
        let lo = |a: Option<Axis>| a.map_or(0, |a| a.at);
        let hi = |a: Option<Axis>, max: u32| a.map_or(max - 1, |a| a.at);
        Rect::new(
            Pos::new(lo(self.start.col), lo(self.start.row)),
            Pos::new(hi(end.col, MAX_COLS), hi(end.row, MAX_ROWS)),
        )
    }

    /// Moves the relative coordinates, as copying a formula does. `None` once any leaves the sheet.
    pub fn shifted(&self, dcol: i64, drow: i64) -> Option<Self> {
        let axis = |a: Option<Axis>, d: i64, max: u32| match a {
            Some(a) if !a.abs => {
                let at = i64::from(a.at) + d;
                (0..i64::from(max)).contains(&at).then_some(Some(Axis {
                    at: at as u32,
                    abs: false,
                }))
            }
            other => Some(other),
        };
        let corner = |c: Corner| {
            Some(Corner {
                col: axis(c.col, dcol, MAX_COLS)?,
                row: axis(c.row, drow, MAX_ROWS)?,
            })
        };
        Some(Self {
            start: corner(self.start)?,
            end: match self.end {
                Some(c) => Some(corner(c)?),
                None => None,
            },
        })
    }

    /// The same reference `dcol` columns and `drow` rows on, `$` or not, as when the cells it
    /// names move there.
    pub fn carried(&self, dcol: i64, drow: i64) -> Option<Self> {
        let axis = |a: Option<Axis>, d: i64, max: u32| match a {
            Some(a) => {
                let at = i64::from(a.at) + d;
                (0..i64::from(max)).contains(&at).then_some(Some(Axis {
                    at: at as u32,
                    abs: a.abs,
                }))
            }
            None => Some(None),
        };
        let corner = |c: Corner| {
            Some(Corner {
                col: axis(c.col, dcol, MAX_COLS)?,
                row: axis(c.row, drow, MAX_ROWS)?,
            })
        };
        Some(Self {
            start: corner(self.start)?,
            end: match self.end {
                Some(c) => Some(corner(c)?),
                None => None,
            },
        })
    }

    /// Whether it is `$A$1`, or a range of such cells.
    pub fn is_fixed(&self) -> bool {
        let is_abs = |a: Option<Axis>| a.is_some_and(|a| a.abs);
        let fixed = |c: Corner| is_abs(c.col) && is_abs(c.row);
        fixed(self.start) && self.end.is_none_or(fixed)
    }

    /// Names the cells `to` gives for the ones it names, whose columns become rows. One without
    /// both a column and a row stays as it is.
    pub fn turned(&self, to: impl Fn(Pos) -> Pos) -> Self {
        let corner = |c: Corner| {
            let (Some(col), Some(row)) = (c.col, c.row) else {
                return c;
            };
            let p = to(Pos::new(col.at, row.at));
            Corner {
                col: Some(Axis {
                    at: p.col,
                    abs: row.abs,
                }),
                row: Some(Axis {
                    at: p.row,
                    abs: col.abs,
                }),
            }
        };
        Self {
            start: corner(self.start),
            end: self.end.map(corner),
        }
    }

    /// Follows the cells it names as rows are removed. `None` when all of them are gone.
    pub fn without(&self, gone: &Gone) -> Option<Self> {
        let put = |mut c: Corner, at: u32| {
            if let Some(a) = &mut c.row {
                a.at = at;
            }
            c
        };
        let Some(a) = self.start.row else {
            return Some(*self);
        };
        let Some((end, b)) = self.end.and_then(|end| Some((end, end.row?))) else {
            return Some(Self {
                start: put(self.start, gone.moved(a.at)?),
                end: self.end,
            });
        };
        let (lo, hi) = gone.span(a.at.min(b.at), a.at.max(b.at))?;
        let (s, e) = if a.at <= b.at { (lo, hi) } else { (hi, lo) };
        Some(Self {
            start: put(self.start, s),
            end: Some(put(end, e)),
        })
    }

    /// Follows the cells it names as rows or columns are inserted or deleted. `None` when every
    /// cell it named is gone.
    pub fn spliced(&self, edit: Splice) -> Option<Self> {
        let pick = |c: Corner| if edit.cols { c.col } else { c.row };
        let put = |mut c: Corner, at: u32| {
            let axis = if edit.cols { &mut c.col } else { &mut c.row };
            if let Some(a) = axis {
                a.at = at;
            }
            c
        };
        let Some(a) = pick(self.start) else {
            return Some(*self);
        };
        let Some(end) = self.end else {
            return edit.moved(a.at).map(|at| Self {
                start: put(self.start, at),
                end: None,
            });
        };
        let Some(b) = pick(end) else {
            return Some(*self);
        };
        let (lo, hi) = (a.at.min(b.at), a.at.max(b.at));
        let (lo, hi) = match edit.count {
            n if n >= 0 => (edit.moved(lo)?, edit.moved(hi)?),
            n => {
                let gone_end = edit.at + n.unsigned_abs() as u32;
                if lo >= edit.at && hi < gone_end {
                    return None;
                }
                (
                    edit.moved(lo).unwrap_or(edit.at),
                    edit.moved(hi).unwrap_or(edit.at.wrapping_sub(1)),
                )
            }
        };
        let (s, e) = if a.at <= b.at { (lo, hi) } else { (hi, lo) };
        Some(Self {
            start: put(self.start, s),
            end: Some(put(end, e)),
        })
    }
}

/// A reference and the sheet it reads: `B2`, `Income!B2`, or `'Project Costs'!B2:B9`. Without a
/// sheet it reads the formula's own.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub sheet: Option<Rc<str>>,
    pub cells: Reference,
}

impl Link {
    pub fn rect(&self) -> Rect {
        self.cells.rect()
    }

    /// Whether it names the sheet `name`. One that names none doesn't.
    pub fn names(&self, name: &str) -> bool {
        self.sheet.as_deref().is_some_and(|s| same_name(s, name))
    }

    /// Whether it reads the sheet `name` from a formula on that sheet.
    pub fn is_within(&self, name: &str) -> bool {
        self.sheet.is_none() || self.names(name)
    }

    /// The same sheet's other cells.
    pub fn with(&self, cells: Option<Reference>) -> Option<Self> {
        cells.map(|cells| Self {
            sheet: self.sheet.clone(),
            cells,
        })
    }

    pub fn on(&self, sheet: Option<&str>) -> Self {
        Self {
            sheet: sheet.map(Into::into),
            cells: self.cells,
        }
    }
}

/// Sheet names match whatever their case.
pub fn same_name(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// A sheet's name as a formula writes it. Quoted unless it is a plain word that can't be taken
/// for a cell, a column, a number, or TRUE or FALSE.
pub fn quoted(name: &str) -> String {
    let word = name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    let letters = (name.bytes()).take_while(u8::is_ascii_alphabetic).count();
    let like_cell =
        (1..=3).contains(&letters) && name[letters..].bytes().all(|b| b.is_ascii_digit());
    let like_bool = ["TRUE", "FALSE"]
        .iter()
        .any(|b| name.eq_ignore_ascii_case(b));
    if word && !name.is_empty() && !like_cell && !like_bool {
        name.into()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(sheet) = &self.sheet {
            write!(f, "{}!", quoted(sheet))?;
        }
        write!(f, "{}", self.cells)
    }
}

/// Rows or columns inserted (`count > 0`) before `at`, or deleted (`count < 0`) from `at` on.
#[derive(Clone, Copy, Debug)]
pub struct Splice {
    pub cols: bool,
    pub at: u32,
    pub count: i64,
}

impl Splice {
    /// Where index `i` lands, or `None` if it was deleted.
    pub fn moved(&self, i: u32) -> Option<u32> {
        if i < self.at {
            return Some(i);
        }
        if self.count < 0 && i64::from(i) < i64::from(self.at) - self.count {
            return None;
        }
        Some((i64::from(i) + self.count) as u32)
    }

    /// How many the first `n` become. Those inserted among them count, and those after don't.
    pub fn kept(&self, n: u32) -> u32 {
        if self.count >= 0 {
            return if self.at < n {
                n + self.count as u32
            } else {
                n
            };
        }
        let end = i64::from(self.at) - self.count;
        n - (i64::from(n).min(end) - i64::from(n.min(self.at))) as u32
    }

    pub fn moved_pos(&self, p: Pos) -> Option<Pos> {
        if self.cols {
            Some(Pos::new(self.moved(p.col)?, p.row))
        } else {
            Some(Pos::new(p.col, self.moved(p.row)?))
        }
    }
}

/// Rows that are removed together, wherever they are.
pub struct Gone(Vec<Run>);

/// Removed rows next to each other.
struct Run {
    start: u32,
    end: u32,
    /// How many are removed up to its end.
    total: u32,
}

impl Gone {
    /// From rows in order.
    pub fn new(rows: &[u32]) -> Self {
        let mut runs: Vec<Run> = Vec::new();
        for (i, &row) in rows.iter().enumerate() {
            let total = i as u32 + 1;
            match runs.last_mut() {
                Some(run) if run.end == row => (run.end, run.total) = (row + 1, total),
                _ => runs.push(Run {
                    start: row,
                    end: row + 1,
                    total,
                }),
            }
        }
        Self(runs)
    }

    pub fn count(&self) -> u32 {
        self.0.last().map_or(0, |r| r.total)
    }

    /// How many of the first `n` rows are left.
    pub fn kept(&self, n: u32) -> u32 {
        match self.find(n) {
            Ok(run) => run.start - (run.total - (run.end - run.start)),
            Err(before) => n - before,
        }
    }

    /// The run a row is in, or how many rows before it are removed.
    fn find(&self, row: u32) -> Result<&Run, u32> {
        let k = self.0.partition_point(|r| r.end <= row);
        match self.0.get(k) {
            Some(run) if run.start <= row => Ok(run),
            _ => Err(k.checked_sub(1).map_or(0, |k| self.0[k].total)),
        }
    }

    /// Where a row lands, or `None` if it is removed.
    pub fn moved(&self, row: u32) -> Option<u32> {
        self.find(row).err().map(|before| row - before)
    }

    /// Where a row lands, or the first one kept after it.
    fn before(&self, row: u32) -> u32 {
        match self.find(row) {
            Ok(run) => run.end - run.total,
            Err(before) => row - before,
        }
    }

    /// Where the first and last rows that stay land.
    fn span(&self, first: u32, last: u32) -> Option<(u32, u32)> {
        let lo = self.before(first);
        let hi = match self.find(last) {
            Ok(run) => (run.end - run.total).checked_sub(1)?,
            Err(before) => last - before,
        };
        (lo <= hi).then_some((lo, hi))
    }
}

impl fmt::Display for Corner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(c) = self.col {
            write!(f, "{}{}", if c.abs { "$" } else { "" }, col_name(c.at))?;
        }
        if let Some(r) = self.row {
            write!(f, "{}{}", if r.abs { "$" } else { "" }, r.at + 1)?;
        }
        Ok(())
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.start)?;
        if let Some(end) = self.end {
            write!(f, ":{end}")?;
        }
        Ok(())
    }
}
