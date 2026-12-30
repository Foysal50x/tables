//! The dialog that tells why a number differs from an earlier version of its table.

use rune::{El, PopupItem, PopupMenu, Tx, col, el, row, text};
use rune_kit::{Dialog, Kit};

use crate::app::{App, now_serial};
use crate::engine::Pos;
use crate::engine::value::grouped;
use crate::engine::why::{Account, Version, explain};
use crate::store::{Doc, SheetId};
use crate::theme::{Theme, font};
use crate::ui;
use crate::versions::{self, Stamp};

/// How many changes are listed. The rest are added up below them.
const LISTED: usize = 50;
/// How many cells of earlier versions are gone through to find one where the number differs.
const SEARCHED: usize = 200_000;

pub struct Asked {
    /// The table, its revision, and the cell asked about.
    on: String,
    revision: u64,
    sheet: SheetId,
    pos: Pos,
    /// The earlier versions, newest first, and the one it is compared with.
    stamps: Vec<Stamp>,
    at: usize,
    pub told: Result<Account, String>,
    /// The table changed since the last look, so this one is new.
    is_anew: bool,
}

fn version(doc: &Doc, now: f64) -> Version<'_> {
    let sheets = doc.sheets.iter();
    let sheets = sheets.map(|s| (s.id, s.name.as_str(), &s.grid)).collect();
    Version::new(sheets, now)
}

impl App {
    /// Asks about the active cell, compared with the last version where it was different.
    pub fn open_why(&mut self) {
        let (sheet, pos) = (self.doc().sheet().id, self.sel().active);
        self.ask_why(sheet, pos, None);
    }

    /// Compares with the version at `picked`, or finds one.
    fn ask_why(&mut self, sheet: SheetId, pos: Pos, picked: Option<usize>) {
        let doc = self.doc();
        let stamps = versions::list(&self.prefs, &doc.id);
        let mut found: Option<(usize, Result<Account, String>)> = None;
        if let Some(k) = doc.position(sheet) {
            let now = now_serial();
            let new = version(doc, now);
            let mut left = SEARCHED;
            for at in picked.map_or(0..stamps.len(), |at| at..at + 1) {
                let saved = stamps.get(at);
                let Some(saved) = saved.and_then(|s| versions::read(&self.prefs, &doc.id, *s))
                else {
                    continue;
                };
                let old = Doc::of(doc.id.clone(), saved);
                let told = explain(&version(&old, now), &new, (k, pos), now);
                let is_it = told.as_ref().is_ok_and(|a| !a.is_same());
                if is_it || found.is_none() {
                    found = Some((at, told));
                }
                let size = old.sheets.iter().map(|s| s.grid.cells().len()).sum();
                left = left.saturating_sub(size);
                if is_it || left == 0 {
                    break;
                }
            }
        }
        let (at, told) = found.unwrap_or_else(|| {
            let none = if picked.is_some() {
                "That version can’t be read."
            } else {
                "No earlier version of this table is kept yet."
            };
            (picked.unwrap_or(0), Err(none.into()))
        });
        self.asked = Some(Asked {
            on: doc.id.clone(),
            revision: doc.revision,
            sheet,
            pos,
            stamps,
            at,
            told,
            is_anew: false,
        });
    }

    /// Whether what is told still holds. Looks again if an agent or the shared folder changed
    /// the table.
    fn is_told(&mut self) -> bool {
        let Some(a) = &self.asked else { return false };
        if a.on != self.doc().id {
            self.asked = None;
            return false;
        }
        if a.revision != self.doc().revision {
            self.ask_why(a.sheet, a.pos, None);
            if let Some(a) = &mut self.asked {
                a.is_anew = true;
            }
            return false;
        }
        true
    }

    fn pick_version(&mut self, stamp: Stamp) {
        if !self.is_told() {
            return;
        }
        let Some(a) = &self.asked else { return };
        let stamps = versions::list(&self.prefs, &a.on);
        if let Some(at) = stamps.iter().position(|s| *s == stamp) {
            self.ask_why(a.sheet, a.pos, Some(at));
        }
    }

    fn show_change(&mut self, (sheet, pos): (SheetId, Pos), tx: &mut Tx) {
        if self.is_told()
            && let Some(a) = self.asked.take()
        {
            self.go_to(&a.on, sheet, pos, tx);
        }
    }
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let Some(a) = &app.asked else { return };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.asked = None;
    let words = |s: String, ink| text(s).font(font(12.0, 400.0)).color(ink);
    let short = |s: &str| -> String {
        let line = s.chars().map(|c| if c.is_control() { ' ' } else { c });
        line.take(120).collect()
    };

    let picker = a.stamps.get(a.at).map(|stamp| {
        let shown = ui::moment(stamp.modified, app.dates);
        let label = format!("Compared with {shown}");
        row()
            .gap(8.0)
            .items_center()
            .child(words("Compared with".into(), t.muted))
            .child(ui::picker(t, "why-version", &label, &shown).on_press(
                |s: &mut App, tx: &mut Tx| {
                    let Some(a) = &s.asked else { return };
                    let stamps = a.stamps.clone();
                    let items = (stamps.iter().enumerate()).map(|(k, stamp)| {
                        PopupItem::new(k.to_string(), ui::moment(stamp.modified, s.dates))
                            .checked(k == a.at)
                    });
                    let menu = PopupMenu::new().items(items);
                    tx.popup_menu(menu, "why-version", move |s: &mut App, id, _| {
                        let at = id.and_then(|id| id.parse::<usize>().ok());
                        if let Some(stamp) = at.and_then(|at| stamps.get(at)) {
                            s.pick_version(*stamp);
                        }
                    });
                },
            ))
    });

    let said = match &a.told {
        Err(why) => why.clone(),
        Ok(told) if told.is_same() => format!("{} was {} then too.", a.pos, told.after),
        Ok(told) => format!(
            "{} was {}. Now it is {}: {}.",
            a.pos, told.before, told.after, told.by
        ),
    };
    let anew = a
        .is_anew
        .then(|| words("The table has changed. This is new.".into(), t.text).key("why-anew"));

    let mut shares = Vec::new();
    let mut notes = Vec::new();
    if let Ok(told) = &a.told {
        for (i, share) in told.shares.iter().take(LISTED).enumerate() {
            let by = told.signed(share.by);
            // The buttons keep their column where a change has no cell to show.
            let show = match share.at {
                Some(at) => ui::push(t, &format!("why-show-{i}"), "Show", false)
                    .label(format!("Show {}", share.place))
                    .on_press(move |s: &mut App, tx: &mut Tx| s.show_change(at, tx)),
                None => el().w(63.0),
            };
            let line = row()
                .key(format!("why-{i}"))
                .w_full()
                .py(6.0)
                .gap(12.0)
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(words(short(&share.place), t.text).truncate())
                        .child(words(short(&share.change), t.muted).truncate()),
                )
                .child(words(by, t.text))
                .child(show);
            shares.push(line);
        }
        if told.shares.len() > LISTED {
            let rest = &told.shares[LISTED..];
            let by = told.signed(rest.iter().map(|s| s.by).sum());
            let n = grouped(rest.len() as f64, 0);
            notes.push(format!("And {n} more, together {by}."));
        }
        match told.idle {
            _ if told.is_same() => {}
            0 => {}
            1 => notes.push("1 other change it reads didn’t move it.".into()),
            n => {
                let n = grouped(n as f64, 0);
                notes.push(format!("{n} other changes it reads didn’t move it."));
            }
        }
    }
    let notes = notes.into_iter().enumerate();
    let notes = notes.map(|(i, note)| words(note, t.muted).key(format!("why-note-{i}")));

    Dialog::new("why", "Why Did This Change?")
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
                .children(picker)
                .child(
                    words(said, t.text)
                        .key("why-said")
                        .role("status")
                        .wrap()
                        .w_full(),
                )
                .children(anew)
                .child(col().w_full().children(shares))
                .children(notes),
        )
        .footer(
            ui::push(t, "why-done", "Done", true)
                .default_button()
                .autofocus()
                .on_press(close),
        )
        .build(&kit, layer);
}
