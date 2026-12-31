//! What agents changed in a table since a person last looked, to keep or take back.
//!
//! Beside the table is kept what it would be without the cells agents wrote. A person's own edits
//! go to both, and so does whatever moves cells, so the two always line up and differ only in
//! what agents wrote.

use std::rc::Rc;

use rune::{El, LiveRegion, Tx, col, el, row, text};
use rune_kit::{Dialog, Kit};

use crate::app::App;
use crate::engine::refs::{MAX_COLS, MAX_ROWS};
use crate::engine::value::{Value, grouped, parse_literal};
use crate::engine::{Pos, Rect, Sheet, Splice, col_name};
use crate::store::{Doc, NamedSheet, SheetId, Step};
use crate::theme::{Theme, font};
use crate::ui;

/// How many changes are listed at once. Keeping or reverting some makes room for the rest.
const LISTED: usize = 50;
/// The tables whose changes aren't reviewed.
const OFF: &str = "review.off";
/// How much of a deleted row or column is told.
const TOLD: usize = 6;
const BAR_H: f32 = 34.0;

#[derive(Clone)]
pub struct Review {
    /// The table before the first of the changes.
    origin: Rc<Step>,
    /// The table without what agents wrote.
    pub was: Vec<NamedSheet>,
    /// The table as the last change left it.
    pub last: Vec<NamedSheet>,
    /// What agents did beside writing in cells.
    notes: Vec<Note>,
    /// Only agents changed the table since `origin`, and nothing of it was kept.
    is_alone: bool,
    /// The change being made is an agent's.
    by_agent: bool,
}

#[derive(Clone)]
struct Note {
    said: String,
    /// What was in the deleted cells.
    held: Vec<String>,
}

/// The cells agents changed in one row, or those that only look different on one sheet.
#[derive(Clone)]
struct Item {
    sheet: SheetId,
    is_look: bool,
    /// Each with what was entered before and after.
    cells: Vec<(Pos, String, String)>,
}

/// The cells that differ between two versions of a sheet.
fn differing(a: &Sheet, b: &Sheet) -> Vec<Pos> {
    // Copies share their cells until one changes.
    if std::ptr::eq(a.cells(), b.cells()) {
        return Vec::new();
    }
    let here = (b.cells().iter()).filter(|(p, c)| a.cell(**p) != Some(*c));
    let gone = a.cells().keys().filter(|p| b.cell(**p).is_none());
    here.map(|(p, _)| *p).chain(gone.copied()).collect()
}

fn find(sheets: &[NamedSheet], id: SheetId) -> Option<&NamedSheet> {
    sheets.iter().find(|s| s.id == id)
}

/// Puts what `from` has in some cells into `to`.
fn copy(cells: impl IntoIterator<Item = Pos>, from: &Sheet, to: &mut Sheet) {
    for p in cells {
        to.put(p, from.cell(p).cloned().unwrap_or_default());
    }
}

/// The first text in a row, which mostly names it.
fn name_of(sheet: &Sheet, row: u32) -> Option<String> {
    let line = Rect::new(Pos::new(0, row), Pos::new(MAX_COLS - 1, row));
    (sheet.filled(line).into_iter())
        .filter(|p| !sheet.cell(*p).is_some_and(|c| c.is_formula()))
        .find_map(|p| match parse_literal(sheet.input(p)).0 {
            Value::Text(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            _ => None,
        })
}

impl Review {
    pub fn new(origin: Step) -> Self {
        Self {
            was: origin.sheets().to_vec(),
            last: origin.sheets().to_vec(),
            origin: Rc::new(origin),
            notes: Vec::new(),
            is_alone: true,
            by_agent: true,
        }
    }

    pub fn begin(&mut self, by_agent: bool) {
        self.by_agent = by_agent;
    }

    fn note(&mut self, said: String, held: Vec<String>) {
        let note = Note { said, held };
        if self.by_agent {
            self.notes.push(note);
        }
    }

    pub fn note_splice(&mut self, sheet: &NamedSheet, edit: Splice) {
        let n = edit.count.unsigned_abs() as u32;
        let (first, last) = (edit.at, (edit.at + n).max(1) - 1);
        let (what, first, last, area) = if edit.cols {
            let last = last.min(MAX_COLS - 1);
            let area = Rect::new(Pos::new(first, 0), Pos::new(last, MAX_ROWS - 1));
            ("column", col_name(first), col_name(last), area)
        } else {
            let last = last.min(MAX_ROWS - 1);
            let area = Rect::new(Pos::new(0, first), Pos::new(MAX_COLS - 1, last));
            let name = |row: u32| (row + 1).to_string();
            ("row", name(first), name(last), area)
        };
        let lines = if n == 1 {
            format!("{what} {first}")
        } else {
            format!("{what}s {first} to {last}")
        };
        if edit.count > 0 {
            self.note(format!("Inserted {lines} in “{}”", sheet.name), Vec::new());
            return;
        }
        let mut cells = sheet.grid.filled(area);
        cells.sort_by_key(|p| (p.row, p.col));
        let held = (cells.into_iter().map(|p| sheet.grid.input(p)))
            .filter(|s| !s.is_empty())
            .take(TOLD + 1)
            .map(str::to_string);
        self.note(
            format!("Deleted {lines} of “{}”", sheet.name),
            held.collect(),
        );
    }

    pub fn note_sort(&mut self, sheet: &NamedSheet, region: Rect, col: u32) {
        let (col, name) = (col_name(col), &sheet.name);
        self.note(
            format!("Sorted {region} of “{name}” by column {col}"),
            Vec::new(),
        );
    }

    pub fn note_rename(&mut self, from: &str, to: &str) {
        self.note(format!("Renamed the sheet “{from}” to “{to}”"), Vec::new());
    }

    /// Takes in a change that was made to the table.
    pub fn follow(&mut self, title: &str, now: &[NamedSheet]) {
        if self.by_agent {
            self.note_rest(title, now);
        } else {
            self.is_alone = false;
            for sheet in now {
                let Some(last) = find(&self.last, sheet.id) else {
                    self.was.push(sheet.clone());
                    continue;
                };
                if let Some(was) = self.was.iter_mut().find(|s| s.id == sheet.id) {
                    was.name.clone_from(&sheet.name);
                    let mine = differing(&last.grid, &sheet.grid);
                    copy(mine, &sheet.grid, &mut was.grid);
                }
            }
        }
        self.last = now.to_vec();
    }

    /// Notes what an agent's change did beside writing in cells and moving them.
    fn note_rest(&mut self, title: &str, now: &[NamedSheet]) {
        if self.origin.title() != title {
            let from = self.origin.title().to_string();
            self.notes
                .retain(|n| !n.said.starts_with("Renamed the table"));
            self.note(
                format!("Renamed the table “{from}” to “{title}”"),
                Vec::new(),
            );
        }
        let mut said = Vec::new();
        let ids = |sheets: &[NamedSheet]| sheets.iter().map(|s| s.id).collect::<Vec<_>>();
        if now.len() == self.last.len() && ids(now) != ids(&self.last) {
            said.push("Moved a sheet’s tab".into());
        }
        for sheet in now {
            let name = &sheet.name;
            let Some(last) = find(&self.last, sheet.id) else {
                said.push(format!("Added the sheet “{name}”"));
                continue;
            };
            let (a, b) = (&last.grid, &sheet.grid);
            if a.header != b.header {
                said.push(format!("Changed whether the first row of “{name}” stays"));
            }
            if a.widths() != b.widths() {
                said.push(format!("Changed column widths in “{name}”"));
            }
            if a.merges() != b.merges() {
                said.push(format!("Took merged cells apart in “{name}”"));
            }
        }
        for said in said {
            // An agent may set the widths many times over.
            if self.notes.iter().all(|n| n.said != said) {
                self.note(said, Vec::new());
            }
        }
    }

    /// Whether nothing is left to look at.
    pub fn is_done(&self, now: &[NamedSheet]) -> bool {
        self.notes.is_empty()
            && (now.iter()).all(|s| {
                find(&self.was, s.id).is_none_or(|was| differing(&was.grid, &s.grid).is_empty())
            })
    }

    /// The cells of a sheet that agents wrote in, row by row, and those that only look different.
    fn cells(&self, sheet: &NamedSheet) -> (Vec<Pos>, Vec<Pos>) {
        // A sheet that an agent added is a change as a whole.
        let Some(was) = find(&self.was, sheet.id) else {
            return (Vec::new(), Vec::new());
        };
        let mut cells = differing(&was.grid, &sheet.grid);
        cells.sort_by_key(|p| (p.row, p.col));
        (cells.into_iter()).partition(|p| was.grid.input(*p) != sheet.grid.input(*p))
    }

    fn items(&self, now: &[NamedSheet]) -> Vec<Item> {
        let mut items = Vec::new();
        for sheet in now {
            let (written, looks) = self.cells(sheet);
            let Some(was) = find(&self.was, sheet.id) else {
                continue;
            };
            let item = |cells: &[Pos], is_look| Item {
                sheet: sheet.id,
                is_look,
                cells: (cells.iter())
                    .map(|p| (*p, was.grid.input(*p).into(), sheet.grid.input(*p).into()))
                    .collect(),
            };
            let lines = written.chunk_by(|a, b| a.row == b.row);
            items.extend(lines.map(|line| item(line, false)));
            if !looks.is_empty() {
                items.push(item(&looks, true));
            }
        }
        items
    }

    /// How many changes there are to look at.
    pub fn count(&self, now: &[NamedSheet]) -> usize {
        let counts = now.iter().map(|sheet| {
            let (written, looks) = self.cells(sheet);
            written.chunk_by(|a, b| a.row == b.row).count() + usize::from(!looks.is_empty())
        });
        counts.sum::<usize>() + self.notes.len()
    }
}

/// The changes on screen.
pub struct Reviewing {
    /// The table they are in, and its revision that was looked at.
    on: String,
    revision: u64,
    items: Vec<Item>,
    /// Where each of those listed is. The table can lose a sheet while they are listed.
    places: Vec<String>,
    notes: Vec<Note>,
    is_alone: bool,
    /// The table changed since the last look, so this one is new.
    is_anew: bool,
}

impl App {
    pub fn is_reviewed(&self, id: &str) -> bool {
        let off = self.prefs.get::<Vec<String>>(OFF).unwrap_or_default();
        !off.iter().any(|o| o == id)
    }

    fn set_reviewed(&mut self, id: &str, on: bool) {
        let mut off = self.prefs.get::<Vec<String>>(OFF).unwrap_or_default();
        off.retain(|o| o != id);
        if !on {
            off.push(id.into());
        }
        self.prefs.set(OFF, &off).ok();
    }

    pub fn open_review(&mut self) {
        let doc = self.doc();
        let review = doc.review.as_ref();
        let items = review.map_or_else(Vec::new, |r| r.items(&doc.sheets));
        let place = |item: &Item| {
            let at = match &item.cells[..] {
                cells if item.is_look => {
                    format!("How {} cells look", grouped(cells.len() as f64, 0))
                }
                [(p, ..)] => p.to_string(),
                cells => format!("Row {}", cells[0].0.row + 1),
            };
            // A row isn't called what was written in it.
            let sheet = find(&doc.sheets, item.sheet).filter(|_| !item.is_look);
            let name = (sheet.and_then(|s| name_of(&s.grid, item.cells[0].0.row)))
                .filter(|name| item.cells.iter().all(|(_, _, after)| after.trim() != name));
            let at = match name {
                Some(name) => format!("{at}, {name}"),
                None => at,
            };
            match doc.position(item.sheet).map(|k| &doc.sheets[k].name) {
                Some(name) if doc.sheets.len() > 1 => format!("{name}: {at}"),
                _ => at,
            }
        };
        self.reviewing = Some(Reviewing {
            on: doc.id.clone(),
            revision: doc.revision,
            places: items.iter().take(LISTED).map(place).collect(),
            items,
            notes: review.map_or_else(Vec::new, |r| r.notes.clone()),
            is_alone: review.is_some_and(|r| r.is_alone),
            is_anew: false,
        });
    }

    /// Whether what is listed still holds. Looks again if the table changed, as an agent may
    /// still be at work.
    fn is_review_fresh(&mut self) -> bool {
        let Some(r) = &self.reviewing else {
            return false;
        };
        if r.on != self.doc().id {
            self.reviewing = None;
            return false;
        }
        if r.revision != self.doc().revision {
            self.open_review();
            if let Some(r) = &mut self.reviewing {
                r.is_anew = true;
            }
            return false;
        }
        true
    }

    /// The changes a button is for: one, or all.
    fn picked(&mut self, i: Option<usize>) -> Option<Vec<Item>> {
        if !self.is_review_fresh() {
            return None;
        }
        let items = &self.reviewing.as_ref()?.items;
        match i {
            Some(i) => Some(vec![items.get(i)?.clone()]),
            None => Some(items.clone()),
        }
    }

    fn show_edit(&mut self, i: usize, tx: &mut Tx) {
        if let Some(items) = self.picked(Some(i))
            && let Some(r) = self.reviewing.take()
        {
            self.go_to(&r.on, items[0].sheet, items[0].cells[0].0, tx);
        }
    }

    fn keep_edits(&mut self, i: Option<usize>, tx: &mut Tx) {
        let Some(items) = self.picked(i) else { return };
        let doc = self.doc_mut();
        if i.is_none() {
            doc.end_review();
            self.reviewing = None;
        } else if let Some(review) = &mut doc.review {
            for item in items {
                let now = find(&doc.sheets, item.sheet);
                let was = review.was.iter_mut().find(|s| s.id == item.sheet);
                if let (Some(now), Some(was)) = (now, was) {
                    copy(item.cells.iter().map(|c| c.0), &now.grid, &mut was.grid);
                }
            }
            review.is_alone = false;
            if review.is_done(&doc.sheets) {
                doc.review = None;
            }
            self.open_review();
        }
        self.count_agent_changes();
        tx.announce("Kept.", LiveRegion::Polite);
    }

    /// Takes changes back, as one change to undo.
    fn revert_edits(&mut self, i: Option<usize>, tx: &mut Tx) {
        let Some(items) = self.picked(i) else { return };
        let Some(review) = self.doc().review.clone() else {
            return;
        };
        let on = items.first().map_or(self.doc().sheet().id, |i| i.sheet);
        if i.is_none() && review.is_alone {
            let origin = Step::clone(&review.origin);
            self.edit_at(self.open, on, tx, |doc| {
                doc.go_to(origin);
            });
        } else {
            self.edit_at(self.open, on, tx, |doc| {
                for item in items {
                    let was = find(&review.was, item.sheet);
                    let now = doc.sheets.iter_mut().find(|s| s.id == item.sheet);
                    if let (Some(was), Some(now)) = (was, now) {
                        copy(item.cells.iter().map(|c| c.0), &was.grid, &mut now.grid);
                    }
                }
            });
        }
        let doc = self.doc_mut();
        if i.is_none() {
            doc.review = None;
            self.reviewing = None;
        } else {
            // Taking a part back leaves the way back to the start as it was.
            if let Some(r) = &mut doc.review {
                r.is_alone = review.is_alone;
            }
            self.open_review();
        }
        self.count_agent_changes();
        tx.announce("Reverted.", LiveRegion::Polite);
    }

    pub fn count_agent_changes(&mut self) {
        let doc = &self.docs[self.open];
        self.agent_changes = (doc.review.as_ref()).map_or(0, |r| r.count(&doc.sheets));
    }
}

impl Doc {
    /// Ends a review, for the steps to undo too: what was kept doesn't come up again.
    pub fn end_review(&mut self) {
        self.review = None;
        for step in self.undo.iter_mut().chain(&mut self.redo) {
            step.review = None;
        }
    }
}

/// Says under the cells that an agent changed some. Over them it would push them away from a
/// pointer about to click.
pub fn bar(app: &App, t: &Theme, hair: f32) -> Option<El> {
    let n = app.agent_changes;
    if n == 0 || app.viewing.is_some() {
        return None;
    }
    let said = match n {
        1 => "An agent made 1 change here.".into(),
        n => format!("An agent made {} changes here.", grouped(n as f64, 0)),
    };
    Some(
        col()
            .w_full()
            .child(el().w_full().h(hair).fill(t.line))
            .child(
                row()
                    .key("review-bar")
                    .role("status")
                    .label(said.clone())
                    .w_full()
                    .h(BAR_H)
                    .px(18.0)
                    .gap(8.0)
                    .items_center()
                    .fill(t.accent.alpha(0.13))
                    .child(text(said).font(font(12.0, 500.0)).color(t.text))
                    .child(el().grow(1.0))
                    .child(
                        ui::push(t, "review-open", "Review…", false)
                            .h(24.0)
                            .on_press(ui::command("review")),
                    ),
            ),
    )
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let Some(r) = &app.reviewing else { return };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.reviewing = None;
    let words = |s: String, ink| text(s).font(font(12.0, 400.0)).color(ink);
    let short = |s: String| -> String {
        let line = s.chars().map(|c| if c.is_control() { ' ' } else { c });
        line.take(160).collect()
    };
    let list = |inputs: &mut dyn Iterator<Item = &String>| -> String {
        let shown = inputs.filter(|s| !s.is_empty()).map(|s| app.retypable(s));
        shown.collect::<Vec<_>>().join(", ")
    };
    let entered = |s: &str| match s {
        "" => "empty".into(),
        s => app.retypable(s),
    };
    let change = |item: &Item| {
        let cells = &item.cells;
        if item.is_look {
            return "Colors, number formats and the like".into();
        }
        if cells.iter().all(|(_, before, _)| before.is_empty()) {
            return format!("Added: {}", list(&mut cells.iter().map(|c| &c.2)));
        }
        if cells.iter().all(|(_, _, after)| after.is_empty()) {
            return format!("Emptied: {}", list(&mut cells.iter().map(|c| &c.1)));
        }
        let told = cells.iter().map(|(p, before, after)| {
            let told = format!("{} → {}", entered(before), entered(after));
            if cells.len() == 1 {
                told
            } else {
                format!("{p}: {told}")
            }
        });
        told.collect::<Vec<_>>().join(", ")
    };
    let n = r.items.len() + r.notes.len();
    let found = match n {
        0 => "No changes by agents to review.".into(),
        1 => "An agent made 1 change.".into(),
        n => format!("An agent made {} changes.", grouped(n as f64, 0)),
    };
    let anew = r.is_anew.then(|| {
        words("The table has changed. This list is new.".into(), t.text).key("review-anew")
    });
    let items = r.items.iter().zip(&r.places).enumerate();
    let items = items.map(|(i, (item, place))| {
        let button = |what: &str, label: &str| {
            ui::push(t, &format!("review-{what}-{i}"), label, false)
                .px(10.0)
                .label(format!("{label} {place}"))
        };
        row()
            .key(format!("review-{i}"))
            .w_full()
            .py(6.0)
            .gap(6.0)
            .items_center()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(words(short(place.clone()), t.text).truncate())
                    .child(words(short(change(item)), t.muted).truncate()),
            )
            .child(
                button("show", "Show").on_press(move |s: &mut App, tx: &mut Tx| s.show_edit(i, tx)),
            )
            .child(
                button("keep", "Keep")
                    .on_press(move |s: &mut App, tx: &mut Tx| s.keep_edits(Some(i), tx)),
            )
            .child(
                button("revert", "Revert")
                    .on_press(move |s: &mut App, tx: &mut Tx| s.revert_edits(Some(i), tx)),
            )
    });
    let rest = |n: usize| {
        (n > LISTED).then(|| {
            let more = grouped((n - LISTED) as f64, 0);
            words(format!("And {more} more."), t.muted)
        })
    };
    let notes = r.notes.iter().take(LISTED).enumerate().map(|(i, note)| {
        let more = if note.held.len() > TOLD { "…" } else { "" };
        let held = list(&mut note.held.iter().take(TOLD));
        let said = match held.as_str() {
            "" => note.said.clone(),
            held => format!("{}: {held}{more}", note.said),
        };
        words(short(said), t.text)
            .key(format!("review-note-{i}"))
            .truncate()
            .w_full()
    });
    let about_notes = (!r.notes.is_empty()).then(|| {
        let said = if r.is_alone {
            "Revert All takes these back too:"
        } else {
            "Revert All can’t take these back, as the table was changed or partly kept since. Undo \
             and Earlier Versions can:"
        };
        words(said.into(), t.muted)
            .key("review-about-notes")
            .wrap()
            .w_full()
    });
    let is_on = app.is_reviewed(&r.on);
    let on = r.on.clone();
    let switch = ui::check(
        t,
        "review-on",
        "Review agents’ changes to this table",
        is_on,
    )
    .on_press(move |s: &mut App| s.set_reviewed(&on, !is_on));
    let can_revert = !r.items.is_empty() || (r.is_alone && !r.notes.is_empty());
    let revert = can_revert.then(|| {
        ui::push(t, "review-revert-all", "Revert All", false)
            .on_press(|s: &mut App, tx: &mut Tx| s.revert_edits(None, tx))
    });
    let keep = (n > 0).then(|| {
        ui::push(t, "review-keep-all", "Keep All", false)
            .on_press(|s: &mut App, tx: &mut Tx| s.keep_edits(None, tx))
    });
    Dialog::new("review", "Agent Changes")
        .open(true)
        .close_button(false)
        .fit()
        .width(620.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(close)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(words(found, t.text).key("review-found").role("status"))
                .children(anew)
                .child(col().w_full().children(items).children(rest(r.items.len())))
                .children(about_notes)
                .children(notes)
                .children(rest(r.notes.len()))
                .child(switch),
        )
        .footer(
            row().gap(8.0).children(revert).children(keep).child(
                ui::push(t, "review-done", "Done", true)
                    .default_button()
                    .autofocus()
                    .on_press(close),
            ),
        )
        .build(&kit, layer);
}
