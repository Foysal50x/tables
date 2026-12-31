use std::collections::HashMap;
use std::fmt::Write;

use super::super::refs::{Pos, same_name};
use super::super::value::{self, ErrorKind, round_half_up};
use super::super::{Calc, Format, HAlign, Sheet, Style, Value};
use super::xml::escaped;
use super::{Colors, DIGIT, Notes, formula, zip};

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const LINKS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const KIND: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";

/// The longest a sheet's name and a cell's text can be in Excel.
const NAME_LONGEST: usize = 31;
const TEXT_LONGEST: usize = 32_767;
/// Excel took 1900 for a leap year, so its dates are only right from March on.
const FIRST_DAY: f64 = 61.0;
const LAST_DAY: f64 = 2_958_466.0;

/// An Excel file of a table's sheets and what `calc` worked out for them, and what isn't in it.
pub fn write(sheets: &[(&str, &Sheet)], calc: &Calc, colors: &Colors) -> (Vec<u8>, Notes) {
    let mut notes = Notes::default();
    let names = names(sheets);
    let mut looks = Looks::new(colors);
    let mut parts = Vec::new();
    let (mut list, mut links, mut kinds) = (String::new(), String::new(), String::new());
    for (k, (_, sheet)) in sheets.iter().enumerate() {
        let n = k + 1;
        let text = Writer {
            sheet,
            names: &names,
            looks: &mut looks,
            notes: &mut notes,
        }
        .sheet(calc.on(k));
        parts.push((format!("xl/worksheets/sheet{n}.xml"), text));
        let name = escaped(&names[k].1);
        // Writing to a string can't fail.
        let _ = write!(
            list,
            "<sheet name=\"{name}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>"
        );
        let _ = write!(
            links,
            "<Relationship Id=\"rId{n}\" Type=\"{LINKS}/worksheet\" \
             Target=\"worksheets/sheet{n}.xml\"/>"
        );
        let _ = write!(
            kinds,
            "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" \
             ContentType=\"{KIND}.worksheet+xml\"/>"
        );
    }
    let styles = sheets.len() + 1;
    let mut add = |name: &str, text: String| parts.push((name.into(), format!("{HEAD}{text}")));
    add(
        "[Content_Types].xml",
        format!(
            "<Types xmlns=\"{PACKAGE}/content-types\">\
             <Default Extension=\"rels\" \
             ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
             <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
             <Override PartName=\"/xl/workbook.xml\" ContentType=\"{KIND}.sheet.main+xml\"/>\
             <Override PartName=\"/xl/styles.xml\" ContentType=\"{KIND}.styles+xml\"/>\
             {kinds}</Types>"
        ),
    );
    add(
        "_rels/.rels",
        format!(
            "<Relationships xmlns=\"{PACKAGE}/relationships\"><Relationship Id=\"rId1\" \
             Type=\"{LINKS}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
        ),
    );
    add(
        "xl/workbook.xml",
        format!(
            "<workbook xmlns=\"{MAIN}\" xmlns:r=\"{LINKS}\"><sheets>{list}</sheets>\
             <calcPr calcId=\"0\" fullCalcOnLoad=\"1\"/></workbook>"
        ),
    );
    add(
        "xl/_rels/workbook.xml.rels",
        format!(
            "<Relationships xmlns=\"{PACKAGE}/relationships\">{links}\
             <Relationship Id=\"rId{styles}\" Type=\"{LINKS}/styles\" Target=\"styles.xml\"/>\
             </Relationships>"
        ),
    );
    add("xl/styles.xml", looks.xml());
    (zip::write(&parts), notes)
}

/// Each sheet's name, and the one it has in Excel, which takes shorter ones without some signs.
fn names<'a>(sheets: &[(&'a str, &Sheet)]) -> Vec<(&'a str, String)> {
    let mut all: Vec<(&str, String)> = Vec::new();
    for (k, (name, _)) in sheets.iter().enumerate() {
        let clean: String = (name.chars())
            .map(|c| if r"[]:*?/\".contains(c) { '-' } else { c })
            .collect();
        let clean = clean.trim_matches('\'');
        let clean = match clean {
            "" => "Sheet",
            // Excel keeps this one for itself.
            _ if clean.eq_ignore_ascii_case("history") => "History-",
            _ => clean,
        };
        let is_free = |n: &str| {
            !(all.iter()).any(|(_, to)| same_name(to, n))
                && !(sheets[k + 1..].iter()).any(|(own, _)| same_name(own, n))
        };
        let short = |end: String| {
            let room = NAME_LONGEST - end.len();
            let mut used = 0;
            let start: String = (clean.chars())
                .take_while(|c| {
                    used += c.len_utf16();
                    used <= room
                })
                .collect();
            format!("{}{end}", start.trim_end_matches(['\'', ' ']))
        };
        let found = std::iter::once(String::new())
            .chain((2..).map(|n| format!(" {n}")))
            .map(short)
            .find(|n| is_free(n))
            .expect("numbers don't run out");
        all.push((name, found));
    }
    all
}

struct Writer<'a, 'c> {
    sheet: &'a Sheet,
    names: &'a [(&'a str, String)],
    looks: &'a mut Looks<'c>,
    notes: &'a mut Notes,
}

impl Writer<'_, '_> {
    fn sheet(&mut self, results: &super::super::Results) -> String {
        let sheet = self.sheet;
        let mut out = format!("{HEAD}<worksheet xmlns=\"{MAIN}\"><sheetViews>");
        out.push_str("<sheetView workbookViewId=\"0\">");
        let rows = sheet.frozen.rows.max(u32::from(sheet.header));
        let cols = sheet.frozen.cols;
        if rows > 0 || cols > 0 {
            let pane = match (rows, cols) {
                (_, 0) => "bottomLeft",
                (0, _) => "topRight",
                _ => "bottomRight",
            };
            let split = |name: &str, n: u32| match n {
                0 => String::new(),
                n => format!(" {name}=\"{n}\""),
            };
            let _ = write!(
                out,
                "<pane{}{} topLeftCell=\"{}\" activePane=\"{pane}\" state=\"frozen\"/>",
                split("xSplit", cols),
                split("ySplit", rows),
                Pos::new(cols, rows)
            );
        }
        out.push_str("</sheetView></sheetViews><sheetFormatPr defaultRowHeight=\"15\"/><cols>");
        for c in 0..sheet.used().0.max(1) {
            let (n, width) = (c + 1, sheet.width(c) / DIGIT);
            let _ = write!(
                out,
                "<col min=\"{n}\" max=\"{n}\" width=\"{width:.4}\" customWidth=\"1\"/>"
            );
        }
        out.push_str("</cols><sheetData>");
        let mut cells: Vec<_> = sheet.cells().iter().collect();
        cells.sort_by_key(|(p, _)| (p.row, p.col));
        let mut row = None;
        for (p, cell) in cells {
            if row != Some(p.row) {
                if row.is_some() {
                    out.push_str("</row>");
                }
                let _ = write!(out, "<row r=\"{}\">", p.row + 1);
                row = Some(p.row);
            }
            let found = results.values().get(p);
            let value = found.map_or(Value::Empty, |c| c.value.clone());
            let format = found.map_or(cell.style.format, |c| c.format);
            self.cell(&mut out, *p, &cell.input, cell.is_formula(), &value, format);
        }
        if row.is_some() {
            out.push_str("</row>");
        }
        out.push_str("</sheetData>");
        if !sheet.merges().is_empty() {
            let _ = write!(out, "<mergeCells count=\"{}\">", sheet.merges().len());
            for m in sheet.merges() {
                let _ = write!(out, "<mergeCell ref=\"{}\"/>", m.range);
            }
            out.push_str("</mergeCells>");
        }
        out.push_str("</worksheet>");
        self.notes.add("Highlight rules", sheet.rules().len());
        self.notes.add(
            "Filters, so all rows are in the file",
            sheet.filters().len(),
        );
        self.notes
            .add("Lists and limits of allowed values", sheet.checks().len());
        self.notes.add("Charts", sheet.charts().len());
        self.notes.add("Scenarios", sheet.scenarios().sets.len());
        out
    }

    fn cell(
        &mut self,
        out: &mut String,
        p: Pos,
        input: &str,
        is_formula: bool,
        value: &Value,
        format: Format,
    ) {
        if format == Format::Checkbox && matches!(value, Value::Bool(_)) {
            self.notes.add("Checkboxes, which become TRUE or FALSE", 1);
        }
        // Excel shows nothing for dates it doesn't have.
        let is_no_date = |n: f64| format == Format::Date && !(FIRST_DAY..LAST_DAY).contains(&n);
        let style = self.sheet.style(p);
        let (kind, shown) = match value {
            Value::Empty => ("", String::new()),
            Value::Num(n) if is_no_date(*n) => ("str", value::display(value, format, None)),
            Value::Num(n) => ("", n.to_string()),
            Value::Bool(on) => ("b", u8::from(*on).to_string()),
            Value::Err(ErrorKind::Circular) => ("", "0".into()),
            Value::Err(ErrorKind::Parse) => ("str", input.into()),
            Value::Err(e) => ("e", e.text().into()),
            Value::Text(_) | Value::Spark(_) => ("str", value::display(value, format, None)),
        };
        let formula = match is_formula {
            true => formula::to_excel(input, self.names),
            false => None,
        };
        if is_formula && formula.is_none() {
            self.notes
                .add("Formulas Excel doesn’t have, which become their results", 1);
        }
        let look = self.looks.place(style, format, value);
        let _ = write!(out, "<c r=\"{p}\" s=\"{look}\"");
        let shown = self.text(&shown);
        let _ = match (&formula, kind) {
            (Some(f), "") if shown.is_empty() => write!(out, "><f>{}</f></c>", escaped(f)),
            (Some(f), "") => write!(out, "><f>{}</f><v>{shown}</v></c>", escaped(f)),
            (Some(f), kind) => write!(out, " t=\"{kind}\"><f>{}</f><v>{shown}</v></c>", escaped(f)),
            (None, "") if shown.is_empty() => write!(out, "/>"),
            (None, "") => write!(out, "><v>{shown}</v></c>"),
            (None, "str") => write!(
                out,
                " t=\"inlineStr\"><is><t xml:space=\"preserve\">{shown}</t></is></c>"
            ),
            (None, kind) => write!(out, " t=\"{kind}\"><v>{shown}</v></c>"),
        };
    }

    /// Text for a cell, as much as Excel takes.
    fn text(&mut self, text: &str) -> String {
        let mut used = 0;
        let end = (text.char_indices())
            .find(|(_, c)| {
                used += c.len_utf16();
                used > TEXT_LONGEST
            })
            .map(|(i, _)| i);
        if end.is_some() {
            self.notes
                .add("The ends of texts longer than 32,767 characters", 1);
        }
        let text = &text[..end.unwrap_or(text.len())];
        // Excel reads `_x0041_` as A, so the same typed by a person starts with a written `_`.
        escaped(&text.replace("_x", "_x005F_x"))
    }
}

/// The looks cells have, which a file lists once each.
struct Looks<'c> {
    colors: &'c Colors<'c>,
    fonts: List,
    fills: List,
    formats: List,
    all: List,
    /// Which look a style came to, as most cells share a few.
    known: HashMap<String, usize>,
}

/// Different texts, in the order they came.
#[derive(Default)]
struct List {
    texts: Vec<String>,
    places: HashMap<String, usize>,
}

impl List {
    fn place(&mut self, text: String) -> usize {
        if let Some(i) = self.places.get(&text) {
            return *i;
        }
        self.places.insert(text.clone(), self.texts.len());
        self.texts.push(text);
        self.texts.len() - 1
    }

    fn xml(&self, name: &str) -> String {
        format!(
            "<{name} count=\"{}\">{}</{name}>",
            self.texts.len(),
            self.texts.concat()
        )
    }
}

/// The first number for a format that Excel doesn't know by one.
const OWN_FORMATS: usize = 164;

impl<'c> Looks<'c> {
    fn new(colors: &'c Colors<'c>) -> Self {
        let mut looks = Self {
            colors,
            fonts: List::default(),
            fills: List::default(),
            formats: List::default(),
            all: List::default(),
            known: HashMap::new(),
        };
        // Excel takes the first two fills to be these, whatever the file says.
        for kind in ["none", "gray125"] {
            (looks.fills).place(format!(
                "<fill><patternFill patternType=\"{kind}\"/></fill>"
            ));
        }
        looks.place(Style::default(), Format::Auto, &Value::Empty);
        looks
    }

    fn place(&mut self, style: Style, format: Format, value: &Value) -> usize {
        let code = code(format, style.decimals, value);
        let known = format!(
            "{} {} {:?} {:?} {:?} {:?} {code}",
            style.bold,
            style.italic,
            style.align,
            style.color,
            style.fill,
            format == Format::Checkbox
        );
        if let Some(place) = self.known.get(&known) {
            return *place;
        }
        let mut font = String::from("<font>");
        if style.bold {
            font.push_str("<b/>");
        }
        if style.italic {
            font.push_str("<i/>");
        }
        font.push_str("<sz val=\"11\"/>");
        let text = (self.colors.text)(style.color, style.fill);
        if text != (self.colors.text)(None, None) {
            let _ = write!(font, "<color rgb=\"FF{text:06X}\"/>");
        }
        font.push_str("<name val=\"Calibri\"/><family val=\"2\"/></font>");
        let font = self.fonts.place(font);
        let fill = style.fill.map_or(0, |t| {
            self.fills.place(format!(
                "<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{:06X}\"/>\
                 </patternFill></fill>",
                (self.colors.fill)(t)
            ))
        });
        let format_id = if code == "General" {
            0
        } else {
            self.formats.place(code) + OWN_FORMATS
        };
        let align = match style.align {
            None if format == Format::Checkbox => "center",
            None => "",
            Some(HAlign::Left) => "left",
            Some(HAlign::Center) => "center",
            Some(HAlign::Right) => "right",
        };
        let mut look = format!(
            "<xf numFmtId=\"{format_id}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"0\" \
             xfId=\"0\" applyNumberFormat=\"1\" applyFont=\"1\" applyFill=\"1\""
        );
        if align.is_empty() {
            look.push_str("/>");
        } else {
            let _ = write!(
                look,
                " applyAlignment=\"1\"><alignment horizontal=\"{align}\"/></xf>"
            );
        }
        let place = self.all.place(look);
        self.known.insert(known, place);
        place
    }

    fn xml(&self) -> String {
        let formats: String = (self.formats.texts.iter().enumerate())
            .map(|(i, code)| {
                format!(
                    "<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>",
                    i + OWN_FORMATS,
                    escaped(code)
                )
            })
            .collect();
        let formats = match self.formats.texts.len() {
            0 => String::new(),
            n => format!("<numFmts count=\"{n}\">{formats}</numFmts>"),
        };
        format!(
            "<styleSheet xmlns=\"{MAIN}\">{formats}{}{}\
             <borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border>\
             </borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" \
             borderId=\"0\"/></cellStyleXfs>{}<cellStyles count=\"1\"><cellStyle name=\"Normal\" \
             xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>",
            self.fonts.xml("fonts"),
            self.fills.xml("fills"),
            self.all.xml("cellXfs"),
        )
    }
}

/// How Excel is told to show a value. Where a table shows as many decimals as there are, those
/// the value has now.
fn code(format: Format, decimals: Option<u8>, value: &Value) -> String {
    let n = match value {
        Value::Num(n) => *n,
        _ => 0.0,
    };
    let places = |of: &str| {
        let shown = of.trim_end_matches('%');
        shown.split_once('.').map_or(0, |(_, f)| f.len())
    };
    let shown = || value::display(&Value::Num(n), format, decimals);
    let with = |whole: &str, places: usize| match places {
        0 => whole.to_string(),
        n => format!("{whole}.{}", "0".repeat(n)),
    };
    match format {
        Format::Auto | Format::Checkbox => match decimals {
            Some(d) => with("0", d.into()),
            None => "General".into(),
        },
        Format::Text => "@".into(),
        Format::Number => with("#,##0", places(&shown())),
        Format::Currency(money) => {
            format!("[${}]{}", money.symbol(), with("#,##0", places(&shown())))
        }
        Format::Percent => format!("{}%", with("0", places(&shown()))),
        Format::Date if round_half_up(n.fract(), 9) == 0.0 => "mmm d, yyyy".into(),
        Format::Date => "mmm d, yyyy h:mm AM/PM".into(),
    }
}
