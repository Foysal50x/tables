//! Finding a command by its name, and the names and keys of them all.

use rune::{Align, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, row, text, text_input};
use rune_kit::{Dialog, Kit, ScrollBar};

use crate::app::App;
use crate::app::Paste;
use crate::engine::value::Money;
use crate::theme::{Theme, font};
use crate::{templates, ui, versions};

const QUERY: &str = "command-query";

/// What `App::command` calls it, its name, and its keys if it has any.
type Named = (&'static str, &'static str, &'static str);

/// Every command that needs nothing more to be said, near others like it.
const ALL: &[Named] = &[
    ("new", "New Table", "cmd+n"),
    ("sheet-new", "New Sheet", "cmd+shift+n"),
    ("import", "Import…", "cmd+o"),
    ("import-sheet", "Import CSV as Sheet…", ""),
    ("import-rows", "Add CSV Rows to Sheet…", ""),
    #[cfg(not(target_arch = "wasm32"))]
    ("export", "Export CSV…", "cmd+shift+e"),
    ("export-excel", "Export Excel…", ""),
    #[cfg(target_os = "macos")]
    ("export-pdf", "Export PDF…", ""),
    #[cfg(any(target_os = "macos", target_arch = "wasm32"))]
    ("print", "Print…", "cmd+p"),
    ("copy-csv", "Copy as CSV", ""),
    ("versions", "Earlier Versions…", ""),
    ("duplicate", "Duplicate Table", ""),
    ("delete", "Delete Table", ""),
    ("deleted", "Recently Deleted", ""),
    #[cfg(not(target_arch = "wasm32"))]
    ("folder", "Keep Tables in Folder…", ""),
    #[cfg(unix)]
    ("agents", "Connect Claude or ChatGPT…", ""),
    ("undo", "Undo", "cmd+z"),
    ("redo", "Redo", "cmd+shift+z"),
    ("cut", "Cut", "cmd+x"),
    ("copy", "Copy", "cmd+c"),
    ("paste", "Paste", "cmd+v"),
    ("paste-values", "Paste Values", "cmd+shift+v"),
    ("paste-turned", "Paste Rows as Columns", ""),
    ("select-all", "Select All", "cmd+a"),
    ("clear", "Clear Contents", ""),
    ("clear-style", "Clear Formatting", ""),
    ("find", "Find and Replace…", "cmd+f"),
    ("find-next", "Find Next", "cmd+g"),
    ("find-previous", "Find Previous", "cmd+shift+g"),
    ("bold", "Bold", "cmd+b"),
    ("italic", "Italic", "cmd+i"),
    ("left", "Align Left", ""),
    ("center", "Align Center", ""),
    ("right", "Align Right", ""),
    ("auto", "Automatic", ""),
    ("number", "Number", ""),
    ("currency", "Currency", ""),
    ("percent", "Percent", ""),
    ("date", "Date", ""),
    ("checkbox", "Checkbox", ""),
    ("text", "Plain Text", ""),
    ("more-decimals", "More Decimals", ""),
    ("fewer-decimals", "Fewer Decimals", ""),
    ("highlight", "Highlight Cells…", ""),
    ("merge", "Merge Cells", ""),
    ("unmerge", "Unmerge Cells", ""),
    ("row-above", "Insert Row Above", ""),
    ("row-below", "Insert Row Below", ""),
    ("col-left", "Insert Column Before", ""),
    ("col-right", "Insert Column After", ""),
    ("delete-rows", "Delete Rows", ""),
    ("delete-cols", "Delete Columns", ""),
    ("header", "Keep First Row in View", ""),
    ("sort-up", "Sort Ascending", ""),
    ("sort-down", "Sort Descending", ""),
    ("fill-down", "Fill Down", "cmd+d"),
    ("fill-right", "Fill Right", "cmd+r"),
    ("sum", "Sum", ""),
    ("average", "Average", ""),
    ("count", "Count", ""),
    ("min", "Minimum", ""),
    ("max", "Maximum", ""),
    ("filter", "Filter…", ""),
    ("clear-filters", "Clear Filters", ""),
    ("check", "Allowed Values…", ""),
    ("freeze-rows", "Freeze Up to Selected Row", ""),
    ("freeze-cols", "Freeze Up to Selected Column", ""),
    ("unfreeze", "Unfreeze Rows and Columns", ""),
    ("clean", "Clean Up…", ""),
    ("health", "Check for Mistakes…", ""),
    ("why", "Why Did This Change?…", ""),
    #[cfg(unix)]
    ("review", "Review Agent Changes…", ""),
    ("summarize", "Summarize…", ""),
    ("reminders", "Reminders from Dates…", ""),
    ("chart", "Add Chart…", ""),
    ("scenarios", "Scenarios…", ""),
    ("sheet-rename", "Rename Sheet", ""),
    ("sheet-duplicate", "Duplicate Sheet", ""),
    ("sheet-left", "Move Sheet Left", ""),
    ("sheet-right", "Move Sheet Right", ""),
    ("sheet-delete", "Delete Sheet", ""),
    ("sheet-next", "Next Sheet", "cmd+shift+]"),
    ("sheet-previous", "Previous Sheet", "cmd+shift+["),
    ("sidebar", "Show or Hide Sidebar", "cmd+\\"),
];

/// The name and keys of a command in the menu bar.
#[cfg(not(target_arch = "wasm32"))]
pub fn named(id: &str) -> (&'static str, &'static str) {
    match id {
        // Listing itself would only close and open it.
        "commands" => ("Find a Command…", "cmd+shift+p"),
        _ => (ALL.iter().find(|c| c.0 == id))
            .map(|c| (c.1, c.2))
            .expect("a command in the menu bar has a name"),
    }
}

/// The dialog that finds a command.
#[derive(Default)]
pub struct Commands {
    pub open: bool,
    query: TextEdit,
    /// Which of the commands found the arrows went to, and what was typed then.
    at: (usize, String),
}

impl Commands {
    /// Which of the commands found Return runs: the first, until the arrows choose another.
    fn at(&self) -> usize {
        let (at, query) = &self.at;
        if *query == self.query.text { *at } else { 0 }
    }
}

/// A command that matches.
struct Found {
    id: String,
    title: String,
    keys: &'static str,
    can_run: bool,
}

impl App {
    pub fn open_commands(&mut self) {
        self.commands = Commands {
            open: true,
            ..Commands::default()
        };
    }

    /// The commands whose names have every word typed. Those that can't run now come last.
    fn found_commands(&self) -> Vec<Found> {
        let query = self.commands.query.text.trim().to_lowercase();
        let monies = Money::all().map(|m| {
            let title = format!("Currency: {} {}", m.symbol(), m.name());
            (format!("currency:{}", m.code()), title, "")
        });
        let all = (ALL.iter()).map(|(id, title, keys)| (id.to_string(), title.to_string(), *keys));
        let templates = (templates::ALL.iter())
            .map(|(id, name)| (id.to_string(), format!("New Table: {name}"), ""));
        let mut found: Vec<(u8, Found)> = (all.chain(templates).chain(monies))
            .filter_map(|(id, title, keys)| {
                let rank = rank(&title.to_lowercase(), &query)?;
                let can_run = self.can_run(&id);
                let found = Found {
                    id,
                    title,
                    keys,
                    can_run,
                };
                Some((rank, found))
            })
            .collect();
        found.sort_by_key(|(rank, f)| (!f.can_run, *rank));
        found.into_iter().map(|(_, f)| f).collect()
    }

    fn can_run(&self, id: &str) -> bool {
        if self.viewing.is_some() && !App::is_for_versions(id) {
            return false;
        }
        let doc = self.doc();
        let on = doc.active();
        match id {
            "undo" => !doc.undo.is_empty(),
            "redo" => !doc.redo.is_empty(),
            "versions" => !versions::list(&self.prefs, &doc.id).is_empty(),
            "deleted" => !self.deleted.is_empty(),
            "unfreeze" => !self.sheet().frozen.is_none(),
            "clear-filters" => !self.sheet().filters().is_empty(),
            "sheet-delete" | "sheet-next" | "sheet-previous" => doc.sheets.len() > 1,
            "sheet-left" => on > 0,
            "sheet-right" => on + 1 < doc.sheets.len(),
            _ => true,
        }
    }

    fn run_found(&mut self, id: &str, tx: &mut Tx) {
        self.commands.open = false;
        // These would go to the text field in use, which is still the search here.
        match id {
            "paste" => Self::read_and_paste(Paste::All, tx),
            "paste-values" => Self::read_and_paste(Paste::Values, tx),
            _ => {
                self.command(id, tx);
            }
        }
    }

    fn run_first(&mut self, tx: &mut Tx) {
        let found = self.found_commands();
        if let Some(f) = found.get(self.commands.at()).filter(|f| f.can_run) {
            self.run_found(&f.id, tx);
        }
    }

    fn commands_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let found = self.found_commands();
        let count = found.iter().filter(|f| f.can_run).count();
        let at = self.commands.at();
        let to = match ev.key {
            _ if count == 0 => return false,
            Key::Down => (at + 1) % count,
            Key::Up => (at + count - 1) % count,
            _ => return false,
        };
        self.commands.at = (to, self.commands.query.text.clone());
        tx.scroll_into_view(line_key(&found[to].id));
        true
    }
}

/// How well a name matches, lowest first, or none when a word is missing. Both are in lower case.
fn rank(title: &str, query: &str) -> Option<u8> {
    let starts = |word: &str| title.split([' ', ':']).any(|t| t.starts_with(word));
    if !query.split_whitespace().all(|word| title.contains(word)) {
        return None;
    }
    Some(if title.trim_end_matches('…') == query {
        0
    } else if title.starts_with(query) {
        1
    } else if query.split_whitespace().all(starts) {
        2
    } else {
        3
    })
}

fn line_key(id: &str) -> String {
    format!("command-{id}")
}

/// Keys as a Mac's menus show them, such as `⇧⌘E` for `cmd+shift+e`.
fn shown_keys(keys: &str) -> String {
    let (mods, key) = keys.rsplit_once('+').unwrap_or(("", keys));
    let shift = if mods.contains("shift") { "⇧" } else { "" };
    let cmd = if mods.contains("cmd") { "⌘" } else { "" };
    format!("{shift}{cmd}{}", key.to_uppercase())
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    if !app.commands.open {
        return;
    }
    let found = app.found_commands();
    let at = app.commands.at();
    let active = (found.get(at).filter(|f| f.can_run)).map_or(String::new(), |f| line_key(&f.id));
    let field = text_input(&app.commands.query, font(14.0, 400.0))
        .key(QUERY)
        .label("Find a command")
        .placeholder("Type a command’s name", t.muted)
        .active_descendant(active)
        .single_line()
        .color(t.text)
        .caret(t.accent, t.accent.alpha(0.25))
        .align_y(Align::Center)
        .no_focus_ring()
        .autofocus()
        .w_full()
        .h(32.0)
        .px(10.0)
        .radius(8.0)
        .fill(t.field)
        .on_edit(|s: &mut App| &mut s.commands.query)
        .on_input_key(App::commands_key)
        .on_submit(App::run_first);
    let is_empty = found.is_empty();
    let lines = found.into_iter().enumerate().map(|(k, f)| {
        let words = |s: String, ink| text(s).font(font(13.0, 400.0)).color(ink);
        let is_on = f.can_run && k == at;
        let line = row()
            .key(line_key(&f.id))
            .role("option")
            .checked(is_on)
            .label(f.title.clone())
            .w_full()
            .h(28.0)
            .px(10.0)
            .gap(12.0)
            .items_center()
            .radius(6.0)
            .child(words(f.title, t.text).truncate().grow(1.0).min_w(0.0));
        // In browsers, some of these keys are the browser's own.
        let has_keys = cfg!(target_os = "macos") && !f.keys.is_empty();
        let line = line.children(has_keys.then(|| words(shown_keys(f.keys), t.muted)));
        if !f.can_run {
            return line.opacity(0.4).disabled(true);
        }
        let line = if is_on {
            line.fill(ui::selected_fill(t))
        } else {
            line.hover(t.hover)
        };
        line.on_press(move |s: &mut App, tx: &mut Tx| s.run_found(&f.id, tx))
    });
    let list = col()
        .key("command-list")
        .role("listbox")
        .label("Commands")
        .w_full()
        // Shorter in a short window, so that the last ones can be reached.
        .h((app.viewport[3] - 60.0).clamp(112.0, 308.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(lines)
        .children(is_empty.then(|| {
            text("No matches")
                .font(font(13.0, 400.0))
                .color(t.muted)
                .align(Align::Center)
                .w_full()
                .mt(24.0)
        }));
    let kit = ui::dialog_kit(kit, t);
    Dialog::new("commands", "Find a Command")
        .open(true)
        .close_button(false)
        .fit()
        .width(440.0)
        .body_padded(true)
        .on_close(|s: &mut App| s.commands.open = false)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(field)
                .child(list.scroll_bar(&kit)),
        )
        .build(&kit, layer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_matches_by_any_of_its_words_and_best_from_its_start() {
        assert_eq!(rank("copy", "copy"), Some(0));
        assert_eq!(rank("copy as csv", "copy"), Some(1));
        assert_eq!(rank("delete sheet", "sh del"), Some(2));
        assert_eq!(rank("insert row above", "ove"), Some(3));
        assert_eq!(rank("delete sheet", "delete row"), None);
        assert_eq!(rank("sum", ""), Some(1));
    }

    #[test]
    fn keys_are_shown_as_in_menus() {
        assert_eq!(shown_keys("cmd+shift+e"), "⇧⌘E");
        assert_eq!(shown_keys("cmd+\\"), "⌘\\");
    }
}
