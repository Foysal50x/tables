//! Tables to start from: a sheet to fill in and one that adds it up. A few lines in each show how
//! it works.

use rune::{PopupItem, PopupMenu, Tx};

use crate::app::{App, now_ms, now_serial};
use crate::engine::check::{Allow, Check};
use crate::engine::highlight::{Limit, Rule, Test};
use crate::engine::refs::MAX_ROWS;
use crate::engine::{Format, HAlign, Pos, Rect, Sheet, Tint, date};
use crate::samples::{area, build, head};
use crate::store::{Doc, NamedSheet, Selection};

/// What `App::command` calls each, and its name.
pub const ALL: [(&str, &str); 5] = [
    ("new-budget", "Budget"),
    ("new-expenses", "Expenses"),
    ("new-inventory", "Inventory"),
    ("new-project", "Project"),
    ("new-content", "Content Planner"),
];

/// The sheets of one, by name.
type Parts = Vec<(&'static str, Sheet)>;
/// A date so many days from today, as typed.
type Day<'a> = &'a dyn Fn(i32) -> String;

impl App {
    /// Starts a table from a template. False when none is called `id`.
    pub fn new_from(&mut self, id: &str, tx: &mut Tx) -> bool {
        let Some((_, name)) = ALL.iter().find(|t| t.0 == id) else {
            return false;
        };
        let doc = Doc::with_sheets(String::new(), (*name).into(), now_ms(), sheets(id));
        if self.may_hold(&doc) {
            self.new_doc(name, doc.sheets, tx);
        }
        true
    }
}

pub fn menu() -> PopupMenu {
    PopupMenu::new()
        .item(PopupItem::new("new", "Empty Table"))
        .separator()
        .items(ALL.map(|(id, name)| PopupItem::new(id, name)))
}

fn sheets(id: &str) -> Vec<NamedSheet> {
    // Near today, so nothing starts out overdue.
    let today = now_serial().floor();
    let day = |n: i32| {
        date::pattern(today + f64::from(n), "yyyy-mm-dd").expect("a day near today is a date")
    };
    let parts = match id {
        "new-budget" => budget(&day),
        "new-expenses" => expenses(&day),
        "new-inventory" => inventory(),
        "new-project" => project(&day),
        _ => content(&day),
    };
    let sheets = (1..).zip(parts).map(|(id, (name, grid))| {
        let mut sheet = NamedSheet::new(id, name.into(), grid);
        // Under the heading, where typing starts.
        sheet.select(Selection::cell(Pos::new(0, 1)));
        sheet
    });
    sheets.collect()
}

fn column(c: u32) -> Rect {
    area(c, 0, c, MAX_ROWS - 1)
}

fn one_of(c: u32, choices: &[&str]) -> Check {
    Check {
        range: column(c),
        allow: Allow::OneOf(choices.iter().map(|s| s.to_string()).collect()),
    }
}

fn dates(c: u32) -> Check {
    Check {
        range: column(c),
        allow: Allow::Date(String::new(), String::new()),
    }
}

/// Numbers from `from` up, or any for an empty one.
fn numbers(c: u32, from: &str) -> Check {
    Check {
        range: column(c),
        allow: Allow::Number(from.into(), String::new()),
    }
}

fn rule(c: u32, test: Test, fill: Tint, row: bool) -> Rule {
    Rule {
        range: column(c),
        test,
        fill,
        row,
    }
}

fn contains(text: &str) -> Test {
    Test::Contains(text.into())
}

/// Puts the headings of numbers and dates over them.
fn right(s: &mut Sheet, c0: u32, c1: u32) {
    s.restyle(area(c0, 0, c1, 0), |st| st.align = Some(HAlign::Right));
}

fn percent(s: &mut Sheet, r: Rect) {
    s.restyle(r, |st| {
        st.format = Format::Percent;
        st.decimals = Some(0);
    });
}

/// A sheet with a line for each of `names`, whose other cells `cells` gives for its row, and a
/// line of totals.
fn summary(
    headings: &[&str],
    names: &[&str],
    cells: impl Fn(usize) -> Vec<String>,
    totals: &[&str],
) -> Sheet {
    let lines: Vec<Vec<String>> = (names.iter().enumerate())
        .map(|(i, name)| {
            let mut line = vec![name.to_string()];
            line.extend(cells(i + 2));
            line
        })
        .collect();
    let lines: Vec<Vec<&str>> = (lines.iter())
        .map(|l| l.iter().map(String::as_str).collect())
        .collect();
    let mut rows = vec![headings];
    rows.extend(lines.iter().map(Vec::as_slice));
    rows.push(totals);
    let mut s = build(&rows, &[132.0]);
    let (cols, last) = (headings.len() as u32, names.len() as u32 + 1);
    head(&mut s, cols);
    right(&mut s, 1, cols - 1);
    s.restyle(area(0, last, cols - 1, last), |st| st.bold = true);
    s
}

fn budget(day: Day) -> Parts {
    let planned = [
        ("Home", 1200),
        ("Food", 450),
        ("Transport", 120),
        ("Health", 80),
        ("Fun", 100),
        ("Savings", 200),
        ("Other", 50),
    ];
    let kinds = planned.map(|(kind, _)| kind);
    let mut plan = summary(
        &["Category", "Budget", "Spent", "Left", "Used"],
        &kinds,
        |r| {
            vec![
                planned[r - 2].1.to_string(),
                format!("=SUMIF(Spending!B:B,A{r},Spending!D:D)"),
                format!("=B{r}-C{r}"),
                format!("=IF(B{r}=0,0,C{r}/B{r})"),
            ]
        },
        &[
            "Total",
            "=SUM(B2:B8)",
            "=SUM(C2:C8)",
            "=SUM(D2:D8)",
            "=IF(B9=0,0,C9/B9)",
        ],
    );
    percent(&mut plan, area(4, 1, 4, 8));
    let is_over = Test::Below(Limit::Value("0".into()));
    plan.set_rules(vec![rule(3, is_over, Tint::Red, false)]);
    let mut spending = build(
        &[
            &["Date", "Category", "What", "Amount"],
            &[&day(-2), "Home", "Rent", "1200"],
            &[&day(-1), "Food", "Groceries", "64.5"],
            &[&day(0), "Transport", "Bus pass", "40"],
        ],
        &[112.0, 120.0, 200.0, 100.0],
    );
    head(&mut spending, 4);
    right(&mut spending, 0, 0);
    right(&mut spending, 3, 3);
    spending.set_checks(vec![dates(0), one_of(1, &kinds), numbers(3, "")]);
    vec![("Budget", plan), ("Spending", spending)]
}

fn expenses(day: Day) -> Parts {
    let kinds = ["Travel", "Meals", "Office", "Software", "Other"];
    let mut list = build(
        &[
            &["Date", "Paid To", "Category", "Amount", "Paid Back"],
            &[&day(-6), "City Taxi", "Travel", "18", "Yes"],
            &[&day(-3), "Corner Café", "Meals", "24.5", "No"],
            &[&day(-1), "Paper Shop", "Office", "12", "No"],
        ],
        &[112.0, 180.0, 112.0, 100.0, 92.0],
    );
    head(&mut list, 5);
    right(&mut list, 0, 0);
    right(&mut list, 3, 3);
    list.set_checks(vec![
        dates(0),
        one_of(2, &kinds),
        numbers(3, ""),
        // Not checkboxes: a row typed below has none, but a list is for the whole column.
        one_of(4, &["Yes", "No"]),
    ]);
    let sums = summary(
        &["Category", "Expenses", "Amount", "Still Owed"],
        &kinds,
        |r| {
            vec![
                format!("=COUNTIF(Expenses!C:C,A{r})"),
                format!("=SUMIF(Expenses!C:C,A{r},Expenses!D:D)"),
                format!("=C{r}-SUMIFS(Expenses!D:D,Expenses!C:C,A{r},Expenses!E:E,\"Yes\")"),
            ]
        },
        &["Total", "=SUM(B2:B6)", "=SUM(C2:C6)", "=SUM(D2:D6)"],
    );
    vec![("Expenses", list), ("Summary", sums)]
}

fn inventory() -> Parts {
    let kinds = ["Material", "Product", "Packaging", "Other"];
    let mut items = build(
        &[
            &["Item", "Category", "In Stock", "Reorder Below", "Supplier"],
            &["Oak board", "Material", "24", "10", "North Timber"],
            &["Side table", "Product", "3", "5", "Workshop"],
            &["Box, large", "Packaging", "60", "25", "Box Depot"],
        ],
        &[180.0, 112.0, 92.0, 116.0, 150.0],
    );
    head(&mut items, 5);
    right(&mut items, 2, 3);
    let is_low = Test::Below(Limit::Column(3));
    items.set_rules(vec![rule(2, is_low, Tint::Yellow, true)]);
    items.set_checks(vec![one_of(1, &kinds), numbers(2, "0"), numbers(3, "0")]);
    let sums = summary(
        &["Category", "Items", "In Stock"],
        &kinds,
        |r| {
            vec![
                format!("=COUNTIF(Items!B:B,A{r})"),
                format!("=SUMIF(Items!B:B,A{r},Items!C:C)"),
            ]
        },
        &["Total", "=SUM(B2:B5)", "=SUM(C2:C5)"],
    );
    vec![("Items", items), ("Summary", sums)]
}

fn project(day: Day) -> Parts {
    let states = ["To Do", "Doing", "Done"];
    let mut tasks = build(
        &[
            &["Task", "Owner", "Status", "Start", "Due", "Notes"],
            &["Agree on the goal", "", "Done", &day(-7), &day(-3)],
            &["Write the plan", "", "Doing", &day(-2), &day(3)],
            &["First version", "", "To Do", &day(4), &day(14)],
        ],
        &[220.0, 112.0, 92.0, 112.0, 112.0, 200.0],
    );
    head(&mut tasks, 6);
    right(&mut tasks, 3, 4);
    // The first rule wins, so a finished task isn't overdue.
    tasks.set_rules(vec![
        rule(2, contains("Done"), Tint::Green, true),
        rule(4, Test::Overdue, Tint::Red, false),
        rule(2, contains("Doing"), Tint::Yellow, false),
    ]);
    tasks.set_checks(vec![one_of(2, &states), dates(3), dates(4)]);
    let mut sums = summary(
        &["Status", "Tasks", "Share"],
        &states,
        |r| {
            vec![
                format!("=COUNTIF(Tasks!C:C,A{r})"),
                format!("=IF(B$5=0,0,B{r}/B$5)"),
            ]
        },
        &["Total", "=SUM(B2:B4)"],
    );
    percent(&mut sums, area(2, 1, 2, 3));
    vec![("Tasks", tasks), ("Summary", sums)]
}

fn content(day: Day) -> Parts {
    let states = ["Idea", "Draft", "Ready", "Published"];
    let channels = ["Blog", "Newsletter", "Video", "Social"];
    let mut plan = build(
        &[
            &["Publish On", "Title", "Channel", "Status", "Owner", "Link"],
            &[&day(2), "What we are working on", "Blog", "Ready"],
            &[&day(7), "News of the month", "Newsletter", "Draft"],
            &[&day(14), "A look behind the scenes", "Video", "Idea"],
        ],
        &[112.0, 240.0, 112.0, 100.0, 112.0, 180.0],
    );
    head(&mut plan, 6);
    right(&mut plan, 0, 0);
    plan.set_rules(vec![
        rule(3, contains("Published"), Tint::Green, false),
        rule(3, contains("Ready"), Tint::Blue, false),
        rule(3, contains("Draft"), Tint::Yellow, false),
    ]);
    plan.set_checks(vec![dates(0), one_of(2, &channels), one_of(3, &states)]);
    let sums = summary(
        &["Channel", "Idea", "Draft", "Ready", "Published"],
        &channels,
        |r| {
            let count = |c| format!("=COUNTIFS(Content!C:C,A{r},Content!D:D,{c}$1)");
            ["B", "C", "D", "E"].map(count).to_vec()
        },
        &[
            "Total",
            "=SUM(B2:B5)",
            "=SUM(C2:C5)",
            "=SUM(D2:D5)",
            "=SUM(E2:E5)",
        ],
    );
    vec![("Content", plan), ("Summary", sums)]
}
