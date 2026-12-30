//! Why a number differs from what it was in an earlier version of its table: which changes moved
//! it, and by how much.
//!
//! The changes are made one after another to the earlier version. What each does to the number is
//! its share, so the shares always add up to the whole difference. Changes that multiply each
//! other did some of it together, and that goes to the later one.

use std::cell::Cell as StdCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::align::{Keys, Lines};
use super::health::pattern;
use super::parse;
use super::refs::{Axis, Corner, Link, MAX_COLS, MAX_ROWS, Pos, Rect, Reference, same_name};
use super::sheet::{Calc, Cell, Sheet};
use super::value::{self, Format, Value};

/// How many cells may be worked out for one answer. Past it, changes are taken several at a time.
const WORK: usize = 4_000_000;
/// The most steps the changes are taken in.
const STEPS: usize = 2_000;

/// A sheet with its id, which stays when its name changes, and its name.
pub type Named<'a> = (u64, &'a str, &'a Sheet);

/// One version of a table.
pub struct Version<'a> {
    sheets: Vec<Named<'a>>,
    calc: Calc,
}

impl<'a> Version<'a> {
    /// `now` has to be the same for both versions, or TODAY() differs.
    pub fn new(sheets: Vec<Named<'a>>, now: f64) -> Self {
        let mut calc = Calc::default();
        let book: Vec<_> = sheets.iter().map(|(_, name, s)| (*name, *s)).collect();
        calc.run(&book, now);
        Self { sheets, calc }
    }

    fn shown(&self, sheet: usize, p: Pos) -> String {
        self.calc.on(sheet).display(self.sheets[sheet].2, p)
    }

    /// The first text in a cell's row, which mostly names the row.
    fn label(&self, sheet: usize, p: Pos) -> Option<String> {
        let row = Rect::new(Pos::new(0, p.row), Pos::new(MAX_COLS - 1, p.row));
        let mut cells = self.sheets[sheet].2.filled(row).into_iter();
        cells.find_map(|q| match self.calc.on(sheet).value(q) {
            Value::Text(s) if q != p && !s.trim().is_empty() => Some(s.trim().into()),
            _ => None,
        })
    }
}

#[derive(Debug)]
pub struct Account {
    /// The number then and now, and the difference, as its cell shows numbers.
    pub before: String,
    pub after: String,
    pub by: String,
    /// The ones that did the most first.
    pub shares: Vec<Share>,
    /// How many other changes it reads that didn't move it.
    pub idle: usize,
    look: Look,
}

#[derive(Debug)]
pub struct Share {
    /// Where the change was, and what.
    pub place: String,
    pub change: String,
    /// What it did to the number. Rounded so that all of them add up to the difference shown.
    pub by: f64,
    /// The sheet's id and the cell to look at, unless it is gone.
    pub at: Option<(u64, Pos)>,
}

impl Account {
    pub fn is_same(&self) -> bool {
        self.before == self.after
    }

    /// A share or several, with its sign.
    pub fn signed(&self, by: f64) -> String {
        self.look.signed(by)
    }
}

/// How the cell shows numbers.
#[derive(Clone, Copy, Debug)]
struct Look {
    format: Format,
    decimals: Option<u8>,
    places: i32,
}

impl Look {
    fn new(format: Format, decimals: Option<u8>, largest: f64) -> Self {
        let own = decimals.map(i32::from);
        let places = match format {
            Format::Currency(money) => own.unwrap_or(money.places() as i32),
            Format::Percent => own.unwrap_or(2) + 2,
            // As many as leave out the noise of binary fractions.
            _ => own
                .unwrap_or(9 - largest.max(1.0).log10().ceil() as i32)
                .max(0),
        };
        Self {
            format,
            decimals,
            places,
        }
    }

    fn round(self, n: f64) -> f64 {
        value::round_half_up(n, self.places)
    }

    fn signed(self, by: f64) -> String {
        // Between two dates there are days.
        let format = match self.format {
            Format::Date => Format::Auto,
            format => format,
        };
        let by = self.round(by);
        let shown = value::display(&Value::Num(by), format, self.decimals);
        if by > 0.0 { format!("+{shown}") } else { shown }
    }
}

/// Explains the number in a cell of `new`. The error says why it can't.
pub fn explain(
    old: &Version,
    new: &Version,
    (sheet, p): (usize, Pos),
    now: f64,
) -> Result<Account, String> {
    let after = match new.calc.on(sheet).value(p) {
        Value::Num(n) => n,
        _ => return Err("This cell doesn’t hold a number.".into()),
    };
    let mut then = None;
    // Matching lines makes cells read differently where a formula counts rows, as with ROW().
    // Then only the places count, unless the cell itself was elsewhere.
    for is_matched in [true, false] {
        let book = Book::new(old, new, is_matched);
        let found = book.find(sheet, p);
        let Some(((k, at), was)) = found.and_then(|(k, at)| Some(((k, at), book.was(k, at)?)))
        else {
            break;
        };
        if *then.get_or_insert(was) != was {
            break;
        }
        let (was_on, was_at) = was;
        let before = match old.calc.on(was_on).value(was_at) {
            Value::Num(n) => n,
            Value::Empty => 0.0,
            _ => return Err("It didn’t hold a number then.".into()),
        };
        let computed = &new.calc.on(sheet).values()[&p];
        let decimals = new.sheets[sheet].2.style(p).decimals;
        let look = Look::new(computed.format, decimals, before.abs().max(after.abs()));
        let shown = |n| value::display(&Value::Num(n), look.format, look.decimals);
        let mut account = Account {
            before: shown(before),
            after: shown(after),
            by: look.signed(look.round(after) - look.round(before)),
            shares: Vec::new(),
            idle: 0,
            look,
        };
        if account.is_same() {
            return Ok(account);
        }
        if let Some(steps) = book.steps((k, at), (before, after), now) {
            account.take(&book, steps, before);
            return Ok(account);
        }
    }
    Err(match then {
        Some(_) => "Its formulas can’t be compared, as with random numbers or ROW().".into(),
        None => "This cell wasn’t in that version.".into(),
    })
}

impl Account {
    fn take(&mut self, book: &Book, mut steps: Vec<(Vec<Change>, f64)>, before: f64) {
        let least = 1e-9 * before.abs().max(1.0);
        let is_idle = |by: f64| by.abs() <= least;
        self.idle = (steps.iter().filter(|(_, by)| is_idle(*by)))
            .map(|(changes, _)| changes.len())
            .sum();
        steps.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
        // Rounding what they come to so far, and not each by itself, keeps the sum right.
        let look = self.look;
        let mut sum = before;
        for (changes, by) in steps {
            let from = look.round(sum);
            sum += by;
            if !is_idle(by) {
                let (place, mut change, at) = book.told(&changes[0]);
                if changes.len() > 1 {
                    let more = changes.len() - 1;
                    let s = if more == 1 { "" } else { "s" };
                    change = format!("{change}, and {more} more change{s}");
                }
                self.shares.push(Share {
                    place,
                    change,
                    by: look.round(sum) - from,
                    at,
                });
            }
        }
    }
}

/// Both versions of a sheet, their cells where the lines of both have room.
struct Pair {
    old: Option<usize>,
    new: Option<usize>,
    cols: Lines,
    rows: Lines,
    was: BTreeMap<Pos, Cell>,
    is: BTreeMap<Pos, Cell>,
}

impl Pair {
    fn place(&self, p: Pos, is_new: bool) -> Pos {
        Pos::new(
            self.cols.place(p.col, is_new),
            self.rows.place(p.row, is_new),
        )
    }
}

fn in_place(was: &Sheet, is: &Sheet) -> (Lines, Lines) {
    let (a, b) = (was.used(), is.used());
    (Lines::in_place(a.0.max(b.0)), Lines::in_place(a.1.max(b.1)))
}

/// Matches the columns of two versions of a sheet by their headings, then the rows by what they
/// hold in those columns.
fn matched(was: &Sheet, is: &Sheet) -> (Lines, Lines) {
    let is_name =
        |c: &Cell| !c.is_formula() && matches!(value::parse_literal(&c.input).0, Value::Text(_));
    let headings = |s: &Sheet| -> Vec<Keys<String>> {
        let mut first = vec![None; s.used().0 as usize];
        // Cells come column by column, from the top.
        for (p, c) in s.cells() {
            let heading = &mut first[p.col as usize];
            if heading.is_none() && is_name(c) {
                *heading = Some(c.input.to_string());
            }
        }
        let keys = first.into_iter().map(|heading| Keys {
            holds: heading.clone(),
            name: heading,
        });
        keys.collect()
    };
    let cols = Lines::matched(&headings(was), &headings(is));
    let rows = |s: &Sheet, is_new: bool| -> Vec<Keys<String>> {
        let mut rows: Vec<Keys<String>> = (0..s.used().1)
            .map(|_| Keys {
                holds: None,
                name: None,
            })
            .collect();
        for (p, c) in s.cells().iter().filter(|(_, c)| !c.input.is_empty()) {
            let row = &mut rows[p.row as usize];
            let said = pattern(&c.input, *p).filter(|_| c.is_formula());
            let said = said.unwrap_or_else(|| c.input.to_string());
            let holds = row.holds.get_or_insert_default();
            holds.push_str(&format!("{}\t{said}\n", cols.place(p.col, is_new)));
            if row.name.is_none() && is_name(c) {
                row.name = Some(said);
            }
        }
        rows
    };
    let rows = Lines::matched(&rows(was, false), &rows(is, true));
    if cols.both.len() > MAX_COLS as usize || rows.both.len() > MAX_ROWS as usize {
        return in_place(was, is);
    }
    (cols, rows)
}

struct Book<'a> {
    old: &'a Version<'a>,
    new: &'a Version<'a>,
    pairs: Vec<Pair>,
    /// What each pair is called here, whatever its sheets are.
    names: Vec<String>,
}

/// Cells that changed together: one, or those of a row that came, went or moved.
struct Change {
    sheet: usize,
    cells: Vec<Pos>,
    /// The row, when it is all of it.
    row: Option<u32>,
}

impl<'a> Book<'a> {
    fn new(old: &'a Version, new: &'a Version, is_matched: bool) -> Self {
        let place = |id: u64| old.sheets.iter().position(|s| s.0 == id);
        let mut on: Vec<(Option<usize>, Option<usize>)> = (new.sheets.iter().enumerate())
            .map(|(k, s)| (place(s.0), Some(k)))
            .collect();
        let gone = |s: &Named| new.sheets.iter().all(|n| n.0 != s.0);
        on.extend(
            (old.sheets.iter().enumerate())
                .filter(|(_, s)| gone(s))
                .map(|(k, _)| (Some(k), None)),
        );
        let empty = Sheet::default();
        let pairs: Vec<Pair> = (on.into_iter())
            .map(|(a, b)| {
                let (was, is) = (
                    a.map_or(&empty, |k| old.sheets[k].2),
                    b.map_or(&empty, |k| new.sheets[k].2),
                );
                let (cols, rows) = match is_matched {
                    true => matched(was, is),
                    false => in_place(was, is),
                };
                Pair {
                    old: a,
                    new: b,
                    cols,
                    rows,
                    was: BTreeMap::new(),
                    is: BTreeMap::new(),
                }
            })
            .collect();
        let mut book = Self {
            old,
            new,
            names: (0..pairs.len()).map(|k| format!("Sheet {k}")).collect(),
            pairs,
        };
        for k in 0..book.pairs.len() {
            book.pairs[k].was = book.moved(k, false);
            book.pairs[k].is = book.moved(k, true);
        }
        for k in 0..book.pairs.len() {
            for (p, input) in book.same_formulas(k) {
                let pair = &mut book.pairs[k];
                for cell in [pair.was.get_mut(&p), pair.is.get_mut(&p)]
                    .into_iter()
                    .flatten()
                {
                    cell.input = input.clone();
                }
            }
        }
        book
    }

    /// The filled cells of one version of a sheet, where they go here.
    fn moved(&self, k: usize, is_new: bool) -> BTreeMap<Pos, Cell> {
        let (pair, version) = (&self.pairs[k], if is_new { self.new } else { self.old });
        let Some(sheet) = (if is_new { pair.new } else { pair.old }) else {
            return BTreeMap::new();
        };
        let cells = version.sheets[sheet].2.cells().iter();
        cells
            .filter(|(_, c)| !c.input.is_empty())
            .map(|(p, c)| {
                let mut cell = c.clone();
                if c.is_formula() {
                    let input = parse::rewrite(&c.input, |link| self.link(link, k, is_new));
                    cell.input = input.into();
                }
                (pair.place(*p, is_new), cell)
            })
            .collect()
    }

    /// What a reference in a formula on the sheet `k` is here.
    fn link(&self, link: &Link, k: usize, is_new: bool) -> Option<Link> {
        let on = match &link.sheet {
            None => k,
            Some(name) => {
                let sheets = if is_new {
                    &self.new.sheets
                } else {
                    &self.old.sheets
                };
                let at = sheets.iter().position(|s| same_name(s.1, name))?;
                let is_it = |p: &Pair| (if is_new { p.new } else { p.old }) == Some(at);
                self.pairs.iter().position(is_it)?
            }
        };
        let pair = &self.pairs[on];
        let line = |a: Option<Axis>, lines: &Lines, most: u32| {
            a.map(|a| Axis {
                at: lines.place(a.at, is_new).min(most - 1),
                ..a
            })
        };
        let corner = |c: Corner| Corner {
            col: line(c.col, &pair.cols, MAX_COLS),
            row: line(c.row, &pair.rows, MAX_ROWS),
        };
        Some(Link {
            sheet: link.sheet.as_ref().map(|_| self.names[on].as_str().into()),
            cells: Reference {
                start: corner(link.cells.start),
                end: link.cells.end.map(corner),
            },
        })
    }

    /// Formulas that only follow lines that came or went, as when a total takes in a new row, and
    /// one that says the same in both versions.
    fn same_formulas(&self, k: usize) -> Vec<(Pos, Rc<str>)> {
        let pair = &self.pairs[k];
        let formulas = pair.was.iter().filter(|(_, c)| c.is_formula());
        let both = formulas.filter_map(|(p, was)| Some((*p, was, pair.is.get(p)?)));
        both.filter(|(_, was, is)| is.is_formula() && was.input != is.input)
            .filter_map(|(p, was, is)| Some((p, self.same(k, &was.input, &is.input)?.into())))
            .collect()
    }

    fn same(&self, k: usize, was: &str, is: &str) -> Option<String> {
        let rest = |input: &str| parse::rewrite(input, |_| None);
        if rest(was) != rest(is) {
            return None;
        }
        let links = |input: &str| parse::references(input).into_iter().map(|(link, _)| link);
        let mut joined = Vec::new();
        for (a, b) in links(was).zip(links(is)) {
            joined.push(self.joined(k, &a, b)?);
        }
        let next = StdCell::new(0);
        Some(parse::rewrite(is, |_| {
            let i = next.replace(next.get() + 1);
            Some(joined[i].clone())
        }))
    }

    /// The range that has all of both, when what either lacks isn't in its version.
    fn joined(&self, k: usize, was: &Link, is: Link) -> Option<Link> {
        if *was == is {
            return Some(is);
        }
        let on = match &is.sheet {
            None => k,
            Some(name) => self.names.iter().position(|n| **n == **name)?,
        };
        let end = is
            .cells
            .end
            .filter(|_| was.cells.end.is_some() && was.sheet == is.sheet)?;
        let (a, b, pair) = (was.rect(), is.rect(), &self.pairs[on]);
        let line = |lines: &Lines, a: (u32, u32), b: (u32, u32)| {
            let whole = (a.0.min(b.0), a.1.max(b.1));
            let is_in = |r: (u32, u32), i: u32| (r.0..=r.1).contains(&i);
            // Only one that differs at its ends is worth going through.
            let is_same = a == b
                || (whole.0..=whole.1).all(|i| match lines.both.get(i as usize) {
                    Some((old, new)) => {
                        (old.is_none() || is_in(a, i)) && (new.is_none() || is_in(b, i))
                    }
                    None => is_in(a, i) && is_in(b, i),
                });
            is_same.then_some(whole)
        };
        let cols = line(&pair.cols, (a.min.col, a.max.col), (b.min.col, b.max.col))?;
        let rows = line(&pair.rows, (a.min.row, a.max.row), (b.min.row, b.max.row))?;
        let corner = |c: Corner, col: u32, row: u32| Corner {
            col: c.col.map(|a| Axis { at: col, ..a }),
            row: c.row.map(|a| Axis { at: row, ..a }),
        };
        is.with(Some(Reference {
            start: corner(is.cells.start, cols.0, rows.0),
            end: Some(corner(end, cols.1, rows.1)),
        }))
    }

    /// Where a cell of the newer version is here.
    fn find(&self, sheet: usize, p: Pos) -> Option<(usize, Pos)> {
        let k = self.pairs.iter().position(|pair| pair.new == Some(sheet))?;
        Some((k, self.pairs[k].place(p, true)))
    }

    /// Where a cell here was in the older version.
    fn was(&self, k: usize, p: Pos) -> Option<(usize, Pos)> {
        let pair = &self.pairs[k];
        let line = |lines: &Lines, at: u32| lines.both.get(at as usize)?.0;
        let at = Pos::new(line(&pair.cols, p.col)?, line(&pair.rows, p.row)?);
        Some((pair.old?, at))
    }

    /// Every cell that the one at `at` reads in either version, straight or through others, and
    /// about how much work it is to work it out once.
    fn reads(&self, at: (usize, Pos)) -> (BTreeSet<(usize, Pos)>, usize) {
        // Each is taken out once found, so that many long ranges over the same cells are quick.
        let mut left: Vec<BTreeMap<u32, BTreeSet<u32>>> = Vec::new();
        for pair in &self.pairs {
            let mut cols: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
            for p in pair.was.keys().chain(pair.is.keys()) {
                cols.entry(p.col).or_default().insert(p.row);
            }
            left.push(cols);
        }
        let mut found = BTreeSet::from([at]);
        let mut work = 1;
        let mut next = vec![at];
        while let Some((k, p)) = next.pop() {
            let pair = &self.pairs[k];
            let own = pair.was.get(&p).into_iter().chain(pair.is.get(&p));
            for cell in own.filter(|c| c.is_formula()) {
                for (link, _) in parse::references(&cell.input) {
                    let on = match &link.sheet {
                        None => k,
                        Some(name) => match self.names.iter().position(|n| **n == **name) {
                            Some(on) => on,
                            None => continue,
                        },
                    };
                    let r = link.rect();
                    let rows = r.rows().min(self.pairs[on].rows.both.len() as u32);
                    for (col, rows_left) in left[on].range_mut(r.min.col..=r.max.col) {
                        work += rows as usize;
                        let rows: Vec<u32> =
                            rows_left.range(r.min.row..=r.max.row).copied().collect();
                        for row in rows {
                            rows_left.remove(&row);
                            let q = (on, Pos::new(*col, row));
                            if found.insert(q) {
                                next.push(q);
                            }
                        }
                    }
                }
            }
        }
        work += found.len();
        (found, work)
    }

    /// The changes among some cells. Formulas come first, so that what they read tells the rest.
    fn changes(&self, among: &BTreeSet<(usize, Pos)>) -> Vec<Change> {
        let mut all: BTreeMap<(bool, usize, u32, Option<u32>), Change> = BTreeMap::new();
        for (k, p) in among {
            let pair = &self.pairs[*k];
            let (was, is) = (pair.was.get(p), pair.is.get(p));
            let is_text = |c: &Cell| c.style.format == Format::Text;
            let held = |c: Option<&Cell>| c.map(|c| (c.input.clone(), is_text(c)));
            if held(was) == held(is) {
                continue;
            }
            let row = match pair.rows.both.get(p.row as usize) {
                Some((Some(_), Some(_))) | None => None,
                // A row that moved goes with where it was.
                Some(_) => Some(pair.rows.moved.get(&p.row).copied().unwrap_or(p.row)),
            };
            let is_formula = [was, is].iter().flatten().any(|c| c.is_formula());
            let key = match row {
                Some(row) => (true, *k, row, None),
                None => (!is_formula, *k, p.row, Some(p.col)),
            };
            let change = all.entry(key).or_insert(Change {
                sheet: *k,
                cells: Vec::new(),
                row,
            });
            change.cells.push(*p);
        }
        all.into_values().collect()
    }

    /// Makes the changes one after another. `None` when what comes out isn't what the two
    /// versions hold.
    fn steps(
        &self,
        at: (usize, Pos),
        (before, after): (f64, f64),
        now: f64,
    ) -> Option<Vec<(Vec<Change>, f64)>> {
        let (cells, work) = self.reads(at);
        let mut sheets = vec![Sheet::default(); self.pairs.len()];
        for (k, p) in &cells {
            if let Some(cell) = self.pairs[*k].was.get(p) {
                sheets[*k].put(*p, cell.clone());
            }
        }
        let mut calc = Calc::default();
        let mut number = |sheets: &[Sheet]| {
            let book: Vec<_> = (self.names.iter().map(String::as_str))
                .zip(sheets)
                .collect();
            calc.run(&book, now);
            match calc.on(at.0).value(at.1) {
                Value::Num(n) => Some(n),
                Value::Empty => Some(0.0),
                _ => None,
            }
        };
        if number(&sheets) != Some(before) {
            return None;
        }
        let changes = self.changes(&cells);
        let most = (WORK / work).clamp(1, STEPS);
        let count = changes.len();
        let size = count.div_ceil(most).max(1);
        let mut steps = Vec::new();
        let mut last = before;
        let mut taken = Vec::new();
        for (i, change) in changes.into_iter().enumerate() {
            for p in &change.cells {
                let cell = self.pairs[change.sheet].is.get(p).cloned();
                sheets[change.sheet].put(*p, cell.unwrap_or_default());
            }
            taken.push(change);
            if (i + 1) % size != 0 && i + 1 < count {
                continue;
            }
            // Halfway it can be an error, which the changes after it put right.
            if let Some(n) = number(&sheets) {
                steps.push((std::mem::take(&mut taken), n - last));
                last = n;
            }
        }
        (taken.is_empty() && last == after).then_some(steps)
    }

    /// Where a change was, what it was, and the cell to look at.
    fn told(&self, change: &Change) -> (String, String, Option<(u64, Pos)>) {
        let pair = &self.pairs[change.sheet];
        let on = |name: &str, place: String| match self.new.sheets.len() + self.old.sheets.len() {
            2 => place,
            _ => format!("{name} {place}"),
        };
        let was = pair.old.map(|k| (k, &self.old.sheets[k]));
        let is = pair.new.map(|k| (k, &self.new.sheets[k]));
        let name = is.or(was).map_or("", |(_, s)| s.1);
        let old_at = |p: Pos| self.was(change.sheet, p).map(|(_, p)| p);
        let new_at = |p: Pos| {
            let line = |lines: &Lines, at: u32| lines.both.get(at as usize)?.1;
            Some(Pos::new(line(&pair.cols, p.col)?, line(&pair.rows, p.row)?))
        };
        let look = |p: Option<Pos>| Some((is?.1.0, p?));
        let first = change.cells[0];
        if change.row.is_some() {
            let row = |version: &Version, k: usize, row: u32| -> String {
                let r = Rect::new(Pos::new(0, row), Pos::new(MAX_COLS - 1, row));
                let shown = (version.sheets[k].2.filled(r).into_iter())
                    .map(|p| version.shown(k, p))
                    .filter(|s| !s.is_empty());
                shown.take(4).collect::<Vec<_>>().join(", ")
            };
            let now = change.cells.iter().find_map(|p| new_at(*p));
            let then = change.cells.iter().find_map(|p| old_at(*p));
            return match (then.zip(was), now.zip(is)) {
                (Some((then, _)), Some((now, (k, _)))) => (
                    on(name, format!("Row {}", now.row + 1)),
                    format!(
                        "Moved from row {}: {}",
                        then.row + 1,
                        row(self.new, k, now.row)
                    ),
                    look(Some(now)),
                ),
                (None, Some((now, (k, _)))) => (
                    on(name, format!("Row {}", now.row + 1)),
                    format!("Added: {}", row(self.new, k, now.row)),
                    look(Some(now)),
                ),
                (Some((then, (k, _))), None) => (
                    on(name, format!("Row {}", then.row + 1)),
                    format!("Removed: {}", row(self.old, k, then.row)),
                    None,
                ),
                (None, None) => (String::new(), String::new(), None),
            };
        }
        let (then, now) = (old_at(first), new_at(first));
        // Formulas show as they are when they changed, and as what they came to when a number did.
        let held = |version: &Version, k: usize, p: Pos| {
            let cell = version.sheets[k].2.cell(p).filter(|c| !c.input.is_empty());
            cell.map(|c| {
                if c.is_formula() {
                    c.input.to_string()
                } else {
                    version.shown(k, p)
                }
            })
        };
        let text = |s: Option<String>| s.unwrap_or_else(|| "empty".into());
        let before = text(then.zip(was).and_then(|(p, (k, _))| held(self.old, k, p)));
        let after = text(now.zip(is).and_then(|(p, (k, _))| held(self.new, k, p)));
        let label = (now.zip(is)).and_then(|(p, (k, _))| self.new.label(k, p));
        let place = on(name, now.or(then).map_or(String::new(), |p| p.to_string()));
        let place = match label {
            Some(label) => format!("{place}, {label}"),
            None => place,
        };
        (place, format!("{before} → {after}"), look(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 46_000.0;

    fn sheet(rows: &[&[&str]]) -> Sheet {
        let mut s = Sheet::default();
        for (r, row) in rows.iter().enumerate() {
            for (c, input) in row.iter().enumerate() {
                s.enter(Pos::new(c as u32, r as u32), input);
            }
        }
        s
    }

    fn why(old: &[Named], new: &[Named], at: (usize, Pos)) -> Result<Account, String> {
        explain(
            &Version::new(old.to_vec(), NOW),
            &Version::new(new.to_vec(), NOW),
            at,
            NOW,
        )
    }

    /// Each share as it is told, for one sheet. Checks that they add up.
    fn told(old: &Sheet, new: &Sheet, at: (u32, u32)) -> Vec<String> {
        let at = (0, Pos::new(at.0, at.1));
        let a = why(&[(1, "Sheet 1", old)], &[(1, "Sheet 1", new)], at).unwrap();
        adds_up(&a);
        let told = |s: &Share| format!("{}: {} {}", s.place, s.change, a.signed(s.by));
        a.shares.iter().map(told).collect()
    }

    fn adds_up(a: &Account) {
        let sum: f64 = a.shares.iter().map(|s| s.by).sum();
        assert_eq!(a.signed(sum), a.by);
    }

    #[test]
    fn each_changed_cell_has_its_share() {
        let old = sheet(&[
            &["Rent", "$100"],
            &["Food", "$50"],
            &["Fun", "$7"],
            &["Total", "=SUM(B1:B3)"],
        ]);
        let mut new = old.clone();
        new.enter(Pos::new(1, 0), "$90");
        new.enter(Pos::new(1, 1), "$80.50");
        new.enter(Pos::new(3, 0), "unrelated");
        assert_eq!(
            told(&old, &new, (1, 3)),
            [
                "B2, Food: $50.00 → $80.50 +$30.50",
                "B1, Rent: $100.00 → $90.00 -$10.00"
            ]
        );
        assert_eq!(told(&old, &old, (1, 3)), [""; 0]);
    }

    #[test]
    fn rows_put_in_taken_out_and_sorted_are_told_as_rows() {
        let old = sheet(&[
            &["Item", "Cost"],
            &["Rent", "100"],
            &["Food", "50"],
            &["Fun", "7"],
            &["Total", "=SUM(B2:B4)"],
        ]);
        let new = sheet(&[
            &["Item", "Cost"],
            &["Fun", "7"],
            &["Rent", "100"],
            &["Gas", "40"],
            &["Water", "20"],
            &["Total", "=SUM(B2:B5)"],
        ]);
        assert_eq!(
            told(&old, &new, (1, 5)),
            [
                "Row 3: Removed: Food, 50 -50",
                "Row 4: Added: Gas, 40 +40",
                "Row 5: Added: Water, 20 +20"
            ]
        );
    }

    #[test]
    fn a_new_column_moves_nothing() {
        let old = sheet(&[
            &["Item", "Cost"],
            &["Rent", "100"],
            &["Total", "=SUM(B2:B2)"],
        ]);
        let new = sheet(&[
            &["Item", "Note", "Cost"],
            &["Rent", "x", "130"],
            &["Total", "", "=SUM(C2:C2)"],
        ]);
        assert_eq!(told(&old, &new, (2, 2)), ["C2, Rent: 100 → 130 +30"]);
    }

    #[test]
    fn changes_are_followed_through_other_sheets_and_formulas() {
        let rates = sheet(&[&["Tax", "10%"]]);
        let bill = sheet(&[&["Net", "200"], &["Due", "=B1*(1+Rates!B1)"]]);
        let (mut rates2, mut bill2) = (
            rates.clone(),
            sheet(&[&["Net", "200"], &["Due", "=B1*(1+'New Rates'!B1)+5"]]),
        );
        rates2.enter(Pos::new(1, 0), "20%");
        bill2.enter(Pos::new(4, 4), "7");
        let a = why(
            &[(1, "Bill", &bill), (2, "Rates", &rates)],
            &[(2, "New Rates", &rates2), (1, "Bill", &bill2)],
            (1, Pos::new(1, 1)),
        )
        .unwrap();
        adds_up(&a);
        assert_eq!((a.before.as_str(), a.after.as_str()), ("220", "245"));
        let told: Vec<_> = (a.shares.iter())
            .map(|s| (s.place.as_str(), s.by, s.at))
            .collect();
        assert_eq!(
            told,
            [
                ("New Rates B1, Tax", 20.0, Some((2, Pos::new(1, 0)))),
                ("Bill B2, Due", 5.0, Some((1, Pos::new(1, 1)))),
            ]
        );
    }

    #[test]
    fn rounded_shares_still_add_up() {
        let old = sheet(&[&["$0"], &["$0"], &["$0"], &["=SUM(A1:A3)/3"]]);
        let new = sheet(&[&["$1"], &["$1"], &["$1"], &["=SUM(A1:A3)/3"]]);
        let told = told(&old, &new, (0, 3));
        let by: Vec<_> = told.iter().map(|s| s.rsplit(' ').next().unwrap()).collect();
        assert_eq!(by, ["+$0.33", "+$0.34", "+$0.33"]);
        // The difference is the one between the numbers shown.
        let (old, new) = (sheet(&[&["$261.954"]]), sheet(&[&["$210.046"]]));
        let a = why(&[(1, "S", &old)], &[(1, "S", &new)], (0, Pos::new(0, 0))).unwrap();
        assert_eq!(
            (a.before.as_str(), a.after.as_str()),
            ("$261.95", "$210.05")
        );
        assert_eq!(
            (a.by.as_str(), a.signed(a.shares[0].by).as_str()),
            ("-$51.90", "-$51.90")
        );
    }

    #[test]
    fn halfway_errors_are_put_down_to_what_makes_them_right() {
        let old = sheet(&[&["10", "0", "5"], &["=IF(B1=0,0,C1/A1)"]]);
        let new = sheet(&[&["0", "2", "5"], &["=IF(B1=0,C1,C1/B1)"]]);
        let a = told(&old, &new, (0, 1));
        assert!(!a.is_empty());
    }

    #[test]
    fn what_cannot_be_told_is_said() {
        let at = (0, Pos::new(0, 1));
        let why = |a: &str, b: &str| {
            let (a, b) = (sheet(&[&["x"], &[a]]), sheet(&[&["x"], &[b]]));
            super::tests::why(&[(1, "S", &a)], &[(1, "S", &b)], at).unwrap_err()
        };
        assert!(why("5", "words").contains("doesn’t hold"));
        assert!(why("words", "5").contains("didn’t hold"));
        assert!(why("=RAND()", "=RAND()*9").contains("random"));
        let (a, b) = (sheet(&[&["x"]]), sheet(&[&["x"]]));
        let gone = super::tests::why(&[(1, "S", &a)], &[(2, "T", &b)], (0, Pos::new(0, 0)));
        assert!(gone.is_err());
    }

    #[test]
    fn formulas_that_count_rows_are_compared_in_place() {
        let old = sheet(&[&["a", "1"], &["b", "2"], &["=ROW(C3)+SUM(B1:B2)"]]);
        let new = sheet(&[
            &["a", "1"],
            &["n", "4"],
            &["b", "2"],
            &["=ROW(C4)+SUM(B1:B3)"],
        ]);
        // The cell was elsewhere, and nothing can be said for sure.
        let at = (0, Pos::new(0, 3));
        assert!(why(&[(1, "S", &old)], &[(1, "S", &new)], at).is_err());
        let mut new = old.clone();
        new.enter(Pos::new(1, 0), "6");
        assert_eq!(told(&old, &new, (0, 2)), ["B1, a: 1 → 6 +5"]);
    }
}
