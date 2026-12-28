//! Importing a CSV file: a look at what it will become, and the ways to correct that first.

use rune::{Align, El, FileHandle, PopupItem, PopupMenu, Tx, col, el, icon, row, text};
use rune_kit::{Dialog, DialogMetrics, Kit, ScrollBar};

use crate::app::{App, now_serial};
use crate::engine::import::{BYTE_LIMIT, Encoding, Kind, Plan, SEPARATORS};
use crate::engine::value::grouped;
use crate::engine::{Calc, Pos, Value, col_name};
use crate::store::NamedSheet;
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
    /// The table to add a sheet to. Without one, the file becomes a table.
    into: Option<String>,
    state: Result<Ready, String>,
}

struct Ready {
    plan: Plan,
    /// The first rows as their cells will show them, and which are numbers.
    shown: Vec<Vec<(String, bool)>>,
    /// Why the last change couldn't be made.
    trouble: Option<String>,
}

impl Ready {
    fn new(plan: Plan) -> Self {
        let mut ready = Self {
            plan,
            shown: Vec::new(),
            trouble: None,
        };
        ready.look();
        ready
    }

    fn look(&mut self) {
        let width = self.plan.columns.len();
        let limit = (SHOWN_CELLS / width.max(1)).clamp(3, SHOWN_ROWS);
        let sheet = self.plan.sheet(limit);
        let mut calc = Calc::default();
        calc.run(&[("", &sheet)], now_serial());
        let results = calc.on(0);
        let rows = limit.min(self.plan.count() + usize::from(self.plan.header));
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

impl App {
    /// Asks for a file and reads it.
    pub fn import(&mut self, as_sheet: bool, tx: &mut Tx) {
        if as_sheet && !self.may_have_sheets() {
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
        let into = as_sheet.then(|| self.doc().id.clone());
        tx.pick_file(options, move |s: &mut Self, picked, tx| match picked {
            Ok(Some(file)) => s.read(file, into, tx),
            Ok(None) => {}
            Err(e) => s.offer("the file", into, Err(format!("{e}")), tx),
        });
    }

    fn read(&mut self, file: FileHandle, into: Option<String>, tx: &mut Tx) {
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
    fn offer(
        &mut self,
        file: &str,
        into: Option<String>,
        bytes: Result<Vec<u8>, String>,
        tx: &mut Tx,
    ) {
        self.commit(tx);
        self.popover = None;
        let state = bytes
            .map_err(|e| format!("The file couldn’t be read: {e}"))
            .and_then(|b| Plan::new(&b, self.dates))
            .map(Ready::new);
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

    /// Changes how the file is read.
    fn replan(&mut self, f: impl FnOnce(&mut Plan) -> Result<(), String>) {
        if let Some(Import {
            state: Ok(ready), ..
        }) = &mut self.importing
        {
            ready.trouble = f(&mut ready.plan).err();
            ready.look();
        }
    }

    /// Makes the table or sheet.
    fn finish_import(&mut self, tx: &mut Tx) {
        let Some(import) = self.importing.take() else {
            return;
        };
        let Ok(ready) = &import.state else { return };
        let sheet = ready.plan.sheet(usize::MAX);
        let Some(id) = &import.into else {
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
            let verb = if import.into.is_some() {
                "Import as Sheet"
            } else {
                "Import"
            };
            dialog(format!("Import “{}”", import.file))
                .width(860.0)
                .child(preview(ready, t, &kit, hair))
                .footer(
                    row()
                        .gap(8.0)
                        .child(push("import-cancel", "Cancel", false).on_press(close))
                        .child(
                            push(GO, verb, true)
                                .default_button()
                                .autofocus()
                                .on_press(App::finish_import),
                        ),
                )
                .build(&kit, layer);
        }
    }
}

fn preview(ready: &Ready, t: &Theme, kit: &Kit, hair: f32) -> El {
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
    let check = el()
        .size(16.0, 16.0)
        .center()
        .radius(4.0)
        .fill(if header { t.accent } else { t.field })
        .children(header.then(|| icon(&icons::CHECK, 12.0).color(t.on_accent)));
    let count = |n: usize, one: &str, many: &str| {
        format!(
            "{} {}",
            grouped(n as f64, 0),
            if n == 1 { one } else { many }
        )
    };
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
                        s.replan(|p| p.split(sep));
                    }
                });
            }),
        )
        .child(
            row()
                .key("import-header")
                .role("checkbox")
                .label("First row has headings")
                .checked(header)
                .focusable(true)
                .h(24.0)
                .ml(8.0)
                .px(6.0)
                .gap(6.0)
                .items_center()
                .radius(7.0)
                .hover(t.hover)
                .child(check)
                .child(
                    text("First row has headings")
                        .font(font(12.0, 400.0))
                        .color(t.text),
                )
                .on_press(|s: &mut App| {
                    s.replan(|p| {
                        p.set_header(!p.header);
                        Ok(())
                    });
                }),
        )
        .child(el().grow(1.0))
        .child(
            small(format!(
                "{}, {}",
                count(plan.count(), "row", "rows"),
                count(plan.columns.len(), "column", "columns")
            ))
            .key("import-size")
            .role("status"),
        );

    let columns = plan.columns.iter().enumerate().map(|(c, column)| {
        let values = ready.shown.iter().map(|r| &r[c]);
        let widest = (values.clone())
            .map(|(s, _)| text_width(s, false))
            .fold(0.0, f32::max);
        let kind = column.kind.name();
        let w = (widest + 20.0)
            .max(text_width(kind, false) + 44.0)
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
                        s.replan(|p| {
                            p.choose(c, *kind);
                            Ok(())
                        });
                    }
                });
            },
        );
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
            .child(row().h(34.0).px(4.0).items_center().child(menu))
            .children(cells)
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

    let notes = notes(ready).into_iter().enumerate().map(|(i, note)| {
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

/// What to check before importing.
fn notes(ready: &Ready) -> Vec<String> {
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
    let columns = || plan.columns.iter().enumerate();
    let unsure: Vec<String> = (columns().filter(|(_, c)| c.is_unsure))
        .map(|(c, _)| name(c))
        .collect();
    if !unsure.is_empty() {
        let more = unsure.len().saturating_sub(NAMED);
        let mut named = unsure[..unsure.len().min(NAMED)].join(", ");
        if more > 0 {
            named = format!("{named} and {more} more");
        }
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
