//! The tables a person keeps, saved as they work: a preferences file natively, `localStorage` in
//! a browser.

use std::collections::BTreeSet;
#[cfg(not(target_arch = "wasm32"))]
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use rune::prefs::Prefs;
use serde::{Deserialize, Serialize};

use crate::app::now_ms;
use crate::engine::chart::{CHART_LIMIT, Chart};
use crate::engine::check::{CHECK_LIMIT, Check};
use crate::engine::eval::Values;
use crate::engine::filter::Filter;
use crate::engine::highlight::{RULE_LIMIT, Rule};
use crate::engine::merge::{self, Merge};
use crate::engine::refs::Gone;
use crate::engine::scenario::Scenarios;
use crate::engine::sheet::Frozen;
use crate::engine::{Cell, Link, Pos, Rect, Sheet, Splice, Style};
use crate::review::Review;
#[cfg(not(target_arch = "wasm32"))]
use crate::sync::Synced;
use crate::versions;

/// Names a sheet for as long as its workbook lives, however it's renamed or moved.
pub type SheetId = u64;

/// The only sheet of a table saved before there were several. Every Mac gives it the same id.
pub const FIRST: SheetId = 1;
/// The highest id a sheet can have. Files with a higher one are refused.
const LAST: SheetId = i64::MAX as SheetId;
pub const FIRST_NAME: &str = "Sheet 1";
/// How many changes to a table can be undone.
const UNDO_LIMIT: usize = 200;
/// The longest a sheet's name can be.
const NAME_LIMIT: usize = 100;
/// The most sheets a workbook can have.
pub const SHEET_LIMIT: usize = 200;

/// Whether a lone sheet has nothing the form for a single one can't say.
fn is_plain(s: &SavedSheet) -> bool {
    (s.id == FIRST && s.name == FIRST_NAME)
        && s.rules.is_empty()
        && s.filters.is_empty()
        && s.frozen.is_none()
        && s.checks.is_empty()
        && s.charts.is_empty()
        && s.merges.is_empty()
        && s.scenarios.is_none()
}

/// One sheet of a workbook, and how it's being looked at.
#[derive(Clone)]
pub struct NamedSheet {
    pub id: SheetId,
    pub name: String,
    pub grid: Sheet,
    /// Kept only while the app runs, as is `scroll`. Saving them would make looking at a table a
    /// change to sync.
    pub sel: Selection,
    pub scroll: [f32; 2],
}

impl NamedSheet {
    pub fn new(id: SheetId, name: String, grid: Sheet) -> Self {
        Self {
            id,
            name,
            grid,
            sel: Selection::cell(Pos::new(0, 0)),
            scroll: [0.0; 2],
        }
    }

    pub fn first(grid: Sheet) -> Self {
        Self::new(FIRST, FIRST_NAME.into(), grid)
    }

    /// Selects as much of `sel` as is on the sheet.
    pub fn select(&mut self, sel: Selection) {
        let (cols, rows) = (self.grid.cols(), self.grid.rows());
        let clamp = |p: Pos| Pos::new(p.col.min(cols - 1), p.row.min(rows - 1));
        self.sel = Selection {
            active: clamp(sel.active),
            far: clamp(sel.far),
        };
    }

    fn is_same(&self, other: &Self) -> bool {
        (self.id, &self.name) == (other.id, &other.name) && self.grid == other.grid
    }
}

/// A workbook: what the list calls a table.
pub struct Doc {
    pub id: String,
    pub title: String,
    /// Milliseconds since 1970, UTC.
    pub modified: i64,
    /// Never empty.
    pub sheets: Vec<NamedSheet>,
    /// Index into `sheets` of the one on screen.
    active: usize,
    pub undo: Vec<Step>,
    pub redo: Vec<Step>,
    /// Rises with every change, so a plan made against an older version can be told apart.
    pub revision: u64,
    /// When it was opened or made. Undo goes no further back.
    since: i64,
    /// What agents changed that no person has looked at.
    pub review: Option<Review>,
    /// An agent made it and no person has changed it, so there is nothing to compare with.
    pub is_agents: bool,
}

/// A whole workbook as it was. Sheets share their cells until one changes, so keeping many of
/// these is cheap.
#[derive(Clone)]
pub struct Step {
    title: String,
    sheets: Vec<NamedSheet>,
    /// The sheet the change was made to, which undoing it shows.
    on: SheetId,
    /// The sheet on screen, shown instead when `on` isn't there.
    shown: SheetId,
    pub review: Option<Review>,
}

impl Step {
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn sheets(&self) -> &[NamedSheet] {
        &self.sheets
    }
}

/// The active cell, and the opposite corner of the rectangle selected from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub active: Pos,
    pub far: Pos,
}

impl Selection {
    pub const fn cell(p: Pos) -> Self {
        Self { active: p, far: p }
    }

    pub fn rect(&self) -> crate::engine::Rect {
        crate::engine::Rect::new(self.active, self.far)
    }
}

/// Replaces the references that name a sheet, wherever they are.
fn relink(sheets: &mut [NamedSheet], name: &str, f: impl Fn(&Link) -> Option<Link>) {
    for sheet in sheets {
        sheet
            .grid
            .rewrite(|r| if r.names(name) { f(r) } else { Some(r.clone()) });
    }
}

impl Doc {
    pub fn new(id: String, title: String, modified: i64, sheet: Sheet) -> Self {
        Self::with_sheets(id, title, modified, vec![NamedSheet::first(sheet)])
    }

    pub fn with_sheets(id: String, title: String, modified: i64, sheets: Vec<NamedSheet>) -> Self {
        assert!(!sheets.is_empty());
        Self {
            id,
            title,
            modified,
            sheets,
            active: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            since: now_ms(),
            review: None,
            is_agents: false,
        }
    }

    pub fn of(id: String, saved: Saved) -> Self {
        let (title, modified) = (saved.title.clone(), saved.modified);
        Self::with_sheets(id, title, modified, saved.sheets())
    }

    /// The sheet on screen.
    pub fn sheet(&self) -> &NamedSheet {
        &self.sheets[self.active]
    }

    pub fn sheet_mut(&mut self) -> &mut NamedSheet {
        &mut self.sheets[self.active]
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn position(&self, id: SheetId) -> Option<usize> {
        self.sheets.iter().position(|s| s.id == id)
    }

    /// Puts a sheet on screen. Without it, one near where it was.
    pub fn activate(&mut self, id: SheetId) {
        self.active = (self.position(id)).unwrap_or(self.active.min(self.sheets.len() - 1));
    }

    /// An id no sheet of this workbook has, nor any its undo history remembers.
    pub fn fresh_id(&self, now: i64) -> SheetId {
        let steps = self.undo.iter().chain(&self.redo).flat_map(|s| &s.sheets);
        let used: BTreeSet<SheetId> = self.sheets.iter().chain(steps).map(|s| s.id).collect();
        let next = used.last().map_or(FIRST, |id| id.saturating_add(1));
        let id = next.max(now.max(0) as SheetId);
        if id <= LAST {
            return id;
        }
        // A file from elsewhere can hold the last id there is.
        (FIRST..=LAST)
            .find(|id| !used.contains(id))
            .expect("there are more ids than sheets")
    }

    fn is_taken(&self, name: &str, except: Option<SheetId>) -> bool {
        let name = name.to_lowercase();
        (self.sheets.iter()).any(|s| Some(s.id) != except && s.name.to_lowercase() == name)
    }

    /// Whether it has more than a lone sheet that was never renamed.
    pub fn has_sheets(&self) -> bool {
        !matches!(&self.sheets[..], [s] if s.id == FIRST && s.name == FIRST_NAME)
    }

    /// Whether it is saved in the form older versions can read.
    pub fn is_plain(&self) -> bool {
        !(self.has_sheets()
            || self.has_rules()
            || self.has_filters()
            || self.has_frozen()
            || self.has_checks()
            || self.has_charts()
            || self.has_merges()
            || self.has_scenarios())
    }

    /// Whether any sheet has scenarios, which takes the newest form.
    pub fn has_scenarios(&self) -> bool {
        self.sheets.iter().any(|s| !s.grid.scenarios().is_none())
    }

    /// Whether any sheet has merged cells, which takes a newer form.
    pub fn has_merges(&self) -> bool {
        self.sheets.iter().any(|s| !s.grid.merges().is_empty())
    }

    /// Whether any sheet has charts, which takes a newer form.
    pub fn has_charts(&self) -> bool {
        self.sheets.iter().any(|s| !s.grid.charts().is_empty())
    }

    /// Whether any sheet checks what its cells hold, which takes a newer form.
    pub fn has_checks(&self) -> bool {
        self.sheets.iter().any(|s| !s.grid.checks().is_empty())
    }

    /// Whether any sheet has frozen rows or columns, which takes a newer form.
    pub fn has_frozen(&self) -> bool {
        self.sheets.iter().any(|s| !s.grid.frozen.is_none())
    }

    /// Whether any sheet has a filter, which takes a newer form.
    pub fn has_filters(&self) -> bool {
        self.sheets.iter().any(|s| !s.grid.filters().is_empty())
    }

    /// Whether any sheet highlights cells, which takes a newer form.
    pub fn has_rules(&self) -> bool {
        self.sheets.iter().any(|s| !s.grid.rules().is_empty())
    }

    /// Every sheet by name, as [`crate::engine::Calc::run`] takes them.
    pub fn book(&self) -> Vec<(&str, &Sheet)> {
        (self.sheets.iter())
            .map(|s| (s.name.as_str(), &s.grid))
            .collect()
    }

    pub fn names(&self) -> Vec<&str> {
        self.sheets.iter().map(|s| s.name.as_str()).collect()
    }

    /// Inserts or deletes rows or columns of sheet `k`. Formulas on every sheet follow the cells
    /// they name.
    pub fn splice(&mut self, k: usize, edit: Splice) {
        if let Some(review) = &mut self.review {
            review.note_splice(&self.sheets[k], edit);
        }
        self.arrange(k, |sheets, k| {
            sheets[k].grid.splice(edit);
            let name = sheets[k].name.clone();
            relink(sheets, &name, |r| r.with(r.cells.spliced(edit)));
        });
    }

    /// Removes rows of sheet `k` together. Formulas on every sheet follow the cells they name.
    pub fn remove_rows(&mut self, k: usize, gone: &Gone) {
        self.arrange(k, |sheets, k| {
            sheets[k].grid.remove_rows(gone);
            let name = sheets[k].name.clone();
            relink(sheets, &name, |r| r.with(r.cells.without(gone)));
        });
    }

    /// Reorders the rows of `region` on sheet `k` by one column, going by `values`.
    pub fn sort(&mut self, k: usize, region: Rect, col: u32, descending: bool, values: &Values) {
        if let Some(review) = &mut self.review {
            review.note_sort(&self.sheets[k], region, col);
        }
        self.arrange(k, |sheets, k| {
            let NamedSheet { name, grid, .. } = &mut sheets[k];
            grid.sort(name, region, col, descending, values);
        });
    }

    /// Renames sheet `k`, in formulas too.
    pub fn rename_sheet(&mut self, k: usize, name: String) {
        if let Some(review) = &mut self.review {
            review.note_rename(&self.sheets[k].name, &name);
        }
        self.arrange(k, |sheets, k| {
            let old = std::mem::replace(&mut sheets[k].name, name.clone());
            relink(sheets, &old, |r| Some(r.on(Some(&name))));
        });
    }

    /// Deletes sheet `k`. Formulas that read it show #REF!, so a new sheet with its name can't
    /// take its place unnoticed.
    pub fn remove_sheet(&mut self, k: usize) {
        self.arrange(k, |sheets, k| {
            let gone = sheets.remove(k);
            relink(sheets, &gone.name, |_| None);
        });
    }

    /// Moves cells of sheet `k` about, also in what a review compares with, so that the same cells
    /// stay side by side.
    fn arrange(&mut self, k: usize, f: impl Fn(&mut Vec<NamedSheet>, usize)) {
        let id = self.sheets[k].id;
        f(&mut self.sheets, k);
        if let Some(review) = &mut self.review {
            for sheets in [&mut review.was, &mut review.last] {
                if let Some(k) = sheets.iter().position(|s| s.id == id) {
                    f(sheets, k);
                }
            }
        }
    }

    /// Has a review take in the change just made, and ends it once nothing is left of it.
    pub fn follow(&mut self, by_agent: bool) {
        let Some(review) = &mut self.review else {
            return;
        };
        review.begin(by_agent);
        review.follow(&self.title, &self.sheets);
        if review.is_done(&self.sheets) {
            self.review = None;
        }
    }

    /// A name for a sheet as it will be kept, or what is wrong with it. `except` may have it now.
    pub fn check_name(&self, name: &str, except: Option<SheetId>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            Err("A sheet needs a name.".into())
        } else if name.chars().count() > NAME_LIMIT {
            Err(format!("A sheet’s name can have {NAME_LIMIT} characters."))
        } else if name.chars().any(char::is_control) {
            Err("A sheet’s name has to fit on one line.".into())
        } else if self.is_taken(name, except) {
            Err(format!("There is already a sheet named “{name}”."))
        } else {
            Ok(name.into())
        }
    }

    /// `Sheet 2`, or the next number that is free.
    pub fn next_name(&self) -> String {
        (self.sheets.len() + 1..)
            .map(|n| format!("Sheet {n}"))
            .find(|n| !self.is_taken(n, None))
            .expect("numbers don't run out")
    }

    /// `name`, or with a number after it when another sheet has it.
    pub fn free_name(&self, name: &str) -> String {
        let clean: String = name.chars().filter(|c| !c.is_control()).collect();
        let base: String = clean.trim().chars().take(NAME_LIMIT - 8).collect();
        let base = base.trim();
        if base.is_empty() {
            return self.next_name();
        }
        std::iter::once(base.to_string())
            .chain((2..).map(|n| format!("{base} {n}")))
            .find(|n| !self.is_taken(n, None))
            .expect("numbers don't run out")
    }

    pub fn step(&self, on: SheetId) -> Step {
        Step {
            title: self.title.clone(),
            sheets: self.sheets.clone(),
            on,
            shown: self.sheet().id,
            review: self.review.clone(),
        }
    }

    /// Keeps a step to undo, and only so many.
    pub fn push_undo(&mut self, step: Step) {
        self.undo.push(step);
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
    }

    /// Becomes a version from elsewhere, looked at as this one was. It can be undone.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn take(&mut self, saved: Saved) {
        let shown = self.sheet().id;
        self.push_undo(self.step(shown));
        self.redo.clear();
        (self.title, self.modified) = (saved.title.clone(), saved.modified);
        let mut sheets = saved.sheets();
        for sheet in &mut sheets {
            if let Some(k) = self.position(sheet.id) {
                sheet.scroll = self.sheets[k].scroll;
                sheet.select(self.sheets[k].sel);
            }
        }
        self.sheets = sheets;
        self.activate(shown);
        self.revision += 1;
        self.is_agents = false;
        self.follow(false);
    }

    pub fn is_titled(&self, step: &Step) -> bool {
        self.title == step.title
    }

    pub fn is_same(&self, step: &Step) -> bool {
        self.title == step.title
            && self.sheets.len() == step.sheets.len()
            && (self.sheets.iter().zip(&step.sheets)).all(|(a, b)| a.is_same(b))
    }

    /// Goes back to a step, showing the sheet it was on, and returns the way back again.
    pub fn go_to(&mut self, step: Step) -> Step {
        let back = self.step(step.on);
        self.title = step.title;
        self.review = step.review;
        self.sheets = step.sheets;
        for sheet in &mut self.sheets {
            if let Some(now) = back.sheets.iter().find(|s| s.id == sheet.id) {
                sheet.scroll = now.scroll;
                // Other sheets stay as they are being looked at.
                if sheet.id != step.on {
                    sheet.select(now.sel);
                }
            }
        }
        let has = |id| self.sheets.iter().any(|s| s.id == id);
        self.activate(if has(step.on) { step.on } else { step.shown });
        back
    }
}

/// A table as written to disk.
///
/// One with a single plain sheet is written as it was before there were several, to the byte: the
/// official app can open it, and the hashes syncing keeps still hold. Any other is written in a
/// form that app can't mistake for its own. It would show one sheet and drop the rest on saving.
#[derive(Clone)]
pub struct Saved {
    pub title: String,
    pub modified: i64,
    sheets: Vec<SavedSheet>,
}

type SavedCells = Vec<(u32, u32, String, Style)>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedSheet {
    id: SheetId,
    name: String,
    header: bool,
    widths: Vec<(u32, f32)>,
    cells: SavedCells,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    filters: Vec<Filter>,
    #[serde(default, skip_serializing_if = "Frozen::is_none")]
    frozen: Frozen,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    checks: Vec<Check>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    charts: Vec<Chart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    merges: Vec<Merge>,
    #[serde(default, skip_serializing_if = "Scenarios::is_none")]
    scenarios: Scenarios,
}

/// The form with a single sheet. A field it doesn't know means a newer version wrote it, and
/// reading on would drop that field at the next save.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Single {
    title: String,
    modified: i64,
    header: bool,
    widths: Vec<(u32, f32)>,
    cells: SavedCells,
}

#[derive(Serialize)]
struct SingleRef<'a> {
    title: &'a str,
    modified: i64,
    header: bool,
    widths: &'a [(u32, f32)],
    cells: &'a SavedCells,
}

const VERSION: u32 = 2;
/// The same with highlight rules.
const WITH_RULES: u32 = 3;
/// The same with filters.
const WITH_FILTERS: u32 = 4;
/// The same with frozen rows and columns.
const WITH_FROZEN: u32 = 5;
/// The same with checks.
const WITH_CHECKS: u32 = 6;
/// The same with charts.
const WITH_CHARTS: u32 = 7;
/// The same with merged cells.
const WITH_MERGES: u32 = 8;
/// The same with scenarios.
const WITH_SCENARIOS: u32 = 9;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Several {
    version: u32,
    title: String,
    modified: i64,
    sheets: Vec<SavedSheet>,
}

#[derive(Serialize)]
struct SeveralRef<'a> {
    version: u32,
    title: &'a str,
    modified: i64,
    sheets: &'a [SavedSheet],
}

/// Whether filters make sense, with no more than one for a column.
fn are_sound(filters: &[Filter]) -> bool {
    let cols: BTreeSet<u32> = filters.iter().map(|f| f.col).collect();
    cols.len() == filters.len() && filters.iter().all(Filter::is_sound)
}

impl Saved {
    pub fn of(doc: &Doc) -> Self {
        let sheet = |s: &NamedSheet| SavedSheet {
            id: s.id,
            name: s.name.clone(),
            header: s.grid.header,
            widths: s.grid.widths().iter().map(|(c, w)| (*c, *w)).collect(),
            cells: (s.grid.cells().iter())
                .map(|(p, c)| (p.col, p.row, c.input.to_string(), c.style))
                .collect(),
            rules: s.grid.rules().to_vec(),
            filters: s.grid.filters().to_vec(),
            frozen: s.grid.frozen,
            checks: s.grid.checks().to_vec(),
            charts: s.grid.charts().to_vec(),
            merges: s.grid.merges().to_vec(),
            scenarios: s.grid.scenarios().clone(),
        };
        Self {
            title: doc.title.clone(),
            modified: doc.modified,
            sheets: doc.sheets.iter().map(sheet).collect(),
        }
    }

    pub fn parse(json: &str) -> Option<Self> {
        if let Ok(s) = serde_json::from_str::<Single>(json) {
            return Some(Self {
                title: s.title,
                modified: s.modified,
                sheets: vec![SavedSheet {
                    id: FIRST,
                    name: FIRST_NAME.into(),
                    header: s.header,
                    widths: s.widths,
                    cells: s.cells,
                    rules: Vec::new(),
                    filters: Vec::new(),
                    frozen: Frozen::default(),
                    checks: Vec::new(),
                    charts: Vec::new(),
                    merges: Vec::new(),
                    scenarios: Scenarios::default(),
                }],
            });
        }
        let s: Several = serde_json::from_str(json).ok()?;
        let ids: BTreeSet<SheetId> = s.sheets.iter().map(|s| s.id).collect();
        let names: BTreeSet<String> = s.sheets.iter().map(|s| s.name.to_lowercase()).collect();
        let sound = (VERSION..=WITH_SCENARIOS).contains(&s.version)
            && (s.version >= WITH_RULES || s.sheets.iter().all(|s| s.rules.is_empty()))
            && (s.version >= WITH_FILTERS || s.sheets.iter().all(|s| s.filters.is_empty()))
            && (s.version >= WITH_FROZEN || s.sheets.iter().all(|s| s.frozen.is_none()))
            && (s.version >= WITH_CHECKS || s.sheets.iter().all(|s| s.checks.is_empty()))
            && (s.version >= WITH_CHARTS || s.sheets.iter().all(|s| s.charts.is_empty()))
            && (s.version >= WITH_MERGES || s.sheets.iter().all(|s| s.merges.is_empty()))
            && (s.version >= WITH_SCENARIOS || s.sheets.iter().all(|s| s.scenarios.is_none()))
            && (s.sheets.iter()).all(|s| are_sound(&s.filters) && s.frozen.is_sound())
            && (s.sheets.iter())
                .all(|s| s.rules.len() <= RULE_LIMIT && s.rules.iter().all(Rule::is_sound))
            && (s.sheets.iter())
                .all(|s| s.checks.len() <= CHECK_LIMIT && s.checks.iter().all(Check::is_sound))
            && (s.sheets.iter())
                .all(|s| s.charts.len() <= CHART_LIMIT && s.charts.iter().all(Chart::is_sound))
            && s.sheets.iter().all(|s| merge::are_sound(&s.merges))
            && (s.sheets.iter())
                .all(|s| s.scenarios == Scenarios::default() || s.scenarios.is_sound())
            && !s.sheets.is_empty()
            && ids.len() == s.sheets.len()
            && names.len() == s.sheets.len()
            && (s.sheets.iter()).all(|s| s.id <= LAST && !s.name.trim().is_empty());
        sound.then_some(Self {
            title: s.title,
            modified: s.modified,
            sheets: s.sheets,
        })
    }

    /// Whether the form for a single sheet holds all there is.
    fn is_single(&self) -> bool {
        matches!(&self.sheets[..], [s] if is_plain(s))
    }

    /// Versions from before there were rules, filters, frozen rows or checks refuse the form that has
    /// them, rather than drop them.
    fn version(&self) -> u32 {
        if self.sheets.iter().any(|s| !s.scenarios.is_none()) {
            WITH_SCENARIOS
        } else if self.sheets.iter().any(|s| !s.merges.is_empty()) {
            WITH_MERGES
        } else if self.sheets.iter().any(|s| !s.charts.is_empty()) {
            WITH_CHARTS
        } else if self.sheets.iter().any(|s| !s.checks.is_empty()) {
            WITH_CHECKS
        } else if self.sheets.iter().any(|s| !s.frozen.is_none()) {
            WITH_FROZEN
        } else if self.sheets.iter().any(|s| !s.filters.is_empty()) {
            WITH_FILTERS
        } else if self.sheets.iter().any(|s| !s.rules.is_empty()) {
            WITH_RULES
        } else {
            VERSION
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_sheet(&self, id: SheetId) -> bool {
        self.sheets.iter().any(|s| s.id == id)
    }

    fn is_empty(&self) -> bool {
        self.sheets.iter().all(|s| s.cells.is_empty())
    }

    /// Whether two have the same sheets, whatever their names and dates.
    fn has_same_sheets(&self, other: &Self) -> bool {
        let bare = |s: &Self| {
            let sheets = s.sheets.clone();
            let (title, modified) = (String::new(), 0);
            Self {
                title,
                modified,
                sheets,
            }
            .json()
        };
        bare(self) == bare(other)
    }

    pub fn json(&self) -> String {
        let (title, modified) = (self.title.as_str(), self.modified);
        if self.is_single() {
            let s = &self.sheets[0];
            serde_json::to_string(&SingleRef {
                title,
                modified,
                header: s.header,
                widths: &s.widths,
                cells: &s.cells,
            })
        } else {
            serde_json::to_string(&SeveralRef {
                version: self.version(),
                title,
                modified,
                sheets: &self.sheets,
            })
        }
        .expect("a table has no maps with odd keys")
    }

    pub fn sheets(self) -> Vec<NamedSheet> {
        (self.sheets.into_iter())
            .map(|s| {
                let mut grid = Sheet::default();
                grid.header = s.header;
                grid.set_rules(s.rules);
                grid.set_filters(s.filters);
                grid.frozen = s.frozen;
                grid.set_checks(s.checks);
                for (col, w) in s.widths {
                    grid.set_width(col, w);
                }
                grid.set_charts(s.charts);
                for (col, row, input, style) in s.cells {
                    grid.put(
                        Pos::new(col, row),
                        Cell {
                            input: input.into(),
                            style,
                        },
                    );
                }
                grid.set_merges(s.merges);
                grid.set_scenarios(s.scenarios);
                NamedSheet::new(s.id, s.name, grid)
            })
            .collect()
    }
}

const IDS: &str = "tables";

fn key(id: &str) -> String {
    format!("table.{id}")
}

pub fn load(prefs: &Prefs) -> Option<Vec<Doc>> {
    let ids: String = prefs.get(IDS)?;
    let docs = ids.split_whitespace().filter_map(|id| {
        let saved = Saved::parse(&prefs.get::<String>(&key(id))?)?;
        Some(Doc::of(id.into(), saved))
    });
    Some(docs.collect())
}

/// The last copy of a table with a single sheet, from before it got more.
fn single_key(id: &str) -> String {
    format!("single.{id}")
}

pub fn save(prefs: &mut Prefs, doc: &Doc) -> bool {
    let now = now_ms();
    let is_due = versions::is_due(prefs, &doc.id, now, doc.since);
    write(prefs, doc, is_due.then_some(now))
}

/// Saves a table over one it didn't come from by editing, which is always kept as a version.
pub fn save_over(prefs: &mut Prefs, doc: &Doc) -> bool {
    write(prefs, doc, Some(now_ms()))
}

/// Saves a table. With the time `keep`, what was saved before becomes a version.
fn write(prefs: &mut Prefs, doc: &Doc, keep: Option<i64>) -> bool {
    let saved = Saved::of(doc);
    let needed = keep.is_some() || !saved.is_single();
    let before = (needed.then(|| prefs.get::<String>(&key(&doc.id)))).flatten();
    if let Some(before) = &before
        && !saved.is_single()
        && serde_json::from_str::<Single>(before).is_ok()
    {
        // The way back to an app that knows only single sheets.
        prefs.set(&single_key(&doc.id), before).ok();
    }
    let json = saved.json();
    while prefs.set(&key(&doc.id), &json).is_err() {
        // Where they share their room, the table matters more than its past.
        if !versions::make_room(prefs) {
            return false;
        }
    }
    // After the table, so a version never takes the room the table needs.
    if let (Some(now), Some(before)) = (keep, before)
        && let Some(old) = Saved::parse(&before)
        && !old.is_empty()
        && !old.has_same_sheets(&saved)
    {
        versions::keep(prefs, &doc.id, &before, old.modified, now);
    }
    true
}

/// Every table as written, by id.
#[cfg(not(target_arch = "wasm32"))]
pub fn raw(prefs: &Prefs) -> BTreeMap<String, String> {
    let ids: String = prefs.get(IDS).unwrap_or_default();
    ids.split_whitespace()
        .filter_map(|id| Some((id.to_string(), prefs.get(&key(id))?)))
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
const FOLDER: &str = "folder";
#[cfg(not(target_arch = "wasm32"))]
const SYNCED: &str = "synced";

/// The folder tables are kept in step with, and what was last agreed with it.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_link(prefs: &Prefs) -> (Option<PathBuf>, Synced) {
    let synced = prefs.get::<String>(SYNCED);
    (
        prefs.get::<String>(FOLDER).map(PathBuf::from),
        (synced.and_then(|s| serde_json::from_str(&s).ok())).unwrap_or_default(),
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub fn save_link(prefs: &mut Prefs, dir: Option<&Path>, synced: &Synced) {
    let Some(dir) = dir else {
        prefs.remove(FOLDER).ok();
        prefs.remove(SYNCED).ok();
        return;
    };
    let synced = serde_json::to_string(synced).unwrap_or_default();
    prefs.set(SYNCED, &synced).ok();
    prefs.set(FOLDER, &dir.to_string_lossy().into_owned()).ok();
}

/// Whether something is saved under a table's id that this version can't read, such as a damaged
/// table or one from a newer version.
pub fn is_unreadable(prefs: &Prefs, id: &str) -> bool {
    (prefs.get::<String>(&key(id))).is_some_and(|text| Saved::parse(&text).is_none())
}

/// How many listed tables this version can't read.
pub fn unreadable(prefs: &Prefs) -> usize {
    let ids: String = prefs.get(IDS).unwrap_or_default();
    ids.split_whitespace()
        .filter(|id| is_unreadable(prefs, id))
        .count()
}

/// Lists the tables there are. Ones that can't be read stay listed, or syncing would take them to
/// be deleted here and delete them everywhere.
pub fn save_ids(prefs: &mut Prefs, docs: &[Doc]) -> bool {
    let before: String = prefs.get(IDS).unwrap_or_default();
    let mut ids: Vec<&str> = docs.iter().map(|d| d.id.as_str()).collect();
    ids.extend(
        (before.split_whitespace())
            .filter(|id| docs.iter().all(|d| d.id != *id) && is_unreadable(prefs, id)),
    );
    prefs.set(IDS, &ids.join(" ")).is_ok()
}

pub fn remove(prefs: &mut Prefs, id: &str) -> bool {
    versions::forget(prefs, id);
    prefs.remove(&single_key(id)).ok();
    prefs.remove(&key(id)).is_ok()
}

/// A deleted table, kept for a while in case it's wanted back.
pub struct Deleted {
    pub doc: Doc,
    /// When it was deleted, in milliseconds since 1970.
    pub at: i64,
}

/// The deleted tables, which keep their saved copies under the same keys as the others.
const DELETED: &str = "deleted";
/// How long a deleted table is kept.
pub const KEEP_MS: i64 = 30 * 86_400_000;

/// The deleted tables, newest first. Ones kept their full time are deleted for good.
pub fn load_deleted(prefs: &mut Prefs, now: i64) -> Vec<Deleted> {
    let list: String = prefs.get(DELETED).unwrap_or_default();
    let live: String = prefs.get(IDS).unwrap_or_default();
    let mut kept = Vec::new();
    for item in list.split_whitespace() {
        let Some((id, at)) = item.split_once(':') else {
            continue;
        };
        // One that came back from elsewhere is in the list again.
        if live.split_whitespace().any(|l| l == id) {
            continue;
        }
        let at = at.parse().unwrap_or(now);
        let saved = prefs.get::<String>(&key(id)).and_then(|s| Saved::parse(&s));
        match saved {
            Some(saved) if now - at < KEEP_MS => {
                let doc = Doc::of(id.into(), saved);
                kept.push(Deleted { doc, at });
            }
            // It keeps its place in the list, and may be read by another version.
            None if now - at < KEEP_MS && is_unreadable(prefs, id) => {}
            _ => drop(remove(prefs, id)),
        }
    }
    save_deleted(prefs, &kept);
    kept
}

pub fn save_deleted(prefs: &mut Prefs, deleted: &[Deleted]) -> bool {
    let mut list: Vec<String> = (deleted.iter())
        .map(|d| format!("{}:{}", d.doc.id, d.at))
        .collect();
    let before: String = prefs.get(DELETED).unwrap_or_default();
    list.extend(
        (before.split_whitespace())
            .filter(|item| {
                (item.split_once(':')).is_some_and(|(id, _)| {
                    is_unreadable(prefs, id) && deleted.iter().all(|d| d.doc.id != id)
                })
            })
            .map(Into::into),
    );
    prefs.set(DELETED, &list.join(" ")).is_ok()
}
