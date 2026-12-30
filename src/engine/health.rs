//! Likely mistakes in a table: numbers and dates kept as text, formulas unlike the ones around
//! them, and totals that stop short. It would rather miss one than raise a false alarm.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::date::{self, Order};
use super::import;
use super::parse::{self, Expr, Tok};
use super::refs::{Axis, Link, MAX_ROWS, Pos, Rect};
use super::sheet::{Calc, Results, Sheet};
use super::value::{self, Format, Value};

/// How many formulas have to be alike before one that isn't stands out.
const ALIKE: usize = 3;

/// Functions that total a column, and pass over text in it.
const TOTALS: [&str; 8] = [
    "SUM", "AVERAGE", "COUNT", "COUNTA", "MIN", "MAX", "MEDIAN", "PRODUCT",
];

/// In the order they are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    ShortTotal,
    OddFormula,
    TextNumber,
    TextDate,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// Which of the table's sheets it is on.
    pub sheet: usize,
    pub kind: Kind,
    pub said: String,
    /// One of its cells as it is, and as it would be.
    pub before: String,
    pub after: String,
    /// What its cells would hold instead. Never empty.
    fixes: Vec<(Pos, String)>,
}

impl Finding {
    /// The cell to look at.
    pub fn at(&self) -> Pos {
        self.fixes[0].0
    }

    pub fn fix(&self, sheet: &mut Sheet) {
        for (p, input) in &self.fixes {
            let mut cell = sheet.cell(*p).cloned().unwrap_or_default();
            if input.starts_with('=') {
                cell.input = input.as_str().into();
                sheet.put(*p, cell);
                continue;
            }
            if cell.style.format == Format::Text {
                cell.style.format = Format::Auto;
                sheet.put(*p, cell);
            }
            sheet.enter(*p, input);
        }
    }
}

/// Looks through every sheet of a table. `dates` is how to read a date that fits both ways.
pub fn check(sheets: &[(&str, &Sheet)], calc: &Calc, dates: Order) -> Vec<Finding> {
    let looks: Vec<Look> = (sheets.iter().enumerate())
        .map(|(k, (_, sheet))| Look::new(k, sheet, calc.on(k)))
        .collect();
    let totals: Vec<Total> = looks.iter().flat_map(|look| look.totals(sheets)).collect();
    let mut found = short_totals(&looks, &totals);
    for look in &looks {
        look.odd_formulas(&mut found);
        look.texts(&totals, dates, &mut found);
    }
    found.sort_by_key(|f| (f.kind, f.sheet, f.at().row, f.at().col));
    found
}

/// A range that a formula totals, on the sheet `on`.
struct Total {
    /// The sheet and cell of the formula.
    by: (usize, Pos),
    on: usize,
    link: Link,
}

struct Look<'a> {
    k: usize,
    sheet: &'a Sheet,
    results: &'a Results,
    /// What each formula says, with its cells as steps from its own.
    patterns: HashMap<Pos, String>,
}

impl<'a> Look<'a> {
    fn new(k: usize, sheet: &'a Sheet, results: &'a Results) -> Self {
        let patterns = (sheet.cells().iter())
            .filter_map(|(p, c)| Some((*p, pattern(&c.input, *p)?)))
            .collect();
        Self {
            k,
            sheet,
            results,
            patterns,
        }
    }

    fn totals(&self, sheets: &[(&str, &Sheet)]) -> Vec<Total> {
        let mut all = Vec::new();
        for p in self.patterns.keys() {
            let Ok(formula) = parse::parse(&self.sheet.input(*p)[1..]) else {
                continue;
            };
            each_total(&formula, &mut |link| {
                let on = match &link.sheet {
                    None => Some(self.k),
                    Some(_) => sheets.iter().position(|(name, _)| link.names(name)),
                };
                all.extend(on.map(|on| Total {
                    by: (self.k, *p),
                    on,
                    link: link.clone(),
                }));
            });
        }
        all
    }

    fn is_number(&self, p: Pos) -> bool {
        matches!(self.results.values().get(&p), Some(c) if matches!(c.value, Value::Num(_)))
    }

    fn is_formula(&self, p: Pos) -> bool {
        self.sheet.cell(p).is_some_and(|c| c.is_formula())
    }

    /// Whether the rows from `row` on carry on the numbers that end in the row above it.
    fn carries_on(&self, col: u32, row: u32) -> bool {
        let (last, next) = (Pos::new(col, row - 1), Pos::new(col, row));
        let kind = |p: Pos| {
            self.results.values().get(&p).map(|c| match c.format {
                Format::Percent => 1,
                Format::Date => 2,
                _ => 0,
            })
        };
        self.is_number(last)
            && self.is_number(next)
            && kind(last) == kind(next)
            // A formula of another kind may well read the total, as tax does.
            && self.patterns.get(&last) == self.patterns.get(&next)
            && !self.sheet.is_total(next)
    }

    /// Goes through the runs of formulas and typed numbers down each column and across each row.
    fn odd_formulas(&self, found: &mut Vec<Finding>) {
        let mut seen = HashSet::new();
        for down in [true, false] {
            let mut lines: BTreeMap<u32, Vec<Pos>> = BTreeMap::new();
            for p in self.sheet.cells().keys() {
                if self.patterns.contains_key(p) || (self.is_number(*p) && !self.is_formula(*p)) {
                    let line = if down { p.col } else { p.row };
                    lines.entry(line).or_default().push(*p);
                }
            }
            for mut line in lines.into_values() {
                let along = |p: &Pos| if down { p.row } else { p.col };
                line.sort_unstable_by_key(along);
                for run in line.chunk_by(|a, b| along(a) + 1 == along(b)) {
                    for finding in self.odd_in(run, down) {
                        if seen.insert(finding.at()) {
                            found.push(finding);
                        }
                    }
                }
            }
        }
    }

    /// The cells of a run that lie among formulas that are alike, and aren't like them.
    fn odd_in(&self, run: &[Pos], down: bool) -> Vec<Finding> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for p in run {
            if let Some(pattern) = self.patterns.get(p) {
                *counts.entry(pattern).or_default() += 1;
            }
        }
        let Some((usual, _)) = (counts.into_iter()).find(|(_, n)| *n >= ALIKE && n * 2 > run.len())
        else {
            return Vec::new();
        };
        let is_usual = |p: &Pos| self.patterns.get(p).is_some_and(|s| s == usual);
        let (Some(first), Some(last)) = (
            run.iter().position(is_usual),
            run.iter().rposition(is_usual),
        ) else {
            return Vec::new();
        };
        // The first and last of a run often differ for a reason: an opening balance, a total.
        let mut like = run[first];
        let mut odd = Vec::new();
        for p in &run[first..=last] {
            if is_usual(p) {
                like = *p;
            } else if !self.has_reason(*p, like, down) {
                odd.extend(self.odd(*p, like, usual));
            }
        }
        odd
    }

    /// Whether a cell differs from `like`, in its run, for a reason that shows.
    fn has_reason(&self, p: Pos, like: Pos, down: bool) -> bool {
        let beside = |f: &dyn Fn(Pos) -> bool| {
            let (dcol, drow) = if down { (1, 0) } else { (0, 1) };
            let next = Pos::new(p.col + dcol, p.row + drow);
            let before = (p.col.checked_sub(dcol)).zip(p.row.checked_sub(drow));
            f(next) || before.is_some_and(|(col, row)| f(Pos::new(col, row)))
        };
        let Some(own) = self.patterns.get(&p) else {
            // A column of typed numbers crosses rows of formulas. The other way round, numbers
            // beside it say nothing.
            return !down && beside(&|q| self.is_number(q) && !self.is_formula(q));
        };
        // A subtotal among the rows it adds up.
        let sums = |p: Pos| {
            parse::references(self.sheet.input(p)).iter().any(|(r, _)| {
                let r = r.rect();
                if down { r.rows() > 1 } else { r.cols() > 1 }
            })
        };
        (sums(p) && !sums(like)) || beside(&|q| self.patterns.get(&q) == Some(own))
    }

    fn odd(&self, p: Pos, like: Pos, usual: &str) -> Option<Finding> {
        let by = (
            i64::from(p.col) - i64::from(like.col),
            i64::from(p.row) - i64::from(like.row),
        );
        let fixed = parse::shift_input(self.sheet.input(like), by.0, by.1);
        // One that would read past the sheet's edge can't be written there.
        if pattern(&fixed, p).as_deref() != Some(usual) {
            return None;
        }
        let said = if self.is_formula(p) {
            "Formula unlike the ones around it"
        } else {
            "Number among formulas"
        };
        Some(Finding {
            sheet: self.k,
            kind: Kind::OddFormula,
            said: said.into(),
            before: self.sheet.input(p).into(),
            after: fixed.clone(),
            fixes: vec![(p, fixed)],
        })
    }

    /// Numbers and dates kept as text, a finding for each column that has some.
    fn texts(&self, totals: &[Total], dates: Order, found: &mut Vec<Finding>) {
        let heading = self.heading();
        let mut cols: BTreeMap<u32, Column> = BTreeMap::new();
        for (p, computed) in self.results.values() {
            if heading == Some(p.row) {
                continue;
            }
            let col = cols.entry(p.col).or_default();
            match &computed.value {
                Value::Empty => continue,
                Value::Num(_) if computed.format == Format::Date => col.dates += 1,
                Value::Num(_) => col.numbers += 1,
                Value::Text(s) if !self.is_formula(*p) && !s.trim().is_empty() => {
                    col.texts.push((*p, s.trim()));
                }
                _ => {}
            }
            col.filled += 1;
        }
        let mut summed: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        for r in totals
            .iter()
            .filter(|t| t.on == self.k)
            .map(|t| t.link.rect())
        {
            for (col, _) in cols.range(r.min.col..=r.max.col) {
                summed.entry(*col).or_default().push((r.min.row, r.max.row));
            }
        }
        for (col, column) in &cols {
            let summed = joined(summed.remove(col).unwrap_or_default());
            found.extend(self.text_numbers(column, &summed));
            found.extend(self.text_dates(column, dates));
        }
    }

    /// The row of headings, where `2025` may well be text: the kept one, or a first row in use
    /// that is all text.
    fn heading(&self) -> Option<u32> {
        if self.sheet.header {
            return Some(0);
        }
        let values = || self.results.values().iter();
        let first = (values().filter(|(_, c)| c.value != Value::Empty)).map(|(p, _)| p.row);
        let first = first.min()?;
        let is_text = values()
            .filter(|(p, _)| p.row == first)
            .all(|(_, c)| matches!(c.value, Value::Text(_) | Value::Empty));
        is_text.then_some(first)
    }

    fn text_numbers(&self, column: &Column, summed: &[(u32, u32)]) -> Option<Finding> {
        let is_number = |s: &str| {
            let (value, format) = value::parse_literal(s);
            matches!(value, Value::Num(_)) && format != Format::Date && !import::is_code(s)
        };
        let mut texts = column.texts.clone();
        texts.retain(|(_, s)| is_number(s));
        // In a column that isn't of numbers, they matter only where a total passes over them.
        if column.numbers <= texts.len() {
            texts.retain(|(p, _)| {
                let after = summed.partition_point(|(from, _)| *from <= p.row);
                after > 0 && p.row <= summed[after - 1].1
            });
        }
        let (_, first) = *texts.first()?;
        Some(Finding {
            sheet: self.k,
            kind: Kind::TextNumber,
            said: counted(texts.len(), "number", "kept as text"),
            before: format!("“{first}”"),
            after: first.into(),
            fixes: (texts.iter()).map(|(p, s)| (*p, s.to_string())).collect(),
        })
    }

    fn text_dates(&self, column: &Column, dates: Order) -> Option<Finding> {
        let read = |s: &str| {
            let (day, month) = (date::ordered(s, Order::Day), date::ordered(s, Order::Month));
            (day.is_some() || month.is_some()).then_some((day, month))
        };
        let texts: Vec<_> = (column.texts.iter())
            .filter_map(|(p, s)| Some((*p, *s, read(s)?)))
            .collect();
        let styles: HashSet<_> = texts.iter().map(|(_, s, _)| style(s)).collect();
        let is_mixed = column.dates > 0 || styles.len() > 1;
        if !is_mixed || (column.dates + texts.len()) * 2 <= column.filled {
            return None;
        }
        // Dates that fit only one way tell how to read the ones that fit both.
        let only = |f: &dyn Fn(&Reading) -> bool| texts.iter().filter(|(_, _, r)| f(r)).count();
        let day = only(&|(_, month)| month.is_none());
        let month = only(&|(day, _)| day.is_none());
        let order = match day.cmp(&month) {
            std::cmp::Ordering::Greater => Order::Day,
            std::cmp::Ordering::Less => Order::Month,
            std::cmp::Ordering::Equal => dates,
        };
        let fixed = |(day, month): &Reading| match order {
            Order::Day => day.clone().or(month.clone()),
            Order::Month => month.clone().or(day.clone()),
        };
        // One that fits both is the one to look at.
        let shown = (texts
            .iter()
            .find(|(_, _, (day, month))| day.is_some() && month.is_some() && day != month))
        .or(texts.first())?;
        let iso = fixed(&shown.2)?;
        Some(Finding {
            sheet: self.k,
            kind: Kind::TextDate,
            said: counted(texts.len(), "date", "kept as text"),
            before: format!("“{}”", shown.1),
            after: date::parse(&iso).and_then(date::display).unwrap_or(iso),
            fixes: (texts.iter())
                .filter_map(|(p, _, reading)| Some((*p, fixed(reading)?)))
                .collect(),
        })
    }
}

/// A date with the day first and with the month first, where it is one.
type Reading = (Option<String>, Option<String>);

#[derive(Default)]
struct Column<'a> {
    filled: usize,
    numbers: usize,
    dates: usize,
    /// Typed or pasted, without spaces around them.
    texts: Vec<(Pos, &'a str)>,
}

/// Totals that end just before more of the same numbers.
fn short_totals(looks: &[Look], totals: &[Total]) -> Vec<Finding> {
    let mut ranges: HashMap<(usize, u32), HashSet<(u32, u32)>> = HashMap::new();
    for t in totals {
        let r = t.link.rect();
        if r.cols() == 1 {
            let rows = (r.min.row, r.max.row);
            ranges.entry((t.on, r.min.col)).or_default().insert(rows);
        }
    }
    // The row that the numbers after a range go on to. Many formulas can total the same one.
    let mut ends: HashMap<(usize, u32, u32, u32), Option<u32>> = HashMap::new();
    let mut end_after = |k: usize, r: Rect| {
        let (on, col, next) = (&looks[k], r.max.col, r.max.row + 1);
        *ends
            .entry((k, col, r.min.row, r.max.row))
            .or_insert_with(|| {
                // Another total may start further down, as with halves of a year.
                let is_split = || {
                    (ranges.get(&(k, col)).into_iter().flatten())
                        .any(|(min, max)| *min > r.min.row && (*min..=*max).contains(&next))
                };
                let rows = (next..MAX_ROWS).take_while(|row| on.carries_on(col, *row));
                rows.last().filter(|_| !is_split())
            })
    };
    let mut found = Vec::new();
    for t in totals {
        let r = t.link.rect();
        let from = &looks[t.by.0];
        if r.cols() > 1 || r.rows() == 1 || is_moving(from, t) {
            continue;
        }
        let Some(mut last) = end_after(t.on, r) else {
            continue;
        };
        let next = Pos::new(r.max.col, r.max.row + 1);
        // A total can't take itself in.
        let by = t.by.1;
        if t.by.0 == t.on && by.col == next.col && (next.row..=last).contains(&by.row) {
            if by.row == next.row {
                continue;
            }
            last = by.row - 1;
        }
        let input = from.sheet.input(by);
        // The formula may add the next cell by itself.
        let reads_next = (parse::references(input).iter())
            .any(|(link, _)| link.sheet == t.link.sheet && link.rect().contains(next));
        if reads_next {
            continue;
        }
        let fixed = parse::rewrite(input, |link| {
            let mut link = link.clone();
            if link == t.link {
                let end = link.cells.end.as_mut();
                let corner = match end {
                    Some(end) if end.row.is_some_and(|a| a.at == r.max.row) => end,
                    _ => &mut link.cells.start,
                };
                corner.row = corner.row.map(|a| Axis { at: last, ..a });
            }
            Some(link)
        });
        let rows = if last == next.row {
            format!("row {}", last + 1)
        } else {
            format!("rows {} to {}", next.row + 1, last + 1)
        };
        found.push(Finding {
            sheet: t.by.0,
            kind: Kind::ShortTotal,
            said: format!("Total leaves out {rows}"),
            before: input.into(),
            after: fixed.clone(),
            fixes: vec![(t.by.1, fixed)],
        });
    }
    // A formula with two short ranges is one finding for each, and the first is fixed first.
    let mut seen = HashSet::new();
    found.retain(|f| seen.insert((f.sheet, f.at())));
    found
}

/// Whether a total is one of several that move down with their rows: running totals, averages of
/// the last few.
fn is_moving(from: &Look, t: &Total) -> bool {
    let p = t.by.1;
    let own = from.patterns.get(&p);
    let ends = [Some(t.link.cells.start), t.link.cells.end];
    let moves = (ends.iter().flatten()).any(|c| c.row.is_some_and(|a| !a.abs));
    let above = p.row.checked_sub(1).map(|row| Pos::new(p.col, row));
    moves
        && [above, Some(Pos::new(p.col, p.row + 1))]
            .iter()
            .flatten()
            .any(|q| from.patterns.get(q) == own)
}

/// The ranges that functions in `TOTALS` are given.
fn each_total(e: &Expr, f: &mut impl FnMut(&Link)) {
    match e {
        Expr::Neg(a) | Expr::Plus(a) | Expr::Percent(a) => each_total(a, f),
        Expr::Binary(_, a, b) => {
            each_total(a, f);
            each_total(b, f);
        }
        Expr::Call(name, args) => {
            let is_total = TOTALS.contains(&name.as_str());
            for a in args {
                match a {
                    Expr::Ref(link) if is_total => f(link),
                    _ => each_total(a, f),
                }
            }
        }
        _ => {}
    }
}

/// A formula with its cells as steps from `p`, so that copies of it are the same. `None` for what
/// isn't one, or can't be read.
pub fn pattern(input: &str, p: Pos) -> Option<String> {
    let (tokens, true) = parse::tokenize(input.strip_prefix('=')?) else {
        return None;
    };
    let step = |a: Option<Axis>, own: u32| match a {
        None => "all".into(),
        Some(a) if a.abs => format!("${}", a.at),
        Some(a) => (i64::from(a.at) - i64::from(own)).to_string(),
    };
    let word = |tok: &Tok| match tok {
        Tok::Ref(link) => {
            let ends = [Some(link.cells.start), link.cells.end];
            let ends = (ends.iter().flatten())
                .map(|c| format!("{},{}", step(c.col, p.col), step(c.row, p.row)));
            let sheet = link.sheet.as_deref().unwrap_or("").to_lowercase();
            format!("{sheet}!{}", ends.collect::<Vec<_>>().join(":"))
        }
        Tok::Name(name) => name.to_uppercase(),
        tok => format!("{tok:?}"),
    };
    Some(
        tokens
            .iter()
            .map(|t| word(&t.tok))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Overlapping rows as one, in order.
fn joined(mut rows: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    rows.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (from, to) in rows {
        match out.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    out
}

/// What tells `21.12.2026`, `12/21/2026`, `2026-12-21` and `Dec 21, 2026` apart.
fn style(date: &str) -> (char, bool) {
    let sep = date.chars().find(|c| !c.is_ascii_digit()).unwrap_or(' ');
    let is_word = sep.is_alphabetic();
    (if is_word { 'a' } else { sep }, date.find(sep) == Some(4))
}

fn counted(n: usize, what: &str, how: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{} {what}{s} {how}", value::grouped(n as f64, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(rows: &[&[&str]]) -> Sheet {
        let mut s = Sheet::default();
        for (r, row) in rows.iter().enumerate() {
            for (c, input) in row.iter().enumerate() {
                s.enter(Pos::new(c as u32, r as u32), input);
            }
        }
        s
    }

    fn look(sheets: &[(&str, &Sheet)]) -> Vec<Finding> {
        let mut calc = Calc::default();
        calc.run(sheets, 46_000.0);
        check(sheets, &calc, Order::Month)
    }

    /// The kind, cell and new text of each finding on one sheet.
    fn found(s: &Sheet) -> Vec<(Kind, String, String)> {
        let found = look(&[("", s)]).into_iter();
        found
            .map(|f| (f.kind, f.at().to_string(), f.after))
            .collect()
    }

    fn one(kind: Kind, at: &str, after: &str) -> Vec<(Kind, String, String)> {
        vec![(kind, at.into(), after.into())]
    }

    #[test]
    fn numbers_kept_as_text_are_found_and_codes_are_not() {
        let mut s = sheet(&[
            &["Item", "Cost", "Code", "Phone"],
            &["Tea", "3", "'00123", "'+8801712345678"],
            &["Milk", "'1,200", "7", "8"],
            &["Eggs", "4", "8", "9"],
            &["Room 5", "5", "9", "10"],
        ]);
        assert_eq!(found(&s), one(Kind::TextNumber, "B3", "1,200"));
        look(&[("", &s)])[0].fix(&mut s);
        assert_eq!(s.input(Pos::new(1, 2)), "1,200");
        assert_eq!(found(&s), []);
        // All of a column can be text, which only matters once something adds it up.
        let mut s = sheet(&[&["Cost"], &["'3"], &["'4"], &["'5"]]);
        assert_eq!(found(&s), []);
        s.enter(Pos::new(2, 0), "=SUM(A2:A4)");
        assert_eq!(found(&s), one(Kind::TextNumber, "A2", "3"));
    }

    #[test]
    fn a_cell_set_to_text_becomes_a_number_when_fixed() {
        let mut s = sheet(&[&["Cost"], &["3"], &["4"], &[""]]);
        let p = Pos::new(0, 3);
        s.restyle(crate::engine::Rect::cell(p), |st| st.format = Format::Text);
        s.enter(p, "5");
        look(&[("", &s)])[0].fix(&mut s);
        assert_eq!(found(&s), []);
        assert_eq!(s.style(p).format, Format::Auto);
    }

    #[test]
    fn formulas_unlike_their_neighbours_are_found() {
        let s = sheet(&[
            &["Qty", "Price", "Cost"],
            &["1", "2", "=A2*B2"],
            &["1", "2", "= a3 * b3"],
            &["1", "2", "=A4*B3"],
            &["1", "2", "9"],
            &["1", "2", "=A6*B6"],
            &["1", "2", "=A7*B7"],
            &["", "", "=SUM(C2:C7)"],
        ]);
        let odd = |at: &str, after: &str| (Kind::OddFormula, at.to_string(), after.to_string());
        assert_eq!(found(&s), [odd("C4", "= A4 * B4"), odd("C5", "= A5 * B5")]);
    }

    #[test]
    fn formulas_that_differ_for_a_reason_are_left_alone() {
        // An opening balance, a subtotal, and a total across at the end.
        let s = sheet(&[
            &["5", "=A1"],
            &["6", "=B1+A2"],
            &["7", "=B2+A3"],
            &["8", "=B3+A4"],
            &["", "=MAX(B1:B4)"],
        ]);
        assert_eq!(found(&s), []);
        let s = sheet(&[
            &["1", "=A1*2"],
            &["1", "=A2*2"],
            &["9", "=SUM(B1:B2)"],
            &["1", "=A4*2"],
            &["1", "=A5*2"],
        ]);
        assert_eq!(found(&s), []);
    }

    #[test]
    fn totals_that_stop_short_are_found_on_any_sheet() {
        let data = sheet(&[&["Cost"], &["1"], &["2"], &["3"], &["4"], &["=SUM(A2:A3)"]]);
        let sums = sheet(&[&["=ROUND(AVERAGE(Data!$A$2:$A$4),2)"]]);
        let all = look(&[("Data", &data), ("Sums", &sums)]);
        let all: Vec<_> = (all.iter())
            .map(|f| (f.sheet, f.said.as_str(), f.after.as_str()))
            .collect();
        assert_eq!(
            all,
            [
                (0, "Total leaves out rows 4 to 5", "=SUM(A2:A5)"),
                (
                    1,
                    "Total leaves out row 5",
                    "=ROUND(AVERAGE(Data!$A$2:$A$5),2)"
                ),
            ]
        );
    }

    #[test]
    fn totals_that_stop_early_on_purpose_are_left_alone() {
        for sums in [
            // Halves, running totals, averages of the last few, and one that adds the rest itself.
            ["=SUM(A1:A3)", "=SUM(A4:A6)", "", "", "", ""],
            [
                "=SUM(A$1:A1)",
                "=SUM(A$1:A2)",
                "=SUM(A$1:A3)",
                "=SUM(A$1:A4)",
                "",
                "",
            ],
            [
                "",
                "",
                "=AVERAGE(A1:A3)",
                "=AVERAGE(A2:A4)",
                "=AVERAGE(A3:A5)",
                "",
            ],
            ["=SUM(A1:A5)+A6", "", "", "", "", ""],
        ] {
            let rows: Vec<Vec<&str>> = (sums.iter()).map(|s| vec!["1", "", *s]).collect();
            let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
            assert_eq!(found(&sheet(&rows)), [], "{sums:?}");
        }
        // Tax on the total comes right after what it adds up.
        let s = sheet(&[
            &["1", "=A1*2", "=SUM(B1:B3)"],
            &["1", "=A2*2"],
            &["1", "=A3*2"],
            &["", "=C1*0.1"],
        ]);
        assert_eq!(found(&s), []);
    }

    #[test]
    fn dates_kept_as_text_are_read_the_way_the_others_are() {
        let mut s = sheet(&[
            &["Paid"],
            &["2026-12-21"],
            &["Jan 3, 2027"],
            &["'21.12.2026"],
            &["'05.04.2026"],
        ]);
        assert_eq!(found(&s), one(Kind::TextDate, "A4", "Apr 5, 2026"));
        look(&[("", &s)])[0].fix(&mut s);
        let input = |r| s.input(Pos::new(0, r));
        assert_eq!((input(3), input(4)), ("2026-12-21", "2026-04-05"));
        assert_eq!(found(&s), []);
        // One way of writing them all is no mix.
        let s = sheet(&[&["Paid"], &["'21.12.2026"], &["'05.04.2026"]]);
        assert_eq!(found(&s), []);
    }
}
