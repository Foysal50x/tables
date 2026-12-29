use super::date;
use super::filter::Hidden;
use super::functions::FUNCTIONS;
use super::*;

/// Noon on Monday, 21 December 2026.
fn now() -> f64 {
    date::serial(2026, 12, 21) + 0.5
}

fn pos(a1: &str) -> Pos {
    parse::references(&format!("={a1}"))[0].0.rect().min
}

fn rect(a1: &str) -> Rect {
    parse::references(&format!("={a1}"))[0].0.rect()
}

fn sheet(cells: &[(&str, &str)]) -> Sheet {
    let mut s = Sheet::default();
    for (p, input) in cells {
        s.enter(pos(p), input);
    }
    s
}

fn calc(s: &Sheet) -> Results {
    let mut c = Calc::default();
    c.run(&[("Sheet 1", s)], now());
    c.on(0).clone()
}

fn shown(s: &Sheet, p: &str) -> String {
    calc(s).display(s, pos(p))
}

/// What a formula shows on its own, or beside a small table of data.
fn show(formula: &str) -> String {
    let s = sheet(&[
        ("A1", "Fruit"),
        ("B1", "Qty"),
        ("C1", "Price"),
        ("A2", "Apple"),
        ("B2", "3"),
        ("C2", "1.5"),
        ("A3", "Pear"),
        ("B3", "10"),
        ("C3", "2"),
        ("A4", "Apricot"),
        ("B4", "7"),
        ("C4", "0.25"),
        ("A5", "Plum"),
        ("C5", "4"),
        ("Z1", formula),
    ]);
    shown(&s, "Z1")
}

fn check(cases: &[(&str, &str)]) {
    let wrong: Vec<_> = cases
        .iter()
        .map(|(f, want)| (*f, *want, show(f)))
        .filter(|(_, want, got)| want != got)
        .collect();
    assert!(wrong.is_empty(), "(formula, expected, got): {wrong:#?}");
}

#[test]
fn spark_keeps_the_numbers_and_reads_as_blocks_in_text() {
    // Text and blanks in the range are left out, and errors come through.
    check(&[
        ("=SPARK(B1:B5)", "▁█▅"),
        ("=SPARK(A1:A5)", ""),
        ("=SPARK(2,2)", "▅▅"),
        ("=SPARK(B2:C2,1/0)", "#DIV/0!"),
        ("=SPARK(B2:B4)+1", "#VALUE!"),
        ("=IF(B2>1,SPARK(C2:C4),0)", "▆█▁"),
    ]);
    // A long run is thinned without losing its one spike or where it ends.
    let mut s = sheet(&[("B1", "=SPARK(A:A)")]);
    for r in 0..5000 {
        let n = match r {
            2503 => "90",
            4999 => "45",
            _ => "0",
        };
        s.enter(Pos::new(0, r), n);
    }
    let Value::Spark(ns) = calc(&s).value(pos("B1")) else {
        panic!("not a line");
    };
    assert!(ns.len() < 250 && ns.contains(&90.0), "{}", ns.len());
    assert_eq!(ns.last(), Some(&45.0));
}

#[test]
fn operators_follow_spreadsheet_precedence() {
    check(&[
        ("=1+2*3", "7"),
        ("=(1+2)*3", "9"),
        ("=-2^2", "4"),
        ("=2^3^2", "64"),
        ("=2^-1", "0.5"),
        ("=10-4-3", "3"),
        ("=50%*8", "4"),
        ("=1+2&3+4", "37"),
        ("=1&2=\"12\"", "TRUE"),
        ("=0.1+0.2=0.3", "TRUE"),
        ("=0.1+0.2", "0.3"),
        ("=\"a\"=\"A\"", "TRUE"),
        ("=\"say \"\"hi\"\"\"", "say \"hi\""),
        ("=1/3", "0.3333333333"),
        ("=B2<>B3", "TRUE"),
        ("=\"5\"+1", "6"),
    ]);
}

#[test]
fn errors_name_what_went_wrong() {
    check(&[
        ("=1/0", "#DIV/0!"),
        ("=A2+1", "#VALUE!"),
        ("=NOPE(1)", "#NAME?"),
        ("=nope", "#NAME?"),
        ("=SQRT(-1)", "#NUM!"),
        ("=1+", "#ERROR!"),
        ("=SUM(1,2", "#ERROR!"),
        ("=SUM(1/0,2)", "#DIV/0!"),
        ("=IFERROR(1/0,\"none\")", "none"),
        ("=VLOOKUP(\"Kiwi\",A2:C5,2,FALSE)", "#N/A"),
        ("=VLOOKUP(\"Pear\",A2:C5,4,FALSE)", "#REF!"),
        ("=AVERAGE(D1:D9)", "#DIV/0!"),
    ]);
}

#[test]
fn functions_match_known_results() {
    check(&[
        ("=SUM(B2:B5)", "20"),
        ("=SUM(B:B)", "20"),
        ("=sum(b2:b4, 5)", "25"),
        ("=AVERAGE(B2:B5)", "6.666666667"),
        ("=COUNT(A1:C5)", "7"),
        ("=COUNTA(A1:C5)", "14"),
        ("=COUNTBLANK(A1:C5)", "1"),
        ("=MEDIAN(C2:C5)", "1.75"),
        ("=MODE(1,2,2,3,3)", "2"),
        ("=STDEV(2,4,4,4,5,5,7,9)", "2.138089935"),
        ("=LARGE(C2:C5,2)", "2"),
        ("=SMALL(C2:C5,2)", "1.5"),
        ("=RANK(7,B2:B5)", "2"),
        ("=SUMPRODUCT(B2:B5,C2:C5)", "26.25"),
        ("=COUNTIF(A2:A5,\"ap*\")", "2"),
        ("=COUNTIF(B2:B5,\">=7\")", "2"),
        ("=COUNTIF(B2:B5,\"\")", "1"),
        ("=SUMIF(A2:A5,\"Pear\",C2:C5)", "2"),
        ("=SUMIF(B2:B5,\">3\")", "17"),
        ("=SUMIFS(B2:B5,A2:A5,\"a*\",C2:C5,\"<1\")", "7"),
        ("=AVERAGEIF(B2:B5,\">3\",C2:C5)", "1.125"),
        ("=MAXIFS(C2:C5,B2:B5,\"<8\")", "1.5"),
        ("=ROUND(1.005,2)", "1.01"),
        ("=ROUND(-2.5,0)", "-3"),
        ("=ROUND(1234.5,-2)", "1200"),
        ("=ROUNDUP(3.141,2)", "3.15"),
        ("=ROUNDDOWN(-3.149,2)", "-3.14"),
        ("=ROUNDUP(1.1*3,1)", "3.3"),
        ("=CEILING(7,5)", "10"),
        ("=FLOOR(0.3,0.1)", "0.3"),
        ("=INT(-1.5)", "-2"),
        ("=MOD(-3,5)", "2"),
        ("=LOG10(1000)", "3"),
        ("=LOG(8,2)", "3"),
        ("=IF(B2>2,\"yes\",\"no\")", "yes"),
        ("=IF(B2>5,1)", "FALSE"),
        ("=IF(TRUE,,2)", "0"),
        ("=IFS(B2>5,\"a\",B2>1,\"b\")", "b"),
        ("=SWITCH(B2,1,\"x\",3,\"y\",\"z\")", "y"),
        ("=AND(B2>1,B3>1)", "TRUE"),
        ("=OR(B2>5,NOT(TRUE))", "FALSE"),
        ("=ISBLANK(B5)", "TRUE"),
        ("=VLOOKUP(\"pear\",A2:C5,3,FALSE)", "2"),
        ("=HLOOKUP(\"Qty\",A1:C5,3,FALSE)", "10"),
        ("=XLOOKUP(\"Plum\",A2:A5,C2:C5)", "4"),
        ("=XLOOKUP(\"Kiwi\",A2:A5,C2:C5,\"?\")", "?"),
        ("=INDEX(A2:C5,2,3)", "2"),
        ("=INDEX(C2:C5,MATCH(\"Apricot\",A2:A5,0))", "0.25"),
        ("=CHOOSE(2,\"a\",\"b\")", "b"),
        ("=ROW(B7)", "7"),
        ("=COLUMN()", "26"),
        ("=ROWS(A2:C5)*COLUMNS(A2:C5)", "12"),
        ("=CONCAT(A2,\" \",B2)", "Apple 3"),
        ("=TEXTJOIN(\", \",TRUE,A2:A5)", "Apple, Pear, Apricot, Plum"),
        ("=LEFT(A2,2)&RIGHT(A2,1)", "Ape"),
        ("=MID(\"abcdef\",2,3)", "bcd"),
        ("=LEN(\"café\")", "4"),
        ("=PROPER(\"o'neil and SONS\")", "O'Neil And Sons"),
        ("=TRIM(\"  a   b \")", "a b"),
        ("=SUBSTITUTE(\"a-b-c\",\"-\",\"+\")", "a+b+c"),
        ("=FIND(\"P\",\"apPle\")", "3"),
        ("=SEARCH(\"P\",\"apPle\",3)", "3"),
        ("=TEXT(1234.5,\"$#,##0.00\")", "$1,234.50"),
        ("=TEXT(0.256,\"0.0%\")", "25.6%"),
        ("=TEXT(7,\"000\")", "007"),
        (
            "=TEXT(DATE(2026,3,9),\"dddd, mmmm d, yyyy\")",
            "Monday, March 9, 2026",
        ),
        ("=REPT(\"ab\",3)", "ababab"),
        ("=REPT(\"ab\",99999999)", "#VALUE!"),
    ]);
}

#[test]
fn dates_are_serial_numbers() {
    assert_eq!(
        date::serial(1900, 3, 1),
        61.0,
        "the serial Excel and Sheets agree on"
    );
    assert_eq!(date::serial(2024, 2, 29), 45351.0);
    check(&[
        ("=TODAY()", "Dec 21, 2026"),
        ("=NOW()", "Dec 21, 2026 12:00 PM"),
        ("=DATE(2024,2,29)", "Feb 29, 2024"),
        ("=DATE(2025,14,1)", "Feb 1, 2026"),
        ("=EDATE(DATE(2024,1,31),1)", "Feb 29, 2024"),
        ("=EOMONTH(DATE(2023,1,15),1)", "Feb 28, 2023"),
        ("=DATE(2026,12,25)-TODAY()", "4"),
        ("=TODAY()+4", "Dec 25, 2026"),
        ("=WEEKDAY(TODAY())", "2"),
        ("=WEEKDAY(TODAY(),2)", "1"),
        ("=NETWORKDAYS(DATE(2026,12,21),DATE(2027,1,3))", "10"),
        ("=NETWORKDAYS(DATE(2026,12,19),DATE(2026,12,21))", "1"),
        ("=YEAR(TODAY())*100+MONTH(TODAY())", "202612"),
    ]);
}

#[test]
fn loan_functions_match_published_figures() {
    // A 30-year, $400,000 mortgage at 6.5%.
    check(&[
        ("=PMT(6.5%/12,360,400000)", "-$2,528.27"),
        ("=PMT(0,10,1000)", "-$100.00"),
        ("=FV(5%,10,-100)", "$1,257.79"),
        ("=PV(5%,10,-100)", "$772.17"),
        ("=NPV(10%,-10000,3000,4200,6800)", "$1,188.44"),
    ]);
}

#[test]
fn every_listed_function_is_implemented() {
    assert!(
        FUNCTIONS.windows(2).all(|w| w[0].name < w[1].name),
        "autocomplete lists are in order"
    );
    let missing: Vec<_> = FUNCTIONS
        .iter()
        .map(|f| f.name)
        .filter(|n| show(&format!("={n}(1,1,1)")) == "#NAME?")
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn typed_text_becomes_the_value_it_looks_like() {
    for (input, want) in [
        ("$1,200", "$1,200.00"),
        ("-$5.5", "-$5.50"),
        ("12.5%", "12.5%"),
        ("1,234.5", "1,234.5"),
        ("007", "7"),
        ("'007", "007"),
        ("1e3", "1000"),
        ("true", "TRUE"),
        ("2026-03-09", "Mar 9, 2026"),
        ("3/9/26", "Mar 9, 2026"),
        ("9 March 2026", "Mar 9, 2026"),
        ("2026-02-30", "2026-02-30"),
        ("1,2", "1,2"),
        ("inf", "inf"),
        ("555-1234", "555-1234"),
        ("12345678901", "12345678901"),
    ] {
        assert_eq!(
            shown(&sheet(&[("A1", input)]), "A1"),
            want,
            "typing {input:?}"
        );
    }
    let mut s = sheet(&[]);
    s.restyle(rect("A1"), |st| st.format = Format::Percent);
    s.enter(pos("A1"), "5");
    assert_eq!(
        shown(&s, "A1"),
        "5%",
        "a bare number in a percent cell is a percentage"
    );
    s.restyle(rect("B1"), |st| st.format = Format::Text);
    s.enter(pos("B1"), "00501");
    assert_eq!(
        shown(&s, "B1"),
        "00501",
        "a text cell keeps a zip code's zeros"
    );
}

#[test]
fn results_take_the_format_of_what_they_total() {
    let s = sheet(&[
        ("A1", "$10"),
        ("A2", "$30"),
        ("A3", "=SUM(A1:A2)"),
        ("A4", "=A3*10%"),
        ("A5", "=A1/A2"),
        ("A6", "=COUNT(A1:A2)"),
        ("B1", "2026-12-25"),
        ("B2", "=B1+7"),
        ("B3", "=B2-B1"),
    ]);
    assert_eq!(shown(&s, "A3"), "$40.00");
    assert_eq!(shown(&s, "A4"), "$4.00", "through another formula");
    assert_eq!(
        shown(&s, "A5"),
        "0.3333333333",
        "dollars over dollars is a ratio"
    );
    assert_eq!(shown(&s, "A6"), "2");
    assert_eq!(shown(&s, "B2"), "Jan 1, 2027");
    assert_eq!(shown(&s, "B3"), "7");
}

#[test]
fn circular_formulas_say_so_and_others_still_compute() {
    let s = sheet(&[
        ("A1", "=B1"),
        ("B1", "=C1+1"),
        ("C1", "=A1"),
        ("D1", "=D1"),
        ("E1", "=F1+G1"),
        ("F1", "=G1"),
        ("G1", "2"),
    ]);
    for p in ["A1", "B1", "C1", "D1"] {
        assert_eq!(shown(&s, p), "#CIRC!", "{p}");
    }
    assert_eq!(shown(&s, "E1"), "4", "two paths to one cell is not a loop");
}

#[test]
fn a_very_long_chain_of_formulas_computes() {
    let mut s = Sheet::default();
    s.enter(Pos::new(0, 0), "1");
    // Entered so that evaluation meets the far end first.
    for r in 1..20_000 {
        s.enter(Pos::new(0, r), &format!("=A{r}+1"));
    }
    s.enter(Pos::new(1, 0), "=A20000");
    assert_eq!(calc(&s).value(Pos::new(1, 0)), Value::Num(20_000.0));
    let nested = format!("={}1{}", "(".repeat(5000), ")".repeat(5000));
    let percents = format!("=1{}", "%".repeat(200_000));
    for absurd in [nested, percents] {
        assert_eq!(show(&absurd), "#ERROR!", "it is refused, not a crash");
    }
}

#[test]
fn copied_formulas_shift_only_relative_references() {
    let shift = |f: &str| parse::shift_input(f, 1, 2);
    assert_eq!(shift("=A1+$A1+A$1+$A$1"), "=B3+$A3+B$1+$A$1");
    assert_eq!(shift("=SUM(A1:B2, C:C, 3:3)"), "=SUM(B3:C4, D:D, 5:5)");
    assert_eq!(shift("=\"A1\"&LOG10(A1)"), "=\"A1\"&LOG10(B3)");
    assert_eq!(parse::shift_input("=A1+B5", -1, 0), "=#REF!+A5");
}

#[test]
fn formulas_follow_inserted_and_deleted_rows() {
    let base = sheet(&[
        ("A1", "1"),
        ("A2", "2"),
        ("A3", "3"),
        ("A4", "4"),
        ("C1", "=SUM(A1:A4)"),
        ("C2", "=A3"),
        ("C3", "=SUM($A$2:A3)"),
        ("C4", "=SUM(A:A)"),
    ]);
    let edited = |at, count| {
        let mut s = base.clone();
        s.splice(Splice {
            cols: false,
            at,
            count,
        });
        s
    };
    let s = edited(1, 2);
    assert_eq!(s.input(pos("C1")), "=SUM(A1:A6)");
    assert_eq!(s.input(pos("C4")), "=A5");
    assert_eq!(shown(&s, "C1"), "10");

    let s = edited(2, -1);
    assert_eq!(s.input(pos("C1")), "=SUM(A1:A3)");
    assert_eq!(s.input(pos("C2")), "=#REF!");
    assert_eq!(s.input(pos("C3")), "=SUM(A:A)", "row 4 moved up");
    assert_eq!(shown(&s, "C1"), "7");

    let s = edited(1, -2);
    assert_eq!(s.input(pos("C1")), "=SUM(A1:A2)");
    let mut s = base.clone();
    s.splice(Splice {
        cols: false,
        at: 0,
        count: -2,
    });
    assert_eq!(
        s.input(pos("C1")),
        "=SUM($A$1:A1)",
        "a range losing its first rows starts at the cut"
    );

    let mut s = base;
    s.set_width(2, 200.0);
    s.splice(Splice {
        cols: true,
        at: 0,
        count: 1,
    });
    assert_eq!(s.input(pos("D1")), "=SUM(B1:B4)");
    assert_eq!(s.width(3), 200.0);
}

#[test]
fn sorting_moves_whole_rows_and_leaves_headers_and_totals() {
    let mut s = sheet(&[
        ("A1", "Item"),
        ("B1", "Cost"),
        ("C1", "With tax"),
        ("A2", "Tent"),
        ("B2", "300"),
        ("C2", "=B2*2"),
        ("A3", "Stove"),
        ("B3", "45"),
        ("C3", "=B3*2"),
        ("A4", "Lamp"),
        ("B4", "120"),
        ("C4", "=B4*2"),
        ("A5", "Total"),
        ("B5", "=SUM(B2:B4)"),
    ]);
    s.header = true;
    let region = s.sort_region(pos("B3")).unwrap();
    assert_eq!(region, rect("A2:C4"));
    s.sort("Sheet 1", region, 1, false, calc(&s).values());
    let col = |c: &str| {
        (2..=5)
            .map(|r| shown(&s, &format!("{c}{r}")))
            .collect::<Vec<_>>()
    };
    assert_eq!(col("A"), ["Stove", "Lamp", "Tent", "Total"]);
    assert_eq!(col("B"), ["45", "120", "300", "465"]);
    assert_eq!(col("C")[..3], ["90", "240", "600"]);
}

#[test]
fn filling_continues_sequences() {
    let filled = |cells: &[(&str, &str)], src: &str, dst: &str| {
        let mut s = sheet(cells);
        s.fill(rect(src), rect(dst), &Hidden::default());
        rect(dst)
            .iter()
            .map(|p| calc(&s).display(&s, p))
            .collect::<Vec<_>>()
            .join(" ")
    };
    assert_eq!(filled(&[("A1", "5")], "A1", "A1:A3"), "5 5 5");
    assert_eq!(
        filled(&[("A1", "1"), ("A2", "3")], "A1:A2", "A1:A4"),
        "1 3 5 7"
    );
    assert_eq!(
        filled(&[("A3", "1"), ("A4", "3")], "A3:A4", "A1:A4"),
        "-3 -1 1 3",
        "upward"
    );
    assert_eq!(
        filled(&[("A1", "Week 9")], "A1", "A1:C1"),
        "Week 9 Week 10 Week 11"
    );
    assert_eq!(filled(&[("A1", "Nov")], "A1", "A1:C1"), "Nov Dec Jan");
    assert_eq!(
        filled(&[("A1", "2026-12-31")], "A1", "A1:A2"),
        "Dec 31, 2026 Jan 1, 2027"
    );
    assert_eq!(
        filled(&[("A1", "x"), ("A2", "y")], "A1:A2", "A1:A5"),
        "x y x y x"
    );
    assert_eq!(
        filled(&[("A1", "2"), ("A2", "3"), ("B1", "=A1*10")], "B1", "B1:B2"),
        "20 30"
    );
}

#[test]
fn delimited_text_round_trips() {
    let rows = vec![
        vec!["a".to_string(), "b,\"c\"".into()],
        vec!["line\nbreak".into(), String::new()],
    ];
    assert_eq!(
        delimited::read(&delimited::write(rows.clone(), ','), ','),
        rows
    );
    assert_eq!(
        delimited::read("1\t2\r\n3\t4\r\n", '\t'),
        [["1", "2"], ["3", "4"]]
    );
    assert_eq!(delimited::read("5\" pipe\tx", '\t'), [["5\" pipe", "x"]]);
}

#[test]
fn column_names_round_trip() {
    for (i, name) in [
        (0, "A"),
        (25, "Z"),
        (26, "AA"),
        (51, "AZ"),
        (52, "BA"),
        (701, "ZZ"),
    ] {
        assert_eq!(col_name(i), name);
        assert_eq!(refs::col_index(name), Some(i));
    }
}

mod several_sheets {
    use super::*;

    type Book<'a> = &'a [(&'a str, &'a [(&'a str, &'a str)])];

    /// What a cell shows on the first of several sheets.
    fn first(book: Book, p: &str) -> String {
        let grids: Vec<Sheet> = book.iter().map(|(_, cells)| sheet(cells)).collect();
        let named: Vec<(&str, &Sheet)> = (book.iter().zip(&grids))
            .map(|((name, _), grid)| (*name, grid))
            .collect();
        let mut c = Calc::default();
        c.run(&named, now());
        c.on(0).display(&grids[0], pos(p))
    }

    /// What a formula shows beside sheets of income, costs and odd names.
    fn read(formula: &str) -> String {
        first(
            &[
                ("Summary", &[("A1", formula), ("B2", "own")]),
                (
                    "Income",
                    &[
                        ("A1", "Name"),
                        ("B1", "Paid"),
                        ("A2", "Ann"),
                        ("B2", "$10"),
                        ("A3", "Bo"),
                        ("B3", "$32.50"),
                        ("C2", "=B2*2"),
                    ],
                ),
                ("Project Costs", &[("C5", "7"), ("C6", "")]),
                ("Q1", &[("A1", "from Q1")]),
                ("2026", &[("A1", "from 2026")]),
                ("Bob's", &[("A1", "from Bob")]),
                ("হিসাব", &[("A1", "from Bangla")]),
                ("TRUE", &[("A1", "from TRUE")]),
            ],
            "A1",
        )
    }

    #[test]
    fn formulas_read_other_sheets() {
        let wrong: Vec<_> = [
            ("=Income!B2", "$10.00"),
            ("=income!$B$2", "$10.00"),
            ("=SUM(Income!B2:B100)", "$42.50"),
            ("=SUM(Income!B:B)", "$42.50"),
            ("=Income!C2", "$20.00"),
            ("=Income!B3-Income!B2", "$22.50"),
            ("='Project Costs'!C5", "7"),
            ("=Q1!A1", "from Q1"),
            ("='Q1'!A1", "from Q1"),
            ("=2026!A1", "from 2026"),
            ("='Bob''s'!A1", "from Bob"),
            ("='হিসাব'!A1", "from Bangla"),
            ("=হিসাব!A1", "from Bangla"),
            ("='TRUE'!A1", "from TRUE"),
            ("=Summary!B2", "own"),
            ("=VLOOKUP(\"Bo\",Income!A:B,2,FALSE)", "$32.50"),
            ("=XLOOKUP(\"Ann\",Income!A2:A3,Income!B2:B3)", "$10.00"),
            ("=INDEX(Income!A1:B3,3,1)", "Bo"),
            ("=SUMIF(Income!A:A,\"Bo\",Income!B:B)", "$32.50"),
            ("=COUNTIFS(Income!A:A,\"Ann\",Income!B:B,\">5\")", "1"),
            ("=SUMPRODUCT(Income!B2:B3,Income!B2:B3)", "$1,156.25"),
            ("=ROW(Income!B7)", "7"),
            ("=Income!Z9", "0"),
            ("=Gone!A1", "#REF!"),
            ("=SUM(1,Gone!A1:A9)", "#REF!"),
            ("=COUNTIF(Gone!A:A,1)", "#REF!"),
            ("=IFERROR(Gone!A1,\"none\")", "none"),
            ("=\"Income!B2\"", "Income!B2"),
            ("=Income!", "#ERROR!"),
            ("=''!A1", "#ERROR!"),
            ("='Income!B2", "#ERROR!"),
            ("=Income!B2:Income!B3", "#ERROR!"),
        ]
        .into_iter()
        .map(|(f, want)| (f, read(f), want))
        .filter(|(_, got, want)| got != want)
        .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn blanks_are_counted_as_far_as_the_longest_sheet() {
        let long: &[(&str, &str)] = &[("A1", "x"), ("A9", "x")];
        let got = first(
            &[
                ("One", &[("B1", "=COUNTIFS(A:A,\"\",Two!A:A,\"\")")]),
                ("Two", long),
            ],
            "B1",
        );
        assert_eq!(got, "7");
    }

    #[test]
    fn a_circle_through_other_sheets_is_found() {
        let circle: Book = &[
            ("One", &[("A1", "=Two!A1"), ("B1", "=1+1")]),
            ("Two", &[("A1", "=Three!A1+1")]),
            ("Three", &[("A1", "=SUM(One!A1:A3)")]),
        ];
        assert_eq!(first(circle, "A1"), "#CIRC!");
        assert_eq!(first(circle, "B1"), "2");
    }

    #[test]
    fn a_long_chain_back_and_forth_is_followed() {
        let rows = 20_000;
        let (mut one, mut two) = (Sheet::default(), Sheet::default());
        one.enter(Pos::new(0, 0), "1");
        for r in 0..rows {
            let n = r + 1;
            two.enter(Pos::new(0, r), &format!("=One!A{n}+1"));
            one.enter(Pos::new(0, n), &format!("=Two!A{n}"));
        }
        let mut c = Calc::default();
        c.run(&[("One", &one), ("Two", &two)], now());
        let last = c.on(0).value(Pos::new(0, rows));
        assert_eq!(last, Value::Num(f64::from(rows) + 1.0));
    }

    #[test]
    fn names_are_quoted_when_they_could_be_misread() {
        for (name, written) in [
            ("Income", "Income"),
            ("Net_2026", "Net_2026"),
            ("Quarter1", "Quarter1"),
            ("Q1", "'Q1'"),
            ("Jan", "'Jan'"),
            ("2026", "'2026'"),
            ("true", "'true'"),
            ("Project Costs", "'Project Costs'"),
            ("Bob's", "'Bob''s'"),
            ("v1.5", "'v1.5'"),
            ("Été", "'Été'"),
            ("a!b", "'a!b'"),
        ] {
            assert_eq!(refs::quoted(name), written);
            let input = format!("={written}!$A1:B2");
            let (link, span) = parse::references(&input).remove(0);
            assert_eq!((link.sheet.as_deref(), span), (Some(name), 1..input.len()));
            assert_eq!(format!("={link}"), input);
        }
    }

    #[test]
    fn copies_shift_and_sorts_leave_other_sheets_cells_alone() {
        assert_eq!(
            parse::shift_input("=Income!A1+'My Costs'!$B$2", 1, 1),
            "=Income!B2+'My Costs'!$B$2"
        );
        assert_eq!(parse::shift_input("=Income!A1", 0, -1), "=#REF!");
        assert_eq!(
            parse::sort_input("=B2*Prices!A5+own!C2", 3, "Own"),
            "=B5*Prices!A5+'own'!C5"
        );
    }

    #[test]
    fn moved_formulas_go_on_reading_the_same_cells() {
        let carry = |f: &str| parse::carry_input(f, rect("A1:B2"), (2, 4), "From here", "To");
        assert_eq!(carry("=$A1+B2"), "=$C5+D6");
        assert_eq!(carry("=SUM(A1:B2)"), "=SUM(C5:D6)");
        assert_eq!(carry("=A1:A9+Z1"), "='From here'!A1:A9+'From here'!Z1");
        assert_eq!(carry("=To!A1+Else!A1"), "=A1+Else!A1");
    }
}

mod currencies {
    use super::*;
    use crate::engine::date::Order;
    use crate::engine::value::{Money, parse_literal};

    fn cell(s: &Sheet, p: &str) -> String {
        calc(s).display(s, pos(p))
    }

    fn money(code: &str) -> Format {
        Format::Currency(Money::from_code(code).unwrap())
    }

    #[test]
    fn typed_amounts_keep_their_currency() {
        for (typed, n, code, shown) in [
            ("$5", 5.0, "USD", "$5.00"),
            ("€1,200", 1200.0, "EUR", "€1,200.00"),
            ("-£3.5", -3.5, "GBP", "-£3.50"),
            ("£-3.5", -3.5, "GBP", "-£3.50"),
            ("৳ 1,000", 1000.0, "BDT", "৳1,000.00"),
            ("99 ₹", 99.0, "INR", "₹99.00"),
            ("¥1200", 1200.0, "JPY", "¥1,200"),
        ] {
            assert_eq!(
                parse_literal(typed),
                (Value::Num(n), money(code)),
                "{typed}"
            );
            let s = sheet(&[("A1", typed)]);
            assert_eq!(cell(&s, "A1"), shown);
        }
        for text in ["€", "€€5", "€5%", "€5€", "5$", "$5€", "€five", "'€5"] {
            assert!(matches!(parse_literal(text).0, Value::Text(_)), "{text}");
        }
    }

    #[test]
    fn results_keep_a_currency_only_when_it_is_the_only_one() {
        let far: Vec<(String, &str)> = (1..=20)
            .map(|r| (format!("D{r}"), if r == 20 { "$1" } else { "€1" }))
            .collect();
        let mut cells: Vec<(&str, &str)> = vec![
            ("A1", "€10"),
            ("A2", "€5"),
            ("B1", "$2"),
            ("C1", "3"),
            ("F1", "=SUM(A1:A2)"),
            ("F2", "=A1+B1"),
            ("F3", "=SUM(A1:B1)"),
            ("F4", "=A1*C1"),
            ("F5", "=C1*A1"),
            ("F6", "=A1/A2"),
            ("F7", "=A1/B1"),
            ("F8", "=IF(C1=3,A1,B1)"),
            ("F9", "=SUM(D1:D20)"),
            ("F10", "=PMT(0.01,12,A1)"),
            ("F11", "=PMT(0.01,12,C1)"),
            ("F12", "=SUMPRODUCT(A1:A2,A1:A2)"),
            ("F13", "=SUM(D1:D19)"),
        ];
        cells.extend(far.iter().map(|(p, v)| (p.as_str(), *v)));
        let s = sheet(&cells);
        for (p, shown) in [
            ("F1", "€15.00"),
            ("F2", "12"),
            ("F3", "12"),
            ("F4", "€30.00"),
            ("F5", "€30.00"),
            ("F6", "2"),
            ("F7", "5"),
            ("F8", "10"),
            ("F9", "20"),
            ("F10", "-€0.89"),
            ("F11", "-$0.27"),
            ("F12", "€125.00"),
            ("F13", "€19.00"),
        ] {
            assert_eq!(cell(&s, p), shown, "{p}");
        }
        let c = calc(&s);
        assert_eq!(
            c.summary(rect("A1:B1"), &Hidden::default()).format,
            Format::Auto
        );
        assert_eq!(
            c.summary(rect("A1:A2"), &Hidden::default()).format,
            money("EUR")
        );
        assert_eq!(c.summary(rect("A1:C1"), &Hidden::default()).sum, 15.0);
    }

    #[test]
    fn a_symbol_follows_what_is_typed_and_what_is_chosen() {
        let mut s = sheet(&[("A1", "$5"), ("A2", "=A1"), ("A3", "'$5")]);
        s.restyle(rect("A1:A3"), |st| st.format = money("EUR"));
        assert_eq!((s.input(pos("A1")), cell(&s, "A1")), ("€5", "€5.00".into()));
        assert_eq!((s.input(pos("A2")), s.input(pos("A3"))), ("=A1", "'$5"));
        s.enter(pos("A1"), "7");
        assert_eq!(cell(&s, "A1"), "€7.00");
        s.enter(pos("A1"), "£7");
        assert_eq!(cell(&s, "A1"), "£7.00");
        // An amount from before the app knew its currency.
        s.restyle(rect("A1"), |st| st.format = Format::Auto);
        assert_eq!(cell(&s, "A1"), "£7.00");
    }

    #[test]
    fn formats_are_saved_by_name() {
        for f in Format::all() {
            let json = serde_json::to_string(&f).unwrap();
            assert_eq!(serde_json::from_str::<Format>(&json).unwrap(), f);
        }
        let name = |f| serde_json::to_string(&f).unwrap();
        assert_eq!(name(Format::Currency(Money::DOLLAR)), "\"Currency\"");
        assert_eq!(name(money("BDT")), "\"Currency BDT\"");
        for bad in ["\"Currency USD\"", "\"Currency XXX\"", "\"currency\"", "1"] {
            assert!(serde_json::from_str::<Format>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn dates_typed_day_first_are_kept_year_first() {
        let mut s = Sheet::default();
        let at = pos("A1");
        s.enter_typed(at, "5/4/2026", Order::Day);
        assert_eq!(
            (s.input(at), cell(&s, "A1")),
            ("2026-04-05", "Apr 5, 2026".into())
        );
        s.enter_typed(at, "5/4/2026", Order::Month);
        assert_eq!(
            (s.input(at), cell(&s, "A1")),
            ("5/4/2026", "May 4, 2026".into())
        );
        s.restyle(rect("A1"), |st| st.format = Format::Text);
        s.enter_typed(at, "5/4/2026", Order::Day);
        assert_eq!(s.input(at), "5/4/2026");
    }
}
