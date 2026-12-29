//! Filters: which rows a sheet leaves out of view because of what a column holds.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::highlight::Limit;
use super::refs::{MAX_COLS, Pos, Rect, Splice};
use super::sheet::{Results, Sheet};
use super::value::{self, Format, Value};

/// What a column must hold for a row to stay in view. A column has at most one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub col: u32,
    pub keep: Keep,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Keep {
    /// Everything but these, as cells show them. An empty cell shows an empty text. A value that
    /// turns up later is kept, so nothing new goes out of view unnoticed.
    Except(BTreeSet<String>),
    /// What a cell shows has this in it, in any case.
    Contains(String),
    Lacks(String),
    /// Numbers or dates from one to another, both kept, as typed. An empty end is open.
    Between(String, String),
}

/// Filters behind an `Rc`, as a sheet keeps the rest of what it holds.
pub type Filters = Rc<Vec<Filter>>;

/// An end of `Between`. A date without a time reaches to the end of its day.
struct End {
    limit: Value,
    is_day: bool,
}

impl End {
    /// `Err` when it isn't a number or date, and `None` when it is open.
    fn parse(typed: &str) -> Result<Option<Self>, ()> {
        if typed.is_empty() {
            return Ok(None);
        }
        let n = Limit::number(typed).ok_or(())?;
        Ok(Some(Self {
            limit: Value::Num(n),
            is_day: value::parse_literal(typed).1 == Format::Date && n.fract() == 0.0,
        }))
    }

    fn compare(&self, n: f64) -> Ordering {
        Value::Num(if self.is_day { n.floor() } else { n }).compare(&self.limit)
    }
}

/// Numbers or dates from one to another. At least one end isn't open.
pub(super) struct Span {
    from: Option<End>,
    to: Option<End>,
}

impl Span {
    pub fn parse(from: &str, to: &str) -> Option<Self> {
        let (from, to) = (End::parse(from).ok()?, End::parse(to).ok()?);
        (from.is_some() || to.is_some()).then_some(Self { from, to })
    }

    pub fn has(&self, n: f64) -> bool {
        self.from.as_ref().is_none_or(|e| e.compare(n).is_ge())
            && self.to.as_ref().is_none_or(|e| e.compare(n).is_le())
    }

    /// Whether it ends before it begins, and so has nothing in it.
    pub fn is_backward(&self) -> bool {
        match (&self.from, &self.to) {
            (Some(from), Some(to)) => to.limit.compare(&from.limit).is_lt(),
            _ => false,
        }
    }
}

impl Keep {
    /// Whether it makes sense.
    pub fn is_sound(&self) -> bool {
        match self {
            Self::Except(values) => !values.is_empty(),
            Self::Contains(text) | Self::Lacks(text) => !text.trim().is_empty(),
            Self::Between(from, to) => Span::parse(from, to).is_some(),
        }
    }

    /// The rows of `rows` whose cell in `col` doesn't have what it takes.
    fn refused(&self, col: u32, rows: (u32, u32), sheet: &Sheet, results: &Results) -> Vec<u32> {
        let shown = |row: u32| results.display(sheet, Pos::new(col, row));
        let all = rows.0..rows.1;
        match self {
            Self::Except(values) => all.filter(|row| values.contains(&shown(*row))).collect(),
            Self::Contains(text) | Self::Lacks(text) => {
                let text = text.trim().to_lowercase();
                let wanted = matches!(self, Self::Contains(_));
                all.filter(|row| shown(*row).to_lowercase().contains(&text) != wanted)
                    .collect()
            }
            Self::Between(from, to) => {
                let span = Span::parse(from, to);
                all.filter(|row| match results.value(Pos::new(col, *row)) {
                    Value::Num(n) => span.as_ref().is_some_and(|s| !s.has(n)),
                    _ => true,
                })
                .collect()
            }
        }
    }
}

impl Filter {
    pub fn is_sound(&self) -> bool {
        self.col < MAX_COLS && self.keep.is_sound()
    }

    /// The filter after rows or columns are inserted or deleted. `None` once its column is gone.
    pub fn spliced(mut self, edit: Splice) -> Option<Self> {
        if edit.cols {
            self.col = edit.moved(self.col).filter(|c| *c < MAX_COLS)?;
        }
        Some(self)
    }
}

/// The rows out of view, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hidden {
    rows: Vec<u32>,
    /// How many rows there were to choose from.
    of: usize,
}

impl Hidden {
    /// Rows with nothing in them stay, so there is always somewhere to type, and so do a total
    /// that closes the sheet and the row being filled in.
    pub fn new(sheet: &Sheet, results: &Results, entered: Option<u32>) -> Self {
        if sheet.filters().is_empty() {
            return Self::default();
        }
        let rows = filterable(sheet);
        let used: HashSet<u32> = (sheet.cells().iter())
            .filter(|(p, c)| (rows.0..rows.1).contains(&p.row) && !c.input.is_empty())
            .map(|(p, _)| p.row)
            .collect();
        let mut refused: BTreeSet<u32> = (sheet.filters().iter())
            .flat_map(|f| f.keep.refused(f.col, rows, sheet, results))
            .filter(|row| used.contains(row) && Some(*row) != entered)
            .collect();
        // The active cell needs a row to be in, even on a full sheet where none passes.
        if refused.len() as u32 == sheet.rows() {
            refused.pop_last();
        }
        Self {
            rows: refused.into_iter().collect(),
            of: used.len(),
        }
    }

    /// How many of the filled rows are in view, and how many there are.
    pub fn counts(&self) -> (usize, usize) {
        (self.of - self.rows.len(), self.of)
    }

    pub fn has(&self, row: u32) -> bool {
        self.rows.binary_search(&row).is_ok()
    }

    /// How many rows in view are above a row.
    pub fn place(&self, row: u32) -> u32 {
        row - self.rows.partition_point(|r| *r < row) as u32
    }

    /// The row in view that has so many in view above it.
    pub fn at(&self, place: u32) -> u32 {
        // Each hidden row stands at the place of the first row in view after it.
        let (mut lo, mut hi) = (0, self.rows.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.rows[mid] - mid as u32 <= place {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        place + lo as u32
    }

    /// The rows in view from `row` on.
    pub fn from(&self, row: u32) -> impl Iterator<Item = u32> + '_ {
        (self.place(row)..).map(|place| self.at(place))
    }

    /// The rows in view in `rows`, whose end is left out.
    pub fn within(&self, rows: (u32, u32)) -> impl Iterator<Item = u32> + '_ {
        (self.place(rows.0)..self.place(rows.1.max(rows.0))).map(|place| self.at(place))
    }

    /// Whether any row of a rect is out of view.
    pub fn meets(&self, r: Rect) -> bool {
        let k = self.rows.partition_point(|row| *row < r.min.row);
        self.rows.get(k).is_some_and(|row| *row <= r.max.row)
    }

    /// A rect without the rows out of view.
    pub fn parts(&self, r: Rect) -> Vec<Rect> {
        let part = |a: u32, b: u32| Rect::new(Pos::new(r.min.col, a), Pos::new(r.max.col, b));
        let mut from = r.min.row;
        let mut out = Vec::new();
        for &row in &self.rows[self.rows.partition_point(|row| *row < from)..] {
            if row > r.max.row {
                break;
            }
            if row > from {
                out.push(part(from, row - 1));
            }
            from = row + 1;
        }
        if from <= r.max.row {
            out.push(part(from, r.max.row));
        }
        out
    }
}

/// The rows a filter looks at: below a kept heading, and above a total that closes the sheet.
pub(super) fn filterable(sheet: &Sheet) -> (u32, u32) {
    let cols = sheet.used().0;
    // Not `used`, which counts rows below the total that only have a style.
    let filled = (sheet.cells().iter()).filter(|(_, c)| !c.input.is_empty());
    let mut end = filled.map(|(p, _)| p.row + 1).max().unwrap_or(0);
    let first = u32::from(sheet.header);
    if end > first + 1 && (0..cols).any(|c| sheet.closes(Pos::new(c, end - 1))) {
        end -= 1;
    }
    (first, end.max(first))
}

/// What a column's cells show and how many show each, in the order of a sort.
pub fn choices(sheet: &Sheet, results: &Results, col: u32) -> Vec<(String, usize)> {
    let (first, end) = filterable(sheet);
    let mut counts: BTreeMap<String, (Value, usize)> = BTreeMap::new();
    for row in first..end {
        let p = Pos::new(col, row);
        let choice =
            (counts.entry(results.display(sheet, p))).or_insert_with(|| (results.value(p), 0));
        choice.1 += 1;
    }
    let mut all: Vec<(String, (Value, usize))> = counts.into_iter().collect();
    all.sort_by(|(_, (a, _)), (_, (b, _))| {
        let is_empty = |v: &Value| *v == Value::Empty;
        is_empty(a).cmp(&is_empty(b)).then_with(|| a.compare(b))
    });
    all.into_iter().map(|(s, (_, n))| (s, n)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::refs::MAX_ROWS;
    use super::super::sheet::{Calc, Cell};
    use super::*;

    fn sheet(rows: &str) -> Sheet {
        let mut s = Sheet::default();
        s.header = true;
        for (r, row) in rows.split('\n').enumerate() {
            for (c, input) in row.split('|').enumerate() {
                s.enter(Pos::new(c as u32, r as u32), input);
            }
        }
        s
    }

    fn hidden(s: &Sheet) -> Vec<u32> {
        let mut calc = Calc::default();
        calc.run(&[("", s)], 46_000.5);
        Hidden::new(s, calc.on(0), None)
            .rows
            .iter()
            .map(|r| r + 1)
            .collect()
    }

    fn with(rows: &str, keep: Keep) -> Vec<u32> {
        let mut s = sheet(rows);
        assert!(keep.is_sound());
        s.set_filters(vec![Filter { col: 0, keep }]);
        hidden(&s)
    }

    fn except(values: &[&str]) -> Keep {
        Keep::Except(values.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn rows_are_kept_by_value_text_number_and_date() {
        let shops = "Shop|Paid\nTea House|$5\nBooks|$20\n|3\n\nTea Bar|=2*4";
        assert_eq!(with(shops, except(&["Books"])), [3]);
        // The fifth row has nothing in it at all.
        assert_eq!(with(shops, except(&[""])), [4]);
        assert_eq!(with(shops, Keep::Contains("TEA".into())), [3, 4]);
        assert_eq!(with(shops, Keep::Lacks("tea".into())), [2, 6]);
        let paid = "Paid\n$5\n20\n=2*4\nfree\n8.5";
        assert_eq!(
            with(paid, Keep::Between("5".into(), "$8".into())),
            [3, 5, 6]
        );
        assert_eq!(with(paid, Keep::Between("8".into(), "".into())), [2, 5]);
        let days = "Day\n2026-01-31\n2026-02-01\n2026-02-28\n2026-03-01";
        let keep = Keep::Between("2026-02-01".into(), "2026-02-28".into());
        assert_eq!(with(days, keep), [2, 5]);
    }

    #[test]
    fn a_closing_total_stays_and_every_filter_counts() {
        let mut s = sheet("Shop|Paid\nTea|5\nBooks|20\nTea|50\nTotal|=SUM(B2:B4)");
        s.set_filters(vec![
            Filter {
                col: 0,
                keep: Keep::Contains("tea".into()),
            },
            Filter {
                col: 1,
                keep: Keep::Between("".into(), "10".into()),
            },
        ]);
        assert_eq!(hidden(&s), [3, 4]);
        // A style below it doesn't make it any less the last row.
        s.restyle(Rect::cell(Pos::new(0, 6)), |st| st.bold = true);
        assert_eq!(hidden(&s), [3, 4]);
        // Its column moves with it, and takes it along when it goes.
        s.splice(Splice {
            cols: true,
            at: 0,
            count: 1,
        });
        assert_eq!(hidden(&s), [3, 4]);
        s.splice(Splice {
            cols: true,
            at: 1,
            count: -1,
        });
        assert_eq!(s.filters().len(), 1);
    }

    #[test]
    fn a_full_sheet_keeps_a_row_when_none_passes() {
        let mut s = Sheet::default();
        for row in 0..MAX_ROWS {
            let input = "x".into();
            let style = Default::default();
            s.put(Pos::new(0, row), Cell { input, style });
        }
        let keep = Keep::Contains("y".into());
        s.set_filters(vec![Filter { col: 0, keep }]);
        let mut calc = Calc::default();
        calc.run(&[("", &s)], 46_000.5);
        let h = Hidden::new(&s, calc.on(0), None);
        assert_eq!((h.place(s.rows()), h.at(0)), (1, MAX_ROWS - 1));
    }

    #[test]
    fn places_and_rows_agree() {
        let h = Hidden {
            rows: vec![0, 1, 4, 5, 9],
            of: 0,
        };
        let shown: Vec<u32> = h.from(0).take(6).collect();
        assert_eq!(shown, [2, 3, 6, 7, 8, 10]);
        for (place, row) in shown.iter().enumerate() {
            assert_eq!(h.place(*row), place as u32);
        }
        assert_eq!(h.within((3, 9)).collect::<Vec<_>>(), [3, 6, 7, 8]);
        let parts = h.parts(Rect::new(Pos::new(0, 1), Pos::new(2, 6)));
        let parts: Vec<String> = parts.iter().map(|r| r.to_string()).collect();
        assert_eq!(parts, ["A3:C4", "A7:C7"]);
        assert!(h.meets(Rect::cell(Pos::new(0, 4))) && !h.meets(Rect::cell(Pos::new(0, 3))));
    }

    #[test]
    fn choices_are_counted_and_in_order() {
        let s = sheet("Paid\n10\n9\n\n10\nfree");
        let mut calc = Calc::default();
        calc.run(&[("", &s)], 46_000.5);
        let all = choices(&s, calc.on(0), 0);
        let all: Vec<(&str, usize)> = all.iter().map(|(s, n)| (s.as_str(), *n)).collect();
        assert_eq!(all, [("9", 1), ("10", 2), ("free", 1), ("", 1)]);
    }
}
