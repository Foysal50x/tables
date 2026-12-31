//! The sheets of the open table: the strip of tabs under the grid, and what can be done to them.

use rune::{Align, El, Orientation, PointerPress, PopupItem, PopupMenu, TextEdit, Tx};
use rune::{col, el, row, text, text_input};
use rune_kit::headless::{TabActivation, TabStrip, TabStripItem, TabStripItemState};

use crate::app::{App, now_ms};
use crate::engine::Sheet;
use crate::store::{Doc, NamedSheet, SHEET_LIMIT, SheetId};
use crate::theme::{Theme, font, icons, text_width};
use crate::ui;

pub const STRIP_H: f32 = 34.0;
const TAB_H: f32 = 24.0;
const GAP: f32 = 2.0;
const NAME_KEY: &str = "sheet-name";

pub fn tab_key(id: SheetId) -> String {
    format!("sheet-{id}")
}

impl App {
    /// Adds a sheet to the table at `i`, after `after` or last, without showing it.
    pub fn add_sheet_at(
        &mut self,
        i: usize,
        name: String,
        grid: Sheet,
        after: Option<usize>,
        tx: &mut Tx,
    ) -> Result<SheetId, String> {
        let doc = &self.docs[i];
        if doc.sheets.len() >= SHEET_LIMIT {
            return Err(format!("A table can have {SHEET_LIMIT} sheets."));
        }
        let id = doc.fresh_id(now_ms());
        let at = after.map_or(doc.sheets.len(), |k| k + 1);
        self.edit_at(i, id, tx, |doc| {
            doc.sheets.insert(at, NamedSheet::new(id, name, grid));
        });
        Ok(id)
    }

    /// Copies sheet `k` of the table at `i` to just after it, without showing the copy.
    pub fn duplicate_sheet_at(
        &mut self,
        i: usize,
        k: usize,
        name: Option<String>,
        tx: &mut Tx,
    ) -> Result<SheetId, String> {
        let doc = &self.docs[i];
        let name = name.unwrap_or_else(|| doc.free_name(&format!("{} copy", doc.sheets[k].name)));
        let grid = doc.sheets[k].grid.clone();
        self.add_sheet_at(i, name, grid, Some(k), tx)
    }

    /// Moves sheet `k` of the table at `i` to be the `to`th.
    pub fn move_sheet_at(&mut self, i: usize, k: usize, to: usize, tx: &mut Tx) {
        let id = self.docs[i].sheets[k].id;
        let to = to.min(self.docs[i].sheets.len() - 1);
        self.edit_at(i, id, tx, |doc| {
            let sheet = doc.sheets.remove(k);
            doc.sheets.insert(to, sheet);
        });
    }

    /// Adds a sheet after the one on screen, and shows it.
    pub fn new_sheet(&mut self, name: &str, grid: Sheet, tx: &mut Tx) {
        if !self.may_have_sheets() {
            return;
        }
        self.settle(tx);
        let name = self.doc().free_name(name);
        let after = Some(self.doc().active());
        let added = self.add_sheet_at(self.open, name, grid, after, tx);
        self.show_added(added, tx);
    }

    fn show_added(&mut self, added: Result<SheetId, String>, tx: &mut Tx) {
        match added {
            Ok(id) => self.show_sheet(id, tx),
            Err(e) => tx.announce(e, rune::LiveRegion::Assertive),
        }
    }

    /// Runs a command on a sheet of the open table.
    pub fn sheet_command(&mut self, command: &str, id: SheetId, tx: &mut Tx) -> bool {
        let Some(k) = self.doc().position(id) else {
            return false;
        };
        let len = self.doc().sheets.len();
        if self.viewing.is_some() && !matches!(command, "sheet-next" | "sheet-previous") {
            return false;
        }
        match command {
            "sheet-new" => self.new_sheet("", Sheet::default(), tx),
            "sheet-rename" => self.begin_naming(id, tx),
            "sheet-duplicate" => {
                if self.may_have_sheets() {
                    self.settle(tx);
                    let added = self.duplicate_sheet_at(self.open, k, None, tx);
                    self.show_added(added, tx);
                }
            }
            "sheet-delete" => self.delete_sheet(id, tx),
            "sheet-left" if k > 0 => self.move_sheet(k, k - 1, tx),
            "sheet-right" => self.move_sheet(k, k + 1, tx),
            "sheet-next" => self.show_sheet(self.doc().sheets[(k + 1) % len].id, tx),
            "sheet-previous" => self.show_sheet(self.doc().sheets[(k + len - 1) % len].id, tx),
            _ => return false,
        }
        true
    }

    fn move_sheet(&mut self, k: usize, to: usize, tx: &mut Tx) {
        if self.viewing.is_some() {
            return;
        }
        let id = self.doc().sheets[k].id;
        self.settle(tx);
        self.move_sheet_at(self.open, k, to, tx);
        tx.scroll_into_view(tab_key(id));
    }

    /// Deletes a sheet, asking first when it holds anything. The last one stays.
    fn delete_sheet(&mut self, id: SheetId, tx: &mut Tx) {
        self.settle(tx);
        let doc = self.doc();
        let Some(k) = doc.position(id).filter(|_| doc.sheets.len() > 1) else {
            return;
        };
        let sheet = &doc.sheets[k];
        let sure = sheet.grid.cells().is_empty()
            || ui::ask(
                &format!("Delete the sheet “{}”?", sheet.name),
                "Undo brings it back while the app stays open.",
                "Delete",
            );
        if sure {
            self.edit_at(self.open, id, tx, |doc| {
                doc.remove_sheet(k);
            });
        }
    }

    /// Whether the open table may be saved in the form that holds several sheets. Asks once when
    /// a folder shares it with computers whose Tables may be older.
    pub fn may_have_sheets(&mut self) -> bool {
        !self.doc().is_plain() || self.may_need_newer("told.sheets", "tables with several sheets")
    }

    /// The same for the form that has highlight rules.
    pub fn may_have_rules(&mut self) -> bool {
        self.doc().has_rules() || self.may_need_newer("told.rules", "tables that highlight cells")
    }

    /// The same for the form that has filters.
    pub fn may_have_filters(&mut self) -> bool {
        self.doc().has_filters() || self.may_need_newer("told.filters", "tables with filters")
    }

    /// The same for the form that has frozen rows and columns.
    pub fn may_have_frozen(&mut self) -> bool {
        self.doc().has_frozen()
            || self.may_need_newer("told.frozen", "tables with frozen rows or columns")
    }

    /// The same for the form that has checks.
    pub fn may_have_checks(&mut self) -> bool {
        self.doc().has_checks()
            || self.may_need_newer("told.checks", "tables that limit what cells hold")
    }

    /// The same for the form that has charts.
    pub fn may_have_charts(&mut self) -> bool {
        self.doc().has_charts() || self.may_need_newer("told.charts", "tables with charts")
    }

    /// The same for the form that has merged cells.
    pub fn may_have_merges(&mut self) -> bool {
        self.doc().has_merges() || self.may_need_newer("told.merges", "tables with merged cells")
    }

    /// The same for the form that has scenarios.
    pub fn may_have_scenarios(&mut self) -> bool {
        self.doc().has_scenarios() || self.may_need_newer("told.scenarios", "tables with scenarios")
    }

    /// The same for all that another table has.
    pub fn may_hold(&mut self, doc: &Doc) -> bool {
        (!doc.has_sheets() || self.may_have_sheets())
            && (!doc.has_rules() || self.may_have_rules())
            && (!doc.has_filters() || self.may_have_filters())
            && (!doc.has_frozen() || self.may_have_frozen())
            && (!doc.has_checks() || self.may_have_checks())
            && (!doc.has_charts() || self.may_have_charts())
            && (!doc.has_merges() || self.may_have_merges())
            && (!doc.has_scenarios() || self.may_have_scenarios())
    }

    /// `told` is set once the person has agreed to a folder holding such tables.
    fn may_need_newer(&mut self, told: &str, what: &str) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.link.dir.is_some() && self.prefs.get::<bool>(told) != Some(true) {
            let sure = ui::ask(
                &format!("Older versions of Tables can’t open {what}."),
                "This table is kept in a folder. Other computers that use the folder need this \
                 version to see it.",
                "Continue",
            );
            if !sure {
                return false;
            }
            self.prefs.set(told, &true).ok();
        }
        // A browser has no folder.
        #[cfg(target_arch = "wasm32")]
        let _ = (told, what);
        true
    }

    /// Turns a sheet's tab into a field for its name.
    fn begin_naming(&mut self, id: SheetId, tx: &mut Tx) {
        if self.viewing.is_some() || self.naming == Some(id) || !self.may_have_sheets() {
            return;
        }
        self.settle(tx);
        self.show_sheet(id, tx);
        self.sheet_name = TextEdit::new(self.doc().sheet().name.clone());
        self.naming = Some(id);
        tx.focus(NAME_KEY, false);
        tx.instant();
    }

    /// What is wrong with the sheet name being typed.
    fn name_trouble(&self) -> Option<String> {
        let id = self.naming?;
        self.doc().check_name(&self.sheet_name.text, Some(id)).err()
    }

    /// Takes the name typed for a sheet, or leaves the old one when it can't be used.
    pub fn name_sheet(&mut self, tx: &mut Tx) {
        let Some(id) = self.naming.take() else { return };
        let doc = self.doc();
        if let (Some(k), Ok(name)) = (
            doc.position(id),
            doc.check_name(&self.sheet_name.text, Some(id)),
        ) {
            self.edit_at(self.open, id, tx, |doc| doc.rename_sheet(k, name));
        }
    }

    fn sheet_menu(&self, id: SheetId) -> PopupMenu {
        let (k, len) = (
            self.doc().position(id).unwrap_or(0),
            self.doc().sheets.len(),
        );
        PopupMenu::new()
            .item(PopupItem::new("sheet-rename", "Rename"))
            .item(PopupItem::new("sheet-duplicate", "Duplicate"))
            .separator()
            .item(PopupItem::new("sheet-left", "Move Left").enabled(k > 0))
            .item(PopupItem::new("sheet-right", "Move Right").enabled(k + 1 < len))
            .separator()
            .item(
                PopupItem::new("sheet-delete", "Delete")
                    .destructive(true)
                    .enabled(len > 1),
            )
    }

    /// Every sheet by name, for when their tabs don't fit.
    fn sheets_menu(&self) -> PopupMenu {
        let shown = self.doc().sheet().id;
        let items = (self.doc().sheets.iter())
            .map(|s| PopupItem::new(s.id.to_string(), &s.name).checked(s.id == shown));
        PopupMenu::new().items(items)
    }
}

fn tab_width(name: &str) -> f32 {
    (text_width(name, true) * 12.0 / 13.0 + 26.0).clamp(56.0, 180.0)
}

pub fn strip(app: &App, t: &Theme, hair: f32) -> El {
    let doc = app.doc();
    let tabs = doc.sheets.iter().map(|s| {
        TabStripItem::new(s.id.to_string(), s.name.clone()).pitch(tab_width(&s.name) + GAP)
    });
    let trouble = app.name_trouble();
    let field = app.naming.map(|_| app.sheet_name.clone());
    let (naming, theme) = (app.naming, *t);
    let list = TabStrip::new("sheets")
        .label("Sheets")
        .orientation(Orientation::Horizontal)
        .activation(TabActivation::Manual)
        .selected(doc.active())
        .tabs(tabs)
        .tablist(row().gap(GAP).items_center())
        .drag_state(&app.tab_drag, |s: &mut App| &mut s.tab_drag)
        .render_tab(move |tab| {
            let id: SheetId = tab.id.parse().unwrap_or_default();
            match &field {
                Some(edit) if naming == Some(id) => name_field(&theme, edit, trouble.clone()),
                _ => sheet_tab(&theme, tab, id),
            }
        })
        .on_select_tx(|s: &mut App, _, id: &str, tx: &mut Tx| {
            if let Ok(id) = id.parse()
                && s.naming != Some(id)
            {
                s.show_sheet(id, tx);
            }
        })
        .on_reorder_tx(|s: &mut App, from, to, tx: &mut Tx| s.move_sheet(from, to, tx))
        .build();
    let scroller = row()
        .key("sheets-scroller")
        .shrink()
        .min_w(0.0)
        .h_full()
        .items_center()
        .scroll_x()
        .child(list);
    let add = ui::icon_button(t, "sheet-add", "New Sheet", &icons::PLUS, false)
        .h(TAB_H)
        .on_press(ui::command("sheet-new"));
    let add = app.viewing.is_none().then_some(add);
    let mut bar = row()
        .key("sheet-strip")
        .w_full()
        .h(STRIP_H)
        .items_center()
        .gap(4.0)
        .px(8.0)
        .child(scroller)
        .children(add);
    if doc.sheets.len() > 1 {
        let all = ui::icon_button(t, "sheet-list", "All Sheets", &icons::CHEVRON, false)
            .h(TAB_H)
            .on_press(|s: &mut App, tx: &mut Tx| {
                tx.popup_menu(s.sheets_menu(), "sheet-list", |s: &mut App, id, tx| {
                    if let Some(id) = id.and_then(|id| id.parse().ok()) {
                        s.show_sheet(id, tx);
                    }
                });
            });
        bar = bar.child(all);
    }
    col()
        .w_full()
        .child(el().w_full().h(hair).fill(t.line))
        .child(bar)
}

fn sheet_tab(t: &Theme, tab: TabStripItemState, id: SheetId) -> El {
    let ink = if tab.selected { t.text } else { t.secondary };
    let weight = if tab.selected { 600.0 } else { 400.0 };
    let e = el()
        .key(tab_key(id))
        .w(tab_width(tab.label))
        .h(TAB_H)
        .center()
        .px(10.0)
        .radius(6.0)
        .help(tab.label.to_string())
        .child(
            text(tab.label.to_string())
                .font(font(12.0, weight))
                .color(ink)
                .truncate()
                .min_w(0.0),
        )
        .on_double_press(move |s: &mut App, tx: &mut Tx| s.begin_naming(id, tx))
        .on_secondary_press(move |s: &mut App, at: PointerPress, tx: &mut Tx| {
            if s.viewing.is_some() {
                return;
            }
            tx.popup_menu(s.sheet_menu(id), at, move |s: &mut App, picked, tx| {
                if let Some(command) = picked {
                    s.sheet_command(command, id, tx);
                }
            });
        });
    let e = if tab.dragging { e.opacity(0.5) } else { e };
    if tab.drop_target && !tab.dragging {
        e.fill(t.accent.alpha(0.25)).border(1.0, t.accent)
    } else if tab.selected {
        e.fill(t.accent.alpha(if t.dark { 0.28 } else { 0.14 }))
    } else {
        e.hover(t.hover).press(t.press)
    }
}

fn name_field(t: &Theme, edit: &TextEdit, trouble: Option<String>) -> El {
    let edge = if trouble.is_some() {
        t.danger
    } else {
        t.accent
    };
    let label = trouble.map_or_else(|| "Sheet name".into(), |e| format!("Sheet name. {e}"));
    let field = text_input(edit, font(12.0, 600.0))
        .key(NAME_KEY)
        .label(label.clone())
        .help(label)
        .single_line()
        .color(t.text)
        .caret(t.accent, t.accent.alpha(0.25))
        .align_y(Align::Center)
        .no_focus_ring()
        .select_all_on_focus(true)
        .w_full()
        .h_full()
        .px(8.0)
        .on_edit(|s: &mut App| &mut s.sheet_name)
        .on_input_key(|s: &mut App, ev: &rune::KeyEvent, tx: &mut Tx| {
            if ev.key != rune::Key::Escape {
                return false;
            }
            s.naming = None;
            tx.blur();
            true
        })
        .on_submit(|s: &mut App, tx| match s.name_trouble() {
            Some(e) => tx.announce(e, rune::LiveRegion::Assertive),
            None => {
                s.name_sheet(tx);
                tx.blur();
            }
        })
        .on_focus_change(|s: &mut App, on, tx| {
            if !on {
                s.name_sheet(tx);
            }
        });
    el().key("sheet-naming")
        .w(tab_width(&edit.text).max(110.0))
        .h(TAB_H)
        .radius(6.0)
        .border(1.0, edge)
        .fill(t.bg)
        .child(field)
}
