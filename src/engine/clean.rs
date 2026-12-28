//! Cleaning up what a sheet holds: extra spaces, repeated rows, and several values in one cell.
//! A plan says what would change, to look at before anything does.

use std::collections::HashMap;

use super::date::{self, Order};
use super::highlight::Same;
use super::import;
use super::refs::{Gone, MAX_COLS, Pos, Rect, Splice};
use super::sheet::{Cell, Results, Sheet};
use super::value::{self, Currencies, Format, Value};

/// The most columns one is split into. The last keeps what is left.
pub const PART_LIMIT: usize = 20;
/// How many changes are kept to show.
const SAMPLES: usize = 8;

/// What a column can be split at, from the surest sign to the least.
pub const SPLITS: [(char, &str); 8] = [
    (',', "Commas"),
    (';', "Semicolons"),
    ('|', "Bars"),
    ('\t', "Tabs"),
    ('\n', "Lines"),
    ('/', "Slashes"),
    ('-', "Dashes"),
    (' ', "Spaces"),
];

/// What a change does, for the preview.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub at: String,
    pub before: String,
    pub after: String,
}

pub struct Plan {
    /// How many cells change, or how many rows go.
    pub count: usize,
    pub samples: Vec<Sample>,
    pub work: Work,
}

pub enum Work {
    /// What cells hold instead.
    Cells(Vec<(Pos, String)>),
    Rows(Gone),
    Split(Split),
}

pub struct Split {
    col: u32,
    at: char,
    /// How many columns it becomes.
    pub width: usize,
    /// Some cell has more parts than there can be columns.
    pub is_cut: bool,
    rows: Vec<(u32, Vec<String>)>,
}

/// Without spaces at the ends, and with single ones between words. Line breaks stay.
fn tidy(s: &str) -> String {
    let line = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    let lines: Vec<String> = s.lines().map(line).collect();
    lines.join("\n").trim().to_string()
}

/// What to put in a cell for it to hold `text` as text, and never a formula, number or date.
fn as_text(text: String, format: Format) -> String {
    let is_text = text.is_empty()
        || format == Format::Text
        || !text.starts_with(['=', '\''])
            && matches!(value::parse_literal(&text).0, Value::Text(_));
    if is_text { text } else { format!("'{text}") }
}

/// The text of a cell that was typed or pasted as text.
fn plain<'a>(sheet: &Sheet, results: &'a Results, p: Pos) -> Option<&'a str> {
    match &results.values().get(&p)?.value {
        Value::Text(s) if !sheet.cell(p)?.is_formula() => Some(s),
        _ => None,
    }
}

pub fn trim(sheet: &Sheet, results: &Results, range: Rect) -> Plan {
    let mut cells = Vec::new();
    let mut samples = Vec::new();
    for p in sheet.filled(range) {
        let Some(before) = plain(sheet, results, p) else {
            continue;
        };
        let after = tidy(before);
        if after == before {
            continue;
        }
        if samples.len() < SAMPLES {
            samples.push(Sample {
                at: p.to_string(),
                before: format!("“{before}”"),
                after: format!("“{after}”"),
            });
        }
        cells.push((p, as_text(after, sheet.style(p).format)));
    }
    Plan {
        count: cells.len(),
        samples,
        work: Work::Cells(cells),
    }
}

/// Finds the rows of `range` that have the same in its columns as a row before them. The kept
/// heading row, empty rows and a total at the end are left out. An amount that names no currency
/// is in the one that its equals name, unless they name several.
pub fn repeats(sheet: &Sheet, results: &Results, range: Rect) -> Plan {
    let first = range.min.row.max(u32::from(sheet.header));
    let cols = range.min.col..=range.max.col;
    let mut last = range.max.row;
    if cols.clone().any(|c| sheet.closes(Pos::new(c, last))) {
        last = last.saturating_sub(1);
    }
    let mut alike: HashMap<Vec<Option<Same>>, Vec<(u32, Currencies)>> = HashMap::new();
    for row in first..=last {
        let values = || {
            cols.clone()
                .map(|c| results.values().get(&Pos::new(c, row)))
        };
        // Nobody can tell what an error would have been.
        if values().flatten().any(|c| matches!(c.value, Value::Err(_))) {
            continue;
        }
        let key: Vec<_> = values().map(|c| Same::of(&c?.value)).collect();
        if key.iter().all(Option::is_none) {
            continue;
        }
        let money: Vec<_> = (cols.clone())
            .map(|c| results.money(Pos::new(c, row)))
            .collect();
        alike.entry(key).or_default().push((row, money));
    }

    let mut found = Vec::new();
    for mut rows in alike.into_values() {
        for i in 0..rows[0].1.len() {
            let mut named = rows.iter().filter_map(|(_, money)| money[i]);
            let one = named.next();
            if named.all(|money| Some(money) == one) {
                rows.iter_mut().for_each(|(_, money)| money[i] = one);
            }
        }
        let mut seen = HashMap::new();
        for (row, money) in rows {
            let like = *seen.entry(money).or_insert(row);
            if like != row {
                found.push((row, like));
            }
        }
    }
    found.sort_unstable();
    let samples = (found.iter().take(SAMPLES))
        .map(|(row, like)| {
            let shown = (cols.clone()).map(|c| results.display(sheet, Pos::new(c, *row)));
            let shown: Vec<String> = shown.filter(|s| !s.is_empty()).take(6).collect();
            Sample {
                at: format!("Row {}", row + 1),
                before: shown.join(", "),
                after: format!("Same as row {}", like + 1),
            }
        })
        .collect();
    let gone: Vec<u32> = found.into_iter().map(|(row, _)| row).collect();
    Plan {
        count: gone.len(),
        samples,
        work: Work::Rows(Gone::new(&gone)),
    }
}

fn parts(text: &str, at: char) -> Vec<String> {
    let split: Vec<&str> = if at == ' ' {
        text.split_whitespace().collect()
    } else {
        text.split(at).map(str::trim).collect()
    };
    let mut parts: Vec<String> = split
        .iter()
        .take(PART_LIMIT)
        .map(|s| s.to_string())
        .collect();
    if split.len() > PART_LIMIT {
        let mut mark = [0; 4];
        let rest = split[PART_LIMIT - 1..].join(at.encode_utf8(&mut mark));
        parts[PART_LIMIT - 1] = rest;
    }
    parts
}

fn column(col: u32, sheet: &Sheet) -> Rect {
    let first = u32::from(sheet.header);
    let last = sheet.used().1.max(first + 1) - 1;
    Rect::new(Pos::new(col, first), Pos::new(col, last))
}

/// What most of a column's texts have in them.
pub fn likely_split(sheet: &Sheet, results: &Results, col: u32) -> char {
    let texts: Vec<&str> = (sheet.filled(column(col, sheet)).into_iter())
        .filter_map(|p| plain(sheet, results, p))
        .collect();
    let has = |at: char| texts.iter().filter(|t| t.trim().contains(at)).count();
    (SPLITS.iter().map(|(at, _)| *at))
        .find(|at| has(*at) * 2 > texts.len())
        .unwrap_or(',')
}

pub fn split(sheet: &Sheet, results: &Results, col: u32, at: char) -> Plan {
    let mut split = Split {
        col,
        at,
        width: 1,
        is_cut: false,
        rows: Vec::new(),
    };
    let mut samples = Vec::new();
    for p in sheet.filled(column(col, sheet)) {
        let Some(text) = plain(sheet, results, p) else {
            continue;
        };
        let parts = parts(text, at);
        if parts.len() < 2 {
            continue;
        }
        split.is_cut |= parts.len() == PART_LIMIT && parts[PART_LIMIT - 1].contains(at);
        split.width = split.width.max(parts.len());
        if samples.len() < SAMPLES {
            samples.push(Sample {
                at: p.to_string(),
                before: text.to_string(),
                after: parts.join(" | "),
            });
        }
        split.rows.push((p.row, parts));
    }
    Plan {
        count: split.rows.len(),
        samples,
        work: Work::Split(split),
    }
}

impl Split {
    /// The columns to make room for the parts after the first, or why there is none.
    pub fn room(&self, sheet: &Sheet) -> Result<Splice, String> {
        let more = self.width as u32 - 1;
        if sheet.used().0.max(self.col + 1) + more > MAX_COLS {
            return Err(format!(
                "That makes more than {MAX_COLS} columns, which is all a sheet holds."
            ));
        }
        Ok(Splice {
            cols: true,
            at: self.col + 1,
            count: i64::from(more),
        })
    }

    /// Puts the parts in, once there is room.
    pub fn fill(&self, sheet: &mut Sheet, dates: Order) {
        for (row, parts) in &self.rows {
            let style = sheet.style(Pos::new(self.col, *row));
            for (i, part) in parts.iter().enumerate() {
                let p = Pos::new(self.col + i as u32, *row);
                let typed = date::settled(part, dates).unwrap_or_else(|| part.clone());
                let is_number = style.format != Format::Text
                    && !import::is_code(part)
                    && matches!(value::parse_literal(&typed).0, Value::Num(_));
                let input = if is_number {
                    String::new()
                } else {
                    as_text(part.clone(), style.format)
                };
                sheet.put(
                    p,
                    Cell {
                        input: input.into(),
                        style,
                    },
                );
                if is_number {
                    sheet.enter(p, &typed);
                }
            }
        }
        self.head(sheet);
    }

    /// Splits the kept heading the same way when it has as many parts, or numbers the new ones.
    fn head(&self, sheet: &mut Sheet) {
        let at = Pos::new(self.col, 0);
        let (input, style) = (sheet.input(at), sheet.style(at));
        if !sheet.header || input.trim().is_empty() || input.starts_with('=') {
            return;
        }
        let text = match value::parse_literal(input).0 {
            Value::Text(text) if style.format != Format::Text => Some(tidy(&text)),
            _ if style.format == Format::Text => Some(tidy(input)),
            _ => None,
        };
        let heads = (text.as_ref())
            .map(|text| parts(text, self.at))
            .filter(|heads| heads.len() == self.width);
        // One that isn't split stays as it is, before the numbered ones.
        let kept = usize::from(heads.is_none());
        let heads = heads.unwrap_or_else(|| {
            let heading = text.unwrap_or_else(|| input.trim().into());
            (1..=self.width).map(|i| format!("{heading} {i}")).collect()
        });
        for (i, head) in heads.into_iter().enumerate().skip(kept) {
            let input = as_text(head, style.format).into();
            sheet.put(Pos::new(self.col + i as u32, 0), Cell { input, style });
        }
    }
}

/// How many of a table's formulas have a reference with nothing left of it once rows are gone from
/// the sheet `on`, so that it turns into #REF!. Formulas that go too don't count.
pub fn broken<'a>(
    sheets: impl Iterator<Item = (&'a str, &'a Sheet)>,
    on: &str,
    gone: &Gone,
) -> usize {
    let in_sheet = |(name, sheet): (&str, &Sheet)| {
        let is_on = name == on;
        (sheet.cells().iter())
            .filter(|(p, c)| c.is_formula() && !(is_on && gone.moved(p.row).is_none()))
            .filter(|(_, c)| {
                (super::parse::references(&c.input).iter()).any(|(r, _)| {
                    let reads = if is_on { r.is_within(on) } else { r.names(on) };
                    reads && r.cells.without(gone).is_none()
                })
            })
            .count()
    };
    sheets.map(in_sheet).sum()
}

#[cfg(test)]
mod tests {
    use super::super::sheet::{Calc, HAlign, Style};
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

    fn results(s: &Sheet) -> Results {
        let mut calc = Calc::default();
        calc.run(&[("", s)], 46_000.0);
        calc.on(0).clone()
    }

    fn all(s: &Sheet) -> Rect {
        let (cols, rows) = s.used();
        Rect::new(Pos::new(0, 0), Pos::new(cols - 1, rows - 1))
    }

    fn gone(s: &Sheet, r: Rect) -> Vec<u32> {
        let Work::Rows(gone) = repeats(s, &results(s), r).work else {
            panic!("rows")
        };
        (0..s.rows()).filter(|r| gone.moved(*r).is_none()).collect()
    }

    fn after_split(s: &mut Sheet, col: u32, at: char) -> usize {
        let plan = split(s, &results(s), col, at);
        let Work::Split(work) = plan.work else {
            panic!("split")
        };
        s.splice(work.room(s).unwrap());
        work.fill(s, Order::Day);
        plan.count
    }

    fn row(s: &Sheet, r: u32) -> Vec<&str> {
        (0..s.used().0).map(|c| s.input(Pos::new(c, r))).collect()
    }

    #[test]
    fn spaces_go_and_nothing_else_changes() {
        let s = sheet(&[
            &["  Tea  milk ", "Tea", "\u{a0}5\u{a0}", " =1+1"],
            &["=\" a \"", " 00123", "'  x", "one \n  two"],
            &["   ", " 7 ", "\u{3000}茶\u{3000}", "' '=B1"],
        ]);
        let Work::Cells(cells) = trim(&s, &results(&s), all(&s)).work else {
            panic!("cells")
        };
        let now = |name: &str| {
            let found = cells.iter().find(|(p, _)| p.to_string() == name);
            found.map(|(_, s)| s.as_str())
        };
        assert_eq!(now("A1"), Some("Tea milk"));
        // What was text stays text.
        assert_eq!(now("D1"), Some("'=1+1"));
        assert_eq!(now("C2"), Some("x"));
        assert_eq!(now("D2"), Some("one\ntwo"));
        assert_eq!(now("A3"), Some(""));
        assert_eq!(now("C3"), Some("茶"));
        assert_eq!(now("D3"), Some("''=B1"));
        // Numbers, formulas and tidy text are left alone.
        for same in ["B1", "C1", "A2", "B2", "B3"] {
            assert_eq!(now(same), None, "{same}");
        }
    }

    #[test]
    fn later_rows_that_repeat_one_are_found() {
        let mut s = sheet(&[
            &["Name", "Paid"],
            &["Tea", "$3"],
            &["Tea", "4"],
            &[" tea", "=1+2"],
            &["", ""],
            &["", ""],
            &["x", "=1/0"],
            &["x", "=1/0"],
            &["Tea", ""],
            &["Name", "Paid"],
        ]);
        s.header = true;
        assert_eq!(gone(&s, all(&s)), [3]);
        s.header = false;
        assert_eq!(gone(&s, all(&s)), [3, 9]);
        // By one column alone.
        let names = Rect::new(Pos::new(0, 1), Pos::new(0, 8));
        assert_eq!(gone(&s, names), [2, 3, 7, 8]);
    }

    #[test]
    fn a_total_at_the_end_is_never_a_repeat() {
        let s = sheet(&[&["5"], &["0"], &["=SUM(A1:A2)"]]);
        assert!(gone(&s, all(&s)).is_empty());
    }

    #[test]
    fn a_column_splits_into_new_ones() {
        let mut s = sheet(&[
            &["Who", "Age"],
            &["Lee, Ann, 00123", "=A2"],
            &["Roy", "7"],
            &["5, 5/4/2026, =1+1", "8"],
            &["", "9"],
        ]);
        s.header = true;
        s.restyle(Rect::cell(Pos::new(0, 1)), |st| {
            st.align = Some(HAlign::Right)
        });
        assert_eq!(likely_split(&s, &results(&s), 0), ',');
        assert_eq!(after_split(&mut s, 0, ','), 2);
        assert_eq!(row(&s, 0), ["Who", "Who 2", "Who 3", "Age"]);
        assert_eq!(row(&s, 1), ["Lee", "Ann", "'00123", "=A2"]);
        assert_eq!(row(&s, 2), ["Roy", "", "", "7"]);
        // The day comes first here, and a part is never a formula.
        assert_eq!(row(&s, 3), ["5", "2026-04-05", "'=1+1", "8"]);
        assert_eq!(s.style(Pos::new(1, 1)).align, Some(HAlign::Right));
        assert_eq!(s.style(Pos::new(1, 2)), Style::default());
    }

    #[test]
    fn a_heading_with_as_many_parts_is_split_too() {
        let mut s = sheet(&[&["Last, First"], &["Lee, Ann"]]);
        s.header = true;
        after_split(&mut s, 0, ',');
        assert_eq!(row(&s, 0), ["Last", "First"]);
    }

    #[test]
    fn a_split_has_its_limits() {
        let mut s = sheet(&[&[&vec!["a"; 25].join(" - ")]]);
        assert_eq!(after_split(&mut s, 0, '-'), 1);
        let parts = row(&s, 0);
        assert_eq!(parts.len(), PART_LIMIT);
        assert_eq!(parts[PART_LIMIT - 1], "a-a-a-a-a-a");

        let mut s = sheet(&[&["a b"]]);
        s.enter(Pos::new(MAX_COLS - 1, 0), "last");
        let Work::Split(work) = split(&s, &results(&s), 0, ' ').work else {
            panic!("split")
        };
        assert!(work.room(&s).is_err());
    }

    #[test]
    fn removing_rows_is_the_same_as_deleting_them_one_by_one() {
        let mut s = sheet(&[
            &["1", "=SUM(A1:A9)", "=A3"],
            &["2", "=SUM(A3:A4)", "=$A$5"],
            &["3", "=SUM(A2:A3)", "=A:A"],
            &["4", "=SUM(A9:A1)", "=1:3"],
            &["5", "=Other!A3", "=A4:A5"],
            &["6", "=A7+A3", "=A6"],
            &["7", "", ""],
            &["8", "", "=A9"],
        ]);
        let mut slow = s.clone();
        let rows = [2, 3, 6, 8];
        let gone = Gone::new(&rows);
        assert_eq!(broken([("", &s)].into_iter(), "", &gone), 4);
        for r in rows.iter().rev() {
            slow.splice(Splice {
                cols: false,
                at: *r,
                count: -1,
            });
        }
        s.remove_rows(&gone);
        assert_eq!(s.cells(), slow.cells());
    }

    #[test]
    fn a_currency_on_text_doesnt_tell_rows_apart() {
        let mut s = sheet(&[&["Tea"], &["Tea"]]);
        for (r, code) in ["Currency", "Currency EUR"].into_iter().enumerate() {
            let p = Pos::new(0, r as u32);
            let format = Format::try_from(code.to_string()).unwrap();
            let style = Style {
                format,
                ..Style::default()
            };
            s.put(
                p,
                Cell {
                    input: "Tea".into(),
                    style,
                },
            );
        }
        let mut calc = Calc::default();
        calc.run(&[("", &s)], 0.0);
        let all = Rect::new(Pos::new(0, 0), Pos::new(0, 1));
        assert_eq!(repeats(&s, calc.on(0), all).count, 1);
    }
}
