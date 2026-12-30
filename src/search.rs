//! The sidebar's search: tables by name, and cells by what they show on any sheet.

use std::cell::RefCell;
use std::collections::HashMap;

use rune::{Align, El, LiveRegion, Tx, col, row, text};

use crate::app::{App, now_serial};
use crate::engine::value::grouped;
use crate::engine::{Calc, Pos};
use crate::grid;
use crate::store::{Doc, SheetId};
use crate::theme::{Theme, font};

/// How many cells of a table are listed at first, and once all are asked for.
const FEW: usize = 3;
const MANY: usize = 100;

/// A cell that has what is being looked for.
#[derive(Clone)]
pub struct Hit {
    pub sheet: SheetId,
    pub pos: Pos,
    /// What it shows, or what was typed when only that matches.
    pub text: String,
}

struct Cell {
    sheet: SheetId,
    pos: Pos,
    shown: String,
    /// What was typed, where that is something else.
    typed: Option<String>,
}

impl Cell {
    /// The text of it that has `query`, which is in lower case.
    fn found(&self, query: &str) -> Option<&str> {
        let has = |s: &&str| s.to_lowercase().contains(query);
        (Some(&*self.shown).filter(has)).or_else(|| self.typed.as_deref().filter(has))
    }
}

/// When a table was looked at: what changes when its cells or their results do.
type When = (u64, i64, i64);

/// What the cells of a table show, which takes a while to work out, and which of them match.
struct Looked {
    when: When,
    cells: Vec<Cell>,
    query: String,
    hits: Vec<usize>,
}

impl Looked {
    fn new(doc: &Doc, when: When) -> Self {
        let mut calc = Calc::default();
        calc.run(&doc.book(), now_serial());
        let mut cells = Vec::new();
        for (k, sheet) in doc.sheets.iter().enumerate() {
            let from = cells.len();
            for (pos, cell) in sheet.grid.cells() {
                if cell.input.is_empty() {
                    continue;
                }
                let shown = calc.on(k).display(&sheet.grid, *pos);
                let typed = (*cell.input != *shown).then(|| cell.input.to_string());
                cells.push(Cell {
                    sheet: sheet.id,
                    pos: *pos,
                    shown,
                    typed,
                });
            }
            cells[from..].sort_unstable_by_key(|c| (c.pos.row, c.pos.col));
        }
        Self {
            when,
            cells,
            query: String::new(),
            hits: Vec::new(),
        }
    }

    fn look_for(&mut self, query: &str) {
        if self.query != query {
            self.query = query.into();
            self.hits = (self.cells.iter().enumerate())
                .filter(|(_, c)| c.found(query).is_some())
                .map(|(k, _)| k)
                .collect();
        }
    }
}

/// What the search keeps while there is something to look for.
#[derive(Default)]
pub struct Search {
    looked: RefCell<HashMap<String, Looked>>,
    /// The table all of whose cells are listed, and for which search.
    all: Option<(String, String)>,
}

impl App {
    fn query(&self) -> String {
        self.search.text.trim().to_lowercase()
    }

    /// Runs `f` with the cells of a table that match.
    fn with_found<T>(&self, doc: &Doc, query: &str, f: impl FnOnce(&Looked) -> T) -> T {
        // TODAY() shows something else tomorrow.
        let when = (doc.revision, doc.modified, now_serial().floor() as i64);
        let mut all = self.searched.looked.borrow_mut();
        let looked = match all.remove(&doc.id) {
            Some(looked) if looked.when == when => looked,
            _ => Looked::new(doc, when),
        };
        let looked = all.entry(doc.id.clone()).or_insert(looked);
        looked.look_for(query);
        f(looked)
    }

    /// The tables that match the search, in list order.
    pub fn listed(&self) -> impl Iterator<Item = &Doc> {
        let q = self.query();
        if q.is_empty() {
            self.searched.looked.borrow_mut().clear();
        }
        let docs: Box<dyn Iterator<Item = &Doc>> = if self.showing_deleted {
            Box::new(self.deleted.iter().map(|d| &d.doc))
        } else {
            Box::new(self.docs.iter())
        };
        docs.filter(move |d| {
            q.is_empty()
                || is_named(d, &q)
                || self.with_found(d, &q, |looked| !looked.hits.is_empty())
        })
    }

    /// The first matching cells of a table, and how many there are.
    pub fn hits_in(&self, doc: &Doc, most: usize) -> (Vec<Hit>, usize) {
        let q = self.query();
        if q.is_empty() {
            return (Vec::new(), 0);
        }
        self.with_found(doc, &q, |looked| {
            let hits = (looked.hits.iter().take(most)).map(|k| {
                let c = &looked.cells[*k];
                Hit {
                    sheet: c.sheet,
                    pos: c.pos,
                    text: c.found(&q).unwrap_or_default().into(),
                }
            });
            (hits.collect(), looked.hits.len())
        })
    }

    /// Opens the first table that matches, at its first matching cell unless its name matches.
    pub fn open_first(&mut self, tx: &mut Tx) {
        let q = self.query();
        let Some(doc) = self.listed().next() else {
            return;
        };
        let id = doc.id.clone();
        let hit = (!is_named(doc, &q) && !self.showing_deleted)
            .then(|| self.hits_in(doc, 1).0.pop())
            .flatten();
        match hit {
            Some(hit) => self.go_to(&id, hit.sheet, hit.pos, tx),
            None => self.select_doc(&id, tx),
        }
    }

    /// Shows a cell of any table.
    pub fn go_to(&mut self, id: &str, sheet: SheetId, pos: Pos, tx: &mut Tx) {
        // An entry being typed is kept, and a formula doesn't take the cell as a reference.
        self.settle(tx);
        self.select_doc(id, tx);
        // It may have gone since it was listed.
        if self.doc().id != id || self.doc().position(sheet).is_none() {
            return;
        }
        self.show_sheet(sheet, tx);
        if self.hidden.has(pos.row) && !self.offer_to_clear_filters(tx) {
            return;
        }
        self.select(pos, pos);
        grid::reveal(self, pos, tx);
        tx.blur();
        tx.announce(
            format!("{pos}, {}", self.doc().sheet().name),
            LiveRegion::Polite,
        );
    }
}

/// Whether a table's name has it, or a sheet's when there are several to tell apart.
fn is_named(doc: &Doc, query: &str) -> bool {
    doc.title.to_lowercase().contains(query)
        || (doc.sheets.len() > 1
            && (doc.sheets.iter()).any(|s| s.name.to_lowercase().contains(query)))
}

/// The matching cells to list below a table's name.
pub fn hits(app: &App, t: &Theme, doc: &Doc) -> Option<El> {
    let q = app.query();
    let is_all = (app.searched.all.as_ref()).is_some_and(|(id, on)| *id == doc.id && *on == q);
    let (hits, count) = app.hits_in(doc, if is_all { MANY } else { FEW });
    if hits.is_empty() {
        return None;
    }
    let line = |key: String| {
        row()
            .key(key)
            .role("button")
            .focusable(true)
            .w_full()
            .h(24.0)
            .px(10.0)
            .gap(6.0)
            .items_center()
            .radius(6.0)
            .hover(t.hover)
    };
    let words = |s: String, ink| text(s).font(font(12.0, 400.0)).color(ink).truncate();
    let shown = hits.len();
    let rows = hits.into_iter().map(|hit| {
        let sheet = doc.position(hit.sheet).map(|k| &doc.sheets[k].name);
        let place = match sheet.filter(|_| doc.sheets.len() > 1) {
            Some(name) => format!("{name} {}", hit.pos),
            None => hit.pos.to_string(),
        };
        // A long text shows the part that matches.
        let found = around(&hit.text, &q);
        let id = doc.id.clone();
        line(format!("hit-{}-{}-{}", doc.id, hit.sheet, hit.pos))
            .label(format!("{place}, {found}"))
            .on_press(move |s: &mut App, tx: &mut Tx| s.go_to(&id, hit.sheet, hit.pos, tx))
            .child(words(place, t.muted).max_w(110.0))
            .child(words(found, t.text).grow(1.0).min_w(0.0))
    });
    let more = (count > shown).then(|| {
        let left = grouped((count - shown) as f64, 0);
        if is_all {
            words(format!("And {left} more"), t.muted)
                .align(Align::Start)
                .px(10.0)
        } else {
            let id = doc.id.clone();
            let label = format!("Show {left} more");
            line(format!("more-{}", doc.id))
                .label(label.clone())
                .on_press(move |s: &mut App, _: &mut Tx| {
                    s.searched.all = Some((id.clone(), s.query()))
                })
                .child(words(label, t.accent))
        }
    });
    Some(
        col()
            .key(format!("hits-{}", doc.id))
            .w_full()
            .pb(4.0)
            .children(rows)
            .children(more),
    )
}

/// The part of `text` from a little before `query` on, on one line.
fn around(text: &str, query: &str) -> String {
    const BEFORE: usize = 8;
    const LONGEST: usize = 80;
    let chars: Vec<char> = text.chars().collect();
    let at = (0..chars.len())
        .find(|i| {
            let mut rest = chars[*i..].iter().flat_map(|c| c.to_lowercase());
            query.chars().all(|q| rest.next() == Some(q))
        })
        .unwrap_or(0);
    let from = if at > 2 * BEFORE { at - BEFORE } else { 0 };
    let part = (chars[from..].iter().take(LONGEST)).map(|c| if c.is_control() { ' ' } else { *c });
    (from > 0).then_some('…').into_iter().chain(part).collect()
}
