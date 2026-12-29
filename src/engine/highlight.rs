//! Rules that fill cells by what they hold.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::refs::{Gone, MAX_COLS, MAX_ROWS, Pos, Rect};
use super::sheet::{Results, Sheet, Tint};
use super::value::{self, Format, Money, Value};

/// The most rules a sheet can have. Each looks at all of its cells after every change.
pub const RULE_LIMIT: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// The cells it looks at. One that reaches the last row or column a sheet can have goes on
    /// reaching it, whatever is inserted or deleted.
    #[serde(with = "corners")]
    pub range: Rect,
    pub test: Test,
    pub fill: Tint,
    /// Fills the row as far as the sheet is used, and not only the cell.
    pub row: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Test {
    Above(Limit),
    Below(Limit),
    /// What a cell shows has this in it, in any case.
    Contains(String),
    /// Another cell of the range has the same.
    Duplicate,
    /// A date before today.
    Overdue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Limit {
    /// A number or date as typed, read as a cell's would be.
    Value(String),
    /// What the same row has in a column.
    Column(u32),
}

pub(super) mod corners {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{Pos, Rect};

    pub fn serialize<S: Serializer>(r: &Rect, s: S) -> Result<S::Ok, S::Error> {
        [r.min.col, r.min.row, r.max.col, r.max.row].serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Rect, D::Error> {
        let [c0, r0, c1, r1] = <[u32; 4]>::deserialize(d)?;
        Ok(Rect {
            min: Pos::new(c0, r0),
            max: Pos::new(c1, r1),
        })
    }
}

impl Limit {
    pub fn number(text: &str) -> Option<f64> {
        match value::parse_literal(text).0 {
            Value::Num(n) => Some(n),
            _ => None,
        }
    }
}

impl Rule {
    /// Whether a saved one makes sense.
    pub fn is_sound(&self) -> bool {
        let Rect { min, max } = self.range;
        let limit = match &self.test {
            Test::Above(l) | Test::Below(l) => match l {
                Limit::Value(text) => Limit::number(text).is_some(),
                Limit::Column(c) => *c < MAX_COLS,
            },
            Test::Contains(text) => !text.trim().is_empty(),
            Test::Duplicate | Test::Overdue => true,
        };
        limit
            && min.col <= max.col
            && min.row <= max.row
            && max.col < MAX_COLS
            && max.row < MAX_ROWS
    }

    /// The rule after rows are removed.
    pub fn without(mut self, gone: &Gone) -> Option<Self> {
        self.range = self.range.without(gone)?;
        Some(self)
    }

    /// The rule after rows or columns are inserted or deleted. `None` once the cells it looks at,
    /// or the column it compares them with, are gone.
    pub fn spliced(mut self, edit: super::Splice) -> Option<Self> {
        self.range = self.range.spliced(edit)?;
        if let Test::Above(Limit::Column(c)) | Test::Below(Limit::Column(c)) = &mut self.test
            && edit.cols
        {
            *c = edit.moved(*c).filter(|c| *c < MAX_COLS)?;
        }
        Some(self)
    }
}

/// What the rules of a sheet fill. The number is the rule's place: the first one wins.
#[derive(Default)]
pub struct Marks {
    cells: HashMap<Pos, (usize, Tint)>,
    rows: HashMap<u32, (usize, Tint)>,
    /// How many columns a filled row reaches over.
    cols: u32,
}

impl Marks {
    /// `now` is the local date and time as a serial.
    pub fn new(sheet: &Sheet, results: &Results, now: f64) -> Self {
        let mut marks = Self::default();
        if sheet.rules().is_empty() {
            return marks;
        }
        marks.cols = sheet.used().0;
        for (k, rule) in sheet.rules().iter().enumerate() {
            let mark = (k, rule.fill);
            for p in matches(rule, sheet, results, now, marks.cols) {
                if rule.row {
                    marks.rows.entry(p.row).or_insert(mark);
                } else {
                    marks.cells.entry(p).or_insert(mark);
                }
            }
        }
        marks
    }

    pub fn fill(&self, p: Pos) -> Option<Tint> {
        let row = self.rows.get(&p.row).filter(|_| p.col < self.cols);
        let first = self.cells.get(&p).into_iter().chain(row);
        first.min_by_key(|(k, _)| *k).map(|(_, tint)| *tint)
    }

    /// Whether empty cells of a row may be filled too.
    pub fn has_row(&self, row: u32) -> bool {
        self.rows.contains_key(&row)
    }
}

/// What makes two cells the same.
#[derive(PartialEq, Eq, Hash)]
pub enum Same {
    Number(u64),
    Text(String),
    Bool(bool),
}

impl Same {
    pub fn of(v: &Value) -> Option<Self> {
        match v {
            // Adding zero makes -0 the same as 0.
            Value::Num(n) => Some(Self::Number((n + 0.0).to_bits())),
            Value::Text(s) if !s.trim().is_empty() => Some(Self::Text(s.trim().to_lowercase())),
            Value::Bool(b) => Some(Self::Bool(*b)),
            _ => None,
        }
    }
}

fn matches(rule: &Rule, sheet: &Sheet, results: &Results, now: f64, cols: u32) -> Vec<Pos> {
    let r = rule.range;
    let is_open = r.max.row + 1 == MAX_ROWS;
    let first = r.min.row.max(u32::from(sheet.header));
    if cols == 0 || first > r.max.row {
        return Vec::new();
    }
    let cells = (r.min.col..=r.max.col.min(cols - 1))
        .flat_map(|c| (results.values()).range(Pos::new(c, first)..=Pos::new(c, r.max.row)));
    let beyond = |limit: &Limit, way: Ordering| {
        let fixed = match limit {
            Limit::Value(text) => Limit::number(text).map(Value::Num),
            Limit::Column(_) => None,
        };
        (cells.clone())
            .filter(|(p, c)| {
                let other = match limit {
                    Limit::Value(_) => fixed.as_ref(),
                    Limit::Column(col) => {
                        (results.values().get(&Pos::new(*col, p.row))).map(|c| &c.value)
                    }
                };
                matches!((&c.value, other), (Value::Num(_), Some(Value::Num(_))))
                    && other.is_some_and(|o| c.value.compare(o) == way)
            })
            .map(|(p, _)| *p)
            .collect()
    };
    let mut found: Vec<Pos> = match &rule.test {
        Test::Above(limit) => beyond(limit, Ordering::Greater),
        Test::Below(limit) => beyond(limit, Ordering::Less),
        Test::Contains(text) => {
            let text = text.trim().to_lowercase();
            cells
                .filter(|(p, c)| match &c.value {
                    Value::Text(s) => s.to_lowercase().contains(&text),
                    Value::Empty | Value::Spark(_) => false,
                    _ => results.display(sheet, **p).to_lowercase().contains(&text),
                })
                .map(|(p, _)| *p)
                .collect()
        }
        Test::Duplicate => {
            let mut places: HashMap<Same, Vec<(Pos, Option<Money>)>> = HashMap::new();
            for (p, c) in cells {
                if let Some(same) = Same::of(&c.value) {
                    places
                        .entry(same)
                        .or_default()
                        .push((*p, results.money(*p)));
                }
            }
            let mut twice = Vec::new();
            for same in places.into_values() {
                let mut counts: HashMap<Option<Money>, usize> = HashMap::new();
                for (_, money) in &same {
                    *counts.entry(*money).or_default() += 1;
                }
                let count = |money| counts.get(&money).copied().unwrap_or(0);
                // An amount that names no currency can be the same as one in any.
                let is_twice = |money: Option<Money>| match money {
                    Some(_) => count(money) + count(None) > 1,
                    None => same.len() > 1,
                };
                twice.extend(same.iter().filter(|(_, m)| is_twice(*m)).map(|(p, _)| *p));
            }
            twice
        }
        Test::Overdue => cells
            .filter(|(_, c)| {
                c.format == Format::Date
                    && matches!(c.value, Value::Num(n) if n.floor() < now.floor())
            })
            .map(|(p, _)| *p)
            .collect(),
    };
    if is_open {
        // A whole column's total is about the others, not one of them.
        found.retain(|p| !sheet.closes(*p));
    }
    found
}

/// Rules behind an `Rc`, as a sheet keeps the rest of what it holds.
pub type Rules = Rc<Vec<Rule>>;

#[cfg(test)]
mod tests {
    use super::super::sheet::Calc;
    use super::super::{Splice, col_name};
    use super::*;

    const NOW: f64 = 46_000.5;

    fn sheet(rows: &str) -> Sheet {
        let mut s = Sheet::default();
        for (r, row) in rows.split('\n').enumerate() {
            for (c, input) in row.split('|').enumerate() {
                s.enter(Pos::new(c as u32, r as u32), input);
            }
        }
        s
    }

    fn column(c: u32) -> Rect {
        Rect::new(Pos::new(c, 0), Pos::new(c, MAX_ROWS - 1))
    }

    fn rule(range: Rect, test: Test) -> Rule {
        Rule {
            range,
            test,
            fill: Tint::Red,
            row: false,
        }
    }

    fn value(s: &str) -> Limit {
        Limit::Value(s.into())
    }

    /// The cells a sheet's rules fill, in order.
    fn filled(s: &Sheet) -> String {
        let mut calc = Calc::default();
        calc.run(&[("", s)], NOW);
        let marks = Marks::new(s, calc.on(0), NOW);
        let (cols, rows) = s.used();
        let all = (0..rows + 2).flat_map(|r| (0..cols + 2).map(move |c| Pos::new(c, r)));
        (all.filter(|p| marks.fill(*p).is_some()))
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn with(rows: &str, test: Test) -> String {
        let mut s = sheet(rows);
        s.set_rules(vec![rule(column(0), test)]);
        filled(&s)
    }

    #[test]
    fn numbers_above_and_below_a_limit() {
        let rows = "5\n$10\n10.5\nten\n\n=5*3\n=1/0\nTRUE";
        assert_eq!(with(rows, Test::Above(value("$10"))), "A3 A6");
        assert_eq!(with(rows, Test::Below(value("10"))), "A1");
        // Equal to someone reading a table.
        assert_eq!(with("=0.1+0.2", Test::Above(value("0.3"))), "");
        assert_eq!(
            with("2026-01-05\n2026-03-05", Test::Above(value("2026-02-01"))),
            "A2"
        );
    }

    #[test]
    fn a_number_is_compared_with_another_column_of_its_row() {
        let mut s = sheet("Spent|Budget\n5|10\n12|10\n7|\n8|x");
        s.header = true;
        let mut over = rule(column(0), Test::Above(Limit::Column(1)));
        s.set_rules(vec![over.clone()]);
        assert_eq!(filled(&s), "A3");
        over.row = true;
        s.set_rules(vec![over]);
        assert_eq!(filled(&s), "A3 B3");
        // The column it compares with moves, then goes.
        s.splice(Splice {
            cols: true,
            at: 1,
            count: 2,
        });
        assert_eq!(s.rules()[0].test, Test::Above(Limit::Column(3)));
        s.splice(Splice {
            cols: true,
            at: 3,
            count: -1,
        });
        assert!(s.rules().is_empty());
    }

    #[test]
    fn text_is_found_as_shown_in_any_case() {
        let rows = "Late fee\nplate\nLA TE\n$1,250";
        assert_eq!(with(rows, Test::Contains("LATE".into())), "A1 A2");
        assert_eq!(with(rows, Test::Contains("1,2".into())), "A4");
    }

    #[test]
    fn repeats_are_found_and_blanks_are_not() {
        let rows = "Tea\n tea \n5\n=2+3\n\n\n'5\nmilk\n-0\n0";
        assert_eq!(with(rows, Test::Duplicate), "A1 A2 A3 A4 A9 A10");
    }

    #[test]
    fn a_date_is_overdue_from_the_next_day() {
        let day = |n: f64| super::super::date::display(NOW.floor() + n).unwrap();
        let rows = [day(-1.0), day(0.0), day(1.0), "45000".into()].join("\n");
        assert_eq!(with(&rows, Test::Overdue), "A1");
    }

    #[test]
    fn a_whole_column_leaves_out_its_heading_and_total() {
        let mut s = sheet("900\n600\n700\n=SUM(A2:A3)");
        s.header = true;
        s.set_rules(vec![rule(column(0), Test::Above(value("650")))]);
        assert_eq!(filled(&s), "A3");
        // Cells picked by hand are all looked at.
        let picked = Rect::new(Pos::new(0, 1), Pos::new(0, 3));
        s.set_rules(vec![rule(picked, Test::Above(value("650")))]);
        assert_eq!(filled(&s), "A3 A4");
    }

    #[test]
    fn the_first_rule_wins() {
        let mut s = sheet("5|1\n50|1");
        let tinted = |limit: &str, fill, row| Rule {
            fill,
            row,
            ..rule(column(0), Test::Above(value(limit)))
        };
        let of = |s: &Sheet, p| {
            let mut calc = Calc::default();
            calc.run(&[("", s)], NOW);
            Marks::new(s, calc.on(0), NOW).fill(p)
        };
        let (cell, beside) = (Pos::new(0, 1), Pos::new(1, 1));
        s.set_rules(vec![
            tinted("10", Tint::Red, false),
            tinted("1", Tint::Blue, true),
        ]);
        assert_eq!(
            (of(&s, cell), of(&s, beside)),
            (Some(Tint::Red), Some(Tint::Blue))
        );
        s.set_rules(vec![
            tinted("1", Tint::Blue, true),
            tinted("10", Tint::Red, false),
        ]);
        assert_eq!(of(&s, cell), Some(Tint::Blue));
    }

    #[test]
    fn a_range_follows_its_cells() {
        let of = |r: Rect, cols, at, count| {
            let r = r.spliced(Splice { cols, at, count })?;
            let end = if r.max.row + 1 == MAX_ROWS {
                "end".to_string()
            } else {
                (r.max.row + 1).to_string()
            };
            let (a, b) = (col_name(r.min.col), col_name(r.max.col));
            Some(format!("{a}{}:{b}{end}", r.min.row + 1))
        };
        let some = |s: &str| Some(s.to_string());
        let part = Rect::new(Pos::new(1, 2), Pos::new(2, 5));
        assert_eq!(of(part, false, 0, 1), some("B4:C7"));
        assert_eq!(of(part, false, 4, 2), some("B3:C8"));
        assert_eq!(of(part, false, 6, 2), some("B3:C6"));
        assert_eq!(of(part, false, 0, -3), some("B1:C3"));
        assert_eq!(of(part, false, 5, -9), some("B3:C5"));
        assert_eq!(of(part, false, 2, -4), None);
        assert_eq!(of(part, true, 0, -2), some("A3:A6"));
        // A whole column stays whole.
        let whole = column(1);
        for (at, count) in [(0, 3), (9, 3), (0, -3), (9, -3)] {
            assert_eq!(of(whole, false, at, count), some("B1:Bend"));
        }
        assert_eq!(of(whole, true, 1, -1), None);
        let rest = Rect::new(Pos::new(1, 4), Pos::new(1, MAX_ROWS - 1));
        assert_eq!(of(rest, false, 0, 1), some("B6:Bend"));
        assert_eq!(of(rest, false, 3, -4), some("B4:Bend"));
    }

    #[test]
    fn a_rule_that_makes_no_sense_is_told_apart() {
        let ok = rule(column(0), Test::Overdue);
        assert!(ok.is_sound());
        let backwards = Rect {
            min: Pos::new(1, 0),
            max: Pos::new(0, 0),
        };
        let far = Rect::new(Pos::new(0, 0), Pos::new(MAX_COLS, 0));
        for bad in [
            rule(backwards, Test::Overdue),
            rule(far, Test::Overdue),
            rule(column(0), Test::Above(value("many"))),
            rule(column(0), Test::Below(Limit::Column(MAX_COLS))),
            rule(column(0), Test::Contains(" ".into())),
        ] {
            assert!(!bad.is_sound(), "{bad:?}");
        }
    }
}
