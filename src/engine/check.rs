//! Checks: what cells may hold. Typing anything else is refused, and what gets in another way,
//! such as by pasting, is marked.

use std::collections::HashSet;
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::date::Order;
use super::eval::Computed;
use super::filter::{Span, filterable};
use super::highlight::{Same, corners};
use super::refs::{Gone, MAX_COLS, MAX_ROWS, Pos, Rect, Splice};
use super::sheet::{Calc, Cell, Results, Sheet, Style};
use super::value::{self, Format, Value};

/// The most checks a sheet can have. Each looks at all of its cells after every change.
pub const CHECK_LIMIT: usize = 50;
/// The most choices a list can have.
pub const CHOICE_LIMIT: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    /// One that reaches the last row or column a sheet can have goes on reaching it, whatever is
    /// inserted or deleted.
    #[serde(with = "corners")]
    pub range: Rect,
    pub allow: Allow,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Allow {
    /// These, as typed. Upper and lower case are the same.
    OneOf(Vec<String>),
    /// Numbers that aren't dates, from one to another, as typed. An empty end is open.
    Number(String, String),
    /// The same for dates.
    Date(String, String),
}

/// Checks behind an `Rc`, as a sheet keeps the rest of what it holds.
pub type Checks = Rc<Vec<Check>>;

impl Allow {
    /// Whether it makes sense.
    pub fn is_sound(&self) -> bool {
        match self {
            Self::OneOf(choices) => {
                (1..=CHOICE_LIMIT).contains(&choices.len()) && choices.iter().all(|s| is_choice(s))
            }
            Self::Number(from, to) | Self::Date(from, to) => {
                let is_date = matches!(self, Self::Date(..));
                let is_kind = |s: &String| (value::parse_literal(s).1 == Format::Date) == is_date;
                (from.is_empty() && to.is_empty())
                    || (Span::parse(from, to).is_some_and(|s| !s.is_backward())
                        && [from, to].iter().all(|s| s.is_empty() || is_kind(s)))
            }
        }
    }

    /// Ready to look at many cells.
    fn test(&self) -> Test {
        match self {
            Self::OneOf(choices) => Test::OneOf {
                shown: choices.iter().map(|s| s.to_lowercase()).collect(),
                same: (choices.iter())
                    .filter_map(|s| Same::of(&value::parse_literal(s).0))
                    .collect(),
            },
            Self::Number(from, to) => Test::Number(Span::parse(from, to)),
            Self::Date(from, to) => Test::Date(Span::parse(from, to)),
        }
    }
}

enum Test {
    OneOf {
        shown: HashSet<String>,
        same: HashSet<Same>,
    },
    /// Any number for `None`.
    Number(Option<Span>),
    Date(Option<Span>),
}

impl Test {
    fn has(&self, cell: &Computed, shown: impl Fn() -> String) -> bool {
        let is_in = |span: &Option<Span>| match cell.value {
            Value::Num(n) => span.as_ref().is_none_or(|s| s.has(n)),
            _ => false,
        };
        match self {
            Self::OneOf { shown: all, same } => {
                Same::of(&cell.value).is_some_and(|s| same.contains(&s))
                    || all.contains(&shown().trim().to_lowercase())
            }
            Self::Number(span) => cell.format != Format::Date && is_in(span),
            Self::Date(span) => cell.format == Format::Date && is_in(span),
        }
    }
}

/// Whether text can be a choice: something on one line that isn't a formula.
fn is_choice(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && !s.starts_with('=') && !s.contains(['\n', '\r'])
}

impl Check {
    pub fn is_sound(&self) -> bool {
        let Rect { min, max } = self.range;
        self.allow.is_sound()
            && min.col <= max.col
            && min.row <= max.row
            && max.col < MAX_COLS
            && max.row < MAX_ROWS
    }

    /// The check after rows are removed.
    pub fn without(mut self, gone: &Gone) -> Option<Self> {
        self.range = self.range.without(gone)?;
        Some(self)
    }

    /// The check after rows or columns are inserted or deleted. `None` once its cells are gone.
    pub fn spliced(mut self, edit: Splice) -> Option<Self> {
        self.range = self.range.spliced(edit)?;
        Some(self)
    }

    /// Whether a cell with `style` could be left holding what was typed. A formula can: what it
    /// comes to can change later, so it is marked instead.
    pub fn takes(&self, typed: &str, style: Style, dates: Order) -> bool {
        if typed.is_empty() || typed.starts_with('=') {
            return true;
        }
        let at = Pos::new(0, 0);
        let mut sheet = Sheet::default();
        let input = "".into();
        sheet.put(at, Cell { input, style });
        sheet.enter_typed(at, typed, dates);
        let mut calc = Calc::default();
        calc.run(&[("", &sheet)], 0.0);
        let results = calc.on(0);
        (results.values().get(&at))
            .is_none_or(|c| self.allow.test().has(c, || results.display(&sheet, at)))
    }
}

impl Sheet {
    /// What a cell may hold, if that is limited. A kept heading isn't.
    pub fn check_at(&self, p: Pos) -> Option<&Check> {
        if self.header && p.row == 0 {
            return None;
        }
        self.checks().iter().find(|c| c.range.contains(p))
    }

    /// The cells that hold what they may not. A total that closes the sheet or its column may, and
    /// so may what is beside one that closes the sheet.
    pub fn broken(&self, results: &Results) -> HashSet<Pos> {
        let mut broken = HashSet::new();
        if self.checks().is_empty() {
            return broken;
        }
        let end = filterable(self).1;
        for check in self.checks() {
            let (r, test) = (check.range, check.allow.test());
            // One for a whole column is for the rows above its total.
            let last = if r.max.row + 1 == MAX_ROWS {
                end.saturating_sub(1)
            } else {
                r.max.row
            };
            if last < r.min.row {
                continue;
            }
            for col in r.min.col..=r.max.col.min(self.cols() - 1) {
                let cells = Pos::new(col, r.min.row)..=Pos::new(col, last);
                broken.extend(
                    (results.values().range(cells))
                        .filter(|(p, c)| {
                            c.value != Value::Empty
                                && !test.has(c, || results.display(self, **p))
                                && self.check_at(**p).is_some_and(|c| std::ptr::eq(c, check))
                                && !self.closes(**p)
                        })
                        .map(|(p, _)| *p),
                );
            }
        }
        broken
    }
}
