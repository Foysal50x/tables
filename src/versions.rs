//! Earlier versions of tables: kept as tables change, looked at in the grid, and restored.
//!
//! A version is a table's saved text from before a later one replaced it. Natively each is a file
//! beside the saved tables, because the preferences file is rewritten whole at every save. In a
//! browser they are in `localStorage` with everything else, and get little room.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use rune::prefs::Prefs;
use rune::{El, LiveRegion, PopupItem, PopupMenu, Tx, el, icon, row, text};

use crate::app::App;
use crate::store::{self, Doc, Saved};
use crate::theme::{Theme, font, icons};
use crate::ui;

/// A table being edited keeps a version this often.
const EVERY_MS: i64 = 10 * 60_000;
const DAY_MS: i64 = 86_400_000;
/// The most bytes the versions of all tables take together.
const LIMIT: u64 = if cfg!(target_arch = "wasm32") {
    1_000_000
} else {
    50_000_000
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// When the table was last edited as it is in this version.
    pub modified: i64,
    /// When something else replaced it. Both are milliseconds since 1970.
    kept: i64,
}

impl Stamp {
    fn name(self) -> String {
        format!("{}-{}", self.modified, self.kept)
    }

    fn parse(name: &str) -> Option<Self> {
        let (modified, kept) = name.rsplit_once('-')?;
        Some(Self {
            modified: modified.parse().ok()?,
            kept: kept.parse().ok()?,
        })
    }
}

struct Kept {
    id: String,
    stamp: Stamp,
    size: u64,
}

/// Where the files are, or `None` for keys in the preferences.
fn folder(prefs: &Prefs) -> Option<PathBuf> {
    Some(prefs.path()?.with_file_name("versions"))
}

/// Ids from a shared folder are names someone else chose, and here they become paths and keys.
fn is_safe(id: &str) -> bool {
    !id.is_empty() && (id.bytes()).all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

const INDEX: &str = "versions";

fn key(id: &str, stamp: Stamp) -> String {
    format!("version.{id}.{}", stamp.name())
}

/// The versions of one table, or of all, oldest first.
fn all(prefs: &Prefs, only: Option<&str>) -> Vec<Kept> {
    let mut found = Vec::new();
    if let Some(dir) = folder(prefs) {
        let ids = match only {
            Some(id) => vec![id.to_string()],
            None => (fs::read_dir(&dir).into_iter().flatten().flatten())
                .filter_map(|e| e.file_name().into_string().ok())
                .collect(),
        };
        for id in ids.into_iter().filter(|id| is_safe(id)) {
            for file in fs::read_dir(dir.join(&id)).into_iter().flatten().flatten() {
                let name = file.file_name();
                let stamp = name.to_str().and_then(|n| n.strip_suffix(".json"));
                if let (Some(stamp), Ok(meta)) = (stamp.and_then(Stamp::parse), file.metadata()) {
                    let (id, size) = (id.clone(), meta.len());
                    found.push(Kept { id, stamp, size });
                }
            }
        }
    } else {
        let index: String = prefs.get(INDEX).unwrap_or_default();
        found.extend(index.split_whitespace().filter_map(|item| {
            let mut parts = item.split(':');
            let (id, stamp, size) = (parts.next()?, parts.next()?, parts.next()?);
            Some(Kept {
                id: id.into(),
                stamp: Stamp::parse(stamp)?,
                size: size.parse().ok()?,
            })
        }));
        found.retain(|k| only.is_none_or(|id| id == k.id));
    }
    found.sort_by_key(|k| (k.stamp.kept, k.stamp.modified));
    found
}

fn save_index(prefs: &mut Prefs, kept: &[Kept]) -> bool {
    let index: Vec<String> = (kept.iter())
        .map(|k| format!("{}:{}:{}", k.id, k.stamp.name(), k.size))
        .collect();
    prefs.set(INDEX, &index.join(" ")).is_ok()
}

fn put(prefs: &mut Prefs, id: &str, stamp: Stamp, text: &str) {
    if let Some(dir) = folder(prefs) {
        let dir = dir.join(id);
        let part = dir.join("unfinished");
        // Without room on the disk there is no version, and the table itself still gets saved.
        let _ = fs::create_dir_all(&dir)
            .and_then(|()| fs::write(&part, text))
            .and_then(|()| fs::rename(&part, dir.join(format!("{}.json", stamp.name()))))
            .inspect_err(|_| drop(fs::remove_file(&part)));
        return;
    }
    let mut kept = all(prefs, None);
    kept.push(Kept {
        id: id.into(),
        stamp,
        size: text.len() as u64,
    });
    if prefs.set(&key(id, stamp), text).is_err() || !save_index(prefs, &kept) {
        discard(prefs, id, stamp);
    }
}

fn discard(prefs: &mut Prefs, id: &str, stamp: Stamp) {
    if let Some(dir) = folder(prefs) {
        fs::remove_file(dir.join(id).join(format!("{}.json", stamp.name()))).ok();
        return;
    }
    let mut kept = all(prefs, None);
    kept.retain(|k| (k.id.as_str(), k.stamp) != (id, stamp));
    prefs.remove(&key(id, stamp)).ok();
    save_index(prefs, &kept);
}

/// The versions of a table, newest first.
pub fn list(prefs: &Prefs, id: &str) -> Vec<Stamp> {
    all(prefs, Some(id)).iter().rev().map(|k| k.stamp).collect()
}

fn read(prefs: &Prefs, id: &str, stamp: Stamp) -> Option<Saved> {
    let text = match folder(prefs) {
        _ if !is_safe(id) => return None,
        Some(dir) => {
            fs::read_to_string(dir.join(id).join(format!("{}.json", stamp.name()))).ok()?
        }
        None => prefs.get(&key(id, stamp))?,
    };
    Saved::parse(&text)
}

/// Whether a table that has been open `since` needs another version.
pub fn is_due(prefs: &Prefs, id: &str, now: i64, since: i64) -> bool {
    // Versions and openings from before the clock was set back lie ahead of it, and say nothing
    // about how long ago the last one was.
    let last = (list(prefs, id).into_iter()).find(|s| s.kept <= now);
    last.is_none_or(|last| now - last.kept >= EVERY_MS || (last.kept < since && since <= now))
}

/// Keeps the text of a table that is about to be replaced.
pub fn keep(prefs: &mut Prefs, id: &str, text: &str, modified: i64, now: i64) {
    keep_within(prefs, id, text, modified, now, LIMIT);
}

fn keep_within(prefs: &mut Prefs, id: &str, text: &str, modified: i64, now: i64, limit: u64) {
    if !is_safe(id) || text.len() as u64 > limit {
        return;
    }
    put(
        prefs,
        id,
        Stamp {
            modified,
            kept: now,
        },
        text,
    );
    // Past a day, the last version of each day is enough. This goes for every table, or old
    // versions of one would push out recent ones of another below.
    let mut before = BTreeMap::<String, Stamp>::new();
    for k in all(prefs, None) {
        let day = |s: Stamp| s.kept.div_euclid(DAY_MS);
        if let Some(a) = before.insert(k.id.clone(), k.stamp)
            && now - a.kept > DAY_MS
            && day(a) == day(k.stamp)
        {
            discard(prefs, &k.id, a);
        }
    }
    // The table whose versions take the most room gives up its oldest, so that a big one can't
    // push out the versions of the others.
    let mut kept = all(prefs, None);
    let mut sizes = BTreeMap::<String, u64>::new();
    for k in &kept {
        *sizes.entry(k.id.clone()).or_default() += k.size;
    }
    while sizes.values().sum::<u64>() > limit {
        let Some(id) = (sizes.iter().max_by_key(|(_, size)| **size)).map(|(id, _)| id.clone())
        else {
            return;
        };
        let Some(k) = kept.iter().position(|k| k.id == id) else {
            return;
        };
        let gone = kept.remove(k);
        discard(prefs, &gone.id, gone.stamp);
        *sizes.entry(id).or_default() -= gone.size;
    }
}

/// Gives up the oldest version where tables and versions share their room. `false` once there is
/// none to give up.
pub fn make_room(prefs: &mut Prefs) -> bool {
    if folder(prefs).is_some() {
        return false;
    }
    let oldest = all(prefs, None).into_iter().next();
    (oldest.inspect(|k| discard(prefs, &k.id, k.stamp))).is_some()
}

/// Deletes every version of a table.
pub fn forget(prefs: &mut Prefs, id: &str) {
    for k in all(prefs, Some(id)) {
        discard(prefs, id, k.stamp);
    }
    if let Some(dir) = folder(prefs).filter(|_| is_safe(id)) {
        fs::remove_dir(dir.join(id)).ok();
    }
}

/// An earlier version on screen in place of the open table. It can be looked at and copied from,
/// and nothing changes it.
pub struct Viewing {
    pub doc: Doc,
    /// Newest first.
    stamps: Vec<Stamp>,
    at: usize,
}

impl App {
    /// Shows the newest earlier version of the open table.
    pub fn open_versions(&mut self, tx: &mut Tx) {
        self.settle(tx);
        let stamps = list(&self.prefs, &self.doc().id);
        self.view_version(stamps, 0, 1, tx);
    }

    /// Shows the version at `at`, or past any that can't be read, the next one `step` away.
    fn view_version(&mut self, stamps: Vec<Stamp>, mut at: usize, step: isize, tx: &mut Tx) {
        let id = self.doc().id.clone();
        let saved = loop {
            let Some(stamp) = stamps.get(at) else {
                tx.announce("There is no other version.", LiveRegion::Polite);
                return;
            };
            if let Some(saved) = read(&self.prefs, &id, *stamp) {
                break saved;
            }
            at = at.wrapping_add_signed(step);
        };
        self.keep_scroll();
        let mut doc = Doc::of(id, saved);
        // The same place in each version, to compare them.
        for sheet in &mut doc.sheets {
            if let Some(now) = self.doc().sheets.iter().find(|s| s.id == sheet.id) {
                sheet.scroll = now.scroll;
                sheet.select(now.sel);
            }
        }
        doc.activate(self.doc().sheet().id);
        self.viewing = Some(Viewing { doc, stamps, at });
        self.look();
        self.return_to(tx);
        tx.blur();
    }

    fn step_version(&mut self, step: isize, tx: &mut Tx) {
        if let Some(v) = &self.viewing
            && let Some(at) = v.at.checked_add_signed(step)
        {
            self.view_version(v.stamps.clone(), at, step, tx);
        }
    }

    /// Goes back to the table as it is now.
    pub fn leave_version(&mut self, tx: &mut Tx) {
        if self.viewing.take().is_some() {
            self.look();
            self.return_to(tx);
        }
    }

    /// Makes the table what the version on screen has. Its name stays, Undo takes it back, and
    /// what it replaces is kept as a version.
    pub fn restore_version(&mut self, tx: &mut Tx) {
        let Some(v) = self.viewing.take() else { return };
        let is_fine = (!v.doc.has_sheets() || self.may_have_sheets())
            && (!v.doc.has_rules() || self.may_have_rules())
            && (!v.doc.has_filters() || self.may_have_filters())
            && (!v.doc.has_frozen() || self.may_have_frozen())
            && (!v.doc.has_checks() || self.may_have_checks());
        if !is_fine {
            self.viewing = Some(v);
            return;
        }
        // An agent may have changed the table since.
        self.save();
        let on = v.doc.sheet().id;
        self.edit_at(self.open, on, tx, |doc| doc.sheets = v.doc.sheets);
        self.doc_mut().activate(on);
        store::save_over(&mut self.prefs, &self.docs[self.open]);
        self.look();
        self.return_to(tx);
        tx.announce("Restored.", LiveRegion::Polite);
    }

    fn versions_menu(&self) -> PopupMenu {
        let Some(v) = &self.viewing else {
            return PopupMenu::new();
        };
        PopupMenu::new().items((v.stamps.iter().enumerate()).map(|(k, s)| {
            PopupItem::new(k.to_string(), ui::moment(s.modified, self.dates)).checked(k == v.at)
        }))
    }
}

/// What takes the toolbar's place while a version is on screen.
pub fn bar(app: &App, v: &Viewing, t: &Theme, lights: f32) -> El {
    let title = match app.docs[app.open].title.as_str() {
        "" => "Untitled",
        title => title,
    };
    let word = |key: &str, label: &str| {
        ui::button(t, key, label)
            .px(12.0)
            .child(text(label).font(font(13.0, 500.0)).color(t.text))
    };
    let step = |key: &str, label: &str, glyph, by: isize, can: bool| {
        let b = ui::icon_button(t, key, label, glyph, false);
        if can {
            b.on_press(move |s: &mut App, tx: &mut Tx| s.step_version(by, tx))
        } else {
            b.opacity(0.35).disabled(true)
        }
    };
    let which = word("version", &ui::moment(v.doc.modified, app.dates))
        .pr(5.0)
        .gap(2.0)
        .help("Earlier Versions")
        .child(icon(&icons::CHEVRON, 14.0).color(t.muted))
        .on_press(|s: &mut App, tx: &mut Tx| {
            tx.popup_menu(s.versions_menu(), "version", |s: &mut App, id, tx| {
                if let (Some(at), Some(v)) = (id.and_then(|id| id.parse().ok()), &s.viewing) {
                    s.view_version(v.stamps.clone(), at, 1, tx);
                }
            });
        });
    let show_sidebar = (!app.sidebar).then(|| {
        ui::icon_button(t, "show-sidebar", "Show Sidebar", &icons::SIDEBAR, false)
            .on_press(ui::command("sidebar"))
    });
    let restore = ui::button(t, "version-restore", "Restore")
        .px(12.0)
        .fill(t.accent)
        .hover(t.accent.alpha(0.85))
        .child(text("Restore").font(font(13.0, 600.0)).color(t.on_accent))
        .on_press(App::restore_version);
    row()
        .key("version-bar")
        .role("toolbar")
        .label("Earlier version")
        .w_full()
        .h(ui::BAR_H)
        .items_center()
        .gap(6.0)
        .pl(if lights > 0.0 { lights + 8.0 } else { 18.0 })
        .pr(12.0)
        .fill(t.accent.alpha(0.13))
        .window_drag()
        .children(show_sidebar)
        .child(
            text(title.to_string())
                .font(font(15.0, 600.0))
                .color(t.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(which)
        .child(step(
            "version-newer",
            "Newer Version",
            &icons::UP,
            -1,
            v.at > 0,
        ))
        .child(step(
            "version-older",
            "Older Version",
            &icons::CHEVRON,
            1,
            v.at + 1 < v.stamps.len(),
        ))
        .child(el().grow(1.0))
        .child(restore)
        .child(word("version-done", "Done").on_press(App::leave_version))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;

    fn text(cell: &str) -> String {
        format!(
            r#"{{"title":"T","modified":1,"header":false,"widths":[],"cells":[[0,0,"{cell}",{{}}]]}}"#
        )
    }

    /// Runs a test on preferences in memory, as in a browser, and on ones in a file.
    fn both(name: &str, f: impl Fn(&mut Prefs)) {
        f(&mut Prefs::memory());
        let dir =
            std::env::temp_dir().join(format!("tables-versions-{name}-{}", std::process::id()));
        f(&mut Prefs::at(dir.join("prefs.json")));
        fs::remove_dir_all(&dir).ok();
    }

    fn kept(prefs: &Prefs, id: &str) -> Vec<i64> {
        list(prefs, id).iter().map(|s| s.kept).collect()
    }

    #[test]
    fn versions_are_listed_newest_first_and_forgotten_with_their_table() {
        both("list", |p| {
            keep(p, "a", &text("one"), 5, 10);
            keep(p, "a", &text("two"), 15, 20);
            keep(p, "b", &text("other"), 5, 30);
            assert_eq!(kept(p, "a"), [20, 10]);
            let first = list(p, "a")[1];
            assert_eq!(first.modified, 5);
            let grid = &read(p, "a", first).unwrap().sheets()[0].grid;
            assert_eq!(grid.input(crate::engine::Pos::new(0, 0)), "one");
            forget(p, "a");
            assert_eq!((kept(p, "a").len(), kept(p, "b").len()), (0, 1));
            assert!(read(p, "a", first).is_none());
        });
    }

    #[test]
    fn one_is_due_every_ten_minutes_and_whenever_undo_starts_over() {
        both("due", |p| {
            let due = |p: &Prefs, now, since| is_due(p, "a", now * MINUTE, since * MINUTE);
            assert!(due(p, 0, 0));
            keep(p, "a", "x", 0, 100 * MINUTE);
            assert!(!due(p, 109, 90));
            assert!(due(p, 110, 90));
            assert!(due(p, 102, 101), "opened since");
            // The clock went back, before what is kept and the opening. One version, then the
            // usual wait.
            assert!(due(p, 50, 90));
            keep(p, "a", "x", 0, 50 * MINUTE);
            assert!(!due(p, 51, 90) && !due(p, 59, 90));
            assert!(due(p, 60, 90));
        });
    }

    #[test]
    fn past_a_day_the_last_of_each_day_stays() {
        both("days", |p| {
            let hour = 60 * MINUTE;
            for at in [1, 5, 23, 25, 47, 71, 72] {
                keep(p, "a", "x", at, at * hour);
            }
            assert_eq!(kept(p, "a"), [72, 71, 47, 23].map(|h| h * hour));
        });
    }

    #[test]
    fn old_versions_of_one_table_do_not_push_out_recent_ones_of_another() {
        both("others", |p| {
            let text = |n: usize| "x".repeat(n);
            for at in 1..4 {
                keep_within(p, "a", &text(10), at, at, 100);
            }
            let now = 3 * DAY_MS;
            keep_within(p, "b", &text(60), 0, now, 100);
            keep_within(p, "b", &text(30), 0, now + 1, 100);
            assert_eq!(kept(p, "a"), [3]);
            assert_eq!(kept(p, "b"), [now + 1, now]);
        });
    }

    #[test]
    fn the_table_taking_the_most_room_gives_up_its_oldest() {
        both("room", |p| {
            keep_within(p, "small", "12", 0, 1, 100);
            for at in 2..12 {
                keep_within(p, "big", &"x".repeat(30), at, at, 100);
            }
            assert_eq!(kept(p, "small"), [1]);
            assert_eq!(kept(p, "big"), [11, 10, 9]);
            keep_within(p, "huge", &"x".repeat(101), 0, 20, 100);
            assert!(kept(p, "huge").is_empty());
            assert_eq!(kept(p, "big").len(), 3);
        });
    }

    #[test]
    fn an_id_that_is_a_path_keeps_nothing() {
        both("path", |p| {
            for id in ["../up", "a/b", "", ".", "a:b"] {
                keep(p, id, "x", 0, 1);
                assert!(kept(p, id).is_empty(), "{id}");
            }
        });
    }
}
