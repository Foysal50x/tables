//! Adds a file's rows below the ones a sheet has: columns meet by their headings, and rows the
//! sheet already has are left out.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use super::date::Order;
use super::import::{CELL_LIMIT, Kind, Plan};
use super::refs::{MAX_COLS, MAX_ROWS, Pos, Rect};
use super::sheet::{Calc, Cell, Results, Sheet, Style};
use super::value::{Currencies, Format, Money, Value, grouped};

/// How far down a sheet its headings are looked for.
const HEAD_ROWS: u32 = 20;

/// Where a column of the file goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goes {
    Nowhere,
    Column(u32),
    /// A new column after the last one in use.
    New,
}

/// What makes two cells the same, however they were written.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Same {
    Empty,
    Number(u64),
    Text(Rc<str>),
}

impl Same {
    fn of(value: Value) -> Self {
        match value {
            Value::Empty => Self::Empty,
            // Adding zero turns -0 into 0.
            Value::Num(n) => Self::Number((n + 0.0).to_bits()),
            Value::Text(t) if t.trim().is_empty() => Self::Empty,
            Value::Text(t) if t.trim().len() == t.len() => Self::Text(t),
            Value::Text(t) => Self::Text(t.trim().into()),
            other => Self::Text(other.as_text().unwrap_or_else(|e| e.text().into())),
        }
    }
}

/// A heading without what doesn't tell it from another.
fn plain(heading: &str) -> String {
    let words: Vec<&str> = heading.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

pub struct Append {
    /// Where each column of the file goes.
    pub into: Vec<Goes>,
    /// Leave out rows the sheet already has.
    pub skip: bool,
    /// The sheet's row of headings that the file's were found in.
    heads: Option<u32>,
    /// The sheet's columns that hold its rows, first and past the last.
    block: (u32, u32),
    /// The sheet has nothing in it.
    is_empty: bool,
    /// The rows of the file to add, how many are already there, and how many say nothing.
    pub rows: Vec<usize>,
    pub known: usize,
    /// The sheet's last row looks like a total.
    pub is_total: bool,
    /// More cells would be compared or filled than there is room for. A small file with a few
    /// values far apart can ask for that.
    is_too_big: bool,
    /// Where the first new row goes.
    start: u32,
    /// The file's cells, by its own rows and columns.
    cells: Sheet,
}

impl Append {
    pub fn new(plan: &mut Plan, sheet: &Sheet, results: &Results) -> Self {
        let mut a = Self {
            into: Vec::new(),
            skip: true,
            heads: None,
            block: (0, 0),
            is_empty: false,
            rows: Vec::new(),
            known: 0,
            is_total: false,
            is_too_big: false,
            start: 0,
            cells: Sheet::default(),
        };
        a.meet(plan, sheet, results);
        a
    }

    /// Whether the columns met by their headings, rather than in order.
    pub fn is_by_heading(&self) -> bool {
        self.heads.is_some()
    }

    pub fn goes_in_empty_sheet(&self) -> bool {
        self.is_empty
    }

    /// What a column of the sheet is headed.
    pub fn heading(&self, sheet: &Sheet, col: u32) -> Option<String> {
        let row = self.heads.or(sheet.header.then_some(0))?;
        let head = sheet.input(Pos::new(col, row)).trim();
        (!head.is_empty()).then(|| head.into())
    }

    /// How many of the sheet's columns the file's can go to.
    pub fn columns(&self, sheet: &Sheet) -> u32 {
        if self.is_empty { 0 } else { sheet.used().0 }
    }

    /// Finds where each column goes, from the start.
    pub fn meet(&mut self, plan: &mut Plan, sheet: &Sheet, results: &Results) {
        let width = plan.columns.len();
        let shown = |c, r| plain(&results.display(sheet, Pos::new(c, r)));
        let (cols, rows) = sheet.used();
        self.is_empty = sheet.cells().values().all(|c| c.input.trim().is_empty());
        self.heads = None;
        self.block = (0, (width as u32).min(MAX_COLS));
        self.into = if self.is_empty {
            vec![Goes::New; width]
        } else {
            (0..width as u32).map(Goes::Column).collect()
        };
        let mut best = 0;
        for r in (0..rows.min(HEAD_ROWS)).filter(|_| plan.header && !self.is_empty) {
            let heads: Vec<String> = (0..cols).map(|c| shown(c, r)).collect();
            let mut taken = vec![false; heads.len()];
            let into: Vec<Goes> = (0..width)
                .map(|c| {
                    let head = plain(plan.raw(0, c));
                    let found = (heads.iter().enumerate())
                        .position(|(k, h)| !head.is_empty() && *h == head && !taken[k]);
                    found.map_or(Goes::Nowhere, |k| {
                        taken[k] = true;
                        Goes::Column(k as u32)
                    })
                })
                .collect();
            let met = taken.iter().filter(|t| **t).count();
            if met > best {
                best = met;
                self.into = into;
                self.heads = Some(r);
                // The headings beside them belong to the same rows. A gap starts something else.
                let (first, last) = (
                    taken.iter().position(|t| *t).unwrap_or(0),
                    taken.iter().rposition(|t| *t).unwrap_or(0),
                );
                let filled = |k: &usize| !heads[*k].is_empty();
                let left = (0..first).rev().take_while(filled).count();
                let right = (last + 1..heads.len()).take_while(filled).count();
                self.block = ((first - left) as u32, (last + right + 1) as u32);
            }
        }
        // Codes kept as text stay text, or `00123` and `10456` would part ways.
        let last = self.last(sheet);
        for c in 0..width {
            if let (Goes::Column(to), Some(last)) = (self.into[c], last)
                && sheet.style(Pos::new(to, last)).format == Format::Text
                && !sheet.input(Pos::new(to, last)).is_empty()
            {
                plan.choose(c, Kind::Text);
            }
        }
        self.look(plan, sheet, results);
        self.settle_dates(plan, sheet, results);
    }

    /// Where the day and month of a file's dates could be either way round, reads them the way
    /// that finds more of its rows in the sheet. When that tells nothing, a person has to.
    fn settle_dates(&mut self, plan: &mut Plan, sheet: &Sheet, results: &Results) {
        for c in 0..self.into.len() {
            let Kind::Date(order) = plan.columns[c].kind else {
                continue;
            };
            if !plan.columns[c].is_unsure || !matches!(self.into[c], Goes::Column(_)) {
                continue;
            }
            let other = match order {
                Order::Day => Order::Month,
                Order::Month => Order::Day,
            };
            let known = self.known;
            plan.choose(c, Kind::Date(other));
            self.look(plan, sheet, results);
            if self.known <= known {
                if self.known < known {
                    plan.choose(c, Kind::Date(order));
                } else {
                    plan.unchoose(c);
                }
                self.look(plan, sheet, results);
            }
        }
    }

    /// Sends a column of the file elsewhere. Two can't go to one place.
    pub fn send(&mut self, col: usize, to: Goes) {
        for into in &mut self.into {
            if matches!(to, Goes::Column(_)) && *into == to {
                *into = Goes::Nowhere;
            }
        }
        self.into[col] = to;
    }

    /// The last row of the sheet that says something in its columns.
    fn last(&self, sheet: &Sheet) -> Option<u32> {
        let sent = self.into.iter().filter_map(|i| match i {
            Goes::Column(c) => Some(*c),
            _ => None,
        });
        (self.block.0..self.block.1)
            .chain(sent)
            .filter_map(|c| {
                (sheet.cells())
                    .range(Pos::new(c, 0)..=Pos::new(c, MAX_ROWS))
                    .rfind(|(_, cell)| !cell.input.trim().is_empty())
                    .map(|(p, _)| p.row)
            })
            .max()
    }

    /// Finds the rows to add, after something about the file or its columns changed.
    pub fn look(&mut self, plan: &Plan, sheet: &Sheet, results: &Results) {
        let last = self.last(sheet);
        self.cells = plan.sheet(usize::MAX);
        let mut calc = Calc::default();
        calc.run(&[("", &self.cells)], 0.0);
        let own = calc.on(0);

        self.start = match (self.is_empty, last) {
            // Its headings come first.
            (true, _) | (_, None) => u32::from(plan.header),
            (_, Some(last)) => last + 1,
        };
        self.is_total = last.is_some_and(|r| {
            Some(r) != self.heads
                && (self.block.0..self.block.1).any(|c| {
                    let input = sheet.input(Pos::new(c, r)).to_lowercase();
                    if input.starts_with('=') {
                        input.contains("sum(") || input.contains("subtotal(")
                    } else {
                        input.starts_with("total") || input.ends_with(" total")
                    }
                })
        });

        let sent = |f: fn(Goes) -> bool| {
            (self.into.iter().enumerate())
                .filter(move |(_, i)| f(**i))
                .map(|(c, i)| (c as u32, *i))
                .collect::<Vec<_>>()
        };
        let used = sent(|i| i != Goes::Nowhere);
        let old: Vec<(u32, u32)> = (sent(|i| matches!(i, Goes::Column(_))).into_iter())
            .filter_map(|(c, i)| match i {
                Goes::Column(to) => Some((c, to)),
                _ => None,
            })
            .collect();
        self.rows.clear();
        self.known = 0;
        let below = last.map_or(0, |r| r as usize + 1);
        self.is_too_big = plan.count().saturating_mul(used.len()) > CELL_LIMIT
            || (self.skip && below.saturating_mul(old.len()) > CELL_LIMIT);
        if self.is_too_big {
            return;
        }
        // Counted, so that two coffees on one day are two when the sheet has only one of them.
        let mut there: HashMap<Vec<Same>, BTreeMap<Currencies, usize>> = HashMap::new();
        if let Some(last) = last.filter(|_| self.skip && !old.is_empty()) {
            for r in self.heads.map_or(0, |h| h + 1)..=last {
                let row: Vec<Same> = (old.iter())
                    .map(|(_, to)| Same::of(results.value(Pos::new(*to, r))))
                    .collect();
                let money = (old.iter())
                    .map(|(_, to)| results.money(Pos::new(*to, r)))
                    .collect();
                *there.entry(row).or_default().entry(money).or_default() += 1;
            }
        }
        let first = usize::from(plan.header);
        let mut new = Vec::new();
        for r in first..first + plan.count() {
            let is = |c: u32| Same::of(own.value(Pos::new(c, r as u32)));
            if used.iter().all(|(c, _)| is(*c) == Same::Empty) {
                continue;
            }
            let row: Vec<Same> = old.iter().map(|(c, _)| is(*c)).collect();
            let money: Vec<_> = (old.iter())
                .map(|(c, _)| own.money(Pos::new(*c, r as u32)))
                .collect();
            new.push((r, row, money));
        }
        // An amount that names no currency can be in any, so it takes what the others leave.
        new.sort_by_key(|(_, _, money)| money.iter().filter(|m| m.is_none()).count());
        for (r, row, money) in new {
            let known = there.get_mut(&row).and_then(|like| {
                let same = if like.contains_key(&money) {
                    money
                } else {
                    (like.keys().find(|m| Money::may_match(m, &money)))?.clone()
                };
                let n = like.get_mut(&same)?;
                *n -= 1;
                if *n == 0 {
                    like.remove(&same);
                }
                Some(())
            });
            match known {
                Some(()) => self.known += 1,
                None => self.rows.push(r),
            }
        }
        self.rows.sort_unstable();
    }

    /// The cell a value of the file becomes, looking like the ones above it.
    fn cell(&self, sheet: &Sheet, col: usize, row: usize) -> Cell {
        let mut cell =
            (self.cells.cell(Pos::new(col as u32, row as u32)).cloned()).unwrap_or_default();
        let first = self.heads.map_or(0, |h| h + 1);
        // What a total looks like is its own.
        let above = self.start.checked_sub(1 + u32::from(self.is_total));
        let (Goes::Column(to), Some(above)) = (self.into[col], above.filter(|r| *r >= first))
        else {
            return cell;
        };
        let style = sheet.style(Pos::new(to, above));
        let is_plain_number = matches!(cell.style.format, Format::Auto | Format::Number)
            && matches!(super::value::parse_literal(&cell.input).0, Value::Num(_));
        let is_box = style.format == Format::Checkbox
            && matches!(super::value::parse_literal(&cell.input).0, Value::Bool(_));
        let keeps = cell.style.format != style.format
            && !is_box
            && !(is_plain_number && matches!(style.format, Format::Number | Format::Currency(_)));
        cell.style = Style {
            format: if keeps {
                cell.style.format
            } else {
                style.format
            },
            decimals: if keeps { None } else { style.decimals },
            ..style
        };
        cell
    }

    /// The headings and first rows to add, by the file's columns, as they will look.
    pub fn sample(&self, plan: &Plan, sheet: &Sheet, limit: usize) -> Sheet {
        let mut out = Sheet::default();
        let from = u32::from(plan.header);
        for c in 0..self.into.len() {
            if let Some(head) = self
                .cells
                .cell(Pos::new(c as u32, 0))
                .filter(|_| plan.header)
            {
                out.put(Pos::new(c as u32, 0), head.clone());
            }
            for (k, r) in self.rows.iter().take(limit).enumerate() {
                let p = Pos::new(c as u32, from + k as u32);
                out.put(p, self.cell(sheet, c, *r));
            }
        }
        out
    }

    /// Why the rows can't be added.
    pub fn trouble(&self, sheet: &Sheet) -> Option<String> {
        if self.is_too_big {
            let most = grouped(CELL_LIMIT as f64, 0);
            return Some(format!(
                "That is more than {most} cells. Leave out columns, or split the file."
            ));
        }
        let new = self.into.iter().filter(|i| **i == Goes::New).count() as u32;
        let wide = (self.into.iter()).any(|i| matches!(i, Goes::Column(c) if *c >= MAX_COLS))
            || (new > 0 && self.next_col(sheet) + new > MAX_COLS);
        if self.start as usize + self.rows.len() > MAX_ROWS as usize {
            let most = grouped(f64::from(MAX_ROWS), 0);
            Some(format!(
                "The sheet has no room for them. It holds {most} rows."
            ))
        } else if wide {
            let most = grouped(f64::from(MAX_COLS), 0);
            Some(format!(
                "The sheet has no room for more columns. It holds {most}."
            ))
        } else {
            None
        }
    }

    fn next_col(&self, sheet: &Sheet) -> u32 {
        if self.is_empty {
            0
        } else {
            let sent = self.into.iter().filter_map(|i| match i {
                Goes::Column(c) => Some(c + 1),
                _ => None,
            });
            sheet.used().0.max(sent.max().unwrap_or(0))
        }
    }

    /// Adds the rows, and returns where they are.
    pub fn add(&self, plan: &Plan, sheet: &mut Sheet) -> Option<Rect> {
        let mut next = self.next_col(sheet);
        let heads = (self.heads).or((self.is_empty || sheet.header).then_some(0));
        let mut put = Vec::new();
        let mut cols: Option<(u32, u32)> = None;
        for (c, into) in self.into.iter().enumerate() {
            let to = match into {
                Goes::Nowhere => continue,
                Goes::Column(to) => *to,
                Goes::New => {
                    if let Some(r) = heads.filter(|_| plan.header) {
                        let head = self.cells.cell(Pos::new(c as u32, 0));
                        put.push((Pos::new(next, r), head.cloned().unwrap_or_default()));
                    }
                    next += 1;
                    next - 1
                }
            };
            cols = Some(cols.map_or((to, to), |(a, b)| (a.min(to), b.max(to))));
            for (k, r) in self.rows.iter().enumerate() {
                let cell = self.cell(sheet, c, *r);
                if !cell.is_blank() {
                    put.push((Pos::new(to, self.start + k as u32), cell));
                }
            }
        }
        if self.is_empty {
            sheet.header = plan.header;
        }
        // From the last row up, so the sheet grows to its full size at once.
        put.sort_by_key(|(p, _)| std::cmp::Reverse((p.row, p.col)));
        for (p, cell) in put {
            sheet.put(p, cell);
        }
        let (first, last) = cols?;
        let end = self.start + (self.rows.len() as u32).checked_sub(1)?;
        Some(Rect::new(Pos::new(first, self.start), Pos::new(last, end)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::date::Order;

    /// A sheet typed in, with a row to a line and `|` between its cells.
    fn sheet(text: &str) -> Sheet {
        let mut s = Sheet::default();
        for (r, line) in text.lines().enumerate() {
            for (c, input) in line.split('|').enumerate() {
                s.enter(Pos::new(c as u32, r as u32), input);
            }
        }
        s
    }

    fn results(s: &Sheet) -> Calc {
        let mut calc = Calc::default();
        calc.run(&[("", s)], 0.0);
        calc
    }

    fn start(s: &Sheet, csv: &str) -> (Plan, Append) {
        let mut plan = Plan::new(csv.as_bytes(), Order::Month).unwrap();
        let a = Append::new(&mut plan, s, results(s).on(0));
        (plan, a)
    }

    fn shown(s: &Sheet) -> Vec<String> {
        let calc = results(s);
        let (cols, rows) = s.used();
        (0..rows)
            .map(|r| {
                let row: Vec<String> = (0..cols)
                    .map(|c| calc.on(0).display(s, Pos::new(c, r)))
                    .collect();
                row.join("|")
            })
            .collect()
    }

    /// The rows of the sheet after adding a file.
    fn added(text: &str, csv: &str) -> Vec<String> {
        let mut s = sheet(text);
        let (plan, a) = start(&s, csv);
        a.add(&plan, &mut s);
        shown(&s)
    }

    #[test]
    fn columns_meet_by_heading_and_known_rows_are_left_out() {
        let s = sheet("Date|Shop|Paid\n1/2/2026|Tea|$5\n1/3/2026|Cake|$1,200.50");
        let csv = "paid, SHOP ,Ref,Date\n1200.5,Cake,x,2026-01-03\n7,Milk,y,2026-01-04\n";
        let (plan, a) = start(&s, csv);
        use Goes::{Column, Nowhere};
        assert_eq!(a.into, [Column(2), Column(1), Nowhere, Column(0)]);
        assert_eq!((a.rows.as_slice(), a.known), (&[2][..], 1));
        let mut s = s;
        let at = a.add(&plan, &mut s).unwrap();
        assert_eq!(at, Rect::new(Pos::new(0, 3), Pos::new(2, 3)));
        assert_eq!(shown(&s)[3], "Jan 4, 2026|Milk|$7.00");
    }

    #[test]
    fn amounts_in_two_currencies_are_two_rows() {
        let rows = added(
            "Shop|Paid\nTea|$5\nTea|5",
            "Shop,Paid\nTea,€5\nTea,€5\nTea,$5\n",
        );
        assert_eq!(rows[3..], ["Tea|€5.00"]);
        // A plain amount takes what is left, wherever it is in the file.
        let rows = added("Shop|Paid\nTea|$5\nTea|€5", "Shop,Paid\nTea,5\nTea,$5\n");
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn a_new_column_beside_unmet_headings_gets_its_own() {
        let mut s = sheet("Alpha|Beta\nx|1");
        s.header = true;
        let (plan, mut a) = start(&s, "Name,Cost,Notes\ny,2,hi\n");
        a.send(2, Goes::New);
        a.look(&plan, &s, results(&s).on(0));
        a.add(&plan, &mut s);
        assert_eq!(shown(&s), ["Alpha|Beta|Notes", "x|1|", "y|2|hi"]);
    }

    #[test]
    fn a_row_is_left_out_as_often_as_the_sheet_has_it() {
        let rows = added("Day|Paid\nMon|3", "Day,Paid\nMon,3\nMon,3\nTue,3\n");
        assert_eq!(rows, ["Day|Paid", "Mon|3", "Mon|3", "Tue|3"]);
        // All the same, none are left out when that is turned off.
        let s = sheet("Day|Paid\nMon|3");
        let (plan, mut a) = start(&s, "Day,Paid\nMon,3\n");
        a.skip = false;
        a.look(&plan, &s, results(&s).on(0));
        assert_eq!((a.rows.len(), a.known), (1, 0));
    }

    #[test]
    fn headings_below_a_title_and_a_summary_beside_it_are_told_apart() {
        let text = "My bank\n\nDay|Paid||Note\nMon|3||a\n|||b\n|||c";
        let rows = added(text, "Day,Paid\nTue,4\n");
        assert_eq!(rows[3..], ["Mon|3||a", "Tue|4||b", "|||c"]);
    }

    #[test]
    fn codes_stay_text_where_the_column_is_text() {
        let mut s = sheet("Id|N");
        let text = Style {
            format: Format::Text,
            ..Style::default()
        };
        let id = |input: &str| Cell {
            input: input.into(),
            style: text,
        };
        s.put(Pos::new(0, 1), id("00001"));
        let (plan, a) = start(&s, "Id,N\n00001,\n10456,2\n");
        assert_eq!(plan.columns[0].kind, Kind::Text);
        assert_eq!((a.rows.as_slice(), a.known), (&[2][..], 1));
    }

    #[test]
    fn without_headings_in_common_columns_go_in_order() {
        let s = sheet("Tea|3\nCake|4");
        let (_, a) = start(&s, "Milk,5\nTea,3\n");
        assert!(!a.is_by_heading());
        assert_eq!((a.rows.as_slice(), a.known), (&[0][..], 1));
        assert_eq!(added("Tea|3", "Milk,5\n"), ["Tea|3", "Milk|5"]);
    }

    #[test]
    fn an_empty_sheet_takes_everything_and_the_headings() {
        let mut s = Sheet::default();
        let (plan, a) = start(&s, "Day,Paid\nMon,3\n\nTue,4\n");
        a.add(&plan, &mut s);
        assert!(s.header);
        assert_eq!(shown(&s), ["Day|Paid", "Mon|3", "Tue|4"]);
    }

    #[test]
    fn a_column_goes_where_it_is_sent() {
        let mut s = sheet("Day|Paid\nMon|3");
        let (plan, mut a) = start(&s, "Day,Amount,Tip\nTue,4,1\n");
        assert_eq!(a.into[1..], [Goes::Nowhere, Goes::Nowhere]);
        a.send(1, Goes::Column(1));
        a.send(2, Goes::New);
        a.look(&plan, &s, results(&s).on(0));
        a.add(&plan, &mut s);
        assert_eq!(shown(&s), ["Day|Paid|Tip", "Mon|3|", "Tue|4|1"]);
        a.send(2, Goes::Column(1));
        assert_eq!(a.into, [Goes::Column(0), Goes::Nowhere, Goes::Column(1)]);
    }

    #[test]
    fn rows_look_like_the_ones_above_but_not_like_a_total() {
        let mut s = sheet("Day|Paid\nMon|$3\nTotal|=SUM(B2:B2)");
        s.restyle(Rect::new(Pos::new(0, 1), Pos::new(1, 1)), |st| {
            st.italic = true
        });
        s.restyle(Rect::new(Pos::new(0, 2), Pos::new(1, 2)), |st| {
            st.bold = true
        });
        let (plan, a) = start(&s, "Day,Paid\nTue,4\nWed,n/a\n");
        assert!(a.is_total);
        a.add(&plan, &mut s);
        let style = s.style(Pos::new(1, 3));
        assert_eq!((style.italic, style.bold), (true, false));
        assert_eq!(shown(&s)[3..], ["Tue|$4.00", "Wed|n/a"]);
    }

    #[test]
    fn nothing_in_a_file_becomes_a_formula() {
        let mut s = sheet("Day|Paid\nMon|3");
        let (plan, a) = start(&s, "Day,Paid\n=1+1,=2\n");
        a.add(&plan, &mut s);
        assert_eq!(shown(&s)[2], "=1+1|=2");
    }

    #[test]
    fn dates_are_read_the_way_that_finds_them_in_the_sheet() {
        // The 5th of April and the 6th of May.
        let s = sheet("Due|Paid\n2026-04-05|3\n2026-05-06|4");
        let (plan, a) = start(&s, "Due,Paid\n5/4/2026,3\n6/5/2026,4\n7/6/2026,5\n");
        assert_eq!(plan.columns[0].kind, Kind::Date(Order::Day));
        assert!(!plan.columns[0].is_unsure);
        assert_eq!((a.rows.as_slice(), a.known), (&[3][..], 2));
        let (plan, a) = start(&s, "Due,Paid\n4/5/2026,3\n7/6/2026,5\n");
        assert_eq!(plan.columns[0].kind, Kind::Date(Order::Month));
        assert_eq!((plan.columns[0].is_unsure, a.known), (false, 1));
        // Nothing in the sheet tells.
        let (plan, a) = start(&s, "Due,Paid\n7/6/2026,5\n");
        assert!(plan.columns[0].is_unsure);
        assert_eq!((a.rows.len(), a.known), (1, 0));
    }

    #[test]
    fn a_few_values_far_apart_are_not_a_great_many_cells() {
        // One value in the last column of the first row, and one in the last of many rows.
        let wide = format!("{}x\n{}y\n", ",".repeat(701), "\n".repeat(7_999));
        let mut s = sheet("a|b");
        let (plan, a) = start(&s, &wide);
        assert!(a.trouble(&s).unwrap().contains("cells"));
        assert!(a.rows.is_empty());
        assert!(a.add(&plan, &mut s).is_none());
        assert_eq!(s.cells().len(), 2);
    }

    #[test]
    fn a_full_sheet_says_so() {
        let mut s = sheet("Day|Paid");
        s.enter(Pos::new(0, MAX_ROWS - 1), "last");
        let (_, a) = start(&s, "Day,Paid\nTue,4\n");
        assert!(a.trouble(&s).unwrap().contains("no room"));
    }
}
