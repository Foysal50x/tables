//! The dialog that compares scenarios: values for a few cells side by side, with what each makes
//! of the results. The table stays as it is until one is used.

use std::collections::BTreeMap;

use rune::{Align, El, LiveRegion, TextEdit, Tx, col, el, icon, row, text, text_input};
use rune_kit::{Dialog, Kit};

use crate::app::{App, now_serial};
use crate::chart::typed_cells;
use crate::engine::scenario::{
    NAME_LIMIT, PLACE_LIMIT, SCENARIO_LIMIT, Scenario, Scenarios, fill, likely_results, name_of,
};
use crate::engine::sheet::Calc;
use crate::engine::{Pos, date};
use crate::store::SheetId;
use crate::theme::{Theme, font, icons};
use crate::ui;

const CELLS: &str = "scenario-cells";
const RESULTS: &str = "scenario-results";
/// How wide a scenario is, and how tall each of its lines.
const WIDE: f32 = 116.0;
const TALL: f32 = 28.0;
const CHANGED: &str = "The table has changed. Close this and open it again.";

/// Scenarios being compared.
#[derive(Default)]
pub struct Comparing {
    pub open: bool,
    /// The table and sheet they are for, and the revision they were opened in.
    on: (String, SheetId),
    revision: u64,
    now: f64,
    cells: TextEdit,
    results: TextEdit,
    /// The results are the likely ones until some are typed.
    is_likely: bool,
    pub sets: Vec<Draft>,
    trouble: Option<String>,
    /// The cells last read from the fields.
    inputs: Vec<Line>,
    outcomes: Vec<Line>,
    calc: Calc,
    /// Takes what is typed in a scenario that is gone.
    stray: TextEdit,
}

/// The cells that are changed, their values, and the results.
type Try = (Vec<Pos>, Vec<String>, Vec<Pos>);

/// A scenario as it is typed.
#[derive(Default)]
pub struct Draft {
    name: TextEdit,
    /// Also has the values of cells that were left out since, which can come back.
    values: BTreeMap<Pos, TextEdit>,
    /// What each result comes to, and what that was worked out from.
    pub shown: Vec<String>,
    from: Option<Try>,
}

/// A cell that is compared, and what it shows now.
struct Line {
    at: Pos,
    name: Option<String>,
    now: String,
}

impl Comparing {
    fn name(&mut self, k: usize) -> &mut TextEdit {
        match self.sets.get_mut(k) {
            Some(draft) => &mut draft.name,
            None => &mut self.stray,
        }
    }

    fn value(&mut self, k: usize, p: Pos) -> &mut TextEdit {
        match self.sets.get_mut(k) {
            Some(draft) => draft.values.entry(p).or_default(),
            None => &mut self.stray,
        }
    }
}

fn listed(places: &[Pos]) -> String {
    let names: Vec<String> = places.iter().map(Pos::to_string).collect();
    names.join(", ")
}

impl App {
    /// Compares the sheet's scenarios, or starts with one that changes the selected cells.
    pub fn open_scenarios(&mut self) {
        let all = self.sheet().scenarios().clone();
        let is_new = all.is_none();
        let cells = if is_new {
            let sheet = self.sheet();
            let mut cells = sheet.filled(self.selected());
            cells.retain(|p| {
                let cell = sheet.cell(*p);
                cell.is_some_and(|c| !c.input.is_empty() && !c.is_formula())
            });
            cells.sort_by_key(|p| (p.row, p.col));
            cells.truncate(PLACE_LIMIT);
            cells
        } else {
            all.cells
        };
        let sets = (all.sets.into_iter())
            .map(|s| Draft {
                name: TextEdit::new(s.name),
                values: (cells.iter().zip(&s.values))
                    .map(|(p, v)| (*p, TextEdit::new(self.retypable(v))))
                    .collect(),
                ..Draft::default()
            })
            .collect();
        self.comparing = Comparing {
            open: true,
            on: (self.doc().id.clone(), self.doc().sheet().id),
            revision: self.doc().revision,
            now: now_serial(),
            cells: TextEdit::new(listed(&cells)),
            results: TextEdit::new(listed(&all.results)),
            is_likely: is_new,
            sets,
            ..Comparing::default()
        };
        if is_new {
            self.add_scenario();
        } else {
            self.compare();
        }
    }

    /// Adds a scenario that has what the cells hold now.
    fn add_scenario(&mut self) {
        let c = &mut self.comparing;
        if c.sets.len() < SCENARIO_LIMIT {
            let is_taken = |name: &String| c.sets.iter().any(|d| d.name.text.trim() == name);
            let name = (1..)
                .map(|n| format!("Scenario {n}"))
                .find(|n| !is_taken(n));
            c.sets.push(Draft {
                name: TextEdit::new(name.unwrap_or_default()),
                ..Draft::default()
            });
        }
        self.compare();
    }

    fn is_comparing_here(&self) -> bool {
        self.comparing.on == (self.doc().id.clone(), self.doc().sheet().id)
            && self.comparing.revision == self.doc().revision
    }

    /// The cells typed in a field. The error says what is wrong with them.
    fn places(&self, typed: &str) -> Result<Vec<Pos>, String> {
        let mut places = Vec::new();
        let parts = typed.split([',', ';', ' ']).filter(|s| !s.is_empty());
        for part in parts {
            let range = typed_cells(part)
                .ok_or_else(|| format!("“{part}” isn’t a cell. Type cells such as B2, B4."))?;
            if range.cols() * range.rows() > PLACE_LIMIT as u32 {
                return Err(format!("Up to {PLACE_LIMIT} cells can be compared."));
            }
            for p in range.iter() {
                // Merged cells hold what they show in the first of them.
                let p = self.sheet().block(p).min;
                if !places.contains(&p) {
                    places.push(p);
                }
            }
        }
        if places.len() > PLACE_LIMIT {
            return Err(format!("Up to {PLACE_LIMIT} cells can be compared."));
        }
        Ok(places)
    }

    /// Works out what each scenario comes to, after something was typed.
    fn compare(&mut self) {
        let mut c = std::mem::take(&mut self.comparing);
        let is_here = {
            let doc = self.doc();
            c.on == (doc.id.clone(), doc.sheet().id) && c.revision == doc.revision
        };
        c.trouble = if is_here {
            self.try_scenarios(&mut c).err()
        } else {
            Some(CHANGED.into())
        };
        self.comparing = c;
    }

    fn try_scenarios(&self, c: &mut Comparing) -> Result<(), String> {
        let (doc, sheet, k) = (self.doc(), self.sheet(), self.doc().active());
        let cells = self.places(&c.cells.text)?;
        if let Some(p) = (cells.iter()).find(|p| sheet.cell(**p).is_some_and(|c| c.is_formula())) {
            return Err(format!("{p} holds a formula. Choose the cells it reads."));
        }
        let book = doc.book();
        if c.is_likely {
            let is_other = c.inputs.iter().map(|l| l.at).ne(cells.iter().copied());
            if is_other {
                c.results = TextEdit::new(listed(&likely_results(&book, k, &cells, c.now)));
            }
        }
        let results = self.places(&c.results.text)?;
        let line = |p: &Pos| Line {
            at: *p,
            name: name_of(self.calc(), *p),
            now: self.calc().display(sheet, *p),
        };
        c.inputs = cells.iter().map(line).collect();
        c.outcomes = results.iter().map(line).collect();
        for draft in &mut c.sets {
            for p in &cells {
                let now = || TextEdit::new(self.editable(*p));
                draft.values.entry(*p).or_insert_with(now);
            }
            let values = self.settled_values(draft, &cells);
            let from = (cells.clone(), values, results.clone());
            if draft.from.as_ref() == Some(&from) {
                continue;
            }
            let mut other = sheet.clone();
            fill(&mut other, &cells, &from.1);
            let mut changed = book.clone();
            changed[k].1 = &other;
            c.calc.run(&changed, c.now);
            let shown = results.iter().map(|p| c.calc.on(k).display(&other, *p));
            draft.shown = shown.collect();
            draft.from = Some(from);
        }
        if cells.is_empty() {
            return Err("Type the cells to change, such as B2, B4.".into());
        }
        Ok(())
    }

    /// A scenario's values as they are saved, where dates read the same on every computer.
    fn settled_values(&self, draft: &Draft, cells: &[Pos]) -> Vec<String> {
        let typed = cells.iter().map(|p| draft.values.get(p));
        typed
            .map(|v| v.map_or("", |v| v.text.trim()))
            .map(|v| date::settled(v, self.dates).unwrap_or_else(|| v.into()))
            .collect()
    }

    /// The scenarios as typed, or what is wrong with them.
    fn asked_scenarios(&mut self) -> Result<Scenarios, String> {
        self.compare();
        if let Some(why) = &self.comparing.trouble {
            return Err(why.clone());
        }
        let c = &self.comparing;
        let cells: Vec<Pos> = c.inputs.iter().map(|l| l.at).collect();
        let sets = (c.sets.iter().enumerate()).map(|(k, draft)| {
            let name = draft.name.text.trim();
            Scenario {
                name: if name.is_empty() {
                    format!("Scenario {}", k + 1)
                } else {
                    name.into()
                },
                values: self.settled_values(draft, &cells),
            }
        });
        let sets: Vec<Scenario> = sets.collect();
        if sets.is_empty() {
            return Ok(Scenarios::default());
        }
        if sets.iter().any(|s| s.name.chars().count() > NAME_LIMIT) {
            return Err("Make the scenario’s name shorter.".into());
        }
        let results = c.outcomes.iter().map(|l| l.at).collect();
        let all = Scenarios {
            cells,
            results,
            sets,
        };
        if !all.is_sound() {
            return Err("A scenario has values. It can’t have formulas.".into());
        }
        Ok(all)
    }

    fn save_scenarios(&mut self, tx: &mut Tx) {
        self.settle_scenarios(None, tx);
    }

    /// Saves the scenarios, and puts the values of one in the table if it is to be used, all as one
    /// change.
    fn settle_scenarios(&mut self, used: Option<usize>, tx: &mut Tx) {
        let all = match self.asked_scenarios() {
            Ok(all) => all,
            Err(why) => {
                self.comparing.trouble = Some(why);
                return;
            }
        };
        if !all.is_none() && !self.may_have_scenarios() {
            return;
        }
        // The question above may have been open for long.
        if !self.is_comparing_here() {
            self.comparing.trouble = Some(CHANGED.into());
            return;
        }
        self.comparing = Comparing::default();
        let used = used.and_then(|k| all.sets.get(k)).cloned();
        let cells = all.cells.clone();
        self.change(tx, |s| {
            if let Some(used) = &used {
                fill(s, &cells, &used.values);
            }
            s.set_scenarios(all);
        });
        let said = used.map_or("Saved.".into(), |s| format!("Used {}.", s.name));
        tx.announce(said, LiveRegion::Polite);
    }
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let c = &app.comparing;
    if !c.open {
        return;
    }
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.comparing = Comparing::default();
    let words = |s: String, ink| text(s).font(font(12.0, 400.0)).color(ink);
    let field = |key: String, edit: &TextEdit, asks: String| {
        text_input(edit, font(13.0, 400.0))
            .key(key)
            .label(asks)
            .color(t.text)
            .caret(t.accent, t.accent.alpha(0.25))
            .no_focus_ring()
            .single_line()
            .align_y(Align::Center)
            .min_w(0.0)
            .h(24.0)
            .px(6.0)
            .radius(6.0)
            .fill(t.field)
            .on_input_change(|s: &mut App, _: &mut Tx| s.compare())
            .on_submit(App::save_scenarios)
    };
    let places = |label: &str, input: El| {
        row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(words(label.into(), t.muted).w(110.0))
            .child(input.grow(1.0))
    };
    let line = || row().w_full().h(TALL).items_center();
    let named = |l: &Line| match &l.name {
        Some(name) => format!("{name}, {}", l.at),
        None => l.at.to_string(),
    };
    let label = |l: &Line| {
        let name = l.name.clone().unwrap_or_else(|| l.at.to_string());
        let place = (l.name.is_some()).then(|| words(l.at.to_string(), t.muted));
        line()
            .gap(6.0)
            .child(words(name, t.text).truncate().min_w(0.0))
            .children(place)
    };
    // What separates the results from the values above them.
    let rule = || el().w_full().h(1.0).fill(t.edge);

    let labels = col()
        .w(138.0)
        .child(line())
        .children(c.inputs.iter().map(label))
        .child(rule())
        .children(c.outcomes.iter().map(label));
    let now = |l: &Line| line().child(words(l.now.clone(), t.muted).truncate().min_w(0.0));
    let current = col()
        .w(96.0)
        .child(line().child(words("Now".into(), t.muted)))
        .children(c.inputs.iter().map(now))
        .child(rule())
        .children(c.outcomes.iter().map(now));

    let empty = TextEdit::default();
    let sets = c.sets.iter().enumerate().map(|(k, draft)| {
        let called = format!("Scenario {}", k + 1);
        let name = field(
            format!("scenario-name-{k}"),
            &draft.name,
            format!("Name of {called}"),
        )
        .grow(1.0)
        .on_edit(move |s: &mut App| s.comparing.name(k));
        let values = c.inputs.iter().enumerate().map(|(i, l)| {
            let at = l.at;
            let edit = draft.values.get(&at).unwrap_or(&empty);
            let input = field(
                format!("scenario-{k}-{i}"),
                edit,
                format!("{}, {}", named(l), draft.name.text),
            )
            .grow(1.0)
            .on_edit(move |s: &mut App| s.comparing.value(k, at));
            let input = if k == 0 && i == 0 {
                input.autofocus()
            } else {
                input
            };
            line().child(input)
        });
        let results = c.outcomes.iter().zip(&draft.shown).enumerate();
        let results = results.map(|(i, (l, shown))| {
            // What differs from now stands out.
            let ink = if *shown == l.now { t.muted } else { t.text };
            line()
                .key(format!("scenario-result-{k}-{i}"))
                .label(format!("{}, {}: {shown}", named(l), draft.name.text))
                .px(6.0)
                .child(words(shown.clone(), ink).truncate().min_w(0.0))
        });
        let use_it = ui::push(t, &format!("scenario-use-{k}"), "Use", false)
            .label(format!("Use {}", draft.name.text))
            .on_press(move |s: &mut App, tx: &mut Tx| s.settle_scenarios(Some(k), tx));
        let remove = ui::button(t, &format!("scenario-remove-{k}"), "Remove")
            .label(format!("Remove {}", draft.name.text))
            .min_w(0.0)
            .size(24.0, 24.0)
            .child(icon(&icons::CLOSE, 12.0).color(t.muted))
            .on_press(move |s: &mut App| {
                if k < s.comparing.sets.len() {
                    s.comparing.sets.remove(k);
                }
                s.compare();
            });
        col()
            .key(format!("scenario-{k}"))
            .w(WIDE)
            .shrink()
            .child(line().child(name))
            .children(values)
            .child(rule())
            .children(results)
            .child(
                row()
                    .w_full()
                    .pt(6.0)
                    .gap(4.0)
                    .items_center()
                    .child(use_it)
                    .child(remove),
            )
    });
    let sets = row()
        .key("scenario-sets")
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .items_start()
        .scroll_x()
        .children(sets);
    let add = (c.sets.len() < SCENARIO_LIMIT).then(|| {
        ui::push(t, "scenario-add", "Add Scenario", false).on_press(|s: &mut App, tx: &mut Tx| {
            s.add_scenario();
            let name = format!("scenario-name-{}", s.comparing.sets.len() - 1);
            tx.scroll_into_view(name.clone());
            tx.focus(name, true);
        })
    });
    let trouble = c.trouble.clone().map(|why| {
        words(why, t.text)
            .key("scenario-trouble")
            .role("status")
            .wrap()
            .w_full()
    });
    let cells = field(CELLS.into(), &c.cells, "Cells to Change".into())
        .on_edit(|s: &mut App| &mut s.comparing.cells);
    let cells = if c.inputs.is_empty() {
        cells.autofocus()
    } else {
        cells
    };
    let results = field(RESULTS.into(), &c.results, "Results to Compare".into())
        .on_edit(|s: &mut App| &mut s.comparing.results)
        .on_input_change(|s: &mut App, _: &mut Tx| {
            s.comparing.is_likely = false;
            s.compare();
        });

    Dialog::new("scenarios", "Scenarios")
        .open(true)
        .close_button(false)
        .fit()
        .width(660.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(close)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(places("Cells to change", cells))
                .child(places("Results to compare", results))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_start()
                        .child(labels)
                        .child(current)
                        .child(sets),
                )
                .children(trouble),
        )
        .footer(
            row()
                .w_full()
                .gap(8.0)
                .children(add)
                .child(el().grow(1.0))
                .child(ui::push(t, "scenario-cancel", "Cancel", false).on_press(close))
                .child(
                    ui::push(t, "scenario-save", "Save", true)
                        .default_button()
                        .on_press(App::save_scenarios),
                ),
        )
        .build(&kit, layer);
}
