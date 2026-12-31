//! Commands from keys, menus and the toolbar, and moving around the grid.

use rune::{Key, KeyEvent, PopupItem, PopupMenu, Tx};

use crate::app::{App, Clip, Paste, Popover};
use crate::edit::Place;
use crate::engine::filter::Hidden;
use crate::engine::merge::MERGE_LIMIT;
use crate::engine::refs::Gone;
use crate::engine::refs::{MAX_COLS, MAX_ROWS};
use crate::engine::sheet::Frozen;
use crate::engine::value::{self, Money};
use crate::engine::{
    Cell, Format, HAlign, Pos, Rect, Sheet, Splice, Style, Tint, Value, col_name, delimited, paste,
};
use crate::grid;
use crate::store::{NamedSheet, Selection};
use crate::ui;
use crate::versions;

/// The commands that leave the table as it is, so an earlier version can take them.
const READING: &[&str] = &[
    "commands",
    "sidebar",
    "deleted",
    "agents",
    "copy",
    "copy-csv",
    "export",
    "export-excel",
    "export-pdf",
    "print",
    "select-all",
    "find",
    "find-next",
    "find-previous",
    "sheet-next",
    "sheet-previous",
];

/// The commands about whole tables, which close an earlier version first.
const ABOUT_TABLES: &[&str] = &[
    "new",
    "new-budget",
    "new-expenses",
    "new-inventory",
    "new-project",
    "new-content",
    "import",
    "import-sheet",
    "import-rows",
    "folder",
    "duplicate",
    "delete",
];

impl App {
    pub fn select(&mut self, active: Pos, far: Pos) {
        self.doc_mut().sheet_mut().select(Selection { active, far });
        self.popover = None;
    }

    /// Moves the active cell, or the selection's far corner when extending.
    pub fn go(&mut self, step: (i32, i32), extend: bool, tx: &mut Tx) {
        let sel = self.sel();
        let to = grid::step(self, if extend { sel.far } else { sel.active }, step);
        self.select(if extend { sel.active } else { to }, to);
        self.tab_from = None;
        grid::reveal(self, to, tx);
    }

    /// Jumps to the end of the run of filled cells, as Command-arrow does.
    fn jump(&mut self, step: (i32, i32), extend: bool, tx: &mut Tx) {
        let sel = self.sel();
        let sheet = self.sheet();
        let filled = |p: Pos| !sheet.input(p).is_empty();
        let mut p = if extend { sel.far } else { sel.active };
        let first = grid::step(self, p, step);
        let within = filled(p) && filled(first);
        p = first;
        loop {
            let next = grid::step(self, p, step);
            if next == p || (within && !filled(next)) || (!within && filled(p)) {
                break;
            }
            p = next;
        }
        self.select(if extend { sel.active } else { p }, p);
        grid::reveal(self, p, tx);
    }

    /// After Return: down a row, back to where a run of Tabs began.
    pub fn next_row(&mut self, back: bool, tx: &mut Tx) {
        let from = self.tab_from.take();
        if let Some(col) = from.filter(|_| !back) {
            let row = self.sel().active.row;
            self.select(Pos::new(col, row), Pos::new(col, row));
        }
        self.go((0, if back { -1 } else { 1 }), false, tx);
    }

    pub fn next_col(&mut self, back: bool, tx: &mut Tx) {
        let from = self.tab_from.unwrap_or(self.sel().active.col);
        self.go((if back { -1 } else { 1 }, 0), false, tx);
        self.tab_from = Some(from);
    }

    /// Keys no text field took.
    pub fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.has_dialog() {
            return false;
        }
        self.swipe.close();
        let (shift, cmd) = (ev.mods.shift, ev.mods.cmd);
        if let Key::Command(c) = &ev.key {
            let id = match (c, shift) {
                ('n', false) => "new",
                ('n', true) => "sheet-new",
                (']' | '}', true) => "sheet-next",
                ('[' | '{', true) => "sheet-previous",
                ('\\', _) => "sidebar",
                ('f', false) => "find",
                ('p', false) => "print",
                ('p', true) => "commands",
                ('g', false) => "find-next",
                ('g', true) => "find-previous",
                ('v', true) => "paste-values",
                _ if tx.text_focused() => return false,
                ('z', false) => "undo",
                ('z', true) | ('y', _) => "redo",
                ('c', _) => "copy",
                ('x', _) => "cut",
                ('b', _) => "bold",
                ('i', _) => "italic",
                ('d', _) => "fill-down",
                ('r', _) => "fill-right",
                ('a', _) => "select-all",
                _ => return false,
            };
            return self.command(id, tx);
        }
        if ev.mods.ctrl && matches!(ev.key, Key::PageDown | Key::PageUp) {
            let next = ev.key == Key::PageDown;
            return self.command(if next { "sheet-next" } else { "sheet-previous" }, tx);
        }
        if tx.text_focused() || self.editing.is_some() {
            return false;
        }
        if ev.key == Key::Down && ev.mods.alt && self.can_choose() {
            self.begin_edit(Place::Cell, None, tx);
            return true;
        }
        if let Some(step) = grid::arrow(&ev.key) {
            if cmd {
                self.jump(step, shift, tx);
            } else {
                self.go(step, shift, tx);
            }
            return true;
        }
        let page =
            ((self.viewport[3] - grid::strip_height(self)) / grid::ROW_H).max(2.0) as i32 - 1;
        match &ev.key {
            Key::Text(t) if t == " " && !cmd && !ev.mods.ctrl && self.is_checkbox() => {
                self.toggle(self.selected(), tx);
            }
            Key::Text(t) if !cmd && !ev.mods.ctrl && !t.chars().any(char::is_control) => {
                self.begin_edit(Place::Cell, Some(t), tx);
            }
            Key::Enter | Key::Function(2) => self.begin_edit(Place::Cell, None, tx),
            Key::Tab => self.next_col(shift, tx),
            Key::Backspace | Key::Delete => return self.command("clear", tx),
            Key::PageDown => self.go((0, page), shift, tx),
            Key::PageUp => self.go((0, -page), shift, tx),
            Key::Home => self.go((-(crate::engine::refs::MAX_COLS as i32), 0), shift, tx),
            Key::Escape if self.popover.is_some() => self.popover = None,
            Key::Escape if self.showing_deleted => self.showing_deleted = false,
            Key::Escape if self.finder.open && (self.clip.is_none() || self.viewing.is_some()) => {
                self.close_find(tx);
            }
            // Cells copied from it stay copied.
            Key::Escape if self.viewing.is_some() => self.leave_version(tx),
            Key::Escape => self.clip = None,
            _ => return false,
        }
        true
    }

    /// Whether the active cell shows a checkbox, or would once it is checked.
    fn is_checkbox(&self) -> bool {
        let p = self.sel().active;
        let is_bool = matches!(self.calc().value(p), Value::Bool(_));
        self.sheet().checked(p).is_some()
            || (is_bool && self.sheet().style(p).format == Format::Checkbox)
    }

    /// Checks the active cell and the other checkboxes in `r`, or unchecks them all.
    pub fn toggle(&mut self, r: Rect, tx: &mut Tx) {
        if self.viewing.is_some() {
            return;
        }
        let Some(on) = self.sheet().checked(self.sel().active) else {
            tx.announce("A formula decides this checkbox.", rune::LiveRegion::Polite);
            return;
        };
        let parts = self.in_view(r);
        self.change(tx, |s| parts.iter().for_each(|r| s.check(*r, !on)));
        let said = if on { "Unchecked." } else { "Checked." };
        tx.announce(said, rune::LiveRegion::Polite);
    }

    fn has_dialog(&self) -> bool {
        self.importing.is_some()
            || self.workbook.is_some()
            || self.highlighting.is_some()
            || self.cleaning.is_some()
            || self.checkup.is_some()
            || self.asked.is_some()
            || self.reviewing.is_some()
            || self.summarizing.is_some()
            || self.reminding.is_some()
            || self.commands.open
            || self.filtering.open
            || self.checking.open
            || self.charting.open
            || self.comparing.open
    }

    /// Whether a command does something while an earlier version is on screen.
    pub fn is_for_versions(id: &str) -> bool {
        READING.contains(&id) || ABOUT_TABLES.contains(&id)
    }

    /// Runs a named command. Menus, keys and the toolbar all come here.
    pub fn command(&mut self, id: &str, tx: &mut Tx) -> bool {
        // The menu bar still works while a dialog is open.
        if self.has_dialog() {
            return false;
        }
        if self.viewing.is_some() {
            if ABOUT_TABLES.contains(&id) {
                self.leave_version(tx);
            } else if !READING.contains(&id) {
                tx.announce(
                    "This is an earlier version. Restore it to change it.",
                    rune::LiveRegion::Polite,
                );
                return true;
            }
        }
        self.popover = None;
        // These leave a cell being edited as it is.
        match id {
            "sidebar" => {
                self.sidebar = !self.sidebar;
                return true;
            }
            "deleted" => {
                self.swipe.close();
                self.sidebar = true;
                self.showing_deleted = !self.showing_deleted && !self.deleted.is_empty();
                return true;
            }
            #[cfg(unix)]
            "agents" => {
                // The panel opens from the sidebar.
                self.sidebar = true;
                self.connect.look();
                self.popover = Some(Popover::Agents);
                return true;
            }
            // The field takes the text.
            "paste-values" if tx.text_focused() => {
                tx.request_paste();
                return true;
            }
            // From a formula, these show another sheet to point at.
            "sheet-next" | "sheet-previous" => {
                let on = self.doc().sheet().id;
                return self.sheet_command(id, on, tx);
            }
            "sum" | "average" | "count" | "min" | "max" if self.editing.is_none() => {
                self.total(id, tx);
                return true;
            }
            _ => self.commit(tx),
        }
        let r = self.selected();
        let rows = |at, count| Splice {
            cols: false,
            at,
            count,
        };
        let cols = |at, count| Splice {
            cols: true,
            at,
            count,
        };
        let shown = self.hidden.within((r.min.row, r.max.row + 1)).count();
        let (w, h) = (i64::from(r.cols()), shown as i64);
        match id {
            "new" => self.new_doc("", vec![NamedSheet::first(Default::default())], tx),
            "find" => self.open_find(tx),
            // Before there is anything to look for, these ask for it.
            "find-next" | "find-previous" => {
                if self.finder.open && !self.finder.query.text.is_empty() {
                    self.find_next(id == "find-previous", tx);
                } else {
                    self.open_find(tx);
                }
            }
            "undo" | "redo" => self.undo(tx, id == "redo"),
            "copy" | "cut" => self.copy(id == "cut", tx),
            "paste" => tx.request_paste(),
            "paste-values" => Self::read_and_paste(Paste::Values, tx),
            "paste-turned" => Self::read_and_paste(Paste::Turned, tx),
            "clear" => {
                let parts = self.in_view(r);
                self.change(tx, |s| parts.iter().for_each(|r| s.clear(*r)));
            }
            "merge" => self.merge(tx),
            "unmerge" => self.change(tx, |s| s.unmerge(r)),
            "clear-style" => self.restyle(tx, |st| *st = Style::default()),
            "select-all" => {
                let last = Pos::new(self.sheet().cols() - 1, self.sheet().rows() - 1);
                self.select(Pos::new(0, 0), last);
            }
            "bold" => {
                let on = !self.style().bold;
                self.restyle(tx, move |st| st.bold = on);
            }
            "italic" => {
                let on = !self.style().italic;
                self.restyle(tx, move |st| st.italic = on);
            }
            "left" => self.align(HAlign::Left, tx),
            "center" => self.align(HAlign::Center, tx),
            "right" => self.align(HAlign::Right, tx),
            "auto" => self.format(Format::Auto, tx),
            "number" => self.format(Format::Number, tx),
            "currency" => self.format(Format::Currency(Money::DOLLAR), tx),
            "percent" => self.format(Format::Percent, tx),
            "date" => self.format(Format::Date, tx),
            "checkbox" => self.format(Format::Checkbox, tx),
            "text" => self.format(Format::Text, tx),
            "more-decimals" => self.decimals(1, tx),
            "fewer-decimals" => self.decimals(-1, tx),
            "row-above" => self.splice(rows(r.min.row, h), tx),
            "row-below" => self.splice(rows(r.max.row + 1, h), tx),
            "col-left" => self.splice(cols(r.min.col, w), tx),
            "col-right" => self.splice(cols(r.max.col + 1, w), tx),
            "delete-rows" => {
                if self.hidden.meets(r) {
                    let gone: Vec<u32> = self.hidden.within((r.min.row, r.max.row + 1)).collect();
                    let k = self.doc().active();
                    self.edit_at(self.open, self.doc().sheet().id, tx, |doc| {
                        doc.remove_rows(k, &Gone::new(&gone));
                    });
                } else {
                    self.splice(rows(r.min.row, -h), tx);
                }
                let active = self.sel().active;
                self.select(
                    Pos::new(active.col, r.min.row),
                    Pos::new(active.col, r.min.row),
                );
            }
            "delete-cols" => {
                self.splice(cols(r.min.col, -w), tx);
                let active = self.sel().active;
                self.select(
                    Pos::new(r.min.col, active.row),
                    Pos::new(r.min.col, active.row),
                );
            }
            "sort-up" | "sort-down" => self.sort(self.sel().active.col, id == "sort-down", tx),
            "header" => self.change(tx, |s| s.header = !s.header),
            "fill-down" => self.fill_edge(true, tx),
            "fill-right" => self.fill_edge(false, tx),
            "copy-csv" => tx.copy(self.csv()),
            "import" | "import-sheet" | "import-rows" => self.import(id, tx),
            #[cfg(not(target_arch = "wasm32"))]
            "export" => self.export(tx),
            "export-excel" => self.export_excel(tx),
            #[cfg(target_os = "macos")]
            "export-pdf" => self.export_pdf(tx),
            #[cfg(any(target_os = "macos", target_arch = "wasm32"))]
            "print" => self.print(tx),
            #[cfg(not(target_arch = "wasm32"))]
            "folder" => self.pick_place(id, tx),
            "commands" => self.open_commands(),
            "versions" => self.open_versions(tx),
            "highlight" => self.open_highlight(),
            "filter" => self.open_filter(self.sel().active.col),
            "clear-filters" => self.clear_filters(tx),
            "check" => self.open_check(),
            "freeze-rows" => self.freeze(false, tx),
            "freeze-cols" => self.freeze(true, tx),
            "unfreeze" => self.change(tx, |s| s.frozen = Frozen::default()),
            "clean" => self.open_clean(),
            "health" => self.open_health(),
            "why" => self.open_why(),
            #[cfg(unix)]
            "review" => self.open_review(),
            "summarize" => self.open_summarize(),
            "reminders" => self.open_reminders(),
            "chart" => self.open_chart(),
            "scenarios" => self.open_scenarios(),
            "duplicate" => {
                let id = self.doc().id.clone();
                self.duplicate_doc(&id, tx);
            }
            "delete" => {
                let id = self.doc().id.clone();
                self.delete_doc(&id, tx);
            }
            _ if id.starts_with("sheet-") => {
                let on = self.doc().sheet().id;
                return self.sheet_command(id, on, tx);
            }
            _ if let Some(money) = id.strip_prefix("currency:").and_then(Money::from_code) => {
                self.format(Format::Currency(money), tx);
            }
            _ if id.starts_with("new-") => return self.new_from(id, tx),
            _ => match id.split_once(':').map(|(way, col)| (way, col.parse())) {
                Some((way @ ("sort-up" | "sort-down"), Ok(col))) => {
                    self.sort(col, way == "sort-down", tx);
                }
                _ => return false,
            },
        }
        true
    }

    fn splice(&mut self, edit: Splice, tx: &mut Tx) {
        self.splice_at(self.open, self.doc().active(), edit, tx);
    }

    /// The active cell's style, which the toolbar shows.
    pub fn style(&self) -> Style {
        self.sheet().style(self.sel().active)
    }

    /// The active cell's format, including one a formula took from its inputs.
    pub fn shown_format(&self) -> Format {
        self.calc()
            .values()
            .get(&self.sel().active)
            .map_or(self.style().format, |c| c.format)
    }

    pub fn restyle(&mut self, tx: &mut Tx, f: impl Fn(&mut Style)) {
        let parts = self.in_view(self.selected());
        self.change(tx, |s| parts.iter().for_each(|r| s.restyle(*r, &f)));
    }

    /// Keeps everything up to the selection's last row or column in view.
    fn freeze(&mut self, cols: bool, tx: &mut Tx) {
        let last = self.selected().max;
        let mut frozen = self.sheet().frozen;
        if cols {
            frozen.cols = last.col + 1;
        } else {
            frozen.rows = last.row + 1;
        }
        if !grid::fits(self, frozen) {
            ui::tell(
                "That would leave no room to scroll.",
                "Choose a cell nearer the start of the sheet, or make the window larger.",
            );
            return;
        }
        if !self.may_have_frozen() {
            return;
        }
        self.change(tx, |s| s.frozen = frozen);
        grid::reveal(self, self.sel().active, tx);
        let said = if cols {
            format!("Columns up to {} stay in view.", col_name(last.col))
        } else {
            format!("Rows up to {} stay in view.", last.row + 1)
        };
        tx.announce(said, rune::LiveRegion::Polite);
    }

    /// Makes one cell of those selected.
    fn merge(&mut self, tx: &mut Tx) {
        let sheet = self.sheet();
        let r = sheet.whole(sheet.trim(self.selected()));
        if r.is_single() {
            tx.announce("Select the cells to merge.", rune::LiveRegion::Polite);
            return;
        }
        if self.hidden.meets(r) {
            ui::tell(
                "Some of these rows are hidden by a filter.",
                "What they hold would be lost. Clear the filters first.",
            );
            return;
        }
        if sheet.merges().len() >= MERGE_LIMIT && !sheet.has_merges(r) {
            tell_most_merged();
            return;
        }
        let filled = r.iter().filter(|p| !sheet.input(*p).is_empty());
        let lost = filled.count().saturating_sub(1);
        if lost > 0 {
            let cells = if lost == 1 {
                "what 1 other cell holds".into()
            } else {
                format!("what {lost} other cells hold")
            };
            let sure = ui::ask(
                "Merging keeps only the first of these cells.",
                &format!("It removes {cells}. Undo brings it back."),
                "Merge",
            );
            if !sure {
                return;
            }
        }
        if self.may_have_merges() {
            self.change(tx, |s| s.merge(r));
        }
    }

    /// The parts of a selection that filters leave in view. What is done to it stays off the rest.
    fn in_view(&self, r: Rect) -> Vec<Rect> {
        if !self.hidden.meets(r) {
            return vec![r];
        }
        self.hidden.parts(self.sheet().trim(r))
    }

    fn align(&mut self, a: HAlign, tx: &mut Tx) {
        let next = (self.style().align != Some(a)).then_some(a);
        self.restyle(tx, move |st| st.align = next);
    }

    fn format(&mut self, format: Format, tx: &mut Tx) {
        self.restyle(tx, move |st| {
            st.format = format;
            st.decimals = None;
        });
    }

    pub fn tint(&mut self, fill: bool, tint: Option<Tint>, tx: &mut Tx) {
        self.commit(tx);
        self.restyle(tx, move |st| {
            if fill {
                st.fill = tint
            } else {
                st.color = tint
            }
        });
        self.popover = None;
    }

    fn decimals(&mut self, by: i8, tx: &mut Tx) {
        // Step from what the active cell shows now.
        let shown = self.calc().display(self.sheet(), self.sel().active);
        let places = shown
            .split_once('.')
            .map_or(0, |(_, f)| f.bytes().take_while(u8::is_ascii_digit).count());
        let next = (places as i8 + by).clamp(0, 10) as u8;
        self.restyle(tx, move |st| st.decimals = Some(next));
    }

    /// Sorts the selected rows by one of their columns, or the rows around a single cell.
    fn sort(&mut self, col: u32, descending: bool, tx: &mut Tx) {
        let sel = self.sel();
        let r = self.sheet().trim(sel.rect());
        let region = if r.rows() > 1 && r.cols() > 1 {
            self.sheet().sort_within(r)
        } else {
            self.sheet().sort_region(Pos::new(col, sel.active.row))
        };
        if let Some(region) = region {
            if self.sheet().merges().iter().any(|m| m.range.meets(&region)) {
                ui::tell(
                    "Some of the rows to sort have merged cells.",
                    "Unmerge them, or select only the rows to sort.",
                );
                return;
            }
            let values = self.calc().values().clone();
            let on = self.doc().sheet().id;
            self.edit_at(self.open, on, tx, |doc| {
                doc.sort(doc.active(), region, col, descending, &values);
            });
        }
    }

    /// Copies the selection's first row or column over the rest of it, or into a single cell from
    /// its neighbour.
    fn fill_edge(&mut self, down: bool, tx: &mut Tx) {
        let r = self.selected();
        let (src, dst) = if down {
            let place = self.hidden.place(r.min.row);
            let above = u32::from(r.rows() == 1);
            let top = self.hidden.at(place.saturating_sub(above));
            let row = |a, b| Rect::new(Pos::new(r.min.col, a), Pos::new(r.max.col, b));
            (row(top, top), row(top, r.max.row))
        } else {
            let left = if r.cols() == 1 {
                r.min.col.saturating_sub(1)
            } else {
                r.min.col
            };
            let col = |a, b| Rect::new(Pos::new(a, r.min.row), Pos::new(b, r.max.row));
            (col(left, left), col(left, r.max.col))
        };
        let hidden = self.hidden.clone();
        self.change(tx, |s| s.fill(src, dst, &hidden));
    }

    /// Totals the selection beneath it, or starts a total of the numbers above the active cell.
    fn total(&mut self, id: &str, tx: &mut Tx) {
        let name = id.to_uppercase();
        let r = self.sheet().trim(self.selected());
        let numbers = self.calc().summary(r, &Hidden::default()).numbers;
        if !r.is_single() && numbers > 0 {
            let row = r.max.row + 1;
            if self.hidden.has(row) {
                ui::tell(
                    "The row below is hidden by a filter.",
                    "The total would replace what is in it. Clear the filters first.",
                );
                return;
            }
            let cols: Vec<u32> = (r.min.col..=r.max.col)
                .filter(|c| {
                    self.calc()
                        .summary(
                            Rect::new(Pos::new(*c, r.min.row), Pos::new(*c, r.max.row)),
                            &Hidden::default(),
                        )
                        .numbers
                        > 0
                })
                .collect();
            self.change(tx, |s| {
                for col in &cols {
                    let above = Rect::new(Pos::new(*col, r.min.row), Pos::new(*col, r.max.row));
                    s.enter(Pos::new(*col, row), &format!("={name}({above})"));
                }
            });
            let to = Pos::new(cols[0], row);
            self.select(to, to);
            grid::reveal(self, to, tx);
            return;
        }
        let at = self.sel().active;
        let number = |row: u32| matches!(self.calc().value(Pos::new(at.col, row)), Value::Num(_));
        let mut top = at.row;
        while top > 0 && number(top - 1) {
            top -= 1;
        }
        if top < at.row {
            let above = Rect::new(Pos::new(at.col, top), Pos::new(at.col, at.row - 1));
            self.begin_edit(Place::Cell, Some(&format!("={name}({above})")), tx);
        } else {
            self.begin_edit(Place::Cell, Some(&format!("={name}(")), tx);
        }
    }

    fn copy(&mut self, cut: bool, tx: &mut Tx) {
        let rect = self.sheet().trim(self.selected());
        if cut && self.hidden.meets(rect) {
            ui::tell(
                "Some of these rows are hidden by a filter.",
                "Copy them instead, or clear the filters first.",
            );
            return;
        }
        let in_view: Vec<u32> = (self.hidden)
            .within((rect.min.row, rect.max.row + 1))
            .collect();
        let places = || {
            (in_view.iter())
                .flat_map(|row| (rect.min.col..=rect.max.col).map(|col| Pos::new(col, *row)))
        };
        let rows = in_view.iter().map(|&r| {
            (rect.min.col..=rect.max.col)
                .map(|c| self.calc().display(self.sheet(), Pos::new(c, r)))
                .collect()
        });
        let text = delimited::write(rows, '\t');
        let cells = places()
            .map(|p| self.sheet().cell(p).cloned().unwrap_or_default())
            .collect();
        let values = places()
            .map(|p| {
                (self.sheet().cell(p)).map_or_else(Cell::default, |c| {
                    paste::value_only(c, self.calc().values().get(&p))
                })
            })
            .collect();
        // Rows copied from between hidden ones come closer together than they were.
        let merges = if self.hidden.meets(rect) {
            Vec::new()
        } else {
            (self.sheet().merges().iter().map(|m| m.range))
                .filter(|m| rect.holds(m))
                .collect()
        };
        tx.copy(text.clone());
        self.clip = Some(Clip {
            text,
            // Cells of a version aren't the table's, though their places are the same.
            doc: if self.viewing.is_some() {
                String::new()
            } else {
                self.doc().id.clone()
            },
            sheet: self.doc().sheet().id,
            rect,
            merges,
            cells,
            values,
            rows: in_view,
            cut,
        });
    }

    pub fn read_and_paste(how: Paste, tx: &mut Tx) {
        tx.read_clipboard(move |s: &mut Self, content, tx| {
            if content.text().is_empty() {
                tx.announce("There is no text to paste.", rune::LiveRegion::Polite);
                return;
            }
            s.paste(content.text(), how, tx);
        });
    }

    pub fn paste(&mut self, text: &str, how: Paste, tx: &mut Tx) {
        if self.has_dialog() || self.viewing.is_some() {
            return;
        }
        self.commit(tx);
        let at = self.selected();
        // One merged cell takes what a single cell would.
        let at = if self.sel().rect().is_single() {
            Rect::cell(at.min)
        } else {
            at
        };
        // Line endings may come back changed from the system clipboard.
        let same = |a: &str, b: &str| {
            a.replace("\r\n", "\n").trim_end_matches('\n') == b.trim_end_matches('\n')
        };
        let clip = self.clip.take().filter(|c| same(text, &c.text));
        // A copy pastes again and again; a cut moves its cells once. Only all of a cell can move,
        // so a cut waits for that and its cells are copied until then.
        self.clip = clip.clone().filter(|c| !c.cut || how != Paste::All);
        // Rows copied from between hidden ones are no rectangle to turn, so what they show is.
        let clip = clip.filter(|c| how != Paste::Turned || c.rows.len() as u32 == c.rect.rows());
        let landed = if let (Some(c), Paste::Turned) = (&clip, how) {
            match self.paste_turned(c, at.min, tx) {
                Some(dst) => dst,
                None => return,
            }
        } else if let Some(mut c) = clip {
            if how == Paste::Values {
                (c.cut, c.cells) = (false, std::mem::take(&mut c.values));
            }
            let (w, h) = (c.rect.cols(), c.rows.len() as u32);
            // A copy repeats to fill a selection that is a multiple of its size.
            let dst = self.sheet().trim(at);
            let tall = self.hidden.within((dst.min.row, dst.max.row + 1)).count() as u32;
            let tiles = !c.cut && dst.cols().is_multiple_of(w) && tall.is_multiple_of(h);
            let (wide, tall) = if tiles { (dst.cols(), tall) } else { (w, h) };
            let rows: Vec<u32> = self.hidden.from(at.min.row).take(tall as usize).collect();
            let last = rows.last().map_or(at.min.row, |row| *row);
            let dst = Rect::new(at.min, Pos::new(at.min.col + wide - 1, last));
            if c.cut && (self.hidden.meets(dst) || self.hides_source(&c)) {
                ui::tell(
                    "Some of the rows are hidden by a filter.",
                    "Cells that were cut move together. Clear the filters first.",
                );
                self.clip = Some(c);
                return;
            }
            let has_merges = how == Paste::All && !c.merges.is_empty() && !self.hidden.meets(dst);
            if has_merges {
                let is_moved = c.cut && c.doc == self.doc().id && c.sheet == self.doc().sheet().id;
                let stay = (self.sheet().merges().iter())
                    .filter(|m| !dst.holds(&m.range) && !(is_moved && c.rect.holds(&m.range)))
                    .count();
                let copies = (dst.cols() / w * (tall / h)) as usize;
                if stay + c.merges.len() * copies > MERGE_LIMIT {
                    tell_most_merged();
                    self.clip = Some(c);
                    return;
                }
                if !self.may_have_merges() {
                    self.clip = Some(c);
                    return;
                }
            }
            let merges = if has_merges { c.merges } else { Vec::new() };
            let (cells, cut, src) = (c.cells, c.cut && c.doc == self.doc().id, c.rect);
            let (from, to) = (self.doc().position(c.sheet), self.doc().active());
            self.edit_at(self.open, self.doc().sheet().id, tx, |doc| {
                if let Some(from) = from.filter(|_| cut) {
                    doc.sheets[from].grid.unmerge(src);
                    for p in src.iter() {
                        doc.sheets[from].grid.put(p, Cell::default());
                    }
                }
                let names = (from.filter(|from| cut && *from != to))
                    .map(|from| (doc.sheets[from].name.clone(), doc.sheets[to].name.clone()));
                let by = (
                    i64::from(dst.min.col) - i64::from(src.min.col),
                    i64::from(dst.min.row) - i64::from(src.min.row),
                );
                let s = &mut doc.sheets[to].grid;
                if how == Paste::All {
                    s.unmerge(dst);
                }
                let places = (rows.iter().enumerate())
                    .flat_map(|(k, row)| (dst.min.col..=dst.max.col).map(move |c| (k, c, *row)));
                for (k, col, row) in places {
                    let p = Pos::new(col, row);
                    let (dc, dr) = ((p.col - dst.min.col) % w, k as u32 % h);
                    let mut cell = cells[(dr * w + dc) as usize].clone();
                    if cell.is_formula() && !cut {
                        let (dcol, drow) = (
                            i64::from(p.col) - i64::from(src.min.col + dc),
                            i64::from(p.row) - i64::from(c.rows[dr as usize]),
                        );
                        cell.input =
                            crate::engine::parse::shift_input(&cell.input, dcol, drow).into();
                    } else if let Some((from, to)) = names.as_ref().filter(|_| cell.is_formula()) {
                        cell.input =
                            crate::engine::parse::carry_input(&cell.input, src, by, from, to)
                                .into();
                    }
                    if how == Paste::Values {
                        cell.style = Style {
                            format: cell.style.format,
                            decimals: cell.style.decimals,
                            ..s.style(p)
                        };
                    }
                    s.put(p, cell);
                }
                let tiles = (dst.min.row..=dst.max.row)
                    .step_by(h as usize)
                    .flat_map(|row| {
                        (dst.min.col..=dst.max.col)
                            .step_by(w as usize)
                            .map(move |c| (c, row))
                    });
                for (col, row) in tiles.filter(|_| !merges.is_empty()) {
                    let on =
                        |p: Pos| Pos::new(p.col - src.min.col + col, p.row - src.min.row + row);
                    for m in &merges {
                        s.merge(Rect::new(on(m.min), on(m.max)));
                    }
                }
            });
            dst
        } else {
            let mut rows = delimited::read(text, '\t');
            if how == Paste::Turned {
                let w = rows.iter().map(Vec::len).max().unwrap_or(0);
                if !fits(at.min, rows.len(), w) {
                    return;
                }
                rows = (0..w)
                    .map(|c| {
                        (rows.iter())
                            .map(|r| r.get(c).cloned().unwrap_or_default())
                            .collect()
                    })
                    .collect();
            }
            let w = rows.iter().map(Vec::len).max().unwrap_or(1) as u32;
            // One copied value fills the whole selection.
            let single = rows.len() == 1 && w == 1;
            let onto: Vec<u32> = self.hidden.from(at.min.row).take(rows.len()).collect();
            let dst = if single {
                self.sheet().trim(at)
            } else {
                Rect::new(
                    at.min,
                    Pos::new(
                        at.min.col + w - 1,
                        onto.last().map_or(at.min.row, |row| *row),
                    ),
                )
            };
            if how == Paste::Turned && !single && self.hidden.meets(dst) {
                tell_hidden();
                return;
            }
            let dates = self.dates;
            let enter = |s: &mut Sheet, p: Pos, input: &str| {
                if how == Paste::Values && input.starts_with('=') {
                    let format = s.style(p).format;
                    s.enter(p, &value::text_input(input.into(), format));
                } else {
                    s.enter_typed(p, input, dates);
                }
            };
            let parts = self.hidden.parts(dst);
            self.change(tx, |s| {
                if single {
                    let places: Vec<Pos> = (parts.iter().flat_map(Rect::iter))
                        .filter(|p| !s.is_covered(*p))
                        .collect();
                    places.into_iter().for_each(|p| enter(s, p, &rows[0][0]));
                    return;
                }
                for (r, row) in onto.iter().zip(&rows) {
                    for (c, input) in row.iter().enumerate() {
                        let p = Pos::new(dst.min.col + c as u32, *r);
                        enter(s, p, input);
                    }
                }
            });
            dst
        };
        self.select(landed.min, landed.max);
    }

    /// Whether a filter set since cells were cut hides any of them.
    fn hides_source(&self, c: &Clip) -> bool {
        let doc = self.doc();
        let Some(k) = doc.position(c.sheet).filter(|_| c.doc == doc.id) else {
            return false;
        };
        Hidden::new(&doc.sheets[k].grid, self.book.on(k), None).meets(c.rect)
    }

    /// Pastes copied cells with rows as columns. `None` when they don't fit and stay out.
    fn paste_turned(&mut self, c: &Clip, to: Pos, tx: &mut Tx) -> Option<Rect> {
        let (w, h) = (c.rect.cols(), c.rect.rows());
        if !fits(to, h as usize, w as usize) {
            return None;
        }
        let dst = Rect::new(to, Pos::new(to.col + h - 1, to.row + w - 1));
        if self.hidden.meets(dst) {
            tell_hidden();
            return None;
        }
        // The cells a formula goes on reading are on the sheet it came from.
        let doc = self.doc();
        let from = (doc.position(c.sheet))
            .filter(|k| c.doc == doc.id && *k != doc.active())
            .map(|k| doc.sheets[k].name.clone());
        self.change(tx, |s| {
            for (p, cell) in c.rect.iter().zip(&c.cells) {
                let mut cell = cell.clone();
                if cell.is_formula() {
                    cell.input = paste::turn_input(&cell.input, c.rect, to, from.as_deref()).into();
                }
                s.put(paste::turned(p, c.rect, to), cell);
            }
        });
        Some(dst)
    }

    /// The table as shown, for other spreadsheets.
    fn csv(&self) -> String {
        let (cols, rows) = self.sheet().used();
        let row = |r| {
            (0..cols)
                .map(|c| self.calc().display(self.sheet(), Pos::new(c, r)))
                .collect()
        };
        delimited::write((0..rows).map(row), ',')
    }

    /// What a file made from the sheet is called, without its ending.
    pub fn file_name(&self) -> String {
        let mut name = self.table_file_name();
        if self.doc().sheets.len() > 1 {
            name = format!("{name} - {}", self.doc().sheet().name);
        }
        name.replace(['/', ':'], "-")
    }

    /// The same for a file of all the table's sheets.
    pub fn table_file_name(&self) -> String {
        let title = &self.doc().title;
        let name = if title.is_empty() { "Untitled" } else { title };
        name.replace(['/', ':'], "-")
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn export(&mut self, tx: &mut Tx) {
        let options = rune::FileDialogOptions {
            title: "Export CSV".into(),
            file_name: Some(format!("{}.csv", self.file_name())),
            ..Default::default()
        };
        let csv = self.csv();
        tx.save_file(options, move |_: &mut Self, picked, tx| {
            if let Ok(Some(path)) = picked
                && let Err(e) = std::fs::write(&path, csv)
            {
                tx.announce(format!("Couldn’t export: {e}"), rune::LiveRegion::Assertive);
            }
        });
    }
}

/// Says why rows can't be pasted as columns over hidden ones.
fn tell_most_merged() {
    ui::tell(
        "This sheet can’t have more merged cells.",
        &format!("{MERGE_LIMIT} is the most a sheet can have."),
    );
}

fn tell_hidden() {
    ui::tell(
        "Some of the rows here are hidden by a filter.",
        "Clear the filters first, or paste somewhere else.",
    );
}

/// Whether so many columns and rows fit from `at` on, or the person wants the part that does.
fn fits(at: Pos, cols: usize, rows: usize) -> bool {
    let is_in = |from: u32, n: usize, most: u32| from as usize + n <= most as usize;
    (is_in(at.col, cols, MAX_COLS) && is_in(at.row, rows, MAX_ROWS))
        || ui::ask(
            "That doesn’t all fit on the sheet from here.",
            "A sheet has 702 columns and 100,000 rows. What goes past the edge would be left out.",
            "Paste the Rest",
        )
}

/// Adds `(id, title)` pairs to a menu, with a separator at each empty id.
fn add(menu: PopupMenu, items: &[(&str, &str)]) -> PopupMenu {
    items.iter().fold(menu, |m, (id, title)| {
        if id.is_empty() {
            m.separator()
        } else {
            m.item(PopupItem::new(*id, *title))
        }
    })
}

/// Adds the sort commands, which ask for the column when several are selected.
fn add_sorts(menu: PopupMenu, app: &App) -> PopupMenu {
    let sheet = app.sheet();
    let r = sheet.trim(app.selected());
    let ways = [
        ("sort-up", "Sort Ascending"),
        ("sort-down", "Sort Descending"),
    ];
    if r.cols() == 1 {
        return add(menu, &ways);
    }
    ways.into_iter().fold(menu, |m, (id, title)| {
        let columns = (r.min.col..=r.max.col).map(|c| {
            let heading = Pos::new(c, 0);
            let mut name = format!("Column {}", col_name(c));
            if sheet.header && !sheet.input(heading).is_empty() {
                name = format!("{name} ({})", app.calc().display(sheet, heading));
            }
            PopupItem::new(format!("{id}:{c}"), name)
        });
        m.submenu(format!("{title} By"), PopupMenu::new().items(columns))
    })
}

pub fn cell_menu(app: &App) -> PopupMenu {
    if app.viewing.is_some() {
        return add(PopupMenu::new(), &[("copy", "Copy")]);
    }
    let r = app.selected();
    let count = app.hidden.within((r.min.row, r.max.row + 1)).count();
    let rows = if count == 1 {
        "Delete Row".into()
    } else {
        format!("Delete {count} Rows")
    };
    let cols = if r.cols() == 1 {
        "Delete Column".into()
    } else {
        format!("Delete {} Columns", r.cols())
    };
    let m = add(
        PopupMenu::new(),
        &[
            ("cut", "Cut"),
            ("copy", "Copy"),
            ("paste", "Paste"),
            ("paste-values", "Paste Values"),
            ("paste-turned", "Paste Rows as Columns"),
            ("", ""),
            ("row-above", "Insert Row Above"),
            ("row-below", "Insert Row Below"),
            ("col-left", "Insert Column Before"),
            ("col-right", "Insert Column After"),
            ("", ""),
        ],
    );
    let freeze = PopupMenu::new()
        .item(PopupItem::new(
            "freeze-rows",
            format!("Up to Row {}", r.max.row + 1),
        ))
        .item(PopupItem::new(
            "freeze-cols",
            format!("Up to Column {}", col_name(r.max.col)),
        ))
        .item(PopupItem::new("unfreeze", "Unfreeze").enabled(!app.sheet().frozen.is_none()));
    let m = add(
        add_sorts(m, app),
        &[
            ("", ""),
            ("filter", "Filter…"),
            ("highlight", "Highlight Cells…"),
            ("check", "Allowed Values…"),
            ("chart", "Add Chart…"),
        ],
    );
    let m = if app.sheet().has_merges(r) {
        m.item(PopupItem::new("unmerge", "Unmerge Cells"))
    } else {
        m.item(PopupItem::new("merge", "Merge Cells").enabled(!r.is_single()))
    };
    add(
        m.submenu("Freeze", freeze),
        &[
            ("clear", "Clear Contents"),
            ("clear-style", "Clear Formatting"),
            ("delete-rows", &rows),
            ("delete-cols", &cols),
        ],
    )
}

pub fn format_menu(app: &App) -> PopupMenu {
    let now = app.shown_format();
    let item = |id: &str, title: &str, f: Format| PopupItem::new(id, title).checked(now == f);
    let monies = Money::all().map(|m| {
        let title = format!("{} {}", m.symbol(), m.name());
        item(
            &format!("currency:{}", m.code()),
            &title,
            Format::Currency(m),
        )
    });
    PopupMenu::new()
        .item(item("auto", "Automatic", Format::Auto))
        .item(item("number", "Number", Format::Number))
        .submenu("Currency", PopupMenu::new().items(monies))
        .item(item("percent", "Percent", Format::Percent))
        .item(item("date", "Date", Format::Date))
        .item(item("checkbox", "Checkbox", Format::Checkbox))
        .item(item("text", "Plain Text", Format::Text))
        .separator()
        .item(PopupItem::new("more-decimals", "More Decimals"))
        .item(PopupItem::new("fewer-decimals", "Fewer Decimals"))
}

pub fn total_menu() -> PopupMenu {
    add(
        PopupMenu::new(),
        &[
            ("sum", "Sum"),
            ("average", "Average"),
            ("count", "Count"),
            ("min", "Minimum"),
            ("max", "Maximum"),
        ],
    )
}

pub fn more_menu(app: &App) -> PopupMenu {
    let m = PopupMenu::new()
        .item(PopupItem::new("header", "Keep First Row in View").checked(app.sheet().header))
        .separator();
    let m = add_sorts(m, app)
        .separator()
        .item(PopupItem::new("commands", "Find a Command…"))
        .item(PopupItem::new("find", "Find and Replace…"))
        .item(PopupItem::new("highlight", "Highlight Cells…"))
        .item(PopupItem::new("filter", "Filter…"))
        .item(PopupItem::new("clean", "Clean Up…"))
        .item(PopupItem::new("health", "Check for Mistakes…"))
        .item(PopupItem::new("why", "Why Did This Change?…"))
        .item(PopupItem::new("summarize", "Summarize…"))
        .item(PopupItem::new("reminders", "Reminders from Dates…"))
        .item(PopupItem::new("chart", "Add Chart…"))
        .item(PopupItem::new("scenarios", "Scenarios…"));
    #[cfg(unix)]
    let m = m.item(PopupItem::new("review", "Review Agent Changes…"));
    let m = m.separator();
    let m = m
        .item(PopupItem::new("import", "Import…"))
        .item(PopupItem::new("import-sheet", "Import CSV as Sheet…"))
        .item(PopupItem::new("import-rows", "Add CSV Rows to Sheet…"));
    #[cfg(not(target_arch = "wasm32"))]
    let m = m.item(PopupItem::new("export", "Export CSV…"));
    let m = m.item(PopupItem::new("export-excel", "Export Excel…"));
    #[cfg(target_os = "macos")]
    let m = m.item(PopupItem::new("export-pdf", "Export PDF…"));
    #[cfg(any(target_os = "macos", target_arch = "wasm32"))]
    let m = m.item(PopupItem::new("print", "Print…"));
    let copy = if app.doc().sheets.len() > 1 {
        "Copy Sheet as CSV"
    } else {
        "Copy Table as CSV"
    };
    m.item(PopupItem::new("copy-csv", copy))
        .separator()
        .item(
            PopupItem::new("versions", "Earlier Versions…")
                .enabled(!versions::list(&app.prefs, &app.doc().id).is_empty()),
        )
        .item(PopupItem::new("duplicate", "Duplicate Table"))
        .item(PopupItem::new("delete", "Delete Table").destructive(true))
}
