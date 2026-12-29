//! Finding text on the sheet on screen, and replacing it.

use rune::{Align, Key, KeyEvent, LiveRegion, TextEdit, Tx, col, el, row, text, text_input};

use crate::app::App;
use crate::edit::tidy;
use crate::engine::{Format, Pos};
use crate::grid;
use crate::store::SheetId;
use crate::theme::{Theme, font, icons};
use crate::ui;

const QUERY: &str = "find-query";
const WITH: &str = "find-with";

/// The find bar.
#[derive(Default)]
pub struct Finder {
    pub open: bool,
    pub query: TextEdit,
    pub with: TextEdit,
    /// Looks at what was typed, formulas included, instead of what cells show.
    pub typed: bool,
    /// What the last replacement did.
    note: Option<Note>,
}

type About = (String, u64, SheetId, String);

struct Note {
    text: String,
    /// The table, its revision, the sheet and the query it is about. It goes once any of them
    /// changes.
    about: About,
}

/// Where `needle` is in `text`, whatever the case, as byte ranges that don't overlap.
pub fn matches(text: &str, needle: &str) -> Vec<(usize, usize)> {
    let needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    let mut out = Vec::new();
    let mut from = 0;
    while !needle.is_empty() && from < text.len() {
        let mut left = &needle[..];
        let mut end = None;
        for (i, c) in text[from..].char_indices() {
            // One letter can be several in lower case. They match together or not at all.
            let Some(rest) = c.to_lowercase().try_fold(left, |left, c| match left {
                [first, rest @ ..] if *first == c => Some(rest),
                _ => None,
            }) else {
                break;
            };
            left = rest;
            if left.is_empty() {
                end = Some(from + i + c.len_utf8());
                break;
            }
        }
        match end {
            Some(end) => {
                out.push((from, end));
                from = end;
            }
            None => from += text[from..].chars().next().map_or(1, char::len_utf8),
        }
    }
    out
}

fn replaced(text: &str, needle: &str, with: &str) -> Option<String> {
    let found = matches(text, needle);
    if found.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end) in found {
        out.push_str(&text[last..start]);
        out.push_str(with);
        last = end;
    }
    out.push_str(&text[last..]);
    Some(out)
}

impl App {
    /// Opens the bar, or goes back to it.
    pub fn open_find(&mut self, tx: &mut Tx) {
        self.finder.open = true;
        let end = self.finder.query.text.len();
        self.finder.query.set_selection(0, end);
        tx.focus(QUERY, false);
        tx.instant();
    }

    pub fn close_find(&mut self, tx: &mut Tx) {
        self.finder.open = false;
        tx.blur();
        tx.instant();
    }

    /// Whether a cell on the sheet on screen has what is being looked for.
    pub fn is_hit(&self, p: Pos) -> bool {
        let f = &self.finder;
        if !f.open || f.query.text.is_empty() {
            return false;
        }
        if f.typed {
            !matches(self.sheet().input(p), &f.query.text).is_empty()
        } else {
            !matches(&self.calc().display(self.sheet(), p), &f.query.text).is_empty()
        }
    }

    /// The cells in view that have it, row by row.
    pub fn hits(&self) -> Vec<Pos> {
        if !self.finder.open || self.finder.query.text.is_empty() {
            return Vec::new();
        }
        let cells = self.sheet().cells().iter();
        let mut hits: Vec<Pos> = cells
            .filter(|(p, c)| !c.input.is_empty() && !self.hidden.has(p.row) && self.is_hit(**p))
            .map(|(p, _)| *p)
            .collect();
        hits.sort_by_key(|p| (p.row, p.col));
        hits
    }

    /// Selects the next or previous match, going round at the ends.
    pub fn find_next(&mut self, back: bool, tx: &mut Tx) {
        let hits = self.hits();
        let at = self.sel().active;
        let key = |p: &Pos| (p.row, p.col);
        let next = if back {
            (hits.iter().rev())
                .find(|p| key(p) < key(&at))
                .or(hits.last())
        } else {
            (hits.iter()).find(|p| key(p) > key(&at)).or(hits.first())
        };
        let Some(&p) = next else {
            if !self.finder.query.text.is_empty() {
                tx.announce("No matches", LiveRegion::Polite);
            }
            return;
        };
        self.select(p, p);
        grid::reveal(self, p, tx);
        let k = hits.iter().position(|q| *q == p).map_or(0, |k| k + 1);
        tx.announce(format!("{p}, {k} of {}", hits.len()), LiveRegion::Polite);
    }

    /// What a cell's input becomes, or `None` when what it shows isn't what was typed there:
    /// a formula's result, or a number or date shown in another form.
    fn replacement(&self, p: Pos) -> Option<String> {
        let f = &self.finder;
        let cell = self.sheet().cell(p)?;
        if f.typed && cell.is_formula() {
            let new = replaced(&cell.input, &f.query.text, &f.with.text)?;
            return Some(tidy(&new, &self.doc().names()));
        }
        if cell.is_formula() {
            return None;
        }
        let new = replaced(&cell.input, &f.query.text, &f.with.text)?;
        // Text doesn't turn into a formula because its start was taken away.
        if cell.style.format != Format::Text && new.starts_with('=') {
            return Some(format!("'{new}"));
        }
        Some(new)
    }

    /// Replaces in the selected cell if it is a match, then goes to the next one.
    pub fn replace_one(&mut self, tx: &mut Tx) {
        // An entry still being typed would land on top of the replacement.
        self.commit(tx);
        let at = self.sel().active;
        if self.is_hit(at) {
            match self.replacement(at) {
                Some(new) => self.change(tx, |s| s.enter(at, &new)),
                None => {
                    // Goes on, so the matches after it can be reached.
                    self.find_next(false, tx);
                    self.note(UNCHANGEABLE.into(), tx);
                    return;
                }
            }
        }
        self.find_next(false, tx);
    }

    /// Replaces in every match, as one undoable change.
    pub fn replace_all(&mut self, tx: &mut Tx) {
        self.commit(tx);
        let hits = self.hits();
        if hits.is_empty() {
            return;
        }
        let new: Vec<(Pos, String)> = (hits.iter())
            .filter_map(|p| Some((*p, self.replacement(*p)?)))
            .collect();
        let skipped = hits.len() - new.len();
        let cells = |n: usize| format!("{n} {}", if n == 1 { "cell" } else { "cells" });
        let text = match (new.len(), skipped) {
            (0, _) => UNCHANGEABLE.into(),
            (n, 0) => format!("Replaced in {}", cells(n)),
            (n, 1) => format!("Replaced in {}. 1 shows a result", cells(n)),
            (n, s) => format!("Replaced in {}. {s} show results", cells(n)),
        };
        self.change(tx, |s| {
            for (p, input) in &new {
                s.enter(*p, input);
            }
        });
        self.note(text, tx);
    }

    fn note(&mut self, text: String, tx: &mut Tx) {
        tx.announce(text.clone(), LiveRegion::Polite);
        let about = self.noted_about();
        self.finder.note = Some(Note { text, about });
    }

    fn noted_about(&self) -> About {
        let doc = self.doc();
        (
            doc.id.clone(),
            doc.revision,
            doc.sheet().id,
            self.finder.query.text.clone(),
        )
    }

    /// How many matches there are, or what the last replacement did.
    pub fn find_status(&self) -> String {
        if self.finder.query.text.is_empty() {
            return String::new();
        }
        // Notes are about the table, not an earlier version of it.
        if let Some(note) = &self.finder.note
            && self.viewing.is_none()
            && note.about == self.noted_about()
        {
            return note.text.clone();
        }
        let hits = self.hits();
        let at = self.sel().active;
        match (hits.iter().position(|p| *p == at), hits.len()) {
            (_, 0) => "No matches".into(),
            (Some(k), n) => format!("{} of {n}", k + 1),
            (None, 1) => "1 match".into(),
            (None, n) => format!("{n} matches"),
        }
    }

    fn find_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        match ev.key {
            Key::Escape => self.close_find(tx),
            Key::Enter if ev.mods.shift => self.find_next(true, tx),
            _ => return false,
        }
        true
    }
}

const UNCHANGEABLE: &str = "Skipped a result. Turn on Formulas to change it";

/// The bar under the formula bar.
pub fn bar(app: &App, t: &Theme, hair: f32) -> rune::El {
    let f = &app.finder;
    let input = |edit: &TextEdit, key: &'static str, label: &'static str| {
        text_input(edit, font(13.0, 400.0))
            .key(key)
            .label(label)
            .placeholder(label, t.muted)
            .single_line()
            .color(t.text)
            .caret(t.accent, t.accent.alpha(0.25))
            .align_y(Align::Center)
            .no_focus_ring()
            .grow(1.0)
            .min_w(0.0)
            .max_w(360.0)
            .h(26.0)
            .px(8.0)
            .radius(7.0)
            .fill(t.field)
            .on_input_key(App::find_key)
    };
    let word = |key: &str, label: &str| {
        ui::button(t, key, label)
            .h(26.0)
            .px(9.0)
            .child(text(label).font(font(12.0, 500.0)).color(t.text))
    };
    let typed = word("find-formulas", "Formulas")
        .role("checkbox")
        .checked(f.typed)
        .help("Look in formulas and what was typed, not in what cells show")
        .on_press(|s: &mut App| {
            s.finder.typed = !s.finder.typed;
            s.finder.note = None;
        });
    let typed = if f.typed {
        typed.fill(t.accent.alpha(0.13))
    } else {
        typed
    };
    let line = || row().w_full().h(34.0).px(12.0).gap(4.0).items_center();
    let find = line()
        .child(
            input(&f.query, QUERY, "Find")
                .on_edit(|s: &mut App| &mut s.finder.query)
                .on_submit(|s: &mut App, tx| s.find_next(false, tx)),
        )
        .child(
            ui::icon_button(t, "find-previous", "Previous Match", &icons::UP, false)
                .h(26.0)
                .on_press(|s: &mut App, tx: &mut Tx| s.find_next(true, tx)),
        )
        .child(
            ui::icon_button(t, "find-next", "Next Match", &icons::CHEVRON, false)
                .h(26.0)
                .on_press(|s: &mut App, tx: &mut Tx| s.find_next(false, tx)),
        )
        .child(typed)
        .child(
            text(app.find_status())
                .key("find-status")
                .role("status")
                .font(font(12.0, 400.0))
                .color(t.muted)
                .px(6.0)
                .min_w(0.0)
                .grow(1.0)
                .truncate(),
        )
        .child(
            ui::icon_button(t, "find-close", "Close Find", &icons::CLOSE, false)
                .h(26.0)
                .on_press(App::close_find),
        );
    let replace = line()
        .child(
            input(&f.with, WITH, "Replace with")
                .on_edit(|s: &mut App| &mut s.finder.with)
                .on_submit(|s: &mut App, tx| s.replace_one(tx)),
        )
        .child(word("replace-one", "Replace").on_press(App::replace_one))
        .child(word("replace-all", "Replace All").on_press(App::replace_all));
    col()
        .key("find-bar")
        .w_full()
        .py(3.0)
        .child(find)
        .children(app.viewing.is_none().then_some(replace))
        .child(el().w_full().h(hair).fill(t.edge))
        .instant_changes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_found_and_replaced_whatever_its_case() {
        assert_eq!(
            matches("Tea, TEA, steak", "tea"),
            [(0, 3), (5, 8), (11, 14)]
        );
        assert_eq!(matches("aaaa", "aa"), [(0, 2), (2, 4)]);
        assert_eq!(matches("চা, চা", "চা").len(), 2);
        // `İ` is two characters in lower case.
        assert_eq!(matches("xİy", "i\u{307}"), [(1, 3)]);
        assert_eq!(matches("xİy", "y"), [(3, 4)]);
        assert!(matches("tea", "").is_empty());
        assert!(matches("", "a").is_empty());
        assert_eq!(replaced("Été, été!", "ÉTÉ", "x").unwrap(), "x, x!");
        assert_eq!(replaced("a.b.c", ".", "").unwrap(), "abc");
        assert_eq!(replaced("abc", "d", "x"), None);
    }
}
