//! A sheet's contents, and the edits people make to them.
//!
//! `Sheet` is cheap to clone: its cells sit behind an `Rc` that an edit copies on first write, so
//! undo keeps whole sheets instead of inverse operations.

use std::cell::Cell as StdCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::chart::{CHART_LIMIT, Chart, Charts};
use super::check::{CHECK_LIMIT, Check, Checks};
use super::date::{self, Order};
use super::eval::{Computed, Env, Values};
use super::filter::{Filter, Filters, Hidden};
use super::highlight::{RULE_LIMIT, Rule, Rules};
use super::merge::{MERGE_LIMIT, Merge, Merges};
use super::parse::{self, Expr};
use super::refs::{Gone, Link, MAX_COLS, MAX_ROWS, Pos, Rect, Splice};
use super::scenario::Scenarios;
use super::tailwind::{HUES, STEPS};
use super::value::{self, ErrorKind, Format, Money, Value};

/// A cell's colour, saved by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Tint {
    // Palette entries rather than fixed colours, so a table reads well in light and dark. As a
    // fill, each is the Light one of its shades, which keeps the names tables saved before shades.
    Gray,
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
    /// A fill of one of [`Tint::ALL`] at another of its [`SHADES`]. Never the Light one, which is
    /// the plain colour.
    Shade {
        color: u8,
        shade: u8,
    },
    // Fixed colours, the same in light and dark. Tables saved before the shades can hold these,
    // but the menus no longer offer them.
    Black,
    White,
    /// A Tailwind colour, by its place in [`HUES`] and [`STEPS`].
    Tailwind {
        hue: u8,
        step: u8,
    },
}

/// The shades a fill comes in, lightest first.
pub const SHADES: [&str; 4] = ["Pale", "Light", "Medium", "Deep"];
const LIGHT: u8 = 1;

impl Tint {
    /// The ones that suit both light and dark.
    pub const ALL: [Self; 9] = [
        Self::Gray,
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Pink,
    ];

    /// One of [`Tint::ALL`], by its place there, at one of [`SHADES`].
    pub fn shaded(color: u8, shade: u8) -> Self {
        if shade == LIGHT {
            Self::ALL[color as usize]
        } else {
            Self::Shade { color, shade }
        }
    }

    /// The fill menu, a shade at a time across the colours. No fill (`None`) heads the gray
    /// column, which moves down a shade for it: its grays are the lightest of all.
    pub fn fills() -> impl Iterator<Item = Option<Self>> {
        (0..SHADES.len() as u8).flat_map(|shade| {
            (0..Self::ALL.len() as u8).map(move |color| match (color, shade) {
                (0, 0) => None,
                (0, _) => Some(Self::shaded(0, shade - 1)),
                _ => Some(Self::shaded(color, shade)),
            })
        })
    }

    /// Where a palette entry sits among [`Tint::ALL`] and [`SHADES`].
    pub fn place(self) -> Option<(u8, u8)> {
        match self {
            Self::Shade { color, shade } => Some((color, shade)),
            t => Self::ALL
                .iter()
                .position(|&c| c == t)
                .map(|i| (i as u8, LIGHT)),
        }
    }

    pub fn name(self) -> String {
        match self {
            Self::Shade { color, shade } => {
                format!("{} {:?}", SHADES[shade as usize], Self::ALL[color as usize])
            }
            Self::Tailwind { hue, step } => {
                format!("{} {}", HUES[hue as usize].0, STEPS[step as usize])
            }
            named => format!("{named:?}"),
        }
    }

    /// The name a fill goes by in the menu, which gives the Light shade too.
    pub fn fill_name(self) -> String {
        match self.place() {
            Some((_, LIGHT)) => format!("Light {self:?}"),
            _ => self.name(),
        }
    }

    /// The sRGB of a colour that is the same in light and dark.
    pub fn fixed(self) -> Option<u32> {
        match self {
            Self::Black => Some(0x00_0000),
            Self::White => Some(0xFF_FFFF),
            Self::Tailwind { hue, step } => Some(HUES[hue as usize].1[step as usize]),
            _ => None,
        }
    }
}

impl From<Tint> for String {
    fn from(t: Tint) -> Self {
        t.name()
    }
}

impl TryFrom<String> for Tint {
    type Error = String;

    /// Reads a name such as `Green` or `Deep Green`, or a Tailwind class's ending such as
    /// `sky-400`.
    fn try_from(s: String) -> Result<Self, String> {
        let place = |i: Option<usize>| i.map(|i| i as u8);
        let color = |s: &str| {
            place(
                Self::ALL
                    .iter()
                    .position(|c| c.name().eq_ignore_ascii_case(s)),
            )
        };
        let found = if let Some((first, second)) = s.split_once([' ', '-']) {
            let shade = place(SHADES.iter().position(|n| n.eq_ignore_ascii_case(first)));
            let tailwind = || {
                let hue = place(HUES.iter().position(|h| h.0.eq_ignore_ascii_case(first)));
                let step = place(STEPS.iter().position(|n| second.parse() == Ok(*n)));
                hue.zip(step)
                    .map(|(hue, step)| Self::Tailwind { hue, step })
            };
            (shade
                .zip(color(second))
                .map(|(shade, color)| Self::shaded(color, shade)))
            .or_else(tailwind)
        } else {
            (Self::ALL.into_iter().chain([Self::Black, Self::White]))
                .find(|t| t.name().eq_ignore_ascii_case(&s))
        };
        found.ok_or_else(|| format!("{s:?} isn’t a color. Use one like Green or Deep Blue."))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    #[serde(skip_serializing_if = "is_default")]
    pub bold: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub italic: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub align: Option<HAlign>,
    #[serde(skip_serializing_if = "is_default")]
    pub color: Option<Tint>,
    #[serde(skip_serializing_if = "is_default")]
    pub fill: Option<Tint>,
    #[serde(skip_serializing_if = "is_default")]
    pub format: Format,
    #[serde(skip_serializing_if = "is_default")]
    pub decimals: Option<u8>,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub input: Rc<str>,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            input: "".into(),
            style: Style::default(),
        }
    }
}

impl Cell {
    pub fn is_blank(&self) -> bool {
        self.input.is_empty() && self.style == Style::default()
    }

    pub fn is_formula(&self) -> bool {
        self.style.format != Format::Text && self.input.len() > 1 && self.input.starts_with('=')
    }
}

pub const DEFAULT_COL_WIDTH: f32 = 104.0;
const START_COLS: u32 = 26;
const START_ROWS: u32 = 200;

/// How many columns and rows at the start stay in view while the rest scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frozen {
    pub cols: u32,
    pub rows: u32,
}

impl Frozen {
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_sound(&self) -> bool {
        self.cols <= MAX_COLS && self.rows <= MAX_ROWS
    }
}

#[derive(Clone, Debug)]
pub struct Sheet {
    cells: Rc<BTreeMap<Pos, Cell>>,
    widths: Rc<BTreeMap<u32, f32>>,
    rules: Rules,
    filters: Filters,
    checks: Checks,
    charts: Charts,
    merges: Merges,
    scenarios: Rc<Scenarios>,
    /// The first row stays in view while the rest scrolls, and sorting leaves it alone.
    pub header: bool,
    /// Beside what `header` keeps in view. These are sorted like any others.
    pub frozen: Frozen,
    cols: u32,
    rows: u32,
}

impl PartialEq for Sheet {
    /// Copies share their cells until one changes, so most comparisons read none of them.
    fn eq(&self, other: &Self) -> bool {
        (self.header, self.cols, self.rows) == (other.header, other.cols, other.rows)
            && self.frozen == other.frozen
            && (Rc::ptr_eq(&self.widths, &other.widths) || self.widths == other.widths)
            && (Rc::ptr_eq(&self.rules, &other.rules) || self.rules == other.rules)
            && (Rc::ptr_eq(&self.filters, &other.filters) || self.filters == other.filters)
            && (Rc::ptr_eq(&self.checks, &other.checks) || self.checks == other.checks)
            && (Rc::ptr_eq(&self.charts, &other.charts) || self.charts == other.charts)
            && (Rc::ptr_eq(&self.merges, &other.merges) || self.merges == other.merges)
            && (Rc::ptr_eq(&self.scenarios, &other.scenarios) || self.scenarios == other.scenarios)
            && (Rc::ptr_eq(&self.cells, &other.cells) || self.cells == other.cells)
    }
}

impl Default for Sheet {
    fn default() -> Self {
        Self {
            cells: Rc::default(),
            widths: Rc::default(),
            rules: Rc::default(),
            filters: Rc::default(),
            checks: Rc::default(),
            charts: Rc::default(),
            merges: Rc::default(),
            scenarios: Rc::default(),
            header: false,
            frozen: Frozen::default(),
            cols: START_COLS,
            rows: START_ROWS,
        }
    }
}

impl Sheet {
    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    pub fn cells(&self) -> &BTreeMap<Pos, Cell> {
        &self.cells
    }

    pub fn cell(&self, p: Pos) -> Option<&Cell> {
        self.cells.get(&p)
    }

    pub fn input(&self, p: Pos) -> &str {
        self.cells.get(&p).map_or("", |c| &c.input)
    }

    pub fn style(&self, p: Pos) -> Style {
        self.cells.get(&p).map_or_else(Style::default, |c| c.style)
    }

    pub fn width(&self, col: u32) -> f32 {
        self.widths.get(&col).copied().unwrap_or(DEFAULT_COL_WIDTH)
    }

    pub fn widths(&self) -> &BTreeMap<u32, f32> {
        &self.widths
    }

    pub fn set_width(&mut self, col: u32, width: f32) {
        Rc::make_mut(&mut self.widths).insert(col, width.clamp(32.0, 800.0).round());
    }

    /// What fills cells by what they hold, the first one first.
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn set_rules(&mut self, mut rules: Vec<Rule>) {
        rules.truncate(RULE_LIMIT);
        self.rules = Rc::new(rules);
    }

    /// What rows must hold to stay in view.
    pub fn filters(&self) -> &[Filter] {
        &self.filters
    }

    pub fn set_filters(&mut self, filters: Vec<Filter>) {
        self.filters = Rc::new(filters);
    }

    /// What its cells may hold. The first check that a cell is in counts.
    pub fn checks(&self) -> &[Check] {
        &self.checks
    }

    pub fn set_checks(&mut self, mut checks: Vec<Check>) {
        checks.truncate(CHECK_LIMIT);
        self.checks = Rc::new(checks);
    }

    /// Its charts, each over the ones before it.
    pub fn charts(&self) -> &[Chart] {
        &self.charts
    }

    pub fn set_charts(&mut self, mut charts: Vec<Chart>) {
        charts.truncate(CHART_LIMIT);
        self.charts = Rc::new(charts);
        self.grow();
    }

    pub fn scenarios(&self) -> &Scenarios {
        &self.scenarios
    }

    pub fn set_scenarios(&mut self, scenarios: Scenarios) {
        self.scenarios = Rc::new(scenarios);
    }

    pub fn merges(&self) -> &[Merge] {
        &self.merges
    }

    /// Sets which cells are merged. A merge that would hide what a cell holds is left out.
    pub fn set_merges(&mut self, mut merges: Vec<Merge>) {
        merges.retain(|m| {
            let mut filled = self.filled(m.range).into_iter();
            !filled.any(|p| p != m.range.min && !self.input(p).is_empty())
        });
        merges.truncate(MERGE_LIMIT);
        self.merges = Rc::new(merges);
        self.grow();
    }

    /// The merged cells that `p` is one of.
    pub fn merged(&self, p: Pos) -> Option<Rect> {
        (self.merges.iter().map(|m| m.range)).find(|r| r.contains(p))
    }

    /// Whether `p` is merged into another cell, which is the one that shows.
    pub fn is_covered(&self, p: Pos) -> bool {
        self.merged(p).is_some_and(|r| r.min != p)
    }

    /// A cell, with those merged with it.
    pub fn block(&self, p: Pos) -> Rect {
        self.merged(p).unwrap_or(Rect::cell(p))
    }

    /// Whether a rect is whole rows or columns.
    pub fn has_lines(&self, r: Rect) -> bool {
        (r.min.row == 0 && r.max.row + 1 >= self.rows)
            || (r.min.col == 0 && r.max.col + 1 >= self.cols)
    }

    /// A rect grown until it cuts no merged cells in two. Whole rows and columns stay as they are:
    /// a title merged across the sheet would otherwise make every column all of them.
    pub fn whole(&self, mut r: Rect) -> Rect {
        if self.has_lines(r) {
            return r;
        }
        let cut =
            |r: Rect| (self.merges.iter().map(|m| m.range)).find(|m| m.meets(&r) && !r.holds(m));
        while let Some(m) = cut(r) {
            r = Rect {
                min: Pos::new(r.min.col.min(m.min.col), r.min.row.min(m.min.row)),
                max: Pos::new(r.max.col.max(m.max.col), r.max.row.max(m.max.row)),
            };
        }
        r
    }

    /// Makes one cell of a rect, in place of any merges in it. The first of its cells that holds
    /// something moves to the top left, and what the others hold goes. What is past the last column
    /// or row a sheet can have is left out.
    pub fn merge(&mut self, mut r: Rect) {
        r.max.col = r.max.col.min(MAX_COLS - 1);
        r.max.row = r.max.row.min(MAX_ROWS - 1);
        if r.is_single() {
            return;
        }
        let kept = r.iter().find(|p| !self.input(*p).is_empty());
        if let Some(cell) = kept.and_then(|p| self.cell(p).cloned()) {
            self.clear(r);
            self.put(r.min, cell);
        }
        let merges = Rc::make_mut(&mut self.merges);
        merges.retain(|m| !m.range.meets(&r));
        merges.push(Merge { range: r });
        self.grow();
    }

    /// Takes apart the merges that are wholly in a rect.
    pub fn unmerge(&mut self, r: Rect) {
        if self.has_merges(r) {
            Rc::make_mut(&mut self.merges).retain(|m| !r.holds(&m.range));
        }
    }

    /// Whether any merge is wholly in a rect.
    pub fn has_merges(&self, r: Rect) -> bool {
        self.merges.iter().any(|m| r.holds(&m.range))
    }

    /// One past the last column and row that hold anything, or are merged with ones that could.
    pub fn used(&self) -> (u32, u32) {
        let cols = self.cells.last_key_value().map_or(0, |(p, _)| p.col + 1);
        let rows = self.cells.keys().map(|p| p.row + 1).max().unwrap_or(0);
        (self.merges.iter().map(|m| m.range.max)).fold((cols, rows), |(cols, rows), max| {
            (cols.max(max.col + 1), rows.max(max.row + 1))
        })
    }

    /// Room to keep going past the last thing entered, and for the charts, which would otherwise
    /// be moved to fit.
    fn grow(&mut self) {
        let (cols, rows) = self.used();
        self.cols = self.cols.max(cols + 4).min(MAX_COLS);
        self.rows = self.rows.max(rows + 50).min(MAX_ROWS);
        for c in self.charts.iter() {
            // Rows are taller than this.
            let below = c.row + u32::from(c.height) / 20 + 1;
            self.rows = self.rows.max(below).min(MAX_ROWS);
            let (mut end, mut wide) = (c.col, 0.0);
            while wide < f32::from(c.width) && end < MAX_COLS {
                wide += self.width(end);
                end += 1;
            }
            self.cols = self.cols.max(end);
        }
    }

    /// Sets a cell. Something put in one that is merged into another would be out of sight, so that
    /// takes them apart.
    pub fn put(&mut self, p: Pos, cell: Cell) {
        if p.col >= MAX_COLS || p.row >= MAX_ROWS {
            return;
        }
        if !cell.input.is_empty() && self.is_covered(p) {
            Rc::make_mut(&mut self.merges).retain(|m| !m.range.contains(p));
        }
        let cells = Rc::make_mut(&mut self.cells);
        if cell.is_blank() {
            cells.remove(&p);
        } else {
            cells.insert(p, cell);
        }
        if p.col + 1 >= self.cols || p.row + 1 >= self.rows {
            self.grow();
        }
    }

    /// Enters text as if typed: `$5` and `10%` also set how the cell shows its number.
    pub fn enter(&mut self, p: Pos, input: &str) {
        let mut cell = self.cells.get(&p).cloned().unwrap_or_default();
        let mut input = input.to_string();
        if cell.style.format != Format::Text && !input.starts_with('=') {
            let (value, format) = value::parse_literal(&input);
            if cell.style.format == Format::Percent
                && format == Format::Auto
                && matches!(value, Value::Num(_))
            {
                input.push('%');
            }
            let is_other = matches!(format, Format::Currency(_))
                && matches!(cell.style.format, Format::Currency(_));
            if cell.style.format == Format::Auto
                || (cell.style.format == Format::Checkbox && format != Format::Auto)
                || is_other
                || (format == Format::Date && cell.style.format != Format::Date)
            {
                cell.style.format = format;
            }
        }
        cell.input = input.into();
        self.put(p, cell);
    }

    /// Enters what a person typed or pasted here, where dates may have the day first.
    pub fn enter_typed(&mut self, p: Pos, input: &str, dates: Order) {
        if self.style(p).format != Format::Text
            && let Some(date) = date::settled(input, dates)
        {
            return self.enter(p, &date);
        }
        self.enter(p, input);
    }

    pub fn clear(&mut self, r: Rect) {
        for p in self.filled(r) {
            let cell = Cell {
                input: "".into(),
                style: self.style(p),
            };
            self.put(p, cell);
        }
    }

    /// Positions in a rect that hold a cell.
    pub fn filled(&self, r: Rect) -> Vec<Pos> {
        (r.min.col..=r.max.col)
            .flat_map(|c| {
                self.cells
                    .range(Pos::new(c, r.min.row)..=Pos::new(c, r.max.row))
                    .map(|(p, _)| *p)
            })
            .collect()
    }

    /// Changes the style of every cell in a rect. A rect running to the sheet's edge stops at the
    /// part in use, so colouring a column doesn't create a cell in every row. Empty cells made into
    /// checkboxes aren't checked, except in a kept heading row.
    pub fn restyle(&mut self, r: Rect, f: impl Fn(&mut Style)) {
        for p in self.trim(r).iter() {
            let mut cell = self.cells.get(&p).cloned().unwrap_or_default();
            let before = cell.style.format;
            f(&mut cell.style);
            // `$5` made into euros reads €5 when it is next edited.
            if let Format::Currency(money) = cell.style.format
                && before != cell.style.format
                && !cell.is_formula()
                && let Some(input) = value::exchanged(&cell.input, money)
            {
                cell.input = input.into();
            }
            if cell.style.format == Format::Checkbox
                && before != cell.style.format
                && cell.input.is_empty()
                && !(self.header && p.row == 0)
                && !self.is_covered(p)
            {
                cell.input = "FALSE".into();
            }
            self.put(p, cell);
        }
    }

    /// Whether a cell's checkbox is checked. `None` when it isn't one, or a formula decides.
    pub fn checked(&self, p: Pos) -> Option<bool> {
        let cell = self.cells.get(&p)?;
        if cell.style.format != Format::Checkbox || cell.is_formula() || self.is_covered(p) {
            return None;
        }
        match value::parse_literal(&cell.input).0 {
            Value::Bool(on) => Some(on),
            Value::Empty => Some(false),
            _ => None,
        }
    }

    /// Checks or unchecks the checkboxes in a rect, leaving its other cells alone.
    pub fn check(&mut self, r: Rect, on: bool) {
        for p in self.filled(r) {
            if self.checked(p).is_some() {
                self.enter(p, if on { "TRUE" } else { "FALSE" });
            }
        }
    }

    /// Whole-column and whole-row selections cut to the part in use.
    pub fn trim(&self, r: Rect) -> Rect {
        let (cols, rows) = self.used();
        let mut r = r;
        if r.min.row == 0 && r.max.row + 1 >= self.rows {
            r.max.row = rows.max(1) - 1;
        }
        if r.min.col == 0 && r.max.col + 1 >= self.cols {
            r.max.col = cols.max(1) - 1;
        }
        r
    }

    /// Inserts or deletes whole rows or columns, and every formula follows the cells it named.
    pub fn splice(&mut self, edit: Splice) {
        self.keep_shown(|p| edit.moved_pos(p));
        let old = std::mem::take(Rc::make_mut(&mut self.cells));
        let cells = old
            .into_iter()
            .filter_map(|(p, mut c)| {
                let p = edit.moved_pos(p)?;
                if c.is_formula() {
                    c.input = parse::splice_input(&c.input, edit).into();
                }
                (p.col < MAX_COLS && p.row < MAX_ROWS).then_some((p, c))
            })
            .collect();
        self.cells = Rc::new(cells);
        if edit.cols {
            self.widths = Rc::new(
                self.widths
                    .iter()
                    .filter_map(|(c, w)| Some((edit.moved(*c)?, *w)))
                    .collect(),
            );
        }
        if !self.rules.is_empty() {
            let rules = self.rules.iter().cloned();
            self.rules = Rc::new(rules.filter_map(|r| r.spliced(edit)).collect());
        }
        if !self.filters.is_empty() {
            let filters = self.filters.iter().cloned();
            self.filters = Rc::new(filters.filter_map(|f| f.spliced(edit)).collect());
        }
        if !self.checks.is_empty() {
            let checks = self.checks.iter().cloned();
            self.checks = Rc::new(checks.filter_map(|c| c.spliced(edit)).collect());
        }
        if !self.charts.is_empty() {
            let charts = self.charts.iter().cloned();
            self.charts = Rc::new(charts.filter_map(|c| c.spliced(edit)).collect());
        }
        if !self.merges.is_empty() {
            let merges = self.merges.iter().filter_map(|m| m.spliced(edit));
            self.set_merges(merges.collect());
        }
        if !self.scenarios.is_none() {
            self.set_scenarios(self.scenarios.spliced(edit));
        }
        let resize = |n: u32, min: u32, max: u32| {
            (i64::from(n) + edit.count).clamp(i64::from(min), i64::from(max)) as u32
        };
        if edit.cols {
            self.frozen.cols = edit.kept(self.frozen.cols).min(MAX_COLS);
            self.cols = resize(self.cols, START_COLS, MAX_COLS);
        } else {
            self.frozen.rows = edit.kept(self.frozen.rows).min(MAX_ROWS);
            self.rows = resize(self.rows, START_ROWS, MAX_ROWS);
        }
        self.grow();
    }

    /// Moves what merged cells show out of a top left cell that is about to be deleted, to the
    /// first of them that stays. `moved` says where a cell goes.
    fn keep_shown(&mut self, moved: impl Fn(Pos) -> Option<Pos>) {
        for m in self.merges.clone().iter() {
            let first = m.range.min;
            if moved(first).is_some() {
                continue;
            }
            if let Some(cell) = self.cell(first).cloned()
                && let Some(to) = m.range.iter().find(|p| moved(*p).is_some())
            {
                Rc::make_mut(&mut self.cells).insert(to, cell);
            }
        }
    }

    /// Removes rows, as deleting them one by one would, in one pass.
    pub fn remove_rows(&mut self, gone: &Gone) {
        self.keep_shown(|p| gone.moved(p.row).map(|row| Pos::new(p.col, row)));
        let old = std::mem::take(Rc::make_mut(&mut self.cells));
        let cells = (old.into_iter())
            .filter_map(|(p, mut c)| {
                let p = Pos::new(p.col, gone.moved(p.row)?);
                if c.is_formula() {
                    c.input = parse::rewrite(&c.input, |r| match r.sheet {
                        None => r.with(r.cells.without(gone)),
                        Some(_) => Some(r.clone()),
                    })
                    .into();
                }
                Some((p, c))
            })
            .collect();
        self.cells = Rc::new(cells);
        if !self.rules.is_empty() {
            let rules = self.rules.iter().cloned();
            self.rules = Rc::new(rules.filter_map(|r| r.without(gone)).collect());
        }
        if !self.checks.is_empty() {
            let checks = self.checks.iter().cloned();
            self.checks = Rc::new(checks.filter_map(|c| c.without(gone)).collect());
        }
        if !self.charts.is_empty() {
            let charts = self.charts.iter().cloned();
            self.charts = Rc::new(charts.filter_map(|c| c.without(gone)).collect());
        }
        if !self.merges.is_empty() {
            let merges = self.merges.iter().filter_map(|m| m.without(gone));
            self.set_merges(merges.collect());
        }
        if !self.scenarios.is_none() {
            self.set_scenarios(self.scenarios.without(gone));
        }
        self.frozen.rows = gone.kept(self.frozen.rows);
        self.rows = self.rows.saturating_sub(gone.count()).max(START_ROWS);
        self.grow();
    }

    /// Replaces references in the formulas that name a sheet, by #REF! for `None`.
    pub fn rewrite(&mut self, f: impl Fn(&Link) -> Option<Link>) {
        let changed: Vec<(Pos, Rc<str>)> = (self.cells.iter())
            .filter(|(_, c)| c.is_formula() && c.input.contains('!'))
            .filter_map(|(p, c)| {
                let input = parse::rewrite(&c.input, &f);
                (*input != *c.input).then(|| (*p, input.into()))
            })
            .collect();
        if changed.is_empty() {
            return;
        }
        let cells = Rc::make_mut(&mut self.cells);
        for (p, input) in changed {
            if let Some(cell) = cells.get_mut(&p) {
                cell.input = input;
            }
        }
    }

    /// Whether a cell's formula reads down several rows of this sheet.
    pub fn is_total(&self, p: Pos) -> bool {
        parse::references(self.input(p))
            .iter()
            .any(|(r, _)| r.sheet.is_none() && r.rect().rows() > 1)
    }

    /// Whether a cell totals its column. In a column of running totals the rows beside it have
    /// one too, and none of them does.
    pub fn closes(&self, p: Pos) -> bool {
        let is_total = |row: u32| self.is_total(Pos::new(p.col, row));
        is_total(p.row) && !(p.row > 0 && is_total(p.row - 1)) && !is_total(p.row + 1)
    }

    /// The part of a selection a sort reorders: its filled rows, without the header or a total
    /// that closes them.
    pub fn sort_within(&self, r: Rect) -> Option<Rect> {
        let mut r = self.trim(r);
        if self.header && r.min.row == 0 {
            r.min.row = 1;
        }
        let filled = self.filled(r);
        r.max.row = (filled.iter().filter(|p| !self.input(**p).is_empty()))
            .map(|p| p.row)
            .max()?;
        // In a column of running totals the row above has one too, and those rows do sort.
        let closes = |col: u32| {
            r.max.row > r.min.row
                && self.is_total(Pos::new(col, r.max.row))
                && !self.is_total(Pos::new(col, r.max.row - 1))
        };
        if (r.min.col..=r.max.col).any(closes) {
            r.max.row -= 1;
        }
        (r.max.row > r.min.row).then_some(r)
    }

    /// The rows a sort by `at`'s column would reorder: the run of filled cells around it, leaving
    /// out the header and any total beneath.
    pub fn sort_region(&self, at: Pos) -> Option<Rect> {
        let first = u32::from(self.header);
        let sortable = |row: u32| {
            let p = Pos::new(at.col, row);
            !self.input(p).is_empty() && !self.is_total(p)
        };
        if at.row < first || !sortable(at.row) {
            return None;
        }
        let mut lo = at.row;
        while lo > first && sortable(lo - 1) {
            lo -= 1;
        }
        let mut hi = at.row;
        while sortable(hi + 1) {
            hi += 1;
        }
        let cols = self.used().0;
        (hi > lo).then(|| Rect::new(Pos::new(0, lo), Pos::new(cols - 1, hi)))
    }

    /// Reorders the rows of `region` by one column. Empty cells always sort last. `name` is this
    /// sheet's own.
    pub fn sort(&mut self, name: &str, region: Rect, col: u32, descending: bool, values: &Values) {
        let key = |row: u32| {
            values
                .get(&Pos::new(col, row))
                .map_or(Value::Empty, |c| c.value.clone())
        };
        let mut order: Vec<(u32, Value)> = (region.min.row..=region.max.row)
            .map(|r| (r, key(r)))
            .collect();
        order.sort_by(|(_, a), (_, b)| {
            let empty = |v: &Value| *v == Value::Empty;
            empty(a).cmp(&empty(b)).then_with(|| {
                if descending {
                    b.compare(a)
                } else {
                    a.compare(b)
                }
            })
        });
        let old = self.cells.clone();
        for (i, (from, _)) in order.iter().enumerate() {
            let to = region.min.row + i as u32;
            for col in region.min.col..=region.max.col {
                let mut cell = old.get(&Pos::new(col, *from)).cloned().unwrap_or_default();
                if cell.is_formula() {
                    cell.input =
                        parse::sort_input(&cell.input, i64::from(to) - i64::from(*from), name)
                            .into();
                }
                self.put(Pos::new(col, to), cell);
            }
        }
    }

    /// Extends `src` over `dst` (which contains it) as dragging the fill handle does: formulas
    /// shift, sequences continue, and anything else repeats. Rows out of view are passed over, and
    /// so are cells merged into others.
    pub fn fill(&mut self, src: Rect, dst: Rect, hidden: &Hidden) {
        let vertical = dst.min.col == src.min.col && dst.max.col == src.max.col;
        let rows = |r: Rect| hidden.within((r.min.row, r.max.row + 1)).collect();
        let cols = |r: Rect| (r.min.col..=r.max.col).collect();
        let (lanes, from, to): (Vec<u32>, Vec<u32>, Vec<u32>) = if vertical {
            (cols(src), rows(src), rows(dst))
        } else {
            (rows(src), cols(src), cols(dst))
        };
        let Some(start) = (from.first()).and_then(|first| to.iter().position(|i| i == first))
        else {
            return;
        };
        for lane in lanes {
            let at = |i: u32| {
                if vertical {
                    Pos::new(lane, i)
                } else {
                    Pos::new(i, lane)
                }
            };
            let cells: Vec<Cell> = (from.iter())
                .map(|i| self.cells.get(&at(*i)).cloned().unwrap_or_default())
                .collect();
            let series = Series::detect(&cells);
            for (k, &i) in to.iter().enumerate() {
                if (start..start + from.len()).contains(&k) || self.is_covered(at(i)) {
                    continue;
                }
                let offset = k as i64 - start as i64;
                let source = offset.rem_euclid(from.len() as i64) as usize;
                let mut cell = cells[source].clone();
                if cell.is_formula() {
                    let d = i64::from(i) - i64::from(from[source]);
                    let (dc, dr) = if vertical { (0, d) } else { (d, 0) };
                    cell.input = parse::shift_input(&cell.input, dc, dr).into();
                } else if let Some(s) = &series {
                    cell.input = s.at(offset, cell.style.format).into();
                }
                self.put(at(i), cell);
            }
        }
    }
}

/// A run the fill handle can continue.
enum Series {
    Numbers {
        start: f64,
        step: f64,
    },
    /// `Week 1`, `Week 2`, …
    Numbered {
        prefix: String,
        start: i64,
        step: i64,
    },
    /// Month and weekday names, in the list and at the length typed.
    Names {
        list: &'static [&'static str],
        short: bool,
        start: i64,
        step: i64,
    },
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

impl Series {
    fn detect(cells: &[Cell]) -> Option<Self> {
        if cells
            .iter()
            .any(|c| c.is_formula() || c.style.format == Format::Text)
        {
            return None;
        }
        let literals: Vec<(Value, Format)> = cells
            .iter()
            .map(|c| value::parse_literal(&c.input))
            .collect();
        let nums: Vec<f64> = literals
            .iter()
            .filter_map(|(v, _)| {
                if let Value::Num(n) = v {
                    Some(*n)
                } else {
                    None
                }
            })
            .collect();
        if nums.len() == cells.len() {
            let start = nums[0];
            return match nums.len() {
                // One number repeats; one date counts on.
                1 => (literals[0].1 == Format::Date).then_some(Self::Numbers { start, step: 1.0 }),
                _ => {
                    let step = nums[1] - nums[0];
                    let even = nums
                        .windows(2)
                        .all(|w| (w[1] - w[0] - step).abs() < 1e-9 * step.abs().max(1.0));
                    even.then_some(Self::Numbers { start, step })
                }
            };
        }
        let step_of = |ns: &[i64]| match ns {
            [_] => Some(1),
            [a, b, ..] if ns.windows(2).all(|w| w[1] - w[0] == b - a) => Some(b - a),
            _ => None,
        };
        for list in [&MONTHS[..], &WEEKDAYS[..]] {
            for short in [false, true] {
                let find = |c: &Cell| {
                    let i = list.iter().position(|n| {
                        c.input
                            .eq_ignore_ascii_case(if short { &n[..3] } else { n })
                    })?;
                    Some(i as i64)
                };
                if let Some(ns) = cells.iter().map(find).collect::<Option<Vec<_>>>()
                    && let Some(step) = step_of(&ns)
                {
                    return Some(Self::Names {
                        list,
                        short,
                        start: ns[0],
                        step,
                    });
                }
            }
        }
        let split = |c: &Cell| {
            let digits = c.input.bytes().rev().take_while(u8::is_ascii_digit).count();
            let (prefix, n) = c.input.split_at(c.input.len() - digits);
            (!prefix.is_empty() && (1..=9).contains(&digits))
                .then(|| Some((prefix.to_string(), n.parse().ok()?)))?
        };
        let parts: Vec<(String, i64)> = cells.iter().map(split).collect::<Option<_>>()?;
        let ns: Vec<i64> = parts.iter().map(|p| p.1).collect();
        let prefix = parts[0].0.clone();
        parts.iter().all(|p| p.0 == prefix).then_some(())?;
        Some(Self::Numbered {
            prefix,
            start: ns[0],
            step: step_of(&ns)?,
        })
    }

    fn at(&self, i: i64, format: Format) -> String {
        match self {
            Self::Numbers { start, step } => {
                let n = start + step * i as f64;
                match format {
                    Format::Date => date::display(n).unwrap_or_else(|| value::general(n, 15)),
                    Format::Percent => format!("{}%", value::general(n * 100.0, 12)),
                    _ => value::general(n, 12),
                }
            }
            Self::Numbered {
                prefix,
                start,
                step,
            } => format!("{prefix}{}", (start + step * i).max(0)),
            Self::Names {
                list,
                short,
                start,
                step,
            } => {
                let name = list[(start + step * i).rem_euclid(list.len() as i64) as usize];
                if *short {
                    name[..3].into()
                } else {
                    name.into()
                }
            }
        }
    }
}

/// One sheet's results.
#[derive(Clone, Default)]
pub struct Results(Values);

impl Results {
    pub fn values(&self) -> &Values {
        &self.0
    }

    pub fn value(&self, p: Pos) -> Value {
        self.0.get(&p).map_or(Value::Empty, |c| c.value.clone())
    }

    /// The currency of an amount. Text has none, whatever its cell's format.
    pub fn money(&self, p: Pos) -> Option<Money> {
        let cell = self.0.get(&p)?;
        matches!(cell.value, Value::Num(_))
            .then(|| cell.format.money())
            .flatten()
    }

    /// What a cell shows.
    pub fn display(&self, sheet: &Sheet, p: Pos) -> String {
        self.0.get(&p).map_or_else(String::new, |c| {
            value::display(&c.value, c.format, sheet.style(p).decimals)
        })
    }

    /// What the rows in view of a rect come to.
    pub fn summary(&self, r: Rect, hidden: &Hidden) -> Summary {
        let mut s = Summary::default();
        let mut formats = Vec::new();
        for c in r.min.col..=r.max.col {
            for (p, v) in self
                .0
                .range(Pos::new(c, r.min.row)..=Pos::new(c, r.max.row))
            {
                if hidden.has(p.row) {
                    continue;
                }
                match v.value {
                    Value::Num(n) => {
                        s.sum += n;
                        s.numbers += 1;
                        if formats.last() != Some(&v.format) {
                            formats.push(v.format);
                        }
                    }
                    Value::Empty => continue,
                    _ => {}
                }
                s.filled += 1;
            }
        }
        s.format = Format::shared(formats);
        s
    }
}

/// Computes a workbook's values, keeping parsed formulas between runs.
#[derive(Default)]
pub struct Calc {
    sheets: Vec<Results>,
    /// What a sheet added since the last run has.
    none: Results,
    parsed: HashMap<Rc<str>, Rc<Formula>>,
    seed: StdCell<u64>,
}

struct Formula {
    expr: Expr,
    /// The cells it reads, on its own sheet or one named in lower case.
    reads: Vec<(Option<String>, Rect)>,
}

impl Formula {
    fn new(input: &str) -> Self {
        let expr = parse::parse(&input[1..]).unwrap_or_else(Expr::Err);
        let mut reads = Vec::new();
        expr.each_ref(&mut |r| {
            reads.push((r.sheet.as_ref().map(|s| s.to_lowercase()), r.rect()));
        });
        Self { expr, reads }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Open,
    Done,
}

impl Calc {
    /// The results of the `k`th sheet given to the last run.
    pub fn on(&self, k: usize) -> &Results {
        self.sheets.get(k).unwrap_or(&self.none)
    }

    /// Recomputes every sheet of a workbook, each given with its name. `now` is the local date
    /// and time as a serial.
    ///
    /// Formulas run after the ones they read, off an explicit stack: a column of ten thousand
    /// running totals is ten thousand deep, more than a browser's call stack holds.
    pub fn run(&mut self, sheets: &[(&str, &Sheet)], now: f64) {
        self.seed.set(
            self.seed
                .get()
                .wrapping_add(now.to_bits())
                .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                | 1,
        );
        let mut formulas: Vec<BTreeMap<Pos, Rc<Formula>>> = Vec::with_capacity(sheets.len());
        let mut parsed = HashMap::with_capacity(self.parsed.len());
        self.sheets.clear();
        for (_, sheet) in sheets {
            let mut values = Values::new();
            let mut own = BTreeMap::new();
            for (p, cell) in sheet.cells() {
                if cell.is_formula() {
                    let f = parsed.entry(cell.input.clone()).or_insert_with(|| {
                        self.parsed
                            .get(&cell.input)
                            .cloned()
                            .unwrap_or_else(|| Rc::new(Formula::new(&cell.input)))
                    });
                    own.insert(*p, f.clone());
                } else if !cell.input.is_empty() {
                    let (value, typed) = if cell.style.format == Format::Text {
                        (Value::text(cell.input.clone()), Format::Auto)
                    } else {
                        value::parse_literal(&cell.input)
                    };
                    // Tables from before other currencies have `€5` as text with no format.
                    let format = match (cell.style.format, typed) {
                        (Format::Auto, Format::Currency(m)) if m != Money::DOLLAR => typed,
                        (chosen, _) => chosen,
                    };
                    values.insert(*p, Computed { value, format });
                }
            }
            self.sheets.push(Results(values));
            formulas.push(own);
        }
        self.parsed = parsed;

        let used: Vec<(u32, u32)> = sheets.iter().map(|(_, s)| s.used()).collect();
        let names: HashMap<String, usize> = (sheets.iter().enumerate())
            .map(|(k, (name, _))| (name.to_lowercase(), k))
            .collect();
        let count = formulas.iter().map(BTreeMap::len).sum();
        let mut marks: HashMap<(usize, Pos), Mark> = HashMap::with_capacity(count);
        let mut stack: Vec<(usize, Pos)> = Vec::new();
        let roots =
            (formulas.iter().enumerate()).flat_map(|(k, own)| own.keys().map(move |p| (k, *p)));
        for root in roots {
            stack.push(root);
            while let Some(&(k, p)) = stack.last() {
                match marks.get(&(k, p)) {
                    Some(Mark::Done) => {
                        stack.pop();
                        continue;
                    }
                    Some(Mark::Open) => {}
                    None => {
                        marks.insert((k, p), Mark::Open);
                        let depth = stack.len();
                        let mut circular = false;
                        for (sheet, r) in &formulas[k][&p].reads {
                            // One that isn't there has nothing to wait for.
                            let Some(from) =
                                (sheet.as_ref()).map_or(Some(k), |name| names.get(name).copied())
                            else {
                                continue;
                            };
                            for q in reads_in(&formulas[from], *r, used[from]) {
                                match marks.get(&(from, q)) {
                                    Some(Mark::Open) => circular = true,
                                    Some(Mark::Done) => {}
                                    None => stack.push((from, q)),
                                }
                            }
                        }
                        if circular {
                            stack.truncate(depth);
                            let value = Value::Err(ErrorKind::Circular);
                            self.finish(k, p, value, Format::Auto, sheets[k].1);
                            marks.insert((k, p), Mark::Done);
                            stack.pop();
                            continue;
                        }
                        if stack.len() > depth {
                            continue;
                        }
                    }
                }
                let env = Env {
                    sheets: &self.sheets,
                    names: &names,
                    used: &used,
                    sheet: k,
                    at: p,
                    now,
                    seed: &self.seed,
                };
                let expr = &formulas[k][&p].expr;
                let value = match env.eval(expr) {
                    Value::Empty => Value::Num(0.0),
                    v => v,
                };
                let format = env.format_of(expr);
                self.finish(k, p, value, format, sheets[k].1);
                marks.insert((k, p), Mark::Done);
                stack.pop();
            }
        }
    }

    fn finish(&mut self, k: usize, p: Pos, value: Value, inferred: Format, sheet: &Sheet) {
        let chosen = sheet.style(p).format;
        let format = if chosen == Format::Auto {
            inferred
        } else {
            chosen
        };
        self.sheets[k].0.insert(p, Computed { value, format });
    }
}

/// The formulas inside a rect.
fn reads_in(
    formulas: &BTreeMap<Pos, Rc<Formula>>,
    r: Rect,
    used: (u32, u32),
) -> impl Iterator<Item = Pos> {
    let last = r.max.col.min(used.0.max(1) - 1);
    (r.min.col..=last).flat_map(move |c| {
        formulas
            .range(Pos::new(c, r.min.row)..=Pos::new(c, r.max.row))
            .map(|(p, _)| *p)
    })
}

/// Totals of a selection.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub sum: f64,
    pub numbers: usize,
    pub filled: usize,
    pub format: Format,
}
