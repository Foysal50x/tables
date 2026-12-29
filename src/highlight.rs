//! The dialog that makes rules to highlight cells.

use rune::{
    Align, El, LiveRegion, PopupItem, PopupMenu, TextEdit, Tx, col, el, row, text, text_input,
};
use rune_kit::{Dialog, Kit};

use crate::app::App;
use crate::engine::highlight::{Limit, RULE_LIMIT, Rule, Test};
use crate::engine::refs::{MAX_COLS, MAX_ROWS, col_index};
use crate::engine::value;
use crate::engine::{Format, Pos, Rect, Tint, Value, col_name, date};
use crate::store::SheetId;
use crate::theme::{Theme, font, icons};
use crate::ui;

const TEXT: &str = "rule-text";

/// The kinds of rule, in the menu's order.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Above,
    Below,
    Contains,
    Duplicate,
    Overdue,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::Above,
        Self::Below,
        Self::Contains,
        Self::Duplicate,
        Self::Overdue,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Above => "Above",
            Self::Below => "Below",
            Self::Contains => "Contains",
            Self::Duplicate => "Duplicates",
            Self::Overdue => "Overdue",
        }
    }

    /// What to type for it, if anything.
    fn asks(self) -> Option<&'static str> {
        match self {
            Self::Above | Self::Below => Some("Number, date or column"),
            Self::Contains => Some("Text"),
            Self::Duplicate | Self::Overdue => None,
        }
    }

    fn of(test: &Test) -> Self {
        match test {
            Test::Above(_) => Self::Above,
            Test::Below(_) => Self::Below,
            Test::Contains(_) => Self::Contains,
            Test::Duplicate => Self::Duplicate,
            Test::Overdue => Self::Overdue,
        }
    }
}

/// A rule being made or changed.
pub struct Highlighting {
    /// The table and sheet it is for, and the table's revision its cells were chosen in.
    on: (String, SheetId),
    revision: u64,
    range: Rect,
    kind: Kind,
    fill: Tint,
    row: bool,
    /// The rule it takes the place of, and the text that stood for its limit.
    old: Option<(Rule, String)>,
    trouble: Option<String>,
}

impl App {
    /// Starts a rule for the selected cells, or for the whole column when only one is selected.
    pub fn open_highlight(&mut self) {
        let (sheet, r) = (self.sheet(), self.selected());
        let range = self.widened();
        // The first value says what kind is likely.
        let first = r.min.row.max(u32::from(sheet.header));
        let values = self.calc().values();
        let like = (values
            .range(Pos::new(r.min.col, first)..=Pos::new(r.min.col, r.max.row.max(first))))
        .map(|(_, c)| c)
        .find(|c| c.value != Value::Empty);
        let kind = match like {
            Some(c) if c.format == Format::Date => Kind::Overdue,
            Some(c) if matches!(c.value, Value::Text(_)) => Kind::Contains,
            _ => Kind::Above,
        };
        self.rule_text = TextEdit::new("");
        self.highlighting = Some(Highlighting {
            on: (self.doc().id.clone(), self.doc().sheet().id),
            revision: self.doc().revision,
            range,
            kind,
            fill: Tint::Red,
            row: false,
            old: None,
            trouble: None,
        });
    }

    /// The selected cells, or the whole column when only one is. What is selected to the sheet's
    /// end goes on to the last row or column a sheet can have.
    pub fn widened(&self) -> Rect {
        let (sheet, r) = (self.sheet(), self.selected());
        let mut range = r;
        let is_all = |min: u32, max: u32, count: u32| min == 0 && max + 1 >= count;
        if self.sel().rect().is_single() || is_all(r.min.row, r.max.row, sheet.rows()) {
            (range.min.row, range.max.row) = (0, MAX_ROWS - 1);
        }
        if is_all(r.min.col, r.max.col, sheet.cols()) {
            range.max.col = MAX_COLS - 1;
        }
        range
    }

    /// Puts a rule the sheet has into the dialog, to change it.
    fn open_rule(&mut self, k: usize) {
        let Some(rule) = self.sheet().rules().get(k).cloned() else {
            return;
        };
        let typed = match &rule.test {
            Test::Above(Limit::Column(c)) | Test::Below(Limit::Column(c)) => self.column_name(*c),
            Test::Above(Limit::Value(s)) | Test::Below(Limit::Value(s)) => shown_limit(s),
            Test::Contains(s) => s.clone(),
            Test::Duplicate | Test::Overdue => String::new(),
        };
        self.rule_text = TextEdit::new(typed.clone());
        if let Some(h) = &mut self.highlighting {
            (h.range, h.fill, h.row) = (rule.range, rule.fill, rule.row);
            h.kind = Kind::of(&rule.test);
            h.old = Some((rule, typed.trim().into()));
            h.trouble = None;
        }
    }

    /// A column's heading when the sheet has one, or its letter.
    pub fn column_name(&self, c: u32) -> String {
        let heading = Pos::new(c, 0);
        let shown = self.calc().display(self.sheet(), heading);
        match shown.trim() {
            s if self.sheet().header && !s.is_empty() => s.chars().take(40).collect(),
            _ => col_name(c),
        }
    }

    /// What was typed to compare with: a number, a date, or a column by heading or letter.
    fn limit(&self, typed: &str) -> Option<Limit> {
        let typed = typed.trim();
        let text = date::settled(typed, self.dates).unwrap_or_else(|| typed.into());
        if Limit::number(&text).is_some() {
            return Some(Limit::Value(text));
        }
        let heads = || (0..self.sheet().used().0).map(|c| (c, self.column_name(c)));
        let by_heading = (heads().filter(|_| self.sheet().header))
            .find(|(_, name)| name.to_lowercase() == typed.to_lowercase())
            .map(|(c, _)| c);
        by_heading.or_else(|| col_index(typed)).map(Limit::Column)
    }

    /// The rule as set up in the dialog, or what is missing.
    fn made_rule(&self, h: &Highlighting) -> Result<Rule, String> {
        let typed = self.rule_text.text.trim();
        // What a limit shows as can stand for others too, so one left as it was is kept.
        let kept = || {
            let (old, was) = h.old.as_ref()?;
            match &old.test {
                Test::Above(limit) | Test::Below(limit) if was == typed => Some(limit.clone()),
                _ => None,
            }
        };
        let limit = || {
            (kept().or_else(|| self.limit(typed)))
                .ok_or_else(|| "Type a number, a date, or a column such as C.".to_string())
        };
        let test = match h.kind {
            Kind::Above => Test::Above(limit()?),
            Kind::Below => Test::Below(limit()?),
            Kind::Contains if typed.is_empty() => return Err("Type the text to look for.".into()),
            Kind::Contains => Test::Contains(typed.into()),
            Kind::Duplicate => Test::Duplicate,
            Kind::Overdue => Test::Overdue,
        };
        Ok(Rule {
            range: h.range,
            test,
            fill: h.fill,
            row: h.row,
        })
    }

    fn save_rule(&mut self, tx: &mut Tx) {
        let Some(h) = &self.highlighting else { return };
        if h.on != (self.doc().id.clone(), self.doc().sheet().id) {
            self.highlighting = None;
            return;
        }
        let mut rules = self.sheet().rules().to_vec();
        let place = (h.old.as_ref()).and_then(|(old, _)| rules.iter().position(|r| r == old));
        // An agent or the shared folder may have moved the cells or changed the rule since.
        let revision = self.doc().revision;
        let made = match place {
            None if h.old.is_some() => {
                Err("This rule has changed. Close this and open the rule again.".into())
            }
            _ if h.revision != revision => {
                Err("The table has changed. Check which cells this is for.".into())
            }
            None if rules.len() >= RULE_LIMIT => Err(format!(
                "A sheet can have {RULE_LIMIT} rules. Remove one first."
            )),
            _ => self.made_rule(h),
        };
        match (made, place) {
            (Err(why), _) => {
                if let Some(h) = &mut self.highlighting {
                    h.trouble = Some(why);
                    h.revision = revision;
                }
                return;
            }
            (Ok(rule), Some(k)) => rules[k] = rule,
            // The newest wins over the ones before it.
            (Ok(rule), None) => rules.insert(0, rule),
        }
        if !self.may_have_rules() {
            return;
        }
        self.highlighting = None;
        self.change(tx, |s| s.set_rules(rules));
        tx.announce("Highlighted.", LiveRegion::Polite);
    }

    fn remove_rule(&mut self, k: usize, tx: &mut Tx) {
        let mut rules = self.sheet().rules().to_vec();
        if k >= rules.len() {
            return;
        }
        let gone = rules.remove(k);
        if let Some(h) = &mut self.highlighting
            && h.old.as_ref().is_some_and(|(old, _)| *old == gone)
        {
            h.old = None;
        }
        let is_current =
            (self.highlighting.as_ref()).is_some_and(|h| h.revision == self.doc().revision);
        self.change(tx, |s| s.set_rules(rules));
        let revision = self.doc().revision;
        if let Some(h) = self.highlighting.as_mut().filter(|_| is_current) {
            h.revision = revision;
        }
        tx.announce("Removed.", LiveRegion::Polite);
    }

    /// What a person calls the cells of a rule.
    pub fn range_name(&self, r: Rect) -> String {
        let is_whole = r.max.row + 1 == MAX_ROWS;
        let (first, last) = (r.min.col, r.max.col);
        match (is_whole, r.min.row) {
            (true, 0) if first == 0 && last + 1 == MAX_COLS => "every column".into(),
            (true, 0) if first == last => match self.column_name(first) {
                name if name == col_name(first) => format!("column {name}"),
                name => format!("“{name}”"),
            },
            (true, 0) => format!("columns {} to {}", col_name(first), col_name(last)),
            (true, _) => format!("{} and below", Rect::new(r.min, Pos::new(last, r.min.row))),
            _ => r.to_string(),
        }
    }

    fn describe(&self, rule: &Rule) -> String {
        let limit = |l: &Limit| match l {
            Limit::Column(c) => format!("“{}”", self.column_name(*c)),
            Limit::Value(s) => shown_limit(s),
        };
        let test = match &rule.test {
            Test::Above(l) => format!("above {}", limit(l)),
            Test::Below(l) => format!("below {}", limit(l)),
            Test::Contains(s) => format!("contains “{s}”"),
            Test::Duplicate => "duplicates".into(),
            Test::Overdue => "overdue".into(),
        };
        let name = self.range_name(rule.range);
        let row = if rule.row { ", whole row" } else { "" };
        let mut chars = name.chars();
        let first = (chars.next()).map_or_else(String::new, |c| c.to_uppercase().to_string());
        format!("{first}{}: {test}{row}", chars.as_str())
    }
}

/// A limit as a cell would show it.
fn shown_limit(typed: &str) -> String {
    let (v, format) = value::parse_literal(typed);
    value::display(&v, format, None)
}

fn kind_menu(now: Kind) -> PopupMenu {
    PopupMenu::new().items(
        (Kind::ALL.iter().enumerate())
            .map(|(i, k)| PopupItem::new(i.to_string(), k.name()).checked(*k == now)),
    )
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let Some(h) = &app.highlighting else { return };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.highlighting = None;
    let words = |s: String| text(s).font(font(13.0, 400.0)).color(t.text);

    let rules = app.sheet().rules().iter().enumerate().map(|(k, rule)| {
        let name = app.describe(rule);
        let is_open = h.old.as_ref().is_some_and(|(old, _)| old == rule);
        let open = ui::button(t, &format!("rule-{k}"), &format!("Change {name}"))
            .grow(1.0)
            .min_w(0.0)
            .px(8.0)
            .checked(is_open)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .child(swatch(t, rule.fill))
                    .child(words(name.clone()).truncate().grow(1.0).min_w(0.0)),
            )
            .on_press(move |s: &mut App| s.open_rule(k));
        let open = if is_open {
            open.fill(t.accent.alpha(0.13))
        } else {
            open
        };
        row().w_full().gap(4.0).items_center().child(open).child(
            ui::icon_button(
                t,
                &format!("rule-remove-{k}"),
                &format!("Remove {name}"),
                &icons::CLOSE,
                false,
            )
            .on_press(move |s: &mut App, tx: &mut Tx| s.remove_rule(k, tx)),
        )
    });
    let rules: Vec<El> = rules.collect();
    let list = (!rules.is_empty()).then(|| {
        col()
            .key("rules")
            .w_full()
            .gap(2.0)
            .children(rules)
            .child(el().w_full().h(1.0).mt(6.0).fill(t.edge))
    });

    let field = h.kind.asks().map(|asks| {
        text_input(&app.rule_text, font(13.0, 400.0))
            .key(TEXT)
            .label(asks)
            .placeholder(asks, t.muted)
            .single_line()
            .color(t.text)
            .caret(t.accent, t.accent.alpha(0.25))
            .align_y(Align::Center)
            .no_focus_ring()
            .autofocus()
            .grow(1.0)
            .min_w(0.0)
            .h(26.0)
            .px(8.0)
            .radius(7.0)
            .fill(t.field)
            .on_edit(|s: &mut App| {
                if let Some(h) = &mut s.highlighting {
                    h.trouble = None;
                }
                &mut s.rule_text
            })
            .on_submit(App::save_rule)
    });
    let kind = h.kind;
    let test = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            ui::picker(
                t,
                "rule-kind",
                &format!("Highlight {}", kind.name()),
                kind.name(),
            )
            .on_press(move |_: &mut App, tx: &mut Tx| {
                tx.popup_menu(kind_menu(kind), "rule-kind", |s: &mut App, id, tx| {
                    let kind = (id.and_then(|id| id.parse().ok()))
                        .and_then(|i: usize| Kind::ALL.get(i).copied());
                    if let (Some(h), Some(kind)) = (&mut s.highlighting, kind) {
                        (h.kind, h.trouble) = (kind, None);
                        if kind.asks().is_some() {
                            tx.focus(TEXT, false);
                        }
                    }
                });
            }),
        )
        .children(field);

    let dots = Tint::ALL.map(|tint| {
        let on = h.fill == tint;
        let e = swatch(t, tint)
            .key(format!("rule-{}", tint.name()))
            .role("button")
            .label(tint.fill_name())
            .checked(on)
            .focusable(true)
            .center()
            .on_press(move |s: &mut App| {
                if let Some(h) = &mut s.highlighting {
                    h.fill = tint;
                }
            });
        if on {
            ui::chosen_ring(e, t, t.text)
        } else {
            e.child(el())
        }
    });
    let whole = ui::check(t, "rule-row", "Fill the whole row", h.row).on_press(|s: &mut App| {
        if let Some(h) = &mut s.highlighting {
            h.row = !h.row;
        }
    });
    let trouble = (h.trouble.clone()).map(|why| {
        words(why)
            .key("rule-trouble")
            .role("status")
            .wrap()
            .w_full()
    });
    let save = if h.old.is_some() {
        "Save Rule"
    } else {
        "Add Rule"
    };
    Dialog::new(
        "highlight",
        format!("Highlight in {}", app.range_name(h.range)),
    )
    .open(true)
    .close_button(false)
    .fit()
    .width(440.0)
    .body_padded(true)
    .body_scrollable(true)
    .on_close(close)
    .child(
        col()
            .w_full()
            .gap(12.0)
            .children(list)
            .child(test)
            .children(trouble)
            .child(row().px(4.0).gap(8.0).children(dots))
            .child(row().child(whole)),
    )
    .footer(
        row()
            .gap(8.0)
            .child(ui::push(t, "rule-close", "Close", false).on_press(close))
            .child(
                ui::push(t, "rule-save", save, true)
                    .default_button()
                    .on_press(App::save_rule),
            ),
    )
    .build(&kit, layer);
}

fn swatch(t: &Theme, tint: Tint) -> El {
    el().size(ui::SWATCH, ui::SWATCH)
        .radius(ui::SWATCH / 2.0)
        .fill(t.fill(tint))
        .border(1.0, t.ink(tint).alpha(0.18))
}
