//! Sets of values for a few cells, to see what each would make of other cells before any is used.

use std::collections::BTreeSet;
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::parse;
use super::refs::{Gone, MAX_COLS, MAX_ROWS, Pos, Splice};
use super::sheet::{Calc, Cell, Results, Sheet};
use super::value::Value;

/// The most cells one sheet's scenarios can change, and the most they can compare.
pub const PLACE_LIMIT: usize = 12;
/// The most scenarios a sheet can have. The whole table is worked out for each.
pub const SCENARIO_LIMIT: usize = 8;
/// The longest name of one.
pub const NAME_LIMIT: usize = 60;
/// How many results are suggested.
const LIKELY: usize = 5;

/// A sheet's scenarios, which all change the same cells.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenarios {
    #[serde(with = "places")]
    pub cells: Vec<Pos>,
    /// The cells to compare.
    #[serde(with = "places")]
    pub results: Vec<Pos>,
    pub sets: Vec<Scenario>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub name: String,
    /// One for each of the cells, as typed.
    pub values: Vec<String>,
}

mod places {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::Pos;

    pub fn serialize<S: Serializer>(places: &[Pos], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(places.iter().map(|p| [p.col, p.row]))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Pos>, D::Error> {
        let places = Vec::<[u32; 2]>::deserialize(d)?;
        Ok(places.into_iter().map(|[c, r]| Pos::new(c, r)).collect())
    }
}

impl Scenarios {
    pub fn is_none(&self) -> bool {
        self.sets.is_empty()
    }

    pub fn is_sound(&self) -> bool {
        let are_places = |places: &[Pos]| {
            places.len() <= PLACE_LIMIT
                && places.iter().collect::<BTreeSet<_>>().len() == places.len()
                && (places.iter()).all(|p| p.col < MAX_COLS && p.row < MAX_ROWS)
        };
        let is_set = |s: &Scenario| {
            s.values.len() == self.cells.len()
                && !s.name.trim().is_empty()
                && s.name.chars().count() <= NAME_LIMIT
                // A formula would have to follow the cells it reads.
                && !s.values.iter().any(|v| v.starts_with('='))
        };
        !self.cells.is_empty()
            && !self.sets.is_empty()
            && self.sets.len() <= SCENARIO_LIMIT
            && are_places(&self.cells)
            && are_places(&self.results)
            && self.sets.iter().all(is_set)
    }

    pub fn spliced(&self, edit: Splice) -> Self {
        self.moved(|p| {
            edit.moved_pos(p)
                .filter(|p| p.col < MAX_COLS && p.row < MAX_ROWS)
        })
    }

    pub fn without(&self, gone: &Gone) -> Self {
        self.moved(|p| gone.moved(p.row).map(|row| Pos::new(p.col, row)))
    }

    /// The scenarios after cells moved. A cell that is gone takes its values with it, and the last
    /// one takes them all.
    fn moved(&self, to: impl Fn(Pos) -> Option<Pos>) -> Self {
        let cells: Vec<Option<Pos>> = self.cells.iter().map(|p| to(*p)).collect();
        if cells.iter().all(Option::is_none) {
            return Self::default();
        }
        let kept = |s: &Scenario| Scenario {
            name: s.name.clone(),
            values: (s.values.iter().zip(&cells))
                .filter(|(_, p)| p.is_some())
                .map(|(v, _)| v.clone())
                .collect(),
        };
        Self {
            sets: self.sets.iter().map(kept).collect(),
            results: self.results.iter().filter_map(|p| to(*p)).collect(),
            cells: cells.into_iter().flatten().collect(),
        }
    }
}

/// Puts a scenario's values in their cells, as typing them would.
pub fn fill(sheet: &mut Sheet, cells: &[Pos], values: &[String]) {
    for (p, value) in cells.iter().zip(values) {
        if sheet.input(*p) != value {
            sheet.enter(*p, value);
        }
    }
}

/// What a cell is called: the text left of it, or else above it.
pub fn name_of(results: &Results, p: Pos) -> Option<String> {
    let text = |q: Pos| match results.value(q) {
        Value::Text(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    };
    let left = (0..p.col).rev().find_map(|col| text(Pos::new(col, p.row)));
    left.or_else(|| {
        let above = results.values().range(Pos::new(p.col, 0)..p);
        above.rev().find_map(|(q, _)| text(*q))
    })
}

/// The formulas on sheet `k` that `cells` most likely are changed for: the ones that change with
/// them. Of more than a few, only those that no other of them reads.
pub fn likely_results(book: &[(&str, &Sheet)], k: usize, cells: &[Pos], now: f64) -> Vec<Pos> {
    let Some((name, sheet)) = book.get(k).copied() else {
        return Vec::new();
    };
    // Seeing which ones move takes no more than working the table out twice.
    let mut calc = Calc::default();
    calc.run(book, now);
    let before = calc.on(k).clone();
    let mut other = sheet.clone();
    for p in cells {
        let input = match before.value(*p) {
            Value::Num(n) => (n * 1.5 + 1.0).to_string(),
            Value::Empty => "1".into(),
            Value::Bool(b) => if b { "FALSE" } else { "TRUE" }.into(),
            _ => continue,
        };
        let style = sheet.style(*p);
        let input = Rc::from(input);
        other.put(*p, Cell { input, style });
    }
    let mut changed = book.to_vec();
    changed[k].1 = &other;
    calc.run(&changed, now);
    let after = calc.on(k);
    let moved: Vec<Pos> = (sheet.cells().iter())
        .filter(|(p, c)| c.is_formula() && before.value(**p) != after.value(**p))
        .map(|(p, _)| *p)
        .collect();

    let mut last: BTreeSet<Pos> = moved.iter().copied().collect();
    let wide = sheet.used().0;
    let read_from = if moved.len() > LIKELY {
        &moved[..]
    } else {
        &[]
    };
    for &p in read_from {
        for (link, _) in parse::references(sheet.input(p)) {
            if !link.is_within(name) {
                continue;
            }
            let r = link.rect();
            for col in r.min.col..=r.max.col.min(wide) {
                let column = Pos::new(col, r.min.row)..=Pos::new(col, r.max.row);
                let read: Vec<Pos> = last.range(column).copied().filter(|q| *q != p).collect();
                read.iter().for_each(|q| {
                    last.remove(q);
                });
            }
        }
    }
    let mut last: Vec<Pos> = last.into_iter().collect();
    last.sort_by_key(|p| (p.row, p.col));
    last.truncate(LIKELY);
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(name: &str) -> Pos {
        parse::references(&format!("={name}"))[0].0.rect().min
    }

    #[test]
    fn scenarios_follow_their_cells() {
        let all = Scenarios {
            cells: vec![pos("B2"), pos("B4")],
            results: vec![pos("B6")],
            sets: vec![Scenario {
                name: "High".into(),
                values: vec!["1".into(), "2".into()],
            }],
        };
        assert!(all.is_sound());
        let rows = |at, count| Splice {
            cols: false,
            at,
            count,
        };
        let more = all.spliced(rows(2, 3));
        assert_eq!(
            (&more.cells[..], more.results[0]),
            (&[pos("B2"), pos("B7")][..], pos("B9"))
        );
        let fewer = all.without(&Gone::new(&[1]));
        assert_eq!(
            (fewer.cells.clone(), &fewer.sets[0].values[..]),
            (vec![pos("B3")], &["2".to_string()][..])
        );
        assert!(fewer.is_sound());
        assert!(all.spliced(rows(0, -5)).is_none());
    }

    #[test]
    fn the_last_formulas_that_change_are_the_likely_results() {
        let mut s = Sheet::default();
        for (p, input) in [
            ("A1", "Rate"),
            ("B1", "5%"),
            ("B2", "100"),
            ("B3", "=B1*B2"),
            ("B4", "=B2+B3"),
            ("B5", "=B2*2"),
            ("C5", "=B1*12"),
            ("C6", "=B4*2"),
            ("C7", "=B4*3"),
            ("C8", "=C6+C7"),
        ] {
            s.enter(pos(p), input);
        }
        let book = [("One", &s)];
        assert_eq!(
            likely_results(&book, 0, &[pos("B1")], 0.0),
            [pos("C5"), pos("C8")]
        );
        // A few are all suggested, also where one reads another.
        for p in ["C6", "C7", "C8"] {
            s.enter(pos(p), "");
        }
        let book = [("One", &s)];
        let few = [pos("B3"), pos("B4"), pos("C5")];
        assert_eq!(likely_results(&book, 0, &[pos("B1")], 0.0), few);
        let mut calc = Calc::default();
        calc.run(&book, 0.0);
        assert_eq!(name_of(calc.on(0), pos("B1")).as_deref(), Some("Rate"));
        assert_eq!(name_of(calc.on(0), pos("B3")), None);
    }
}
