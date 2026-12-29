use super::super::check::{Allow, Check};
use super::super::refs::Rect;
use super::super::{Calc, Format, HAlign, Pos, Sheet, Tint, Value};
use super::{Colors, formula, read, write, zip};

fn pos(name: &str) -> Pos {
    let split = name.find(|c: char| c.is_ascii_digit()).unwrap();
    let col = super::super::refs::col_index(&name[..split]).unwrap();
    Pos::new(col, name[split..].parse::<u32>().unwrap() - 1)
}

/// Each colour and shade as a number of its own, with gray ones gray.
fn colors<T>(f: impl FnOnce(&Colors) -> T) -> T {
    let look = |t: Tint| {
        let (color, shade) = t.place().unwrap();
        let light = 0xF0 - u32::from(shade) * 0x20;
        match color {
            0 => light << 16 | light << 8 | light,
            1 => 0xFF_0000 | (light - 0x40) << 8 | (light - 0x40),
            6 => 0x00_00FF | (light - 0x40) << 16 | (light - 0x40) << 8,
            c => 0x00_FF00 | (u32::from(c) * 8) << 16 | (light - 0x40),
        }
    };
    f(&Colors {
        fill: &look,
        text: &|color, _| color.map_or(0x1D_1D1F, look),
    })
}

fn written(sheets: &[(&str, &Sheet)]) -> (Vec<u8>, Vec<String>) {
    let mut calc = Calc::default();
    calc.run(sheets, 46_000.0);
    let (bytes, notes) = colors(|c| write(sheets, &calc, c));
    (bytes, notes.lines())
}

type Opened = (Vec<(String, Sheet)>, Vec<String>);

/// A file's sheets, and what was left out of them.
fn open(bytes: &[u8]) -> Result<Opened, String> {
    let book = colors(|c| read(bytes, c, 46_000.0, 3))?;
    Ok((book.sheets, book.notes.lines()))
}

#[test]
fn a_table_comes_back_from_its_file() {
    let mut a = Sheet::default();
    for (at, input) in [
        ("A1", "Item"),
        ("A2", "Tea & <cake>"),
        ("A3", "'00123"),
        ("A4", "two\nlines _x0041_ "),
        ("B2", "$1,234.50"),
        ("B3", "12.5%"),
        ("B4", "2026-12-21"),
        ("B5", "-0.1"),
        ("B6", "TRUE"),
        ("B7", "1e300"),
        ("B8", "€5"),
        ("C2", "=SUM(B5:B5)*2"),
        ("C3", "=IFS(B5<0,\"_xlfn. neg\",TRUE,\"pos\")"),
        ("C4", "='My [Costs]: 2026'!A1+1"),
        ("C5", "=ROUND(B5;1)"),
        ("C6", "=1/0"),
    ] {
        a.enter(pos(at), input);
    }
    a.restyle(Rect::cell(pos("A1")), |s| {
        s.bold = true;
        s.italic = true;
        s.align = Some(HAlign::Center);
        s.fill = Some(Tint::shaded(6, 3));
        s.color = Some(Tint::Red);
    });
    a.restyle(Rect::cell(pos("B5")), |s| s.decimals = Some(3));
    a.set_width(1, 140.0);
    a.header = true;
    a.frozen.cols = 2;
    let mut b = Sheet::default();
    b.enter(pos("A1"), "41");
    let (bytes, notes) = written(&[("Main", &a), ("My [Costs]: 2026", &b)]);
    assert!(notes.is_empty(), "{notes:?}");

    let (back, notes) = open(&bytes).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    let [(main, a2), (costs, b2)] = &back[..] else {
        panic!("two sheets")
    };
    assert_eq!((&**main, &**costs), ("Main", "My -Costs-- 2026"));
    assert_eq!(b2.input(pos("A1")), "41");
    assert_eq!((a2.header, a2.frozen, a2.width(1)), (true, a.frozen, 140.0));
    for (at, input) in [
        ("A2", "Tea & <cake>"),
        ("A3", "'00123"),
        ("A4", "two\nlines _x0041_ "),
        ("B2", "1234.5"),
        ("B3", "12.5%"),
        ("B4", "2026-12-21"),
        ("B6", "TRUE"),
        ("B7", "1E300"),
        ("C2", "=SUM(B5:B5)*2"),
        ("C3", "=IFS(B5<0,\"_xlfn. neg\",TRUE,\"pos\")"),
        ("C4", "='My -Costs-- 2026'!A1+1"),
        ("C5", "=ROUND(B5,1)"),
    ] {
        assert_eq!(a2.input(pos(at)), input, "{at}");
    }
    for at in ["A1", "B4", "B5"] {
        assert_eq!(a2.style(pos(at)), a.style(pos(at)), "{at}");
    }
    let show = |sheet: &Sheet, other: (&str, &Sheet)| {
        let mut calc = Calc::default();
        calc.run(&[("Main", sheet), other], 46_000.0);
        let all: Vec<_> = (sheet.cells().keys())
            .map(|p| calc.on(0).display(sheet, *p))
            .collect();
        all
    };
    let before = show(&a, ("My [Costs]: 2026", &b));
    assert_eq!(show(a2, (costs, b2)), before);
}

#[test]
fn what_excel_lacks_is_said_and_left_out() {
    let mut s = Sheet::default();
    s.enter(pos("A1"), "1");
    s.enter(pos("A2"), "=SPARK(A1:A1)");
    s.enter(pos("A3"), "=SUM(A1");
    s.enter(pos("A4"), "=COUNTIF(A1:A1)");
    s.enter(pos("B1"), "TRUE");
    s.restyle(Rect::cell(pos("B1")), |st| st.format = Format::Checkbox);
    s.set_checks(vec![Check {
        range: Rect::cell(pos("A1")),
        allow: Allow::OneOf(vec!["1".into()]),
    }]);
    let (bytes, notes) = written(&[("Sheet 1", &s)]);
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert!(notes[1].ends_with("their results (3)"), "{notes:?}");
    let (back, _) = open(&bytes).unwrap();
    assert_eq!(back[0].1.input(pos("B1")), "TRUE");
    assert_eq!(back[0].1.input(pos("A3")), "'=SUM(A1");
    assert_eq!(back[0].1.input(pos("A4")), "=#VALUE!");
}

#[test]
fn formulas_are_written_as_excel_has_them() {
    for (ours, theirs) in [
        ("=ceiling(a1)", Some("CEILING(A1,1)")),
        ("=ROUND(SUM(A1,2))", Some("ROUND(SUM(A1,2),0)")),
        ("=ROUND(A1,2)", Some("ROUND(A1,2)")),
        ("=(A1+1)*2", Some("(A1+1)*2")),
        ("=XLOOKUP(1,A:A,B:B)", Some("_xlfn.XLOOKUP(1,A:A,B:B)")),
        ("=IF(A1,,\"a;b\")", Some("IF(A1,,\"a;b\")")),
        ("=NOPE(1)", None),
        ("=TODAY(1)", None),
        ("=SUMIF({1},2)", None),
        ("=COUNTIF(3,3)", None),
    ] {
        assert_eq!(formula::to_excel(ours, &[]).as_deref(), theirs, "{ours}");
    }
}

/// A file as Excel makes one, with these cells on its only sheet and these parts beside.
fn excel(sheet: &str, more: &[(&str, &str)]) -> Vec<u8> {
    let rel = |id: &str, kind: &str, to: &str| {
        format!("<Relationship Id=\"{id}\" Type=\"http://x/{kind}\" Target=\"{to}\"/>")
    };
    let mut parts = vec![
        (
            "_rels/.rels".to_string(),
            format!(
                "<Relationships>{}</Relationships>",
                rel("a", "officeDocument", "/xl/workbook.xml")
            ),
        ),
        (
            "xl/workbook.xml".into(),
            "<x:workbook><x:sheets><x:sheet name='One' sheetId='1' r:id='s'/></x:sheets>\
             </x:workbook>"
                .into(),
        ),
        (
            "xl/_rels/workbook.xml.rels".into(),
            format!(
                "<Relationships>{}{}{}{}</Relationships>",
                rel("s", "worksheet", "worksheets/one.xml"),
                rel("t", "sharedStrings", "texts.xml"),
                rel("y", "styles", "styles.xml"),
                rel("m", "vbaProject", "macros.bin")
            ),
        ),
        (
            "xl/texts.xml".into(),
            "<sst><si><t>Ann</t></si><si><r><t>B</t></r><r><rPr><b/></rPr><t>ob</t></r>\
             <rPh><t>no</t></rPh></si></sst>"
                .into(),
        ),
        (
            "xl/styles.xml".into(),
            "<styleSheet><numFmts><numFmt numFmtId='170' \
             formatCode='[$€-407]#,##0.0;[Red]-#,##0.0'/></numFmts>\
             <fonts><font/><font><b/><color indexed='1'/></font></fonts>\
             <fills><fill/><fill/><fill><patternFill><fgColor rgb='FF1F4E78'/></patternFill>\
             </fill></fills><cellStyleXfs><xf numFmtId='9'/></cellStyleXfs>\
             <cellXfs><xf/><xf numFmtId='14'/><xf numFmtId='170' fontId='1' fillId='2'/>\
             <xf numFmtId='49'/></cellXfs><colors><indexedColors><rgbColor rgb='FF000000'/>\
             <rgbColor rgb='FFFF0000'/></indexedColors></colors></styleSheet>"
                .into(),
        ),
        (
            "xl/worksheets/one.xml".into(),
            format!("<worksheet>{sheet}</worksheet>"),
        ),
    ];
    for (name, text) in more {
        parts.retain(|(n, _)| n != name);
        parts.push((name.to_string(), text.to_string()));
    }
    zip::write(&parts)
}

#[test]
fn a_file_from_excel_opens() {
    let bytes = excel(
        "<sheetData><row r='1'><c r='A1' t='s'><v>0</v></c><c t='s'><v>1</v></c></row>\
         <row r='2'><c r='A2' s='1'><v>46000</v></c><c r='B2' s='2'><v>1234.5</v></c>\
         <c r='C2' s='3'><v>7</v></c></row>\
         <row r='3' hidden='1'>\
         <c r='A3'><f t='shared' ref='A3:B3' si='0'>B2+$C$2</f><v>1241.5</v></c>\
         <c r='B3'><f t='shared' si='0'/><v>14</v></c>\
         <c r='C3'><f>_xlfn.LET(_xlpm.x,1,_xlpm.x)</f><v>1</v></c>\
         <c r='D3' t='e'><f>[1]Other!A1</f><v>#REF!</v></c>\
         <c r='E3'><f>SUM(C2,1)</f><v>99</v></c>\
         <c r='F3'><f t='array' ref='F3'>C2*2</f><v>14</v></c>\
         <c r='G3'><f t='array' ref='G3'>SUM(B2:C2*B2:C2)</f><v>1524039.25</v></c></row>\
         <row r='4'><c r='ZZZ4'><v>1</v></c><c r='A900000' s='2'/></row></sheetData>\
         <mergeCells><mergeCell ref='A1:B1'/></mergeCells>",
        &[],
    );
    let (sheets, notes) = open(&bytes).unwrap();
    let s = &sheets[0].1;
    for (at, input) in [
        ("A1", "Ann"),
        ("B1", "Bob"),
        ("A2", "2025-12-09"),
        ("B2", "1234.5"),
        ("C2", "7"),
        ("A3", "=B2+$C$2"),
        ("B3", "=C2+$C$2"),
        ("C3", "1"),
        ("D3", "=#REF!"),
        ("F3", "=C2*2"),
        ("G3", "1524039.25"),
    ] {
        assert_eq!(s.input(pos(at)), input, "{at}");
    }
    let style = s.style(pos("B2"));
    assert!(style.bold);
    assert_eq!(style.format.id(), "Currency EUR");
    assert_eq!(style.decimals, Some(1));
    assert_eq!(style.color, Some(Tint::Red));
    assert_eq!(style.fill.unwrap().place().unwrap().0, 6, "blue");
    assert_eq!(s.used(), (7, 3));
    for part in [
        "never run",
        "Hidden rows, which are shown (1)",
        "Merged cells, which are apart now (1)",
        "where a sheet ends (1)",
        "their last results (3)",
        "here than in the file (1)",
    ] {
        assert!(notes.iter().any(|n| n.contains(part)), "{part}: {notes:?}");
    }
}

#[test]
fn files_that_cannot_be_read_say_why() {
    let good = excel("<sheetData/>", &[]);
    assert!(open(&good).is_ok());
    // Cut anywhere, or with any byte changed, it is refused or read, and never worse.
    for n in 0..good.len() {
        assert!(open(&good[..n]).is_err());
        let mut bad = good.clone();
        bad[n] ^= 0xFF;
        let _ = open(&bad);
    }
    let trouble = |bytes: &[u8]| open(bytes).err().unwrap();
    let entity = "<!DOCTYPE x [<!ENTITY a 'b'>]><worksheet/>";
    let bytes = excel("", &[("xl/worksheets/one.xml", entity)]);
    assert!(trouble(&bytes).contains("can’t be read"));
    let numbers = zip::write(&[("Index/Document.iwa".into(), String::new())]);
    assert!(trouble(&numbers).contains("isn’t an Excel file"));
}

#[test]
fn a_small_file_cannot_unpack_without_end() {
    let packed = zip::write(&[("a".into(), "0".repeat(1 << 20))]);
    assert!(packed.len() < 10_000);
    let mut zip = zip::Archive::open(&packed, 1 << 19).unwrap();
    assert!(zip.read("a").unwrap_err().contains("too large"));
    // The room is for all that is read together.
    let mut zip = zip::Archive::open(&packed, (1 << 20) + 5).unwrap();
    assert!(zip.read("a").is_ok());
    assert!(zip.read("a").is_err());
    // Neither can a text that many cells share.
    let shared = format!("<sst><si><t>{}</t></si></sst>", "0".repeat(1 << 20));
    let cells = "<c t='s'><v>0</v></c>".repeat(300);
    let bytes = excel(
        &format!("<sheetData><row r='1'>{cells}</row></sheetData>"),
        &[("xl/texts.xml", &shared)],
    );
    assert!(open(&bytes).unwrap_err().contains("too large"));
    let long = "1+".repeat(200) + "1";
    let first = format!("<c r='A1'><f t='shared' si='0'>{long}</f></c>");
    let rest = "<c><f t='shared' si='0'/></c>".repeat(3);
    let bytes = excel(
        &format!("<sheetData><row>{first}{rest}</row></sheetData>"),
        &[],
    );
    let (sheets, _) = open(&bytes).unwrap();
    assert_eq!(sheets[0].1.cells().len(), 4);
}

#[test]
fn numbers_show_as_the_file_says() {
    let shown = |code: &str, n: &str| {
        let styles = format!(
            "<styleSheet><numFmts><numFmt numFmtId='200' formatCode='{code}'/></numFmts>\
             <cellXfs><xf/><xf numFmtId='200'/></cellXfs></styleSheet>"
        );
        let cell = format!("<sheetData><row><c r='A1' s='1'><v>{n}</v></c></row></sheetData>");
        let (sheets, _) = open(&excel(&cell, &[("xl/styles.xml", &styles)])).unwrap();
        let s = &sheets[0].1;
        let mut calc = Calc::default();
        calc.run(&[("One", s)], 46_000.0);
        assert!(matches!(calc.on(0).value(pos("A1")), Value::Num(_)));
        calc.on(0).display(s, pos("A1"))
    };
    for (code, n, out) in [
        ("0.00", "1234.5", "1234.50"),
        ("#,##0", "1234.5", "1,235"),
        ("0.0%", "0.125", "12.5%"),
        (
            "&quot;$&quot;#,##0.00_);(&quot;$&quot;#,##0.00)",
            "5",
            "$5.00",
        ),
        ("_(* #,##0.00_)", "5", "5.00"),
        ("#,##0.00\\ [$৳-845]", "5", "৳5.00"),
        ("dd/mm/yyyy;@", "46000", "Dec 9, 2025"),
        ("[$-409]d\\-mmm\\-yy", "46000", "Dec 9, 2025"),
        ("mmm", "46000", "Dec 9, 2025"),
        ("0.00E+00", "1500", "1500"),
        ("@", "7", "7"),
        ("0 &quot;days&quot;", "7", "7"),
    ] {
        assert_eq!(shown(code, n), out, "{code}");
    }
}
