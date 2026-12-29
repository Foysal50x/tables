//! Typing into a cell: the formula being written, pointing at cells to name them, and
//! completing function names.

use rune::{Key, KeyEvent, TextEdit, Tx};

use crate::app::App;
use crate::check;
use crate::engine::date::{self, Order};
use crate::engine::functions::{COMMON, FUNCTIONS, Function};
use crate::engine::parse::{self, Tok};
use crate::engine::refs::{Reference, quoted};
use crate::engine::{Format, Pos, Rect};
use crate::grid;
use crate::store::SheetId;
use crate::ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Cell,
    Bar,
}

pub struct Editing {
    /// The sheet the cell is on, which may not be the one on screen while pointing at cells.
    pub sheet: SheetId,
    pub pos: Pos,
    pub place: Place,
    /// Started by typing over the cell, so arrow keys finish the entry instead of moving the
    /// caret.
    pub fresh: bool,
    /// The last reference written by pointing: where it starts and its text. The next one
    /// replaces it while the caret is still at its end.
    pointed: Option<(usize, String)>,
    /// The cells `pointed` names, from the first one pressed.
    point: (Pos, Pos),
    /// The highlighted completion.
    pub pick: usize,
    /// The choice the arrows went to, of those the cell may hold.
    pub choice: Option<usize>,
    /// Why the entry can't be kept, until it changes.
    pub trouble: Option<String>,
}

impl Place {
    pub fn key(self) -> &'static str {
        match self {
            Self::Cell => "cell-input",
            Self::Bar => "bar-input",
        }
    }
}

impl App {
    /// Edits the active cell. `typed` replaces what it holds; `None` keeps it.
    pub fn begin_edit(&mut self, place: Place, typed: Option<&str>, tx: &mut Tx) {
        if self.viewing.is_some() {
            return;
        }
        let pos = self.sel().active;
        self.popover = None;
        let text = typed.map_or_else(|| self.editable(pos), str::to_string);
        let end = text.len();
        self.input = TextEdit::new(text);
        self.input.set_caret(end);
        self.doc_mut().sheet_mut().sel = crate::store::Selection::cell(pos);
        self.editing = Some(Editing {
            sheet: self.doc().sheet().id,
            pos,
            place,
            fresh: typed.is_some(),
            pointed: None,
            point: (pos, pos),
            pick: 0,
            choice: None,
            trouble: None,
        });
        grid::reveal(self, pos, tx);
        tx.focus(place.key(), false);
        tx.instant();
    }

    /// A cell's input as it is shown for editing.
    pub fn editable(&self, p: Pos) -> String {
        let input = self.sheet().input(p);
        match self.sheet().style(p).format {
            Format::Text => input.to_string(),
            _ => self.retypable(input),
        }
    }

    /// Saved text as it is shown to be changed. Saved dates have the month first, so where typed
    /// ones have the day first, this has the year first.
    pub fn retypable(&self, saved: &str) -> String {
        if self.dates == Order::Day
            && saved.contains('/')
            && let Some(date) =
                date::parse(saved.trim()).and_then(|n| date::pattern(n, "yyyy-mm-dd"))
        {
            return date;
        }
        saved.to_string()
    }

    /// The entry being typed, when its cell is on the sheet on screen.
    pub fn editing_here(&self) -> Option<&Editing> {
        (self.editing.as_ref()).filter(|e| e.sheet == self.doc().sheet().id)
    }

    /// Keeps what was typed, unless the cell may not hold it. Without an edit in progress, does
    /// nothing.
    pub fn commit(&mut self, tx: &mut Tx) {
        if let Some(why) = self.refused() {
            let typed = self.input.text.trim().to_string();
            self.cancel_edit(tx);
            ui::tell(&format!("“{typed}” wasn’t kept."), &why);
            return;
        }
        let Some(e) = self.editing.take() else { return };
        self.look_back(e.sheet, tx);
        let text = tidy(&self.input.text, &self.doc().names());
        if text != self.editable(e.pos) {
            let dates = self.dates;
            self.entered = Some(e.pos.row);
            self.change(tx, |s| s.enter_typed(e.pos, &text, dates));
        }
        tx.blur();
        tx.instant();
    }

    pub fn cancel_edit(&mut self, tx: &mut Tx) {
        if let Some(e) = self.editing.take() {
            self.look_back(e.sheet, tx);
        }
        tx.blur();
        tx.instant();
    }

    fn caret(&self) -> usize {
        self.input.range().1
    }

    /// Whether pressing a cell now names it in the formula rather than selecting it.
    pub fn can_point(&self) -> bool {
        let Some(e) = &self.editing else { return false };
        let (text, caret) = (&self.input.text, self.caret());
        if !text.starts_with('=') || caret == 0 {
            return false;
        }
        if let Some((start, s)) = &e.pointed
            && caret == start + s.len()
            && text.get(*start..caret) == Some(s)
        {
            return true;
        }
        let before = text[..caret].trim_end().chars().next_back();
        let after = text[caret..].chars().next();
        before.is_some_and(|c| "=+-*/^&(,;<>:".contains(c))
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '$')
    }

    /// Writes the cells from `a` to `b` at the caret, over the ones last pointed at.
    pub fn point_at(&mut self, a: Pos, b: Pos, tx: &mut Tx) {
        let away = self.editing_here().is_none();
        let shown = self.doc().sheet().name.clone();
        let r = Rect::new(a, b);
        let whole = self.sheet().whole(r);
        // Merged cells are named by the one that holds what they show.
        let r = if whole == self.sheet().block(a) {
            Rect::cell(whole.min)
        } else {
            whole
        };
        let Some(e) = &mut self.editing else { return };
        let caret = self.input.range().1;
        let start = match &e.pointed {
            Some((start, s)) if caret == start + s.len() => *start,
            _ => caret,
        };
        let mut text = r.to_string();
        // After a colon it ends a range, whose start names the sheet.
        if away && !self.input.text[..start].ends_with(':') {
            text = format!("{}!{text}", quoted(&shown));
        }
        self.input.set_selection(start, caret);
        self.input.insert(&text);
        e.pointed = Some((start, text));
        e.point = (a, b);
        tx.focus(e.place.key(), false);
    }

    /// Function names starting with the word at the caret.
    pub fn completions(&self) -> Vec<&'static Function> {
        if self.editing.is_none() || !self.input.text.starts_with('=') {
            return Vec::new();
        }
        let head = &self.input.text[..self.caret()];
        let word = word_before(head);
        // After `Income!` and `A:` comes a cell, and quotes hold a sheet's name or text.
        let is_cell = head[..head.len() - word.len()].ends_with(['!', ':']);
        let word = word.to_ascii_uppercase();
        if word.is_empty()
            || is_cell
            || in_quotes(head)
            || !word.starts_with(|c: char| c.is_ascii_alphabetic())
            || self.input.text[self.caret()..].starts_with('(')
        {
            return Vec::new();
        }
        let mut found: Vec<_> = FUNCTIONS
            .iter()
            .filter(|f| f.name.starts_with(&word))
            .collect();
        found.sort_by_key(|f| {
            COMMON
                .iter()
                .position(|c| *c == f.name)
                .unwrap_or(COMMON.len())
        });
        found.truncate(7);
        found
    }

    /// The function whose arguments the caret is among.
    pub fn signature(&self) -> Option<&'static Function> {
        self.editing.as_ref()?;
        let head = self.input.text.get(..self.caret())?.strip_prefix('=')?;
        let mut open: Vec<Option<String>> = Vec::new();
        let mut last = None;
        for t in parse::tokenize(head).0 {
            match t.tok {
                Tok::Open => open.push(last.take()),
                Tok::Close => {
                    open.pop();
                }
                Tok::Name(n) => {
                    last = Some(n);
                    continue;
                }
                _ => {}
            }
            last = None;
        }
        let name = open.into_iter().rev().flatten().next()?;
        FUNCTIONS.iter().find(|f| f.name == name)
    }

    pub fn complete(&mut self, f: &Function, tx: &mut Tx) {
        let caret = self.caret();
        let start = caret - word_before(&self.input.text[..caret]).len();
        self.input.set_selection(start, caret);
        self.input.insert(&format!("{}(", f.name));
        if let Some(e) = &mut self.editing {
            e.pick = 0;
            tx.focus(e.place.key(), false);
        }
    }

    /// Keys while a cell is being edited, before the text field sees them.
    pub fn edit_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let options = self.completions();
        let choices = self.choices();
        let choice = self.choice(&choices);
        let can_point = self.can_point();
        let Some(e) = &mut self.editing else {
            return false;
        };
        e.trouble = None;
        let pick = e.pick.min(options.len().saturating_sub(1));
        let arrow = grid::arrow(&ev.key);
        match &ev.key {
            Key::Escape => self.cancel_edit(tx),
            Key::Enter | Key::Tab if !options.is_empty() && !ev.mods.shift => {
                self.complete(options[pick], tx)
            }
            Key::Enter | Key::Tab => {
                if let Some(k) = choice {
                    self.take_choice(&choices[k]);
                }
                if self.stays(tx) {
                    return true;
                }
                self.commit(tx);
                if ev.key == Key::Enter {
                    self.next_row(ev.mods.shift, tx);
                } else {
                    self.next_col(ev.mods.shift, tx);
                }
            }
            Key::Down | Key::Up if !choices.is_empty() => {
                let n = choices.len();
                let to = match (&ev.key, choice) {
                    (Key::Down, k) => k.map_or(0, |k| (k + 1) % n),
                    (_, k) => (k.unwrap_or(0) + n - 1) % n,
                };
                e.choice = Some(to);
                tx.scroll_into_view(check::choice_key(to));
            }
            Key::Down if !options.is_empty() => e.pick = (pick + 1) % options.len(),
            Key::Up if !options.is_empty() => e.pick = (pick + options.len() - 1) % options.len(),
            Key::Function(2) => e.fresh = !e.fresh,
            Key::Function(4) => self.cycle_absolute(),
            _ if arrow.is_some()
                && e.fresh
                && e.place == Place::Cell
                && !ev.mods.cmd
                && !ev.mods.alt =>
            {
                let step = arrow.expect("checked by the guard");
                if can_point {
                    let continuing = e.pointed.is_some();
                    let (a, b) = if continuing { e.point } else { (e.pos, e.pos) };
                    let to = grid::step(self, b, step);
                    self.point_at(if ev.mods.shift && continuing { a } else { to }, to, tx);
                    grid::reveal(self, to, tx);
                } else if self.input.text.starts_with('=') {
                    return false;
                } else if !self.stays(tx) {
                    self.commit(tx);
                    self.go(step, false, tx);
                }
            }
            _ => {
                e.pick = 0;
                e.choice = None;
                return false;
            }
        }
        true
    }

    /// Whether the entry stays open because the cell may not hold it, and says why.
    fn stays(&mut self, tx: &mut Tx) -> bool {
        let why = self.refused();
        if let Some(why) = &why {
            tx.announce(why.clone(), rune::LiveRegion::Assertive);
        }
        let stays = why.is_some();
        if let Some(e) = &mut self.editing {
            e.trouble = why;
        }
        stays
    }

    /// F4 steps the reference at the caret through `A1`, `$A$1`, `A$1`, `$A1`.
    fn cycle_absolute(&mut self) {
        let caret = self.caret();
        let found = parse::references(&self.input.text)
            .into_iter()
            .find(|(_, s)| s.start <= caret && caret <= s.end);
        let Some((mut r, span)) = found else { return };
        let next = |col: bool, row: bool| match (col, row) {
            (false, false) => (true, true),
            (true, true) => (false, true),
            (false, true) => (true, false),
            (true, false) => (false, false),
        };
        let abs = |r: &Reference| {
            (
                r.start.col.is_some_and(|a| a.abs),
                r.start.row.is_some_and(|a| a.abs),
            )
        };
        let (col, row) = next(abs(&r.cells).0, abs(&r.cells).1);
        for corner in [Some(&mut r.cells.start), r.cells.end.as_mut()]
            .into_iter()
            .flatten()
        {
            if let Some(a) = &mut corner.col {
                a.abs = col;
            }
            if let Some(a) = &mut corner.row {
                a.abs = row;
            }
        }
        self.input.set_selection(span.start, span.end);
        self.input.insert(&r.to_string());
    }
}

/// Whether text ends inside quotes, single or double.
fn in_quotes(text: &str) -> bool {
    let mut open = None;
    for c in text.chars().filter(|c| matches!(c, '"' | '\'')) {
        open = match open {
            None => Some(c),
            Some(q) if q == c => None,
            q => q,
        };
    }
    open.is_some()
}

fn word_before(text: &str) -> &str {
    let start = text
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '.')
        .last()
        .map_or(text.len(), |(i, _)| i);
    &text[start..]
}

/// Capitalizes a formula's names and references, writes the names of `sheets` as they are, and
/// closes parentheses left open at the formula's end.
pub fn tidy(input: &str, sheets: &[&str]) -> String {
    let Some(body) = input.strip_prefix('=').filter(|b| !b.trim().is_empty()) else {
        return input.into();
    };
    let (tokens, complete) = parse::tokenize(body);
    if !complete {
        return input.into();
    }
    let mut out = String::from("=");
    let mut last = 0;
    let mut open = 0usize;
    for t in tokens {
        out.push_str(&body[last..t.span.start]);
        last = t.span.end;
        match &t.tok {
            Tok::Ref(r) => {
                let known = sheets.iter().find(|name| r.names(name));
                let r = known.map_or_else(|| r.clone(), |name| r.on(Some(name)));
                out.push_str(&r.to_string());
            }
            Tok::Name(n) => out.push_str(n),
            _ => out.push_str(&body[t.span]),
        }
        match t.tok {
            Tok::Open => open += 1,
            Tok::Close => open = open.saturating_sub(1),
            _ => {}
        }
    }
    out.push_str(&body[last..]);
    out.extend(std::iter::repeat_n(')', open));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_formulas_are_tidied() {
        let tidy = |input| tidy(input, &["Income", "Bob’s", "Q1"]);
        assert_eq!(tidy("=income!b2+q1!a1:a3"), "=Income!B2+'Q1'!A1:A3");
        assert_eq!(tidy("='BOB’S'!$a1"), "='Bob’s'!$A1");
        assert_eq!(tidy("=gone!a1&\"income!a1\""), "=gone!A1&\"income!a1\"");
        assert_eq!(tidy("=sum(a1:b2"), "=SUM(A1:B2)");
        assert_eq!(
            tidy("=if(a1>1, \"yes (ok\", round(b$2"),
            "=IF(A1>1, \"yes (ok\", ROUND(B$2))"
        );
        assert_eq!(tidy("=\"open"), "=\"open");
        assert_eq!(tidy("sum(a1"), "sum(a1");
    }
}
