//! Importing a CSV file: a look at what it will become, and the ways to correct that first.

use rune::{Align, El, FileHandle, PopupItem, PopupMenu, Tx, col, el, icon, row, text};
use rune_kit::{Dialog, DialogMetrics, Kit, ScrollBar};

use crate::app::{App, now_serial};
use crate::engine::append::{Append, Goes};
use crate::engine::import::{BYTE_LIMIT, Encoding, Kind, Plan, SEPARATORS};
use crate::engine::value::grouped;
use crate::engine::{Calc, Pos, Results, Sheet, Value, col_name};
use crate::grid;
use crate::store::{Doc, NamedSheet, SheetId};
use crate::theme::{Theme, font, icons, text_width};
use crate::ui;

/// How many cells the preview draws at most, in how many rows.
const SHOWN_CELLS: usize = 1500;
const SHOWN_ROWS: usize = 12;
const ROW_H: f32 = 26.0;

pub struct Import {
    /// The file's name, and without its extension.
    file: String,
    title: String,
    into: Target,
    state: Result<Ready, String>,
}

/// What a file becomes. Tables are named by their ids.
#[derive(Clone)]
pub enum Target {
    Table,
    /// A sheet of a table.
    Sheet(String),
    /// Rows of a sheet.
    Rows(String, SheetId),
}

struct Ready {
    plan: Plan,
    /// Where its rows go, when they are added to a sheet.
    append: Option<Append>,
    /// The table's revision that was worked out for.
    revision: u64,
    /// The first rows as their cells will show them, and which are numbers.
    shown: Vec<Vec<(String, bool)>>,
    /// Why the last change couldn't be made.
    trouble: Option<String>,
}

impl Ready {
    /// `on` is the sheet that gets the rows, if one does.
    fn new(mut plan: Plan, on: Option<&On>) -> Self {
        let append = on.map(|on| Append::new(&mut plan, on.sheet(), on.results()));
        let mut ready = Self {
            plan,
            append,
            revision: 0,
            shown: Vec::new(),
            trouble: None,
        };
        ready.look(on);
        ready
    }

    fn look(&mut self, on: Option<&On>) {
        let width = self.plan.columns.len();
        let limit = (SHOWN_CELLS / width.max(1)).clamp(3, SHOWN_ROWS);
        let mut count = self.plan.count();
        let sheet = if let (Some(append), Some(on)) = (&mut self.append, on) {
            append.look(&self.plan, on.sheet(), on.results());
            self.revision = on.doc.revision;
            count = append.rows.len();
            append.sample(&self.plan, on.sheet(), limit)
        } else {
            self.plan.sheet(limit)
        };
        let mut calc = Calc::default();
        calc.run(&[("", &sheet)], now_serial());
        let results = calc.on(0);
        let rows = limit.min(count + usize::from(self.plan.header));
        self.shown = (0..rows as u32)
            .map(|r| {
                (0..width as u32)
                    .map(|c| {
                        let p = Pos::new(c, r);
                        let is_number = matches!(results.value(p), Value::Num(_));
                        (results.display(&sheet, p), is_number)
                    })
                    .collect()
            })
            .collect();
    }
}

/// A sheet that gets rows, with its results.
struct On<'a> {
    doc: &'a Doc,
    k: usize,
    book: Calc,
}

impl On<'_> {
    fn sheet(&self) -> &Sheet {
        &self.doc.sheets[self.k].grid
    }

    fn results(&self) -> &Results {
        self.book.on(self.k)
    }
}

const GONE: &str = "The sheet it was for isn’t there any more.";

/// The sheet a file's rows go to: `Ok(None)` when they become a table or sheet of their own.
fn target<'a>(docs: &'a [Doc], into: &Target) -> Result<Option<On<'a>>, String> {
    let Target::Rows(id, sheet) = into else {
        return Ok(None);
    };
    let doc = docs.iter().find(|d| d.id == *id).ok_or(GONE)?;
    let k = doc.position(*sheet).ok_or(GONE)?;
    let mut book = Calc::default();
    book.run(&doc.book(), now_serial());
    Ok(Some(On { doc, k, book }))
}

impl App {
    /// Asks for a file and reads it. `command` says what it is to become.
    pub fn import(&mut self, command: &str, tx: &mut Tx) {
        let id = self.doc().id.clone();
        let into = match command {
            "import-sheet" => Target::Sheet(id),
            "import-rows" => Target::Rows(id, self.doc().sheet().id),
            _ => Target::Table,
        };
        if matches!(into, Target::Sheet(_)) && !self.may_have_sheets() {
            return;
        }
        let options = rune::FileDialogOptions {
            title: "Import CSV".into(),
            filters: vec![(
                "Tables".into(),
                vec!["csv".into(), "tsv".into(), "tab".into(), "txt".into()],
            )],
            ..Default::default()
        };
        tx.pick_file(options, move |s: &mut Self, picked, tx| match picked {
            Ok(Some(file)) => s.read(file, into, tx),
            Ok(None) => {}
            Err(e) => s.offer("the file", into, Err(format!("{e}")), tx),
        });
    }

    fn read(&mut self, file: FileHandle, into: Target, tx: &mut Tx) {
        let name = file.name().to_string();
        if file.size().is_some_and(|n| n > BYTE_LIMIT) {
            let limit = BYTE_LIMIT >> 20;
            let why = format!("The file is larger than {limit} MB. Split it into smaller files.");
            return self.offer(&name, into, Err(why), tx);
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(app) = self.handle.clone() {
            js_sys::futures::spawn_local(async move {
                let bytes = file.read().await.map_err(|e| e.to_string());
                app.update(move |s, tx| s.offer(&name, into, bytes, tx));
            });
            return;
        }
        let bytes = file.read_bytes().map_err(|e| e.to_string());
        self.offer(&name, into, bytes, tx);
    }

    /// Shows what a file will become, or what is wrong with it.
    fn offer(&mut self, file: &str, into: Target, bytes: Result<Vec<u8>, String>, tx: &mut Tx) {
        self.commit(tx);
        self.popover = None;
        let state = bytes
            .map_err(|e| format!("The file couldn’t be read: {e}"))
            .and_then(|b| Plan::new(&b, self.dates))
            .and_then(|plan| Ok(Ready::new(plan, target(&self.docs, &into)?.as_ref())));
        let title = match file.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() => stem,
            _ => file,
        };
        self.importing = Some(Import {
            file: file.into(),
            title: title.into(),
            into,
            state,
        });
    }

    /// Changes how the file is read, or where its columns go. With `anew`, the columns may be
    /// others now, so each finds its place again.
    fn replan(&mut self, anew: bool, f: impl FnOnce(&mut Ready) -> Result<(), String>) {
        let Some(import) = &mut self.importing else {
            return;
        };
        let Ok(ready) = &mut import.state else {
            return;
        };
        match target(&self.docs, &import.into) {
            Ok(on) => {
                ready.trouble = f(ready).err();
                if let (true, Some(append), Some(on)) = (anew, &mut ready.append, &on) {
                    append.meet(&mut ready.plan, on.sheet(), on.results());
                }
                ready.look(on.as_ref());
            }
            Err(e) => import.state = Err(e),
        }
    }

    /// Adds the rows to their sheet, and selects them.
    fn finish_append(&mut self, tx: &mut Tx) {
        let Some(Import {
            into: Target::Rows(id, sheet),
            state: Ok(ready),
            ..
        }) = &self.importing
        else {
            return;
        };
        let (id, sheet, revision) = (id.clone(), *sheet, ready.revision);
        let place = (self.docs.iter()).position(|d| d.id == id && d.revision == revision);
        let Some((i, k)) = place.and_then(|i| Some((i, self.docs[i].position(sheet)?))) else {
            // An agent or the shared folder changed it, and what was shown may be wrong now.
            self.replan(false, |_| {
                Err("The table has changed. Check the rows again.".into())
            });
            return;
        };
        if !ready.can_add(&self.docs[i].sheets[k].grid) {
            return;
        }
        let Some(Import {
            state: Ok(ready), ..
        }) = self.importing.take()
        else {
            return;
        };
        let Some(append) = &ready.append else { return };
        let mut at = None;
        self.edit_at(i, sheet, tx, |doc| {
            at = append.add(&ready.plan, &mut doc.sheets[k].grid);
        });
        self.select_doc(&id, tx);
        self.show_sheet(sheet, tx);
        if let Some(at) = at {
            self.select(at.min, at.max);
            grid::reveal(self, at.min, tx);
        }
        let rows = counted(append.rows.len(), "row", "rows");
        tx.announce(format!("Added {rows}."), rune::LiveRegion::Polite);
    }

    /// Makes the table or sheet.
    fn finish_import(&mut self, tx: &mut Tx) {
        if self
            .importing
            .as_ref()
            .is_some_and(|i| matches!(i.into, Target::Rows(..)))
        {
            return self.finish_append(tx);
        }
        let Some(import) = self.importing.take() else {
            return;
        };
        let Ok(ready) = &import.state else { return };
        let sheet = ready.plan.sheet(usize::MAX);
        let Target::Sheet(id) = &import.into else {
            return self.new_doc(&import.title, vec![NamedSheet::first(sheet)], tx);
        };
        // An agent or the shared folder may have changed what is on screen since.
        if self.doc().id != *id {
            self.select_doc(id, tx);
        }
        if self.doc().id == *id {
            self.new_sheet(&import.title, sheet, tx);
        } else {
            self.new_doc(&import.title, vec![NamedSheet::first(sheet)], tx);
        }
    }
}

impl Ready {
    fn can_add(&self, sheet: &Sheet) -> bool {
        (self.append.as_ref()).is_none_or(|a| !a.rows.is_empty() && a.trouble(sheet).is_none())
    }
}

fn counted(n: usize, one: &str, many: &str) -> String {
    let n_shown = grouped(n as f64, 0);
    format!("{n_shown} {}", if n == 1 { one } else { many })
}

const GO: &str = "import-go";

pub fn dialog(app: &App, t: &Theme, kit: &Kit, hair: f32, layer: &mut Vec<El>) {
    let Some(import) = &app.importing else { return };
    let mut kit = kit.clone();
    kit.c.text_base = t.text;
    kit.metrics.dialog = Some(DialogMetrics {
        radius: 12.0,
        fill: Some(t.panel),
        border_width: if t.dark { 1.0 } else { 0.0 },
        border_color: Some(t.edge),
        ..DialogMetrics::kit(&kit)
    });
    let push = |key: &str, label: &str, is_main: bool| {
        ui::button(t, key, label)
            .h(28.0)
            .px(14.0)
            .fill(if is_main { t.accent } else { t.field })
            .child(
                text(label.to_string())
                    .font(font(13.0, 500.0))
                    .color(if is_main { t.on_accent } else { t.text }),
            )
    };
    let close = |s: &mut App| s.importing = None;
    let dialog = |title: String| {
        Dialog::new("import", title)
            .open(true)
            .close_button(false)
            .fit()
            .body_padded(true)
            // A short window has no room for the whole preview above the buttons.
            .body_scrollable(true)
            .on_close(close)
    };
    match &import.state {
        Err(why) => dialog(format!("Can’t import “{}”", import.file))
            .role("alertdialog")
            .width(420.0)
            .child(
                text(why.clone())
                    .key("import-error")
                    .font(font(13.0, 400.0))
                    .color(t.text)
                    .wrap()
                    .w_full(),
            )
            .footer(
                push(GO, "OK", true)
                    .default_button()
                    .autofocus()
                    .on_press(close),
            )
            .build(&kit, layer),
        Ok(ready) => {
            let sheet = app.target_sheet();
            let can = sheet.is_none_or(|s| ready.can_add(s));
            let (title, verb) = match (&import.into, &ready.append) {
                (Target::Rows(id, sheet), Some(a)) => {
                    let name = app.name_of(id, *sheet);
                    (
                        format!("Add “{}” to “{name}”", import.file),
                        match a.rows.len() {
                            0 => "Add Rows".into(),
                            n => format!("Add {}", counted(n, "Row", "Rows")),
                        },
                    )
                }
                (Target::Sheet(_), _) => (
                    format!("Import “{}”", import.file),
                    "Import as Sheet".to_string(),
                ),
                _ => (format!("Import “{}”", import.file), "Import".into()),
            };
            let go = push(GO, &verb, true);
            let go = if can {
                go.default_button().autofocus().on_press(App::finish_import)
            } else {
                go.opacity(0.4).disabled(true)
            };
            dialog(title)
                .width(860.0)
                .child(preview(ready, sheet, t, &kit, hair))
                .footer(
                    row()
                        .gap(8.0)
                        .child(push("import-cancel", "Cancel", false).on_press(close))
                        .child(go),
                )
                .build(&kit, layer);
        }
    }
}

fn preview(ready: &Ready, sheet: Option<&Sheet>, t: &Theme, kit: &Kit, hair: f32) -> El {
    let plan = &ready.plan;
    let small = |s: String| text(s).font(font(12.0, 400.0)).color(t.muted);
    let picker = |key: String, label: String, shown: &str| {
        ui::button(t, &key, &label)
            .h(24.0)
            .pl(8.0)
            .pr(4.0)
            .gap(2.0)
            .fill(t.field)
            .child(
                row()
                    .gap(2.0)
                    .items_center()
                    .child(
                        text(shown.to_string())
                            .font(font(12.0, 500.0))
                            .color(t.text),
                    )
                    .child(icon(&icons::CHEVRON, 14.0).color(t.muted)),
            )
    };
    let separator = (SEPARATORS.iter())
        .find(|(s, _)| *s == plan.separator)
        .map_or("", |(_, name)| *name);
    let header = plan.header;
    let check = |key: &str, label: &str, on: bool| {
        let mark = el()
            .size(16.0, 16.0)
            .center()
            .radius(4.0)
            .fill(if on { t.accent } else { t.field })
            .children(on.then(|| icon(&icons::CHECK, 12.0).color(t.on_accent)));
        row()
            .key(key.to_string())
            .role("checkbox")
            .label(label.to_string())
            .checked(on)
            .focusable(true)
            .h(24.0)
            .px(6.0)
            .gap(6.0)
            .items_center()
            .radius(7.0)
            .hover(t.hover)
            .child(mark)
            .child(
                text(label.to_string())
                    .font(font(12.0, 400.0))
                    .color(t.text),
            )
    };
    let size = match &ready.append {
        Some(a) if a.known > 0 => format!(
            "{} to add, {} already there",
            counted(a.rows.len(), "row", "rows"),
            grouped(a.known as f64, 0)
        ),
        Some(a) => format!("{} to add", counted(a.rows.len(), "row", "rows")),
        None => format!(
            "{}, {}",
            counted(plan.count(), "row", "rows"),
            counted(plan.columns.len(), "column", "columns")
        ),
    };
    let skip = ready.append.as_ref().map(|a| {
        check("import-skip", "Skip rows already there", a.skip).on_press(|s: &mut App| {
            s.replan(false, |r| {
                if let Some(a) = &mut r.append {
                    a.skip = !a.skip;
                }
                Ok(())
            });
        })
    });
    let options = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(small("Separated by".into()))
        .child(
            picker(
                "import-separator".into(),
                format!("Separated by {separator}"),
                separator,
            )
            .on_press(|s: &mut App, tx: &mut Tx| {
                let Some(menu) = s.separator_menu() else {
                    return;
                };
                tx.popup_menu(menu, "import-separator", |s: &mut App, id, _| {
                    if let Some(sep) = id.and_then(|id| id.chars().next()) {
                        s.replan(true, |r| r.plan.split(sep));
                    }
                });
            }),
        )
        .child(
            check("import-header", "First row has headings", header)
                .ml(8.0)
                .on_press(|s: &mut App| {
                    s.replan(true, |r| {
                        r.plan.set_header(!r.plan.header);
                        Ok(())
                    });
                }),
        )
        .children(skip)
        .child(el().grow(1.0))
        .child(small(size).key("import-size").role("status"));

    let columns = plan.columns.iter().enumerate().map(|(c, column)| {
        let values = ready.shown.iter().map(|r| &r[c]);
        let widest = (values.clone())
            .map(|(s, _)| text_width(s, false))
            .fold(0.0, f32::max);
        let kind = column.kind.name();
        let goes = (ready.append.as_ref().zip(sheet)).map(|(a, sheet)| (a.into[c], sheet));
        let goes_to = goes.map(|(goes, sheet)| goes_name(goes, ready, sheet));
        let is_out = goes.is_some_and(|(goes, _)| goes == Goes::Nowhere);
        let w = (widest + 20.0)
            .max(text_width(kind, false) + 44.0)
            .max(
                goes_to
                    .as_ref()
                    .map_or(0.0, |s| text_width(s, false) + 44.0),
            )
            .clamp(96.0, 240.0);
        let heading = if plan.header && !plan.raw(0, c).trim().is_empty() {
            plan.raw(0, c).trim().to_string()
        } else {
            format!("Column {}", col_name(c as u32))
        };
        let key = format!("import-kind-{c}");
        let anchor = key.clone();
        let menu = picker(key, format!("{heading}: {kind}"), kind).on_press(
            move |s: &mut App, tx: &mut Tx| {
                let Some(menu) = s.kind_menu(c) else { return };
                tx.popup_menu(menu, &anchor, move |s: &mut App, id, _| {
                    let kind = id.and_then(|id| Kind::ALL.get(id.parse::<usize>().ok()?));
                    if let Some(kind) = kind {
                        s.replan(false, |r| {
                            r.plan.choose(c, *kind);
                            Ok(())
                        });
                    }
                });
            },
        );
        let goes_menu = goes_to.map(|shown| {
            let key = format!("import-goes-{c}");
            let anchor = key.clone();
            let menu = picker(key, format!("{heading} goes to: {shown}"), &shown).on_press(
                move |s: &mut App, tx: &mut Tx| {
                    let Some(menu) = s.goes_menu(c) else { return };
                    tx.popup_menu(menu, &anchor, move |s: &mut App, id, _| {
                        let to = match id {
                            Some("nowhere") => Goes::Nowhere,
                            Some("new") => Goes::New,
                            Some(id) => match id.parse() {
                                Ok(to) => Goes::Column(to),
                                Err(_) => return,
                            },
                            None => return,
                        };
                        s.replan(false, |r| {
                            if let Some(a) = &mut r.append {
                                a.send(c, to);
                            }
                            Ok(())
                        });
                    });
                },
            );
            row().h(30.0).px(4.0).items_end().child(menu)
        });
        let cells = values.enumerate().map(|(r, (shown, is_number))| {
            let is_head = plan.header && r == 0;
            el().w_full()
                .h(ROW_H)
                .px(8.0)
                .justify_center()
                .fill(if is_head { t.header } else { t.bg })
                .child(
                    text(shown.replace(['\n', '\r'], " "))
                        .font(font(13.0, if is_head { 600.0 } else { 400.0 }))
                        .color(t.text)
                        .align(if *is_number { Align::End } else { Align::Start })
                        .w_full()
                        .truncate(),
                )
                .child(
                    el().absolute(0.0, ROW_H - hair)
                        .w_full()
                        .h(hair)
                        .fill(t.line),
                )
        });
        col()
            .key(format!("import-col-{c}"))
            .w(w)
            .children(goes_menu)
            .child(row().h(34.0).px(4.0).items_center().child(menu))
            .child(
                col()
                    .w_full()
                    .opacity(if is_out { 0.35 } else { 1.0 })
                    .children(cells),
            )
    });
    let table = el()
        .w_full()
        .radius(8.0)
        .border(hair, t.edge)
        .clip_rounded(8.0)
        .fill(t.bg)
        .child(
            row()
                .key("import-preview")
                .w_full()
                .scroll_x()
                .child(row().children(columns))
                .scroll_bar(kit),
        );

    let notes = notes(ready, sheet)
        .into_iter()
        .enumerate()
        .map(|(i, note)| {
            text(note)
                .key(format!("import-note-{i}"))
                .font(font(12.0, 400.0))
                .color(t.text)
                .wrap()
                .w_full()
        });
    col().w_full().gap(10.0).child(options).child(table).child(
        col()
            .key("import-notes")
            .role("status")
            .w_full()
            .gap(3.0)
            .children(notes),
    )
}

/// How many columns are named in the notes.
const NAMED: usize = 3;

fn listed(names: &[String]) -> String {
    let named = names[..names.len().min(NAMED)].join(", ");
    match names.len().saturating_sub(NAMED) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// With a capital at the start.
fn sentence(s: &str) -> String {
    let mut chars = s.chars();
    (chars.next()).map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// What a column of the sheet is called where the file's columns go.
fn column_name(ready: &Ready, sheet: &Sheet, c: u32) -> String {
    let head = (ready.append.as_ref()).and_then(|a| a.heading(sheet, c));
    head.map_or_else(
        || format!("Column {}", col_name(c)),
        |h| h.chars().take(40).collect(),
    )
}

fn goes_name(goes: Goes, ready: &Ready, sheet: &Sheet) -> String {
    match goes {
        Goes::Nowhere => "Leave Out".into(),
        Goes::New => "New Column".into(),
        Goes::Column(c) => format!("To {}", column_name(ready, sheet, c)),
    }
}

/// What to check before importing.
fn notes(ready: &Ready, sheet: Option<&Sheet>) -> Vec<String> {
    let plan = &ready.plan;
    let mut notes: Vec<String> = ready.trouble.iter().cloned().collect();
    match plan.encoding {
        Encoding::Unicode => {}
        Encoding::Damaged => {
            notes.push("Some characters can’t be read and show as \u{fffd}.".into());
        }
        Encoding::Windows => notes.push(
            "The file isn’t Unicode, so it was read as Western European text. Check its accents."
                .into(),
        ),
    }
    if let Some(row) = plan.unclosed {
        notes.push(format!(
            "A quote in row {} never ends, so the rest of the file is in one cell.",
            row + 1
        ));
    }
    let name = |c: usize| {
        let head = plan.raw(0, c).trim();
        if plan.header && !head.is_empty() {
            let mut short: String = head.chars().take(40).collect();
            if short.len() < head.len() {
                short.push('…');
            }
            format!("“{short}”")
        } else {
            format!("column {}", col_name(c as u32))
        }
    };
    if let (Some(a), Some(sheet)) = (&ready.append, sheet) {
        notes.extend(a.trouble(sheet));
        if a.rows.is_empty() && a.trouble(sheet).is_none() {
            notes.push(if a.known > 0 {
                "Every row is already in the sheet.".into()
            } else {
                "No column has a value to add. Choose where the columns go.".to_string()
            });
        }
        if a.is_total {
            notes.push(
                "The sheet’s last row looks like a total. The rows go below it, and it won’t \
                 count them."
                    .into(),
            );
        }
        if !a.is_by_heading() && !a.goes_in_empty_sheet() {
            notes.push(
                "The sheet has none of these headings, so the columns go in order. Check where \
                 each goes."
                    .into(),
            );
        }
        let out: Vec<String> = (a.into.iter().enumerate())
            .filter(|(_, goes)| **goes == Goes::Nowhere)
            .map(|(c, _)| name(c))
            .collect();
        if !out.is_empty() {
            let one = out.len() == 1;
            notes.push(format!(
                "{} {} left out.",
                sentence(&listed(&out)),
                if one { "is" } else { "are" }
            ));
        }
    }
    let is_in = |c: usize| (ready.append.as_ref()).is_none_or(|a| a.into[c] != Goes::Nowhere);
    let columns = || (plan.columns.iter().enumerate()).filter(|(c, _)| is_in(*c));
    let unsure: Vec<String> = (columns().filter(|(_, c)| c.is_unsure))
        .map(|(c, _)| name(c))
        .collect();
    if !unsure.is_empty() {
        let named = listed(&unsure);
        notes.push(format!(
            "The dates in {named} could have the day or the month first. Check they are right."
        ));
    }
    let misfits: Vec<_> = columns().filter(|(_, c)| c.misfits > 0).collect();
    for (c, column) in misfits.iter().take(NAMED) {
        let value: String = (plan.raw(column.first, *c).trim().chars().take(30)).collect();
        let what = if matches!(column.kind, Kind::Date(_)) {
            "date"
        } else {
            "number"
        };
        notes.push(if column.misfits == 1 {
            format!(
                "“{value}” in {}, row {}, isn’t a {what} and stays as text.",
                name(*c),
                column.first + 1
            )
        } else {
            format!(
                "{} values in {} aren’t {what}s and stay as text. The first is “{value}” in row {}.",
                grouped(column.misfits as f64, 0),
                name(*c),
                column.first + 1
            )
        });
    }
    if misfits.len() > NAMED {
        let more = misfits.len() - NAMED;
        notes.push(format!("Values in {more} more columns stay as text."));
    }
    notes
}

impl App {
    fn plan(&self) -> Option<&Plan> {
        Some(&self.importing.as_ref()?.state.as_ref().ok()?.plan)
    }

    fn separator_menu(&self) -> Option<PopupMenu> {
        let now = self.plan()?.separator;
        Some(
            PopupMenu::new().items(
                (SEPARATORS.iter())
                    .map(|(s, name)| PopupItem::new(s.to_string(), *name).checked(*s == now)),
            ),
        )
    }

    /// The sheet that gets the rows.
    fn target_sheet(&self) -> Option<&Sheet> {
        let Target::Rows(id, sheet) = &self.importing.as_ref()?.into else {
            return None;
        };
        let doc = self.docs.iter().find(|d| d.id == *id)?;
        Some(&doc.sheets[doc.position(*sheet)?].grid)
    }

    /// What a person calls a sheet: by its table's name when it's the only one.
    fn name_of(&self, id: &str, sheet: SheetId) -> String {
        let doc = self.docs.iter().find(|d| d.id == id);
        let named = doc.and_then(|d| match (&d.sheets[..], d.position(sheet)) {
            (_, None) => None,
            ([_], _) if d.title.is_empty() => Some("Untitled".to_string()),
            ([_], _) => Some(d.title.clone()),
            (sheets, Some(k)) => Some(sheets[k].name.clone()),
        });
        named.unwrap_or_default()
    }

    fn goes_menu(&self, c: usize) -> Option<PopupMenu> {
        let ready = self.importing.as_ref()?.state.as_ref().ok()?;
        let (append, sheet) = (ready.append.as_ref()?, self.target_sheet()?);
        let now = append.into[c];
        // Ones past the last in use would be new columns by another name.
        let columns = (0..append.columns(sheet)).map(|k| {
            PopupItem::new(k.to_string(), column_name(ready, sheet, k))
                .checked(now == Goes::Column(k))
        });
        let menu = PopupMenu::new().items(columns).separator();
        Some(
            menu.item(PopupItem::new("new", "New Column").checked(now == Goes::New))
                .item(PopupItem::new("nowhere", "Leave Out").checked(now == Goes::Nowhere)),
        )
    }

    fn kind_menu(&self, c: usize) -> Option<PopupMenu> {
        let now = self.plan()?.columns.get(c)?.kind;
        Some(
            PopupMenu::new().items(
                (Kind::ALL.iter().enumerate())
                    .map(|(i, k)| PopupItem::new(i.to_string(), k.name()).checked(*k == now)),
            ),
        )
    }
}
