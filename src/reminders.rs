//! The dialog that makes a calendar file of a column of dates.

use rune::{El, PopupItem, PopupMenu, Tx, col, row, text};
use rune_kit::{Dialog, Kit};

use crate::app::{App, now_ms, now_serial};
use crate::engine::reminders::{self, Alert, Ask, Reminders};
use crate::engine::value::grouped;
use crate::import::counted;
use crate::save::{self, File};
use crate::theme::{Theme, font};
use crate::ui;

/// The most dates shown before the file is made.
const SAMPLES: usize = 8;

pub struct Reminding {
    /// The table, and its revision that was looked at.
    on: (String, u64),
    ask: Ask,
    found: Reminders,
    /// Rows a filter hides, which are left out.
    hidden: usize,
    /// The table changed since the last look, so this one is new.
    is_anew: bool,
}

impl App {
    pub fn open_reminders(&mut self) {
        let at = self.sel().active.col;
        self.find_dates(reminders::likely(self.sheet(), self.calc(), at));
    }

    fn find_dates(&mut self, ask: Ask) {
        let doc = self.doc();
        let rows = self.sheet().used().1;
        let shown: Vec<u32> = self.hidden.within((0, rows)).collect();
        self.reminding = Some(Reminding {
            on: (doc.id.clone(), doc.revision),
            ask,
            hidden: rows as usize - shown.len(),
            found: reminders::find(
                self.sheet(),
                self.calc(),
                ask,
                shown.into_iter(),
                now_serial(),
            ),
            is_anew: false,
        });
    }

    fn save_reminders(&mut self, tx: &mut Tx) {
        let Some(r) = &self.reminding else { return };
        if r.on != (self.doc().id.clone(), self.doc().revision) {
            // An agent or the shared folder changed it, and what was shown may be wrong now.
            self.find_dates(r.ask);
            if let Some(r) = &mut self.reminding {
                r.is_anew = true;
            }
            return;
        }
        if r.found.list.is_empty() {
            return;
        }
        let table = format!("{}-{}", self.doc().id, self.doc().sheet().id);
        let text = reminders::calendar(&r.found.list, r.ask.alert, &table, now_ms());
        let file = File {
            title: "Save Reminders",
            name: format!("{}.ics", self.file_name()),
            kind: "text/calendar",
            bytes: text.into_bytes(),
        };
        self.reminding = None;
        save::save(file, || {}, tx);
    }

    /// Opens a menu of the sheet's columns, to change what is asked.
    fn pick_date_column(&self, now: u32, key: &'static str, set: fn(&mut Ask, u32), tx: &mut Tx) {
        let items = (0..self.sheet().used().0)
            .map(|c| PopupItem::new(c.to_string(), self.column_title(c)).checked(c == now));
        tx.popup_menu(
            PopupMenu::new().items(items),
            key,
            move |s: &mut App, id, _| {
                let col = id.and_then(|id| id.parse().ok());
                if let (Some(col), Some(mut ask)) = (col, s.reminding.as_ref().map(|r| r.ask)) {
                    set(&mut ask, col);
                    s.find_dates(ask);
                }
            },
        );
    }
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let Some(r) = &app.reminding else { return };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.reminding = None;
    let words = |s: String, ink| text(s).font(font(12.0, 400.0)).color(ink);
    let ask = r.ask;
    let column = |key: &'static str, label: &str, now: u32, set: fn(&mut Ask, u32)| {
        let title = app.column_title(now);
        ui::picker(t, key, &format!("{label}: {title}"), &title)
            .on_press(move |s: &mut App, tx: &mut Tx| s.pick_date_column(now, key, set, tx))
    };
    let alert = ui::picker(
        t,
        "remind-alert",
        &format!("Alert: {}", ask.alert.name()),
        ask.alert.name(),
    )
    .on_press(move |_: &mut App, tx: &mut Tx| {
        let items = (Alert::ALL.iter().enumerate()).map(|(i, alert)| {
            PopupItem::new(i.to_string(), alert.name()).checked(*alert == ask.alert)
        });
        tx.popup_menu(
            PopupMenu::new().items(items),
            "remind-alert",
            |s: &mut App, id, _| {
                let alert = id
                    .and_then(|id| id.parse().ok())
                    .and_then(|i: usize| Alert::ALL.get(i));
                if let (Some(alert), Some(r)) = (alert, &mut s.reminding) {
                    r.ask.alert = *alert;
                }
            },
        );
    });
    let option = |label: &str, picker: El| {
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(words(label.into(), t.muted).w(48.0))
            .child(picker)
    };
    let options = col()
        .w_full()
        .gap(6.0)
        .child(option(
            "Dates",
            column("remind-date", "Dates", ask.date, |ask, c| ask.date = c),
        ))
        .child(option(
            "Names",
            column("remind-name", "Names", ask.name, |ask, c| ask.name = c),
        ))
        .child(option("Alert", alert));

    let count = r.found.list.len();
    let mut notes = Vec::new();
    if r.is_anew {
        notes.push("The table has changed. Check the dates again.".into());
    }
    if count == 0 {
        notes.push("There are no dates from today on in that column.".into());
    }
    if r.found.past > 0 {
        let past = counted(r.found.past, "date", "dates");
        notes.push(format!("{past} before today left out."));
    }
    if r.found.unread > 0 {
        let cells = counted(r.found.unread, "cell", "cells");
        notes.push(format!("{cells} left out, not being a date."));
    }
    if r.hidden > 0 {
        let rows = counted(r.hidden, "row", "rows");
        notes.push(format!("{rows} left out, hidden by a filter."));
    }
    if count > 0 {
        notes.push(
            "Open the saved file to add these to your calendar. They don’t follow later changes \
             to the table; save a new file for those."
                .into(),
        );
    }
    let notes = notes.into_iter().enumerate().map(|(i, note)| {
        words(note, t.text)
            .key(format!("remind-note-{i}"))
            .wrap()
            .w_full()
    });
    let samples = (r.found.list.iter().take(SAMPLES).enumerate()).map(|(i, reminder)| {
        let name = reminder.name.chars();
        let name = name.map(|c| if c.is_control() { ' ' } else { c }).take(80);
        row()
            .key(format!("remind-sample-{i}"))
            .w_full()
            .h(24.0)
            .gap(12.0)
            .items_center()
            .child(
                words(name.collect(), t.text)
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(words(reminder.date(), t.text))
    });
    let more = count.saturating_sub(SAMPLES);
    let more = (more > 0).then(|| words(format!("And {} more.", grouped(more as f64, 0)), t.muted));
    let go = ui::push(t, "remind-go", "Save Calendar File…", true);
    let go = if count > 0 {
        go.default_button()
            .autofocus()
            .on_press(App::save_reminders)
    } else {
        go.opacity(0.4).disabled(true)
    };
    Dialog::new("reminders", "Reminders from Dates")
        .open(true)
        .close_button(false)
        .fit()
        .width(480.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(close)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(options)
                .child(col().w_full().children(samples).children(more))
                .children(notes),
        )
        .footer(
            row()
                .gap(8.0)
                .child(ui::push(t, "remind-cancel", "Cancel", false).on_press(close))
                .child(go),
        )
        .build(&kit, layer);
}
