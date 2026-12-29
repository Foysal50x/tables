//! Turns a CSV file into a sheet without changing what it says: codes keep their zeros, dates are
//! read in one order down a column, and whatever doesn't fit its column's kind stays as text.

use std::collections::BTreeMap;

use super::date::{self, Order};
use super::delimited;
use super::refs::{MAX_COLS, MAX_ROWS, Pos};
use super::sheet::{Cell, Sheet, Style};
use super::value::{self, Format, Value, grouped};
use super::xlsx;

/// The largest file read, in bytes.
pub const BYTE_LIMIT: u64 = 50 << 20;
/// The most cells a file may fill, counting the empty ones before a row's last value.
pub const CELL_LIMIT: usize = 5_000_000;
/// How much of a file tells what separates its values.
const HEAD: usize = 64 << 10;
/// In the order preferred when several fit. Values such as `1,5` put commas in files that
/// semicolons separate.
pub const SEPARATORS: [(char, &str); 4] = [
    ('\t', "Tab"),
    (';', "Semicolon"),
    (',', "Comma"),
    ('|', "Vertical Bar"),
];

/// How the bytes of a file were read as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Unicode,
    /// Unicode with parts that couldn't be read.
    Damaged,
    /// Not Unicode, so taken for the text older Windows programs write.
    Windows,
}

/// What Windows-1252 has where Latin-1 has control characters.
const WINDOWS: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

pub fn decode(bytes: &[u8]) -> Result<(String, Encoding), String> {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units = rest.as_chunks::<2>().0.iter().map(|b| unit(*b));
        let text: String = char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
        let encoding = if rest.len() % 2 == 1 || text.contains(char::REPLACEMENT_CHARACTER) {
            Encoding::Damaged
        } else {
            Encoding::Unicode
        };
        (text, encoding)
    };
    if xlsx::is_zip(bytes) {
        return Err(
            "This looks like an Excel or Numbers file. Export it from there as CSV to add it here. \
             Import… makes a new table of an Excel file."
                .into(),
        );
    }
    if bytes.starts_with(b"\xD0\xCF\x11\xE0") {
        return Err(
            "This looks like an old Excel file, or one with a password. Save it as .xlsx without \
             a password, then import that."
                .into(),
        );
    }
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        wide(rest, u16::from_le_bytes)
    } else if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        wide(rest, u16::from_be_bytes)
    } else if bytes.contains(&0) || bytes.starts_with(b"%PDF") {
        return Err("This isn’t a text file, so there are no rows to read.".into());
    } else {
        match std::str::from_utf8(bytes) {
            Ok(text) => (text.to_string(), Encoding::Unicode),
            Err(_) => {
                let text = String::from_utf8_lossy(bytes);
                let lost = text.matches(char::REPLACEMENT_CHARACTER).count();
                let read = text.chars().filter(|c| !c.is_ascii()).count() - lost;
                if read > lost {
                    (text.into_owned(), Encoding::Damaged)
                } else {
                    let char = |&b: &u8| match b {
                        0x80..=0x9F => WINDOWS[usize::from(b - 0x80)],
                        _ => char::from(b),
                    };
                    (bytes.iter().map(char).collect(), Encoding::Windows)
                }
            }
        }
    };
    if text.trim_start_matches('\u{feff}').trim().is_empty() {
        return Err("The file is empty.".into());
    }
    Ok((text, encoding))
}

/// What separates the values: the one that gives the most rows the same number of them.
fn separator(text: &str) -> char {
    let mut end = text.len().min(HEAD);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut head = &text[..end];
    if end < text.len()
        && let Some(line) = head.rfind('\n')
    {
        head = &head[..line];
    }
    let mut best = (0, ',');
    for (sep, _) in SEPARATORS {
        let mut widths = BTreeMap::new();
        let rows = delimited::read(head, sep);
        for row in &rows {
            *widths.entry(row.len()).or_insert(0) += 1;
        }
        widths.remove(&1);
        let share = widths.values().max().map_or(0, |n| n * 1000 / rows.len());
        if share > best.0 {
            best = (share, sep);
        }
    }
    best.1
}

/// What a column holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Each value is read by itself, as if typed.
    Auto,
    Text,
    Number,
    /// Numbers with the point and comma the other way round, such as `1.234,56`.
    CommaNumber,
    Date(Order),
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Text,
        Self::Number,
        Self::CommaNumber,
        Self::Date(Order::Day),
        Self::Date(Order::Month),
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Text => "Text",
            Self::Number => "Number",
            Self::CommaNumber => "Number, 1.234,56",
            Self::Date(Order::Day) => "Date, Day First",
            Self::Date(Order::Month) => "Date, Month First",
        }
    }

    /// The cell for a value, or `None` when the value isn't of this kind.
    fn cell(self, raw: &str, dates: Order) -> Option<Cell> {
        match self {
            Self::Text => Some(verbatim(raw)),
            Self::Number => number(raw.trim()),
            Self::CommaNumber => number(&swapped(raw.trim())),
            Self::Date(order) => read_date(raw, order),
            Self::Auto => Some(
                if is_code(raw) {
                    None
                } else {
                    read_date(raw, dates).or_else(|| match value::parse_literal(raw) {
                        // One that only fits the other order.
                        (_, Format::Date) | (Value::Text(_), _) => None,
                        (_, format) => Some(shown_as(raw, format)),
                    })
                }
                .unwrap_or_else(|| plain(raw)),
            ),
        }
    }
}

fn shown_as(input: &str, format: Format) -> Cell {
    Cell {
        input: input.into(),
        style: Style {
            format,
            ..Style::default()
        },
    }
}

fn verbatim(raw: &str) -> Cell {
    shown_as(raw, Format::Text)
}

/// Text, marked as such only if it would mean something else otherwise.
fn plain(raw: &str) -> Cell {
    let means_itself = !raw.starts_with('=')
        && matches!(value::parse_literal(raw), (Value::Text(t), _) if *t == *raw);
    shown_as(
        raw,
        if means_itself {
            Format::Auto
        } else {
            Format::Text
        },
    )
}

/// Digits that name something rather than count it, and lose some of themselves as a number:
/// `00123`, `+8801712345678`, card numbers, and product codes such as `12E5`.
pub fn is_code(raw: &str) -> bool {
    let s = raw.trim();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(rest) = s.strip_prefix('+') {
        return rest.len() >= 7 && digits(rest);
    }
    if let Some((a, b)) = s.split_once(['e', 'E']) {
        return digits(a) && digits(b);
    }
    digits(s) && ((s.len() > 1 && s.starts_with('0')) || s.len() > 10)
}

/// A number, an amount or a percentage. Accounts write negative ones as `(12.50)`.
fn number(s: &str) -> Option<Cell> {
    let inner = s.strip_prefix('(').and_then(|s| s.strip_suffix(')'));
    let input = match inner {
        Some(inner) if !inner.contains('-') => format!("-{inner}"),
        _ => s.to_string(),
    };
    // `0,125` is a fraction with a comma, not a hundred and twenty-five.
    let digits = input.trim_start_matches(|c: char| !c.is_ascii_digit());
    if digits.starts_with("0,") {
        return None;
    }
    match value::parse_literal(&input) {
        (Value::Num(_), Format::Date) => None,
        (Value::Num(_), format) => Some(shown_as(&input, format)),
        _ => None,
    }
}

/// `1.234,56` and `1 234,56` as `1,234.56`.
fn swapped(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let digit = |i: Option<usize>| {
        i.and_then(|i| chars.get(i))
            .is_some_and(char::is_ascii_digit)
    };
    (chars.iter().enumerate())
        .map(|(i, c)| match c {
            '.' => ',',
            ',' => '.',
            ' ' | '\u{a0}' | '\u{202f}' if digit(i.checked_sub(1)) && digit(Some(i + 1)) => ',',
            '\u{a0}' | '\u{202f}' => ' ',
            c => *c,
        })
        .collect()
}

fn read_date(raw: &str, order: Order) -> Option<Cell> {
    let input = date::ordered(raw, order)?;
    Some(shown_as(&input, Format::Date))
}

/// `="00123"`, which some programs write to keep the zeros, without what is around it.
fn unwrapped(raw: &str) -> Option<&str> {
    let inner = raw.strip_prefix("=\"")?.strip_suffix('"')?;
    (!inner.contains('"')).then_some(inner)
}

/// A column as it will be imported.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub kind: Kind,
    /// How many values aren't of that kind and stay as text, and the row of the first.
    pub misfits: usize,
    pub first: usize,
    /// Its dates could have either the day or the month first, and nothing in them tells.
    pub is_unsure: bool,
}

/// A file being imported, and the choices made about it.
pub struct Plan {
    text: String,
    pub encoding: Encoding,
    pub separator: char,
    /// The first row names the columns.
    pub header: bool,
    pub columns: Vec<Column>,
    /// The kinds chosen by hand.
    chosen: BTreeMap<usize, Kind>,
    rows: Vec<Vec<String>>,
    /// The row where a quote starts that nothing ends.
    pub unclosed: Option<usize>,
    /// How to read dates that fit both ways.
    dates: Order,
}

impl Plan {
    pub fn new(bytes: &[u8], dates: Order) -> Result<Self, String> {
        let (mut text, encoding) = decode(bytes)?;
        // Excel's own note of the separator, on a line above the rows.
        let mut named = None;
        let first = text.trim_start_matches('\u{feff}').lines().next();
        if let Some(line) = first
            && let Some(rest) = line.strip_prefix("sep=")
            && let (Some(sep), None) = (rest.chars().next(), rest.chars().nth(1))
            && SEPARATORS.iter().any(|(s, _)| *s == sep)
        {
            named = Some(sep);
            text = (text.split_once('\n')).map_or_else(String::new, |(_, rest)| rest.into());
        }
        let mut plan = Self {
            separator: named.unwrap_or_else(|| separator(&text)),
            text,
            encoding,
            header: true,
            columns: Vec::new(),
            chosen: BTreeMap::new(),
            rows: Vec::new(),
            unclosed: None,
            dates,
        };
        plan.split(plan.separator)?;
        Ok(plan)
    }

    /// Splits the file again. Without room for the result, everything stays as it was.
    pub fn split(&mut self, separator: char) -> Result<(), String> {
        let count = |n: u32| grouped(f64::from(n), 0);
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut cells = 0;
        // Checked value by value: a small file of separators alone stands for a great many cells.
        let unclosed = delimited::each(&self.text, separator, |r, c, value| {
            let value = match unwrapped(&value) {
                // Marked as text by its zeros or its column.
                Some(inner) => inner.to_string(),
                None => value,
            };
            if value.is_empty() {
                return Ok(());
            }
            if r >= MAX_ROWS as usize {
                return Err(format!(
                    "The file has more than {} rows, which is all a sheet holds. Split it into \
                     smaller files.",
                    count(MAX_ROWS)
                ));
            }
            if c >= MAX_COLS as usize {
                return Err(format!(
                    "That makes more than {} columns, which is all a sheet holds.",
                    count(MAX_COLS)
                ));
            }
            if r >= rows.len() {
                rows.resize_with(r + 1, Vec::new);
            }
            let row = &mut rows[r];
            cells += c + 1 - row.len();
            if cells > CELL_LIMIT {
                return Err(format!(
                    "The file has more than {} cells. Split it into smaller files.",
                    count(CELL_LIMIT as u32)
                ));
            }
            row.resize_with(c, String::new);
            row.push(value);
            Ok(())
        })?;
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        if rows.is_empty() {
            return Err("The file has no values.".into());
        }
        self.separator = separator;
        self.unclosed = unclosed;
        self.rows = rows;
        self.chosen.clear();
        self.columns = vec![
            Column {
                kind: Kind::Auto,
                misfits: 0,
                first: 0,
                is_unsure: false,
            };
            width
        ];
        self.header = true;
        self.guess();
        self.header = self.has_header();
        if !self.header {
            self.guess();
        }
        Ok(())
    }

    pub fn set_header(&mut self, header: bool) {
        self.header = header;
        self.guess();
    }

    pub fn choose(&mut self, col: usize, kind: Kind) {
        self.chosen.insert(col, kind);
        self.columns[col] = self.column(col);
    }

    /// Goes back to the kind the values suggest.
    pub fn unchoose(&mut self, col: usize) {
        self.chosen.remove(&col);
        self.columns[col] = self.column(col);
    }

    /// Rows below the headings.
    pub fn count(&self) -> usize {
        self.rows.len() - usize::from(self.header)
    }

    fn guess(&mut self) {
        self.columns = (0..self.columns.len()).map(|c| self.column(c)).collect();
    }

    /// The values under the heading that say something, with their rows.
    fn values(&self, col: usize) -> impl Iterator<Item = (usize, &str)> {
        (self.rows.iter().enumerate())
            .skip(usize::from(self.header))
            .filter_map(move |(r, row)| Some((r, row.get(col)?.as_str())))
            .filter(|(_, v)| !v.trim().is_empty())
    }

    /// Finds the kind of a column, unless it was chosen, and what doesn't fit it.
    fn column(&self, col: usize) -> Column {
        let kind = match self.chosen.get(&col) {
            Some(kind) => *kind,
            None => self.kind_of(col),
        };
        let mut misfits = (self.values(col))
            .filter(|(_, v)| kind.cell(v, self.dates).is_none())
            .map(|(r, _)| r);
        let first = misfits.next();
        let is_unsure = matches!(kind, Kind::Date(_)) && !self.chosen.contains_key(&col) && {
            let read = |v, order| date::ordered(v, order);
            let mut differ = false;
            let both = self.values(col).all(|(_, v)| {
                let (day, month) = (read(v, Order::Day), read(v, Order::Month));
                differ |= day != month;
                day.is_some() == month.is_some()
            });
            both && differ
        };
        Column {
            kind,
            misfits: misfits.count() + usize::from(first.is_some()),
            first: first.unwrap_or(0),
            is_unsure,
        }
    }

    fn kind_of(&self, col: usize) -> Kind {
        let (mut all, mut codes, mut digits) = (0, 0, 0);
        let (mut point, mut comma, mut day, mut month) = (0, 0, 0, 0);
        // Whether some date is written in numbers with the year last.
        let mut turns = false;
        for (_, v) in self.values(col) {
            all += 1;
            codes += usize::from(is_code(v));
            let plain = v.trim().trim_start_matches('+');
            digits += usize::from(plain.bytes().all(|b| b.is_ascii_digit()));
            point += usize::from(Kind::Number.cell(v, self.dates).is_some());
            comma += usize::from(Kind::CommaNumber.cell(v, self.dates).is_some());
            let (d, m) = (date::ordered(v, Order::Day), date::ordered(v, Order::Month));
            turns |= d != m;
            day += usize::from(d.is_some());
            month += usize::from(m.is_some());
        }
        // A few values such as `n/a` don't change what a column is.
        let mostly = |n: usize| all > 0 && n * 5 >= all * 4;
        if codes > 0 && codes.max(digits) == all {
            Kind::Text
        } else if codes > 0 {
            Kind::Auto
        } else if turns && mostly(day.max(month)) {
            Kind::Date(match day.cmp(&month) {
                std::cmp::Ordering::Greater => Order::Day,
                std::cmp::Ordering::Less => Order::Month,
                std::cmp::Ordering::Equal => self.dates,
            })
        } else if mostly(comma) && comma > point {
            Kind::CommaNumber
        } else if mostly(point) {
            // `1,234` alone could be either. Files separated by semicolons come from where the
            // comma is the decimal point.
            let is_mixed = self.separator == ';'
                && comma == point
                && self.values(col).any(|(_, v)| v.contains([',', '.']));
            if is_mixed {
                Kind::CommaNumber
            } else {
                Kind::Number
            }
        } else {
            Kind::Auto
        }
    }

    /// Whether the first row names the columns: nothing in it is a value, or something stands
    /// over values of another kind.
    fn has_header(&self) -> bool {
        let is_year = |v: &str| v.len() == 4 && (v.starts_with("19") || v.starts_with("20"));
        let is_value = |v: &str| {
            let v = v.trim();
            !is_year(v) && (is_code(v) || !matches!(value::parse_literal(v).0, Value::Text(_)))
        };
        let heads: Vec<(usize, &String)> = (self.rows[0].iter().enumerate())
            .filter(|(_, v)| !v.trim().is_empty())
            .collect();
        self.rows.len() > 1
            && (heads.iter().all(|(_, v)| !is_value(v))
                || (heads.iter()).any(|(c, v)| {
                    (self.columns.get(*c)).is_some_and(|c| c.kind != Kind::Auto) && !is_value(v)
                }))
    }

    /// The first rows, up to `limit` of them, as a sheet.
    pub fn sheet(&self, limit: usize) -> Sheet {
        let mut sheet = Sheet::default();
        sheet.header = self.header;
        // From the last row up, so the sheet grows to its full size at once.
        for (r, row) in self.rows.iter().enumerate().take(limit).rev() {
            for (c, raw) in row.iter().enumerate().filter(|(_, v)| !v.is_empty()) {
                let kind = if self.header && r == 0 {
                    Kind::Auto
                } else {
                    self.columns[c].kind
                };
                let cell = kind.cell(raw, self.dates).unwrap_or_else(|| plain(raw));
                sheet.put(Pos::new(c as u32, r as u32), cell);
            }
        }
        sheet
    }

    /// What the file says in a cell.
    pub fn raw(&self, row: usize, col: usize) -> &str {
        self.rows
            .get(row)
            .and_then(|r| r.get(col))
            .map_or("", String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Calc;

    fn plan(text: &str) -> Plan {
        Plan::new(text.as_bytes(), Order::Month).unwrap()
    }

    fn kinds(plan: &Plan) -> Vec<Kind> {
        plan.columns.iter().map(|c| c.kind).collect()
    }

    /// The cells as shown, a row to a line.
    fn shown(plan: &Plan) -> Vec<String> {
        let sheet = plan.sheet(usize::MAX);
        let mut calc = Calc::default();
        calc.run(&[("", &sheet)], 0.0);
        let (cols, rows) = sheet.used();
        (0..rows)
            .map(|r| {
                (0..cols)
                    .map(|c| calc.on(0).display(&sheet, Pos::new(c, r)))
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect()
    }

    #[test]
    fn codes_keep_every_digit() {
        let p = plan(
            "Zip,Phone,Card,SKU,Qty\n00123,+8801712345678,4111111111111111,12E5,5\n\
             10456,01712345678,5500000000000004,7E10,12\n",
        );
        use Kind::{Number, Text};
        assert_eq!(kinds(&p), [Text, Text, Text, Text, Number]);
        assert_eq!(
            shown(&p)[1..],
            [
                "00123|+8801712345678|4111111111111111|12E5|5",
                "10456|01712345678|5500000000000004|7E10|12"
            ]
        );
        // Among amounts, only the code itself stays text.
        let p = plan("Paid\n4.50\n007\n$12\n");
        assert_eq!(kinds(&p), [Kind::Auto]);
        assert_eq!(shown(&p), ["Paid", "4.5", "007", "$12.00"]);
        // Excel's way to keep the zeros.
        assert_eq!(shown(&plan("Id,N\n=\"007\",1\n"))[1], "007|1");
        // Chosen by hand, a number is a number.
        let mut p = plan("Id\n007\n");
        p.choose(0, Kind::Number);
        assert_eq!(shown(&p)[1], "7");
    }

    #[test]
    fn nothing_in_a_file_runs_as_a_formula() {
        for kind in Kind::ALL {
            let mut p = plan("=1+1,b\n=SUM(B2:B3),1\n'x,2\n");
            p.choose(0, kind);
            let sheet = p.sheet(usize::MAX);
            assert!(sheet.cells().values().all(|c| !c.is_formula()), "{kind:?}");
            assert_eq!(shown(&p), ["=1+1|b", "=SUM(B2:B3)|1", "'x|2"], "{kind:?}");
        }
    }

    #[test]
    fn a_column_of_dates_is_read_in_one_order() {
        let day = Kind::Date(Order::Day);
        // The 25th tells for the whole column, whatever the region.
        let p = plan("Due\n5/4/2026\n25/12/2026\n");
        assert_eq!((kinds(&p), p.columns[0].is_unsure), (vec![day], false));
        assert_eq!(shown(&p), ["Due", "Apr 5, 2026", "Dec 25, 2026"]);
        // Nothing tells, so the region decides and it says so.
        let mut p = plan("Due\n5/4/2026\n6/4/2026\n");
        assert_eq!(kinds(&p), [Kind::Date(Order::Month)]);
        assert!(p.columns[0].is_unsure);
        p.choose(0, day);
        assert!(!p.columns[0].is_unsure);
        assert_eq!(shown(&p)[1..], ["Apr 5, 2026", "Apr 6, 2026"]);
        // The same day and month read the same.
        assert!(!plan("Due\n4/4/2026\n").columns[0].is_unsure);
        // One that only fits the other order isn't turned around.
        let p = plan("Due\n25.12.2026\n26.12.2026\n27.12.26\n28.12.2026\n12.31.2026\n");
        let c = &p.columns[0];
        assert_eq!((c.kind, c.misfits, c.first), (day, 1, 5));
        assert_eq!(
            shown(&p)[3..],
            ["Dec 27, 2026", "Dec 28, 2026", "12.31.2026"]
        );
        assert_eq!(kinds(&plan("Due\n2026-04-05\n")), [Kind::Auto]);
        assert_eq!(shown(&plan("Due\n2026-04-05\n"))[1], "Apr 5, 2026");
    }

    #[test]
    fn numbers_with_a_decimal_comma_are_recognised() {
        let p = plan("Name;Sum\nTea;1.234,56\nCake;12,5\n");
        assert_eq!((p.separator, kinds(&p)[1]), (';', Kind::CommaNumber));
        assert_eq!(shown(&p)[1..], ["Tea|1,234.56", "Cake|12.5"]);
        // Alone this could be either; the semicolons tell.
        assert_eq!(shown(&plan("A;B\nx;1,234\n"))[1], "x|1.234");
        assert_eq!(shown(&plan("A,B\nx,\"1,234\"\n"))[1], "x|1,234");
        assert_eq!(shown(&plan("A,B\nx,\"0,125\"\n"))[1], "x|0.125");
        assert_eq!(shown(&plan("A;B\nx;0.125\n"))[1], "x|0.125");
        let p = plan("A;B\nx;1\u{202f}234,50\u{a0}€\ny;-3,00 €\n");
        assert_eq!(shown(&p)[1..], ["x|€1,234.50", "y|-€3.00"]);
        // Accounts put what is owed in brackets.
        assert_eq!(
            shown(&plan("Net\n(12.50)\n\"($1,200)\"\n"))[1..],
            ["-12.5", "-$1,200.00"]
        );
    }

    #[test]
    fn what_does_not_fit_its_column_stays_as_it_is() {
        let p = plan("N\n1\n2\nn/a\n3\n\n4\n");
        let c = &p.columns[0];
        assert_eq!((c.kind, c.misfits, c.first), (Kind::Number, 1, 3));
        assert_eq!(shown(&p), ["N", "1", "2", "n/a", "3", "", "4"]);
        let mut p = plan("N\nx\n5\n");
        assert_eq!(kinds(&p), [Kind::Auto]);
        p.choose(0, Kind::Date(Order::Day));
        assert_eq!((p.columns[0].misfits, p.columns[0].first), (2, 1));
        // As text, though it looks like a number.
        assert_eq!(p.sheet(9).style(Pos::new(0, 2)).format, Format::Text);
    }

    #[test]
    fn the_separator_is_found() {
        for (text, sep, cols) in [
            ("a,b,c\n1,2,3\n", ',', 3),
            ("a;b\n1,5;2,5\n3,5;4,5\n", ';', 2),
            ("a\tb\nx, y\tz\n", '\t', 2),
            ("a|b\n1|2\n", '|', 2),
            ("a,b\n\"x;y;z\",2\n", ',', 2),
            ("sep=;\r\na;b\r\n1;2\r\n", ';', 2),
            ("\u{feff}sep=,\na,b\n", ',', 2),
            ("one\ntwo\n", ',', 1),
        ] {
            let p = plan(text);
            assert_eq!((p.separator, p.columns.len()), (sep, cols), "{text:?}");
        }
        let mut p = plan("a,b;c\n1,2;3\n");
        p.choose(0, Kind::Text);
        p.split(',').unwrap();
        assert_eq!(shown(&p), ["a|b;c", "1|2;3"]);
    }

    #[test]
    fn headings_are_told_from_values() {
        for (text, header) in [
            ("Name,Paid\nSam,5\n", true),
            ("Name,City\nSam,Rome\n", true),
            ("Name,2025,2026\nSam,5,6\n", true),
            ("Sam,5\nAlex,6\n", false),
            ("1,2\n3,4\n", false),
            ("Name,Paid\n", false),
        ] {
            assert_eq!(plan(text).header, header, "{text:?}");
        }
        let mut p = plan("Sam,5\nAlex,6\n");
        assert_eq!(p.count(), 2);
        p.set_header(true);
        assert_eq!((p.count(), p.sheet(9).header), (1, true));
    }

    #[test]
    fn every_usual_encoding_is_read() {
        let utf16 = |unit: fn(u16) -> [u8; 2], mark: [u8; 2]| {
            let text = "Naïve\tচা\n1\t2\n".encode_utf16().flat_map(unit);
            mark.into_iter().chain(text).collect::<Vec<u8>>()
        };
        for bytes in [
            utf16(u16::to_le_bytes, [0xFF, 0xFE]),
            utf16(u16::to_be_bytes, [0xFE, 0xFF]),
        ] {
            let p = Plan::new(&bytes, Order::Month).unwrap();
            assert_eq!((p.raw(0, 0), p.raw(0, 1)), ("Naïve", "চা"));
            assert_eq!(p.encoding, Encoding::Unicode);
        }
        let p = Plan::new(b"Caf\xE9,\x80 5\n", Order::Month).unwrap();
        assert_eq!((p.raw(0, 0), p.raw(0, 1)), ("Café", "€ 5"));
        assert_eq!(p.encoding, Encoding::Windows);
        // One bad byte doesn't garble the rest.
        let mut bytes = "চা,কফি\n".as_bytes().to_vec();
        bytes.push(0xE9);
        let p = Plan::new(&bytes, Order::Month).unwrap();
        assert_eq!((p.raw(0, 1), p.encoding), ("কফি", Encoding::Damaged));
    }

    #[test]
    fn files_that_cannot_be_read_say_why() {
        let trouble = |bytes: &[u8]| Plan::new(bytes, Order::Month).err().unwrap();
        assert!(trouble(b"PK\x03\x04rest").contains("Export it from there"));
        assert!(trouble(b"\xD0\xCF\x11\xE0rest").contains("a password"));
        assert!(trouble(b"a\0b").contains("isn’t a text file"));
        assert!(trouble(b"").contains("empty"));
        assert!(trouble(b"\xEF\xBB\xBF \n").contains("empty"));
        assert!(trouble(b"sep=;\n").contains("no values"));
        assert!(trouble(b",,\n,,\n").contains("no values"));
        let tall = "1\n".repeat(MAX_ROWS as usize + 1);
        assert!(trouble(tall.as_bytes()).contains("more than 100,000 rows"));
        let wide = "1,".repeat(MAX_COLS as usize) + "1";
        assert!(trouble(wide.as_bytes()).contains("more than 702 columns"));
        let sparse = (",".repeat(701) + "x\n").repeat(CELL_LIMIT / 702 + 1);
        assert!(trouble(sparse.as_bytes()).contains("more than 5,000,000 cells"));
        // A separator that makes too many columns leaves things as they were.
        let mut p = plan(&format!("a;b\n{};1\n", "x,".repeat(800)));
        assert!(p.split(',').is_err());
        assert_eq!((p.separator, p.columns.len()), (';', 2));
        assert_eq!(plan("a,b\n1,\"2\n3,4\n").unclosed, Some(1));
        assert_eq!(plan("a,b\n1,\"2\"\n").unclosed, None);
    }

    #[test]
    fn separators_and_blank_lines_alone_take_no_room() {
        let p = plan(&format!(
            "a,b\n1,2{}{}",
            ",".repeat(2_000_000),
            "\n".repeat(2_000_000)
        ));
        assert_eq!((p.rows.len(), p.columns.len()), (2, 2));
        assert!(p.rows.iter().all(|r| r.capacity() < 10));
    }

    #[test]
    fn rows_may_differ_in_length_and_end_blank() {
        let p = plan("a,b\n1\n1,2,3\n,,,,\n\n");
        assert_eq!((p.count(), p.columns.len()), (2, 3));
        assert_eq!(shown(&p), ["a|b|", "1||", "1|2|3"]);
    }
}
