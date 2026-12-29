//! Formulas as Excel writes them.

use super::super::functions::FUNCTIONS;
use super::super::parse::{self, Expr, Tok, Token};
use super::super::value::ErrorKind;

/// Functions newer than the file format, which a file has to mark.
const NEWER: [&str; 8] = [
    "CONCAT", "IFNA", "IFS", "MAXIFS", "MINIFS", "SWITCH", "TEXTJOIN", "XLOOKUP",
];
/// What Excel must be given and `FUNCTIONS` lets out, always as the second argument.
const NEEDED: [(&str, &str); 5] = [
    ("CEILING", "1"),
    ("FLOOR", "1"),
    ("ROUND", "0"),
    ("ROUNDDOWN", "0"),
    ("ROUNDUP", "0"),
];
/// The longest formula Excel takes.
const LONGEST: usize = 8192;

/// Excel's for `input`, which starts with `=`, with each sheet by the name it has in the file.
/// `None` when Excel has no such formula: it opens a file with one it can't read as damaged.
pub fn to_excel(input: &str, names: &[(&str, String)]) -> Option<String> {
    if !is_known(&parse::parse(&input[1..]).ok()?) {
        return None;
    }
    let renamed = parse::rewrite(input, |link| {
        let name = names.iter().find(|(from, _)| link.names(from));
        Some(match name {
            Some((_, to)) => link.on(Some(to)),
            None => link.clone(),
        })
    });
    let body = &renamed[1..];
    let (tokens, _) = parse::tokenize(body);
    let mut out = String::with_capacity(body.len());
    let mut last = 0;
    // The functions being called, each with its number of commas. Plain brackets have no name.
    let mut calls: Vec<(&str, usize)> = Vec::new();
    for (i, Token { tok, span }) in tokens.iter().enumerate() {
        out.push_str(&body[last..span.start]);
        last = span.end;
        match tok {
            Tok::Name(name) => {
                if NEWER.contains(&name.as_str()) {
                    out.push_str("_xlfn.");
                }
                out.push_str(name);
                continue;
            }
            Tok::Open => {
                let name = match i.checked_sub(1).map(|i| &tokens[i].tok) {
                    Some(Tok::Name(name)) => name.as_str(),
                    _ => "",
                };
                calls.push((name, 0));
            }
            Tok::Comma => {
                if let Some((_, commas)) = calls.last_mut() {
                    *commas += 1;
                }
                // Some type a semicolon.
                out.push(',');
                continue;
            }
            Tok::Close => {
                if let Some((name, 0)) = calls.pop()
                    && let Some((_, value)) = NEEDED.iter().find(|(n, _)| *n == name)
                {
                    out.push(',');
                    out.push_str(value);
                }
            }
            _ => {}
        }
        out.push_str(&body[span.clone()]);
    }
    out.push_str(&body[last..]);
    (out.len() <= LONGEST).then_some(out)
}

/// Whether Excel has all that a formula calls, and takes what it is given.
fn is_known(e: &Expr) -> bool {
    match e {
        Expr::Num(_) | Expr::Str(_) | Expr::Bool(_) | Expr::Ref(_) | Expr::Missing => true,
        Expr::Err(kind) => !matches!(
            kind,
            ErrorKind::Name | ErrorKind::Circular | ErrorKind::Parse
        ),
        Expr::Neg(a) | Expr::Plus(a) | Expr::Percent(a) => is_known(a),
        Expr::Binary(_, a, b) => is_known(a) && is_known(b),
        Expr::Call(name, args) => name != "SPARK" && fits(name, args) && args.iter().all(is_known),
    }
}

/// Whether a function takes these arguments. Excel is strict about how many there are, and that
/// what it matches against are cells.
fn fits(name: &str, args: &[Expr]) -> bool {
    let Some(function) = FUNCTIONS.iter().find(|f| f.name == name) else {
        return false;
    };
    let known: Vec<&str> = (function.args.split(", "))
        .filter(|a| !a.is_empty() && *a != "…")
        .collect();
    let needed = known.iter().filter(|a| !a.starts_with('[')).count();
    let is_open = function.args.contains('…');
    let is_paired = match name {
        "COUNTIFS" | "IFS" => args.len().is_multiple_of(2),
        "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => !args.len().is_multiple_of(2),
        _ => true,
    };
    let is_cells = |i: usize| matches!(args.get(i), None | Some(Expr::Ref(_)));
    let has_cells = match name {
        "COUNTIF" | "COUNTBLANK" => is_cells(0),
        "SUMIF" | "AVERAGEIF" => is_cells(0) && is_cells(2),
        "RANK" => is_cells(1),
        "COLUMN" | "ROW" => is_cells(0),
        "COUNTIFS" => (0..args.len()).step_by(2).all(is_cells),
        "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => {
            is_cells(0) && (1..args.len()).step_by(2).all(is_cells)
        }
        _ => true,
    };
    args.len() >= needed
        && (is_open || args.len() <= known.len())
        && args.len() <= 255
        && is_paired
        && has_cells
}

/// Whether what a formula comes to can change on its own.
pub fn is_restless(e: &Expr) -> bool {
    match e {
        Expr::Neg(a) | Expr::Plus(a) | Expr::Percent(a) => is_restless(a),
        Expr::Binary(_, a, b) => is_restless(a) || is_restless(b),
        Expr::Call(name, args) => {
            matches!(name.as_str(), "NOW" | "TODAY" | "RAND" | "RANDBETWEEN")
                || args.iter().any(is_restless)
        }
        _ => false,
    }
}

/// A table's formula for Excel's, which has no `=`. `None` when a table can't work it out.
pub fn from_excel(text: &str) -> Option<(String, Expr)> {
    if text.len() > LONGEST {
        return None;
    }
    let mut input = String::with_capacity(text.len() + 1);
    input.push('=');
    let mut rest = text;
    // The marks are only ever before a function's name, and text in quotes keeps what it says.
    while let Some(at) = rest.find(['"', '\'', '_']) {
        let (before, from) = rest.split_at(at);
        input.push_str(before);
        let mark = ["_xlfn._xlws.", "_xlfn."]
            .into_iter()
            .find(|m| from.starts_with(m));
        let len = match (mark, &from[..1]) {
            (Some(mark), _) => {
                rest = &from[mark.len()..];
                continue;
            }
            (_, "_") => 1,
            (_, quote) => 2 + from[1..].find(quote)?,
        };
        input.push_str(&from[..len]);
        rest = &from[len..];
    }
    input.push_str(rest);
    let expr = parse::parse(&input[1..]).ok()?;
    is_ours(&expr).then_some((input, expr))
}

fn is_ours(e: &Expr) -> bool {
    match e {
        Expr::Err(ErrorKind::Name) => false,
        Expr::Neg(a) | Expr::Plus(a) | Expr::Percent(a) => is_ours(a),
        Expr::Binary(_, a, b) => is_ours(a) && is_ours(b),
        Expr::Call(name, args) => {
            name != "SPARK" && FUNCTIONS.iter().any(|f| f.name == name) && args.iter().all(is_ours)
        }
        _ => true,
    }
}
