use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use super::super::merge::{MERGE_LIMIT, Merge};
use super::super::parse;
use super::super::refs::{MAX_COLS, MAX_ROWS, Pos, Rect};
use super::super::sheet::Frozen;
use super::super::value::{self, Money};
use super::super::{Calc, Cell, Format, HAlign, Sheet, Style, Value, date};
use super::xml::{Event, Reader};
use super::zip::Archive;
use super::{Colors, DIGIT, Notes, TOO_LARGE, formula};

/// The most a file may unpack to, in bytes. A small file can claim any size.
const ROOM: usize = 256 << 20;
/// The most cells a file may have, which is as many as a CSV file.
const CELL_LIMIT: usize = super::super::import::CELL_LIMIT;
/// The most text formulas and texts may come to once those shared between cells are written out.
const TEXT_LIMIT: usize = 200 << 20;

const UNKNOWN: &str = "Formulas Tables doesn’t have, which become their last results";

/// What an Excel file becomes.
pub struct Book {
    pub sheets: Vec<(String, Sheet)>,
    pub notes: Notes,
}

/// Reads an Excel file of at most `most` sheets. `now` is for formulas such as TODAY, whose results
/// are compared with those in the file.
pub fn read(bytes: &[u8], colors: &Colors, now: f64, most: usize) -> Result<Book, String> {
    let mut zip = Archive::open(bytes, ROOM)?;
    let main = (relations(&mut zip, "")?.into_iter())
        .find(|r| r.kind == "officeDocument")
        .map(|r| r.target)
        .ok_or("This isn’t an Excel file.")?;
    if main.ends_with(".bin") {
        return Err("This is a binary Excel file. Save it as .xlsx, then import that.".into());
    }
    if !zip.has(&main) {
        return Err("This isn’t an Excel file. A Numbers file has to be exported as one.".into());
    }
    let links = relations(&mut zip, &main)?;
    let mut notes = Notes::default();
    let count = |kind: &str| links.iter().filter(|r| r.kind == kind).count();
    notes.add("Macros, which are never run", count("vbaProject"));
    let part = |kind: &str| links.iter().find(|r| r.kind == kind).map(|r| &*r.target);
    let theme = match part("theme") {
        Some(name) => theme(&zip.read(name)?)?,
        None => Vec::new(),
    };
    let looks = match part("styles") {
        Some(name) => looks(&zip.read(name)?, &theme, colors)?,
        None => Vec::new(),
    };
    let texts = match part("sharedStrings") {
        Some(name) => texts(&zip.read(name)?)?,
        None => Vec::new(),
    };
    let text = zip.read(&main)?;
    let Listed { sheets, is_1904 } = list(&text)?;
    if sheets.len() > most {
        return Err(format!(
            "The file has {} sheets, and a table can have {most}.",
            sheets.len()
        ));
    }
    let mut job = Job {
        looks: &looks,
        texts: &texts,
        is_1904,
        notes,
        cells: 0,
        room: TEXT_LIMIT,
    };
    let mut made: Vec<Made> = Vec::new();
    for listed in sheets {
        let Some(link) = links.iter().find(|r| r.id == listed.id) else {
            continue;
        };
        if link.kind != "worksheet" {
            job.notes.add("Sheets that are only a chart or a dialog", 1);
            continue;
        }
        if listed.is_hidden {
            job.notes.add("Hidden sheets, which are shown", 1);
        }
        let (grid, results) = job.sheet(&zip.read(&link.target)?)?;
        made.push(Made {
            name: listed.name,
            grid,
            results,
        });
    }
    if made.is_empty() {
        return Err("The file has no sheets with cells.".into());
    }
    job.compare(&mut made, now);
    Ok(Book {
        sheets: made.into_iter().map(|m| (m.name, m.grid)).collect(),
        notes: job.notes,
    })
}

struct Made {
    name: String,
    grid: Sheet,
    results: Vec<Known>,
}

/// What a formula comes to in the file.
struct Known {
    at: Pos,
    value: Value,
    /// It can change on its own.
    is_restless: bool,
    /// For a formula that may work on whole ranges at once, which a table can't: the value as
    /// typed, to keep instead.
    instead: Option<Rc<str>>,
}

struct Relation {
    id: String,
    /// The end of the address that names it, which is the same in every edition of the format.
    kind: String,
    target: String,
}

/// What a part links to in the same file. The file itself is the part without a name.
fn relations(zip: &mut Archive, part: &str) -> Result<Vec<Relation>, String> {
    let (folder, name) = part.rsplit_once('/').unwrap_or(("", part));
    let list = join(folder, &format!("_rels/{name}.rels"));
    if !zip.has(&list) {
        return Ok(Vec::new());
    }
    let text = zip.read(&list)?;
    let mut xml = Reader::new(&text);
    let mut all = Vec::new();
    while let Some(event) = xml.next()? {
        if !matches!(event, Event::Start("Relationship"))
            || xml.attr("TargetMode").is_some_and(|m| m == "External")
        {
            continue;
        }
        let get = |name| xml.attr(name).unwrap_or_default();
        all.push(Relation {
            id: get("Id").into(),
            kind: get("Type").rsplit('/').next().unwrap_or_default().into(),
            target: join(folder, &get("Target")),
        });
    }
    Ok(all)
}

/// Where `path` leads from a folder of the file.
fn join(folder: &str, path: &str) -> String {
    let mut parts: Vec<&str> = match path.starts_with('/') {
        true => Vec::new(),
        false => folder.split('/').collect(),
    };
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.retain(|p| !p.is_empty());
    parts.join("/")
}

struct Listed {
    sheets: Vec<ListedSheet>,
    /// Days are counted from 1904, as Excel for Mac once did.
    is_1904: bool,
}

struct ListedSheet {
    name: String,
    id: String,
    is_hidden: bool,
}

fn list(text: &str) -> Result<Listed, String> {
    let mut xml = Reader::new(text);
    let mut found = Listed {
        sheets: Vec::new(),
        is_1904: false,
    };
    while let Some(event) = xml.next()? {
        match event {
            Event::Start("workbookPr") => found.is_1904 = xml.is_on("date1904", false),
            Event::Start("sheet") => found.sheets.push(ListedSheet {
                name: xml.attr("name").unwrap_or_default().into(),
                id: xml.attr("id").unwrap_or_default().into(),
                is_hidden: xml.attr("state").is_some_and(|s| s != "visible"),
            }),
            _ => {}
        }
    }
    Ok(found)
}

/// Texts that cells share. One can be in parts that look different.
fn texts(text: &str) -> Result<Vec<Rc<str>>, String> {
    let mut xml = Reader::new(text);
    let mut all = Vec::new();
    let (mut one, mut is_text, mut is_reading) = (String::new(), false, false);
    while let Some(event) = xml.next()? {
        match event {
            Event::Start("si") => one.clear(),
            Event::End("si") => all.push(unmarked(&one).into()),
            Event::Start("t") => is_text = true,
            Event::End("t") => is_text = false,
            // How to say a Japanese text, beside it.
            Event::Start("rPh") => is_reading = true,
            Event::End("rPh") => is_reading = false,
            Event::Text(t) if is_text && !is_reading => one.push_str(&t),
            _ => {}
        }
    }
    Ok(all)
}

/// Text without Excel's way to write what XML can't: `_x000D_` for a character by its number.
fn unmarked(text: &str) -> Cow<'_, str> {
    if !text.contains("_x") {
        return text.into();
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("_x") {
        out.push_str(before);
        let c = (after.get(..4))
            .filter(|_| after[4..].starts_with('_'))
            .and_then(|code| char::from_u32(u32::from_str_radix(code, 16).ok()?));
        match c {
            Some(c) => {
                out.push(c);
                rest = &after[5..];
            }
            None => {
                out.push_str("_x");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.into()
}

fn rgb(hex: &str) -> Option<u32> {
    // The first two of eight are how solid it is, which Excel ignores.
    u32::from_str_radix(hex.get(hex.len().checked_sub(6)?..)?, 16).ok()
}

/// A file's theme colours, in the order styles number them.
fn theme(text: &str) -> Result<Vec<u32>, String> {
    let mut xml = Reader::new(text);
    let mut all = Vec::new();
    let mut is_inside = false;
    while let Some(event) = xml.next()? {
        match event {
            Event::Start("clrScheme") => is_inside = true,
            Event::End("clrScheme") => break,
            Event::Start("srgbClr") if is_inside => {
                all.push(xml.attr("val").and_then(|v| rgb(&v)).unwrap_or(0));
            }
            Event::Start("sysClr") if is_inside => {
                all.push(xml.attr("lastClr").and_then(|v| rgb(&v)).unwrap_or(0));
            }
            _ => {}
        }
    }
    // They are listed dark before light, and numbered light before dark.
    if all.len() >= 4 {
        all.swap(0, 1);
        all.swap(2, 3);
    }
    Ok(all)
}

/// The colours that files from before 2007 number, after eight that repeat.
#[rustfmt::skip]
const INDEXED: [u32; 56] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF,
    0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080,
    0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF,
    0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF,
    0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99,
    0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696,
    0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
];

/// The colours a file numbers.
struct Palette<'a> {
    theme: &'a [u32],
    /// The file's own instead of `INDEXED`, if it has any.
    indexed: Vec<u32>,
}

/// The colours a file has instead of `INDEXED`. They come after the styles that use them.
fn indexed(text: &str) -> Result<Vec<u32>, String> {
    let mut xml = Reader::new(text);
    let mut all = Vec::new();
    while let Some(event) = xml.next()? {
        if matches!(event, Event::Start("rgbColor")) {
            all.push(xml.attr("rgb").and_then(|v| rgb(&v)).unwrap_or(0));
        }
    }
    Ok(all)
}

/// The colour an element names.
fn color(xml: &Reader, palette: &Palette) -> Option<u32> {
    let base = if let Some(v) = xml.attr("rgb") {
        rgb(&v)?
    } else if let Some(i) = xml.number::<usize>("theme") {
        *palette.theme.get(i)?
    } else {
        let i = xml.number::<usize>("indexed")?;
        match palette.indexed.get(i) {
            Some(own) => *own,
            None => *INDEXED.get(if i < 8 { i } else { i - 8 })?,
        }
    };
    let tint: f32 = xml.number("tint").unwrap_or(0.0);
    // Towards white, or towards black when below 0.
    let to = if tint < 0.0 { 0.0 } else { 255.0 };
    let part = |shift: u32| {
        let c = (base >> shift & 0xFF) as f32;
        ((c + (to - c) * tint.abs().min(1.0)).round() as u32) << shift
    };
    Some(part(16) | part(8) | part(0))
}

/// How cells look, by the number they give.
#[derive(Clone, Copy, Default)]
struct Look {
    style: Style,
    /// It shows only a time of day, which a table has no format for.
    is_time: bool,
}

fn looks(text: &str, theme: &[u32], colors: &Colors) -> Result<Vec<Look>, String> {
    let palette = Palette {
        theme,
        indexed: indexed(text)?,
    };
    let mut xml = Reader::new(text);
    let mut codes: HashMap<u32, String> = HashMap::new();
    let mut fonts: Vec<Style> = Vec::new();
    let mut fills = Vec::new();
    let mut is_filled = false;
    let mut all: Vec<Look> = Vec::new();
    // The list being read. Some of the same elements are in others that cells don't use.
    let mut within = "";
    while let Some(event) = xml.next()? {
        match event {
            Event::Start(name @ ("numFmts" | "fonts" | "fills" | "cellXfs")) => within = name,
            Event::End(name) if name == within => within = "",
            Event::Start("numFmt") if within == "numFmts" => {
                if let (Some(id), Some(code)) = (xml.number("numFmtId"), xml.attr("formatCode")) {
                    codes.insert(id, code.into());
                }
            }
            Event::Start("font") if within == "fonts" => fonts.push(Style::default()),
            Event::Start(name @ ("b" | "i" | "color")) if within == "fonts" => {
                let Some(font) = fonts.last_mut() else {
                    continue;
                };
                match name {
                    "b" => font.bold = xml.is_on("val", true),
                    "i" => font.italic = xml.is_on("val", true),
                    _ => font.color = color(&xml, &palette).and_then(|c| colors.as_text(c)),
                }
            }
            Event::Start("fill") if within == "fills" => fills.push(None),
            Event::Start("patternFill") if within == "fills" => {
                is_filled = xml.attr("patternType").is_none_or(|p| p != "none");
            }
            Event::Start("fgColor") if within == "fills" && is_filled => {
                if let Some(fill) = fills.last_mut() {
                    *fill = color(&xml, &palette).and_then(|c| colors.as_fill(c));
                }
            }
            Event::Start("xf") if within == "cellXfs" => {
                let place = |name| xml.number::<usize>(name).unwrap_or(0);
                let mut style = fonts.get(place("fontId")).copied().unwrap_or_default();
                // The first two are none and a pattern.
                style.fill = match place("fillId") {
                    0 | 1 => None,
                    i => fills.get(i).copied().flatten(),
                };
                let id = xml.number("numFmtId").unwrap_or(0);
                let shown = Shown::of(codes.get(&id).map_or_else(|| known_code(id), |c| c));
                style.format = shown.format;
                style.decimals = shown.decimals;
                all.push(Look {
                    style,
                    is_time: shown.is_time,
                });
            }
            Event::Start("alignment") if within == "cellXfs" => {
                if let Some(look) = all.last_mut() {
                    look.style.align = match xml.attr("horizontal").as_deref() {
                        Some("left") => Some(HAlign::Left),
                        Some("center" | "centerContinuous") => Some(HAlign::Center),
                        Some("right") => Some(HAlign::Right),
                        _ => None,
                    };
                }
            }
            _ => {}
        }
    }
    Ok(all)
}

/// The formats a file gives only a number for.
fn known_code(id: u32) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 | 37 | 38 | 41 => "#,##0",
        4 | 39 | 40 | 43 => "#,##0.00",
        5 | 6 | 42 => "$#,##0",
        7 | 8 | 44 => "$#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 | 48 => "0.00E+00",
        14..=17 | 27..=31 | 36 | 50..=54 | 57 | 58 => "yyyy-mm-dd",
        18..=21 | 32..=35 | 45..=47 | 55 | 56 => "h:mm",
        22 => "yyyy-mm-dd h:mm",
        49 => "@",
        _ => "General",
    }
}

struct Shown {
    format: Format,
    decimals: Option<u8>,
    is_time: bool,
}

impl Shown {
    /// What a table has for a format code such as `[$€-407]#,##0.00;[Red]-#,##0.00`.
    fn of(code: &str) -> Self {
        // The part for numbers above 0. What is written as it stands goes apart from the rest.
        let (mut signs, mut written) = (String::new(), String::new());
        let mut chars = code.chars();
        while let Some(c) = chars.next() {
            match c {
                ';' => break,
                '"' => written.extend(chars.by_ref().take_while(|c| *c != '"')),
                '\\' | '_' | '*' => {
                    let next = chars.next();
                    if c == '\\' {
                        written.extend(next);
                    }
                }
                '[' => {
                    let inside: String = chars.by_ref().take_while(|c| *c != ']').collect();
                    if let Some(symbol) = inside.strip_prefix('$') {
                        written.push_str(symbol.split('-').next().unwrap_or_default());
                    } else if inside.starts_with(['h', 'm', 's', 'H', 'M', 'S']) {
                        // Time that goes on past 24 hours.
                        signs.push_str(&inside);
                    }
                }
                c => signs.push(c),
            }
        }
        let plain = |format, decimals| Self {
            format,
            decimals,
            is_time: false,
        };
        if signs.contains('@') {
            return plain(Format::Text, None);
        }
        let lower = signs.to_ascii_lowercase();
        if lower.contains("general") || signs.is_empty() {
            return plain(Format::Auto, None);
        }
        if !lower.contains(['0', '#', '?']) {
            let is_date = lower.contains(['y', 'd']) || lower == "mmm" || lower == "mmmm";
            return Self {
                format: if is_date { Format::Date } else { Format::Auto },
                decimals: None,
                is_time: !is_date && lower.contains(['h', 's', 'm']),
            };
        }
        if signs.contains(['E', '/']) {
            return plain(Format::Auto, None);
        }
        // `hh:mm:ss.0`, and `yyyy-mm-dd hh:mm:ss.000`.
        if lower.contains(['h', 's', 'y']) {
            let is_date = lower.contains(['y', 'd']);
            return Self {
                format: if is_date { Format::Date } else { Format::Auto },
                decimals: None,
                is_time: !is_date,
            };
        }
        let decimals = signs.split_once('.').map_or(0, |(_, after)| {
            (after.chars())
                .take_while(|c| matches!(c, '0' | '#' | '?'))
                .count()
        });
        let written = format!("{written}{signs}");
        let money = Money::all().find(|m| {
            written.contains(m.symbol())
                || (written.split(|c: char| !c.is_ascii_alphabetic())).any(|w| w == m.code())
        });
        let format = if signs.contains('%') {
            Format::Percent
        } else if let Some(money) = money {
            Format::Currency(money)
        } else if signs.contains(',') {
            Format::Number
        } else {
            Format::Auto
        };
        plain(format, Some(decimals.min(10) as u8))
    }
}

struct Job<'a> {
    looks: &'a [Look],
    texts: &'a [Rc<str>],
    is_1904: bool,
    notes: Notes,
    cells: usize,
    /// How much more text there may be.
    room: usize,
}

/// A cell as it is read.
#[derive(Default)]
struct Raw {
    at: Option<Pos>,
    kind: String,
    look: Look,
    value: String,
    formula: Option<RawFormula>,
}

#[derive(Default)]
struct RawFormula {
    text: String,
    /// The number of a formula several cells share.
    shared: Option<u32>,
    /// It may work on whole ranges at once.
    is_array: bool,
    /// It fills several cells, or was made by a tool a table doesn't have.
    is_other: bool,
}

/// What is read of a sheet.
#[derive(Default)]
struct Reading {
    grid: Sheet,
    results: Vec<Known>,
    shared: HashMap<u32, (Pos, Rc<str>)>,
    cells: Vec<(Pos, Cell)>,
    widths: Vec<(u32, f32)>,
    /// Empty cells that look like something.
    blanks: Vec<(Pos, Style)>,
    merges: Vec<Merge>,
    /// Merges past where a sheet ends, or more than it can have.
    apart: usize,
    /// Cells past the last column or row a table can have.
    outside: usize,
}

impl Job<'_> {
    fn sheet(&mut self, text: &str) -> Result<(Sheet, Vec<Known>), String> {
        let mut xml = Reader::new(text);
        let mut r = Reading::default();
        let mut raw: Option<Raw> = None;
        // Which part of a cell its text is.
        let mut within = "";
        let mut is_reading = false;
        let (mut row, mut col) = (0u32, 0u32);
        let mut seen: BTreeMap<&'static str, usize> = BTreeMap::new();
        while let Some(event) = xml.next()? {
            match event {
                Event::Start("row") => {
                    row = xml.number("r").unwrap_or(row.saturating_add(1));
                    col = 0;
                    if xml.is_on("hidden", false) {
                        *seen.entry("Hidden rows, which are shown").or_default() += 1;
                    }
                }
                Event::Start("c") => {
                    // One without a place comes after the last.
                    let at = xml.attr("r").and_then(|name| place(&name));
                    let (c, r) = at.unwrap_or((col.saturating_add(1), row));
                    (col, row) = (c, r);
                    self.cells += 1;
                    if self.cells > CELL_LIMIT {
                        return Err(TOO_LARGE.into());
                    }
                    let is_in = (1..=MAX_COLS).contains(&c) && (1..=MAX_ROWS).contains(&row);
                    raw = Some(Raw {
                        at: is_in.then(|| Pos::new(c - 1, row - 1)),
                        kind: xml.attr("t").unwrap_or_default().into(),
                        look: (xml.number::<usize>("s"))
                            .and_then(|s| self.looks.get(s).copied())
                            .unwrap_or_default(),
                        ..Raw::default()
                    });
                }
                Event::End("c") => {
                    within = "";
                    if let Some(raw) = raw.take() {
                        self.keep(raw, &mut r)?;
                    }
                }
                Event::Start("f") if raw.is_some() => {
                    within = "f";
                    let kind = xml.attr("t");
                    if let Some(raw) = &mut raw {
                        raw.formula = Some(RawFormula {
                            text: String::new(),
                            shared: (kind.as_deref() == Some("shared"))
                                .then(|| xml.number("si"))
                                .flatten(),
                            is_array: kind.as_deref() == Some("array"),
                            is_other: match kind.as_deref() {
                                Some("array") => {
                                    xml.attr("ref").is_some_and(|cells| cells.contains(':'))
                                }
                                Some("dataTable") => true,
                                _ => false,
                            },
                        });
                    }
                }
                Event::Start(name @ ("v" | "t")) if raw.is_some() => within = name,
                Event::End("f" | "v" | "t") => within = "",
                Event::Start("rPh") => is_reading = true,
                Event::End("rPh") => is_reading = false,
                Event::Text(text) if !within.is_empty() && !is_reading => {
                    let Some(raw) = &mut raw else { continue };
                    match &mut raw.formula {
                        Some(f) if within == "f" => f.text.push_str(&text),
                        _ => raw.value.push_str(&text),
                    }
                }
                Event::Start("col") => widths(&xml, &mut r.widths, &mut seen),
                Event::Start("mergeCell") => merge(&xml, &mut r),
                Event::Start("pane") => freeze(&xml, &mut r.grid),
                Event::Start(name) => {
                    if let Some(what) = left_out(name) {
                        *seen.entry(what).or_default() += 1;
                    }
                }
                _ => {}
            }
        }
        // From the end, as a sheet takes time to grow, and so does it only once.
        for (p, cell) in r.cells.into_iter().rev() {
            r.grid.put(p, cell);
        }
        let found = r.merges.len();
        r.grid.set_merges(r.merges);
        self.notes.add(
            "Merged cells, which are apart now",
            r.apart + found - r.grid.merges().len(),
        );
        // Looks and widths go no further than what cells hold: whole empty rows and columns can
        // have them.
        let (cols, rows) = r.grid.used();
        for (c, width) in r.widths {
            if c < cols {
                r.grid.set_width(c, width);
            }
        }
        for (p, style) in r.blanks {
            if p.col < cols && p.row < rows {
                let input = "".into();
                r.grid.put(p, Cell { input, style });
            }
        }
        for (what, n) in seen {
            self.notes.add(what, n);
        }
        self.notes.add(
            "Cells past column ZZ or row 100,000, where a sheet ends",
            r.outside,
        );
        Ok((r.grid, r.results))
    }

    /// Puts a cell on its sheet.
    fn keep(&mut self, raw: Raw, r: &mut Reading) -> Result<(), String> {
        let is_empty = raw.value.is_empty() && raw.formula.is_none();
        let Some(p) = raw.at else {
            r.outside += usize::from(!is_empty);
            return Ok(());
        };
        let mut style = raw.look.style;
        if is_empty && raw.kind != "inlineStr" {
            if style != Style::default() {
                r.blanks.push((p, style));
            }
            return Ok(());
        }
        let (value, own) = self.value(&raw, &mut style);
        // Each cell's result is a copy of a text that many share in the file.
        if raw.kind == "s" {
            self.take_room(own.len())?;
        }
        let formula = match &raw.formula {
            Some(f) => self.formula(f, p, r)?,
            None => None,
        };
        let input: Rc<str> = match formula {
            Some((input, is_restless)) => {
                // A formula in a cell for text would only be text.
                if style.format == Format::Text {
                    style.format = Format::Auto;
                }
                if !raw.value.is_empty() {
                    // One without a range has only one of anything to work on.
                    let is_array =
                        (raw.formula.as_ref()).is_some_and(|f| f.is_array && f.text.contains(':'));
                    r.results.push(Known {
                        at: p,
                        value,
                        is_restless,
                        instead: is_array.then_some(own),
                    });
                }
                input
            }
            None => own,
        };
        if raw.look.is_time {
            self.notes
                .add("Times of day, which show as parts of a day", 1);
        }
        r.cells.push((p, Cell { input, style }));
        Ok(())
    }

    /// What a cell holds, and how a person would type that. The style changes where it would
    /// make something else of it.
    fn value(&mut self, raw: &Raw, style: &mut Style) -> (Value, Rc<str>) {
        let text = |text: Rc<str>, style: &Style| {
            let input = match value::text_input(text.to_string(), style.format) {
                same if *same == *text => text.clone(),
                other => other.into(),
            };
            (Value::Text(text), input)
        };
        match raw.kind.as_str() {
            "s" => {
                let shared = (raw.value.trim().parse::<usize>().ok())
                    .and_then(|i| self.texts.get(i).cloned())
                    .unwrap_or_else(|| "".into());
                text(shared, style)
            }
            "str" | "inlineStr" => text(unmarked(&raw.value).into(), style),
            "b" => {
                let on = matches!(raw.value.trim(), "1" | "true");
                if style.format == Format::Text {
                    style.format = Format::Auto;
                }
                (Value::Bool(on), if on { "TRUE" } else { "FALSE" }.into())
            }
            "e" => {
                let shown = raw.value.trim();
                match parse::parse(shown) {
                    Ok(parse::Expr::Err(e)) if e.text() == shown => {
                        style.format = Format::Auto;
                        (Value::Err(e), format!("={shown}").into())
                    }
                    _ => text(shown.into(), style),
                }
            }
            // A date as text.
            "d" => match date::parse(raw.value.split('T').next().unwrap_or_default()) {
                Some(n) => {
                    style.format = Format::Date;
                    (Value::Num(n), typed(n, *style))
                }
                None => text(raw.value.as_str().into(), style),
            },
            _ => {
                let Some(n) = (raw.value.trim().parse::<f64>().ok()).filter(|n| n.is_finite())
                else {
                    return text(raw.value.as_str().into(), style);
                };
                let is_date = style.format == Format::Date;
                let n = match self.is_1904 && is_date {
                    true => n + 1462.0,
                    false => n,
                };
                if style.format == Format::Text {
                    style.format = Format::Auto;
                }
                (Value::Num(n), typed(n, *style))
            }
        }
    }

    /// A formula as a table has it, and whether what it comes to can change on its own. `None`
    /// keeps what the file has it come to.
    fn formula(
        &mut self,
        f: &RawFormula,
        p: Pos,
        r: &mut Reading,
    ) -> Result<Option<(Rc<str>, bool)>, String> {
        let own = (!f.is_other && !f.text.is_empty())
            .then(|| formula::from_excel(&f.text))
            .flatten();
        let found = match (own, f.shared.and_then(|i| r.shared.get(&i))) {
            (Some((input, expr)), _) => {
                self.take_room(input.len())?;
                let input: Rc<str> = input.into();
                if let Some(i) = f.shared {
                    r.shared.insert(i, (p, input.clone()));
                }
                Some((input, formula::is_restless(&expr)))
            }
            // One of several cells with the same formula, which only the first has.
            (None, Some((from, input))) if f.text.is_empty() => {
                let by = |to: u32, from: u32| i64::from(to) - i64::from(from);
                let moved = parse::shift_input(input, by(p.col, from.col), by(p.row, from.row));
                // It can be longer than the first one, as A1 becomes ZZ100000.
                self.take_room(moved.len())?;
                (parse::parse(&moved[1..]).ok())
                    .map(|expr| (moved.into(), formula::is_restless(&expr)))
            }
            _ => None,
        };
        if found.is_none() {
            self.notes.add(UNKNOWN, 1);
        }
        Ok(found)
    }

    fn take_room(&mut self, len: usize) -> Result<(), String> {
        self.room = self.room.checked_sub(len).ok_or(TOO_LARGE)?;
        Ok(())
    }

    /// Notes formulas that come to something else here than in the file.
    fn compare(&mut self, made: &mut [Made], now: f64) {
        let work_out = |made: &[Made]| {
            let mut calc = Calc::default();
            let book: Vec<(&str, &Sheet)> = (made.iter()).map(|m| (&*m.name, &m.grid)).collect();
            calc.run(&book, now);
            calc
        };
        let mut calc = work_out(made);
        let mut kept = 0;
        for (k, m) in made.iter_mut().enumerate() {
            let results = calc.on(k);
            let grid = &mut m.grid;
            m.results.retain(|was| {
                let Some(input) = &was.instead else {
                    return true;
                };
                let is_right = was.is_restless || is_same(&results.value(was.at), &was.value);
                if !is_right {
                    let (input, style) = (input.clone(), grid.style(was.at));
                    grid.put(was.at, Cell { input, style });
                    kept += 1;
                }
                is_right
            });
        }
        if kept > 0 {
            self.notes.add(UNKNOWN, kept);
            calc = work_out(made);
        }
        // Any formula may read one that changes on its own, and then the file's is only old.
        let is_restless = made
            .iter()
            .any(|m| m.results.iter().any(|was| was.is_restless));
        let mut other = 0;
        for (k, m) in made.iter().enumerate() {
            let results = calc.on(k);
            other += (m.results.iter())
                .filter(|was| !is_same(&results.value(was.at), &was.value))
                .count();
        }
        self.notes.add(
            if is_restless {
                "Formulas that come to something else here, maybe only because of today’s date \
                 or chance"
            } else {
                "Formulas that come to something else here than in the file"
            },
            other,
        );
    }
}

fn is_same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Num(a), Value::Num(b)) => (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0),
        (Value::Empty, Value::Num(n)) => *n == 0.0,
        (Value::Empty, Value::Text(t)) => t.is_empty(),
        _ => a == b,
    }
}

/// A number as a person would type it in a cell of this style.
fn typed(n: f64, style: Style) -> Rc<str> {
    let plain = match n.abs() {
        a if a != 0.0 && !(1e-6..1e15).contains(&a) => format!("{n:E}"),
        _ => n.to_string(),
    };
    let better = match style.format {
        Format::Date if n.fract() == 0.0 => date::pattern(n, "yyyy-mm-dd"),
        Format::Percent => Some(format!("{}%", value::general(n * 100.0, 15))),
        _ => None,
    };
    let is_same = |s: &String| value::parse_literal(s).0 == Value::Num(n);
    better.filter(is_same).unwrap_or(plain).into()
}

/// The column and row of a cell's name, both from 1. They can be past a table's.
fn place(name: &str) -> Option<(u32, u32)> {
    let letters = name.bytes().take_while(u8::is_ascii_alphabetic).count();
    if !(1..=3).contains(&letters) {
        return None;
    }
    let col = (name[..letters].bytes()).fold(0, |n, b| {
        n * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1
    });
    Some((col, name[letters..].parse().ok()?))
}

fn widths(xml: &Reader, all: &mut Vec<(u32, f32)>, seen: &mut BTreeMap<&'static str, usize>) {
    // They come in order and never overlap, so that a file can't ask for more than all columns.
    let next = all.last().map_or(1, |(c, _)| c + 2);
    let from = xml.number::<u32>("min").unwrap_or(1).max(next);
    let to = xml.number::<u32>("max").unwrap_or(from).min(MAX_COLS);
    if xml.is_on("hidden", false) {
        let count = (to + 1).saturating_sub(from) as usize;
        *seen.entry("Hidden columns, which are shown").or_default() += count;
        // Their width is none.
        return;
    }
    let width = xml.number::<f32>("width").filter(|w| w.is_finite());
    if let Some(width) = width
        && xml.is_on("customWidth", false)
    {
        all.extend((from..=to).map(|c| (c - 1, width * DIGIT)));
    }
}

fn merge(xml: &Reader, r: &mut Reading) {
    let range = xml.attr("ref").and_then(|cells| {
        let (a, b) = cells.split_once(':')?;
        let corner = |name: &str| {
            let (col, row) = place(name)?;
            let is_in = (1..=MAX_COLS).contains(&col) && (1..=MAX_ROWS).contains(&row);
            is_in.then(|| Pos::new(col - 1, row - 1))
        };
        Some(Rect::new(corner(a)?, corner(b)?))
    });
    let is_free = |range: &Rect| {
        r.merges.len() < MERGE_LIMIT && !r.merges.iter().any(|m| m.range.meets(range))
    };
    match range.filter(|range| !range.is_single() && is_free(range)) {
        Some(range) => r.merges.push(Merge { range }),
        None => r.apart += 1,
    }
}

fn freeze(xml: &Reader, grid: &mut Sheet) {
    if !matches!(xml.attr("state").as_deref(), Some("frozen" | "frozenSplit")) {
        return;
    }
    let count = |name, most: u32| {
        let n = xml.number::<f64>(name).unwrap_or(0.0);
        n.clamp(0.0, f64::from(most)) as u32
    };
    let rows = count("ySplit", MAX_ROWS);
    // A kept first row has headings.
    grid.header = rows > 0;
    grid.frozen = Frozen {
        cols: count("xSplit", MAX_COLS),
        rows: if rows > 1 { rows } else { 0 },
    };
}

/// What a sheet has that a table doesn't, by the name of its element.
fn left_out(name: &str) -> Option<&'static str> {
    Some(match name {
        "cfRule" => "Rules that color cells",
        "dataValidation" => "Lists and limits of what cells may hold",
        "autoFilter" => "Filters, so all rows are shown",
        "tablePart" => "Tables within sheets, which become ordinary cells",
        "drawing" => "Sheets with charts or pictures",
        "legacyDrawing" => "Sheets with comments or buttons",
        "hyperlink" => "Links, whose text is kept",
        _ => return None,
    })
}
