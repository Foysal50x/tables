//! The dialog that lists likely mistakes in a table, each with a way to its cell and a fix.

use rune::{El, LiveRegion, Tx, col, row, text};
use rune_kit::{Dialog, Kit};

use crate::app::App;
use crate::engine::health::{self, Finding};
use crate::engine::value::grouped;
use crate::theme::{Theme, font};
use crate::ui;

/// How many are listed at once. Fixing some makes room for the rest.
const LISTED: usize = 50;

pub struct Checkup {
    /// The table it is for, and its revision that was looked at.
    on: String,
    revision: u64,
    /// Each with the name of its cell. The table can lose a sheet while they are listed.
    found: Vec<(String, Finding)>,
    /// The table changed since the last look, so this one is new.
    is_anew: bool,
}

impl App {
    pub fn open_health(&mut self) {
        let doc = self.doc();
        let named = |f: Finding| {
            let place = match &doc.sheets[f.sheet].name {
                name if doc.sheets.len() > 1 => format!("{name} {}", f.at()),
                _ => f.at().to_string(),
            };
            (place, f)
        };
        let found = health::check(&doc.book(), &self.book, self.dates);
        self.checkup = Some(Checkup {
            on: doc.id.clone(),
            revision: doc.revision,
            found: found.into_iter().map(named).collect(),
            is_anew: false,
        });
    }

    /// Whether what is listed still holds. Looks again if an agent or the shared folder changed
    /// the table.
    fn is_listed(&mut self) -> bool {
        let Some(c) = &self.checkup else { return false };
        if c.on != self.doc().id {
            self.checkup = None;
            return false;
        }
        if c.revision != self.doc().revision {
            self.open_health();
            if let Some(c) = &mut self.checkup {
                c.is_anew = true;
            }
            return false;
        }
        true
    }

    fn show_finding(&mut self, i: usize, tx: &mut Tx) {
        if !self.is_listed() {
            return;
        }
        let Some(mut c) = self.checkup.take() else {
            return;
        };
        if i < c.found.len() {
            let (_, f) = c.found.swap_remove(i);
            let sheet = self.doc().sheets[f.sheet].id;
            self.go_to(&c.on, sheet, f.at(), tx);
        }
    }

    fn fix_finding(&mut self, i: usize, tx: &mut Tx) {
        if !self.is_listed() {
            return;
        }
        let Some(mut c) = self.checkup.take() else {
            return;
        };
        if i < c.found.len() {
            let (_, f) = c.found.swap_remove(i);
            self.change_at(self.open, f.sheet, tx, |sheet| f.fix(sheet));
            tx.announce("Fixed.", LiveRegion::Polite);
        }
        self.open_health();
    }
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let Some(c) = &app.checkup else { return };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.checkup = None;
    let words = |s: String, ink| text(s).font(font(12.0, 400.0)).color(ink);
    let n = c.found.len();
    let found = match n {
        0 => "No likely mistakes found.".into(),
        1 => "1 likely mistake.".into(),
        _ => format!("{} likely mistakes.", grouped(n as f64, 0)),
    };
    let anew = c.is_anew.then(|| {
        words("The table has changed. This list is new.".into(), t.text).key("health-anew")
    });
    let short = |s: &str| -> String {
        let line = s.chars().map(|c| if c.is_control() { ' ' } else { c });
        line.take(80).collect()
    };
    let findings = (c.found.iter().take(LISTED).enumerate()).map(|(i, (place, f))| {
        let change = format!("{} → {}", short(&f.before), short(&f.after));
        row()
            .key(format!("health-{i}"))
            .w_full()
            .py(6.0)
            .gap(8.0)
            .items_center()
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(words(format!("{place}: {}", f.said), t.text).truncate())
                    .child(words(change, t.muted).truncate()),
            )
            .child(
                ui::push(t, &format!("health-show-{i}"), "Show", false)
                    .label(format!("Show {place}"))
                    .on_press(move |s: &mut App, tx: &mut Tx| s.show_finding(i, tx)),
            )
            .child(
                ui::push(t, &format!("health-fix-{i}"), "Fix", false)
                    .label(format!("Fix {place}, {}", f.said))
                    .on_press(move |s: &mut App, tx: &mut Tx| s.fix_finding(i, tx)),
            )
    });
    let more = (n > LISTED).then(|| {
        let more = grouped((n - LISTED) as f64, 0);
        words(format!("And {more} more."), t.muted)
    });
    Dialog::new("health", "Check for Mistakes")
        .open(true)
        .close_button(false)
        .fit()
        .width(560.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(close)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(words(found, t.text).key("health-found").role("status"))
                .children(anew)
                .child(col().w_full().children(findings).children(more)),
        )
        .footer(
            ui::push(t, "health-done", "Done", true)
                .default_button()
                .autofocus()
                .on_press(close),
        )
        .build(&kit, layer);
}
