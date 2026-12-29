//! Charts: which cells one draws, and the numbers and labels in them.

use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::filter::{Hidden, filterable};
use super::highlight::corners;
use super::refs::{Gone, MAX_COLS, MAX_ROWS, Pos, Rect, Splice, col_name};
use super::sheet::{Results, Sheet};
use super::value::{Format, Value};

/// The most charts a sheet can have. Each is worked out again after every change.
pub const CHART_LIMIT: usize = 20;
/// The most lines or bars side by side, which is how many colours can be told apart.
pub const SERIES_LIMIT: usize = 6;
/// The most points along a chart. More would be thinner than a line.
pub const POINT_LIMIT: usize = 400;
const TITLE_LIMIT: usize = 200;
/// Widths and heights a chart can have.
pub const WIDE: (u16, u16) = (200, 1200);
pub const TALL: (u16, u16) = (140, 800);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Column,
    Bar,
    Line,
    Pie,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chart {
    pub kind: Kind,
    /// Headings and labels are part of it. One that reaches the last row or column a sheet can
    /// have goes on reaching it.
    #[serde(with = "corners")]
    pub range: Rect,
    /// Each row is a line or a colour of its own, instead of each column.
    pub by_row: bool,
    pub title: String,
    /// The cell its top left corner is at.
    pub col: u32,
    pub row: u32,
    pub width: u16,
    pub height: u16,
}

/// Charts behind an `Rc`, as a sheet keeps the rest of what it holds.
pub type Charts = Rc<Vec<Chart>>;

/// What a chart draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Data {
    /// What each point is called.
    pub labels: Vec<String>,
    pub series: Vec<Series>,
    /// There are more points or series than it draws.
    pub is_cut: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    /// One for each label. A cell without a number has none.
    pub values: Vec<Option<f64>>,
    pub format: Format,
}

impl Chart {
    pub fn is_sound(&self) -> bool {
        let Rect { min, max } = self.range;
        min.col <= max.col
            && min.row <= max.row
            && max.col < MAX_COLS
            && max.row < MAX_ROWS
            && self.col < MAX_COLS
            && self.row < MAX_ROWS
            && (WIDE.0..=WIDE.1).contains(&self.width)
            && (TALL.0..=TALL.1).contains(&self.height)
            && self.title.len() <= TITLE_LIMIT
            && !self.title.contains(['\n', '\r'])
    }

    /// The chart after rows are removed. `None` once its cells are gone.
    pub fn without(mut self, gone: &Gone) -> Option<Self> {
        self.range = self.range.without(gone)?;
        self.row = gone.kept(self.row);
        Some(self)
    }

    /// The chart after rows or columns are inserted or deleted.
    pub fn spliced(mut self, edit: Splice) -> Option<Self> {
        self.range = self.range.spliced(edit)?;
        let (at, max) = if edit.cols {
            (&mut self.col, MAX_COLS)
        } else {
            (&mut self.row, MAX_ROWS)
        };
        *at = edit.moved(*at).unwrap_or(edit.at).min(max - 1);
        Some(self)
    }

    /// Whether each row should be a series of its own: where the numbers go across.
    pub fn goes_across(sheet: &Sheet, results: &Results, range: Rect) -> bool {
        let cells = Cells::of(sheet, results, range, &Hidden::default(), Filled::of(sheet));
        cells.cols.len() > cells.rows.len()
    }

    /// What it draws from the rows in view.
    pub fn data(&self, sheet: &Sheet, results: &Results, hidden: &Hidden, filled: Filled) -> Data {
        let cells = Cells::of(sheet, results, self.range, hidden, filled);
        let (points, lines) = if self.by_row {
            (&cells.cols, &cells.rows)
        } else {
            (&cells.rows, &cells.cols)
        };
        let at = |point: u32, line: u32| {
            if self.by_row {
                Pos::new(point, line)
            } else {
                Pos::new(line, point)
            }
        };
        let (point_names, line_names) = if self.by_row {
            (cells.head, cells.side)
        } else {
            (cells.side, cells.head)
        };
        let name = |i: u32, is_col: bool, from: Option<u32>| {
            let shown = from.map(|from| {
                let p = if is_col {
                    Pos::new(i, from)
                } else {
                    Pos::new(from, i)
                };
                results.display(sheet, p).replace(['\n', '\r'], " ")
            });
            shown.filter(|s| !s.trim().is_empty())
        };
        let mut data = Data {
            is_cut: cells.is_cut,
            ..Data::default()
        };
        let mut series: Vec<Series> = Vec::new();
        for &line in lines {
            let values: Vec<Option<f64>> = (points.iter())
                .map(|&point| number(results, at(point, line)))
                .collect();
            let Some(first) = values.iter().position(Option::is_some) else {
                continue;
            };
            if series.len() == SERIES_LIMIT {
                data.is_cut = true;
                break;
            }
            let format = results.values()[&at(points[first], line)].format;
            series.push(Series {
                name: name(line, !self.by_row, line_names).unwrap_or_else(|| {
                    if self.by_row {
                        format!("Row {}", line + 1)
                    } else {
                        format!("Column {}", col_name(line))
                    }
                }),
                values,
                format,
            });
        }
        // A named row with nothing filled in yet is a gap. One without a name, or with words
        // where the numbers would be, is no point at all.
        let has_words =
            |point: u32| (lines.iter()).any(|&line| results.value(at(point, line)) != Value::Empty);
        let names = points
            .iter()
            .map(|&point| name(point, self.by_row, point_names));
        let mut kept: Vec<(usize, String)> = (names.enumerate())
            .filter(|(i, name)| {
                let has_number = series.iter().any(|s| s.values[*i].is_some());
                has_number || (name.is_some() && !has_words(points[*i]))
            })
            .map(|(i, name)| (i, name.unwrap_or_else(|| (i + 1).to_string())))
            .collect();
        data.is_cut |= kept.len() > POINT_LIMIT;
        kept.truncate(POINT_LIMIT);
        for s in &mut series {
            s.values = kept.iter().map(|(i, _)| s.values[*i]).collect();
        }
        data.labels = kept.into_iter().map(|(_, name)| name).collect();
        data.series = series;
        data
    }
}

/// A number to draw. A date is one too, but names its row.
fn number(results: &Results, p: Pos) -> Option<f64> {
    let cell = results.values().get(&p)?;
    match cell.value {
        Value::Num(n) if cell.format != Format::Date => Some(n),
        _ => None,
    }
}

/// How far a sheet's cells go. Finding out takes a look at every cell, so all of its charts share
/// one.
#[derive(Clone, Copy)]
pub struct Filled {
    cols: u32,
    rows: u32,
    /// The rows above a total that closes the sheet.
    above_total: u32,
}

impl Filled {
    pub fn of(sheet: &Sheet) -> Self {
        let (cols, rows) = sheet.used();
        let above_total = filterable(sheet).1;
        Self {
            cols,
            rows,
            above_total,
        }
    }
}

/// The parts of a chart's range.
struct Cells {
    /// The columns and rows with numbers, without those that name them.
    cols: Vec<u32>,
    rows: Vec<u32>,
    /// The row that names the columns, and the column that names the rows.
    head: Option<u32>,
    side: Option<u32>,
    is_cut: bool,
}

impl Cells {
    fn of(sheet: &Sheet, results: &Results, range: Rect, hidden: &Hidden, filled: Filled) -> Self {
        let first = range.min.row;
        let mut end = filled.rows.min(range.max.row + 1);
        // A total would dwarf the rows it adds up. One chosen without them is drawn.
        if first < filled.above_total {
            end = end.min(filled.above_total);
        }
        // A row more than are drawn, for the headings, and one to tell that there are others.
        // Empty ones that are left out later count too.
        let most = POINT_LIMIT + 2;
        let mut rows: Vec<u32> = if first < end {
            hidden.within((first, end)).take(most).collect()
        } else {
            Vec::new()
        };
        let is_cut = rows.len() == most;
        let mut cols: Vec<u32> = (range.min.col..filled.cols.min(range.max.col + 1)).collect();
        let has_number = |c: u32, r: u32| number(results, Pos::new(c, r)).is_some();
        let has_text = |c: u32, r: u32| results.value(Pos::new(c, r)) != Value::Empty;

        let is_head = |r: u32| {
            (sheet.header && r == 0)
                || (cols.iter().any(|c| has_text(*c, r)) && !cols.iter().any(|c| has_number(*c, r)))
        };
        let head = (rows.first().copied()).filter(|r| rows.len() > 1 && is_head(*r));
        if head.is_some() {
            rows.remove(0);
        }
        let is_side = |c: u32| {
            rows.iter().any(|r| has_text(c, *r)) && !rows.iter().any(|r| has_number(c, *r))
        };
        let side = (cols.first().copied()).filter(|c| cols.len() > 1 && is_side(*c));
        if side.is_some() {
            cols.remove(0);
        }
        Self {
            cols,
            rows,
            head,
            side,
            is_cut,
        }
    }
}
