//! Limiting what cells may hold: the dialog that sets it up, the list of choices beside a cell,
//! and saying what is wrong with one.

use std::collections::HashSet;

use rune::{
    Align, El, Key, KeyEvent, LiveRegion, Mods, PopupItem, PopupMenu, TextEdit, Tx, col, el, icon,
    row, text, text_input,
};
use rune_kit::{Dialog, Kit};

use crate::app::App;
use crate::edit::{Place, tidy};
use crate::engine::check::{Allow, CHECK_LIMIT, CHOICE_LIMIT, Check};
use crate::engine::refs::MAX_ROWS;
use crate::engine::{Format, Pos, Rect, Value, date, filter};
use crate::store::SheetId;
use crate::theme::{Theme, font, icons};
use crate::ui;

const CHOICES: &str = "check-choices";
const FROM: &str = "check-from";
const TO: &str = "check-to";
/// The most values a new list starts out with. A column with more isn't likely to be one of a few.
const LIKELY: usize = 20;

#[derive(Clone, Copy, Default, PartialEq)]
enum Kind {
    #[default]
    List,
    Number,
    Date,
}

impl Kind {
    const ALL: [Self; 3] = [Self::List, Self::Number, Self::Date];

    fn name(self) -> &'static str {
        match self {
            Self::List => "One of a List",
            Self::Number => "Number",
            Self::Date => "Date",
        }
    }

    /// The field typed in first.
    fn field(self) -> &'static str {
        match self {
            Self::List => CHOICES,
            Self::Number | Self::Date => FROM,
        }
    }
}

/// A check being set up.
#[derive(Default)]
pub struct Checking {
    pub open: bool,
    /// The table and sheet it is for, and the revision its cells were chosen in.
    on: (String, SheetId),
    revision: u64,
    range: Option<Rect>,
    /// The check it takes the place of.
    old: Option<Check>,
    kind: Kind,
    /// A choice on each line.
    choices: TextEdit,
    from: TextEdit,
    to: TextEdit,
    trouble: Option<String>,
}

impl App {
    /// Sets up what the selected cells may hold. With only one selected, that is the check it is
    /// in, or else its whole column.
    pub fn open_check(&mut self) {
        let (sheet, active) = (self.sheet(), self.sel().active);
        let widened = self.widened();
        let old = if self.sel().rect().is_single() {
            sheet.check_at(active)
        } else {
            sheet.checks().iter().find(|c| c.range == widened)
        };
        let old = old.cloned();
        let range = old.as_ref().map_or(widened, |c| c.range);
        let mut c = Checking {
            open: true,
            on: (self.doc().id.clone(), self.doc().sheet().id),
            revision: self.doc().revision,
            range: Some(range),
            ..Checking::default()
        };
        match old.as_ref().map(|c| &c.allow) {
            Some(Allow::OneOf(choices)) => c.choices = TextEdit::new(choices.join("\n")),
            Some(Allow::Number(from, to)) => {
                c.kind = Kind::Number;
                (c.from, c.to) = (TextEdit::new(from.clone()), TextEdit::new(to.clone()));
            }
            Some(Allow::Date(from, to)) => {
                c.kind = Kind::Date;
                (c.from, c.to) = (TextEdit::new(from.clone()), TextEdit::new(to.clone()));
            }
            None => (c.kind, c.choices) = self.likely_check(range),
        }
        c.old = old;
        self.checking = c;
    }

    /// The kind a new check is likely to be, and the choices a list starts out with: what the
    /// column has already.
    fn likely_check(&self, range: Rect) -> (Kind, TextEdit) {
        let first = Pos::new(
            range.min.col,
            range.min.row.max(u32::from(self.sheet().header)),
        );
        let last = Pos::new(range.min.col, range.max.row.max(first.row));
        let like = (self.calc().values().range(first..=last).map(|(_, c)| c))
            .find(|c| c.value != Value::Empty);
        let kind = match like {
            Some(c) if c.format == Format::Date => Kind::Date,
            Some(c) if matches!(c.value, Value::Num(_)) => Kind::Number,
            _ => Kind::List,
        };
        let is_column = range.cols() == 1 && range.max.row + 1 == MAX_ROWS;
        let mut has: Vec<String> = Vec::new();
        if kind == Kind::List && is_column {
            has = filter::choices(self.sheet(), self.calc(), range.min.col)
                .into_iter()
                .map(|(s, _)| s.replace(['\n', '\r'], " ").trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        if has.len() > LIKELY {
            has.clear();
        }
        (kind, TextEdit::new(has.join("\n")))
    }

    /// What is asked for, or what is wrong with it.
    fn asked_of_cells(&self) -> Result<Allow, String> {
        let c = &self.checking;
        // A date is kept with the year first, which every computer reads and shows the same way.
        let settled = |s: &str| {
            let s = date::settled(s, self.dates).unwrap_or_else(|| s.trim().into());
            (date::parse(&s).filter(|_| s.contains('/')))
                .and_then(|n| date::pattern(n, "yyyy-mm-dd"))
                .unwrap_or(s)
        };
        let (from, to) = (settled(&c.from.text), settled(&c.to.text));
        let (allow, wrong) = match c.kind {
            Kind::List => {
                let mut seen = HashSet::new();
                let choices: Vec<String> = (c.choices.text.lines().map(settled))
                    .filter(|s| !s.is_empty() && seen.insert(s.to_lowercase()))
                    .collect();
                if choices.is_empty() {
                    return Err("Type at least one choice.".into());
                }
                if choices.len() > CHOICE_LIMIT {
                    return Err(format!("A list can have {CHOICE_LIMIT} choices."));
                }
                (Allow::OneOf(choices), "A choice can’t be a formula.")
            }
            Kind::Number => (
                Allow::Number(from, to),
                "Type numbers with the smaller one first, or leave them empty for any number.",
            ),
            Kind::Date => (
                Allow::Date(from, to),
                "Type dates with the earlier one first, or leave them empty for any date.",
            ),
        };
        if allow.is_sound() {
            Ok(allow)
        } else {
            Err(wrong.into())
        }
    }

    fn save_check(&mut self, tx: &mut Tx) {
        let Some(range) = self.checking.range.filter(|_| self.is_checking_here()) else {
            self.checking.open = false;
            return;
        };
        let mut checks = self.sheet().checks().to_vec();
        let old = self.checking.old.as_ref();
        let place = old.and_then(|old| checks.iter().position(|c| c == old));
        let made = if self.checking.revision != self.doc().revision {
            // An agent or the shared folder may have moved the cells or changed the check since.
            Err("The table has changed. Close this and open it again.".into())
        } else {
            self.asked_of_cells()
        };
        let made = made.map(|allow| Check { range, allow });
        match (made, place) {
            (Err(why), _) => {
                self.checking.trouble = Some(why);
                return;
            }
            (Ok(check), Some(k)) => checks[k] = check,
            (Ok(check), None) => {
                checks.retain(|c| !(range.contains(c.range.min) && range.contains(c.range.max)));
                if checks.len() >= CHECK_LIMIT {
                    self.checking.trouble = Some(format!(
                        "A sheet can have {CHECK_LIMIT} of these. Remove one first."
                    ));
                    return;
                }
                // The first one that has a cell counts, so it wins over the ones it is within.
                checks.insert(0, check);
            }
        }
        if !self.may_have_checks() {
            return;
        }
        self.checking.open = false;
        self.change(tx, |s| s.set_checks(checks));
        let said = match self.broken.len() {
            0 => "Saved.".into(),
            1 => "Saved. One cell holds something else and is marked.".into(),
            n => format!("Saved. {n} cells hold something else and are marked."),
        };
        tx.announce(said, LiveRegion::Polite);
    }

    fn remove_check(&mut self, tx: &mut Tx) {
        let is_here = self.is_checking_here();
        self.checking.open = false;
        if let Some(old) = self.checking.old.take().filter(|_| is_here) {
            let mut checks = self.sheet().checks().to_vec();
            checks.retain(|c| *c != old);
            self.change(tx, |s| s.set_checks(checks));
            tx.announce("Removed.", LiveRegion::Polite);
        }
    }

    fn is_checking_here(&self) -> bool {
        self.checking.on == (self.doc().id.clone(), self.doc().sheet().id)
    }

    /// Why the cell being edited can't be left holding what was typed.
    pub fn refused(&self) -> Option<String> {
        let e = self.editing.as_ref()?;
        let doc = self.doc();
        let sheet = &doc.sheets[doc.position(e.sheet)?].grid;
        let check = sheet.check_at(e.pos)?;
        let typed = tidy(&self.input.text, &doc.names());
        let is_fine = (self.editing_here().is_some() && typed == self.editable(e.pos))
            || check.takes(&typed, sheet.style(e.pos), self.dates);
        (!is_fine).then(|| asks(&check.allow))
    }

    /// The choices for a cell, if it has a list of them.
    fn choices_at(&self, p: Pos) -> &[String] {
        match self.sheet().check_at(p).map(|c| &c.allow) {
            Some(Allow::OneOf(choices)) => choices,
            _ => &[],
        }
    }

    /// Whether the active cell is alone and has a list to choose from.
    pub fn can_choose(&self) -> bool {
        self.viewing.is_none()
            && self.editing.is_none()
            && self.sel().rect().is_single()
            && !self.choices_at(self.sel().active).is_empty()
    }

    /// The choices for the cell being edited: all of them until something is typed, and then those
    /// that have it, first the ones that begin with it.
    pub fn choices(&self) -> Vec<String> {
        let Some(e) = self.editing_here() else {
            return Vec::new();
        };
        let all = self.choices_at(e.pos);
        let typed = self.input.text.trim().to_lowercase();
        if typed.is_empty() || !self.is_typed_in(e.pos) {
            return all.to_vec();
        }
        let has = |s: &&String| s.to_lowercase().contains(&typed);
        let mut found: Vec<String> = all.iter().filter(has).cloned().collect();
        found.sort_by_key(|s| !s.to_lowercase().starts_with(&typed));
        found
    }

    fn is_typed_in(&self, p: Pos) -> bool {
        self.input.text != self.editable(p)
    }

    /// Which of the choices Return takes: the one the arrows went to, or else the one typed or
    /// the first that has what was typed. `None` leaves the cell as it was.
    pub fn choice(&self, choices: &[String]) -> Option<usize> {
        let e = self.editing_here()?;
        let typed = self.input.text.trim().to_lowercase();
        (e.choice.filter(|k| *k < choices.len()))
            .or_else(|| choices.iter().position(|s| s.to_lowercase() == typed))
            .or_else(|| {
                let is_begun = !typed.is_empty() && self.is_typed_in(e.pos);
                (is_begun && !choices.is_empty()).then_some(0)
            })
    }

    /// Finishes the entry with a choice.
    pub fn take_choice(&mut self, choice: &str) {
        self.input = TextEdit::new(choice);
    }
}

/// What to type instead.
fn asks(allow: &Allow) -> String {
    let ends = |what: &str, small: &str, large: &str, from: &str, to: &str| match (from, to) {
        ("", "") => format!("Type a {what}."),
        (from, "") => format!("Type a {what}, {from} or {large}."),
        ("", to) => format!("Type a {what}, {to} or {small}."),
        (from, to) => format!("Type a {what} from {from} to {to}."),
    };
    match allow {
        Allow::OneOf(choices) => {
            let some = choices.iter().take(6).cloned().collect::<Vec<_>>();
            let more = if choices.len() > some.len() {
                "…"
            } else {
                ""
            };
            format!("Type one of these: {}{more}", some.join(", "))
        }
        Allow::Number(from, to) => ends("number", "less", "more", from, to),
        Allow::Date(from, to) => ends("date", "earlier", "later", from, to),
    }
}

/// What is wrong with the active cell, beside the formula.
pub fn status(app: &App, t: &Theme) -> Option<El> {
    let p = app.sel().active;
    if app.editing.is_some() || !app.broken.contains(&p) {
        return None;
    }
    let check = app.sheet().check_at(p)?;
    Some(
        text(asks(&check.allow))
            .key("broken")
            .role("status")
            .font(font(12.0, 400.0))
            .color(t.danger)
            .truncate()
            .max_w(360.0)
            .pr(14.0),
    )
}

/// Marks a cell that holds what it may not, whose top right corner is at `(x, y)`.
pub fn mark(t: &Theme, p: Pos, (x, y): (f32, f32)) -> El {
    el().key(format!("broken-{p}"))
        .absolute(x - 8.0, y + 2.0)
        .size(5.0, 5.0)
        .radius(2.5)
        .fill(t.danger)
        .inert()
}

/// Opens the list of the active cell, whose top right corner is at `(x, y)`.
pub fn opener(t: &Theme, (x, y): (f32, f32)) -> El {
    ui::button(t, "choose", "Choose")
        .absolute(x + 6.0, y + 3.0)
        .min_w(0.0)
        .size(20.0, 20.0)
        .radius(5.0)
        .fill(t.panel)
        .border(1.0, t.edge)
        .child(icon(&icons::CHEVRON, 14.0).color(t.text))
        .on_press(|s: &mut App, tx: &mut Tx| s.begin_edit(Place::Cell, None, tx))
}

/// The choices for the cell being edited, to go in a panel under it.
pub fn list(app: &App, t: &Theme, choices: Vec<String>) -> El {
    let now = app.choice(&choices);
    let lines = choices.into_iter().enumerate().map(|(i, s)| {
        let on = now == Some(i);
        let line = row()
            .key(choice_key(i))
            .role("option")
            .label(s.clone())
            .w_full()
            .h(26.0)
            .px(8.0)
            .items_center()
            .radius(6.0)
            .child(
                text(s.clone())
                    .font(font(13.0, 400.0))
                    .color(if on { t.on_accent } else { t.text })
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                app.take_choice(&s);
                app.commit(tx);
            });
        if on {
            line.fill(t.accent)
        } else {
            line.hover(t.hover)
        }
    });
    let lines: Vec<El> = lines.collect();
    col()
        .key("choices-list")
        .w(220.0)
        .h((lines.len() as f32 * 26.0 + 10.0).min(218.0))
        .padding(5.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .children(lines)
}

pub fn choice_key(i: usize) -> String {
    format!("choice-{i}")
}

/// Return starts the next choice, where a field would press the dialog's button.
fn choices_key(s: &mut App, ev: &KeyEvent, _: &mut Tx) -> bool {
    let is_line = ev.key == Key::Enter && ev.mods == Mods::NONE;
    if is_line {
        s.checking.choices.insert("\n");
    }
    is_line
}

fn kind_menu(now: Kind) -> PopupMenu {
    PopupMenu::new().items(
        (Kind::ALL.iter().enumerate())
            .map(|(i, k)| PopupItem::new(i.to_string(), k.name()).checked(*k == now)),
    )
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let c = &app.checking;
    let Some(range) = c.range.filter(|_| c.open) else {
        return;
    };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.checking.open = false;
    let kind = c.kind;
    let field = |key: &'static str, edit: &TextEdit, asks: &'static str| {
        text_input(edit, font(13.0, 400.0))
            .key(key)
            .label(asks)
            .placeholder(asks, t.muted)
            .color(t.text)
            .caret(t.accent, t.accent.alpha(0.25))
            .no_focus_ring()
            .px(8.0)
            .radius(7.0)
            .fill(t.field)
    };
    let end = |key, edit, asks| {
        field(key, edit, asks)
            .single_line()
            .align_y(Align::Center)
            .grow(1.0)
            .min_w(0.0)
            .h(26.0)
            .on_submit(App::save_check)
    };
    let picker = ui::picker(t, "check-kind", "Allow", kind.name()).on_press(
        move |_: &mut App, tx: &mut Tx| {
            tx.popup_menu(kind_menu(kind), "check-kind", |s: &mut App, id, tx| {
                let kind = (id.and_then(|id| id.parse().ok()))
                    .and_then(|i: usize| Kind::ALL.get(i).copied());
                if let Some(kind) = kind {
                    (s.checking.kind, s.checking.trouble) = (kind, None);
                    tx.focus(kind.field(), false);
                }
            });
        },
    );
    let mut test = row().w_full().gap(8.0).items_center().child(picker);
    let mut choices = None;
    if kind == Kind::List {
        choices = Some(
            field(CHOICES, &c.choices, "One choice on each line")
                .autofocus()
                .py(6.0)
                .w_full()
                .h(150.0)
                .on_edit(|s: &mut App| &mut s.checking.choices)
                .on_input_key(choices_key),
        );
    } else {
        test = test
            .child(
                end(FROM, &c.from, "From")
                    .autofocus()
                    .on_edit(|s: &mut App| &mut s.checking.from),
            )
            .child(end(TO, &c.to, "To").on_edit(|s: &mut App| &mut s.checking.to));
    }
    let trouble = c.trouble.clone().map(|why| {
        text(why)
            .key("check-trouble")
            .role("status")
            .font(font(13.0, 400.0))
            .color(t.text)
            .wrap()
            .w_full()
    });
    let remove = (c.old.is_some())
        .then(|| ui::push(t, "check-remove", "Remove", false).on_press(App::remove_check));
    Dialog::new(
        "check",
        format!("Allowed Values in {}", app.range_name(range)),
    )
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
            .children(choices)
            .children(trouble),
    )
    .footer(
        row()
            .gap(8.0)
            .children(remove)
            .child(ui::push(t, "check-cancel", "Cancel", false).on_press(close))
            .child(
                ui::push(t, "check-save", "Save", true)
                    .default_button()
                    .on_press(App::save_check),
            ),
    )
    .build(&kit, layer);
}
