//! What a local agent can do to the tables. Each call is one step a person can undo.

use std::collections::BTreeMap;

use rune::Tx;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value as Json, json};

use crate::app::{App, now_serial};
use crate::edit::tidy;
use crate::engine::functions::FUNCTIONS;
use crate::engine::refs::{MAX_COLS, MAX_ROWS, col_index, quoted};
use crate::engine::{
    Calc, Cell, Format, HAlign, Pos, Rect, Results, Sheet, Splice, Style, Tint, Value, col_name,
    parse,
};
use crate::find::matches;
use crate::store::{self, Doc, NamedSheet, SheetId};

/// The most cells one read returns.
const READ_LIMIT: u32 = 5_000;
/// The most rows one search returns.
const FOUND_LIMIT: usize = 100;
/// The most cells one call may format beyond the ones in use, each of which it creates.
const FORMAT_LIMIT: u64 = 20_000;
/// The most formula results or errors one edit reports.
const REPORT_LIMIT: usize = 100;

type Reply = Result<Json, String>;

pub fn instructions() -> String {
    let names: Vec<&str> = FUNCTIONS.iter().map(|f| f.name).collect();
    format!(
        "Tables is a small spreadsheet app on this computer. Edits appear in its window at once, \
         and the person can undo each call with Command-Z. A table has one or more sheets, shown as \
         tabs. With several, pass `sheet` to say which one a call is for. Put separate lists on \
         separate sheets of one table when they belong together. A formula reads another sheet of \
         its table as =SUM(Income!B2:B9), with quotes around a name that isn't one plain word: \
         'Project Costs'!C5. Write dates as 2026-12-21, since 5/4/2026 is read as May 4. Amounts \
         can have a symbol: $5, €5, ৳5. Cells are named as in Excel: B2, A1:C9, \
         A:A. Use formulas for anything computed, so the table stays live. Right after \
         create_table, call open_table, so the person watches it take shape. To look something up \
         in a long table call find_cells, and to add to the end of a list call append_rows; \
         neither needs the table read first. The title already \
         shows above the cells, so leave it out of them. =SPARK(B2:M2) draws a small trend line \
         inside its cell; there are no other charts, or formulas that read other tables. read_table \
         lists merged cells as `merged`: the top left one holds what they show, and writing a value into \
         another takes them apart. Functions: {}.",
        names.join(", ")
    )
}

pub fn tools() -> Vec<Json> {
    let table = json!({"type": "string", "description": "The table's id, from list_tables or create_table."});
    let sheet = json!({"type": "string", "description": "The sheet's id, from list_sheets. Needed to change a table with several sheets; reading one without it reads the first."});
    let sheet_id = json!({"type": "string", "description": "The sheet's id, from list_sheets."});
    let sheet_name =
        json!({"type": "string", "description": "A name no other sheet of the table has."});
    let rows = json!({
        "type": "array",
        "items": {"type": "array", "items": {"type": ["string", "number", "boolean", "null"]}},
        "description": "Rows of cells, entered as if typed. \"=SUM(B2:B9)\" is a formula; \"$1,200\", \
            \"12%\" and \"2026-03-01\" also set the cell's format. Start text with ' to keep it as \
            text. null leaves a cell as it is and \"\" empties it."
    });
    let named = Tint::ALL.map(Tint::name).join(", ");
    let tint = |what: &str, shades: &str| {
        json!({
            "type": ["string", "null"],
            "description": format!(
                "{what} color: {named}, which suit light and dark mode.{shades} Black and White \
                 stay the same in both."
            ),
        })
    };
    let tool = |name: &str, about: &str, reads: bool, required: &[&str], properties: Json| {
        json!({
            "name": name,
            "description": about,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": reads, "openWorldHint": false},
        })
    };
    vec![
        tool(
            "list_tables",
            "List every table's id, name and sheets, most recently edited first, and which one is on \
             screen. `used` is the part of its first sheet that holds anything.",
            true,
            &[],
            json!({}),
        ),
        tool(
            "read_table",
            "Read a table's cells. `rows` holds what each cell shows. `inputs` holds what was \
             entered, such as the formula, for cells where that differs.",
            true,
            &["table"],
            json!({
                "table": table,
                "sheet": sheet,
                "range": {"type": "string", "description": "Such as A1:D20. Default: every cell in use."},
                "styles": {"type": "boolean", "description": "Also return formatting. Default: false."},
            }),
        ),
        tool(
            "find_cells",
            "Find the rows that have some text in them. Letter case doesn't matter. Returns each \
             row's number, the cells that match, and what the row's cells show from column A on.",
            true,
            &["table", "text"],
            json!({
                "table": table,
                "sheet": {"type": "string", "description": "The sheet's id, from list_sheets. Default: every sheet."},
                "text": {"type": "string", "description": "Matches any part of a cell, as it is shown: $1,200.00 or Mar 1, 2026."},
                "range": {"type": "string", "description": "Only look here, such as B:B or A2:D500. Needs `sheet` when the table has several."},
                "inputs": {"type": "boolean", "description": "Look in what was entered, such as formulas, instead of what is shown. Default: false."},
            }),
        ),
        tool(
            "create_table",
            "Make a new table, optionally with cells from A1.",
            false,
            &["title"],
            json!({
                "title": {"type": "string"},
                "rows": rows,
                "header": {"type": "boolean", "description": "Keep the first row in view and out of sorting. Default: false."},
            }),
        ),
        tool(
            "write_cells",
            "Write a block of cells. Returns the results of the formulas written and any errors \
             now in the table.",
            false,
            &["table", "start", "rows"],
            json!({
                "table": table,
                "sheet": sheet,
                "start": {"type": "string", "description": "The block's top left cell, such as B2."},
                "rows": rows,
            }),
        ),
        tool(
            "append_rows",
            "Add rows below the last filled one of a list. They look like the row above them. \
             Returns where they went, the results of their formulas and any errors now in the \
             table. Refused when the list ends in a total.",
            false,
            &["table", "rows"],
            json!({
                "table": table,
                "sheet": sheet,
                "rows": rows,
                "column": {"type": "string", "description": "The list's first column, such as G. Default: A."},
            }),
        ),
        tool(
            "format_cells",
            "Change how cells look. Only the properties given change; null clears one.",
            false,
            &["table", "range"],
            json!({
                "table": table,
                "sheet": sheet,
                "range": {"type": "string", "description": "Such as A1:D1, or B:B for a column's cells in use. Separate several with commas, such as A2:D2,A4:D4,A6:D6, to format them all in one step."},
                "bold": {"type": "boolean"},
                "italic": {"type": "boolean"},
                "align": {"enum": ["Left", "Center", "Right", null]},
                "color": tint("Text", ""),
                "fill": tint(
                    "Background",
                    " Each also comes Pale, Medium or Deep, such as \"Deep Blue\"; the plain name \
                     is the Light shade.",
                ),
                "format": {"enum": Format::all().map(Format::id).collect::<Vec<_>>(), "description": "Currency is dollars. Checkbox shows TRUE and FALSE as a box, and puts FALSE in empty cells."},
                "decimals": {"type": ["integer", "null"], "minimum": 0, "maximum": 10},
            }),
        ),
        tool(
            "insert_rows_or_columns",
            "Insert empty rows or columns. Formulas follow the cells they name.",
            false,
            &["table", "at"],
            json!({
                "table": table,
                "sheet": sheet,
                "at": {"type": "string", "description": "A row number such as \"3\" or a column letter such as \"C\". The new ones go before it."},
                "count": {"type": "integer", "minimum": 1, "description": "Default: 1."},
            }),
        ),
        tool(
            "delete_rows_or_columns",
            "Delete whole rows or columns with everything in them. Formulas follow the cells they \
             name.",
            false,
            &["table", "at"],
            json!({
                "table": table,
                "sheet": sheet,
                "at": {"type": "string", "description": "The first one to delete: a row number such as \"3\" or a column letter such as \"C\"."},
                "count": {"type": "integer", "minimum": 1, "description": "Default: 1."},
            }),
        ),
        tool(
            "sort_rows",
            "Sort rows by one column.",
            false,
            &["table", "column"],
            json!({
                "table": table,
                "sheet": sheet,
                "column": {"type": "string", "description": "Such as C."},
                "descending": {"type": "boolean", "description": "Default: false."},
                "range": {"type": "string", "description": "The cells to reorder, such as A2:D20. Default: the rows filled in from the top of the column, without the header or a total beneath them."},
            }),
        ),
        tool(
            "update_table",
            "Rename a table, keep its first row in view, or set column widths.",
            false,
            &["table"],
            json!({
                "table": table,
                "sheet": sheet,
                "title": {"type": "string"},
                "header": {"type": "boolean", "description": "Keep the first row in view and out of sorting."},
                "widths": {
                    "type": "object",
                    "additionalProperties": {"type": "number", "minimum": 32, "maximum": 800},
                    "description": "Points by column, such as {\"A\": 180}. New columns are 104.",
                },
            }),
        ),
        tool(
            "open_table",
            "Show a table in the window.",
            false,
            &["table"],
            json!({"table": table}),
        ),
        tool(
            "list_sheets",
            "List a table's sheets in the order of their tabs, and which one is on screen.",
            true,
            &["table"],
            json!({"table": table}),
        ),
        tool(
            "create_sheet",
            "Add a sheet to a table after its others, optionally with cells from A1.",
            false,
            &["table", "name"],
            json!({
                "table": table,
                "name": sheet_name,
                "rows": rows,
                "header": {"type": "boolean", "description": "Keep the first row in view and out of sorting. Default: false."},
            }),
        ),
        tool(
            "open_sheet",
            "Show a sheet in the window, opening its table.",
            false,
            &["table", "sheet"],
            json!({"table": table, "sheet": sheet_id}),
        ),
        tool(
            "rename_sheet",
            "Rename a sheet, in formulas too. Its id stays the same.",
            false,
            &["table", "sheet", "name"],
            json!({"table": table, "sheet": sheet_id, "name": sheet_name}),
        ),
        tool(
            "duplicate_sheet",
            "Copy a sheet to just after it.",
            false,
            &["table", "sheet"],
            json!({
                "table": table,
                "sheet": sheet_id,
                "name": {"type": "string", "description": "A name no other sheet of the table has. Default: the sheet's own with \"copy\" after it."},
            }),
        ),
        tool(
            "move_sheet",
            "Move a sheet's tab to another place among the table's others.",
            false,
            &["table", "sheet", "position"],
            json!({
                "table": table,
                "sheet": sheet_id,
                "position": {"type": "integer", "minimum": 1, "description": "1 for the first tab."},
            }),
        ),
    ]
}

type Rows = Vec<Vec<Json>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    table: String,
    sheet: Option<String>,
    range: Option<String>,
    #[serde(default)]
    styles: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    table: String,
    sheet: Option<String>,
    text: String,
    range: Option<String>,
    #[serde(default)]
    inputs: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Append {
    table: String,
    sheet: Option<String>,
    rows: Rows,
    column: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    title: String,
    #[serde(default)]
    rows: Rows,
    #[serde(default)]
    header: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    table: String,
    sheet: Option<String>,
    start: String,
    rows: Rows,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restyle {
    table: String,
    sheet: Option<String>,
    range: String,
    bold: Option<bool>,
    italic: Option<bool>,
    #[serde(default, deserialize_with = "given")]
    align: Option<Option<HAlign>>,
    #[serde(default, deserialize_with = "given")]
    color: Option<Option<Tint>>,
    #[serde(default, deserialize_with = "given")]
    fill: Option<Option<Tint>>,
    format: Option<Format>,
    #[serde(default, deserialize_with = "given")]
    decimals: Option<Option<u8>>,
}

/// Tells a property set to null from one left out.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lines {
    table: String,
    sheet: Option<String>,
    at: String,
    count: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sort {
    table: String,
    sheet: Option<String>,
    column: String,
    #[serde(default)]
    descending: bool,
    range: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    table: String,
    sheet: Option<String>,
    title: Option<String>,
    header: Option<bool>,
    #[serde(default)]
    widths: BTreeMap<String, f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    table: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewSheet {
    table: String,
    name: String,
    #[serde(default)]
    rows: Rows,
    #[serde(default)]
    header: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OneSheet {
    table: String,
    sheet: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameSheet {
    table: String,
    sheet: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopySheet {
    table: String,
    sheet: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveSheet {
    table: String,
    sheet: String,
    position: usize,
}

/// Runs one tool. What it changes can be reviewed.
pub fn call(app: &mut App, tool: &str, args: Json, tx: &mut Tx) -> Reply {
    app.by_agent = true;
    let reply = run(app, tool, args, tx);
    app.by_agent = false;
    reply
}

fn run(app: &mut App, tool: &str, args: Json, tx: &mut Tx) -> Reply {
    match tool {
        "list_tables" => Ok(list(app)),
        "read_table" => read(app, from(args)?),
        "find_cells" => find_cells(app, from(args)?),
        "create_table" => create(app, from(args)?, tx),
        "write_cells" => write(app, from(args)?, tx),
        "append_rows" => append(app, from(args)?, tx),
        "format_cells" => format(app, from(args)?, tx),
        "insert_rows_or_columns" => lines(app, from(args)?, false, tx),
        "delete_rows_or_columns" => lines(app, from(args)?, true, tx),
        "sort_rows" => sort(app, from(args)?, tx),
        "update_table" => update(app, from(args)?, tx),
        "open_table" => open(app, from(args)?, tx),
        "list_sheets" => list_sheets(app, from(args)?),
        "create_sheet" => create_sheet(app, from(args)?, tx),
        "open_sheet" => open_sheet(app, from(args)?, tx),
        "rename_sheet" => rename_sheet(app, from(args)?, tx),
        "duplicate_sheet" => duplicate_sheet(app, from(args)?, tx),
        "move_sheet" => move_sheet(app, from(args)?, tx),
        _ => Err(format!("There is no tool named {tool}.")),
    }
}

fn from<T: DeserializeOwned>(args: Json) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| e.to_string())
}

/// The index of a table. Names repeat, so only an id will do.
fn find(app: &App, id: &str) -> Result<usize, String> {
    app.docs
        .iter()
        .position(|d| d.id == id)
        .ok_or_else(|| format!("There is no table with the id {id:?}. Call list_tables for ids."))
}

/// A sheet by its id, among those of the table at `i`.
fn find_sheet(app: &App, i: usize, id: &str) -> Result<usize, String> {
    let doc = &app.docs[i];
    (doc.sheets.iter())
        .position(|s| s.id.to_string() == id)
        .ok_or_else(|| {
            format!(
                "This table has no sheet with the id {id:?}. {}",
                its_sheets(doc)
            )
        })
}

fn its_sheets(doc: &Doc) -> String {
    let sheets = doc.sheets.iter().map(|s| format!("{} {:?}", s.id, s.name));
    format!("Its sheets are {}.", sheets.collect::<Vec<_>>().join(", "))
}

/// The table and sheet a change is for. With several sheets it has to say which, since a guess
/// could write over the wrong one.
fn target(app: &App, table: &str, sheet: Option<&str>) -> Result<(usize, usize), String> {
    let i = find(app, table)?;
    let doc = &app.docs[i];
    match sheet {
        Some(id) => Ok((i, find_sheet(app, i, id)?)),
        None if doc.sheets.len() == 1 => Ok((i, 0)),
        None => Err(format!(
            "This table has several sheets, so say which with `sheet`. {}",
            its_sheets(doc)
        )),
    }
}

/// Refuses to move cells around under a half-typed entry, which would land in the wrong place.
fn not_typing(app: &App, i: usize, k: usize) -> Result<(), String> {
    let id = app.docs[i].sheets[k].id;
    if i == app.open && app.editing.as_ref().is_some_and(|e| e.sheet == id) {
        return Err("The person is typing in a cell of this sheet. Try again shortly.".into());
    }
    Ok(())
}

/// Refuses what would end or upset an entry being typed anywhere.
fn not_typing_at_all(app: &App) -> Result<(), String> {
    if app.editing.is_some() {
        return Err("The person is typing in a cell. Try again shortly.".into());
    }
    Ok(())
}

/// A range such as `A1:D20` on the sheet named `on`. It may name that sheet, but no other.
fn rect(range: &str, on: &str) -> Result<Rect, String> {
    let input = format!("={}", range.trim());
    match &parse::references(&input)[..] {
        [(r, span)] if *span == (1..input.len()) && !r.is_within(on) => Err(format!(
            "{range:?} is on another sheet than {on:?}, which this call is for. Pass that \
             sheet’s id as `sheet`."
        )),
        [(r, span)] if *span == (1..input.len()) => Ok(r.rect()),
        _ => Err(format!(
            "{range:?} isn’t a range. Write one like B2 or A1:D20."
        )),
    }
}

fn cell(name: &str, on: &str) -> Result<Pos, String> {
    let r = rect(name, on)?;
    if r.is_single() {
        Ok(r.min)
    } else {
        Err(format!("{name:?} isn’t a single cell."))
    }
}

fn column(name: &str) -> Result<u32, String> {
    col_index(name.trim()).ok_or_else(|| format!("{name:?} isn’t a column. Write one like C."))
}

/// The cells from A1 to the last one in use.
fn used(sheet: &Sheet) -> Option<Rect> {
    let (cols, rows) = sheet.used();
    (cols > 0).then(|| Rect::new(Pos::new(0, 0), Pos::new(cols - 1, rows - 1)))
}

/// Runs `f` with a sheet and the current results of its whole table.
fn with_results<T>(app: &App, i: usize, k: usize, f: impl FnOnce(&Sheet, &Calc) -> T) -> T {
    let sheet = &app.docs[i].sheets[k].grid;
    if i == app.open && app.viewing.is_none() {
        return f(sheet, &app.book);
    }
    let mut calc = Calc::default();
    calc.run(&app.docs[i].book(), now_serial());
    f(sheet, &calc)
}

/// Which sheet a reply is about.
fn named(doc: &Doc, k: usize) -> Json {
    let s = &doc.sheets[k];
    json!({"id": s.id.to_string(), "name": s.name})
}

fn list(app: &App) -> Json {
    let tables = app.docs.iter().enumerate().map(|(i, d)| {
        json!({
            "id": d.id,
            "title": d.title,
            "used": used(&d.sheets[0].grid).map(|r| r.to_string()),
            "on_screen": i == app.open,
            "sheets": sheets(app, i),
        })
    });
    json!({"tables": tables.collect::<Vec<_>>()})
}

fn sheets(app: &App, i: usize) -> Json {
    let doc = &app.docs[i];
    let sheets = doc.sheets.iter().enumerate().map(|(k, s)| {
        json!({
            "id": s.id.to_string(),
            "name": s.name,
            "used": used(&s.grid).map(|r| r.to_string()),
            "on_screen": i == app.open && k == doc.active(),
        })
    });
    sheets.collect()
}

fn list_sheets(app: &App, a: Table) -> Reply {
    let i = find(app, &a.table)?;
    let doc = &app.docs[i];
    Ok(json!({"id": doc.id, "title": doc.title, "sheets": sheets(app, i)}))
}

fn read(app: &App, a: Read) -> Reply {
    let i = find(app, &a.table)?;
    let k = (a.sheet.as_deref()).map_or(Ok(0), |id| find_sheet(app, i, id))?;
    let on = &app.docs[i].sheets[k].name;
    let asked = (a.range.as_deref()).map(|r| rect(r, on)).transpose()?;
    Ok(with_results(app, i, k, |sheet, calc| {
        let calc = calc.on(k);
        let doc = &app.docs[i];
        let mut out = json!({
            "id": doc.id,
            "title": doc.title,
            "sheet": named(doc, k),
            "header": sheet.header,
            "used": used(sheet).map(|r| r.to_string()),
        });
        let wanted = used(sheet).and_then(|u| {
            let r = asked.unwrap_or(u);
            (r.min.col <= u.max.col && r.min.row <= u.max.row).then(|| {
                let max = Pos::new(r.max.col.min(u.max.col), r.max.row.min(u.max.row));
                Rect::new(r.min, max)
            })
        });
        let Some(mut r) = wanted else {
            out["rows"] = json!([]);
            return out;
        };
        let last = r.max.row;
        r.max.row = last.min(r.min.row + (READ_LIMIT / r.cols()).max(1) - 1);
        let (mut inputs, mut styles) = (Map::new(), Map::new());
        let rows: Vec<Vec<String>> = (r.min.row..=r.max.row)
            .map(|row| {
                (r.min.col..=r.max.col)
                    .map(|col| {
                        let p = Pos::new(col, row);
                        let shown = calc.display(sheet, p);
                        if sheet.input(p) != shown {
                            inputs.insert(p.to_string(), json!(sheet.input(p)));
                        }
                        if a.styles && sheet.style(p) != Style::default() {
                            styles.insert(p.to_string(), json!(sheet.style(p)));
                        }
                        shown
                    })
                    .collect()
            })
            .collect();
        out["range"] = json!(r.to_string());
        out["rows"] = json!(rows);
        out["inputs"] = Json::Object(inputs);
        let merged: Vec<String> = (sheet.merges().iter())
            .filter(|m| m.range.meets(&r))
            .map(|m| m.range.to_string())
            .collect();
        if !merged.is_empty() {
            out["merged"] = json!(merged);
        }
        if a.styles {
            out["styles"] = Json::Object(styles);
        }
        if r.max.row < last {
            let rest = Rect::new(
                Pos::new(r.min.col, r.max.row + 1),
                Pos::new(r.max.col, last),
            );
            out["more"] = json!(format!("Read {rest} for the rest."));
        }
        out
    }))
}

fn find_cells(app: &App, a: Find) -> Reply {
    if a.text.is_empty() {
        return Err("text is empty. Say what to look for.".into());
    }
    let (i, ks) = match (&a.sheet, &a.range) {
        (None, None) => {
            let i = find(app, &a.table)?;
            (i, 0..app.docs[i].sheets.len())
        }
        _ => {
            let (i, k) = target(app, &a.table, a.sheet.as_deref())?;
            (i, k..k + 1)
        }
    };
    let doc = &app.docs[i];
    let within = (a.range.as_deref())
        .map(|r| rect(r, &doc.sheets[ks.start].name))
        .transpose()?;
    Ok(with_results(app, i, ks.start, |_, book| {
        let mut found = Vec::new();
        let (mut count, mut room) = (0, READ_LIMIT);
        let mut next = None;
        for k in ks {
            let (sheet, calc) = (&doc.sheets[k].grid, book.on(k));
            let mut rows: BTreeMap<u32, Vec<String>> = BTreeMap::new();
            for (p, cell) in sheet.cells() {
                if cell.input.is_empty() || within.is_some_and(|r| !r.contains(*p)) {
                    continue;
                }
                let is_hit = if a.inputs {
                    !matches(&cell.input, &a.text).is_empty()
                } else {
                    !matches(&calc.display(sheet, *p), &a.text).is_empty()
                };
                if is_hit {
                    rows.entry(p.row).or_default().push(p.to_string());
                }
            }
            count += rows.len();
            let cols = sheet.used().0;
            for (row, cells) in rows {
                // The first always fits, and nothing after one that doesn't is returned.
                let fits = found.is_empty() || (found.len() < FOUND_LIMIT && cols <= room);
                if next.is_some() || !fits {
                    next.get_or_insert((k, row));
                    continue;
                }
                room = room.saturating_sub(cols);
                let values = (0..cols).map(|c| calc.display(sheet, Pos::new(c, row)));
                found.push(json!({
                    "sheet": named(doc, k),
                    "row": row + 1,
                    "cells": cells,
                    "values": values.collect::<Vec<_>>(),
                }));
            }
        }
        let mut out = json!({"id": doc.id, "title": doc.title, "count": count, "rows": found});
        if let Some((k, row)) = next {
            out["more"] = json!(format!(
                "{} more rows have it, from row {} of {:?} on. Make the text longer, or look on \
                 with `sheet` and `range`.",
                count - found.len(),
                row + 1,
                doc.sheets[k].name
            ));
        }
        out
    }))
}

/// The cells `rows` covers from `start`, or `None` when there are none.
fn block(start: Pos, rows: &Rows) -> Result<Option<Rect>, String> {
    let (w, h) = (rows.iter().map(Vec::len).max().unwrap_or(0), rows.len());
    if w == 0 {
        return Ok(None);
    }
    if start.col as usize + w > MAX_COLS as usize || start.row as usize + h > MAX_ROWS as usize {
        return Err(format!(
            "That runs past the last cell a table can have, {}.",
            Pos::new(MAX_COLS - 1, MAX_ROWS - 1)
        ));
    }
    let max = Pos::new(start.col + w as u32 - 1, start.row + h as u32 - 1);
    Ok(Some(Rect::new(start, max)))
}

/// Types `rows` into a sheet of a table whose sheets have the names `names`.
fn enter(sheet: &mut Sheet, start: Pos, rows: &Rows, names: &[&str]) {
    for (r, row) in rows.iter().enumerate() {
        for (c, value) in row.iter().enumerate() {
            let input = match value {
                Json::Null => continue,
                Json::String(s) => tidy(s, names),
                Json::Bool(b) => b.to_string().to_uppercase(),
                other => other.to_string(),
            };
            sheet.enter(Pos::new(start.col + c as u32, start.row + r as u32), &input);
        }
    }
}

/// The cells of a sheet that show an error, each with what it means.
fn errors(results: &Results) -> impl Iterator<Item = (Pos, String)> {
    (results.values().iter()).filter_map(|(p, c)| match c.value {
        Value::Err(e) => Some((*p, format!("{} {}", e.text(), e.explain()))),
        _ => None,
    })
}

/// What an agent needs to check an edit: the formulas it wrote, and every error in the table.
/// Edited tables move in the list, so this looks them up again.
fn report(app: &App, id: &str, sheet: SheetId, wrote: Option<Rect>) -> Reply {
    let i = find(app, id)?;
    let k = find_sheet(app, i, &sheet.to_string())?;
    Ok(with_results(app, i, k, |sheet, book| {
        let (doc, calc) = (&app.docs[i], book.on(k));
        let mut out = json!({"id": id, "title": doc.title, "sheet": named(doc, k)});
        if let Some(r) = wrote {
            let results: Map<String, Json> = sheet
                .filled(r)
                .into_iter()
                .filter(|p| sheet.cell(*p).is_some_and(|c| c.is_formula()))
                .take(REPORT_LIMIT)
                .map(|p| (p.to_string(), json!(calc.display(sheet, p))))
                .collect();
            out["range"] = json!(r.to_string());
            out["results"] = Json::Object(results);
        }
        let here: Map<String, Json> = errors(calc)
            .map(|(p, e)| (p.to_string(), json!(e)))
            .take(REPORT_LIMIT)
            .collect();
        if !here.is_empty() {
            out["errors"] = Json::Object(here);
        }
        let elsewhere: Map<String, Json> = (doc.sheets.iter().enumerate())
            .filter(|(other, _)| *other != k)
            .flat_map(|(other, s)| {
                errors(book.on(other)).map(|(p, e)| (format!("{}!{p}", quoted(&s.name)), json!(e)))
            })
            .take(REPORT_LIMIT)
            .collect();
        if !elsewhere.is_empty() {
            out["errors_on_other_sheets"] = Json::Object(elsewhere);
        }
        out
    }))
}

fn create(app: &mut App, a: Create, tx: &mut Tx) -> Reply {
    let start = Pos::new(0, 0);
    let wrote = block(start, &a.rows)?;
    let mut sheet = Sheet::default();
    sheet.header = a.header;
    enter(&mut sheet, start, &a.rows, &[store::FIRST_NAME]);
    app.add_doc(a.title.trim(), vec![NamedSheet::first(sheet)]);
    app.docs[0].is_agents = true;
    app.touched_at(0, tx);
    let id = app.docs[0].id.clone();
    report(app, &id, store::FIRST, wrote)
}

fn write(app: &mut App, a: Write, tx: &mut Tx) -> Reply {
    let (i, k) = target(app, &a.table, a.sheet.as_deref())?;
    let start = cell(&a.start, &app.docs[i].sheets[k].name)?;
    let wrote = block(start, &a.rows)?;
    let (id, on) = ids(app, i, k);
    app.edit_at(i, on, tx, |doc| {
        let mut grid = std::mem::take(&mut doc.sheets[k].grid);
        enter(&mut grid, start, &a.rows, &doc.names());
        doc.sheets[k].grid = grid;
    });
    report(app, &id, on, wrote)
}

/// Adds rows to the end of a list, as if typed into cells that look like the ones above.
fn append(app: &mut App, a: Append, tx: &mut Tx) -> Reply {
    let (i, k) = target(app, &a.table, a.sheet.as_deref())?;
    not_typing(app, i, k)?;
    let first = a.column.as_deref().map_or(Ok(0), column)?;
    let sheet = &app.docs[i].sheets[k].grid;
    let wide = block(Pos::new(first, 0), &a.rows)?.ok_or("There are no rows to add.")?;
    let cols = wide.min.col..=wide.max.col;
    // Another list beside this one may be longer.
    let last = (cols.clone())
        .filter_map(|c| {
            (sheet.cells().range(Pos::new(c, 0)..Pos::new(c + 1, 0)))
                .rfind(|(_, cell)| !cell.input.trim().is_empty())
                .map(|(p, _)| p.row)
        })
        .max();
    if let Some(total) = last.and_then(|row| {
        (cols.clone())
            .map(|c| Pos::new(c, row))
            .find(|p| sheet.closes(*p))
    }) {
        return Err(format!(
            "The list ends in a total: {total} is {}. Make room above it with \
             insert_rows_or_columns, fill it with write_cells, and check that the total reads the \
             new rows.",
            sheet.input(total)
        ));
    }
    let start = Pos::new(first, last.map_or(0, |row| row + 1));
    let wrote = block(start, &a.rows)?.ok_or("There are no rows to add.")?;
    // The first row is likely headings, which look like no other row.
    let looks: Vec<Style> = match last.filter(|row| *row > 0) {
        Some(row) => cols.map(|c| sheet.style(Pos::new(c, row))).collect(),
        None => vec![Style::default(); wide.cols() as usize],
    };
    let (id, on) = ids(app, i, k);
    app.edit_at(i, on, tx, |doc| {
        let mut grid = std::mem::take(&mut doc.sheets[k].grid);
        // Only as many as were sent: the block is as wide as the longest row.
        for (row, sent) in (start.row..).zip(&a.rows) {
            for (col, style) in (first..).zip(looks.iter().take(sent.len())) {
                if *style != Style::default() {
                    let cell = Cell {
                        input: "".into(),
                        style: *style,
                    };
                    grid.put(Pos::new(col, row), cell);
                }
            }
        }
        enter(&mut grid, start, &a.rows, &doc.names());
        doc.sheets[k].grid = grid;
    });
    report(app, &id, on, Some(wrote))
}

fn format(app: &mut App, a: Restyle, tx: &mut Tx) -> Reply {
    let (i, k) = target(app, &a.table, a.sheet.as_deref())?;
    let NamedSheet {
        grid: sheet, name, ..
    } = &app.docs[i].sheets[k];
    let rects = a
        .range
        .split(',')
        .map(|range| Ok(sheet.trim(rect(range.trim(), name)?)))
        .collect::<Result<Vec<_>, String>>()?;
    let u = used(sheet);
    let new: u64 = rects
        .iter()
        .filter(|r| !u.is_some_and(|u| u.contains(r.max)))
        .map(|r| u64::from(r.cols()) * u64::from(r.rows()))
        .sum();
    if new > FORMAT_LIMIT {
        return Err(format!(
            "{} is too many cells to format at once.",
            a.range.trim()
        ));
    }
    let tailwind = |t: Option<Option<Tint>>| matches!(t, Some(Some(Tint::Tailwind { .. })));
    if tailwind(a.color) || tailwind(a.fill) {
        return Err(
            "Tailwind colors are only kept on cells that already had them. Use one like \
                    Green or Deep Blue."
                .into(),
        );
    }
    if a.decimals.flatten().is_some_and(|d| d > 10) {
        return Err("decimals goes up to 10.".into());
    }
    let (id, on) = ids(app, i, k);
    app.change_at(i, k, tx, |s| {
        for &r in &rects {
            s.restyle(r, |st| {
                st.bold = a.bold.unwrap_or(st.bold);
                st.italic = a.italic.unwrap_or(st.italic);
                st.align = a.align.unwrap_or(st.align);
                st.color = a.color.unwrap_or(st.color);
                st.fill = a.fill.unwrap_or(st.fill);
                if let Some(format) = a.format {
                    st.format = format;
                    st.decimals = None;
                }
                st.decimals = a.decimals.unwrap_or(st.decimals);
            })
        }
    });
    report(app, &id, on, None)
}

fn lines(app: &mut App, a: Lines, delete: bool, tx: &mut Tx) -> Reply {
    let (i, k) = target(app, &a.table, a.sheet.as_deref())?;
    // A formula being typed may name these cells from any sheet.
    if i == app.open {
        not_typing_at_all(app)?;
    }
    let row = a.at.trim().parse::<u32>().ok();
    let (cols, at) = match row {
        Some(n) if (1..=MAX_ROWS).contains(&n) => (false, n - 1),
        Some(n) => return Err(format!("There is no row {n}.")),
        None => (true, column(&a.at)?),
    };
    let max = if cols { MAX_COLS } else { MAX_ROWS };
    let count = a.count.unwrap_or(1).min(max);
    let in_use = app.docs[i].sheets[k].grid.used();
    let in_use = if cols { in_use.0 } else { in_use.1 };
    if !delete && in_use + count > max {
        return Err("That would push cells off the end of the table.".into());
    }
    let count = i64::from(count) * if delete { -1 } else { 1 };
    let (id, on) = ids(app, i, k);
    app.splice_at(i, k, Splice { cols, at, count }, tx);
    report(app, &id, on, None)
}

fn sort(app: &mut App, a: Sort, tx: &mut Tx) -> Reply {
    let (i, k) = target(app, &a.table, a.sheet.as_deref())?;
    not_typing(app, i, k)?;
    let col = column(&a.column)?;
    let sheet = &app.docs[i].sheets[k].grid;
    let region = match &a.range {
        Some(range) => {
            let r = rect(range, &app.docs[i].sheets[k].name)?;
            let (cols, rows) = sheet.used();
            if !(r.min.col..=r.max.col).contains(&col) {
                return Err(format!("{r} doesn’t include column {}.", col_name(col)));
            }
            let max = Pos::new(
                r.max.col.min(cols.max(1) - 1),
                r.max.row.min(rows.max(1) - 1),
            );
            (r.min.col <= max.col && r.min.row < max.row).then(|| Rect::new(r.min, max))
        }
        None => sheet.sort_region(Pos::new(col, u32::from(sheet.header))),
    };
    let region = region.ok_or("There aren’t two filled rows there to sort.")?;
    if let Some(m) = sheet.merges().iter().find(|m| m.range.meets(&region)) {
        return Err(format!(
            "{} is merged, so {region} can’t be sorted. Give a range without it.",
            m.range
        ));
    }
    let values = with_results(app, i, k, |_, calc| calc.on(k).values().clone());
    let (id, on) = ids(app, i, k);
    app.edit_at(i, on, tx, |doc| {
        doc.sort(k, region, col, a.descending, &values);
    });
    let mut out = report(app, &id, on, None)?;
    out["sorted"] = json!(region.to_string());
    Ok(out)
}

fn update(app: &mut App, a: Update, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let widths = a
        .widths
        .iter()
        .map(|(name, w)| Ok((column(name)?, *w)))
        .collect::<Result<Vec<_>, String>>()?;
    // The name is the whole table's. The rest is one sheet's.
    let k = if a.sheet.is_some() || a.header.is_some() || !widths.is_empty() {
        target(app, &a.table, a.sheet.as_deref())?.1
    } else {
        app.docs[i].active()
    };
    if a.title.is_some() && i == app.open && app.is_renaming() {
        return Err("The person is renaming this table. Try again shortly.".into());
    }
    let (id, on) = ids(app, i, k);
    app.edit_at(i, on, tx, |doc| {
        if let Some(title) = &a.title {
            doc.title = title.trim().into();
        }
        let s = &mut doc.sheets[k].grid;
        s.header = a.header.unwrap_or(s.header);
        for (col, w) in widths {
            s.set_width(col, w);
        }
    });
    report(app, &id, on, None)
}

/// The ids of a table and one of its sheets, which stay theirs as an edit moves them.
fn ids(app: &App, i: usize, k: usize) -> (String, SheetId) {
    (app.docs[i].id.clone(), app.docs[i].sheets[k].id)
}

fn open(app: &mut App, a: Table, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    not_typing_at_all(app)?;
    let id = app.docs[i].id.clone();
    app.select_doc(&id, tx);
    Ok(json!({"id": id, "sheet": named(app.doc(), app.doc().active())}))
}

/// Adds what the person should hear when a table first gets a form older versions can't open.
fn with_note(app: &App, was_plain: bool, mut out: Json) -> Json {
    if was_plain && app.link.dir.is_some() {
        out["note"] = json!(
            "This table is kept in a folder. Other computers that use the folder need a version of \
             Tables with sheets to open it. Tell the person."
        );
    }
    out
}

fn create_sheet(app: &mut App, a: NewSheet, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let name = app.docs[i].check_name(&a.name, None)?;
    let start = Pos::new(0, 0);
    let wrote = block(start, &a.rows)?;
    let mut grid = Sheet::default();
    grid.header = a.header;
    let mut names = app.docs[i].names();
    names.push(&name);
    enter(&mut grid, start, &a.rows, &names);
    let (id, was_plain) = (app.docs[i].id.clone(), app.docs[i].is_plain());
    let on = app.add_sheet_at(i, name, grid, None, tx)?;
    Ok(with_note(app, was_plain, report(app, &id, on, wrote)?))
}

fn open_sheet(app: &mut App, a: OneSheet, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let k = find_sheet(app, i, &a.sheet)?;
    not_typing_at_all(app)?;
    let (id, on) = ids(app, i, k);
    app.select_doc(&id, tx);
    app.show_sheet(on, tx);
    Ok(json!({"id": id, "sheet": named(app.doc(), app.doc().active())}))
}

fn rename_sheet(app: &mut App, a: RenameSheet, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let k = find_sheet(app, i, &a.sheet)?;
    let (id, on) = ids(app, i, k);
    if i == app.open && app.naming.is_some() {
        return Err("The person is renaming a sheet of this table. Try again shortly.".into());
    }
    // A formula being typed may have its old name.
    if i == app.open {
        not_typing_at_all(app)?;
    }
    let name = app.docs[i].check_name(&a.name, Some(on))?;
    let was_plain = app.docs[i].is_plain();
    app.edit_at(i, on, tx, |doc| doc.rename_sheet(k, name));
    Ok(with_note(app, was_plain, report(app, &id, on, None)?))
}

fn duplicate_sheet(app: &mut App, a: CopySheet, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let k = find_sheet(app, i, &a.sheet)?;
    let name = (a.name.as_deref())
        .map(|name| app.docs[i].check_name(name, None))
        .transpose()?;
    let (id, was_plain) = (app.docs[i].id.clone(), app.docs[i].is_plain());
    let on = app.duplicate_sheet_at(i, k, name, tx)?;
    Ok(with_note(app, was_plain, report(app, &id, on, None)?))
}

fn move_sheet(app: &mut App, a: MoveSheet, tx: &mut Tx) -> Reply {
    let i = find(app, &a.table)?;
    let k = find_sheet(app, i, &a.sheet)?;
    let len = app.docs[i].sheets.len();
    if !(1..=len).contains(&a.position) {
        return Err(format!("position goes from 1 to {len}."));
    }
    let id = app.docs[i].id.clone();
    app.move_sheet_at(i, k, a.position - 1, tx);
    list_sheets(app, Table { table: id })
}
