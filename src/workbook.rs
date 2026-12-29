//! Tables from Excel files and Excel files from tables, and what each leaves out.

use rune::{Color, El, Tx, col, row, text};
use rune_kit::{Dialog, Kit};

use crate::app::{App, now_ms, now_serial};
use crate::engine::xlsx::{self, Colors, Notes};
use crate::engine::{Calc, Tint};
use crate::import::counted;
use crate::store::{Doc, NamedSheet, SHEET_LIMIT};
use crate::theme::{self, Theme, font};
use crate::ui;

/// An Excel file as the table it will become.
pub struct Workbook {
    file: String,
    doc: Doc,
    notes: Notes,
}

/// Calls `f` with the colours a table has in light mode, which are those of its files.
fn with_colors<T>(f: impl FnOnce(&Colors) -> T) -> T {
    let light = theme::theme(false);
    let rgb = |c: Color| {
        let hex = c.hex();
        u32::from_str_radix(&hex[1..7], 16).expect("a colour is written in hex")
    };
    f(&Colors {
        fill: &|t: Tint| rgb(light.fill(t)),
        text: &|color, fill| rgb(color.map_or_else(|| light.text_on(fill), |t| light.ink(t))),
    })
}

impl Workbook {
    pub fn new(file: &str, title: &str, bytes: &[u8]) -> Result<Self, String> {
        let book = with_colors(|colors| xlsx::read(bytes, colors, now_serial()))?;
        if book.sheets.len() > SHEET_LIMIT {
            return Err(format!(
                "The file has {} sheets, and a table can have {SHEET_LIMIT}.",
                book.sheets.len()
            ));
        }
        let sheets = (1..).zip(book.sheets);
        let sheets = sheets.map(|(id, (name, grid))| NamedSheet::new(id, name, grid));
        let mut doc = Doc::with_sheets(String::new(), title.into(), now_ms(), sheets.collect());
        for k in 0..doc.sheets.len() {
            let sheet = &doc.sheets[k];
            let name = match doc.check_name(&sheet.name, Some(sheet.id)) {
                Ok(name) => name,
                Err(_) => doc.free_name(&sheet.name),
            };
            if name != sheet.name {
                doc.rename_sheet(k, name);
            }
        }
        Ok(Self {
            file: file.into(),
            doc,
            notes: book.notes,
        })
    }
}

impl App {
    fn finish_workbook(&mut self, tx: &mut Tx) {
        let Some(book) = self.workbook.take() else {
            return;
        };
        if self.may_hold(&book.doc) {
            self.new_doc(&book.doc.title, book.doc.sheets, tx);
        }
    }

    pub fn export_excel(&mut self, tx: &mut Tx) {
        let (bytes, notes) = written(self.doc());
        let name = format!("{}.xlsx", self.table_file_name());
        out::save(name, bytes, notes, tx);
    }
}

/// A table as an Excel file, and what isn't in it.
pub fn written(doc: &Doc) -> (Vec<u8>, Notes) {
    let sheets = doc.book();
    let mut calc = Calc::default();
    calc.run(&sheets, now_serial());
    with_colors(|colors| xlsx::write(&sheets, &calc, colors))
}

fn tell_left_out(notes: &Notes) {
    if !notes.is_empty() {
        let lines = notes.lines().join("\n");
        ui::tell("Not everything is in the Excel file.", &lines);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod out {
    use super::*;

    pub fn save(name: String, bytes: Vec<u8>, notes: Notes, tx: &mut Tx) {
        let options = rune::FileDialogOptions {
            title: "Export Excel".into(),
            file_name: Some(name),
            ..Default::default()
        };
        tx.save_file(options, move |_: &mut App, picked, _| {
            let Ok(Some(path)) = picked else { return };
            match std::fs::write(&path, bytes) {
                Ok(()) => tell_left_out(&notes),
                Err(e) => ui::tell("Couldn’t export.", &e.to_string()),
            }
        });
    }
}

#[cfg(target_arch = "wasm32")]
mod out {
    use js_sys::wasm_bindgen::{JsCast, JsValue};
    use js_sys::{Array, Function, Object, Reflect, Uint8Array};

    use super::*;

    const KIND: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

    fn call(on: &JsValue, name: &str, args: &[&JsValue]) -> Result<JsValue, JsValue> {
        let f: Function = Reflect::get(on, &name.into())?.dyn_into()?;
        f.apply(on, &args.iter().copied().collect::<Array>())
    }

    /// Has the browser download it.
    fn download(name: &str, bytes: &[u8]) -> Result<(), JsValue> {
        let global = js_sys::global();
        let get = |name: &str| Reflect::get(&global, &name.into());
        let options = Object::new();
        Reflect::set(&options, &"type".into(), &KIND.into())?;
        let parts = Array::of1(&Uint8Array::from(bytes));
        let blob: Function = get("Blob")?.dyn_into()?;
        let blob = Reflect::construct(&blob, &Array::of2(&parts, &options))?;
        let urls = get("URL")?;
        let url = call(&urls, "createObjectURL", &[&blob])?;
        let link = call(&get("document")?, "createElement", &[&"a".into()])?;
        Reflect::set(&link, &"href".into(), &url)?;
        Reflect::set(&link, &"download".into(), &name.into())?;
        call(&link, "click", &[])?;
        call(&urls, "revokeObjectURL", &[&url])?;
        Ok(())
    }

    pub fn save(name: String, bytes: Vec<u8>, notes: Notes, _: &mut Tx) {
        match download(&name, &bytes) {
            Ok(()) => tell_left_out(&notes),
            Err(_) => ui::tell("Couldn’t export.", "The browser didn’t save the file."),
        }
    }
}

/// How many sheets are named before the rest are only counted.
const NAMED: usize = 8;

/// What an Excel file will become, before it does.
pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let Some(book) = &app.workbook else { return };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.workbook = None;
    let line = |s: String, color| text(s).font(font(13.0, 400.0)).color(color).wrap().w_full();
    let sheets = &book.doc.sheets;
    let named = sheets.iter().take(NAMED).map(|s| {
        let (cols, rows) = s.grid.used();
        row()
            .w_full()
            .gap(12.0)
            .child(line(s.name.clone(), t.text).truncate().grow(1.0))
            .child(
                text(format!(
                    "{}, {}",
                    counted(rows as usize, "row", "rows"),
                    counted(cols as usize, "column", "columns")
                ))
                .font(font(12.0, 400.0))
                .color(t.muted)
                .shrink_by(0.0),
            )
    });
    let more = sheets.len().saturating_sub(NAMED);
    let more = (more > 0).then(|| line(format!("And {more} more."), t.muted));
    let list = col()
        .key("book-sheets")
        .w_full()
        .gap(6.0)
        .children(named)
        .children(more);
    let notes = (!book.notes.is_empty()).then(|| {
        let lines = (book.notes.lines().into_iter()).map(|s| line(s, t.muted));
        col()
            .key("book-notes")
            .w_full()
            .gap(4.0)
            .child(line("Not everything comes along:".into(), t.text))
            .children(lines)
    });
    Dialog::new("workbook", format!("Import “{}”", book.file))
        .open(true)
        .close_button(false)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .on_close(close)
        .width(460.0)
        .child(col().w_full().gap(16.0).child(list).children(notes))
        .footer(
            row()
                .gap(8.0)
                .child(ui::push(t, "book-cancel", "Cancel", false).on_press(close))
                .child(
                    ui::push(t, "book-go", "Import", true)
                        .default_button()
                        .autofocus()
                        .on_press(App::finish_workbook),
                ),
        )
        .build(&kit, layer);
}
