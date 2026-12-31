//! The app as a person uses it: real keys and pointer events against a window with no screen.

use rune::prefs::Prefs;
use rune::{Env, GesturePhase, Key, KeyEvent, Mods, Runtime, WheelEvent};

use crate::app::App;
use crate::engine::{Pos, Value};
use crate::store::{self, Doc, NamedSheet};

struct Window {
    rt: Runtime<App>,
}

fn pos(name: &str) -> Pos {
    let split = name.find(|c: char| c.is_ascii_digit()).unwrap();
    let col = name[..split]
        .bytes()
        .fold(0, |n, b| n * 26 + u32::from(b - b'A') + 1)
        - 1;
    Pos::new(col, name[split..].parse::<u32>().unwrap() - 1)
}

impl Window {
    fn open() -> Self {
        let app = crate::build(|| App::with(Prefs::memory()));
        let mut rt = app.headless_runtime((1180.0, 760.0), Env::new(false, 2.0));
        rt.use_clipboard(&rune::clipboard::memory());
        let mut w = Self { rt };
        w.frames(3);
        w
    }

    /// A window on a new, empty table.
    fn blank() -> Self {
        let mut w = Self::open();
        w.click("new");
        w
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.rt.frame(1.0 / 60.0);
        }
    }

    fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.frames(2);
    }

    /// The middle of a cell in the window, whether or not it holds anything.
    fn at(&self, name: &str) -> (f32, f32) {
        let p = pos(name);
        let app = &self.rt.state;
        let [vx, vy, ..] = app.viewport;
        let [sx, sy] = app.scroll.get();
        let left: f32 = (0..p.col).map(|c| app.sheet().width(c)).sum();
        let x = vx + crate::grid::GUTTER + left + app.sheet().width(p.col) / 2.0 - sx;
        (
            x,
            vy + crate::grid::HEAD_H + (p.row as f32 + 0.5) * crate::grid::ROW_H - sy,
        )
    }

    fn click_cell(&mut self, name: &str) {
        self.drag(self.at(name), self.at(name));
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.rt.pointer_move(from.0, from.1);
        self.rt.pointer_down(from.0, from.1);
        self.frames(1);
        if from != to {
            for i in 1..=4 {
                let t = i as f32 / 4.0;
                self.rt
                    .pointer_move(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
                self.frames(1);
            }
        }
        self.rt.pointer_up(to.0, to.1);
        // Long enough that the next press isn't a double click.
        self.frames(40);
    }

    /// A trackpad scroll over an element: fingers land, move by each step, and lift, then the
    /// system coasts. Browsers send only the movement.
    fn trackpad(&mut self, key: &str, steps: &[(f32, f32)], phases: bool) {
        let (x, y) = self.rt.find(key).unwrap();
        self.rt.pointer_move(x, y);
        let send = |w: &mut Self, dx, dy, phase, momentum| {
            let mut ev = WheelEvent::new(dx, dy);
            ev = ev.phase(phase).momentum(momentum).precise(true);
            (ev.x, ev.y) = (x, y);
            w.rt.wheel_event(ev);
            w.frames(1);
        };
        if phases {
            send(self, 0.0, 0.0, GesturePhase::Began, false);
        }
        for (dx, dy) in steps {
            send(self, *dx, *dy, GesturePhase::Moved, false);
        }
        if phases {
            send(self, 0.0, 0.0, GesturePhase::Ended, false);
            let (dx, dy) = *steps.last().unwrap();
            send(self, 0.0, 0.0, GesturePhase::Began, true);
            send(self, dx, dy, GesturePhase::Moved, true);
            send(self, 0.0, 0.0, GesturePhase::Ended, true);
        }
        self.frames(40);
    }

    fn press(&mut self, key: Key, mods: Mods) {
        let mut event = KeyEvent::from(key);
        event.mods = mods;
        self.rt.key(event);
        self.frames(1);
    }

    fn cmd(&mut self, c: char) {
        self.press(Key::Command(c), Mods::CMD);
    }

    /// Types text a character at a time; `\n` is Return and `\t` is Tab.
    fn keys(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                '\n' => self.press(Key::Enter, Mods::NONE),
                '\t' => self.press(Key::Tab, Mods::NONE),
                _ => self.press(Key::Text(c.to_string()), Mods::NONE),
            }
        }
    }

    /// A call from a local agent.
    #[cfg(unix)]
    fn agent(&mut self, tool: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
        let mut reply = Err("not run".into());
        self.rt
            .update(|app, tx| reply = crate::agent::call(app, tool, args, tx));
        self.frames(1);
        reply
    }

    fn input(&self, name: &str) -> &str {
        self.rt.state.sheet().input(pos(name))
    }

    fn shown(&self, name: &str) -> String {
        self.rt
            .state
            .calc()
            .display(self.rt.state.sheet(), pos(name))
    }

    fn selected(&self) -> String {
        self.rt.state.sel().rect().to_string()
    }
}

#[test]
fn a_table_fills_in_from_the_keyboard_alone() {
    let mut w = Window::blank();
    w.keys("Item\tCost\nTea\t$4.50\nCake\t$6\nTotal\t=sum(b2:b3\n");
    assert_eq!(w.input("B4"), "=SUM(B2:B3)");
    assert_eq!(w.shown("B4"), "$10.50");
    // Return went back to the column the row began in.
    assert_eq!(w.selected(), "A5");
}

#[test]
fn return_completes_the_usual_function_first() {
    for (typed, name) in [("=su", "SUM"), ("=co", "COUNT"), ("=sub", "SUBSTITUTE")] {
        let mut w = Window::blank();
        w.keys(typed);
        w.keys("\n");
        assert_eq!(w.rt.state.input.text, format!("={name}("));
    }
}

#[test]
fn pressing_cells_while_writing_a_formula_names_them() {
    let mut w = Window::blank();
    w.keys("2\n3\n4\n=sum(");
    w.drag(w.at("A1"), w.at("A3"));
    w.keys(")*");
    w.click_cell("A2");
    // Another press replaces the reference just written.
    w.click_cell("A3");
    w.keys("\n");
    assert_eq!(
        (w.input("A4"), w.shown("A4").as_str()),
        ("=SUM(A1:A3)*A3", "36")
    );
    // With no formula waiting for a cell, a press finishes the entry and selects.
    w.keys("5");
    w.click_cell("C2");
    assert_eq!((w.input("A5"), w.selected().as_str()), ("5", "C2"));
}

#[test]
fn escape_and_undo_give_back_what_was_there() {
    let mut w = Window::blank();
    w.keys("one\n");
    w.click_cell("A1");
    w.keys("two");
    w.press(Key::Escape, Mods::NONE);
    assert!(w.rt.find("table-budget").is_some());
    assert_eq!(w.input("A1"), "one");
    w.keys("two\n");
    w.cmd('z');
    assert_eq!(w.input("A1"), "one");
    w.press(
        Key::Command('z'),
        Mods {
            shift: true,
            ..Mods::CMD
        },
    );
    assert_eq!(w.input("A1"), "two");
}

#[test]
fn a_copied_formula_follows_its_new_place_and_a_cut_one_does_not() {
    let mut w = Window::blank();
    w.keys("1\t10\t=A1+$B$1\n2\n");
    w.click_cell("C1");
    w.cmd('c');
    w.click_cell("C2");
    w.cmd('v');
    w.frames(2);
    assert_eq!((w.input("C2"), w.shown("C2").as_str()), ("=A2+$B$1", "12"));
    w.cmd('x');
    w.click_cell("E5");
    w.cmd('v');
    w.frames(2);
    assert_eq!((w.input("C2"), w.input("E5")), ("", "=A2+$B$1"));
}

#[test]
fn values_paste_without_formulas_and_keep_the_look_of_where_they_go() {
    let mut w = Window::blank();
    w.keys("$2\t=A1*2\n");
    w.click_cell("D4");
    w.cmd('b');
    w.click_cell("B1");
    w.cmd('c');
    w.click_cell("D4");
    w.press(
        Key::Command('v'),
        Mods {
            shift: true,
            ..Mods::CMD
        },
    );
    w.frames(3);
    assert_eq!((w.input("D4"), w.shown("D4").as_str()), ("4", "$4.00"));
    assert!(w.rt.state.style().bold);
    // Values of cut cells are copied, and the cells still move when all of them is pasted.
    w.click_cell("B1");
    w.cmd('x');
    w.click_cell("D5");
    w.press(
        Key::Command('v'),
        Mods {
            shift: true,
            ..Mods::CMD
        },
    );
    w.frames(3);
    assert_eq!((w.input("D5"), w.input("B1")), ("4", "=A1*2"));
    w.click_cell("D6");
    w.cmd('v');
    w.frames(3);
    assert_eq!((w.input("D6"), w.input("B1")), ("=A1*2", ""));
}

#[test]
fn a_formula_from_another_app_pastes_as_text_among_values() {
    let mut w = Window::blank();
    w.rt.update(|app, tx| app.paste("=1+1\t$5", crate::app::Paste::Values, tx));
    w.frames(3);
    assert_eq!(
        (w.shown("A1").as_str(), w.shown("B1").as_str()),
        ("=1+1", "$5.00")
    );
}

#[test]
fn values_pasted_while_editing_go_in_the_cell_as_text() {
    let mut w = Window::blank();
    w.keys("7\n");
    w.click_cell("A1");
    w.cmd('c');
    w.click_cell("B2");
    w.keys("note ");
    w.press(
        Key::Command('v'),
        Mods {
            shift: true,
            ..Mods::CMD
        },
    );
    w.frames(3);
    w.keys("\n");
    assert_eq!((w.input("B2"), w.input("A1")), ("note 7", "7"));
}

#[test]
fn rows_paste_as_columns_with_formulas_that_follow() {
    let mut w = Window::blank();
    w.keys("Tea\t3\nMilk\t4\nAll\t=SUM(B1:B2)\n");
    w.drag(w.at("A1"), w.at("B3"));
    w.cmd('c');
    w.click_cell("D5");
    w.run("paste-turned");
    w.frames(3);
    assert_eq!((w.input("E5"), w.input("F6")), ("Milk", "=SUM(D6:E6)"));
    assert_eq!(
        (w.shown("F6").as_str(), w.selected()),
        ("7", "D5:F6".into())
    );
    w.cmd('z');
    assert_eq!((w.input("E5"), w.input("B3")), ("", "=SUM(B1:B2)"));
}

#[test]
fn rows_from_another_app_paste_as_cells() {
    let mut w = Window::blank();
    w.click_cell("B2");
    w.rt.paste("Name\tPaid\r\nSam\t$12\r\n");
    w.frames(2);
    assert_eq!(
        (
            w.input("B2"),
            w.input("C2"),
            w.input("B3"),
            w.shown("C3").as_str()
        ),
        ("Name", "Paid", "Sam", "$12.00")
    );
    assert_eq!(w.selected(), "B2:C3");
}

#[test]
fn checkboxes_toggle_with_space_and_a_press_on_the_box() {
    let mut w = Window::blank();
    w.keys("Milk\nEggs\nTea\n");
    w.drag(w.at("B1"), w.at("B3"));
    w.run("checkbox");
    assert_eq!(["B1", "B2", "B3"].map(|n| w.input(n)), ["FALSE"; 3]);
    // A press on the box toggles that one. One beside it only selects.
    w.click_cell("B2");
    assert_eq!(
        ["B1", "B2", "B3"].map(|n| w.input(n)),
        ["FALSE", "TRUE", "FALSE"]
    );
    let (x, y) = w.at("B3");
    w.drag((x - 40.0, y), (x - 40.0, y));
    assert_eq!((w.input("B3"), w.selected().as_str()), ("FALSE", "B3"));
    // Space makes all that are selected like the first one, in one step.
    w.drag(w.at("B1"), w.at("B3"));
    w.keys(" ");
    assert_eq!(["B1", "B2", "B3"].map(|n| w.input(n)), ["TRUE"; 3]);
    w.cmd('z');
    assert_eq!(
        ["B1", "B2", "B3"].map(|n| w.input(n)),
        ["FALSE", "TRUE", "FALSE"]
    );
    // Without a checkbox, Space is typed.
    w.click_cell("A4");
    w.keys(" x\n");
    assert_eq!(w.input("A4"), " x");
}

#[test]
fn a_formula_in_a_checkbox_is_never_written_over() {
    let mut w = Window::blank();
    w.keys("5\t=A1>3\n");
    w.click_cell("B1");
    w.run("checkbox");
    w.keys(" ");
    w.click_cell("B1");
    assert!(w.rt.state.editing.is_none());
    assert_eq!((w.input("B1"), w.shown("B1").as_str()), ("=A1>3", "TRUE"));
}

#[test]
fn dragging_the_fill_handle_continues_a_series() {
    let mut w = Window::blank();
    w.keys("10\n20\n");
    w.drag(w.at("A1"), w.at("A2"));
    let handle = w.rt.find("fill-handle").unwrap();
    w.drag(handle, w.at("A5"));
    assert_eq!(
        (w.shown("A3"), w.shown("A5"), w.shown("A6")),
        ("30".into(), "50".into(), String::new())
    );
    assert_eq!(w.selected(), "A1:A5");
    w.cmd('z');
    assert_eq!((w.input("A2"), w.input("A3")), ("20", ""));
}

#[test]
fn the_fill_handle_on_a_kept_header_row_drags_from_below_the_header() {
    let mut w = Window::blank();
    w.keys("Monday\n");
    w.rt.update(|app, tx| {
        app.command("header", tx);
    });
    w.frames(2);
    w.click_cell("A1");
    // The lower part of the dot, which hangs below the header over row 2.
    let (x, y) = w.rt.find("fill-handle").unwrap();
    w.drag((x, y + 4.0), w.at("A3"));
    assert_eq!(
        (w.shown("A2"), w.shown("A3")),
        ("Tuesday".into(), "Wednesday".into())
    );
}

#[test]
fn a_column_drags_wider_and_undoes_in_one_step() {
    let mut w = Window::blank();
    let before = w.rt.state.sheet().width(0);
    let (x, y) = w.rt.find("resize-0").unwrap();
    w.drag((x, y), (x + 60.0, y));
    assert_eq!(w.rt.state.sheet().width(0), before + 60.0);
    w.cmd('z');
    assert_eq!(w.rt.state.sheet().width(0), before);
}

#[test]
fn a_menu_command_and_a_colour_apply_to_the_whole_selection() {
    let mut w = Window::blank();
    w.keys("0.5\n0.25\n");
    w.drag(w.at("A1"), w.at("A2"));
    w.click("format");
    if rune::popup_menu_supported() {
        w.rt.resolve_popup(Some("percent")).unwrap();
    } else {
        w.click("menu-item-percent");
    }
    w.frames(2);
    assert_eq!((w.shown("A1"), w.shown("A2")), ("50%".into(), "25%".into()));
    w.click("fill-color");
    w.click("tint-Green");
    let fill = |n| w.rt.state.sheet().style(pos(n)).fill;
    assert_eq!(
        (fill("A1"), fill("A2"), fill("A3")),
        (
            Some(crate::engine::Tint::Green),
            Some(crate::engine::Tint::Green),
            None
        )
    );
}

#[test]
fn fills_come_in_shades_and_older_tailwind_fills_still_draw() {
    let mut w = Window::blank();
    w.keys("Sky\nSea\n");
    w.click_cell("A1");
    w.click("fill-color");
    assert!(w.rt.find("tint-Sky 400").is_none());
    w.click("tint-Deep Blue");
    assert_eq!(w.rt.state.popover, None);
    // The Light shade keeps the name tables saved before shades, so older versions still read it.
    w.click_cell("A2");
    w.click("fill-color");
    // No fill heads the gray column, which gives up its deepest gray for it.
    assert!(w.rt.find("tint-Deep Gray").is_none());
    w.click("tint-Pale Gray");
    assert_eq!(
        w.rt.state.sheet().style(pos("A2")).fill.unwrap().name(),
        "Pale Gray"
    );
    w.click("fill-color");
    w.click("tint-No Fill");
    assert_eq!(w.rt.state.sheet().style(pos("A2")).fill, None);
    w.click("fill-color");
    w.click("tint-Blue");

    let saved = store::Saved::of(w.rt.state.doc()).json();
    assert!(saved.contains(r#""fill":"Deep Blue""#), "{saved}");
    assert!(saved.contains(r#""fill":"Blue""#), "{saved}");
    let older = saved.replace(r#""fill":"Deep Blue""#, r#""fill":"Sky 400""#);
    let back = store::Saved::parse(&older).unwrap().sheets().remove(0).grid;
    let fill = back.style(pos("A1")).fill.unwrap();
    assert_eq!(fill.fixed(), Some(0x00BCFF));
    assert_eq!(String::from(fill), "Sky 400");
}

#[test]
fn selected_columns_sort_by_any_one_of_them() {
    let mut w = Window::blank();
    let rows = "Item\tCost\tTwice\tNote\n\
                Tent\t45\t=B2*2\tn1\n\
                Stove\t300\t=B3*2\tn2\n\
                Lamp\t120\t=B4*2\tn3\n\
                Total\t=SUM(B2:B4)\t\t";
    w.rt.update(|app, tx| {
        app.paste(rows, crate::app::Paste::All, tx);
        app.command("header", tx);
    });
    let column = |w: &Window, c: &str| {
        (1..=5)
            .map(|r| w.shown(&format!("{c}{r}")))
            .collect::<Vec<_>>()
    };
    let sort = |w: &mut Window, id: &str| {
        w.click("more");
        w.rt.resolve_popup(Some(id)).unwrap();
        w.frames(2);
    };
    // Whole columns, starting the drag in A.
    let (a, c) = (w.rt.find("col-0").unwrap(), w.rt.find("col-2").unwrap());
    w.drag(a, c);
    sort(&mut w, "sort-down:1");
    assert_eq!(column(&w, "A"), ["Item", "Stove", "Lamp", "Tent", "Total"]);
    assert_eq!(column(&w, "B"), ["Cost", "300", "120", "45", "465"]);
    assert_eq!(column(&w, "C")[1..4], ["600", "240", "90"]);
    // What isn't selected stays.
    assert_eq!(column(&w, "D")[1..4], ["n1", "n2", "n3"]);

    w.drag(w.at("A2"), w.at("C4"));
    sort(&mut w, "sort-up:1");
    assert_eq!(column(&w, "A")[1..4], ["Tent", "Lamp", "Stove"]);
    w.cmd('z');
    assert_eq!(column(&w, "A")[1..4], ["Stove", "Lamp", "Tent"]);
}

#[test]
fn a_far_cell_is_scrolled_to_and_drawn() {
    let mut w = Window::blank();
    for _ in 0..3 {
        w.press(Key::Down, Mods::CMD);
    }
    w.keys("end");
    w.press(Key::Tab, Mods::NONE);
    w.frames(3);
    let name = Pos::new(0, w.rt.state.sel().active.row).to_string();
    assert_eq!(w.input(&name), "end");
    let (_, y) = w.rt.find(&name).expect("the cell is on screen");
    assert!((100.0..760.0).contains(&y), "drawn at {y}");
    // The wheel brings the top back.
    let (x, y) = (700.0, 400.0);
    w.rt.pointer_move(x, y);
    for _ in 0..40 {
        w.rt.wheel(x, y, 2000.0);
        w.frames(1);
    }
    w.frames(60);
    w.click_cell("B2");
    assert_eq!(w.selected(), "B2");
}

#[test]
fn switching_tables_keeps_an_unfinished_entry_and_its_undo() {
    let mut w = Window::blank();
    w.keys("draft");
    w.click("table-budget");
    assert_eq!(w.rt.state.doc().title, "Monthly Budget");
    let id = w.rt.state.docs[0].id.clone();
    w.click(&format!("table-{id}"));
    assert_eq!(w.input("A1"), "draft");
    w.cmd('z');
    assert_eq!(w.input("A1"), "");
}

#[test]
fn renaming_updates_the_list_and_search_finds_it_by_its_cells() {
    let mut w = Window::blank();
    w.keys("quokka\n");
    w.click("title");
    w.keys("Zoo\n");
    assert_eq!(w.rt.state.docs[0].title, "Zoo");
    w.click("search");
    w.keys("quok");
    let found: Vec<&str> = w.rt.state.listed().map(|d| d.title.as_str()).collect();
    assert_eq!(found, ["Zoo"]);
}

#[test]
fn clicking_the_name_selects_it_and_a_second_click_places_the_caret() {
    let mut w = Window::open();
    assert_eq!(w.rt.state.doc().title, "Monthly Budget");
    w.click("title");
    w.keys("Trip");
    assert_eq!(w.rt.state.title.text, "Trip");
    // Inside the name already being edited, a click puts the caret among its letters.
    w.click("title");
    w.keys("s\n");
    let title = &w.rt.state.doc().title;
    assert_eq!(
        (title.len(), title.replacen('s', "", 1).as_str()),
        (5, "Trip")
    );
}

#[test]
fn a_long_name_gives_way_to_the_tools_in_the_narrowest_window() {
    let mut w = Window::open();
    w.click("title");
    w.keys("Kryptea Program and the Twelve Week Strength Plan\n");
    w.rt.set_viewport((720.0, 760.0), 2.0);
    w.frames(3);
    let rect = |key: &str| {
        let els = w.rt.elements();
        els.into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let (name, format) = (rect("title"), rect("format"));
    assert!(
        name[0] + name[2] < format[0],
        "{name:?} runs under {format:?}"
    );
}

#[test]
fn the_list_previews_what_formulas_in_the_first_column_show() {
    let mut w = Window::blank();
    w.keys("=C1\t\tBench press\n");
    let id = w.rt.state.docs[0].id.clone();
    let label = |w: &Window| {
        w.rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(&format!("table-{id}")))
            .and_then(|e| e.label)
            .unwrap()
    };
    assert_eq!(label(&w), "Untitled, Bench press");
    // Off screen, the table has no results of its own until it's opened.
    w.click("table-budget");
    assert_eq!(label(&w), "Untitled, Bench press");
}

#[test]
fn a_saved_table_opens_as_it_was() {
    let mut prefs = Prefs::memory();
    let mut w = Window::open();
    w.click_cell("C3");
    w.keys("$500\n");
    let doc = w.rt.state.doc();
    store::save(&mut prefs, doc);
    store::save_ids(&mut prefs, std::slice::from_ref(doc));
    let back: Vec<Doc> = store::load(&prefs).unwrap();
    assert_eq!((back.len(), back[0].title.as_str()), (1, "Monthly Budget"));
    assert!(back[0].sheet().grid == doc.sheet().grid);
}

#[test]
fn a_long_swipe_deletes_and_undo_puts_the_table_back() {
    for phases in [true, false] {
        let mut w = Window::open();
        let ids =
            |w: &Window| -> Vec<String> { w.rt.state.docs.iter().map(|d| d.id.clone()).collect() };
        let before = ids(&w);
        // Past the buttons, but not far enough to delete, which Notes takes about 3/4 of the row.
        w.trackpad("row-of-trip", &[(-40.0, 2.0); 4], phases);
        assert!(w.rt.state.swipe.is_open("trip") && ids(&w) == before);
        assert!(w.rt.take_haptics().is_empty());
        // Further, and the open table goes, with the next one opening in its place. A trackpad
        // taps once as the swipe gets far enough.
        w.trackpad("row-of-budget", &[(-60.0, 0.0); 4], phases);
        assert_eq!(w.rt.take_haptics().len(), 1);
        assert_eq!(ids(&w), ["trip", "mortgage", "books"]);
        assert_eq!(w.rt.state.doc().id, "trip");
        assert!(!w.rt.state.swipe.is_open("trip"));
        w.cmd('z');
        assert_eq!(ids(&w), before);
        assert_eq!(w.rt.state.doc().title, "Monthly Budget");
        // A press on an uncovered Delete still deletes too.
        w.trackpad("row-of-books", &[(-30.0, 0.0); 4], phases);
        w.click("Delete-books");
        assert_eq!(ids(&w), ["budget", "trip", "mortgage"]);
    }
}

#[test]
fn recently_deleted_keeps_tables_to_recover_or_delete_for_good() {
    let mut w = Window::open();
    for id in ["trip", "books"] {
        w.trackpad(&format!("row-of-{id}"), &[(-30.0, 0.0); 4], true);
        w.click(&format!("Delete-{id}"));
    }
    // An edit after deleting is what Undo takes back first.
    w.click_cell("A1");
    w.keys("x\n");
    w.cmd('z');
    assert!(w.rt.state.docs.iter().all(|d| d.id != "trip"));

    w.click("recently-deleted");
    let listed =
        |w: &Window| -> Vec<String> { w.rt.state.listed().map(|d| d.id.clone()).collect() };
    assert_eq!(listed(&w), ["books", "trip"]);
    assert!(w.rt.find("table-budget").is_none());
    // Here a long swipe only uncovers, since deleting is for good.
    w.trackpad("row-of-trip", &[(-60.0, 0.0); 4], true);
    assert!(w.rt.state.swipe.is_open("trip") && listed(&w).len() == 2);
    w.click("Recover-trip");
    assert_eq!(listed(&w), ["books"]);
    w.press(Key::Escape, Mods::NONE);
    assert!(w.rt.find("table-budget").is_some());
    let ids: Vec<&str> = w.rt.state.docs.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, ["budget", "trip", "mortgage"]);

    w.click("recently-deleted");
    w.trackpad("row-of-books", &[(-30.0, 0.0); 4], true);
    w.click("Delete-books");
    assert!(w.rt.state.deleted.is_empty() && !w.rt.state.showing_deleted);
    assert!(w.rt.find("recently-deleted").is_none());
    assert!(w.rt.state.prefs.get::<String>("table.books").is_none());
}

#[test]
fn a_deleted_table_is_kept_for_thirty_days() {
    let mut prefs = Prefs::memory();
    let now = 100 * store::KEEP_MS;
    let day = 86_400_000;
    let mut deleted = Vec::new();
    for (id, days) in [("old", 30), ("recent", 29)] {
        let doc = Doc::new(id.into(), id.into(), 0, Default::default());
        store::save(&mut prefs, &doc);
        deleted.push(store::Deleted {
            doc,
            at: now - days * day,
        });
    }
    store::save_deleted(&mut prefs, &deleted);
    let kept = store::load_deleted(&mut prefs, now);
    let kept: Vec<&str> = kept.iter().map(|d| d.doc.id.as_str()).collect();
    assert_eq!(kept, ["recent"]);
    assert!(prefs.get::<String>("table.old").is_none());
    assert_eq!(store::load_deleted(&mut prefs, now).len(), 1);
}

#[test]
fn a_small_swipe_a_scroll_or_a_press_leaves_the_list_closed() {
    let mut w = Window::open();
    w.trackpad("row-of-trip", &[(-3.0, 0.0); 5], true);
    assert!(!w.rt.state.swipe.is_open("trip"));
    w.trackpad("row-of-trip", &[(-20.0, -40.0); 5], true);
    assert!(!w.rt.state.swipe.is_open("trip"));
    w.trackpad("row-of-trip", &[(-30.0, 0.0); 4], true);
    // Pressing the uncovered row covers it again without opening the table.
    w.click("table-trip");
    assert!(!w.rt.state.swipe.is_open("trip"));
    assert_eq!(w.rt.state.doc().title, "Monthly Budget");
    // Swiping back closes it too.
    w.trackpad("row-of-trip", &[(-30.0, 0.0); 4], true);
    w.trackpad("row-of-trip", &[(30.0, 0.0); 4], true);
    assert!(!w.rt.state.swipe.is_open("trip"));
}

#[cfg(unix)]
mod agent {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_table_it_makes_waits_in_the_list_until_opened() {
        let mut w = Window::blank();
        w.keys("mine");
        let made = w
            .agent(
                "create_table",
                json!({"title": "Trip", "header": true, "rows": [
                    ["Item", "Each", "Count", "Total"],
                    ["Hotel", "$120", 3, "=b2*c2"],
                    ["Food", "$45.50", 4, "=b3*c3"],
                    ["Sum", null, null, "=sum(d2:d3"],
                ]}),
            )
            .unwrap();
        assert_eq!(made["results"]["D4"], "$542.00");
        // The person's half-typed cell is as they left it.
        assert_eq!(w.rt.state.input.text, "mine");
        assert_eq!(w.rt.state.docs[0].title, "Trip");
        assert_eq!(w.input("D4"), "");
        let id = &made["id"];
        assert!(w.agent("open_table", json!({"table": id})).is_err());

        w.press(Key::Enter, Mods::default());
        w.agent("open_table", json!({"table": id})).unwrap();
        assert_eq!(w.input("D4"), "=SUM(D2:D3)");
        let read = w
            .agent("read_table", json!({"table": id, "range": "B2:D2"}))
            .unwrap();
        assert_eq!(read["rows"], json!([["$120.00", "3", "$360.00"]]));
        assert_eq!(read["inputs"], json!({"B2": "$120", "D2": "=B2*C2"}));
    }

    #[test]
    fn its_edits_show_at_once_and_undo_one_call_at_a_time() {
        let mut w = Window::blank();
        let id = w.rt.state.doc().id.clone();
        w.agent("update_table", json!({"table": id, "title": "Live"}))
            .unwrap();
        w.agent(
            "write_cells",
            json!({"table": id, "start": "B2", "rows": [[1, true], [null, "=B2/0"]]}),
        )
        .unwrap();
        assert_eq!((w.shown("B2"), w.shown("C2")), ("1".into(), "TRUE".into()));
        assert_eq!(w.shown("C3"), "#DIV/0!");
        w.agent(
            "format_cells",
            json!({"table": id, "range": "B2:C2, D4", "fill": "Green", "bold": true}),
        )
        .unwrap();
        w.agent(
            "format_cells",
            json!({"table": id, "range": "B2", "fill": null}),
        )
        .unwrap();
        let style = |w: &Window, name| w.rt.state.sheet().style(pos(name));
        assert_eq!((style(&w, "B2").fill, style(&w, "B2").bold), (None, true));
        assert!(style(&w, "C2").fill.is_some());
        assert!(style(&w, "D4").bold && !style(&w, "C3").bold);

        w.cmd('z');
        w.cmd('z');
        assert!(!style(&w, "B2").bold && !style(&w, "D4").bold);
        w.cmd('z');
        assert_eq!(w.input("B2"), "");
        // A later save keeps the new name, which the title field must not put back.
        w.click("new");
        assert_eq!(w.rt.state.docs[1].title, "Live");
    }

    #[test]
    fn it_cannot_move_rows_under_a_cell_being_typed() {
        let mut w = Window::blank();
        let id = w.rt.state.doc().id.clone();
        w.agent(
            "update_table",
            json!({"table": id, "title": "Busy", "widths": {"B": 200}}),
        )
        .unwrap();
        assert_eq!(w.rt.state.sheet().width(1), 200.0);
        w.agent(
            "write_cells",
            json!({"table": id, "start": "A1", "rows": [[3], [1], [2], ["=SUM(A1:A3)"]]}),
        )
        .unwrap();
        w.click_cell("C1");
        w.keys("x");
        let insert = json!({"table": id, "at": "1", "count": 2});
        assert!(
            w.agent("insert_rows_or_columns", insert.clone())
                .unwrap_err()
                .contains("typing")
        );
        w.press(Key::Enter, Mods::default());
        assert_eq!(w.input("C1"), "x");

        w.agent("sort_rows", json!({"table": id, "column": "A"}))
            .unwrap();
        assert_eq!((w.input("A1"), w.input("A3")), ("1", "3"));
        assert_eq!(w.input("C3"), "x");
        w.agent("insert_rows_or_columns", insert).unwrap();
        assert_eq!(w.input("A6"), "=SUM(A3:A5)");
        w.agent("delete_rows_or_columns", json!({"table": id, "at": "B"}))
            .unwrap();
        assert_eq!(w.input("B5"), "x");
    }

    #[test]
    fn a_bad_call_says_what_is_wrong_and_changes_nothing() {
        let mut w = Window::blank();
        let id = w.rt.state.doc().id.clone();
        let before = w.rt.state.docs.len();
        for (tool, args, says) in [
            ("read_table", json!({"table": "Nope"}), "list_tables"),
            ("read_table", json!({"table": id, "range": "A1:"}), "range"),
            (
                "write_cells",
                json!({"table": id, "start": "ZZ99999", "rows": [["a"], ["b"], ["c"]]}),
                "past the last cell",
            ),
            (
                "format_cells",
                json!({"table": id, "range": "A2:ZZ100000", "bold": true}),
                "too many",
            ),
            (
                "format_cells",
                json!({"table": id, "range": "A1:J1000, A2001:J3000, A4001:J5000", "bold": true}),
                "too many",
            ),
            (
                "format_cells",
                json!({"table": id, "range": "A1, A3:", "bold": true}),
                "\"A3:\" isn’t a range",
            ),
            (
                "format_cells",
                json!({"table": id, "range": "A1", "colour": "Red"}),
                "colour",
            ),
            (
                "delete_rows_or_columns",
                json!({"table": id, "at": "0"}),
                "no row 0",
            ),
        ] {
            let error = w.agent(tool, args).unwrap_err();
            assert!(error.contains(says), "{tool}: {error}");
        }
        assert_eq!(w.rt.state.docs.len(), before);
        assert!(w.rt.state.sheet().cells().is_empty());
        assert!(w.rt.state.doc().undo.is_empty());
    }

    #[test]
    fn edits_to_a_table_off_screen_are_saved() {
        let dir = std::env::temp_dir().join(format!("tables-agent-{}", std::process::id()));
        let path = dir.join("prefs.json");
        let mut app = App::with(Prefs::at(&path));
        let (open, other) = (app.docs[0].id.clone(), app.docs[2].id.clone());
        let mut tx = rune::Tx::default();
        for (table, text) in [(&other, "theirs"), (&open, "ours")] {
            let args = json!({"table": table, "start": "H90", "rows": [[text]]});
            crate::agent::call(&mut app, "write_cells", args, &mut tx).unwrap();
        }
        assert_eq!(app.doc().id, open);
        app.save();
        let docs = store::load(&Prefs::at(&path)).unwrap();
        let input = |id: &str| {
            let doc = docs.iter().find(|d| d.id == id).unwrap();
            doc.sheet().grid.input(pos("H90")).to_string()
        };
        assert_eq!(
            (input(&other), input(&open)),
            ("theirs".into(), "ours".into())
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(unix)]
#[test]
fn a_press_connects_an_installed_app_and_another_disconnects_it() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let home = std::env::temp_dir().join(format!("tables-connect-{}", std::process::id()));
    std::fs::remove_dir_all(&home).ok();
    let plist = |app: &str, id: &str| {
        let dir = home.join("Applications").join(app).join("Contents");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Info.plist"), format!("<string>{id}</string>")).unwrap();
    };
    plist("Claude.app", "com.anthropic.claudefordesktop");
    plist("ChatGPT.app", "com.openai.chat");

    // A linked settings file that only its owner can read.
    let (settings, kept) = (
        home.join("Library/Application Support/Claude/claude_desktop_config.json"),
        home.join("dotfiles.json"),
    );
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&kept, "{}").unwrap();
    std::fs::set_permissions(&kept, PermissionsExt::from_mode(0o600)).unwrap();
    symlink(&kept, &settings).unwrap();

    let mut w = Window::open();
    let apps = vec![home.join("Applications")];
    let connect = crate::connect::Connect::new(home.clone(), apps, "/Apps/Tables".into());
    w.rt.update(|app, _| app.connect = connect);
    w.rt.update(|app, tx| {
        app.command("agents", tx);
    });
    w.frames(3);
    assert!(
        w.rt.find("connect-ChatGPT").is_none(),
        "the older app has no servers"
    );

    w.click("connect-Claude");
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&kept).unwrap()).unwrap();
    assert_eq!(
        saved["mcpServers"]["tables"],
        serde_json::json!({"command": "/Apps/Tables", "args": ["mcp"]})
    );
    assert!(settings.is_symlink());
    let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    w.frames(40);
    w.click("connect-Claude");
    assert!(!std::fs::read_to_string(&kept).unwrap().contains("Tables"));
    std::fs::remove_dir_all(&home).ok();
}

/// Tables exactly as Tables 0.2.0 wrote them.
const WRITTEN_BY_0_2_0: [&str; 6] = [
    include_str!("../fixtures/v0.2.0/books.table"),
    include_str!("../fixtures/v0.2.0/budget.table"),
    include_str!("../fixtures/v0.2.0/empty.table"),
    include_str!("../fixtures/v0.2.0/everything.table"),
    include_str!("../fixtures/v0.2.0/mortgage.table"),
    include_str!("../fixtures/v0.2.0/trip.table"),
];

/// Files that aren't tables this version can read.
const UNREADABLE: [&str; 21] = [
    include_str!("../fixtures/unreadable/cut-short.table"),
    include_str!("../fixtures/unreadable/empty-file.table"),
    include_str!("../fixtures/unreadable/newer.table"),
    include_str!("../fixtures/unreadable/newer-single.table"),
    include_str!("../fixtures/unreadable/last-sheet-id.table"),
    include_str!("../fixtures/unreadable/no-sheets.table"),
    include_str!("../fixtures/unreadable/same-sheet-twice.table"),
    include_str!("../fixtures/unreadable/rules-in-version-2.table"),
    include_str!("../fixtures/unreadable/backward-rule.table"),
    include_str!("../fixtures/unreadable/newer-rule.table"),
    include_str!("../fixtures/unreadable/filters-in-version-3.table"),
    include_str!("../fixtures/unreadable/two-filters-on-a-column.table"),
    include_str!("../fixtures/unreadable/frozen-in-version-4.table"),
    include_str!("../fixtures/unreadable/checks-in-version-5.table"),
    include_str!("../fixtures/unreadable/backward-check.table"),
    include_str!("../fixtures/unreadable/charts-in-version-6.table"),
    include_str!("../fixtures/unreadable/huge-chart.table"),
    include_str!("../fixtures/unreadable/merges-in-version-7.table"),
    include_str!("../fixtures/unreadable/merges-over-each-other.table"),
    include_str!("../fixtures/unreadable/scenarios-in-version-8.table"),
    include_str!("../fixtures/unreadable/scenario-missing-a-value.table"),
];

/// A table with several sheets, as written since there can be.
const SEVERAL: &str = include_str!("../fixtures/v2/trip.table");

#[test]
fn tables_from_0_2_0_are_saved_back_byte_for_byte() {
    for text in WRITTEN_BY_0_2_0 {
        let saved = store::Saved::parse(text).unwrap();
        let (title, modified) = (saved.title.clone(), saved.modified);
        let doc = Doc::with_sheets("id".into(), title, modified, saved.sheets());
        assert_eq!(store::Saved::of(&doc).json(), text);
    }
}

#[test]
fn a_table_that_cannot_be_read_is_kept_and_mentioned() {
    for text in UNREADABLE {
        let mut prefs = Prefs::memory();
        for (id, text) in [("good", WRITTEN_BY_0_2_0[0]), ("bad", text)] {
            prefs.set(&format!("table.{id}"), text).unwrap();
        }
        prefs.set("tables", "good bad").unwrap();
        let mut app = App::with(prefs);
        assert_eq!((app.docs.len(), app.unreadable), (1, 1));

        let mut tx = rune::Tx::default();
        app.new_doc(
            "Another",
            vec![NamedSheet::first(Default::default())],
            &mut tx,
        );
        app.delete_doc("good", &mut tx);
        app.settle(&mut tx);
        let ids: String = app.prefs.get("tables").unwrap();
        assert!(ids.split(' ').any(|id| id == "bad"), "{ids}");
        assert!(!ids.split(' ').any(|id| id == "good"), "{ids}");
        assert_eq!(app.prefs.get::<String>("table.bad").unwrap(), text);
    }
}

#[test]
fn a_new_table_never_takes_the_place_of_one_that_cannot_be_read() {
    let mut prefs = Prefs::memory();
    prefs.set("table.first", UNREADABLE[0]).unwrap();
    prefs.set("tables", "first").unwrap();
    let mut app = App::with(prefs);
    let mut tx = rune::Tx::default();
    app.change(&mut tx, |s| s.enter(Pos::new(0, 0), "mine"));
    app.settle(&mut tx);
    assert_eq!(
        app.prefs.get::<String>("table.first").unwrap(),
        UNREADABLE[0]
    );
}

#[test]
fn a_deleted_table_that_cannot_be_read_is_kept_its_full_time() {
    let mut prefs = Prefs::memory();
    let now = 100 * store::KEEP_MS;
    prefs.set("table.bad", UNREADABLE[2]).unwrap();
    prefs.set("deleted", &format!("bad:{}", now - 1)).unwrap();
    for _ in 0..2 {
        assert!(store::load_deleted(&mut prefs, now).is_empty());
        assert!(prefs.get::<String>("table.bad").is_some());
    }
    store::load_deleted(&mut prefs, now + store::KEEP_MS);
    assert!(prefs.get::<String>("table.bad").is_none());
    assert_eq!(prefs.get::<String>("deleted").unwrap(), "");
}

#[test]
fn the_fork_never_shares_data_or_updates_with_the_official_app() {
    assert_ne!(crate::app::APP_ID, "app.tables");
    let script = include_str!("../scripts/mac-app.sh");
    let id = format!(
        "<key>CFBundleIdentifier</key><string>{}</string>",
        crate::app::APP_ID
    );
    assert!(script.contains(&id));
    #[cfg(unix)]
    assert!(!std::hint::black_box(crate::update::ENABLED));
}

mod sheets {
    use super::*;

    impl Window {
        fn names(&self) -> Vec<String> {
            let sheets = &self.rt.state.doc().sheets;
            sheets.iter().map(|s| s.name.clone()).collect()
        }

        fn on_show(&self) -> String {
            self.rt.state.doc().sheet().name.clone()
        }

        fn tab(&self, name: &str) -> String {
            let sheets = &self.rt.state.doc().sheets;
            let sheet = sheets.iter().find(|s| s.name == name).unwrap();
            crate::sheets::tab_key(sheet.id)
        }

        fn show_tab(&mut self, name: &str) {
            let tab = self.tab(name);
            self.click(&tab);
            self.frames(40);
        }

        pub fn run(&mut self, command: &str) {
            self.rt.update(|app, tx| {
                app.command(command, tx);
            });
            self.frames(2);
        }

        /// A blank table with `Sheet 1`, `Sheet 2` and `Sheet 3`, each with its name in A1.
        fn three() -> Self {
            let mut w = Self::blank();
            w.keys("one\n");
            for text in ["two\n", "three\n"] {
                w.click("sheet-add");
                w.keys(text);
            }
            w
        }
    }

    #[test]
    fn several_sheets_are_saved_back_byte_for_byte_in_a_form_older_versions_refuse() {
        let saved = store::Saved::parse(SEVERAL).unwrap();
        let doc = Doc::of("id".into(), saved);
        assert_eq!(store::Saved::of(&doc).json(), SEVERAL);
        // 0.2.0 needs these three, so it can't take the first sheet for the whole table.
        let json: serde_json::Value = serde_json::from_str(SEVERAL).unwrap();
        for field in ["header", "widths", "cells"] {
            assert!(json.get(field).is_none());
        }
    }

    #[test]
    fn the_last_copy_with_a_single_sheet_is_kept_until_the_table_is_gone() {
        let mut prefs = Prefs::memory();
        prefs.set("table.t", WRITTEN_BY_0_2_0[0]).unwrap();
        prefs.set("tables", "t").unwrap();
        let mut app = App::with(prefs);
        let mut tx = rune::Tx::default();
        app.command("sheet-new", &mut tx);
        app.change(&mut tx, |s| s.enter(Pos::new(0, 0), "x"));
        app.settle(&mut tx);
        let get = |app: &App, key: &str| app.prefs.get::<String>(key);
        assert!(get(&app, "table.t").unwrap().starts_with("{\"version\":2"));
        assert_eq!(get(&app, "single.t").unwrap(), WRITTEN_BY_0_2_0[0]);
        app.delete_doc("t", &mut tx);
        app.purge("t", &mut tx);
        assert!(get(&app, "table.t").is_none() && get(&app, "single.t").is_none());
    }

    #[test]
    fn a_sheet_added_beside_the_highest_id_can_be_read_back() {
        let highest = i64::MAX.to_string();
        let text = SEVERAL.replace("1798000000001", &highest);
        let mut prefs = Prefs::memory();
        prefs.set("table.t", &text).unwrap();
        prefs.set("tables", "t").unwrap();
        let mut app = App::with(prefs);
        let mut tx = rune::Tx::default();
        for _ in 0..2 {
            app.command("sheet-new", &mut tx);
        }
        app.settle(&mut tx);
        let saved = app.prefs.get::<String>("table.t").unwrap();
        assert_eq!(store::Saved::parse(&saved).unwrap().sheets().len(), 4);
        let above = (i64::MAX as u64 + 1).to_string();
        assert!(store::Saved::parse(&text.replace(&highest, &above)).is_none());
    }

    #[test]
    fn sheets_and_their_cells_survive_a_restart() {
        let mut w = Window::three();
        w.rt.update(|app, tx| app.settle(tx));
        let prefs = std::mem::replace(&mut w.rt.state.prefs, Prefs::memory());
        let app = App::with(prefs);
        let kept: Vec<(&str, &str)> = (app.doc().sheets.iter())
            .map(|s| (s.name.as_str(), s.grid.input(pos("A1"))))
            .collect();
        assert_eq!(
            kept,
            [("Sheet 1", "one"), ("Sheet 2", "two"), ("Sheet 3", "three")]
        );
    }

    #[test]
    fn each_sheet_keeps_its_selection_and_scroll() {
        let mut w = Window::three();
        w.press(Key::PageDown, Mods::NONE);
        w.press(Key::PageDown, Mods::NONE);
        w.press(Key::PageDown, Mods::NONE);
        w.frames(20);
        let (sel, at) = (w.selected(), w.rt.state.scroll.get());
        assert!(at[1] > 0.0);
        w.show_tab("Sheet 1");
        assert_eq!((w.on_show().as_str(), w.input("A1")), ("Sheet 1", "one"));
        assert_eq!(w.rt.state.scroll.get(), [0.0, 0.0]);
        w.show_tab("Sheet 3");
        assert_eq!((w.selected(), w.rt.state.scroll.get()), (sel, at));
        // The grid really is scrolled there: a press lands on the cell it shows.
        let name = Pos::new(1, w.rt.state.sel().active.row).to_string();
        w.click_cell(&name);
        assert_eq!(w.selected(), name);
    }

    #[test]
    fn a_half_typed_cell_is_kept_in_its_own_sheet() {
        let mut w = Window::three();
        w.show_tab("Sheet 1");
        w.click_cell("B2");
        w.keys("mine");
        w.show_tab("Sheet 2");
        assert_eq!(w.input("B2"), "");
        w.press(
            Key::PageUp,
            Mods {
                ctrl: true,
                ..Mods::NONE
            },
        );
        assert_eq!((w.on_show().as_str(), w.input("B2")), ("Sheet 1", "mine"));
    }

    #[test]
    fn keys_step_through_sheets_and_around_the_ends() {
        let mut w = Window::three();
        let both = Mods {
            shift: true,
            ..Mods::CMD
        };
        w.press(Key::Command(']'), both);
        assert_eq!(w.on_show(), "Sheet 1");
        w.press(Key::Command('['), both);
        assert_eq!(w.on_show(), "Sheet 3");
        w.press(Key::Command('n'), both);
        assert_eq!(w.on_show(), "Sheet 4");
    }

    #[test]
    fn undo_shows_the_sheet_it_changes() {
        let mut w = Window::three();
        w.show_tab("Sheet 1");
        w.cmd('z');
        assert_eq!((w.on_show().as_str(), w.input("A1")), ("Sheet 3", ""));
        w.cmd('z');
        assert_eq!(w.names(), ["Sheet 1", "Sheet 2"]);
        assert_eq!((w.on_show().as_str(), w.input("A1")), ("Sheet 2", "two"));
        for _ in 0..2 {
            w.press(
                Key::Command('z'),
                Mods {
                    shift: true,
                    ..Mods::CMD
                },
            );
        }
        assert_eq!((w.on_show().as_str(), w.input("A1")), ("Sheet 3", "three"));
    }

    #[test]
    fn a_double_press_renames_and_a_name_in_use_is_refused() {
        let mut w = Window::three();
        let tab = w.tab("Sheet 2");
        w.click(&tab);
        w.click(&tab);
        assert!(w.rt.state.naming.is_some());
        w.keys("sheet 1\n");
        assert!(w.rt.state.naming.is_some());
        w.press(Key::Escape, Mods::NONE);
        assert_eq!(w.names()[1], "Sheet 2");

        w.run("sheet-rename");
        w.keys("Budget\n");
        assert_eq!(w.names(), ["Sheet 1", "Budget", "Sheet 3"]);
        assert!(w.rt.state.naming.is_none());
        // The keyboard is back with the grid.
        w.keys("typed\n");
        assert_eq!(w.on_show(), "Budget");
        w.cmd('z');
        w.cmd('z');
        assert_eq!(w.names()[1], "Sheet 2");
    }

    #[test]
    fn dragging_a_tab_moves_its_sheet() {
        let mut w = Window::three();
        let (from, to) = (w.tab("Sheet 1"), w.tab("Sheet 3"));
        let (from, to) = (w.rt.find(&from).unwrap(), w.rt.find(&to).unwrap());
        w.drag(from, to);
        assert_eq!(w.names(), ["Sheet 2", "Sheet 3", "Sheet 1"]);
        assert_eq!(w.on_show(), "Sheet 3");
        w.cmd('z');
        assert_eq!(w.names(), ["Sheet 1", "Sheet 2", "Sheet 3"]);
        // A plain press still works after a drag.
        w.show_tab("Sheet 2");
        assert_eq!(w.on_show(), "Sheet 2");
    }

    #[test]
    fn a_deleted_sheet_comes_back_whole_and_the_last_one_stays() {
        let mut w = Window::three();
        w.show_tab("Sheet 2");
        w.click_cell("A1");
        w.cmd('b');
        let id = w.rt.state.doc().sheet().id;
        w.run("sheet-delete");
        assert_eq!(w.names(), ["Sheet 1", "Sheet 3"]);
        assert_eq!(w.input("A1"), w.rt.state.sheet().input(pos("A1")));
        w.cmd('z');
        assert_eq!(w.names(), ["Sheet 1", "Sheet 2", "Sheet 3"]);
        assert_eq!((w.rt.state.doc().sheet().id, w.input("A1")), (id, "two"));
        assert!(w.rt.state.sheet().style(pos("A1")).bold);
        for _ in 0..5 {
            w.run("sheet-delete");
        }
        assert_eq!(w.names().len(), 1);
    }

    #[test]
    fn a_duplicate_is_a_sheet_of_its_own() {
        let mut w = Window::three();
        w.show_tab("Sheet 1");
        w.run("sheet-duplicate");
        assert_eq!(w.names(), ["Sheet 1", "Sheet 1 copy", "Sheet 2", "Sheet 3"]);
        w.click_cell("A1");
        w.keys("changed\n");
        w.show_tab("Sheet 1");
        assert_eq!(w.input("A1"), "one");
    }

    #[test]
    fn cut_cells_move_between_sheets_in_one_step() {
        let mut w = Window::three();
        w.show_tab("Sheet 1");
        w.click_cell("A1");
        w.cmd('x');
        w.show_tab("Sheet 2");
        w.click_cell("C3");
        w.cmd('v');
        w.frames(2);
        assert_eq!(w.input("C3"), "one");
        w.show_tab("Sheet 1");
        assert_eq!(w.input("A1"), "");
        w.cmd('z');
        assert_eq!((w.on_show().as_str(), w.input("C3")), ("Sheet 2", ""));
        w.show_tab("Sheet 1");
        assert_eq!(w.input("A1"), "one");
    }

    #[test]
    fn a_search_finds_what_is_on_any_sheet() {
        let mut w = Window::three();
        let id = w.rt.state.doc().id.clone();
        w.show_tab("Sheet 1");
        for q in ["three", "sheet 2"] {
            w.rt.state.search = rune::TextEdit::new(q);
            let found: Vec<&str> = w.rt.state.listed().map(|d| d.id.as_str()).collect();
            assert_eq!(found, [id.as_str()], "{q}");
        }
    }

    #[test]
    fn a_search_finds_results_on_any_sheet_and_goes_to_them() {
        let mut w = Window::three();
        w.show_tab("Sheet 2");
        w.click_cell("C12");
        w.keys("=1234*5\n");
        w.click_cell("C12");
        w.run("currency");
        w.show_tab("Sheet 1");
        w.run("new");
        w.click("search");
        w.keys("6,170.00");
        let of = |w: &Window| {
            let found: Vec<_> = w.rt.state.listed().collect();
            let [doc] = &found[..] else {
                panic!("{} tables", found.len())
            };
            w.rt.state.hits_in(doc, 9).0
        };
        let hits = of(&w);
        assert_eq!(hits.len(), 1);
        assert_eq!(
            (hits[0].pos.to_string().as_str(), hits[0].text.as_str()),
            ("C12", "$6,170.00")
        );
        w.keys("\n");
        assert_eq!(
            (w.on_show().as_str(), w.selected().as_str()),
            ("Sheet 2", "C12")
        );
        // What it shows is looked at again once it changes.
        w.keys("=1234*6\n");
        assert_eq!(w.rt.state.listed().count(), 0);
    }

    #[test]
    fn the_list_previews_the_first_sheet_whichever_is_shown() {
        let mut w = Window::three();
        let key = format!("table-{}", w.rt.state.doc().id);
        let els = w.rt.elements();
        let entry = els.into_iter().find(|e| e.key.as_deref() == Some(&key));
        assert_eq!(entry.unwrap().label.unwrap(), "Untitled, one");
        w.show_tab("Sheet 1");
        assert_eq!(w.input("A1"), "one");
    }

    #[test]
    fn many_tabs_leave_room_for_the_grid_and_the_shown_one_is_in_view() {
        let mut w = Window::blank();
        w.rt.set_viewport((720.0, 420.0), 2.0);
        for _ in 0..20 {
            w.click("sheet-add");
        }
        w.frames(60);
        let rect = |w: &Window, key: &str| {
            let els = w.rt.elements();
            let e = els.into_iter().find(|e| e.key.as_deref() == Some(key));
            e.unwrap().rect
        };
        let within = |w: &Window| {
            let (tab, view) = (rect(w, &w.tab(&w.on_show())), rect(w, "sheets-scroller"));
            tab[0] >= view[0] - 1.0 && tab[0] + tab[2] <= view[0] + view[2] + 1.0
        };
        assert!(within(&w));
        let list = rect(&w, "sheet-list");
        assert!(list[0] + list[2] <= 720.0);
        w.press(
            Key::PageDown,
            Mods {
                ctrl: true,
                ..Mods::NONE
            },
        );
        w.frames(60);
        assert_eq!(w.on_show(), "Sheet 1");
        assert!(within(&w));
    }

    /// `Sheet 1` reading `Sheet 2`, whose A1 to A3 are 1, 2 and 4.
    fn linked(formula: &str) -> Window {
        let mut w = Window::blank();
        w.click("sheet-add");
        w.keys("1\n2\n4\n");
        w.show_tab("Sheet 1");
        w.click_cell("A1");
        w.keys(&format!("{formula}\n"));
        w
    }

    #[test]
    fn an_edit_on_one_sheet_shows_in_formulas_on_another() {
        let mut w = linked("=sum('sheet 2'!a:a");
        assert_eq!(w.input("A1"), "=SUM('Sheet 2'!A:A)");
        assert_eq!(w.shown("A1"), "7");
        w.show_tab("Sheet 2");
        w.click_cell("A1");
        w.keys("10\n");
        w.show_tab("Sheet 1");
        assert_eq!(w.shown("A1"), "16");
        w.cmd('z');
        assert_eq!(w.on_show(), "Sheet 2");
        w.show_tab("Sheet 1");
        assert_eq!(w.shown("A1"), "7");
    }

    #[test]
    fn formulas_follow_a_renamed_and_a_moved_sheet() {
        let mut w = linked("='Sheet 2'!A3&\"'Sheet 2'!A3\"");
        w.show_tab("Sheet 2");
        w.run("sheet-rename");
        w.keys("Income\n");
        w.run("sheet-left");
        assert_eq!(w.names(), ["Income", "Sheet 1"]);
        w.show_tab("Sheet 1");
        assert_eq!(w.input("A1"), "=Income!A3&\"'Sheet 2'!A3\"");
        assert_eq!(w.shown("A1"), "4'Sheet 2'!A3");
        w.cmd('z');
        w.cmd('z');
        w.show_tab("Sheet 1");
        assert!(w.input("A1").starts_with("='Sheet 2'!A3"));
    }

    #[test]
    fn formulas_follow_rows_and_columns_edited_on_another_sheet() {
        let mut w = linked("=SUM('Sheet 2'!A2:A3)");
        w.show_tab("Sheet 2");
        w.click_cell("A1");
        w.run("row-above");
        w.run("col-left");
        w.show_tab("Sheet 1");
        assert_eq!(w.input("A1"), "=SUM('Sheet 2'!B3:B4)");
        assert_eq!(w.shown("A1"), "6");
        // Its own sheet's rows are not the ones it names.
        w.click_cell("A1");
        w.run("row-above");
        assert_eq!(w.input("A2"), "=SUM('Sheet 2'!B3:B4)");
        w.show_tab("Sheet 2");
        w.click_cell("B3");
        w.run("delete-cols");
        w.show_tab("Sheet 1");
        assert_eq!(
            (w.input("A2"), w.shown("A2")),
            ("=SUM(#REF!)", "#REF!".into())
        );
        w.cmd('z');
        w.show_tab("Sheet 1");
        assert_eq!(w.shown("A2"), "6");
    }

    #[test]
    fn a_deleted_sheet_breaks_its_formulas_until_it_is_back() {
        let mut w = linked("='Sheet 2'!A3");
        w.show_tab("Sheet 2");
        w.run("sheet-delete");
        assert_eq!((w.input("A1"), w.shown("A1")), ("=#REF!", "#REF!".into()));
        w.cmd('z');
        w.show_tab("Sheet 1");
        assert_eq!(
            (w.input("A1"), w.shown("A1")),
            ("='Sheet 2'!A3", "4".into())
        );
        // A formula for a sheet still to come waits for it.
        w.click_cell("B1");
        w.keys("=Later!A1\n");
        assert_eq!(
            (w.input("B1"), w.shown("B1")),
            ("=Later!A1", "#REF!".into())
        );
        w.run("sheet-new");
        w.keys("here\n");
        w.run("sheet-rename");
        w.keys("Later\n");
        w.show_tab("Sheet 1");
        assert_eq!(w.shown("B1"), "here");
    }

    #[test]
    fn cut_formulas_go_on_reading_the_sheet_they_left() {
        let mut w = Window::blank();
        w.keys("5\n6\n=A1+A2\n");
        w.click("sheet-add");
        w.show_tab("Sheet 1");
        w.drag(w.at("A2"), w.at("A3"));
        w.cmd('x');
        w.show_tab("Sheet 2");
        w.click_cell("B5");
        w.cmd('v');
        w.frames(2);
        assert_eq!(w.input("B6"), "='Sheet 1'!A1+B5");
        assert_eq!(w.shown("B6"), "11");
    }

    #[test]
    fn a_formula_points_at_another_sheets_cells() {
        for back in ["\n", "tab"] {
            let mut w = linked("x");
            w.click_cell("B2");
            w.keys("=SUM(");
            w.show_tab("Sheet 2");
            assert_eq!(w.on_show(), "Sheet 2");
            assert_eq!(w.rt.state.input.text, "=SUM(");
            w.drag(w.at("A1"), w.at("A3"));
            assert_eq!(w.rt.state.input.text, "=SUM('Sheet 2'!A1:A3");
            w.keys(")*");
            if back == "tab" {
                // Its own sheet's cells need no name, wherever the formula has been.
                w.show_tab("Sheet 1");
                w.click_cell("C2");
                assert_eq!(w.rt.state.input.text, "=SUM('Sheet 2'!A1:A3)*C2");
                w.keys("+");
            }
            w.keys("2\n");
            assert_eq!(w.on_show(), "Sheet 1");
            let want = if back == "tab" { "2" } else { "14" };
            assert_eq!(w.shown("B2"), want);
            assert_eq!(w.selected(), "B3");
            w.show_tab("Sheet 2");
            assert_eq!(w.input("B2"), "");
        }
    }

    #[test]
    fn leaving_a_formula_that_points_elsewhere_changes_nothing() {
        let mut w = linked("x");
        w.click_cell("B2");
        w.keys("=");
        w.show_tab("Sheet 2");
        w.click_cell("A2");
        w.press(Key::Escape, Mods::NONE);
        assert_eq!((w.on_show().as_str(), w.input("B2")), ("Sheet 1", ""));
        assert!(w.rt.state.editing.is_none());
        // Double-pressing a tab to rename it ends the entry on the sheet it began on.
        w.click_cell("B2");
        w.keys("=1+");
        let tab = w.tab("Sheet 2");
        w.click(&tab);
        w.click(&tab);
        let first = &w.rt.state.doc().sheets[0].grid;
        assert_eq!(first.input(pos("B2")), "=1+");
        w.keys("Named\n");
        assert_eq!(w.names(), ["Sheet 1", "Named"]);
    }

    #[test]
    fn a_press_that_ends_a_formula_from_another_sheet_does_nothing_more() {
        let mut w = linked("x");
        w.click_cell("B2");
        w.keys("=SUM(");
        w.show_tab("Sheet 2");
        w.click_cell("A3");
        w.keys(")");
        w.click_cell("D7");
        assert_eq!(
            (w.on_show().as_str(), w.shown("B2")),
            ("Sheet 1", "4".into())
        );
        assert_eq!(w.selected(), "B2");
    }

    #[test]
    fn functions_are_not_offered_for_a_cell_or_inside_quotes() {
        let mut w = linked("x");
        for (typed, offers) in [("=S", true), ("=Income!S", false), ("='My S", false)] {
            w.click_cell("C3");
            w.keys(typed);
            assert_eq!(!w.rt.state.completions().is_empty(), offers, "{typed}");
            w.press(Key::Escape, Mods::NONE);
        }
    }

    #[cfg(unix)]
    mod agents {
        use serde_json::{Value as Json, json};

        use super::*;

        impl Window {
            fn ask(&mut self, tool: &str, args: Json) -> Result<Json, String> {
                let mut reply = None;
                self.rt
                    .update(|app, tx| reply = Some(crate::agent::call(app, tool, args, tx)));
                self.frames(1);
                reply.unwrap()
            }
        }

        #[test]
        fn rows_are_found_on_any_sheet_by_what_they_show() {
            let mut w = Window::three();
            let id = w.rt.state.doc().id.clone();
            let other = w.rt.state.doc().sheets[1].id.to_string();
            for (sheet, rows) in [
                ("1", json!([["Tea", "$1200"], ["Milk", 3]])),
                (&*other, json!([["green TEA", "=1+1"]])),
            ] {
                let args = json!({"table": id, "sheet": sheet, "start": "A20", "rows": rows});
                w.ask("write_cells", args).unwrap();
            }
            let mut find = |mut args: Json| {
                args["table"] = json!(id);
                w.ask("find_cells", args)
            };
            let found = find(json!({"text": "tea"})).unwrap();
            assert_eq!(found["count"], 2);
            assert_eq!(found["rows"][0]["values"][1], "$1,200.00");
            assert_eq!(found["rows"][1]["sheet"]["id"], other);
            assert_eq!(found["rows"][1]["cells"], json!(["A20"]));
            let count = |found: Result<Json, String>| found.unwrap()["count"].clone();
            assert_eq!(
                count(find(json!({"text": "1,200", "sheet": "1", "range": "A:A"}))),
                0
            );
            assert_eq!(count(find(json!({"text": "=1+", "inputs": true}))), 1);
            assert!(find(json!({"text": "tea", "range": "A:A"})).is_err());
        }

        #[test]
        fn added_rows_go_below_a_list_and_look_like_it() {
            let mut w = Window::blank();
            let made = w.ask(
                "create_table",
                json!({"title": "Log", "header": true, "rows": [
                    ["Code", "Paid", null, "Other"],
                    ["'007", "$5", null, "x"],
                    [null, null, null, "longer"],
                ]}),
            );
            let id = made.unwrap()["id"].clone();
            let mut ask = |tool: &str, mut args: Json| {
                args["table"] = id.clone();
                w.ask(tool, args)
            };
            ask("format_cells", json!({"range": "A2", "format": "Text"})).unwrap();
            let rows = json!([["008", 7], ["009", "€2"]]);
            let added = ask("append_rows", json!({"rows": rows})).unwrap();
            assert_eq!(added["range"], "A3:B4");
            let read = ask("read_table", json!({"range": "A3:B4"})).unwrap();
            assert_eq!(read["rows"], json!([["008", "$7.00"], ["009", "€2.00"]]));
            // A short row makes no cells past its end, however many a longer one has.
            ask("append_rows", json!({"rows": [[], ["010", 1]]})).unwrap();
            let read = json!({"range": "A5:B6", "styles": true});
            let styles = ask("read_table", read).unwrap()["styles"].clone();
            assert!(styles["A5"].is_null() && !styles["A6"].is_null());
            // Nothing is put below a total, where it would be left out.
            ask("append_rows", json!({"rows": [[null, "=SUM(B2:B6)"]]})).unwrap();
            assert!(ask("append_rows", json!({"rows": [["011", 1]]})).is_err());
            assert!(ask("append_rows", json!({"rows": [[]]})).is_err());
            let beside = json!({"rows": [["y"]], "column": "D"});
            assert_eq!(ask("append_rows", beside).unwrap()["range"], "D4");
        }

        #[test]
        fn a_change_goes_to_the_sheet_named_while_another_is_on_screen() {
            let mut w = Window::three();
            let id = w.rt.state.doc().id.clone();
            let first = json!({"table": id, "sheet": "1", "start": "B1", "rows": [["=1+1"]]});
            let wrote = w.ask("write_cells", first).unwrap();
            assert_eq!(wrote["sheet"], json!({"id": "1", "name": "Sheet 1"}));
            assert_eq!(wrote["results"]["B1"], "2");
            assert_eq!((w.on_show().as_str(), w.input("B1")), ("Sheet 3", ""));
            let read = w.ask("read_table", json!({"table": id})).unwrap();
            assert_eq!(read["sheet"]["name"], "Sheet 1");
            assert_eq!(read["rows"], json!([["one", "2"]]));
            w.cmd('z');
            assert_eq!((w.on_show().as_str(), w.input("B1")), ("Sheet 1", ""));
        }

        #[test]
        fn formulas_read_other_sheets_and_errors_there_are_reported() {
            let mut w = linked("=SUM('Sheet 2'!A:A)");
            let id = w.rt.state.doc().id.clone();
            let two = w.rt.state.doc().sheets[1].id.to_string();
            let args =
                json!({"table": id, "sheet": "1", "start": "B1", "rows": [["='sheet 2'!a3*2"]]});
            let wrote = w.ask("write_cells", args).unwrap();
            assert_eq!(wrote["results"]["B1"], "8");
            let args = json!({"table": id, "sheet": two, "start": "A3", "rows": [["=1/0"]]});
            let wrote = w.ask("write_cells", args).unwrap();
            assert!(wrote["errors"]["A3"].is_string());
            let there = wrote["errors_on_other_sheets"].as_object().unwrap();
            assert_eq!(
                there.keys().collect::<Vec<_>>(),
                ["'Sheet 1'!A1", "'Sheet 1'!B1"]
            );
            w.cmd('z');
            // Off screen, results come from the whole table too.
            w.click("table-budget");
            let read = w.ask("read_table", json!({"table": id})).unwrap();
            assert_eq!(read["rows"], json!([["7", "8"]]));
            assert_eq!(read["inputs"]["B1"], "='Sheet 2'!A3*2");
            let args = json!({"table": id, "sheet": two, "name": "Data"});
            w.ask("rename_sheet", args).unwrap();
            let read = w.ask("read_table", json!({"table": id})).unwrap();
            assert_eq!(read["inputs"]["B1"], "=Data!A3*2");
        }

        #[test]
        fn a_range_naming_another_sheet_is_refused() {
            let mut w = linked("1");
            let id = w.rt.state.doc().id.clone();
            let read = |range: &str| json!({"table": id, "sheet": "1", "range": range});
            let mut ask = |range: &str| w.ask("read_table", read(range));
            assert!(ask("'Sheet 1'!A1:B2").is_ok());
            for range in ["'Sheet 2'!A1", "Gone!A1"] {
                assert!(ask(range).unwrap_err().contains("another sheet"));
            }
        }

        #[test]
        fn a_formula_being_typed_is_left_alone_while_it_points_elsewhere() {
            let mut w = linked("x");
            let id = w.rt.state.doc().id.clone();
            w.click_cell("B2");
            w.keys("=");
            w.show_tab("Sheet 2");
            let two = w.rt.state.doc().sheets[1].id.to_string();
            for (tool, args) in [
                ("delete_rows_or_columns", json!({"sheet": "1", "at": "1"})),
                ("insert_rows_or_columns", json!({"sheet": two, "at": "1"})),
                ("rename_sheet", json!({"sheet": two, "name": "New"})),
                ("open_sheet", json!({"sheet": "1"})),
            ] {
                let mut args = args;
                args["table"] = json!(id);
                assert!(w.ask(tool, args).unwrap_err().contains("typing"), "{tool}");
            }
            assert_eq!(w.rt.state.input.text, "=");
        }

        #[test]
        fn a_vague_or_wrong_sheet_changes_nothing() {
            let mut w = Window::three();
            let id = w.rt.state.doc().id.clone();
            let before = store::Saved::of(w.rt.state.doc()).json();
            for (tool, args, says) in [
                (
                    "write_cells",
                    json!({"start": "A1", "rows": [["x"]]}),
                    "Sheet 2",
                ),
                (
                    "format_cells",
                    json!({"range": "A1", "bold": true}),
                    "several sheets",
                ),
                (
                    "update_table",
                    json!({"title": "T", "header": true}),
                    "several sheets",
                ),
                ("sort_rows", json!({"column": "A"}), "several sheets"),
                (
                    "delete_rows_or_columns",
                    json!({"at": "1"}),
                    "several sheets",
                ),
                (
                    "write_cells",
                    json!({"sheet": "7", "start": "A1", "rows": [["x"]]}),
                    "no sheet",
                ),
                ("read_table", json!({"sheet": "7"}), "no sheet"),
                ("create_sheet", json!({"name": "SHEET 1"}), "already"),
                ("create_sheet", json!({"name": " "}), "needs a name"),
                ("create_sheet", json!({"name": "N", "row": []}), "row"),
                (
                    "rename_sheet",
                    json!({"sheet": "1", "name": "Sheet 2"}),
                    "already",
                ),
                ("move_sheet", json!({"sheet": "1", "position": 4}), "1 to 3"),
                ("open_sheet", json!({"sheet": "Sheet 1"}), "no sheet"),
                ("delete_sheet", json!({"sheet": "1"}), "no tool"),
            ] {
                let mut args = args;
                args["table"] = json!(id);
                let error = w.ask(tool, args).unwrap_err();
                assert!(error.contains(says), "{tool}: {error}");
            }
            assert_eq!(store::Saved::of(w.rt.state.doc()).json(), before);
        }

        #[test]
        fn sheets_can_be_made_named_moved_copied_and_shown_one_step_each() {
            let mut w = Window::blank();
            let id = w.rt.state.doc().id.clone();
            let args = json!({"table": id, "name": "Food", "rows": [["Rice"], ["=1/0"]]});
            let made = w.ask("create_sheet", args).unwrap();
            assert_eq!(w.on_show(), "Sheet 1");
            assert!(made["errors"]["A2"].is_string());
            let food = made["sheet"]["id"].clone();
            let on = |more: Json| {
                let mut args = json!({"table": id, "sheet": food});
                args.as_object_mut()
                    .unwrap()
                    .extend(more.as_object().unwrap().clone());
                args
            };
            w.ask("rename_sheet", on(json!({"name": "Meals"}))).unwrap();
            w.ask("duplicate_sheet", on(json!({}))).unwrap();
            let moved = w.ask("move_sheet", on(json!({"position": 1}))).unwrap();
            assert_eq!(moved["sheets"][0]["id"], food);
            assert_eq!(w.names(), ["Meals", "Sheet 1", "Meals copy"]);
            assert_eq!(w.on_show(), "Sheet 1");
            w.ask("open_sheet", on(json!({}))).unwrap();
            assert_eq!((w.on_show().as_str(), w.input("A1")), ("Meals", "Rice"));
            for left in [3, 2, 2, 1] {
                w.cmd('z');
                assert_eq!(w.names().len(), left);
            }
        }

        #[test]
        fn a_table_updated_in_several_ways_is_undone_in_one_step() {
            let mut w = Window::blank();
            let id = w.rt.state.doc().id.clone();
            let args = json!({"table": id, "title": "Plan", "header": true, "widths": {"A": 200}});
            w.ask("update_table", args).unwrap();
            assert_eq!(w.rt.state.title.text, "Plan");
            w.cmd('z');
            let app = &w.rt.state;
            assert_eq!(
                (app.doc().title.as_str(), app.title.text.as_str()),
                ("", "")
            );
            assert!(!app.sheet().header && app.doc().undo.is_empty());
        }
    }
}

/// Prints how long everyday work takes on repeatable sheets. See docs/baseline.md.
#[test]
#[ignore = "a measurement, run by hand"]
fn measure() {
    use std::time::Instant;

    use crate::engine::{Calc, Sheet};

    let time = |what: &str, f: &mut dyn FnMut()| {
        f();
        let mut ms: Vec<f64> = (0..21)
            .map(|_| {
                let start = Instant::now();
                f();
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!("{what}: median {:.2} ms, slowest {:.2} ms", ms[10], ms[20]);
    };
    for rows in [200, 2_000, 10_000] {
        let mut sheet = Sheet::default();
        for r in 0..rows {
            let n = r + 1;
            let total = if r == 0 {
                "=C1".into()
            } else {
                format!("=D{r}+C{n}")
            };
            for (c, input) in [n.to_string(), "$2.50".into(), format!("=A{n}*B{n}"), total]
                .iter()
                .enumerate()
            {
                sheet.enter(Pos::new(c as u32, r), input);
            }
        }
        let doc = Doc::new("m".into(), "Measured".into(), 0, sheet);
        let json = store::Saved::of(&doc).json();
        println!("{rows} rows, {} cells, {} bytes", rows * 4, json.len());
        let mut calc = Calc::default();
        time("  recalculate", &mut || calc.run(&doc.book(), 46_000.0));
        time("  write", &mut || {
            std::hint::black_box(store::Saved::of(&doc).json());
        });
        time("  read", &mut || {
            std::hint::black_box(store::Saved::parse(&json).unwrap().sheets());
        });
        let grid = &doc.sheet().grid;
        let names = ["One", "Two", "Three", "Four", "Five"];
        let five = names.map(|name| (name, grid));
        time("  recalculate five such sheets", &mut || {
            calc.run(&five, 46_000.0)
        });
    }
    let mut w = Window::blank();
    let rows: Vec<String> = (0..10_000)
        .map(|r| format!("tea {r}\t{r}\t$5\tx"))
        .collect();
    w.rt.paste(rows.join("\n"));
    w.frames(2);
    w.cmd('f');
    w.keys("5");
    time("find in 40,000 cells", &mut || {
        std::hint::black_box(w.rt.state.hits());
    });
    time("open the app on its samples", &mut || {
        std::hint::black_box(App::with(Prefs::memory()));
    });
    let mut csv = String::from("Id,Name,Due,Paid\n");
    for r in 0..100_000 - 1 {
        csv += &format!(
            "{r:06},Name {r},{}/4/2026,\"1,{:03}.50\"\n",
            r % 28 + 1,
            r % 1000
        );
    }
    let order = crate::engine::date::Order::Month;
    let plan = || crate::engine::import::Plan::new(csv.as_bytes(), order).unwrap();
    println!("CSV of 100,000 rows, {} bytes", csv.len());
    time("read and look", &mut || drop(plan()));
    let plan = plan();
    time("make the sheet", &mut || drop(plan.sheet(usize::MAX)));
    let sheet = plan.sheet(usize::MAX);
    let mut calc = crate::engine::Calc::default();
    calc.run(&[("", &sheet)], 46_000.0);
    {
        use crate::engine::highlight::{Limit, Marks, Rule, Test};
        use crate::engine::{Rect, Tint};
        for (what, test) in [
            ("above", Test::Above(Limit::Value("500".into()))),
            ("contains", Test::Contains("99".into())),
            ("duplicates", Test::Duplicate),
        ] {
            let mut sheet = sheet.clone();
            sheet.set_rules(vec![Rule {
                range: Rect::new(Pos::new(0, 0), Pos::new(3, 99_999)),
                test,
                fill: Tint::Red,
                row: false,
            }]);
            time(&format!("highlight {what} in 400,000 cells"), &mut || {
                std::hint::black_box(Marks::new(&sheet, calc.on(0), 46_000.0));
            });
        }
    }
    {
        use crate::engine::clean::{self, Work};
        use crate::engine::{Rect, clean::split};
        let all = Rect::new(Pos::new(0, 0), Pos::new(3, 99_999));
        time("look for spaces in 400,000 cells", &mut || {
            drop(clean::trim(&sheet, calc.on(0), all));
        });
        time("look for repeated rows in 100,000", &mut || {
            drop(clean::repeats(&sheet, calc.on(0), all));
        });
        time("look at splitting 100,000 cells", &mut || {
            drop(split(&sheet, calc.on(0), 1, ' '));
        });
        let paid = Rect::new(Pos::new(3, 0), Pos::new(3, 99_999));
        let Work::Rows(gone) = clean::repeats(&sheet, calc.on(0), paid).work else {
            unreachable!()
        };
        time(&format!("remove {} rows", gone.count()), &mut || {
            sheet.clone().remove_rows(&gone);
        });
    }
    let mut plan = plan;
    time("find them all in a sheet that has them", &mut || {
        let a = crate::engine::append::Append::new(&mut plan, &sheet, calc.on(0));
        assert_eq!(a.known, 99_999);
    });
}

mod find {
    use super::*;

    const SHIFT: Mods = Mods {
        shift: true,
        ..Mods::NONE
    };

    fn finding(cells: &str, query: &str) -> Window {
        let mut w = Window::blank();
        w.keys(cells);
        w.click_cell("A1");
        w.cmd('f');
        w.keys(query);
        w.frames(2);
        w
    }

    impl Window {
        fn status(&self) -> String {
            self.rt.state.find_status()
        }
    }

    #[test]
    fn a_half_typed_entry_is_finished_before_replacing() {
        for button in ["replace-one", "replace-all"] {
            let mut w = finding("tea\nx\n", "tea");
            w.click("find-with");
            w.keys("chai");
            w.click_cell("A1");
            w.keys("tea cake");
            w.click(button);
            assert!(w.rt.state.editing.is_none());
            assert_eq!(w.input("A1"), "chai cake", "{button}");
            w.click_cell("C3");
            assert_eq!(w.input("A1"), "chai cake", "{button}");
        }
    }

    #[test]
    fn text_does_not_become_a_formula_with_formulas_on_either() {
        let mut w = finding("x=1+1\n", "x");
        w.click("find-formulas");
        w.click("replace-all");
        assert_eq!(w.shown("A1"), "=1+1");
    }

    #[test]
    fn replace_goes_past_a_result_it_cannot_change() {
        let mut w = finding("=\"tea\"\ntea\n", "tea");
        w.click("replace-one");
        assert_eq!(w.selected(), "A2");
        assert!(w.status().contains("Formulas"));
        w.click("replace-one");
        assert_eq!((w.input("A1"), w.input("A2")), ("=\"tea\"", ""));
    }

    #[test]
    fn what_was_replaced_is_said_only_on_its_sheet() {
        let mut w = Window::blank();
        w.click("sheet-add");
        w.keys("tea\n");
        w.cmd('f');
        w.keys("tea");
        w.click("replace-all");
        assert_eq!(w.status(), "Replaced in 1 cell");
        w.press(
            Key::PageUp,
            Mods {
                ctrl: true,
                ..Mods::NONE
            },
        );
        assert_eq!(w.status(), "No matches");
    }

    #[test]
    fn matches_are_visited_row_by_row_and_round_again() {
        let mut w = finding("x\ttea\nTea\t5\nx\tSteak\n", "TEA");
        assert_eq!(w.status(), "3 matches");
        for hit in ["B1", "A2", "B3"] {
            assert!(w.rt.find(&format!("hit-{hit}")).is_some(), "{hit}");
        }
        assert!(w.rt.find("hit-A1").is_none());
        for (at, status) in [
            ("B1", "1 of 3"),
            ("A2", "2 of 3"),
            ("B3", "3 of 3"),
            ("B1", "1 of 3"),
        ] {
            w.keys("\n");
            assert_eq!((w.selected().as_str(), w.status().as_str()), (at, status));
        }
        w.press(Key::Enter, SHIFT);
        assert_eq!(w.selected(), "B3");
        w.click("find-previous");
        assert_eq!(w.selected(), "A2");
        w.cmd('g');
        assert_eq!(w.selected(), "B3");
        w.press(Key::Escape, Mods::NONE);
        w.frames(2);
        assert!(w.rt.find("find-bar").is_none() && w.rt.find("hit-B1").is_none());
        // The keyboard is the grid's again.
        w.keys("z\n");
        assert_eq!(w.input("B3"), "z");
    }

    #[test]
    fn what_cells_show_and_what_was_typed_are_searched_apart() {
        let mut w = finding("$1200\n=A1*2\n", "2,400");
        assert_eq!(w.status(), "1 match");
        w.click("find-formulas");
        assert_eq!(w.status(), "No matches");
        w.click("find-query");
        w.cmd('a');
        w.keys("a1");
        assert_eq!(w.status(), "1 match");
    }

    #[test]
    fn replace_all_is_one_undo_step_and_leaves_results_alone() {
        let mut w = finding("tea\nTea cake\n=A1&\" pot\"\ncoffee\n", "tea");
        w.click("find-with");
        w.keys("chai");
        w.click("replace-all");
        assert_eq!((w.input("A1"), w.input("A2")), ("chai", "chai cake"));
        assert_eq!(w.input("A3"), "=A1&\" pot\"");
        assert_eq!(w.status(), "Replaced in 2 cells. 1 shows a result");
        w.press(Key::Escape, Mods::NONE);
        w.cmd('z');
        assert_eq!((w.input("A1"), w.input("A2")), ("tea", "Tea cake"));
        w.cmd('f');
        assert_eq!(w.status(), "1 of 3");
    }

    #[test]
    fn replacing_one_at_a_time_moves_on() {
        let mut w = finding("tea\nx\ntea\n", "tea");
        w.click("find-with");
        w.keys("a\n");
        assert_eq!((w.input("A1"), w.input("A3")), ("a", "tea"));
        assert_eq!(w.selected(), "A3");
        w.keys("\n");
        assert_eq!((w.input("A3"), w.status().as_str()), ("a", "No matches"));
    }

    #[test]
    fn formulas_change_only_when_asked_and_are_tidied() {
        let mut w = finding("1\n2\n=SUM(A1:A1)\n", "a1)");
        w.click("find-with");
        w.keys("a2)");
        w.click("replace-all");
        assert_eq!(w.input("A3"), "=SUM(A1:A1)");
        w.click("find-formulas");
        w.click("replace-all");
        assert_eq!((w.input("A3"), w.shown("A3")), ("=SUM(A1:A2)", "3".into()));
    }

    #[test]
    fn text_does_not_become_a_formula() {
        let mut w = finding("x=1+1\n", "x");
        w.click("replace-all");
        assert_eq!((w.input("A1"), w.shown("A1")), ("'=1+1", "=1+1".into()));
    }

    #[test]
    fn a_result_that_cannot_be_replaced_says_so() {
        let mut w = finding("=\"tea\"\n", "tea");
        w.click("replace-one");
        assert_eq!(w.input("A1"), "=\"tea\"");
        assert!(w.status().contains("Formulas"));
    }

    #[test]
    fn opening_find_keeps_what_was_being_typed() {
        let mut w = Window::blank();
        w.keys("half");
        w.cmd('f');
        assert_eq!(w.input("A1"), "half");
        w.keys("x");
        assert_eq!(w.rt.state.finder.query.text, "x");
        assert_eq!(w.input("A1"), "half");
    }
}

mod regions {
    use super::*;
    use crate::engine::date::Order;

    fn day_first() -> Window {
        let mut w = Window::blank();
        w.rt.state.dates = Order::Day;
        w
    }

    #[test]
    fn a_currency_is_chosen_from_the_menu() {
        let mut w = Window::blank();
        w.keys("$5\n12\n");
        w.drag(w.at("A1"), w.at("A2"));
        w.run("currency:BDT");
        assert_eq!(
            (w.shown("A1"), w.shown("A2")),
            ("৳5.00".into(), "৳12.00".into())
        );
        assert_eq!(w.input("A1"), "৳5");
        w.cmd('z');
        assert_eq!((w.input("A1"), w.shown("A2")), ("$5", "12".into()));
    }

    #[test]
    fn dates_typed_and_pasted_follow_the_region() {
        let mut w = day_first();
        w.keys("5/4/2026\n");
        assert_eq!(w.shown("A1"), "Apr 5, 2026");
        w.rt.paste("6/4/2026\t25/12/2026\n");
        w.frames(2);
        assert_eq!(
            (w.shown("A2"), w.shown("B2")),
            ("Apr 6, 2026".into(), "Dec 25, 2026".into())
        );
    }

    #[test]
    fn a_date_saved_month_first_is_not_turned_round_by_editing_it() {
        let mut w = Window::blank();
        w.keys("5/4/2026\n");
        w.rt.state.dates = Order::Day;
        w.click_cell("A1");
        w.press(Key::Function(2), Mods::NONE);
        assert_eq!(w.rt.state.input.text, "2026-05-04");
        let revision = w.rt.state.doc().revision;
        w.keys("\n");
        assert_eq!(
            (w.input("A1"), w.shown("A1")),
            ("5/4/2026", "May 4, 2026".into())
        );
        assert_eq!(w.rt.state.doc().revision, revision);
    }

    #[test]
    fn replacing_part_of_a_saved_date_keeps_its_order() {
        let mut w = Window::blank();
        w.keys("5/4/2026\n");
        w.rt.state.dates = Order::Day;
        w.cmd('f');
        w.keys("2026");
        w.click("find-with");
        w.keys("2027");
        w.click("replace-all");
        assert_eq!(w.shown("A1"), "May 4, 2027");
    }

    #[cfg(unix)]
    #[test]
    fn agents_write_dates_the_same_way_everywhere() {
        use serde_json::json;
        let mut w = day_first();
        let id = w.rt.state.doc().id.clone();
        let args = json!({"table": id, "start": "A1", "rows": [["5/4/2026", "5"]]});
        w.agent("write_cells", args).unwrap();
        assert_eq!(w.shown("A1"), "May 4, 2026");
        let euros = json!({"table": id, "range": "B1", "format": "Currency EUR"});
        w.agent("format_cells", euros).unwrap();
        assert_eq!(w.shown("B1"), "€5.00");
        let odd = json!({"table": id, "range": "B1", "format": "Euros"});
        assert!(
            w.agent("format_cells", odd)
                .unwrap_err()
                .contains("number format")
        );
    }
}

mod importing {
    use super::*;

    pub(super) fn picked(w: &mut Window, command: &'static str, name: &str, bytes: &[u8]) {
        w.rt.update(|app, tx| {
            app.command(command, tx);
        });
        w.frames(2);
        let file = rune::FileHandle::from_bytes(name, bytes.to_vec());
        w.rt.resolve_file_dialog_handle(Some(file)).unwrap();
        w.frames(3);
    }

    pub(super) fn choose(w: &mut Window, button: &str, item: &str) {
        w.click(button);
        if rune::popup_menu_supported() {
            w.rt.resolve_popup(Some(item)).unwrap();
        } else {
            w.click(&format!("menu-item-{item}"));
        }
        w.frames(2);
    }

    #[test]
    fn a_file_is_shown_before_it_becomes_a_table() {
        let mut w = Window::blank();
        let tables = w.rt.state.docs.len();
        picked(
            &mut w,
            "import",
            "bank.export.csv",
            b"Id,Due\n007,5/4/2026\n",
        );
        assert_eq!(w.rt.state.docs.len(), tables);
        assert!(w.rt.find("import-note-0").is_some());
        choose(&mut w, "import-kind-1", "4");
        assert!(w.rt.find("import-note-0").is_none());
        w.click("import-go");
        w.frames(3);
        assert!(w.rt.state.importing.is_none());
        assert_eq!(w.rt.state.docs.len(), tables + 1);
        assert_eq!(w.rt.state.doc().title, "bank.export");
        assert_eq!(
            (w.shown("A2"), w.shown("B2")),
            ("007".into(), "Apr 5, 2026".into())
        );
        assert!(w.rt.state.sheet().header);
    }

    #[test]
    fn a_file_becomes_a_sheet_of_the_open_table_and_undoes() {
        let mut w = Window::blank();
        w.keys("mine\n");
        picked(&mut w, "import-sheet", "Costs.csv", b"a;b\n1;2\n");
        // A choice made for one way of splitting doesn't outlive it.
        choose(&mut w, "import-separator", ",");
        choose(&mut w, "import-separator", ";");
        w.click("import-header");
        w.click("import-go");
        w.frames(3);
        let doc = w.rt.state.doc();
        assert_eq!((doc.sheets.len(), doc.sheet().name.as_str()), (2, "Costs"));
        assert!(!doc.sheet().grid.header);
        assert_eq!(w.shown("B2"), "2");
        w.cmd('z');
        assert_eq!(w.rt.state.doc().sheets.len(), 1);
        assert_eq!(w.input("A1"), "mine");
    }

    #[test]
    fn nothing_changes_until_import_is_pressed() {
        let mut w = Window::blank();
        w.keys("mine\n");
        let tables = w.rt.state.docs.len();
        picked(&mut w, "import", "x.csv", b"a,b\n1,2\n");
        // Neither keys, nor the menu bar, nor a paste reach the table behind.
        w.keys("typed");
        w.cmd('z');
        w.rt.paste("pasted");
        w.rt.update(|app, tx| {
            app.command("clear", tx);
            app.command("new", tx);
        });
        w.press(Key::Escape, Mods::NONE);
        w.frames(2);
        assert!(w.rt.state.importing.is_none());
        assert_eq!(w.rt.state.docs.len(), tables);
        assert_eq!((w.input("A1"), w.input("A2")), ("mine", ""));
        // And then they do.
        w.keys("typed\n");
        assert_eq!(w.input("A2"), "typed");
    }

    #[test]
    fn a_file_that_cannot_be_read_says_so() {
        let mut w = Window::blank();
        let tables = w.rt.state.docs.len();
        for command in ["import", "import-sheet"] {
            picked(&mut w, command, "Budget.xlsx", b"PK\x03\x04");
            assert!(w.rt.find("import-error").is_some());
            w.click("import-go");
            assert!(w.rt.state.importing.is_none());
        }
        assert_eq!(w.rt.state.docs.len(), tables);
    }

    #[test]
    fn a_sheet_goes_to_the_table_it_was_meant_for() {
        let mut w = Window::blank();
        let id = w.rt.state.doc().id.clone();
        picked(&mut w, "import-sheet", "x.csv", b"a,b\n1,2\n");
        w.rt.update(|app, tx| app.select_doc("budget", tx));
        w.click("import-go");
        assert_eq!(w.rt.state.doc().id, id);
        assert_eq!(w.rt.state.doc().sheets.len(), 2);
    }

    #[test]
    fn return_imports_when_there_is_nothing_to_correct() {
        let mut w = Window::blank();
        // From the disk, as the Mac's file dialog gives it.
        let path = std::env::temp_dir().join(format!("tables-import-{}.csv", std::process::id()));
        std::fs::write(&path, "a,b\n1,2\n").unwrap();
        w.rt.update(|app, tx| {
            app.command("import", tx);
        });
        w.frames(2);
        w.rt.resolve_file_dialog(Some(path.clone())).unwrap();
        w.frames(3);
        std::fs::remove_file(&path).unwrap();
        assert!(w.rt.state.importing.is_some());
        w.keys("\n");
        w.frames(2);
        assert!(w.rt.state.importing.is_none());
        assert_eq!(w.shown("B2"), "2");
    }
}

mod versions {
    use super::*;
    use crate::store::Saved;

    /// A blank window whose table held `before` ten minutes ago and holds `now`, both saved.
    fn edited(before: &str, now: &str) -> Window {
        let mut w = Window::blank();
        w.click_cell("A1");
        w.keys(before);
        w.frames(60);
        // The first save of a new table replaced nothing, so the next one keeps a version.
        w.click_cell("A1");
        w.keys(now);
        w.frames(60);
        w
    }

    fn shown(w: &Window, name: &str) -> String {
        let app = &w.rt.state;
        app.calc().display(app.sheet(), pos(name))
    }

    fn more(w: &mut Window, id: &'static str) {
        importing::choose(w, "more", id);
    }

    fn count(w: &Window) -> usize {
        let app = &w.rt.state;
        crate::versions::list(&app.prefs, &app.docs[app.open].id).len()
    }

    #[test]
    fn a_version_is_looked_at_and_left_without_changing_anything() {
        let mut w = edited("5\n=A1*2\n", "7\n");
        assert_eq!((shown(&w, "A2"), count(&w)), ("14".into(), 1));
        let revision = w.rt.state.doc().revision;
        more(&mut w, "versions");
        assert!(w.rt.state.viewing.is_some());
        assert_eq!(shown(&w, "A2"), "10");
        // Every way to change a cell or a sheet.
        w.click_cell("A1");
        w.keys("9\n");
        w.press(Key::Backspace, Mods::NONE);
        for c in ['b', 'x', 'v', 'z', 'd'] {
            w.cmd(c);
        }
        w.press(Key::Command('n'), Mods::CMD | Mods::SHIFT);
        w.frames(60);
        assert!(w.rt.find("sheet-add").is_none() && w.rt.find("fill-handle").is_none());
        assert_eq!(
            (shown(&w, "A1"), shown(&w, "A2")),
            ("5".into(), "10".into())
        );
        assert_eq!(w.rt.state.docs[w.rt.state.open].revision, revision);
        w.press(Key::Escape, Mods::NONE);
        w.frames(3);
        assert!(w.rt.state.viewing.is_none());
        assert_eq!(shown(&w, "A2"), "14");
    }

    #[test]
    fn restoring_is_undone_and_keeps_what_it_replaced() {
        let mut w = edited("old\n", "new\n");
        w.click("title");
        w.keys("Named later\n");
        more(&mut w, "versions");
        w.click("version-restore");
        assert_eq!(shown(&w, "A1"), "old");
        assert_eq!(
            (w.rt.state.doc().title.as_str(), count(&w)),
            ("Named later", 2)
        );
        w.cmd('z');
        assert_eq!(shown(&w, "A1"), "new");
        // Also after quitting, which forgets what can be undone.
        w.press(Key::Command('z'), Mods::CMD | Mods::SHIFT);
        more(&mut w, "versions");
        assert_eq!(shown(&w, "A1"), "new");
        w.click("version-older");
        assert_eq!(shown(&w, "A1"), "old");
        w.click("version-newer");
        w.click("version-done");
        assert_eq!(shown(&w, "A1"), "old");
    }

    #[test]
    fn cells_copied_from_a_version_paste_with_their_formulas() {
        let mut w = edited("5\n=A1*2\n", "7\n");
        more(&mut w, "versions");
        w.click_cell("A2");
        w.cmd('c');
        w.press(Key::Escape, Mods::NONE);
        w.frames(3);
        w.click_cell("B2");
        w.cmd('v');
        w.frames(3);
        let app = &w.rt.state;
        assert_eq!(app.sheet().input(pos("B2")), "=B1*2");
        assert_eq!(app.sheet().input(pos("A1")), "7");
    }

    #[test]
    fn a_version_brings_back_a_deleted_sheet() {
        let mut w = Window::blank();
        w.click("sheet-add");
        w.keys("kept\n");
        w.frames(60);
        let id = w.rt.state.doc().sheet().id;
        w.rt.update(|s: &mut App, tx| {
            s.edit_at(s.open, id, tx, |d| d.remove_sheet(1));
        });
        w.frames(60);
        assert_eq!(w.rt.state.doc().sheets.len(), 1);
        more(&mut w, "versions");
        assert_eq!(w.rt.state.doc().sheets.len(), 2);
        w.click("version-restore");
        assert_eq!(w.rt.state.docs[0].sheets.len(), 2);
        assert_eq!(w.rt.state.docs[0].sheets[1].grid.input(pos("A1")), "kept");
    }

    #[test]
    fn an_edit_elsewhere_while_looking_reaches_the_table_not_the_version() {
        let mut w = edited("old\n", "new\n");
        more(&mut w, "versions");
        w.rt.update(|s: &mut App, tx| {
            s.change_at(s.open, 0, tx, |g| g.enter(Pos::new(1, 0), "agent"));
        });
        w.frames(60);
        assert_eq!(
            (shown(&w, "A1"), shown(&w, "B1")),
            ("old".into(), String::new())
        );
        // Restoring keeps that edit as a version too.
        w.click("version-restore");
        assert_eq!(w.rt.state.docs[0].sheets[0].grid.input(pos("B1")), "");
        more(&mut w, "versions");
        assert_eq!(
            (shown(&w, "A1"), shown(&w, "B1")),
            ("new".into(), "agent".into())
        );
    }

    #[test]
    fn what_replace_said_about_the_table_is_not_said_about_a_version() {
        let mut w = edited("old\n", "=1+1\n");
        // As after reopening the app: versions start at the same revision.
        w.rt.update(|s: &mut App, _| s.doc_mut().revision = 0);
        w.cmd('f');
        w.keys("2");
        w.click("replace-all");
        assert!(w.rt.state.find_status().starts_with("Skipped"));
        more(&mut w, "versions");
        assert_eq!(w.rt.state.find_status(), "No matches");
    }

    #[test]
    fn choosing_a_table_or_making_one_leaves_the_version() {
        let mut w = edited("old\n", "new\n");
        let open = w.rt.state.doc().id.clone();
        more(&mut w, "versions");
        w.click(&format!("table-{open}"));
        assert!(w.rt.state.viewing.is_none());
        assert_eq!(shown(&w, "A1"), "new");
        more(&mut w, "versions");
        w.click("new");
        assert!(w.rt.state.viewing.is_none());
        assert_eq!(shown(&w, "A1"), "");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn what_a_synced_copy_replaces_is_kept_however_soon() {
        let mut w = edited("old\n", "mine\n");
        let (id, kept) = (w.rt.state.doc().id.clone(), count(&w));
        let mut theirs = Saved::of(w.rt.state.doc()).json();
        theirs = theirs.replace("mine", "theirs");
        w.rt.update(|s: &mut App, tx| s.take(&id, Saved::parse(&theirs).unwrap(), tx));
        w.frames(3);
        assert_eq!((shown(&w, "A1"), count(&w)), ("theirs".into(), kept + 1));
        more(&mut w, "versions");
        assert_eq!(shown(&w, "A1"), "mine");
    }
}

/// Inserts a column at the left, as an agent or the shared folder may at any time.
fn insert_column(w: &mut Window) {
    let first = crate::engine::Splice {
        cols: true,
        at: 0,
        count: 1,
    };
    w.rt.update(|app, tx| {
        let sheet = app.doc().active();
        app.splice_at(app.open, sheet, first, tx);
    });
    w.frames(2);
}

mod appending {
    use super::importing::{choose, picked};
    use super::*;

    fn bank() -> Window {
        let mut w = Window::blank();
        w.keys("Day\tShop\tPaid\nMon\tTea\t$3\n");
        w
    }

    #[test]
    fn rows_are_shown_then_added_and_undone_in_one_step() {
        let mut w = bank();
        picked(
            &mut w,
            "import-rows",
            "may.csv",
            b"Paid,Day,Ref\n3,Mon,a\n4,Tue,b\n",
        );
        assert_eq!(w.input("A3"), "");
        w.click("import-go");
        w.frames(3);
        // Shop isn't in the file, and without it Monday's row is already there.
        assert_eq!(
            (w.shown("A3"), w.shown("B3"), w.shown("C3")),
            ("Tue".into(), String::new(), "$4.00".into())
        );
        assert_eq!(
            (w.shown("A4"), w.shown("D3")),
            (String::new(), String::new())
        );
        assert_eq!(w.rt.state.sel().rect().to_string(), "A3:C3");
        w.cmd('z');
        assert_eq!((w.input("A2"), w.input("A3")), ("Mon", ""));
    }

    #[test]
    fn a_column_is_sent_elsewhere_and_known_rows_can_be_added() {
        let mut w = bank();
        let file = b"Day,Shop,Amount\nMon,Tea,3\n";
        picked(&mut w, "import-rows", "may.csv", file);
        // Without the amount there is nothing new.
        w.click("import-go");
        assert!(w.rt.state.importing.is_some());
        choose(&mut w, "import-goes-2", "2");
        w.click("import-go");
        assert!(w.rt.state.importing.is_some());
        w.click("import-skip");
        w.click("import-go");
        w.frames(3);
        assert_eq!(
            (w.shown("A3"), w.shown("C3")),
            ("Mon".into(), "$3.00".into())
        );
    }

    #[test]
    fn a_table_changed_meanwhile_is_looked_at_again() {
        let mut w = bank();
        picked(&mut w, "import-rows", "may.csv", b"Day,Paid\nTue,4\n");
        w.rt.update(|s: &mut App, tx| {
            s.change_at(s.open, 0, tx, |g| {
                g.enter(Pos::new(0, 2), "Tue");
                g.enter(Pos::new(2, 2), "4");
            });
        });
        w.click("import-go");
        assert!(w.rt.state.importing.is_some());
        // The agent added that very row, so there is nothing left to add.
        w.click("import-go");
        assert!(w.rt.state.importing.is_some());
        w.press(Key::Escape, Mods::NONE);
        assert_eq!(w.input("A4"), "");
    }

    #[test]
    fn columns_moved_meanwhile_are_found_again() {
        let mut w = bank();
        picked(&mut w, "import-rows", "may.csv", b"Day,Paid\nTue,4\n");
        insert_column(&mut w);
        w.click("import-go");
        assert!(w.rt.state.importing.is_some());
        w.click("import-go");
        w.frames(3);
        let row = ["A3", "B3", "C3", "D3"].map(|n| w.shown(n));
        assert_eq!(row, ["", "Tue", "", "$4.00"]);
    }

    #[test]
    fn rows_go_to_the_sheet_they_were_meant_for() {
        let mut w = bank();
        let id = w.rt.state.doc().id.clone();
        picked(&mut w, "import-rows", "may.csv", b"Day,Paid\nTue,4\n");
        w.rt.update(|app, tx| app.select_doc("budget", tx));
        w.click("import-go");
        w.frames(3);
        assert_eq!(w.rt.state.doc().id, id);
        assert_eq!(w.input("A3"), "Tue");
    }

    #[test]
    fn a_sheet_gone_meanwhile_is_said() {
        let mut w = bank();
        let id = w.rt.state.doc().id.clone();
        picked(&mut w, "import-rows", "may.csv", b"Day,Paid\nTue,4\n");
        w.rt.update(|app, tx| app.delete_doc(&id, tx));
        w.click("import-go");
        w.frames(2);
        assert!(w.rt.find("import-error").is_some());
    }
}

mod highlighting {
    use super::*;
    use crate::engine::highlight::{Limit, Rule, Test};
    use crate::engine::{Rect, Tint};
    use crate::store::Saved;

    /// A table with a kept heading row, spending in A and a budget in B.
    fn budget() -> Window {
        let mut w = Window::blank();
        w.rt.paste("Spent\tBudget\n5\t10\n12\t10\n30\t40");
        w.frames(2);
        w.run("header");
        w.click_cell("A2");
        w
    }

    fn fill(w: &Window, name: &str) -> Option<Tint> {
        w.rt.state.drawn_style(pos(name)).fill
    }

    fn filled(w: &Window) -> String {
        let all = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3", "B4", "C3"];
        let on = all.into_iter().filter(|n| fill(w, n).is_some());
        on.collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_limit_left_as_it_was_is_kept() {
        let mut w = budget();
        w.rt.update(|app, tx| {
            app.change(tx, |s| {
                s.enter(Pos::new(2, 0), "Budget");
                let rule = |limit| Rule {
                    range: Rect::new(Pos::new(0, 0), Pos::new(0, 9)),
                    test: Test::Above(limit),
                    fill: Tint::Red,
                    row: false,
                };
                s.set_rules(vec![
                    rule(Limit::Value("12.345%".into())),
                    rule(Limit::Column(2)),
                ]);
            });
        });
        w.frames(2);
        let before = w.rt.state.sheet().rules().to_vec();
        for k in 0..2 {
            w.run("highlight");
            w.click(&format!("rule-{k}"));
            w.click("rule-save");
            assert!(w.rt.state.highlighting.is_none());
        }
        assert_eq!(w.rt.state.sheet().rules(), before);
    }

    #[test]
    fn a_rule_isnt_saved_for_cells_that_moved_meanwhile() {
        let mut w = budget();
        w.run("highlight");
        w.keys("1o");
        insert_column(&mut w);
        w.click("rule-save");
        // Putting the limit right doesn't stand for having seen that the table changed.
        assert!(w.rt.state.highlighting.is_some());
        w.press(Key::Backspace, Mods::NONE);
        w.keys("0");
        assert!(w.rt.state.sheet().rules().is_empty());
        assert!(w.rt.state.sheet().rules().is_empty());
        w.click("rule-close");
        w.click_cell("B2");
        w.run("highlight");
        w.keys("10\n");
        assert_eq!(w.rt.state.sheet().rules().len(), 1);
        // One that moved while it was open isn't made a second time.
        w.run("highlight");
        w.click("rule-0");
        insert_column(&mut w);
        for _ in 0..2 {
            w.click("rule-save");
        }
        assert_eq!(w.rt.state.sheet().rules().len(), 1);
    }

    #[test]
    fn a_rule_fills_cells_and_follows_what_they_hold() {
        let mut w = budget();
        w.run("highlight");
        w.keys("10\n");
        assert!(w.rt.state.highlighting.is_none());
        assert_eq!(filled(&w), "A3 A4");
        // Rows added later are looked at too, and the rule wins over a fill picked by hand.
        w.click_cell("A5");
        w.keys("99\n");
        w.click_cell("A2");
        w.keys("11\n");
        assert_eq!(filled(&w), "A2 A3 A4 A5");
        for _ in 0..3 {
            w.cmd('z');
        }
        assert_eq!(filled(&w), "");
        assert!(w.rt.state.doc().is_plain());
    }

    #[test]
    fn a_column_is_compared_with_by_its_heading_over_the_whole_row() {
        let mut w = budget();
        w.run("highlight");
        w.keys("budget");
        w.click("rule-row");
        w.click("rule-Green");
        w.click("rule-save");
        assert_eq!(filled(&w), "A3 B3");
        assert_eq!(fill(&w, "B3"), Some(Tint::Green));
        w.run("highlight");
        assert!(w.rt.find("rule-0").is_some());
        // Changing it keeps one rule.
        w.click("rule-0");
        assert_eq!(w.rt.state.rule_text.text, "Budget");
        importing::choose(&mut w, "rule-kind", "1");
        w.click("rule-save");
        assert_eq!(filled(&w), "A2 A4 B2 B4");
        assert_eq!(w.rt.state.sheet().rules().len(), 1);
        w.run("highlight");
        w.click("rule-remove-0");
        assert_eq!(filled(&w), "");
        assert!(w.rt.state.highlighting.is_some());
        w.cmd('z');
        assert_eq!(filled(&w), "", "the dialog has the keyboard");
        w.click("rule-close");
        w.cmd('z');
        assert_eq!(filled(&w), "A2 A4 B2 B4");
    }

    #[test]
    fn what_cannot_be_compared_is_said_and_changes_nothing() {
        let mut w = budget();
        w.run("highlight");
        w.keys("lots\n");
        assert!(w.rt.find("rule-trouble").is_some());
        w.press(Key::Backspace, Mods::NONE);
        assert!(w.rt.find("rule-trouble").is_none());
        importing::choose(&mut w, "rule-kind", "2");
        w.rt.state.rule_text = rune::TextEdit::new(" ");
        w.click("rule-save");
        assert!(w.rt.find("rule-trouble").is_some());
        // Menus and pasting wait for the dialog.
        w.rt.paste("7");
        w.run("bold");
        assert_eq!(w.input("A2"), "5");
        w.press(Key::Escape, Mods::NONE);
        assert!(w.rt.state.highlighting.is_none());
        assert!(w.rt.state.sheet().rules().is_empty());
    }

    #[test]
    fn dates_offer_overdue_and_text_offers_contains() {
        let mut w = Window::blank();
        w.rt.paste("Jan 5, 2020\tpaid late\nJan 5, 2090\tpaid");
        w.frames(2);
        w.click_cell("A1");
        w.run("highlight");
        assert!(w.rt.find("rule-text").is_none());
        w.click("rule-save");
        w.click_cell("B1");
        w.run("highlight");
        w.keys("LATE\n");
        assert_eq!((fill(&w, "A1").is_some(), fill(&w, "A2")), (true, None));
        assert_eq!((fill(&w, "B1").is_some(), fill(&w, "B2")), (true, None));
    }

    #[test]
    fn rules_are_saved_in_a_form_of_their_own() {
        let written = include_str!("../fixtures/v3/trip.table");
        let saved = Saved::parse(written).unwrap();
        let (title, modified) = (saved.title.clone(), saved.modified);
        let mut doc = Doc::with_sheets("id".into(), title, modified, saved.sheets());
        assert_eq!(Saved::of(&doc).json(), written);
        assert!(!doc.is_plain());
        // Without rules it is a table any version can read again.
        doc.sheet_mut().grid.set_rules(Vec::new());
        assert!(doc.is_plain());
        assert!(!Saved::of(&doc).json().contains("version"));
    }

    #[test]
    fn an_earlier_version_shows_and_restores_its_rules() {
        let mut w = Window::blank();
        // Both in the first save, which the next one keeps as a version.
        w.rt.update(|app, tx| {
            app.change(tx, |s| {
                for (row, input) in ["Spent", "5", "12", "30"].into_iter().enumerate() {
                    s.enter(Pos::new(0, row as u32), input);
                }
                let saved = Saved::parse(include_str!("../fixtures/v3/trip.table")).unwrap();
                s.set_rules(saved.sheets()[0].grid.rules().to_vec());
            });
        });
        w.frames(60);
        assert_eq!(filled(&w), "A3 A4");
        w.run("highlight");
        w.click("rule-remove-0");
        w.click("rule-close");
        w.frames(60);
        assert_eq!(filled(&w), "");
        importing::choose(&mut w, "more", "versions");
        assert!(w.rt.state.viewing.is_some());
        assert_eq!(filled(&w), "A3 A4");
        // Its rules can only be looked at.
        w.run("highlight");
        assert!(w.rt.state.highlighting.is_none());
        w.rt.update(|app, tx| app.restore_version(tx));
        w.frames(2);
        assert!(w.rt.state.viewing.is_none());
        assert_eq!(filled(&w), "A3 A4");
    }

    #[test]
    fn a_duplicated_sheet_keeps_its_rules_and_a_new_one_has_none() {
        let mut w = budget();
        w.frames(60);
        w.run("highlight");
        w.keys("10\n");
        w.run("sheet-duplicate");
        w.frames(2);
        assert_eq!(filled(&w), "A3 A4");
        w.run("sheet-new");
        w.frames(2);
        assert_eq!(filled(&w), "");
    }
}

mod cleaning {
    use super::*;

    fn pasted(text: &str) -> Window {
        let mut w = Window::blank();
        w.rt.paste(text);
        w.frames(2);
        w.click_cell("A1");
        w
    }

    #[test]
    fn spaces_are_looked_at_then_trimmed_in_one_step() {
        let mut w = pasted(" Tea \tx\nMilk\ty  z");
        w.run("clean");
        assert!(w.rt.find("clean-sample-1").is_some());
        assert!(w.rt.find("clean-sample-2").is_none());
        assert_eq!(w.input("A1"), " Tea ");
        w.click("clean-go");
        assert!(w.rt.state.cleaning.is_none());
        assert_eq!((w.input("A1"), w.input("B2")), ("Tea", "y z"));
        w.run("clean");
        assert!(w.rt.state.cleaning.is_some());
        w.press(Key::Enter, Mods::NONE);
        assert!(w.rt.state.cleaning.is_some(), "nothing to trim");
        w.click("clean-cancel");
        w.cmd('z');
        assert_eq!((w.input("A1"), w.input("B2")), (" Tea ", "y  z"));
    }

    #[test]
    fn repeated_rows_go_and_formulas_on_other_sheets_follow() {
        let mut w = pasted("Tea\t1\nTea\t1\nMilk\t2\ntea\t1\nEggs\t3\t=B5");
        w.run("sheet-new");
        w.click_cell("A1");
        w.keys("='Sheet 1'!B5\n");
        w.run("sheet-previous");
        w.run("clean");
        importing::choose(&mut w, "clean-job", "1");
        w.click("clean-go");
        assert_eq!((w.input("A2"), w.input("A3")), ("Milk", "Eggs"));
        assert_eq!((w.input("C3"), w.input("A4")), ("=B3", ""));
        w.run("sheet-next");
        assert_eq!(w.input("A1"), "='Sheet 1'!B3");
        w.cmd('z');
        w.run("sheet-next");
        assert_eq!(w.input("A1"), "='Sheet 1'!B5");
    }

    #[test]
    fn formulas_on_other_sheets_that_would_break_are_counted() {
        let mut w = pasted("Tea\t1\nTea\t1\nMilk\t2");
        w.run("sheet-new");
        w.click_cell("A1");
        w.keys("='Sheet 1'!B2\n");
        w.run("sheet-previous");
        w.run("clean");
        importing::choose(&mut w, "clean-job", "1");
        assert!(w.rt.find("clean-note-0").is_some());
    }

    #[test]
    fn amounts_in_two_currencies_are_no_repeat() {
        // Nobody can say which of the two the plain 5 is, so it stays. The plain 7 is dollars.
        let mut w = pasted("Tea\t5\nTea\t$5\nTea\t€5\nTea\t$5\nMilk\t$7\nMilk\t7");
        w.run("clean");
        importing::choose(&mut w, "clean-job", "1");
        w.click("clean-go");
        // Doing it again finds nothing more.
        w.run("clean");
        importing::choose(&mut w, "clean-job", "1");
        assert!(w.rt.find("clean-sample-0").is_none());
        w.click("clean-cancel");
        let left = ["B1", "B2", "B3", "B4", "B5"].map(|n| w.input(n));
        assert_eq!(left, ["5", "$5", "€5", "$7", ""]);
    }

    #[test]
    fn a_heading_that_is_a_number_stays_one_beside_a_split() {
        let mut w = pasted("2026\tx\nA B\t1");
        w.run("header");
        w.click_cell("A1");
        w.run("clean");
        importing::choose(&mut w, "clean-job", "2");
        importing::choose(&mut w, "clean-split", "7");
        w.click("clean-go");
        assert_eq!((w.input("A1"), w.shown("B1").as_str()), ("2026", "2026 2"));
    }

    #[test]
    fn rows_can_be_compared_by_the_selected_columns() {
        let mut w = pasted("a@x\t1\nb@x\t2\na@x\t3");
        w.run("clean");
        importing::choose(&mut w, "clean-job", "1");
        assert!(w.rt.find("clean-sample-0").is_none());
        w.click("clean-cancel");
        w.drag(w.at("A1"), w.at("A3"));
        w.run("clean");
        importing::choose(&mut w, "clean-job", "1");
        assert!(w.rt.find("clean-sample-0").is_some());
        assert!(w.rt.find("clean-note-0").is_some());
        w.click("clean-go");
        assert_eq!((w.input("B2"), w.input("B3")), ("2", ""));
    }

    #[test]
    fn a_column_is_split_at_what_it_has_or_what_is_chosen() {
        let mut w = pasted("Lee; Ann\t1\nRoy; Bo\t=B1+1");
        w.run("clean");
        importing::choose(&mut w, "clean-job", "2");
        w.click("clean-go");
        assert_eq!((w.input("A2"), w.input("B2")), ("Roy", "Bo"));
        assert_eq!(w.input("C2"), "=C1+1");
        w.cmd('z');
        assert_eq!((w.input("A2"), w.input("B2")), ("Roy; Bo", "=B1+1"));
        w.run("clean");
        importing::choose(&mut w, "clean-job", "2");
        importing::choose(&mut w, "clean-split", "7");
        w.click("clean-go");
        assert_eq!((w.input("A1"), w.input("B1")), ("Lee;", "Ann"));
    }

    #[cfg(unix)]
    #[test]
    fn a_change_made_meanwhile_is_looked_at_before_anything_goes() {
        let mut w = pasted(" Tea ");
        w.run("clean");
        let id = w.rt.state.doc().id.clone();
        w.rt.update(|app, tx| {
            let i = app.docs.iter().position(|d| d.id == id).unwrap();
            app.change_at(i, 0, tx, |s| s.enter(Pos::new(0, 1), " new "));
        });
        w.frames(1);
        w.click("clean-go");
        assert_eq!(w.input("A1"), " Tea ");
        assert!(w.rt.find("clean-note-0").is_some());
        w.click("clean-go");
        assert_eq!((w.input("A1"), w.input("A2")), ("Tea", "new"));
    }
}

mod summarizing {
    use super::*;

    fn bank() -> Window {
        let mut w = Window::blank();
        w.rt.paste("Shop\tKind\tPaid\nA\tFood\t$5\nB\tFun\t$7\nC\tfood\t$2");
        w.frames(2);
        w.run("header");
        w.click_cell("C2");
        w.run("summarize");
        w
    }

    #[test]
    fn a_sheet_of_formulas_is_added_and_follows_the_rows() {
        let mut w = bank();
        // The first column of names is a guess, and another can be chosen.
        importing::choose(&mut w, "sum-category", "1");
        assert!(w.rt.find("sum-sample-2").is_some());
        assert_eq!(w.rt.state.doc().sheets.len(), 1);
        w.click("sum-go");
        assert!(w.rt.state.summarizing.is_none());
        assert_eq!(w.rt.state.doc().sheet().name, "By Kind");
        assert_eq!(w.input("B2"), "=SUMIF('Sheet 1'!B:B,A2,'Sheet 1'!C:C)");
        let shown = ["A2", "B2", "A3", "B3", "B4"].map(|n| w.shown(n));
        assert_eq!(shown, ["Food", "$7.00", "Fun", "$7.00", "$14.00"]);
        w.run("sheet-previous");
        w.click_cell("C2");
        w.keys("$10\n");
        w.run("sheet-next");
        assert_eq!(w.shown("B2"), "$12.00");
        // Adding the sheet is one step.
        w.cmd('z');
        w.cmd('z');
        assert_eq!(w.rt.state.doc().sheets.len(), 1);
    }

    #[test]
    fn a_table_that_changed_meanwhile_is_looked_at_again() {
        let mut w = bank();
        w.rt.update(|app, tx| app.change(tx, |s| s.enter(Pos::new(2, 1), "$9")));
        w.frames(2);
        w.click("sum-go");
        assert_eq!(w.rt.state.doc().sheets.len(), 1);
        w.click("sum-go");
        assert_eq!(w.rt.state.doc().sheets.len(), 2);
    }
}

#[cfg(target_os = "macos")]
mod printing {
    use super::*;
    use crate::print::{Item, Pages, lay_out};

    fn texts(pages: &Pages) -> Vec<Vec<&str>> {
        fn text(item: &Item) -> Option<&str> {
            match item {
                Item::Text { text, .. } => Some(text),
                _ => None,
            }
        }
        (pages.pages.iter())
            .map(|page| page.iter().filter_map(text).collect())
            .collect()
    }

    #[test]
    fn the_heading_row_is_on_every_page_and_no_row_is_lost() {
        let mut w = Window::blank();
        let rows: Vec<String> = (1..=100).map(|n| format!("row {n}\t{n}")).collect();
        w.rt.paste(format!("Name\tN\n{}", rows.join("\n")));
        w.frames(2);
        w.run("header");
        let pages = lay_out(&w.rt.state).unwrap();
        let texts = texts(&pages);
        assert!(texts.len() > 1);
        assert!(texts.iter().all(|page| page[..2] == ["Name", "N"]));
        let printed: Vec<_> = (texts.iter().flatten())
            .filter(|s| s.starts_with("row"))
            .collect();
        assert_eq!(printed.len(), 100);
        assert_eq!((*printed[0], *printed[99]), ("row 1", "row 100"));
    }

    #[test]
    fn columns_fit_one_page_until_nobody_could_read_them() {
        let fits = |cols: usize| {
            let mut w = Window::blank();
            w.rt.paste(vec!["7"; cols].join("\t"));
            w.frames(2);
            let pages = lay_out(&w.rt.state).unwrap();
            for item in pages.pages.iter().flatten() {
                if let Item::Text { x, w, .. } = item {
                    assert!(*x >= 36.0 && x + w <= pages.w - 36.0);
                }
            }
            (pages.pages.len(), pages.w > pages.h)
        };
        assert_eq!(fits(4), (1, false));
        assert_eq!(fits(12), (1, true));
        assert_eq!(fits(50), (3, true));
        assert!(lay_out(&Window::blank().rt.state).is_err());
    }
}

#[test]
fn a_command_is_found_by_name_and_run() {
    let mut w = Window::blank();
    w.keys("5\n");
    w.click_cell("A1");
    let find = |w: &mut Window, name: &str| {
        w.press(
            Key::Command('p'),
            Mods {
                shift: true,
                ..Mods::CMD
            },
        );
        w.frames(20);
        w.keys(name);
    };
    find(&mut w, "italic\n");
    assert!(w.rt.state.style().italic && !w.rt.state.commands.open);
    // The arrows choose among several, and those that can't run are passed over.
    find(&mut w, "sheet");
    w.press(Key::Up, Mods::NONE);
    w.keys("\n");
    let names: Vec<&str> = (w.rt.state.doc().sheets.iter())
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["Sheet 1", "Sheet 1 copy"]);
    find(&mut w, "move sheet right\n");
    assert!(w.rt.state.commands.open, "it is already the last one");
}

mod filters {
    use super::*;
    use crate::engine::filter::{Filter, Keep};

    /// Rows 2, 4 and 6 are tea, 3 and 5 are not and out of view.
    fn teas() -> Window {
        let mut w = Window::blank();
        w.rt.paste("Shop\tPaid\nTea\t1\nBooks\t2\nTea\t3\nBooks\t4\nTea\t5");
        w.frames(2);
        w.rt.update(|app, tx| {
            app.change(tx, |s| {
                s.header = true;
                s.set_filters(vec![Filter {
                    col: 0,
                    keep: Keep::Contains("tea".into()),
                }]);
            });
        });
        w.frames(2);
        w
    }

    fn select(w: &mut Window, from: &str, to: &str) {
        let at = |s: &str| {
            Pos::new(
                u32::from(s.as_bytes()[0] - b'A'),
                s[1..].parse::<u32>().unwrap() - 1,
            )
        };
        w.rt.state.select(at(from), at(to));
        w.frames(1);
    }

    fn paid(w: &Window) -> Vec<String> {
        (2..=7)
            .map(|r| w.input(&format!("B{r}")).to_string())
            .collect()
    }

    fn run(w: &mut Window, command: &str) {
        w.rt.update(|app, tx| {
            app.command(command, tx);
        });
        w.frames(2);
    }

    #[test]
    fn hidden_rows_are_passed_over_and_left_alone() {
        let mut w = teas();
        select(&mut w, "B2", "B2");
        w.press(Key::Down, Mods::NONE);
        assert_eq!(w.selected(), "B4");
        select(&mut w, "B2", "B6");
        run(&mut w, "clear");
        assert_eq!(paid(&w), ["", "2", "", "4", "", ""]);
        w.cmd('z');
        run(&mut w, "bold");
        let style = |w: &Window, row| w.rt.state.sheet().style(Pos::new(1, row)).bold;
        assert!(style(&w, 1) && !style(&w, 2) && style(&w, 3));
        run(&mut w, "delete-rows");
        assert_eq!(paid(&w), ["2", "4", "", "", "", ""]);
        w.cmd('z');
        // An entry that takes its row out of view goes on to the next one in view.
        select(&mut w, "A2", "A2");
        w.keys("Pens\n");
        assert_eq!((w.input("A2"), w.selected().as_str()), ("Pens", "A4"));
    }

    #[test]
    fn a_row_stays_in_view_while_it_is_filled_in() {
        let mut w = teas();
        select(&mut w, "B8", "B8");
        w.keys("9\t");
        assert!(!w.rt.state.hidden.has(7), "its shop isn't typed yet");
        select(&mut w, "A8", "A8");
        assert!(!w.rt.state.hidden.has(7));
        select(&mut w, "A2", "A2");
        w.frames(1);
        assert!(w.rt.state.hidden.has(7));
    }

    #[test]
    fn copies_and_pastes_go_down_the_rows_in_view() {
        let mut w = teas();
        select(&mut w, "B2", "B6");
        w.cmd('c');
        let text = w.rt.state.clip.as_ref().unwrap().text.clone();
        assert_eq!(text.trim_end(), "1\n3\n5");
        select(&mut w, "C2", "C2");
        w.rt.paste(&text);
        w.frames(2);
        let c: Vec<String> = (2..=6)
            .map(|r| w.input(&format!("C{r}")).to_string())
            .collect();
        assert_eq!(c, ["1", "", "3", "", "5"]);
        // From another app too.
        select(&mut w, "D2", "D2");
        w.rt.paste("7\n8");
        w.frames(2);
        assert_eq!((w.input("D3"), w.input("D4")), ("", "8"));
        // A formula goes on reading its own row.
        select(&mut w, "E2", "E2");
        w.keys("=B2*2\n");
        select(&mut w, "E2", "E6");
        run(&mut w, "fill-down");
        assert_eq!((w.input("E4"), w.input("E5")), ("=B4*2", ""));
        select(&mut w, "E2", "E6");
        w.cmd('c');
        let text = w.rt.state.clip.as_ref().unwrap().text.clone();
        select(&mut w, "F2", "F2");
        w.rt.paste(&text);
        w.frames(2);
        assert_eq!((w.input("F6"), w.input("F3")), ("=C6*2", ""));
    }

    #[test]
    fn cells_cut_before_a_filter_hid_them_stay_put() {
        let mut w = teas();
        let filters = w.rt.state.sheet().filters().to_vec();
        run(&mut w, "clear-filters");
        select(&mut w, "B3", "B3");
        w.cmd('x');
        let text = w.rt.state.clip.as_ref().unwrap().text.clone();
        w.rt.update(|app, tx| app.change(tx, |s| s.set_filters(filters)));
        select(&mut w, "C2", "C2");
        w.rt.paste(&text);
        w.frames(2);
        assert_eq!((w.input("B3"), w.input("C2")), ("2", ""));
        // Nor does text turned on its side go around a hidden row.
        w.rt.update(|app, tx| app.paste("7\t8", crate::app::Paste::Turned, tx));
        w.frames(2);
        assert_eq!((w.input("C2"), w.input("C4")), ("", ""));
    }

    #[test]
    fn the_same_filter_again_hides_the_row_last_typed_in() {
        let mut w = teas();
        select(&mut w, "A2", "A2");
        w.keys("Pens\t");
        assert!(!w.rt.state.hidden.has(1));
        select(&mut w, "A2", "A2");
        run(&mut w, "filter");
        w.click("filter-save");
        assert!(w.rt.state.hidden.has(1));
    }

    #[test]
    fn filters_are_saved_in_a_form_of_their_own() {
        let written = include_str!("../fixtures/v4/trip.table");
        let saved = store::Saved::parse(written).unwrap();
        let (title, modified) = (saved.title.clone(), saved.modified);
        let doc = Doc::with_sheets("id".into(), title, modified, saved.sheets());
        assert_eq!(store::Saved::of(&doc).json(), written);

        let mut w = teas();
        assert!(w.rt.state.doc().has_filters());
        run(&mut w, "clear-filters");
        assert!(w.rt.state.doc().is_plain());
        w.cmd('z');
        assert!(w.rt.state.doc().has_filters());
    }

    #[test]
    fn a_date_saved_month_first_is_not_turned_round_by_opening_its_filter() {
        let mut w = Window::blank();
        w.rt.paste("Paid\n2026-04-20\n2026-05-20");
        w.frames(2);
        let between = |from: &str| Keep::Between(from.into(), String::new());
        w.rt.update(|app, tx| {
            app.change(tx, |s| {
                s.header = true;
                s.set_filters(vec![Filter {
                    col: 0,
                    keep: between("5/4/2026"),
                }]);
            });
        });
        w.rt.state.dates = crate::engine::date::Order::Day;
        select(&mut w, "A3", "A3");
        run(&mut w, "filter");
        w.click("filter-save");
        assert_eq!(w.rt.state.sheet().filters()[0].keep, between("2026-05-04"));
        assert_eq!(w.rt.state.hidden.counts(), (1, 2));
    }

    #[test]
    fn a_filter_is_set_up_by_picking_values() {
        let mut w = teas();
        run(&mut w, "clear-filters");
        select(&mut w, "A2", "A2");
        run(&mut w, "filter");
        w.click("filter-none");
        w.click("filter-save");
        assert!(w.rt.state.filtering.open, "nothing would be left");
        // In order: Books, Tea.
        w.click("filter-value-0");
        w.click("filter-save");
        assert!(!w.rt.state.filtering.open);
        assert_eq!(w.selected(), "A3");
        assert_eq!(w.rt.state.hidden.counts(), (2, 5));
    }
}

mod freezing {
    use super::*;
    use crate::engine::refs::Gone;
    use crate::engine::sheet::Frozen;
    use crate::engine::{Sheet, Splice};

    /// Rows 1 and 2 and column A are frozen, and the rest is scrolled well away.
    fn scrolled() -> Window {
        let mut w = Window::blank();
        w.keys("one\n");
        w.rt.state.select(Pos::new(0, 1), Pos::new(0, 1));
        for command in ["freeze-rows", "freeze-cols"] {
            w.rt.update(|app, tx| {
                app.command(command, tx);
            });
        }
        w.frames(2);
        w.rt.state.select(Pos::new(20, 150), Pos::new(20, 150));
        w.rt.update(|app, tx| crate::grid::reveal(app, Pos::new(20, 150), tx));
        w.frames(3);
        assert!(w.rt.state.scroll.get().iter().all(|at| *at > 500.0));
        w
    }

    /// The middle of the cell this many columns and rows from the grid's corner as drawn.
    fn drawn(w: &Window, col: u32, row: u32) -> (f32, f32) {
        let [x, y, ..] = w.rt.state.viewport;
        (
            x + crate::grid::GUTTER + (col as f32 + 0.5) * 104.0,
            y + crate::grid::HEAD_H + (row as f32 + 0.5) * crate::grid::ROW_H,
        )
    }

    #[test]
    fn presses_reach_the_frozen_cells_and_leave_the_rest_scrolled() {
        let mut w = scrolled();
        let at = w.rt.state.scroll.get();
        for (col, row, name) in [(0, 0, "A1"), (0, 1, "A2")] {
            let p = drawn(&w, col, row);
            w.drag(p, p);
            assert_eq!(w.selected(), name);
        }
        // Beside and below them are cells of the part that scrolled.
        let p = drawn(&w, 3, 1);
        w.drag(p, p);
        let active = w.rt.state.sel().active;
        assert!(active.col > 3 && active.row == 1, "{active}");
        let p = drawn(&w, 0, 4);
        w.drag(p, p);
        let active = w.rt.state.sel().active;
        assert!(active.col == 0 && active.row > 100, "{active}");
        assert_eq!(w.rt.state.scroll.get(), at);
        // Typing there doesn't scroll sideways either.
        w.keys("far\n");
        assert_eq!(w.rt.state.scroll.get()[0], at[0]);
    }

    #[test]
    fn no_more_is_frozen_than_leaves_room_to_scroll() {
        let mut w = scrolled();
        w.rt.set_viewport((600.0, 200.0), 2.0);
        w.frames(3);
        assert!(crate::grid::strip_height(&w.rt.state) < 100.0);
        assert!(!crate::grid::fits(
            &w.rt.state,
            Frozen { cols: 0, rows: 90 }
        ));
        // Nor does a window with room for more than the sheet has ask for rows it lacks.
        w.rt.update(|app, tx| {
            app.change(tx, |s| {
                s.frozen = Frozen {
                    cols: 702,
                    rows: 100_000,
                }
            });
        });
        w.rt.set_viewport((9_000.0, 60_000.0), 1.0);
        w.frames(3);
        assert!(crate::grid::strip_height(&w.rt.state) < 60_000.0);
    }

    #[test]
    fn frozen_rows_follow_edits_and_are_saved_in_a_form_of_their_own() {
        let mut s = Sheet::default();
        let edit = |cols, at, count| Splice { cols, at, count };
        s.frozen = Frozen { cols: 2, rows: 3 };
        s.splice(edit(false, 1, 2));
        s.splice(edit(false, 5, 1));
        assert_eq!(s.frozen, Frozen { cols: 2, rows: 5 });
        s.splice(edit(false, 4, -3));
        s.splice(edit(true, 0, -1));
        assert_eq!(s.frozen, Frozen { cols: 1, rows: 4 });
        s.remove_rows(&Gone::new(&[0, 2, 3, 4, 9]));
        assert_eq!(s.frozen.rows, 1);

        let written = include_str!("../fixtures/v5/trip.table");
        let doc = Doc::of("id".into(), store::Saved::parse(written).unwrap());
        assert_eq!(store::Saved::of(&doc).json(), written);
    }
}

mod checks {
    use super::*;
    use crate::engine::check::{Allow, Check};
    use crate::engine::{Rect, Splice};

    /// Column A takes tea or milk, and column B numbers from 1 to 10. Both have a heading.
    fn shop() -> Window {
        let mut w = Window::blank();
        w.rt.paste("Kind\tPaid\nTea\t3\nMilk\t9\nTotal\t=SUM(B2:B3)");
        w.frames(2);
        let column = |c| Rect::new(Pos::new(c, 0), Pos::new(c, 99_999));
        w.rt.update(|app, tx| {
            app.change(tx, |s| {
                s.header = true;
                let kinds = vec!["Tea".into(), "Milk".into(), "Green tea".into()];
                s.set_checks(vec![
                    Check {
                        range: column(0),
                        allow: Allow::OneOf(kinds),
                    },
                    Check {
                        range: column(1),
                        allow: Allow::Number("1".into(), "10".into()),
                    },
                ]);
            });
        });
        w.frames(2);
        w
    }

    #[test]
    fn an_entry_that_is_not_allowed_stays_open_until_it_is() {
        let mut w = shop();
        w.click_cell("B2");
        w.keys("30\n");
        assert!(w.rt.state.editing.is_some());
        assert!(w.rt.find("refused").is_some());
        w.press(Key::Backspace, Mods::NONE);
        w.keys("\n");
        assert_eq!((w.input("B2"), w.selected()), ("3", "B3".into()));
        // A press elsewhere ends it and leaves the cell as it was.
        w.keys("12");
        w.click_cell("D1");
        assert_eq!((w.input("B3"), w.selected()), ("9", "D1".into()));
        // The heading and a formula are fine.
        w.click_cell("B1");
        w.keys("Cost\n");
        w.click_cell("B2");
        w.keys("=2*3\n");
        assert_eq!((w.input("B1"), w.input("B2")), ("Cost", "=2*3"));
    }

    #[test]
    fn choices_are_picked_from_a_list() {
        let mut w = shop();
        w.click_cell("A2");
        w.click("choose");
        w.click("choice-1");
        assert_eq!(w.input("A2"), "Milk");
        // Typing finds one, spelled as in the list, and the arrows go to another.
        w.click_cell("A5");
        w.keys("te\n");
        assert_eq!(w.input("A5"), "Tea");
        w.keys("te");
        w.press(Key::Down, Mods::NONE);
        w.keys("\n");
        assert_eq!(w.input("A6"), "Green tea");
        // Return on an empty cell leaves it empty.
        w.keys("\n\n");
        assert_eq!((w.input("A7"), w.selected()), ("", "A8".into()));
    }

    #[test]
    fn what_gets_in_another_way_is_marked() {
        // The total in row 4 and its label aren't.
        let mut w = shop();
        assert!(w.rt.state.broken.is_empty(), "{:?}", w.rt.state.broken);
        w.click_cell("A2");
        w.rt.paste("Coffee\t30\ntea\t4/5/2026");
        w.frames(2);
        let mut broken: Vec<String> = w.rt.state.broken.iter().map(Pos::to_string).collect();
        broken.sort();
        assert_eq!(broken, ["A2", "B2", "B3"]);
        assert!(w.rt.find("broken-A2").is_some());
    }

    #[test]
    fn the_dialog_makes_changes_and_removes_a_check() {
        let mut w = Window::blank();
        w.keys("Tea\nMilk\nTea\n");
        w.click_cell("A2");
        w.run("check");
        w.frames(2);
        // It starts with what the column has, and Return begins the next choice.
        w.click("check-choices");
        w.press(Key::Down, Mods::CMD);
        w.keys("\nJam\n4/5/2026");
        w.click("check-save");
        let check = w.rt.state.sheet().checks()[0].clone();
        assert_eq!(check.range, Rect::new(Pos::new(0, 0), Pos::new(0, 99_999)));
        assert_eq!(
            check.allow,
            Allow::OneOf(
                ["Milk", "Tea", "Jam", "2026-04-05"]
                    .map(String::from)
                    .to_vec()
            )
        );
        // Undo takes back removing it.
        w.click_cell("A3");
        w.run("check");
        w.frames(2);
        w.click("check-remove");
        assert!(w.rt.state.sheet().checks().is_empty());
        w.cmd('z');
        assert_eq!(w.rt.state.sheet().checks(), [check]);
    }

    #[test]
    fn checks_are_saved_in_a_form_of_their_own() {
        let written = include_str!("../fixtures/v6/trip.table");
        let doc = Doc::of("id".into(), store::Saved::parse(written).unwrap());
        assert_eq!(store::Saved::of(&doc).json(), written);
        let mut s = doc.sheets[0].grid.clone();
        s.splice(Splice {
            cols: true,
            at: 0,
            count: 1,
        });
        s.splice(Splice {
            cols: true,
            at: 2,
            count: -1,
        });
        let kinds: Vec<u32> = s.checks().iter().map(|c| c.range.min.col).collect();
        assert_eq!(kinds, [1, 2]);
    }
}

mod charts {
    use super::*;
    use crate::engine::chart::{Data, Filled};
    use crate::engine::filter::Hidden;
    use crate::engine::refs::Gone;
    use crate::engine::{Rect, Splice};

    fn numbers(data: &Data) -> Vec<Vec<Option<f64>>> {
        data.series.iter().map(|s| s.values.clone()).collect()
    }

    #[test]
    fn a_chart_draws_the_rows_in_view_without_their_total() {
        let mut w = Window::blank();
        w.rt.paste("Day\tPaid\tKind\tTip\n2026-04-01\t3\ttea\t1\n\n2026-04-02\t9\tmilk\t\nTotal\t=SUM(B2:B4)\t\t1");
        w.frames(2);
        w.run("header");
        w.run("chart");
        w.rt.update(|app, tx| app.save_chart(tx));
        w.frames(2);
        let app = &w.rt.state;
        let data = &app.charts[0];
        // The empty row is no point, and the column without numbers no series.
        assert_eq!(data.labels.len(), 2);
        assert!(data.labels[0].contains('1'), "{:?}", data.labels);
        let names: Vec<&str> = data.series.iter().map(|s| &*s.name).collect();
        assert_eq!(names, ["Paid", "Tip"]);
        assert_eq!(
            numbers(data),
            [vec![Some(3.0), Some(9.0)], vec![Some(1.0), None]]
        );

        // The same cells with a line for each row.
        let mut across = app.sheet().charts()[0].clone();
        across.by_row = true;
        across.range = Rect::new(Pos::new(0, 0), Pos::new(3, 3));
        let data = across.data(
            app.sheet(),
            app.calc(),
            &Hidden::default(),
            Filled::of(app.sheet()),
        );
        assert_eq!(data.labels, ["Paid", "Tip"]);
        assert_eq!(
            numbers(&data),
            [vec![Some(3.0), Some(1.0)], vec![Some(9.0), None]]
        );
    }

    #[test]
    fn charts_are_saved_in_a_form_of_their_own_and_follow_their_cells() {
        let written = include_str!("../fixtures/v7/trip.table");
        let doc = Doc::of("id".into(), store::Saved::parse(written).unwrap());
        assert_eq!(store::Saved::of(&doc).json(), written);
        let mut s = doc.sheets[0].grid.clone();
        s.splice(Splice {
            cols: true,
            at: 0,
            count: 1,
        });
        let at = |s: &crate::engine::Sheet| -> Vec<_> {
            (s.charts().iter())
                .map(|c| (c.range.min.col, c.col, c.row))
                .collect()
        };
        assert_eq!(at(&s), [(1, 4, 1), (1, 4, 12)]);
        // It opens again with room for a chart that is far below the cells.
        let mut far = Doc::of("id".into(), store::Saved::parse(written).unwrap());
        far.sheets[0].grid.splice(Splice {
            cols: false,
            at: 5,
            count: 400,
        });
        let again = store::Saved::parse(&store::Saved::of(&far).json()).unwrap();
        assert!(again.sheets()[0].grid.rows() > 412 + 5);

        // The second one's cells go, and with them the chart. The first one's go on to the end.
        s.remove_rows(&Gone::new(&[0, 1]));
        assert_eq!(at(&s), [(1, 4, 0)]);
    }

    #[test]
    fn a_chart_is_printed_after_the_cells() {
        let mut w = Window::blank();
        w.rt.paste("Kind\tPaid\ntea\t3\nmilk\t9");
        w.frames(2);
        w.run("chart");
        w.rt.update(|app, tx| app.save_chart(tx));
        w.frames(2);
        let pages = crate::print::lay_out(&w.rt.state).unwrap();
        assert_eq!(pages.pages.len(), 2);
        let is_area = |item: &crate::print::Item| matches!(item, crate::print::Item::Area { .. });
        assert!(!pages.pages[0].iter().any(is_area));
        assert!(pages.pages[1].iter().any(is_area));

        w.run("select-all");
        w.run("clear");
        w.frames(2);
        assert_eq!(crate::print::lay_out(&w.rt.state).unwrap().pages.len(), 1);
    }
}

mod merges {
    use super::*;
    use crate::engine::refs::Gone;
    use crate::engine::{Sheet, Splice};

    fn ranges(s: &Sheet) -> Vec<String> {
        s.merges().iter().map(|m| m.range.to_string()).collect()
    }

    /// `Q1` over the three columns of a table, merged.
    fn titled() -> Window {
        let mut w = Window::blank();
        w.rt.paste("\tQ1\t\nb\t2\tx\na\t1\ty");
        w.frames(2);
        w.drag(w.at("A1"), w.at("C1"));
        w.run("merge");
        w.frames(2);
        w
    }

    #[test]
    fn merged_cells_are_one_to_select_type_in_and_undo() {
        let mut w = titled();
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1"]);
        assert_eq!(w.shown("A1"), "Q1");
        assert_eq!(w.selected(), "A1");
        // Pressing any of them selects them all, and arrows step over them.
        w.click_cell("C1");
        assert_eq!(w.rt.state.selected().to_string(), "A1:C1");
        w.press(Key::Right, Mods::default());
        assert_eq!(w.selected(), "D1");
        w.press(Key::Left, Mods::default());
        assert_eq!(w.selected(), "A1");
        w.press(Key::Down, Mods::default());
        assert_eq!(w.selected(), "A2");
        // A selection never cuts them in two.
        w.drag(w.at("B2"), w.at("B1"));
        assert_eq!(w.rt.state.selected().to_string(), "A1:C2");

        w.click_cell("B1");
        w.keys("Spring\n");
        assert_eq!(w.shown("A1"), "Spring");
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1"]);
        for _ in 0..2 {
            w.run("undo");
        }
        assert!(w.rt.state.sheet().merges().is_empty());
        assert_eq!(w.shown("B1"), "Q1");
    }

    #[test]
    fn merged_cells_are_copied_and_moved_whole() {
        let mut w = titled();
        w.run("copy");
        let text = w.rt.state.clip.as_ref().unwrap().text.clone();
        w.click_cell("A6");
        w.rt.paste(&text);
        w.frames(2);
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1", "A6:C6"]);
        assert_eq!(w.shown("A6"), "Q1");

        w.run("cut");
        w.click_cell("B9");
        w.rt.paste(&text);
        w.frames(2);
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1", "B9:D9"]);
        assert_eq!((w.shown("A6"), w.shown("B9")), ("".into(), "Q1".into()));

        // One value goes in as it would in a single cell.
        w.click_cell("B1");
        w.rt.paste("New");
        w.frames(2);
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1", "B9:D9"]);
        assert_eq!(w.shown("A1"), "New");
        // Filling goes over the ones that don't show.
        w.click_cell("A1");
        w.run("fill-right");
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1", "B9:D9"]);
        // More than one would be out of sight in them.
        w.rt.paste("One\tTwo");
        w.frames(2);
        assert_eq!(ranges(w.rt.state.sheet()), ["B9:D9"]);
        assert_eq!(w.shown("B1"), "Two");
    }

    #[test]
    fn a_formula_names_merged_cells_whole() {
        let mut w = titled();
        w.click_cell("E5");
        w.keys("=");
        w.drag(w.at("B1"), w.at("C1"));
        assert_eq!(w.rt.state.input.text, "=A1");
        w.drag(w.at("B1"), w.at("D2"));
        assert_eq!(w.rt.state.input.text, "=A1:D2");
    }

    #[test]
    fn pasted_merges_stay_within_what_a_sheet_can_have() {
        use crate::engine::refs::{MAX_COLS, MAX_ROWS};
        let mut w = titled();
        w.run("copy");
        let text = w.rt.state.clip.as_ref().unwrap().text.clone();
        let paste = |w: &mut Window, from: Pos, to: Pos| {
            w.rt.update(|app, tx| {
                app.change(tx, |s| {
                    s.enter(Pos::new(4, 1100), "last");
                    s.enter(Pos::new(MAX_COLS - 1, 0), "last");
                });
                app.select(from, to);
            });
            w.rt.paste(&text);
            w.frames(2);
        };
        // One more than there can be: nothing is pasted.
        paste(&mut w, pos("A1"), pos("C1001"));
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1"]);
        assert_eq!(w.shown("A2"), "b");
        let end = Pos::new(MAX_COLS - 2, 5);
        paste(&mut w, end, end);
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1", "ZY6:ZZ6"]);
        let saved = store::Saved::of(w.rt.state.doc()).json();
        assert!(store::Saved::parse(&saved).is_some());

        // A block at the end goes with its cells.
        let mut s = Sheet::default();
        s.merge(crate::engine::Rect::new(
            Pos::new(0, MAX_ROWS - 2),
            Pos::new(0, MAX_ROWS - 1),
        ));
        let mut t = s.clone();
        s.splice(Splice {
            cols: false,
            at: MAX_ROWS - 1,
            count: -1,
        });
        t.remove_rows(&Gone::new(&[MAX_ROWS - 1]));
        assert!(s.merges().is_empty() && t.merges().is_empty());
    }

    #[test]
    fn a_sort_leaves_merged_cells_alone() {
        let mut w = titled();
        w.click_cell("A2");
        w.run("sort-up");
        assert_eq!((w.shown("A1"), w.shown("A2")), ("Q1".into(), "b".into()));
        w.drag(w.at("A2"), w.at("C3"));
        w.run("sort-up");
        assert_eq!((w.shown("A2"), w.shown("C2")), ("a".into(), "y".into()));
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1"]);
    }

    #[test]
    fn merged_cells_are_saved_and_follow_what_is_inserted_and_deleted() {
        let written = include_str!("../fixtures/v8/trip.table");
        let doc = Doc::of("id".into(), store::Saved::parse(written).unwrap());
        assert_eq!(store::Saved::of(&doc).json(), written);
        let mut s = doc.sheets[0].grid.clone();
        let edit = |cols, at, count| Splice { cols, at, count };
        s.splice(edit(true, 1, 1));
        assert_eq!(ranges(&s), ["A1:D1", "A2:A4"]);
        // The first column goes, and what they show stays.
        s.splice(edit(true, 0, -1));
        assert_eq!(ranges(&s), ["A1:C1"]);
        assert_eq!(s.input(pos("A1")), "Trip");

        let mut s = doc.sheets[0].grid.clone();
        s.remove_rows(&Gone::new(&[1]));
        assert_eq!(ranges(&s), ["A1:C1", "A2:A3"]);
        assert_eq!(s.input(pos("A2")), "Food");
        s.enter(pos("A3"), "seen");
        assert_eq!(ranges(&s), ["A1:C1"]);
    }

    #[test]
    fn merged_cells_go_to_excel_and_back() {
        let mut w = titled();
        let (bytes, notes) = crate::workbook::written(w.rt.state.doc());
        assert!(notes.is_empty());
        importing::picked(&mut w, "import", "Mine.xlsx", &bytes);
        w.click("book-go");
        w.frames(2);
        assert_eq!(w.rt.state.doc().title, "Mine");
        assert_eq!(ranges(w.rt.state.sheet()), ["A1:C1"]);
        assert_eq!(w.shown("A1"), "Q1");
    }
}

#[test]
fn templates_add_up_and_take_what_is_typed() {
    let mut w = Window::open();
    // Each with its sheet of totals, a cell there, and what that comes to.
    let totals = [
        ("new-budget", 0, "C9", "1304.5"),
        ("new-expenses", 1, "D7", "36.5"),
        ("new-inventory", 1, "C6", "87"),
        ("new-project", 1, "B5", "3"),
        ("new-content", 1, "D6", "1"),
    ];
    assert_eq!(totals.map(|t| t.0), crate::templates::ALL.map(|t| t.0));
    for (id, on, cell, total) in totals {
        w.run(id);
        w.frames(2);
        assert_eq!(w.selected(), "A2");
        let saved = store::Saved::of(w.rt.state.doc()).json();
        assert!(store::Saved::parse(&saved).is_some(), "{id}");
        for k in 0..2 {
            let sheet = w.rt.state.doc().sheets[k].id;
            w.rt.update(|app, tx| app.show_sheet(sheet, tx));
            let app = &w.rt.state;
            assert!(app.broken.is_empty(), "{id}: {:?}", app.broken);
            let mut values = app.calc().values().values();
            assert!(
                !values.any(|c| matches!(c.value, Value::Err(_))),
                "{id}, sheet {k}"
            );
            if k == on {
                assert_eq!(w.shown(cell), total, "{id}");
            }
        }
    }
}

#[test]
fn an_expense_added_to_the_template_counts_until_it_is_paid_back() {
    let mut w = Window::open();
    w.run("new-expenses");
    w.frames(2);
    let [list, sums] = [0, 1].map(|k| w.rt.state.doc().sheets[k].id);
    let owed = |w: &mut Window, sheet| {
        w.rt.update(|app, tx| app.show_sheet(sheet, tx));
        w.shown("D7")
    };
    w.click_cell("C5");
    w.keys("Meals\t10\t");
    assert_eq!(owed(&mut w, sums), "46.5");
    w.rt.update(|app, tx| app.show_sheet(list, tx));
    w.click_cell("E5");
    w.keys("yes\n");
    assert_eq!(w.shown("E5"), "Yes");
    assert_eq!(owed(&mut w, sums), "36.5");
}

#[test]
fn a_table_goes_to_excel_and_back() {
    let mut w = Window::open();
    for (id, _) in crate::templates::ALL {
        w.run(id);
        w.frames(2);
        let shown = |w: &mut Window| {
            let sheets: Vec<_> = (w.rt.state.doc().sheets.iter())
                .map(|s| (s.id, s.name.clone()))
                .collect();
            let mut all = Vec::new();
            for (id, name) in sheets {
                w.rt.update(|app, tx| app.show_sheet(id, tx));
                let app = &w.rt.state;
                let cells = app.sheet().cells().keys();
                all.extend(cells.map(|p| {
                    let style = app.sheet().style(*p);
                    let looks = (style.bold, style.fill, style.color);
                    (name.clone(), *p, app.calc().display(app.sheet(), *p), looks)
                }));
            }
            all
        };
        let (bytes, notes) = crate::workbook::written(w.rt.state.doc());
        assert!(
            !notes.is_empty(),
            "{id} has limits, which a file leaves out"
        );
        let before = shown(&mut w);
        let tables = w.rt.state.docs.len();
        importing::picked(&mut w, "import", "Mine.xlsx", &bytes);
        assert!(w.rt.find("book-sheets").is_some());
        assert!(w.rt.find("book-notes").is_none(), "{id}");
        w.click("book-go");
        w.frames(2);
        assert_eq!(w.rt.state.docs.len(), tables + 1);
        assert_eq!(w.rt.state.doc().title, "Mine");
        assert_eq!(shown(&mut w), before, "{id}");
        let saved = store::Saved::of(w.rt.state.doc()).json();
        assert!(store::Saved::parse(&saved).is_some(), "{id}");
    }
}

mod health {
    use super::*;
    use crate::engine::health::check;

    /// How many false alarms there are in tables with no mistakes in them.
    #[test]
    fn samples_templates_and_old_tables_raise_no_alarm() {
        let mut w = Window::open();
        for (id, _) in crate::templates::ALL {
            w.run(id);
        }
        let old = WRITTEN_BY_0_2_0.map(|text| {
            let saved = store::Saved::parse(text).unwrap();
            Doc::with_sheets("id".into(), saved.title.clone(), 0, saved.sheets())
        });
        let mut calc = crate::engine::Calc::default();
        for doc in w.rt.state.docs.iter().chain(&old) {
            calc.run(&doc.book(), 46_000.0);
            let found = check(&doc.book(), &calc, Default::default());
            let said: Vec<_> = found.iter().map(|f| (f.at(), f.said.as_str())).collect();
            // The one with everything in it has a 42 that is set to text, below others that aren't.
            let is_everything = doc.title.starts_with("Everything");
            let real = [(pos("D6"), "1 number kept as text")];
            assert_eq!(said, real[..usize::from(is_everything)], "{}", doc.title);
        }
    }

    #[test]
    fn a_mistake_is_shown_and_fixed_in_one_step() {
        let mut w = Window::blank();
        w.rt.paste("Cost\n1\n2\n3\n=SUM(A2:A3)");
        w.frames(2);
        w.run("sheet-new");
        w.run("health");
        assert!(w.rt.find("health-fix-0").is_some());
        assert!(w.rt.find("health-fix-1").is_none());
        w.click("health-show-0");
        assert!(w.rt.state.checkup.is_none());
        assert_eq!(w.rt.state.doc().sheet().name, "Sheet 1");
        assert_eq!(w.rt.state.sel().active, pos("A5"));
        w.run("health");
        w.click("health-fix-0");
        assert_eq!(w.input("A5"), "=SUM(A2:A4)");
        assert!(w.rt.state.checkup.is_some());
        assert!(w.rt.find("health-fix-0").is_none());
        w.press(Key::Enter, Mods::NONE);
        assert!(w.rt.state.checkup.is_none());
        w.cmd('z');
        assert_eq!(w.input("A5"), "=SUM(A2:A3)");
    }

    #[test]
    fn a_table_changed_meanwhile_is_looked_at_again() {
        let mut w = Window::blank();
        w.rt.paste("Cost\n1\n2\n3\n=SUM(A2:A3)");
        w.frames(2);
        w.run("health");
        w.rt.update(|app, tx| app.change_at(0, 0, tx, |s| s.enter(pos("A5"), "=SUM(A2:A4)")));
        w.click("health-fix-0");
        assert!(w.rt.find("health-anew").is_some());
        assert!(w.rt.find("health-fix-0").is_none());
        assert_eq!(w.input("A5"), "=SUM(A2:A4)");
    }

    #[test]
    fn a_sheet_removed_elsewhere_leaves_the_list_open() {
        let mut w = Window::blank();
        w.run("sheet-new");
        w.rt.paste("Cost\n1\n2\n3\n=SUM(A2:A3)");
        w.frames(2);
        w.run("sheet-previous");
        w.run("health");
        assert!(w.rt.find("health-fix-0").is_some());
        let id = w.rt.state.doc().id.clone();
        let mut theirs = store::Saved::of(w.rt.state.doc()).sheets();
        theirs.truncate(1);
        let theirs = store::Saved::of(&Doc::with_sheets(id.clone(), "Theirs".into(), 0, theirs));
        w.rt.update(|app, tx| app.take(&id, theirs, tx));
        w.frames(2);
        w.click("health-fix-0");
        assert!(w.rt.find("health-anew").is_some());
        assert!(w.rt.find("health-fix-0").is_none());
    }
}

mod why {
    use super::*;

    /// A table that was saved with 1, 2 and 3 to add up, and now has a new row and a changed one.
    fn changed() -> Window {
        let mut w = Window::blank();
        w.rt.paste("Item\tCost\nTea\t1\nMilk\t2\nEggs\t3\nTotal\t=SUM(B2:B4)");
        w.frames(60);
        w.click_cell("B3");
        w.keys("5\n");
        w.click_cell("A4");
        w.run("row-above");
        w.keys("Jam\t4\n");
        w.frames(60);
        w
    }

    fn said(w: &Window) -> (String, String, Vec<(String, f64)>) {
        let told = w.rt.state.asked.as_ref().unwrap().told.as_ref().unwrap();
        let shares = told.shares.iter().map(|s| (s.place.clone(), s.by));
        (told.before.clone(), told.after.clone(), shares.collect())
    }

    #[test]
    fn a_total_is_told_change_by_change() {
        let mut w = changed();
        w.click_cell("B6");
        w.run("why");
        let shares = vec![("Row 4".into(), 4.0), ("B3, Milk".into(), 3.0)];
        assert_eq!(said(&w), ("6".into(), "13".into(), shares));
        w.click("why-show-1");
        assert!(w.rt.state.asked.is_none());
        assert_eq!(w.rt.state.sel().active, pos("B3"));
        // A cell without a number has nothing to tell, and nothing was changed by asking.
        let revision = w.rt.state.doc().revision;
        w.click_cell("A2");
        w.run("why");
        assert!(w.rt.state.asked.as_ref().unwrap().told.is_err());
        w.press(Key::Enter, Mods::NONE);
        assert!(w.rt.state.asked.is_none());
        assert_eq!(w.rt.state.doc().revision, revision);
    }

    #[test]
    fn a_table_changed_meanwhile_is_told_again() {
        let mut w = changed();
        w.click_cell("B6");
        w.run("why");
        w.rt.update(|app, tx| app.change_at(0, 0, tx, |s| s.enter(pos("B2"), "11")));
        w.click("why-show-0");
        assert!(w.rt.find("why-anew").is_some());
        assert_eq!(said(&w).2[0], ("B2, Tea".into(), 10.0));
    }

    #[test]
    fn the_last_version_with_another_number_is_found_and_any_can_be_picked() {
        let mut w = changed();
        w.click_cell("B6");
        // One kept since, where the total was already what it is.
        let app = &mut w.rt.state;
        let (id, text) = (app.doc().id.clone(), store::Saved::of(app.doc()).json());
        let later = crate::app::now_ms() + 1;
        crate::versions::keep(&mut app.prefs, &id, &text, later, later);
        assert_eq!(crate::versions::list(&app.prefs, &id).len(), 2);
        w.run("why");
        assert_eq!(said(&w).0, "6");
        importing::choose(&mut w, "why-version", "0");
        assert_eq!(said(&w), ("13".into(), "13".into(), vec![]));
        importing::choose(&mut w, "why-version", "1");
        assert_eq!(said(&w).0, "6");
    }

    #[test]
    fn a_table_without_versions_says_so() {
        let mut w = Window::blank();
        w.keys("5\n");
        w.click_cell("A1");
        w.run("why");
        assert!(w.rt.find("why-version").is_none());
        assert!(w.rt.state.asked.as_ref().unwrap().told.is_err());
    }
}

mod scenarios {
    use super::*;

    /// A loan with its rate selected.
    fn loan() -> Window {
        let mut w = Window::blank();
        w.rt.paste("Amount\t$1000\nRate\t5%\nInterest\t=B1*B2\nTotal\t=B1+B3");
        w.click_cell("B2");
        w
    }

    fn typed(w: &mut Window, key: &str, value: &str) {
        w.click(key);
        w.cmd('a');
        w.press(Key::Backspace, Mods::NONE);
        w.keys(value);
    }

    fn shown(w: &Window, k: usize) -> Vec<String> {
        w.rt.state.comparing.sets[k].shown.clone()
    }

    #[test]
    fn scenarios_are_compared_and_change_nothing_until_one_is_used() {
        let mut w = loan();
        w.run("scenarios");
        // What the rate changes is suggested.
        assert_eq!(shown(&w, 0), ["$50.00", "$1,050.00"]);
        typed(&mut w, "scenario-results", "B4");
        typed(&mut w, "scenario-0-0", "8");
        assert_eq!(shown(&w, 0), ["$1,080.00"]);
        w.click("scenario-add");
        typed(&mut w, "scenario-1-0", "2%");
        typed(&mut w, "scenario-results", "B3, B4");
        assert_eq!(shown(&w, 0), ["$80.00", "$1,080.00"]);
        assert_eq!(shown(&w, 1), ["$20.00", "$1,020.00"]);
        w.click("scenario-save");
        assert!(!w.rt.state.comparing.open);
        assert_eq!(
            (w.shown("B2"), w.shown("B4")),
            ("5%".into(), "$1,050.00".into())
        );

        w.run("scenarios");
        w.click("scenario-use-0");
        assert_eq!(
            (w.shown("B2"), w.shown("B4")),
            ("8%".into(), "$1,080.00".into())
        );
        w.run("undo");
        assert_eq!(w.shown("B2"), "5%");
        assert_eq!(w.rt.state.sheet().scenarios().sets.len(), 2);

        // Without any left, the table is saved as before.
        w.run("scenarios");
        w.click("scenario-remove-1");
        w.click("scenario-remove-0");
        w.click("scenario-save");
        assert!(w.rt.state.doc().is_plain());
    }

    #[test]
    fn scenarios_say_what_they_cannot_take() {
        let mut w = loan();
        w.run("scenarios");
        let revision = w.rt.state.doc().revision;
        for (key, value, fine) in [
            ("scenario-cells", "B3", "B2"),
            ("scenario-cells", "A1:Z99", "B2"),
            ("scenario-cells", "", "B2"),
            ("scenario-results", "nothing", "B4"),
            ("scenario-0-0", "=B1", "5%"),
        ] {
            typed(&mut w, key, value);
            w.click("scenario-save");
            assert!(w.rt.find("scenario-trouble").is_some(), "{key} {value}");
            typed(&mut w, key, fine);
            assert!(w.rt.find("scenario-trouble").is_none(), "{key} {fine}");
        }
        assert_eq!(w.rt.state.doc().revision, revision);
        // Another change to the table may have moved the cells.
        w.rt.update(|app, tx| app.change_at(0, 0, tx, |s| s.enter(pos("B1"), "$2000")));
        w.click("scenario-use-0");
        assert!(w.rt.find("scenario-trouble").is_some());
        assert!(w.rt.state.sheet().scenarios().is_none());
    }

    #[test]
    fn scenarios_close_when_their_sheet_is_removed_elsewhere() {
        let mut w = loan();
        w.run("scenarios");
        let id = w.rt.state.doc().sheet().id;
        w.rt.update(|app, tx| {
            app.edit_at(0, id, tx, |doc| {
                doc.sheets[0] = store::NamedSheet::new(77, "Other".into(), Default::default());
            });
        });
        w.frames(2);
        assert!(!w.rt.state.comparing.open);
    }

    #[test]
    fn scenarios_are_saved_in_a_form_of_their_own() {
        let written = include_str!("../fixtures/v9/loan.table");
        let doc = Doc::of("id".into(), store::Saved::parse(written).unwrap());
        assert_eq!(store::Saved::of(&doc).json(), written);
        let (_, notes) = crate::workbook::written(&doc);
        assert_eq!(notes.lines(), ["Scenarios (1)"]);
    }

    #[test]
    fn dates_in_scenarios_mean_the_same_everywhere() {
        let mut w = Window::blank();
        w.rt.state.dates = crate::engine::date::Order::Day;
        w.rt.paste("Start\t2026-04-05\nEnd\t=B1+30");
        w.click_cell("B1");
        w.run("scenarios");
        typed(&mut w, "scenario-0-0", "7/4/2026");
        w.click("scenario-save");
        assert_eq!(
            w.rt.state.sheet().scenarios().sets[0].values,
            ["2026-04-07"]
        );
    }
}

mod review {
    use serde_json::json;

    use super::*;

    /// A list a person made, which an agent then changed: two cells of Milk, and a new row.
    fn changed() -> Window {
        let mut w = Window::blank();
        w.rt.paste("Item\tEach\tCount\nTea\t$1\t1\nMilk\t$2\t2\nEggs\t$3\t3");
        w.frames(2);
        by_agent(
            &mut w,
            "write_cells",
            json!({"start": "B3", "rows": [["$5", 6]]}),
        );
        by_agent(&mut w, "append_rows", json!({"rows": [["Jam", "$4", 4]]}));
        w
    }

    fn by_agent(w: &mut Window, tool: &str, mut args: serde_json::Value) {
        args["table"] = json!(w.rt.state.doc().id);
        w.agent(tool, args).unwrap();
        w.frames(1);
    }

    fn cells(w: &Window) -> Vec<String> {
        let sheet = w.rt.state.sheet();
        let mut cells: Vec<_> = sheet.cells().iter().collect();
        cells.sort_by_key(|(p, _)| (p.row, p.col));
        cells
            .iter()
            .map(|(p, c)| format!("{p}={}", c.input))
            .collect()
    }

    #[test]
    fn changes_by_agents_are_kept_and_reverted_apart_from_a_persons() {
        let mut w = changed();
        assert_eq!(w.rt.state.agent_changes, 2);
        w.click_cell("C2");
        w.keys("9\n");
        w.click_cell("B5");
        w.keys("$8\n");
        w.click("review-open");
        w.click("review-revert-0");
        assert_eq!((w.input("B3"), w.input("C3")), ("$2", "2"));
        w.click("review-keep-0");
        assert_eq!(w.rt.state.agent_changes, 0);
        assert!(w.rt.find("review-bar").is_none());
        w.click("review-done");
        // The person's own edits stay, and one undo brings the agent's back, to review again.
        assert_eq!((w.input("C2"), w.input("B5")), ("9", "$8"));
        w.run("undo");
        assert_eq!(w.input("B3"), "$5");
        assert_eq!(w.rt.state.agent_changes, 2);
    }

    #[test]
    fn changes_by_agents_follow_rows_that_move() {
        let mut w = changed();
        w.click_cell("A1");
        w.run("row-above");
        w.click_cell("A3");
        w.click_cell("B3");
        w.run("sort-down");
        assert_eq!(w.rt.state.agent_changes, 2);
        w.click("review-open");
        w.click("review-revert-all");
        let all = cells(&w).join(" ");
        assert!(
            all.contains("Milk") && !all.contains("Jam") && !all.contains("$5"),
            "{all}"
        );
        let sheet = w.rt.state.sheet();
        let milk = (0..9)
            .find(|r| sheet.input(Pos::new(0, *r)) == "Milk")
            .unwrap();
        assert_eq!(sheet.input(Pos::new(1, milk)), "$2");
    }

    #[test]
    fn deleted_rows_come_back_until_a_person_changed_the_table() {
        for is_changed in [false, true] {
            let mut w = changed();
            by_agent(&mut w, "delete_rows_or_columns", json!({"at": "2"}));
            by_agent(
                &mut w,
                "sort_rows",
                json!({"column": "B", "descending": true}),
            );
            by_agent(
                &mut w,
                "update_table",
                json!({"title": "Shop", "header": true}),
            );
            assert!(!cells(&w).join(" ").contains("Tea"));
            if is_changed {
                w.click_cell("E1");
                w.keys("mine\n");
            }
            w.click("review-open");
            assert!(w.rt.find("review-note-0").is_some());
            w.click("review-revert-all");
            let all = cells(&w).join(" ");
            assert_eq!(
                all.contains("A2=Tea B2=$1 C2=1 A3=Milk B3=$2"),
                !is_changed,
                "{all}"
            );
            assert_eq!(all.contains("mine"), is_changed);
            assert!(!all.contains("Jam") && !all.contains("$5"), "{all}");
            assert_eq!(w.rt.state.doc().title == "Shop", is_changed);
            w.run("undo");
            assert!(cells(&w).join(" ").contains("Jam"));
        }
    }

    #[test]
    fn a_list_that_changed_meanwhile_is_not_acted_on() {
        let mut w = changed();
        w.click("review-open");
        by_agent(
            &mut w,
            "write_cells",
            json!({"start": "A2", "rows": [["Coffee"]]}),
        );
        w.click("review-revert-0");
        assert!(w.rt.find("review-anew").is_some());
        assert_eq!((w.input("A2"), w.input("B3")), ("Coffee", "$5"));
        w.click("review-keep-all");
        // What was kept doesn't come up again.
        w.run("undo");
        assert_eq!((w.input("A2"), w.rt.state.agent_changes), ("Tea", 0));
    }

    #[test]
    fn a_table_can_go_without_review() {
        let mut w = changed();
        w.click("review-open");
        w.click("review-on");
        w.click("review-done");
        by_agent(
            &mut w,
            "write_cells",
            json!({"start": "A4", "rows": [["Bread"]]}),
        );
        assert_eq!(w.rt.state.agent_changes, 2);
        w.click("review-open");
        w.click("review-keep-all");
        by_agent(
            &mut w,
            "write_cells",
            json!({"start": "A2", "rows": [["Coffee"]]}),
        );
        assert_eq!(w.rt.state.agent_changes, 0);
        // Nor is one the agent made itself, until a person changes it.
        let made = w
            .agent("create_table", json!({"title": "New", "rows": [["a"]]}))
            .unwrap();
        w.agent("open_table", json!({"table": made["id"]})).unwrap();
        by_agent(
            &mut w,
            "write_cells",
            json!({"start": "A2", "rows": [["b"]]}),
        );
        assert_eq!(w.rt.state.agent_changes, 0);
        w.click_cell("A3");
        w.keys("c\n");
        by_agent(
            &mut w,
            "write_cells",
            json!({"start": "A4", "rows": [["d"]]}),
        );
        assert_eq!(w.rt.state.agent_changes, 1);
    }

    #[test]
    fn what_is_typed_when_an_agent_opens_a_table_is_not_the_agents() {
        let mut w = changed();
        w.click("review-open");
        w.click("review-keep-all");
        let made = w.agent("create_table", json!({"title": "New"})).unwrap();
        w.rt.state.title = rune::TextEdit::new("Mine");
        let id = w.rt.state.doc().id.clone();
        w.agent("open_table", json!({"table": made["id"]})).unwrap();
        let doc = w.rt.state.docs.iter().find(|d| d.id == id).unwrap();
        assert_eq!((doc.title.as_str(), doc.review.is_some()), ("Mine", false));
    }
}

mod reminding {
    use super::*;

    #[test]
    fn a_calendar_file_holds_the_dates_in_view() {
        let mut w = Window::blank();
        w.rt.paste("What\tFrom\tEnds\nPhone\t2090-01-02\t2091-02-03\nGym\t2001-01-02\tnever");
        w.frames(2);
        w.run("header");
        w.click_cell("C2");
        w.run("reminders");
        assert!(w.rt.find("remind-sample-0").is_some());
        importing::choose(&mut w, "remind-date", "1");
        importing::choose(&mut w, "remind-alert", "2");
        // The table changes while the dialog is open. What was shown isn't saved.
        w.rt.update(|app, tx| app.change(tx, |s| s.enter(pos("B2"), "2090-01-09")));
        w.click("remind-go");
        assert!(w.rt.state.reminding.is_some());
        w.click("remind-go");
        assert!(w.rt.state.reminding.is_none());
        let path = std::env::temp_dir().join(format!("tables-remind-{}.ics", std::process::id()));
        w.rt.resolve_file_dialog(Some(path.clone())).unwrap();
        w.frames(2);
        let file = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(file.matches("BEGIN:VEVENT").count(), 1);
        for part in ["SUMMARY:Phone: From", "DATE:20900109", "TRIGGER:-P6DT15H"] {
            assert!(file.contains(part), "{file}");
        }
    }
}
