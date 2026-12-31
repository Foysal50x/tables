//! What the window shows, and the table-level things a person does: open, make, rename, undo.

use std::cell::Cell as StdCell;
use std::collections::HashSet;
use std::rc::Rc;

use rune::prefs::Prefs;
use rune::time::{SystemTime, UNIX_EPOCH};
use rune::{LocalTime, PopupMenuRequest, TextEdit, Tx};
use rune_kit::headless::TabDragState;

use crate::chart::Charting;
use crate::check::Checking;
use crate::clean::Cleaning;
use crate::commands::Commands;
use crate::edit::{Editing, Place};
use crate::engine::chart::Data;
use crate::engine::date::Order;
use crate::engine::filter::Hidden;
use crate::engine::highlight::Marks;
use crate::engine::{Calc, Cell, Pos, Rect, Results, Sheet, Splice, Style, date};
use crate::filter::Filtering;
use crate::find::Finder;
use crate::grid::{self, Band};
use crate::health::Checkup;
use crate::highlight::Highlighting;
use crate::import::Import;
use crate::reminders::Reminding;
use crate::review::{Review, Reviewing};
use crate::samples;
use crate::scenario::Comparing;
use crate::search::Search;
use crate::store::{self, Deleted, Doc, NamedSheet, Selection, SheetId};
use crate::summarize::Summarizing;
use crate::swipe::Swipe;
use crate::versions::Viewing;
use crate::why::Asked;
use crate::workbook::Workbook;

/// This fork's own, so it never shares saved tables with the official app, `app.tables`.
pub const APP_ID: &str = "io.github.foysal50x.tables";
/// Seconds of quiet after an edit before it's written.
const SAVE_AFTER: f64 = 0.4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popover {
    TextColor,
    Fill,
    /// The apps whose agents can work in the tables.
    #[cfg(unix)]
    Agents,
}

/// Cells on the clipboard, kept so a paste inside the app carries formulas and styles.
#[derive(Clone)]
pub struct Clip {
    /// The text also given to the system clipboard. Another app's copy replaces it there, and
    /// then this no longer applies.
    pub text: String,
    pub doc: String,
    pub sheet: SheetId,
    pub rect: Rect,
    /// The merged cells in it.
    pub merges: Vec<Rect>,
    /// The rows of it that were in view, which are those copied.
    pub rows: Vec<u32>,
    pub cells: Vec<Cell>,
    /// The same without formulas, as they were when copied.
    pub values: Vec<Cell>,
    pub cut: bool,
}

/// How copied cells go in.
#[derive(Clone, Copy, PartialEq)]
pub enum Paste {
    /// With their formulas and looks.
    All,
    Values,
    /// With rows as columns.
    Turned,
}

/// What a held pointer is doing in the grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    Select,
    /// On a cell's checkbox, which toggles when let go there.
    Check(Pos),
    Columns,
    Rows,
    /// Writing a reference into the formula being edited.
    Point(Pos),
    Fill(Rect),
    Resize {
        col: u32,
        from: f32,
    },
}

pub struct App {
    pub docs: Vec<Doc>,
    /// Index into `docs` of the table on screen.
    pub open: usize,
    /// The results of every sheet of the open table.
    pub book: Calc,
    /// The rows of the sheet on screen that its filters leave out of view.
    pub hidden: Hidden,
    /// The row last typed in, which stays in view until the active cell leaves it. A new row
    /// would go out of view at its first cell otherwise.
    pub entered: Option<u32>,
    pub editing: Option<Editing>,
    /// The text being edited in a cell or the formula bar.
    pub input: TextEdit,
    pub title: TextEdit,
    /// The sheet whose tab is a field for its name, and the text in it.
    pub naming: Option<SheetId>,
    pub sheet_name: TextEdit,
    pub tab_drag: TabDragState,
    pub search: TextEdit,
    pub searched: Search,
    pub finder: Finder,
    pub commands: Commands,
    pub filtering: Filtering,
    pub checking: Checking,
    pub charting: Charting,
    pub comparing: Comparing,
    /// What the charts of the sheet on screen draw.
    pub charts: Vec<Data>,
    /// A file to import, or why it can't be.
    pub importing: Option<Import>,
    pub workbook: Option<Workbook>,
    /// A highlight rule being made or changed, and the text it looks for.
    pub highlighting: Option<Highlighting>,
    pub rule_text: TextEdit,
    /// A look at what cleaning up would change.
    pub cleaning: Option<Cleaning>,
    /// The likely mistakes found in the open table.
    pub checkup: Option<Checkup>,
    /// Why a number changed, being told.
    pub asked: Option<Asked>,
    /// The changes agents made in the open table, being looked at.
    pub reviewing: Option<Reviewing>,
    /// How many of those there are.
    pub agent_changes: usize,
    /// The change being made is an agent's.
    pub by_agent: bool,
    /// A summary being set up.
    pub summarizing: Option<Summarizing>,
    /// A calendar file of dates being set up.
    pub reminding: Option<Reminding>,
    /// What the rules of the sheet on screen fill.
    pub marks: Marks,
    /// The cells of the sheet on screen that hold what they may not.
    pub broken: HashSet<Pos>,
    /// An earlier version of the open table, on screen in its place.
    pub viewing: Option<Viewing>,
    /// For what is answered later, by the browser or another thread.
    #[cfg(any(target_os = "macos", target_arch = "wasm32"))]
    pub handle: Option<rune::AppHandle<Self>>,
    /// How dates typed here are read.
    pub dates: Order,
    pub sidebar: bool,
    pub popover: Option<Popover>,
    /// A context menu on platforms without native ones.
    pub menu: Option<PopupMenuRequest>,
    pub swipe: Swipe,
    /// Deleted tables, newest first.
    pub deleted: Vec<Deleted>,
    /// How many saved tables this version can't read. They stay saved as they are.
    pub unreadable: usize,
    /// The list shows the deleted tables instead.
    pub showing_deleted: bool,
    /// Tables deleted since the last edit, which Undo brings back, last one first.
    undeletes: Vec<String>,
    pub clip: Option<Clip>,
    pub hold: Option<Hold>,
    /// Return goes back to the column a run of Tabs began in.
    pub tab_from: Option<u32>,
    /// The grid's scroll offset, updated as it scrolls without redrawing the view.
    pub scroll: Rc<StdCell<[f32; 2]>>,
    /// The grid viewport's rect in the window.
    pub viewport: [f32; 4],
    /// The rows and columns currently drawn.
    pub band: Band,
    pub prefs: Prefs,
    #[cfg(not(target_arch = "wasm32"))]
    pub link: crate::sync::Link,
    #[cfg(unix)]
    pub connect: crate::connect::Connect,
    #[cfg(unix)]
    pub updates: crate::update::Updates,
    /// When unsaved edits are due to be written, on the window's clock.
    save_at: Option<f64>,
    /// The ids of the tables those edits are in.
    unsaved: Vec<String>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The local date and time as a spreadsheet serial.
pub fn now_serial() -> f64 {
    let ms = now_ms();
    let offset = i64::from(LocalTime::at(ms).offset) * 1000;
    (ms + offset) as f64 / 86_400_000.0 + date::UNIX_EPOCH
}

impl App {
    pub fn launch() -> Self {
        #[cfg_attr(not(target_arch = "wasm32"), expect(unused_mut))]
        let mut app = Self::with(Prefs::open(APP_ID));
        #[cfg(target_arch = "wasm32")]
        {
            app.dates = crate::region::system();
        }
        app
    }

    pub fn with(mut prefs: Prefs) -> Self {
        let saved = store::load(&prefs);
        let deleted = store::load_deleted(&mut prefs, now_ms());
        let unreadable = store::unreadable(&prefs);
        let fresh = saved.is_none();
        let mut docs = saved.unwrap_or_else(|| samples::all(now_ms()));
        if docs.is_empty() {
            let id = if store::is_unreadable(&prefs, "first") {
                now_ms().to_string()
            } else {
                "first".into()
            };
            docs.push(Doc::new(id, String::new(), now_ms(), Sheet::default()));
        }
        docs.sort_by_key(|d| std::cmp::Reverse(d.modified));
        let mut app = Self {
            docs,
            open: 0,
            book: Calc::default(),
            editing: None,
            input: TextEdit::new(""),
            title: TextEdit::new(""),
            naming: None,
            sheet_name: TextEdit::new(""),
            tab_drag: TabDragState::default(),
            search: TextEdit::new(""),
            searched: Search::default(),
            finder: Finder::default(),
            commands: Commands::default(),
            filtering: Filtering::default(),
            checking: Checking::default(),
            charting: Charting::default(),
            comparing: Comparing::default(),
            charts: Vec::new(),
            hidden: Hidden::default(),
            entered: None,
            importing: None,
            workbook: None,
            highlighting: None,
            cleaning: None,
            checkup: None,
            asked: None,
            reviewing: None,
            agent_changes: 0,
            by_agent: false,
            summarizing: None,
            reminding: None,
            rule_text: TextEdit::new(""),
            marks: Marks::default(),
            broken: HashSet::new(),
            viewing: None,
            #[cfg(any(target_os = "macos", target_arch = "wasm32"))]
            handle: None,
            dates: Order::default(),
            sidebar: true,
            popover: None,
            menu: None,
            swipe: Swipe::default(),
            deleted,
            unreadable,
            showing_deleted: false,
            undeletes: Vec::new(),
            clip: None,
            hold: None,
            tab_from: None,
            scroll: Rc::default(),
            viewport: [0.0, 0.0, 900.0, 700.0],
            band: Band::default(),
            prefs,
            #[cfg(not(target_arch = "wasm32"))]
            link: Default::default(),
            #[cfg(unix)]
            connect: Default::default(),
            #[cfg(unix)]
            updates: Default::default(),
            save_at: None,
            unsaved: Vec::new(),
        };
        if fresh {
            for doc in &app.docs {
                store::save(&mut app.prefs, doc);
            }
            store::save_ids(&mut app.prefs, &app.docs);
        }
        #[cfg(not(target_arch = "wasm32"))]
        app.load_link();
        app.show(0);
        app
    }

    /// What is on screen: the open table, or an earlier version of it.
    pub fn doc(&self) -> &Doc {
        (self.viewing.as_ref()).map_or(&self.docs[self.open], |v| &v.doc)
    }

    pub fn doc_mut(&mut self) -> &mut Doc {
        match &mut self.viewing {
            Some(v) => &mut v.doc,
            None => &mut self.docs[self.open],
        }
    }

    pub fn sheet(&self) -> &Sheet {
        &self.doc().sheet().grid
    }

    /// The results of the sheet on screen.
    pub fn calc(&self) -> &Results {
        self.book.on(self.doc().active())
    }

    /// What is selected on the sheet on screen, by its two corners. Merged cells are selected by
    /// the one that shows.
    pub fn sel(&self) -> Selection {
        let (sheet, sel) = (self.sheet(), self.doc().sheet().sel);
        if sheet.has_lines(sel.rect()) {
            return sel;
        }
        Selection {
            active: sheet.block(sel.active).min,
            far: sheet.block(sel.far).min,
        }
    }

    /// All the cells that are selected.
    pub fn selected(&self) -> Rect {
        self.sheet().whole(self.sel().rect())
    }

    fn show(&mut self, i: usize) {
        self.open = i;
        self.viewing = None;
        self.title = TextEdit::new(self.doc().title.clone());
        self.look();
    }

    /// Starts over with whichever sheet is now on screen.
    pub fn look(&mut self) {
        self.editing = None;
        self.popover = None;
        self.highlighting = None;
        self.cleaning = None;
        self.checkup = None;
        self.asked = None;
        self.reviewing = None;
        self.summarizing = None;
        self.reminding = None;
        self.filtering.open = false;
        self.checking.open = false;
        self.charting = Charting::default();
        self.comparing = Comparing::default();
        self.entered = None;
        self.hold = None;
        self.tab_from = None;
        self.naming = None;
        self.tab_drag = TabDragState::default();
        self.scroll.set(self.doc().sheet().scroll);
        self.recalc();
        self.band = grid::band(self);
    }

    /// Scrolls to where the sheet on screen was left, and shows its tab.
    pub fn return_to(&self, tx: &mut Tx) {
        let [x, y] = self.scroll.get();
        tx.scroll_to_instant(grid::SCROLLER, x, y);
        tx.scroll_into_view(crate::sheets::tab_key(self.doc().sheet().id));
        tx.instant();
    }

    /// Notes how far the sheet on screen is scrolled, for coming back to it.
    pub fn keep_scroll(&mut self) {
        let at = self.scroll.get();
        self.doc_mut().sheet_mut().scroll = at;
    }

    /// Puts another sheet of the open table on screen.
    pub fn show_sheet(&mut self, id: SheetId, tx: &mut Tx) {
        if self.doc().sheet().id == id {
            return;
        }
        if self.can_point() {
            self.look_away(id, tx);
            return;
        }
        self.settle(tx);
        self.doc_mut().activate(id);
        self.look();
        self.return_to(tx);
        tx.blur();
    }

    /// Shows another sheet to point at its cells, leaving the formula open in the formula bar.
    fn look_away(&mut self, id: SheetId, tx: &mut Tx) {
        self.keep_scroll();
        self.doc_mut().activate(id);
        let editing = self.editing.take();
        self.look();
        self.editing = editing;
        if let Some(e) = &mut self.editing {
            e.place = Place::Bar;
        }
        self.return_to(tx);
        tx.focus(Place::Bar.key(), false);
    }

    /// Comes back to the sheet a formula is being typed in.
    pub fn look_back(&mut self, id: SheetId, tx: &mut Tx) {
        if self.doc().sheet().id != id {
            self.keep_scroll();
            self.doc_mut().activate(id);
            self.look();
            self.return_to(tx);
        }
    }

    pub fn recalc(&mut self) {
        let doc = (self.viewing.as_ref()).map_or(&self.docs[self.open], |v| &v.doc);
        let now = now_serial();
        self.book.run(&doc.book(), now);
        self.marks = Marks::new(&doc.sheet().grid, self.book.on(doc.active()), now);
        self.broken = doc.sheet().grid.broken(self.book.on(doc.active()));
        self.refilter();
        self.count_agent_changes();
    }

    /// A cell's style as drawn, with the fill a rule gives it.
    pub fn drawn_style(&self, p: Pos) -> Style {
        let mut style = self.sheet().style(p);
        style.fill = self.marks.fill(p).or(style.fill);
        style
    }

    /// Runs one undoable change to the sheet on screen.
    pub fn change(&mut self, tx: &mut Tx, f: impl FnOnce(&mut Sheet)) {
        if self.viewing.is_some() {
            return;
        }
        self.change_at(self.open, self.doc().active(), tx, f);
    }

    /// Runs one undoable change to sheet `k` of the table at `i`, which then heads the list.
    pub fn change_at(&mut self, i: usize, k: usize, tx: &mut Tx, f: impl FnOnce(&mut Sheet)) {
        let on = self.docs[i].sheets[k].id;
        self.edit_at(i, on, tx, |doc| f(&mut doc.sheets[k].grid));
    }

    /// Inserts or deletes rows or columns of a sheet, as one undoable change.
    pub fn splice_at(&mut self, i: usize, k: usize, edit: Splice, tx: &mut Tx) {
        let on = self.docs[i].sheets[k].id;
        self.edit_at(i, on, tx, |doc| doc.splice(k, edit));
    }

    /// Runs one undoable change to the whole table at `i`, which then heads the list. Undoing it
    /// shows the sheet `on`. What is on screen stays there unless the change took it away.
    pub fn edit_at(&mut self, i: usize, on: SheetId, tx: &mut Tx, f: impl FnOnce(&mut Doc)) {
        let is_open = i == self.open;
        if is_open {
            self.keep_scroll();
        }
        // Without review, what an agent does counts as a person's.
        let is_reviewed = self.by_agent && self.is_reviewed(&self.docs[i].id);
        let doc = &mut self.docs[i];
        let begins = is_reviewed && doc.review.is_none() && !doc.is_agents;
        let shown = doc.sheet().id;
        let step = doc.step(on);
        if begins {
            doc.review = Some(Review::new(step.clone()));
        } else if let Some(review) = &mut doc.review {
            review.begin(is_reviewed);
        }
        f(doc);
        doc.activate(shown);
        if doc.is_same(&step) {
            doc.review = step.review;
            return;
        }
        doc.is_agents &= self.by_agent;
        doc.follow(is_reviewed);
        let renamed = !doc.is_titled(&step);
        for sheet in &mut doc.sheets {
            sheet.select(sheet.sel);
        }
        doc.push_undo(step);
        doc.redo.clear();
        if is_open && renamed {
            self.title = TextEdit::new(self.docs[i].title.clone());
        }
        let is_gone = self.docs[i].sheet().id != shown;
        self.touched_at(i, tx);
        if is_open && is_gone {
            self.look();
            self.return_to(tx);
        }
    }

    fn touched(&mut self, tx: &mut Tx) {
        self.touched_at(self.open, tx);
    }

    /// Marks a table edited now, which moves it to the top of the list.
    pub fn touched_at(&mut self, i: usize, tx: &mut Tx) {
        self.undeletes.clear();
        let mut doc = self.docs.remove(i);
        doc.modified = now_ms();
        doc.revision += 1;
        if !self.unsaved.contains(&doc.id) {
            self.unsaved.push(doc.id.clone());
        }
        self.docs.insert(0, doc);
        if i == self.open {
            self.open = 0;
            self.recalc();
            self.band = grid::band(self);
        } else if i > self.open {
            self.open += 1;
        }
        let due = tx.clock() + SAVE_AFTER;
        self.save_at = Some(due);
        tx.wake_at(due);
    }

    pub fn undo(&mut self, tx: &mut Tx, redo: bool) {
        if !redo && let Some(id) = self.undeletes.pop() {
            self.showing_deleted = false;
            self.restore(&id, tx);
            return;
        }
        self.keep_scroll();
        let doc = self.doc_mut();
        let from = if redo { &mut doc.redo } else { &mut doc.undo };
        let Some(step) = from.pop() else {
            return;
        };
        let shown = doc.sheet().id;
        let back = doc.go_to(step);
        if redo {
            doc.undo.push(back);
        } else {
            doc.redo.push(back);
        }
        let is_other = doc.sheet().id != shown;
        self.title = TextEdit::new(self.doc().title.clone());
        self.touched(tx);
        if is_other {
            self.look();
            self.return_to(tx);
        }
        grid::reveal(self, self.sel().active, tx);
    }

    /// Writes unsaved edits once they are due. Runs every frame.
    pub fn poll(&mut self, clock: f64, tx: &mut Tx) -> bool {
        match self.save_at {
            Some(due) if clock >= due => self.save(),
            Some(due) => tx.wake_at(due),
            None => {}
        }
        let moved = self.leave_hidden(tx);
        self.poll_swipe(clock, tx) || moved
    }

    pub fn save(&mut self) {
        if self.save_at.take().is_some() {
            for id in std::mem::take(&mut self.unsaved) {
                if let Some(doc) = self.docs.iter().find(|d| d.id == id) {
                    store::save(&mut self.prefs, doc);
                }
            }
            store::save_ids(&mut self.prefs, &self.docs);
            #[cfg(not(target_arch = "wasm32"))]
            self.tables_saved();
        }
    }

    /// Leaves whatever is being edited, keeping it.
    pub fn settle(&mut self, tx: &mut Tx) {
        // What a person typed is theirs, also when an agent opens another table.
        let by_agent = std::mem::take(&mut self.by_agent);
        self.commit(tx);
        self.name_sheet(tx);
        self.rename(tx);
        self.by_agent = by_agent;
        self.keep_scroll();
        self.save();
    }

    pub fn select_doc(&mut self, id: &str, tx: &mut Tx) {
        self.swipe.close();
        self.leave_version(tx);
        if self.doc().id == id {
            return;
        }
        self.settle(tx);
        if let Some(i) = self.docs.iter().position(|d| d.id == id) {
            self.show(i);
            self.return_to(tx);
            tx.blur();
        }
    }

    pub fn new_doc(&mut self, title: &str, sheets: Vec<NamedSheet>, tx: &mut Tx) {
        self.swipe.close();
        self.settle(tx);
        self.search.clear();
        self.showing_deleted = false;
        self.add_doc(title, sheets);
        self.show(0);
        self.touched(tx);
        self.return_to(tx);
        tx.blur();
    }

    /// Puts a new table at the top of the list, leaving the open one on screen.
    pub fn add_doc(&mut self, title: &str, sheets: Vec<NamedSheet>) {
        let now = now_ms();
        let mut id = now;
        while self.docs.iter().any(|d| d.id == id.to_string()) {
            id += 1;
        }
        let doc = Doc::with_sheets(id.to_string(), title.into(), now, sheets);
        self.docs.insert(0, doc);
        self.open += 1;
    }

    pub fn duplicate_doc(&mut self, id: &str, tx: &mut Tx) {
        self.settle(tx);
        if let Some(d) = self.docs.iter().find(|d| d.id == id) {
            let (title, sheets) = (format!("{} copy", d.title), d.sheets.clone());
            self.new_doc(&title, sheets, tx);
        }
    }

    pub fn delete_doc(&mut self, id: &str, tx: &mut Tx) {
        self.swipe.close();
        self.settle(tx);
        if let Some(i) = self.docs.iter().position(|d| d.id == id) {
            self.remove_doc(i, tx);
            self.undeletes.push(id.into());
            #[cfg(not(target_arch = "wasm32"))]
            self.tables_saved();
        }
    }

    /// Moves the table at `i` to the deleted ones.
    pub fn remove_doc(&mut self, i: usize, tx: &mut Tx) {
        let was_open = i == self.open;
        let doc = self.docs.remove(i);
        self.deleted.insert(0, Deleted { doc, at: now_ms() });
        store::save_deleted(&mut self.prefs, &self.deleted);
        if self.docs.is_empty() {
            self.docs.push(Doc::new(
                now_ms().to_string(),
                String::new(),
                now_ms(),
                Sheet::default(),
            ));
            store::save(&mut self.prefs, &self.docs[0]);
        }
        store::save_ids(&mut self.prefs, &self.docs);
        if was_open {
            self.show(i.min(self.docs.len() - 1));
            self.return_to(tx);
        } else if i < self.open {
            self.open -= 1;
        }
    }

    /// Puts a deleted table back in the list where its date places it, and opens it.
    pub fn restore(&mut self, id: &str, tx: &mut Tx) {
        let Some(k) = self.deleted.iter().position(|d| d.doc.id == id) else {
            return;
        };
        self.swipe.close();
        self.settle(tx);
        self.undeletes.retain(|u| u != id);
        let doc = self.deleted.remove(k).doc;
        store::save_deleted(&mut self.prefs, &self.deleted);
        if self.deleted.is_empty() {
            self.showing_deleted = false;
        }
        let i = (self.docs.iter())
            .position(|d| d.modified < doc.modified)
            .unwrap_or(self.docs.len());
        self.docs.insert(i, doc);
        store::save_ids(&mut self.prefs, &self.docs);
        #[cfg(not(target_arch = "wasm32"))]
        self.tables_saved();
        self.show(i);
        self.return_to(tx);
        tx.blur();
    }

    /// Deletes a deleted table for good.
    pub fn purge(&mut self, id: &str, _: &mut Tx) {
        self.swipe.close();
        self.undeletes.retain(|u| u != id);
        self.deleted.retain(|d| d.doc.id != id);
        store::remove(&mut self.prefs, id);
        store::save_deleted(&mut self.prefs, &self.deleted);
        if self.deleted.is_empty() {
            self.showing_deleted = false;
        }
    }

    /// Whether a table has edits still to be written.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_unsaved(&self, id: &str) -> bool {
        self.unsaved.iter().any(|u| u == id)
    }

    /// Whether the title field holds a name still being typed.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_renaming(&self) -> bool {
        self.title.text.trim() != self.docs[self.open].title
    }

    /// Replaces a table with a version from elsewhere, or adds it.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn take(&mut self, id: &str, saved: store::Saved, tx: &mut Tx) {
        let Some(i) = self.docs.iter().position(|d| d.id == id) else {
            // An edit elsewhere outlives deleting it here.
            if self.deleted.iter().any(|d| d.doc.id == id) {
                self.deleted.retain(|d| d.doc.id != id);
                self.undeletes.retain(|u| u != id);
                store::save_deleted(&mut self.prefs, &self.deleted);
            }
            let doc = Doc::of(id.into(), saved);
            store::save_over(&mut self.prefs, &doc);
            self.docs.push(doc);
            return;
        };
        if i == self.open && !self.is_renaming() {
            self.title = TextEdit::new(saved.title.clone());
        }
        if i == self.open {
            self.keep_scroll();
        }
        let doc = &mut self.docs[i];
        let shown = doc.sheet().id;
        doc.take(saved);
        store::save_over(&mut self.prefs, doc);
        if i == self.open {
            if self.doc().sheet().id == shown {
                self.recalc();
                self.band = grid::band(self);
            } else {
                self.look();
                self.return_to(tx);
            }
        }
    }

    /// Takes the title field's text as the open table's name.
    pub fn rename(&mut self, tx: &mut Tx) {
        let title = self.title.text.trim().to_string();
        if title != self.docs[self.open].title {
            let on = self.docs[self.open].sheet().id;
            self.edit_at(self.open, on, tx, |doc| doc.title = title);
        }
    }
}
