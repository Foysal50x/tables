//! Setting up a column's filter, and showing that there is one.

use std::collections::BTreeSet;

use rune::{
    Align, El, LiveRegion, PopupItem, PopupMenu, ScrollSpec, TextEdit, Tx, col, icon, row, text,
    text_input,
};
use rune_kit::{Dialog, Kit, ScrollBar};

use crate::app::App;
use crate::engine::date;
use crate::engine::filter::{self, Filter, Hidden, Keep};
use crate::engine::value::grouped;
use crate::grid;
use crate::store::SheetId;
use crate::theme::{Theme, font, icons};
use crate::ui;

const TEXT: &str = "filter-text";
const TO: &str = "filter-to";
/// How many values are listed. Searching brings up the others.
const LISTED: usize = 200;

#[derive(Clone, Copy, Default, PartialEq)]
enum Kind {
    #[default]
    Values,
    Contains,
    Lacks,
    Between,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Values, Self::Contains, Self::Lacks, Self::Between];

    fn name(self) -> &'static str {
        match self {
            Self::Values => "Values",
            Self::Contains => "Contains",
            Self::Lacks => "Doesn’t Contain",
            Self::Between => "From … to …",
        }
    }
}

/// The filter being set up.
#[derive(Default)]
pub struct Filtering {
    pub open: bool,
    /// The table and sheet it is for, and the revision its column was chosen in.
    on: (String, SheetId),
    revision: u64,
    col: u32,
    kind: Kind,
    /// What the column shows, and how many cells show each.
    values: Vec<(String, usize)>,
    /// The values left out.
    except: BTreeSet<String>,
    /// Whether a tick was changed.
    ticked: bool,
    /// The text to look for: among the values, or in the cells. Or where a span begins.
    text: TextEdit,
    to: TextEdit,
    trouble: Option<String>,
}

impl Filtering {
    /// The values the search leaves.
    fn listed(&self) -> impl Iterator<Item = &(String, usize)> {
        let query = self.text.text.trim().to_lowercase();
        (self.values.iter()).filter(move |(s, _)| s.to_lowercase().contains(&query))
    }
}

impl App {
    pub fn open_filter(&mut self, c: u32) {
        let mut f = Filtering {
            open: true,
            on: (self.doc().id.clone(), self.doc().sheet().id),
            revision: self.doc().revision,
            col: c,
            values: filter::choices(self.sheet(), self.calc(), c),
            ..Filtering::default()
        };
        let old = self.sheet().filters().iter().find(|f| f.col == c);
        match old.map(|f| f.keep.clone()) {
            None => {}
            Some(Keep::Except(values)) => f.except = values,
            Some(Keep::Contains(s)) => (f.kind, f.text) = (Kind::Contains, TextEdit::new(s)),
            Some(Keep::Lacks(s)) => (f.kind, f.text) = (Kind::Lacks, TextEdit::new(s)),
            Some(Keep::Between(from, to)) => {
                f.kind = Kind::Between;
                let end = |s: &str| TextEdit::new(self.retypable(s));
                (f.text, f.to) = (end(&from), end(&to));
            }
        }
        self.filtering = f;
    }

    /// What the column must hold, `None` for anything, or what is wrong.
    fn asked_of_column(&self) -> Result<Option<Keep>, String> {
        let f = &self.filtering;
        let typed = f.text.text.trim();
        // Saved text is read the same way on every computer.
        let end = |s: &str| date::settled(s.trim(), self.dates).unwrap_or_else(|| s.trim().into());
        let keep = match f.kind {
            Kind::Values => {
                // A search with no tick changed asks for what it found.
                let is_searched = !typed.is_empty() && !f.ticked;
                let found: BTreeSet<&String> = f.listed().map(|(s, _)| s).collect();
                let except: BTreeSet<String> = (f.values.iter().map(|(s, _)| s))
                    .filter(|s| f.except.contains(*s) || (is_searched && !found.contains(s)))
                    .cloned()
                    .collect();
                if except.is_empty() {
                    return Ok(None);
                }
                if except.len() == f.values.len() {
                    return Err("Choose at least one value to keep.".into());
                }
                Keep::Except(except)
            }
            Kind::Contains => Keep::Contains(typed.into()),
            Kind::Lacks => Keep::Lacks(typed.into()),
            Kind::Between => Keep::Between(end(typed), end(&f.to.text)),
        };
        match (keep.is_sound(), f.kind) {
            (true, _) => Ok(Some(keep)),
            (false, Kind::Between) => Err("Type a number or a date in one or both.".into()),
            (false, _) => Err("Type the text to look for.".into()),
        }
    }

    fn save_filter(&mut self, tx: &mut Tx) {
        let c = self.filtering.col;
        if self.filtering.on != (self.doc().id.clone(), self.doc().sheet().id) {
            self.filtering.open = false;
            return;
        }
        // An agent or the shared folder may have moved the column since.
        if self.filtering.revision != self.doc().revision {
            self.filtering.revision = self.doc().revision;
            self.filtering.values = filter::choices(self.sheet(), self.calc(), c);
            self.filtering.trouble =
                Some("The table has changed. Check which column this is for.".into());
            return;
        }
        let keep = match self.asked_of_column() {
            Ok(keep) => keep,
            Err(why) => {
                self.filtering.trouble = Some(why);
                return;
            }
        };
        let mut filters = self.sheet().filters().to_vec();
        filters.retain(|f| f.col != c);
        filters.extend(keep.map(|keep| Filter { col: c, keep }));
        if !filters.is_empty() && !self.may_have_filters() {
            return;
        }
        self.filtering.open = false;
        self.entered = None;
        self.change(tx, |s| s.set_filters(filters));
        self.after_filters(tx);
    }

    pub fn clear_filters(&mut self, tx: &mut Tx) {
        self.entered = None;
        self.change(tx, |s| s.set_filters(Vec::new()));
        self.after_filters(tx);
    }

    /// Goes to a cell in view, and says how many rows are.
    fn after_filters(&mut self, tx: &mut Tx) {
        // The same filters again change nothing, but the row last typed in has been let go.
        self.refilter();
        self.leave_hidden(tx);
        grid::reveal(self, self.sel().active, tx);
        let said = self.rows_shown().unwrap_or("Showing every row.".into());
        tx.announce(said, LiveRegion::Polite);
    }

    /// Clears the filters if the person wants a cell they hide.
    pub fn offer_to_clear_filters(&mut self, tx: &mut Tx) -> bool {
        // An earlier version keeps its filters.
        let sure = self.viewing.is_none()
            && ui::ask(
                "That cell is in a row hidden by a filter.",
                "Clearing the filters of this sheet shows it.",
                "Clear Filters",
            );
        if sure {
            self.clear_filters(tx);
        }
        sure
    }

    /// Works out again which rows are out of view.
    pub fn refilter(&mut self) {
        self.hidden = Hidden::new(self.sheet(), self.calc(), self.entered);
        self.redraw_charts();
    }

    /// Lets go of the row last typed in once the active cell has left it, and moves the active
    /// cell to a row in view when its own is hidden. True if anything changed.
    pub fn leave_hidden(&mut self, tx: &mut Tx) -> bool {
        if self.editing.is_some() {
            return false;
        }
        let p = self.sel().active;
        let left = self.entered.is_some_and(|row| row != p.row);
        if left {
            self.entered = None;
            self.refilter();
        }
        if !self.hidden.has(p.row) {
            return left;
        }
        let to = grid::step(self, p, (0, 1));
        self.select(to, to);
        grid::reveal(self, to, tx);
        true
    }

    fn rows_shown(&self) -> Option<String> {
        if self.sheet().filters().is_empty() {
            return None;
        }
        let (shown, of) = self.hidden.counts();
        Some(format!(
            "{} of {} rows",
            grouped(shown as f64, 0),
            grouped(of as f64, 0)
        ))
    }
}

/// How many rows are in view, and the way back to all of them, beside the formula.
pub fn status(app: &App, t: &Theme) -> Option<El> {
    let shown = app.rows_shown()?;
    let words = |s: String, ink| text(s).font(font(12.0, 400.0)).color(ink);
    let clear = app.viewing.is_none().then(|| {
        ui::button(t, "clear-filters", "Clear Filters")
            .h(24.0)
            .px(8.0)
            .child(words("Clear".into(), t.accent))
            .on_press(|s: &mut App, tx: &mut Tx| {
                s.command("clear-filters", tx);
            })
    });
    Some(
        row()
            .key("filter-status")
            .items_center()
            .gap(2.0)
            .pl(8.0)
            .pr(10.0)
            .child(words(shown, t.muted))
            .children(clear),
    )
}

/// Marks the letter of a column that has a filter, whose right edge is at `x`.
pub fn mark(app: &App, t: &Theme, c: u32, x: f32) -> Option<El> {
    if !app.sheet().filters().iter().any(|f| f.col == c) {
        return None;
    }
    let mark = ui::button(t, &format!("filter-{c}"), "Change Filter")
        .absolute(x - 24.0, 3.0)
        .min_w(0.0)
        .size(18.0, 18.0)
        .radius(5.0)
        .child(icon(&icons::FILTER, 14.0).color(t.accent));
    Some(mark.on_press(move |s: &mut App, tx: &mut Tx| {
        s.settle(tx);
        if s.viewing.is_none() {
            s.open_filter(c);
        }
    }))
}

fn kind_menu(now: Kind) -> PopupMenu {
    PopupMenu::new().items(
        (Kind::ALL.iter().enumerate())
            .map(|(i, k)| PopupItem::new(i.to_string(), k.name()).checked(*k == now)),
    )
}

/// The values to keep, with a tick beside each that is.
fn values(app: &App, t: &Theme, kit: &Kit) -> El {
    let f = &app.filtering;
    let count = f.listed().count();
    let lines = f.listed().take(LISTED).enumerate().map(|(i, (s, n))| {
        let on = !f.except.contains(s);
        let name = if s.is_empty() { "(Empty)" } else { s };
        let value = s.clone();
        row()
            .key(format!("filter-value-{i}"))
            .role("checkbox")
            .label(format!("{name}, {n}"))
            .checked(on)
            .focusable(true)
            .w_full()
            .h(26.0)
            .px(8.0)
            .gap(8.0)
            .items_center()
            .radius(6.0)
            .hover(t.hover)
            .child(ui::check_mark(t, on, t.accent))
            .child(
                text(name.replace(['\n', '\r'], " "))
                    .font(font(13.0, 400.0))
                    .color(if s.is_empty() { t.muted } else { t.text })
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                text(grouped(*n as f64, 0))
                    .font(font(12.0, 400.0))
                    .color(t.muted),
            )
            .on_press(move |s: &mut App| {
                let f = &mut s.filtering;
                (f.trouble, f.ticked) = (None, true);
                if !f.except.remove(&value) {
                    f.except.insert(value.clone());
                }
            })
    });
    let rest = count.saturating_sub(LISTED);
    let note = match (count, rest) {
        (0, _) => Some("No matches".into()),
        (_, 0) => None,
        _ => Some(format!(
            "And {} more. Search to find them.",
            grouped(rest as f64, 0)
        )),
    };
    let note = note.map(|s: String| {
        text(s)
            .font(font(12.0, 400.0))
            .color(t.muted)
            .align(Align::Center)
            .w_full()
            .py(6.0)
    });
    // For the values the search leaves, so a few can be picked out of many.
    let all = |key: &str, label: &str, keep: bool| {
        ui::push(t, key, label, false)
            .h(24.0)
            .px(10.0)
            .on_press(move |s: &mut App| {
                let listed: Vec<String> = s.filtering.listed().map(|(s, _)| s.clone()).collect();
                let f = &mut s.filtering;
                (f.trouble, f.ticked) = (None, true);
                for value in listed {
                    if keep {
                        f.except.remove(&value);
                    } else {
                        f.except.insert(value);
                    }
                }
            })
    };
    col()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .child(all("filter-all", "Select All", true))
                .child(all("filter-none", "Select None", false)),
        )
        .child(
            col()
                .key("filter-values")
                .w_full()
                .h((app.viewport[3] - 150.0).clamp(78.0, 234.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(lines)
                .children(note)
                .scroll_bar(kit),
        )
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let f = &app.filtering;
    if !f.open {
        return;
    }
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.filtering.open = false;
    let kind = f.kind;
    let field = |key: &'static str, edit: &TextEdit, asks: &'static str| {
        text_input(edit, font(13.0, 400.0))
            .key(key)
            .label(asks)
            .placeholder(asks, t.muted)
            .single_line()
            .color(t.text)
            .caret(t.accent, t.accent.alpha(0.25))
            .align_y(Align::Center)
            .no_focus_ring()
            .grow(1.0)
            .min_w(0.0)
            .h(26.0)
            .px(8.0)
            .radius(7.0)
            .fill(t.field)
            .on_submit(App::save_filter)
    };
    let asks = match kind {
        Kind::Values => "Search values",
        Kind::Contains | Kind::Lacks => "Text",
        Kind::Between => "From",
    };
    let first = field(TEXT, &f.text, asks)
        .autofocus()
        .on_edit(|s: &mut App| &mut s.filtering.text);
    let second = (kind == Kind::Between)
        .then(|| field(TO, &f.to, "To").on_edit(|s: &mut App| &mut s.filtering.to));
    let test = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            ui::picker(t, "filter-kind", "Filter by", kind.name()).on_press(
                move |_: &mut App, tx: &mut Tx| {
                    tx.popup_menu(kind_menu(kind), "filter-kind", |s: &mut App, id, tx| {
                        let kind = (id.and_then(|id| id.parse().ok()))
                            .and_then(|i: usize| Kind::ALL.get(i).copied());
                        if let Some(kind) = kind {
                            (s.filtering.kind, s.filtering.trouble) = (kind, None);
                            tx.focus(TEXT, false);
                        }
                    });
                },
            ),
        )
        .child(first)
        .children(second);
    let trouble = f.trouble.clone().map(|why| {
        text(why)
            .key("filter-trouble")
            .role("status")
            .font(font(13.0, 400.0))
            .color(t.text)
            .wrap()
            .w_full()
    });
    let name = app.column_name(f.col);
    let title = if name == crate::engine::col_name(f.col) {
        format!("Filter Column {name}")
    } else {
        format!("Filter “{name}”")
    };
    Dialog::new("filter", title)
        .open(true)
        .close_button(false)
        .fit()
        .width(440.0)
        .body_padded(true)
        .on_close(close)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(test)
                .children((kind == Kind::Values).then(|| values(app, t, &kit)))
                .children(trouble),
        )
        .footer(
            row()
                .gap(8.0)
                .child(ui::push(t, "filter-cancel", "Cancel", false).on_press(close))
                .child(
                    ui::push(t, "filter-save", "Filter", true)
                        .default_button()
                        .on_press(App::save_filter),
                ),
        )
        .build(&kit, layer);
}
