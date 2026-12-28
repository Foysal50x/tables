//! What copied cells become when they are pasted without their formulas, or turned on their side.

use super::date;
use super::eval::Computed;
use super::parse;
use super::refs::{Pos, Rect};
use super::sheet::{Cell, Style};
use super::value::{self, Format, Value};

/// A cell with what it showed in place of its formula. Of its style it has only how the value is
/// written, which is part of reading it.
pub fn value_only(cell: &Cell, computed: Option<&Computed>) -> Cell {
    let mut style = Style {
        format: cell.style.format,
        decimals: cell.style.decimals,
        ..Style::default()
    };
    if !cell.is_formula() {
        let input = cell.input.clone();
        return Cell { input, style };
    }
    let Some(Computed { value, format }) = computed else {
        return Cell::default();
    };
    style.format = *format;
    let input = match value {
        Value::Num(n) => match date::civil(*n).filter(|_| *format == Format::Date) {
            Some((y, m, d)) if n.fract() == 0.0 && (1..=9999).contains(&y) => {
                format!("{y:04}-{m:02}-{d:02}")
            }
            _ => n.to_string(),
        },
        Value::Bool(_) => value::display(value, *format, None),
        // What an error or a sparkline shows is all that is left of it.
        _ => value::text_input(value::display(value, *format, None), *format),
    };
    Cell {
        input: input.into(),
        style,
    }
}

/// The place of a cell of `src` once `src` is turned on its side with its first cell at `to`.
pub fn turned(p: Pos, src: Rect, to: Pos) -> Pos {
    Pos::new(
        to.col + (p.row - src.min.row),
        to.row + (p.col - src.min.col),
    )
}

/// A formula of `src` as it reads there. It follows the copied cells it names, except by `$A$1`,
/// and goes on reading the others where they are: on the sheet `from`, when that is another.
pub fn turn_input(input: &str, src: Rect, to: Pos, from: Option<&str>) -> String {
    parse::rewrite(input, |r| {
        let reads = r.rect();
        let is_copied = r.sheet.is_none() && src.contains(reads.min) && src.contains(reads.max);
        if is_copied && !r.cells.is_fixed() {
            r.with(Some(r.cells.turned(|p| turned(p, src, to))))
        } else if r.sheet.is_none() && from.is_some() {
            Some(r.on(from))
        } else {
            Some(r.clone())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::sheet::{Calc, Sheet};
    use super::*;

    #[test]
    fn a_value_reads_as_its_formula_did() {
        for formula in [
            "=0.1+0.2",
            "=1/3",
            "=5%",
            "=\"$5\"&\"\"",
            "=\"=1+1\"&\"\"",
            "=\"007\"&\"\"",
            "=1=1",
            "=DATE(2026,4,5)",
            "=DATE(2026,4,5)+0.5",
            "=\"\"",
        ] {
            let mut s = Sheet::default();
            let at = Pos::new(0, 0);
            s.enter(at, formula);
            let run = |s: &Sheet| {
                let mut calc = Calc::default();
                calc.run(&[("", s)], 46_000.0);
                (calc.on(0).value(at), calc.on(0).display(s, at))
            };
            let mut calc = Calc::default();
            calc.run(&[("", &s)], 46_000.0);
            let before = run(&s);
            let pasted = value_only(s.cell(at).unwrap(), calc.on(0).values().get(&at));
            assert!(!pasted.is_formula(), "{formula}");
            s.put(at, pasted);
            let after = run(&s);
            assert_eq!(after.1, before.1, "{formula}");
            if before.1.is_empty() {
                continue;
            }
            assert_eq!(after.0, before.0, "{formula}");
        }
    }

    #[test]
    fn a_turned_formula_follows_the_copied_cells() {
        let src = Rect::new(Pos::new(0, 0), Pos::new(1, 3));
        let turn = |input: &str, from| turn_input(input, src, Pos::new(3, 5), from);
        assert_eq!(turn("=SUM(A2:A4)*B1", None), "=SUM(E6:G6)*D7");
        assert_eq!(turn("=$A2+$A$2+C9", None), "=E$6+$A$2+C9");
        assert_eq!(
            turn("=A2+$A$2+C9+Rates!A1", Some("My Costs")),
            "=E6+'My Costs'!$A$2+'My Costs'!C9+Rates!A1"
        );
        assert_eq!(turn("=SUM(A1:A9)+SUM(B:B)", None), "=SUM(A1:A9)+SUM(B:B)");
    }
}
