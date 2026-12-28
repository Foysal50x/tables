//! Totals for each category of a column, as a sheet of ordinary formulas that follow the rows.

use super::col_name;
use super::paste;
use super::refs::{Pos, Rect, quoted};
use super::sheet::{Results, Sheet};
use super::value::{self, Format, Value};

/// The most categories one sheet is made for. Each has a formula that reads two whole columns.
pub const CATEGORY_LIMIT: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Sum,
    Average,
    Count,
}

impl How {
    pub const ALL: [Self; 3] = [Self::Sum, Self::Average, Self::Count];

    pub fn name(self) -> &'static str {
        match self {
            Self::Sum => "Sum",
            Self::Average => "Average",
            Self::Count => "Count",
        }
    }
}

/// What to work out, from which columns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask {
    pub how: How,
    pub number: u32,
    pub category: u32,
}

pub struct Summary {
    /// The sheet to add, with its headings kept in view.
    pub sheet: Sheet,
    pub count: usize,
    /// Rows with no category, or an error for one.
    pub without: usize,
    /// Categories a formula can't look for, such as `5*`, where `*` stands for anything.
    pub unfit: usize,
    /// Amounts in more than one currency would be added up.
    pub is_mixed: bool,
}

/// The rows below the headings, without a total that closes them.
fn rows(sheet: &Sheet, results: &Results, ask: Ask) -> (u32, u32) {
    let (_, end) = sheet.used();
    let is_text = |row| matches!(results.value(Pos::new(ask.number, row)), Value::Text(_));
    let is_number = |row| matches!(results.value(Pos::new(ask.number, row)), Value::Num(_));
    let has_heading = sheet.header || (is_text(0) && is_number(1));
    let last = (0..end)
        .rev()
        .find(|row| !sheet.input(Pos::new(ask.number, *row)).is_empty());
    let end = match last {
        Some(row) if sheet.closes(Pos::new(ask.number, row)) => row,
        _ => end,
    };
    (u32::from(has_heading), end)
}

/// What a formula compares with to find a category whose label is in `cell`.
fn criterion(category: &Value, cell: &str) -> Option<String> {
    let Value::Text(text) = category else {
        return Some(cell.into());
    };
    let is_literal = matches!(value::parse_literal(text).0, Value::Text(t) if t == *text);
    if !is_literal || text.contains(['*', '?']) {
        return None;
    }
    // Text that starts like a comparison is one, unless it is told to equal it.
    Some(if text.starts_with(['<', '>', '=']) {
        format!("\"=\"&{cell}")
    } else {
        cell.into()
    })
}

/// The columns most likely meant when the cell at `at` is active.
pub fn likely(sheet: &Sheet, results: &Results, at: u32) -> Ask {
    let cols = sheet.used().0;
    // A look at the first rows is enough to tell numbers from names.
    let most = |col: u32, is: fn(&Value, Format) -> bool| {
        let first = u32::from(sheet.header);
        let seen: Vec<_> = (results.values())
            .range(Pos::new(col, first)..=Pos::new(col, first + 50))
            .map(|(_, c)| c)
            .collect();
        seen.iter().filter(|c| is(&c.value, c.format)).count() * 2 > seen.len()
    };
    let is_number = |col| most(col, |v, f| matches!(v, Value::Num(_)) && f != Format::Date);
    let is_name = |col| most(col, |v, _| matches!(v, Value::Text(_)));
    let number = Some(at)
        .filter(|c| is_number(*c))
        .or_else(|| (0..cols).find(|c| is_number(*c)));
    let category = Some(at)
        .filter(|c| Some(*c) != number)
        .or_else(|| (0..cols).find(|c| is_name(*c)))
        .or_else(|| (0..cols).find(|c| Some(*c) != number))
        .unwrap_or(0);
    Ask {
        how: if number.is_some() {
            How::Sum
        } else {
            How::Count
        },
        number: number.unwrap_or(category),
        category,
    }
}

/// `name` is what `sheet` is called.
pub fn summarize(
    name: &str,
    sheet: &Sheet,
    results: &Results,
    ask: Ask,
) -> Result<Summary, String> {
    let (first, end) = rows(sheet, results, ask);
    let mut found: Vec<(Value, u32)> = Vec::new();
    let mut without = 0;
    for row in first..end {
        let (category, number) = (Pos::new(ask.category, row), Pos::new(ask.number, row));
        match results.value(category) {
            Value::Text(t) if t.trim().is_empty() => {}
            v @ (Value::Text(_) | Value::Num(_) | Value::Bool(_)) => {
                found.push((v, row));
                continue;
            }
            _ => {}
        }
        without += usize::from(results.value(number) != Value::Empty);
    }
    // Equal the way the formulas see it, and with the first of each to show.
    found.sort_by(|(a, i), (b, j)| a.compare(b).then(i.cmp(j)));
    found.dedup_by(|(a, _), (b, _)| a.compare(b).is_eq());
    if found.is_empty() {
        return Err("There are no categories in that column.".into());
    }
    if found.len() > CATEGORY_LIMIT {
        return Err(format!(
            "That makes {} categories. A summary can have {CATEGORY_LIMIT}.",
            value::grouped(found.len() as f64, 0)
        ));
    }

    let mut out = Sheet::default();
    out.header = true;
    let bold = |out: &mut Sheet, p: Pos| {
        let mut cell = out.cell(p).cloned().unwrap_or_default();
        cell.style.bold = true;
        out.put(p, cell);
    };
    let heading = |col: u32| {
        let shown = results.display(sheet, Pos::new(col, 0));
        match shown.trim() {
            s if first == 1 && !s.is_empty() => s.to_string(),
            _ => format!("Column {}", col_name(col)),
        }
    };
    let result = match ask.how {
        How::Count => "Count".into(),
        how => format!("{} of {}", how.name(), heading(ask.number)),
    };
    for (col, head) in [heading(ask.category), result].into_iter().enumerate() {
        let p = Pos::new(col as u32, 0);
        out.enter(p, &value::text_input(head, Format::Auto));
        bold(&mut out, p);
    }
    let whole = |col: u32| format!("{}!{1}:{1}", quoted(name), col_name(col));
    let (categories, numbers) = (whole(ask.category), whole(ask.number));
    let mut row = 1;
    let mut unfit = 0;
    for (category, from) in &found {
        let label = Pos::new(0, row);
        let Some(like) = criterion(category, &label.to_string()) else {
            unfit += 1;
            continue;
        };
        let at = Pos::new(ask.category, *from);
        let cell = sheet.cell(at).cloned().unwrap_or_default();
        out.put(label, paste::value_only(&cell, results.values().get(&at)));
        let formula = match ask.how {
            How::Sum => format!("=SUMIF({categories},{like},{numbers})"),
            How::Average => format!("=AVERAGEIF({categories},{like},{numbers})"),
            How::Count => format!("=COUNTIF({categories},{like})"),
        };
        out.enter(Pos::new(1, row), &formula);
        row += 1;
    }
    if ask.how != How::Average && row > 1 {
        out.enter(Pos::new(0, row), "Total");
        let all = Rect::new(Pos::new(1, 1), Pos::new(1, row - 1));
        out.enter(Pos::new(1, row), &format!("=SUM({all})"));
        bold(&mut out, Pos::new(0, row));
        bold(&mut out, Pos::new(1, row));
    }
    let mut monies: Vec<_> = (first..end)
        .filter_map(|row| results.money(Pos::new(ask.number, row)))
        .collect();
    monies.dedup();
    Ok(Summary {
        sheet: out,
        count: found.len() - unfit,
        without,
        unfit,
        is_mixed: ask.how != How::Count && monies.len() > 1,
    })
}

#[cfg(test)]
mod tests {
    use super::super::sheet::Calc;
    use super::*;

    fn sheet(text: &str) -> Sheet {
        let mut s = Sheet::default();
        for (r, line) in text.lines().enumerate() {
            for (c, input) in line.split('|').enumerate() {
                s.enter(Pos::new(c as u32, r as u32), input);
            }
        }
        s
    }

    fn summed(s: &Sheet, ask: Ask) -> (Summary, Vec<String>) {
        let mut calc = Calc::default();
        calc.run(&[("My Bank", s)], 0.0);
        let made = summarize("My Bank", s, calc.on(0), ask).unwrap();
        calc.run(&[("My Bank", s), ("By", &made.sheet)], 0.0);
        let rows = (0..made.sheet.used().1).map(|r| {
            let shown = |c| calc.on(1).display(&made.sheet, Pos::new(c, r));
            format!("{}|{}", shown(0), shown(1))
        });
        let rows = rows.collect();
        (made, rows)
    }

    const SUM: Ask = Ask {
        how: How::Sum,
        number: 1,
        category: 0,
    };

    #[test]
    fn each_category_is_summed_once_and_a_total_is_none() {
        let s = sheet("Kind|Paid\nTea|$3\nMilk|$2\ntea|$4\n|$9\nTotal|=SUM(B2:B5)");
        let (made, rows) = summed(&s, SUM);
        assert_eq!(
            rows,
            ["Kind|Sum of Paid", "Milk|$2.00", "Tea|$7.00", "Total|$9.00"]
        );
        assert_eq!((made.count, made.without, made.is_mixed), (2, 1, false));
        let (_, rows) = summed(
            &s,
            Ask {
                how: How::Average,
                ..SUM
            },
        );
        assert_eq!(rows[1..], ["Milk|$2.00", "Tea|$3.50"]);
        let (_, rows) = summed(
            &s,
            Ask {
                how: How::Count,
                ..SUM
            },
        );
        assert_eq!(rows[1..], ["Milk|1", "Tea|2", "Total|3"]);
    }

    #[test]
    fn categories_that_look_like_something_else_are_counted_right() {
        let s = sheet("Kind|Paid\n>5|1\n'=x|2\n9|4\n1/2/2026|8\nTRUE|16\nA*|32\nAB|64\n'007|128");
        let (made, rows) = summed(&s, SUM);
        let sums: Vec<_> = rows[1..].iter().map(String::as_str).collect();
        let want = [
            "9|4",
            "Jan 2, 2026|8",
            "=x|2",
            ">5|1",
            "AB|64",
            "TRUE|16",
            "Total|95",
        ];
        assert_eq!(sums, want);
        // `A*` would take AB's rows too, and '007 would be looked for as a number.
        assert_eq!((made.count, made.unfit), (6, 2));
    }
}
