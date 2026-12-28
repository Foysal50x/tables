//! The dialog that cleans up a sheet: a look at what would change, then the change.

use rune::{El, LiveRegion, PopupItem, PopupMenu, Tx, col, el, row, text};
use rune_kit::{Dialog, Kit};

use crate::app::App;
use crate::engine::Rect;
use crate::engine::clean::{self, PART_LIMIT, Plan, SPLITS, Work};
use crate::engine::value::grouped;
use crate::store::SheetId;
use crate::theme::{Theme, font};
use crate::ui;

#[derive(Clone, Copy, PartialEq)]
enum Job {
    Trim,
    Repeats,
    Split(char),
}

pub struct Cleaning {
    /// The table and sheet it is for, and the table's revision that was looked at.
    on: (String, SheetId),
    revision: u64,
    job: Job,
    plan: Plan,
    /// How many formulas would lose what they read.
    broken: usize,
    trouble: Option<String>,
    /// The table changed since the last look, so this one is new.
    is_anew: bool,
}

impl Cleaning {
    fn can_go(&self) -> bool {
        self.plan.count > 0 && self.trouble.is_none()
    }
}

impl App {
    pub fn open_clean(&mut self) {
        self.look_for(Job::Trim);
    }

    /// Works out what a job would change, and shows it.
    fn look_for(&mut self, job: Job) {
        let (sheet, results) = (self.sheet(), self.calc());
        let plan = match job {
            Job::Trim => clean::trim(sheet, results, self.scope()),
            Job::Repeats => clean::repeats(sheet, results, self.scope()),
            Job::Split(at) => clean::split(sheet, results, self.sel().active.col, at),
        };
        let trouble = match &plan.work {
            Work::Split(s) if plan.count > 0 => s.room(sheet).err(),
            _ => None,
        };
        let broken = match &plan.work {
            Work::Rows(gone) => {
                let sheets = self.doc().sheets.iter();
                let on = &self.doc().sheet().name;
                clean::broken(sheets.map(|s| (s.name.as_str(), &s.grid)), on, gone)
            }
            _ => 0,
        };
        self.cleaning = Some(Cleaning {
            on: (self.doc().id.clone(), self.doc().sheet().id),
            revision: self.doc().revision,
            job,
            plan,
            broken,
            trouble,
            is_anew: false,
        });
    }

    /// The selected cells, or all in use when only one is selected.
    fn scope(&self) -> Rect {
        let sheet = self.sheet();
        let (cols, rows) = sheet.used();
        let all = Rect::new(
            crate::engine::Pos::new(0, 0),
            crate::engine::Pos::new(cols.max(1) - 1, rows.max(1) - 1),
        );
        let r = self.sel().rect();
        if r.is_single() {
            return all;
        }
        let mut r = sheet.trim(r);
        // Cells past the last in use hold nothing to clean.
        r.max.col = r.max.col.min(all.max.col).max(r.min.col);
        r.max.row = r.max.row.min(all.max.row).max(r.min.row);
        r
    }

    fn finish_clean(&mut self, tx: &mut Tx) {
        let Some(c) = &self.cleaning else { return };
        if c.on != (self.doc().id.clone(), self.doc().sheet().id) {
            self.cleaning = None;
            return;
        }
        if c.revision != self.doc().revision {
            // An agent or the shared folder changed it, and what was shown may be wrong now.
            self.look_for(c.job);
            if let Some(c) = &mut self.cleaning {
                c.is_anew = true;
            }
            return;
        }
        if !c.can_go() {
            return;
        }
        let Some(Cleaning { on, plan, .. }) = self.cleaning.take() else {
            return;
        };
        let (k, dates) = (self.doc().active(), self.dates);
        self.edit_at(self.open, on.1, tx, |doc| match &plan.work {
            Work::Cells(cells) => {
                let sheet = &mut doc.sheets[k].grid;
                for (p, input) in cells {
                    let mut cell = sheet.cell(*p).cloned().unwrap_or_default();
                    cell.input = input.as_str().into();
                    sheet.put(*p, cell);
                }
            }
            Work::Rows(gone) => doc.remove_rows(k, gone),
            Work::Split(split) => {
                if let Ok(room) = split.room(&doc.sheets[k].grid) {
                    doc.splice(k, room);
                    split.fill(&mut doc.sheets[k].grid, dates);
                }
            }
        });
        let n = plan.count;
        let done = match plan.work {
            Work::Cells(_) => format!("Trimmed {}.", counted(n, "cell")),
            Work::Rows(_) => format!("Removed {}.", counted(n, "row")),
            Work::Split(_) => format!("Split {}.", counted(n, "cell")),
        };
        tx.announce(done, LiveRegion::Polite);
    }

    /// Which cells a job looks at.
    fn scope_name(&self, job: Job) -> String {
        let is_all = self.sel().rect().is_single();
        match job {
            Job::Split(_) => {
                let c = self.sel().active.col;
                format!("Column {}", self.column_name(c))
            }
            Job::Trim if is_all => "The whole sheet".into(),
            Job::Repeats if is_all => "Compares whole rows".into(),
            Job::Trim => self.scope().to_string(),
            Job::Repeats => format!("Compares {} only", self.scope()),
        }
    }
}

fn counted(n: usize, what: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{} {what}{s}", grouped(n as f64, 0))
}

const JOBS: [&str; 3] = ["Trim Spaces", "Remove Repeated Rows", "Split Column"];

fn place(job: Job) -> usize {
    match job {
        Job::Trim => 0,
        Job::Repeats => 1,
        Job::Split(_) => 2,
    }
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let Some(c) = &app.cleaning else { return };
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.cleaning = None;
    let words = |s: String, muted: bool| {
        text(s)
            .font(font(12.0, 400.0))
            .color(if muted { t.muted } else { t.text })
    };
    let (job, n) = (c.job, c.plan.count);
    let name = JOBS[place(job)];
    let picker =
        ui::picker(t, "clean-job", name, name).on_press(move |_: &mut App, tx: &mut Tx| {
            let items = (JOBS.iter().enumerate())
                .map(|(i, name)| PopupItem::new(i.to_string(), *name).checked(i == place(job)));
            let menu = PopupMenu::new().items(items);
            tx.popup_menu(menu, "clean-job", |s: &mut App, id, _| {
                let job = match id {
                    Some("0") => Job::Trim,
                    Some("1") => Job::Repeats,
                    Some("2") => {
                        let col = s.sel().active.col;
                        Job::Split(clean::likely_split(s.sheet(), s.calc(), col))
                    }
                    _ => return,
                };
                s.look_for(job);
            });
        });
    let at = match job {
        Job::Split(at) => {
            let name = (SPLITS.iter().find(|(c, _)| *c == at)).map_or("", |(_, name)| *name);
            let label = format!("Split at {name}");
            Some(
                ui::picker(t, "clean-split", &label, &format!("At {name}")).on_press(
                    move |_: &mut App, tx: &mut Tx| {
                        let items = (SPLITS.iter().enumerate()).map(|(i, (c, name))| {
                            PopupItem::new(i.to_string(), *name).checked(*c == at)
                        });
                        let menu = PopupMenu::new().items(items);
                        tx.popup_menu(menu, "clean-split", |s: &mut App, id, _| {
                            let at = (id.and_then(|id| id.parse().ok()))
                                .and_then(|i: usize| SPLITS.get(i));
                            if let Some((at, _)) = at {
                                s.look_for(Job::Split(*at));
                            }
                        });
                    },
                ),
            )
        }
        _ => None,
    };
    let options = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(picker)
        .children(at)
        .child(el().grow(1.0))
        .child(words(app.scope_name(job), true).truncate().max_w(220.0));

    let (found, verb) = match (&c.plan.work, n) {
        (Work::Cells(_), 0) => ("No extra spaces.".into(), "Trim".into()),
        (Work::Rows(_), 0) => ("No repeated rows.".into(), "Remove".into()),
        (Work::Split(_), 0) => ("Nothing to split there.".into(), "Split".into()),
        (Work::Cells(_), _) => {
            let verb = if n == 1 { "has" } else { "have" };
            (
                format!("{} {verb} extra spaces.", counted(n, "cell")),
                format!("Trim {}", counted(n, "Cell")),
            )
        }
        (Work::Rows(_), _) => {
            let verb = if n == 1 { "repeats" } else { "repeat" };
            (
                format!(
                    "{} {verb} an earlier one. The first stays.",
                    counted(n, "row")
                ),
                format!("Remove {}", counted(n, "Row")),
            )
        }
        (Work::Split(s), _) => (
            format!("{} into {} columns.", counted(n, "cell"), s.width),
            format!("Split {}", counted(n, "Cell")),
        ),
    };
    let mut notes = Vec::new();
    if c.is_anew {
        notes.push("The table has changed. Check the changes again.".into());
    }
    notes.extend(c.trouble.clone());
    let compared = app.scope();
    if matches!(job, Job::Repeats) && n > 0 && compared.cols() < app.sheet().used().0 {
        notes.push("Whole rows go, with what they have in the other columns.".into());
    }
    if c.broken > 0 {
        let verb = if c.broken == 1 { "reads" } else { "read" };
        notes.push(format!(
            "{} {verb} cells that go, and can show #REF!.",
            counted(c.broken, "formula")
        ));
    }
    if matches!(&c.plan.work, Work::Split(s) if s.is_cut) {
        notes.push(format!(
            "There can be {PART_LIMIT} columns. The last keeps the rest."
        ));
    }
    let notes = notes.into_iter().enumerate().map(|(i, note)| {
        words(note, false)
            .key(format!("clean-note-{i}"))
            .wrap()
            .w_full()
    });

    let short = |s: &str| -> String {
        let mut line: String = (s.chars().take(80))
            .map(|c| if c == '\n' { '↵' } else { c })
            .collect();
        if s.chars().nth(80).is_some() {
            line.push('…');
        }
        line
    };
    let samples = (c.plan.samples.iter().enumerate()).map(|(i, s)| {
        let part = |s: String, muted| {
            words(s, muted)
                .truncate()
                .grow(1.0)
                .flex_basis(0.0)
                .min_w(0.0)
        };
        row()
            .key(format!("clean-sample-{i}"))
            .w_full()
            .h(24.0)
            .gap(12.0)
            .items_center()
            .child(words(s.at.clone(), true).w(64.0))
            .child(part(short(&s.before), false))
            .child(part(short(&s.after), matches!(job, Job::Repeats)))
    });
    let more = (n > c.plan.samples.len()).then(|| {
        let more = grouped((n - c.plan.samples.len()) as f64, 0);
        words(format!("And {more} more."), true)
    });
    let go = ui::push(t, "clean-go", &verb, true);
    let go = if c.can_go() {
        go.default_button().autofocus().on_press(App::finish_clean)
    } else {
        go.opacity(0.4).disabled(true)
    };
    Dialog::new("clean", "Clean Up")
        .open(true)
        .close_button(false)
        .fit()
        .width(560.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(close)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(options)
                .child(words(found, false).key("clean-found").role("status"))
                .children(notes)
                .child(col().w_full().children(samples).children(more)),
        )
        .footer(
            row()
                .gap(8.0)
                .child(ui::push(t, "clean-cancel", "Cancel", false).on_press(close))
                .child(go),
        )
        .build(&kit, layer);
}
