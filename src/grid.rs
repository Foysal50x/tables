//! The grid: where cells are, what the pointer does to them, and how they draw.
//!
//! Only what's in view is built, and an empty cell builds nothing: the ruling is one set of lines
//! and the selection one box, however large the sheet.

use rune::{
    Align, Color, Cursor, Drag, El, Key, Phase, PointerPress, Shape, Spring, Tx, canvas, col, el,
    text, text_input,
};
use rune_kit::{Kit, ScrollBar};

use crate::actions;
use crate::app::{App, Hold};
use crate::chart;
use crate::check;
use crate::edit::Place;
use crate::engine::filter::Hidden;
use crate::engine::refs::same_name;
use crate::engine::sheet::Frozen;
use crate::engine::{Format, HAlign, Pos, Rect, Sheet, Style, Tint, Value, col_name, parse, value};
use crate::filter;
use crate::theme::{Theme, cell_font, font, text_width};
use crate::ui;

pub const ROW_H: f32 = 26.0;
/// The strip of column letters.
pub const HEAD_H: f32 = 24.0;
/// The strip of row numbers.
pub const GUTTER: f32 = 44.0;
pub const PAD: f32 = 7.0;
pub const SCROLLER: &str = "grid-scroll";
/// Rows and columns drawn past each edge, so a small scroll rebuilds nothing.
const SPARE: u32 = 6;

/// A half-open range of rows and columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Band {
    pub cols: (u32, u32),
    pub rows: (u32, u32),
}

pub fn col_x(sheet: &Sheet, col: u32) -> f32 {
    (0..col).map(|c| sheet.width(c)).sum()
}

fn col_at(sheet: &Sheet, x: f32) -> u32 {
    let mut edge = 0.0;
    for c in 0..sheet.cols() {
        edge += sheet.width(c);
        if x < edge {
            return c;
        }
    }
    sheet.cols() - 1
}

/// Room always left for the part that scrolls, whatever is frozen.
const ROOM: (f32, f32) = (160.0, 3.0 * ROW_H);

/// How many rows in view are kept above the ones that scroll. They are drawn with the column
/// letters. Fewer than were frozen when the window is too short for them.
pub fn kept_rows(app: &App) -> u32 {
    let sheet = app.sheet();
    let header = u32::from(sheet.header);
    let room = ((app.viewport[3] - HEAD_H - ROOM.1) / ROW_H).max(0.0) as u32;
    // A saved table can name more than the sheet has.
    let frozen = app.hidden.place(sheet.frozen.rows.min(sheet.rows()));
    frozen.min(room).max(header)
}

/// How many columns are kept beside the ones that scroll.
fn kept_cols(app: &App) -> u32 {
    let room = app.viewport[2] - GUTTER - ROOM.0;
    let mut edge = 0.0;
    let frozen = app.sheet().frozen.cols.min(app.sheet().cols());
    let wide = (0..frozen).take_while(|c| {
        edge += app.sheet().width(*c);
        edge <= room
    });
    wide.count() as u32
}

/// Whether so many rows and columns can be kept in view in this window.
pub fn fits(app: &App, frozen: Frozen) -> bool {
    let rows = app.hidden.place(frozen.rows) as f32 * ROW_H;
    rows <= app.viewport[3] - HEAD_H - ROOM.1
        && col_x(app.sheet(), frozen.cols) <= app.viewport[2] - GUTTER - ROOM.0
}

/// The first row that scrolls.
fn first_row(app: &App) -> u32 {
    app.hidden.at(kept_rows(app))
}

pub fn strip_height(app: &App) -> f32 {
    HEAD_H + kept_rows(app) as f32 * ROW_H
}

/// How wide the kept columns are.
fn kept_width(app: &App) -> f32 {
    col_x(app.sheet(), kept_cols(app))
}

/// How many rows in view there are, and so one past the place of the last one.
fn places(app: &App) -> u32 {
    app.hidden.place(app.sheet().rows())
}

fn row_at(app: &App, y: f32) -> u32 {
    let place = (y / ROW_H).floor().max(0.0) as u32 + kept_rows(app);
    app.hidden.at(place.min(places(app) - 1))
}

/// The rows and columns that fall in the viewport.
fn visible(app: &App) -> Band {
    let sheet = app.sheet();
    let [sx, sy] = app.scroll.get();
    let [_, _, w, h] = app.viewport;
    Band {
        cols: (
            col_at(sheet, sx + kept_width(app)),
            col_at(sheet, sx + (w - GUTTER).max(0.0)) + 1,
        ),
        rows: (
            row_at(app, sy),
            row_at(app, sy + (h - strip_height(app)).max(0.0)) + 1,
        ),
    }
}

pub fn band(app: &App) -> Band {
    let v = visible(app);
    let sheet = app.sheet();
    Band {
        cols: (
            v.cols.0.saturating_sub(SPARE / 2).max(kept_cols(app)),
            (v.cols.1 + SPARE / 2).min(sheet.cols()),
        ),
        rows: (
            (app.hidden
                .at(app.hidden.place(v.rows.0).saturating_sub(SPARE * 2)))
            .max(first_row(app)),
            (app.hidden.at(app.hidden.place(v.rows.1) + SPARE * 2)).min(sheet.rows()),
        ),
    }
}

fn band_covers(app: &App) -> bool {
    let (v, b) = (visible(app), app.band);
    b.cols.0 <= v.cols.0 && v.cols.1 <= b.cols.1 && b.rows.0 <= v.rows.0 && v.rows.1 <= b.rows.1
}

pub fn arrow(key: &Key) -> Option<(i32, i32)> {
    match key {
        Key::Left => Some((-1, 0)),
        Key::Right => Some((1, 0)),
        Key::Up => Some((0, -1)),
        Key::Down => Some((0, 1)),
        _ => None,
    }
}

/// Where so many columns and rows in view from `p` is.
pub fn step(app: &App, p: Pos, (dc, dr): (i32, i32)) -> Pos {
    // Past all of the merged cells it may be one of, and to the first of those it comes to.
    let sheet = app.sheet();
    let from = sheet.block(p);
    let p = Pos::new(
        if dc > 0 { from.max.col } else { p.col },
        if dr > 0 { from.max.row } else { p.row },
    );
    let to =
        |at: u32, d: i32, n: u32| (i64::from(at) + i64::from(d)).clamp(0, i64::from(n) - 1) as u32;
    let col = to(p.col, dc, sheet.cols());
    if dr == 0 {
        return sheet.block(Pos::new(col, p.row)).min;
    }
    // From a row out of view, the first one down is the one that stands in its place.
    let dr = dr - i32::from(dr > 0 && app.hidden.has(p.row));
    let row = app.hidden.at(to(app.hidden.place(p.row), dr, places(app)));
    sheet.block(Pos::new(col, row)).min
}

/// Where a cell's corner is among the cells that scroll. One that is kept is as if at their start.
pub fn place_of(app: &App, p: Pos) -> [f32; 2] {
    let place = app.hidden.place(p.row).saturating_sub(kept_rows(app));
    [
        col_x(app.sheet(), p.col).max(kept_width(app)),
        place as f32 * ROW_H,
    ]
}

/// The cell whose corner is nearest to a point among the cells that scroll.
pub fn cell_near(app: &App, [x, y]: [f32; 2]) -> Pos {
    let sheet = app.sheet();
    let col = col_at(sheet, x);
    let is_past = x - col_x(sheet, col) > sheet.width(col) / 2.0;
    Pos::new(
        (col + u32::from(is_past)).min(sheet.cols() - 1),
        row_at(app, y + ROW_H / 2.0),
    )
}

/// How wide and tall all the cells that scroll are.
pub fn extent(app: &App) -> [f32; 2] {
    let rows = places(app) - kept_rows(app);
    [col_x(app.sheet(), app.sheet().cols()), rows as f32 * ROW_H]
}

/// Scrolls just far enough to show a cell.
pub fn reveal(app: &mut App, p: Pos, tx: &mut Tx) {
    let sheet = app.sheet();
    let [sx, sy] = app.scroll.get();
    let [_, _, w, h] = app.viewport;
    let nudge = |at: f32, lo: f32, hi: f32, room: f32| {
        if lo < at || hi - lo > room {
            lo
        } else if hi > at + room {
            hi - room
        } else {
            at
        }
    };
    // Room past the cell for the fill handle, which hangs 6pt over its corner. The last row and
    // column have no handle, and nothing to scroll past.
    let hang = |at: u32, n: u32| if at + 1 < n { 6.0 } else { 0.0 };
    let Rect { min, max } = sheet.block(p);
    let x0 = col_x(sheet, min.col);
    let kept = kept_width(app);
    let x = if min.col < kept_cols(app) {
        sx
    } else {
        nudge(
            sx,
            x0 - kept,
            col_x(sheet, max.col + 1) - kept + hang(max.col, sheet.cols()),
            w - GUTTER - kept,
        )
    };
    let place = |row: u32| app.hidden.place(row).checked_sub(kept_rows(app));
    let y = match place(min.row) {
        Some(r) => nudge(
            sy,
            r as f32 * ROW_H,
            // A row a filter hides is as tall as nothing.
            place(max.row + 1).unwrap_or(r).max(r + 1) as f32 * ROW_H + hang(max.row, sheet.rows()),
            h - strip_height(app),
        ),
        None => sy,
    };
    if [x, y] != [sx, sy] {
        app.scroll.set([x, y]);
        tx.scroll_to_instant(SCROLLER, x, y);
    }
    app.band = band(app);
}

/// Where in the grid a press began, which decides what dragging does.
#[derive(Clone, Copy, PartialEq)]
enum Zone {
    Body,
    /// The column letters, and the kept rows under them.
    Strip,
    Gutter,
    Corner,
}

/// Whether a point in the window is over the kept columns, and over the kept rows.
fn over_kept(app: &App, x: f32, y: f32) -> (bool, bool) {
    let [vx, vy, ..] = app.viewport;
    (
        x - vx < GUTTER + kept_width(app),
        y - vy < strip_height(app),
    )
}

/// The cell under a point in the window, for a drag that began over the kept columns or rows as
/// `from` says. One from the part that scrolls doesn't enter them until that is back at its start.
fn cell_at(app: &App, x: f32, y: f32, from: (bool, bool)) -> Pos {
    let sheet = app.sheet();
    let [vx, vy, ..] = app.viewport;
    let [sx, sy] = app.scroll.get();
    let (left, above) = over_kept(app, x, y);
    let (cols, rows) = (kept_cols(app), kept_rows(app));
    let col = if cols > 0 && left && (from.0 || sx == 0.0) {
        col_at(sheet, x - vx - GUTTER)
    } else {
        col_at(sheet, x - vx - GUTTER + sx)
    };
    let row = if rows > 0 && above && (from.1 || sy == 0.0) {
        let place = ((y - vy - HEAD_H) / ROW_H).floor().max(0.0) as u32;
        app.hidden.at(place.min(rows - 1))
    } else {
        row_at(app, y - vy - strip_height(app) + sy)
    };
    Pos::new(col, row)
}

/// Ends any entry before a press acts on a cell. True when that went back to the sheet the entry
/// was for: the cell pressed is no longer on screen, and the one now in its place isn't meant.
pub fn ends_away(app: &mut App, tx: &mut Tx) -> bool {
    let shown = app.doc().sheet().id;
    app.settle(tx);
    app.doc().sheet().id != shown
}

fn pointer(app: &mut App, d: &mut Drag, tx: &mut Tx, zone: Zone) {
    let [x, y] = d.window;
    // The numbers of the kept rows are under the corner.
    let zone = if zone == Zone::Corner && y - d.dy - app.viewport[1] >= HEAD_H {
        Zone::Gutter
    } else {
        zone
    };
    let p = cell_at(app, x, y, over_kept(app, x - d.dx, y - d.dy));
    let (last_col, last_row) = (app.sheet().cols() - 1, app.sheet().rows() - 1);
    match d.phase {
        Phase::Down => {
            app.swipe.close();
            let letters = zone == Zone::Strip && y - app.viewport[1] < HEAD_H;
            if app.can_point() {
                app.hold = Some(Hold::Point(p));
                let (a, b) = match zone {
                    Zone::Gutter => (Pos::new(0, p.row), Pos::new(last_col, p.row)),
                    _ => {
                        let p = app.sheet().block(p).min;
                        (p, p)
                    }
                };
                app.point_at(a, b, tx);
                return;
            }
            if ends_away(app, tx) {
                return;
            }
            app.tab_from = None;
            let from = app.sel().active;
            let extend = d.press_mods.shift;
            let hold = match zone {
                Zone::Corner => {
                    app.select(Pos::new(0, 0), Pos::new(last_col, last_row));
                    return;
                }
                Zone::Gutter => {
                    app.select(
                        Pos::new(0, if extend { from.row } else { p.row }),
                        Pos::new(last_col, p.row),
                    );
                    Hold::Rows
                }
                Zone::Strip if letters => {
                    app.select(
                        Pos::new(if extend { from.col } else { p.col }, 0),
                        Pos::new(p.col, last_row),
                    );
                    Hold::Columns
                }
                _ => {
                    app.select(if extend { from } else { p }, p);
                    let p = app.sel().far;
                    if !extend && app.viewing.is_none() && on_box(app, p, x) {
                        app.hold = Some(Hold::Check(p));
                        return;
                    }
                    if d.clicks == 2 {
                        app.begin_edit(Place::Cell, None, tx);
                        return;
                    }
                    Hold::Select
                }
            };
            app.hold = Some(hold);
        }
        Phase::Move => {
            let active = app.sel().active;
            match app.hold {
                Some(Hold::Check(from)) if app.sheet().block(from).contains(p) => return,
                Some(Hold::Select | Hold::Check(_)) => {
                    app.hold = Some(Hold::Select);
                    app.select(active, p);
                }
                Some(Hold::Columns) => {
                    app.select(Pos::new(active.col, 0), Pos::new(p.col, last_row))
                }
                Some(Hold::Rows) => app.select(Pos::new(0, active.row), Pos::new(last_col, p.row)),
                Some(Hold::Point(a)) if a != p || app.can_point() => app.point_at(a, p, tx),
                _ => return,
            }
            follow(app, d, p, tx);
        }
        Phase::Up => {
            if let Some(Hold::Check(p)) = app.hold.take()
                && !d.cancelled
            {
                app.toggle(Rect::cell(p), tx);
            }
        }
    }
}

/// How wide a cell's checkbox is.
pub const BOX: f32 = 16.0;

/// How far into a cell `w` wide its checkbox starts.
pub fn box_left(align: Option<HAlign>, w: f32) -> f32 {
    match align.unwrap_or(HAlign::Center) {
        HAlign::Left => PAD,
        HAlign::Center => (w - BOX) / 2.0,
        HAlign::Right => w - PAD - BOX,
    }
}

/// Whether `x` in the window is on the checkbox of `p`, with a little room beside it.
fn on_box(app: &App, p: Pos, x: f32) -> bool {
    let sheet = app.sheet();
    if sheet.checked(p).is_none() || sheet.input(p).is_empty() {
        return false;
    }
    let scrolled = if p.col < kept_cols(app) {
        0.0
    } else {
        app.scroll.get()[0]
    };
    let cell = app.viewport[0] + GUTTER + col_x(sheet, p.col) - scrolled;
    let wide = col_x(sheet, sheet.block(p).max.col + 1) - col_x(sheet, p.col);
    let left = cell + box_left(sheet.style(p).align, wide);
    (left - 3.0..=left + BOX + 3.0).contains(&x)
}

/// Keeps scrolling while a drag is held past the grid's edge.
fn follow(app: &mut App, d: &Drag, p: Pos, tx: &mut Tx) {
    let [x, y, w, h] = app.viewport;
    let [px, py] = d.window;
    let (left, above) = over_kept(app, px, py);
    let outside = left || above || px > x + w || py > y + h;
    let to = match app.hold {
        Some(Hold::Columns) => Pos::new(p.col, visible(app).rows.0),
        Some(Hold::Rows) => Pos::new(visible(app).cols.0, p.row),
        _ => p,
    };
    if outside {
        reveal(app, to, tx);
        tx.drag_repeat_after(std::time::Duration::from_millis(40));
    }
}

/// The block the fill handle would cover with the pointer over `p`: the source grown along
/// whichever axis the pointer is furthest along.
fn fill_target(src: Rect, p: Pos, hidden: &Hidden) -> Rect {
    let past = |at: u32, lo: u32, hi: u32| {
        if at < lo {
            lo - at
        } else {
            at.saturating_sub(hi)
        }
    };
    let place = |row: u32| hidden.place(row);
    let down = past(place(p.row), place(src.min.row), place(src.max.row));
    let across = past(p.col, src.min.col, src.max.col);
    if down == 0 && across == 0 {
        src
    } else if down >= across {
        Rect::new(
            Pos::new(src.min.col, src.min.row.min(p.row)),
            Pos::new(src.max.col, src.max.row.max(p.row)),
        )
    } else {
        Rect::new(
            Pos::new(src.min.col.min(p.col), src.min.row),
            Pos::new(src.max.col.max(p.col), src.max.row),
        )
    }
}

fn fill_drag(app: &mut App, d: &mut Drag, tx: &mut Tx) {
    if app.viewing.is_some() {
        return;
    }
    let src = app.selected();
    let from = (src.max.col < kept_cols(app), src.max.row < first_row(app));
    let p = cell_at(app, d.window[0], d.window[1], from);
    match d.phase {
        Phase::Down => app.hold = Some(Hold::Fill(src)),
        Phase::Move => {
            app.hold = Some(Hold::Fill(fill_target(src, p, &app.hidden)));
            follow(app, d, p, tx);
        }
        Phase::Up => {
            if let Some(Hold::Fill(dst)) = app.hold.take()
                && dst != src
                && !d.cancelled
            {
                let hidden = app.hidden.clone();
                app.change(tx, |s| s.fill(src, dst, &hidden));
                app.select(dst.min, dst.max);
            }
        }
    }
}

fn resize(app: &mut App, d: &mut Drag, tx: &mut Tx, col: u32) {
    if app.viewing.is_some() {
        return;
    }
    match d.phase {
        Phase::Down if d.clicks == 2 => {
            let w = fitted_width(app, col);
            app.change(tx, |s| s.set_width(col, w));
        }
        Phase::Down => {
            app.hold = Some(Hold::Resize {
                col,
                from: app.sheet().width(col),
            })
        }
        Phase::Move => {
            if let Some(Hold::Resize { from, .. }) = app.hold {
                app.doc_mut().sheet_mut().grid.set_width(col, from + d.dx);
                app.band = band(app);
                tx.instant();
            }
        }
        Phase::Up => {
            // The drag changed the width as it went; replay it as one change to undo.
            if let Some(Hold::Resize { from, .. }) = app.hold.take() {
                let to = app.sheet().width(col);
                if to != from {
                    app.doc_mut().sheet_mut().grid.set_width(col, from);
                    app.change(tx, |s| s.set_width(col, to));
                }
                tx.instant();
            }
        }
    }
}

fn fitted_width(app: &App, col: u32) -> f32 {
    let sheet = app.sheet();
    let all = Rect::new(Pos::new(col, 0), Pos::new(col, sheet.rows()));
    let widest = sheet
        .filled(all)
        .into_iter()
        // Merged cells share more than this column's width.
        .filter(|p| sheet.block(*p).cols() == 1)
        .map(|p| text_width(&app.calc().display(sheet, p), sheet.style(p).bold))
        .fold(0.0, f32::max);
    if widest == 0.0 {
        crate::engine::sheet::DEFAULT_COL_WIDTH
    } else {
        widest + 2.0 * PAD + 4.0
    }
}

fn context_menu(app: &mut App, at: PointerPress, tx: &mut Tx, zone: Zone) {
    let p = cell_at(app, at.x, at.y, over_kept(app, at.x, at.y));
    if ends_away(app, tx) {
        return;
    }
    let sheet = app.sheet();
    let last = Pos::new(sheet.cols() - 1, sheet.rows() - 1);
    let letters = zone == Zone::Strip && at.y - app.viewport[1] < HEAD_H;
    if !app.selected().contains(p) {
        match zone {
            Zone::Gutter => app.select(Pos::new(0, p.row), Pos::new(last.col, p.row)),
            _ if letters => app.select(Pos::new(p.col, 0), Pos::new(p.col, last.row)),
            _ => app.select(p, p),
        }
    }
    tx.popup_menu(actions::cell_menu(app), at, |s: &mut App, id, tx| {
        if let Some(id) = id {
            s.command(id, tx);
        }
    });
}

/// Which cells a layer shows, and where its first row sits.
#[derive(Clone, Copy)]
struct Layer<'a> {
    cols: (u32, u32),
    rows: (u32, u32),
    /// The row at y = 0 and the y it starts at.
    origin: (u32, f32),
    hidden: &'a Hidden,
}

impl<'a> Layer<'a> {
    fn y(&self, row: u32) -> f32 {
        let place = |row: u32| f64::from(self.hidden.place(row));
        (place(row) - place(self.origin.0)) as f32 * ROW_H + self.origin.1
    }

    /// Its rows that are in view.
    fn shown(&self) -> impl Iterator<Item = u32> + use<'a> {
        self.hidden.within(self.rows)
    }
}

fn boxed(app: &App, layer: Layer, r: Rect) -> El {
    let sheet = app.sheet();
    let x = col_x(sheet, r.min.col);
    let w = col_x(sheet, r.max.col + 1) - x;
    // One that begins above the layer has its top edge out of sight, a row up.
    let top = if r.min.row < layer.rows.0 {
        layer.y(layer.rows.0) - ROW_H
    } else {
        layer.y(r.min.row)
    };
    el().absolute(x, top)
        .size(w, layer.y(r.max.row + 1) - top)
        .inert()
}

/// Whether any of `r` is in the layer.
fn meets(layer: Layer, r: Rect) -> bool {
    r.min.row < layer.rows.1
        && r.max.row >= layer.rows.0
        && r.min.col < layer.cols.1
        && r.max.col >= layer.cols.0
}

/// Fills, text, ruling and selection for one layer. The kept rows, the kept columns, where the
/// two cross, and the scrolling body are each a layer.
fn layer(app: &App, t: &Theme, hair: f32, layer: Layer) -> Vec<El> {
    let sheet = app.sheet();
    let cols = layer.cols;
    let (x0, x1) = (col_x(sheet, cols.0), col_x(sheet, cols.1));
    let (y0, y1) = (layer.y(layer.rows.0), layer.y(layer.rows.1));
    let mut out = Vec::new();

    let editing = app.editing_here().map(|e| e.pos);
    let mut texts = Vec::new();
    let mut x = x0;
    for c in cols.0..cols.1 {
        let w = sheet.width(c);
        let filled = |row: u32, tint: Tint| {
            el().absolute(x - hair, layer.y(row) - hair)
                .size(w + hair, ROW_H + hair)
                .fill(t.fill(tint))
        };
        // The empty cells of rows a rule fills.
        let rows = layer.shown().filter(|row| app.marks.has_row(*row));
        for p in rows.map(|row| Pos::new(c, row)) {
            let is_bare = sheet.cell(p).is_none() && sheet.merged(p).is_none();
            if let Some(tint) = app.marks.fill(p).filter(|_| is_bare) {
                out.push(filled(p.row, tint));
            }
        }
        let cells = (layer.shown())
            .map(|row| Pos::new(c, row))
            .filter_map(|p| Some((p, sheet.cell(p)?)))
            .filter(|(p, _)| sheet.merged(*p).is_none());
        for (p, cell) in cells {
            let y = layer.y(p.row);
            if let Some(tint) = app.marks.fill(p).or(cell.style.fill) {
                out.push(filled(p.row, tint));
            }
            if !cell.input.is_empty() && app.is_hit(p) {
                out.push(
                    el().key(format!("hit-{p}"))
                        .absolute(x, y)
                        .size(w - hair, ROW_H - hair)
                        .fill(t.found()),
                );
            }
            if !cell.input.is_empty() && editing != Some(p) {
                texts.push(cell_text(app, t, p, x, y, w));
                texts.extend((app.broken.contains(&p)).then(|| check::mark(t, p, (x + w, y))));
            }
        }
        x += w;
    }
    // Over the fills, so a filled cell keeps its lines. A fill reaches over the line before it,
    // so between two fills the line darkens the one to the right or below.
    for row in layer.shown() {
        out.push(
            el().absolute(x0, layer.y(row + 1) - hair)
                .size(x1 - x0, hair)
                .fill(t.line),
        );
    }
    let mut x = x0;
    for c in cols.0..cols.1 {
        x += sheet.width(c);
        out.push(el().absolute(x - hair, y0).size(hair, y1 - y0).fill(t.line));
    }
    for r in sheet.merges().iter().map(|m| m.range) {
        if meets(layer, r) {
            merged(app, t, hair, layer, r, (&mut out, &mut texts));
        }
    }
    // Long text entered left of the view still runs into it.
    for row in layer.shown() {
        let before = sheet
            .cells()
            .range(Pos::new(0, row)..Pos::new(cols.0, row))
            .next_back()
            .is_some();
        if before
            && sheet.input(Pos::new(cols.0, row)).is_empty()
            && sheet.merged(Pos::new(cols.0, row)).is_none()
            && let Some(p) = (0..cols.0)
                .rev()
                .map(|c| Pos::new(c, row))
                .find(|p| !sheet.input(*p).is_empty() || sheet.merged(*p).is_some())
                .filter(|p| sheet.merged(*p).is_none())
        {
            texts.push(cell_text(
                app,
                t,
                p,
                col_x(sheet, p.col),
                layer.y(row),
                sheet.width(p.col),
            ));
        }
    }
    out.extend(texts);
    out.extend(marks(app, t, layer));
    out
}

/// Draws merged cells over the lines between them. Those a layer cuts are drawn whole in each, so
/// that they meet at the edge.
fn merged(
    app: &App,
    t: &Theme,
    hair: f32,
    layer: Layer,
    r: Rect,
    (out, texts): (&mut Vec<El>, &mut Vec<El>),
) {
    let (sheet, p) = (app.sheet(), r.min);
    let (x, y) = (col_x(sheet, r.min.col), layer.y(r.min.row));
    let (w, h) = (col_x(sheet, r.max.col + 1) - x, layer.y(r.max.row + 1) - y);
    // A filter hides all their rows.
    if h <= 0.0 {
        return;
    }
    let tint = app.marks.fill(p).or(sheet.style(p).fill);
    out.push(
        el().key(format!("merged-{p}"))
            .absolute(x, y)
            .size(w, h)
            .fill(tint.map_or(t.bg, |tint| t.fill(tint)))
            .inert(),
    );
    let is_filled = !sheet.input(p).is_empty();
    if is_filled && app.is_hit(p) {
        out.push(
            el().key(format!("hit-{p}"))
                .absolute(x, y)
                .size(w - hair, h - hair)
                .fill(t.found()),
        );
    }
    out.push(el().absolute(x, y + h - hair).size(w, hair).fill(t.line));
    out.push(el().absolute(x + w - hair, y).size(hair, h).fill(t.line));
    if is_filled && app.editing_here().is_none_or(|e| e.pos != p) {
        texts.push(cell_text(app, t, p, x, y + (h - ROW_H) / 2.0, w));
        texts.extend((app.broken.contains(&p)).then(|| check::mark(t, p, (x + w, y))));
    }
}

/// What may reach past a layer's edge: the fill handle and the open cell.
fn over(app: &App, t: &Theme, layer: Layer) -> Vec<El> {
    let mut out = Vec::new();
    if let Some(p) = handle_corner(app)
        && (layer.cols.0..layer.cols.1).contains(&p.col)
    {
        let at = (col_x(app.sheet(), p.col + 1), layer.y(p.row + 1));
        if is_last_kept(app, p.row) {
            // Half of it hangs below the kept rows. `view` draws the top over their divider, and
            // this draws the rest, pinned under them as the others scroll.
            if layer.rows.0 > p.row {
                out.push(
                    fill_handle(t, at)
                        .key("fill-handle-below")
                        .sticky_top(strip_height(app) - 8.0),
                );
            }
        } else if (layer.rows.0..layer.rows.1).contains(&p.row) {
            out.push(fill_handle(t, at).key("fill-handle").label("Fill handle"));
        }
    }
    let active = app.sheet().block(app.sel().active);
    let corner = Pos::new(active.max.col, active.min.row);
    if meets(layer, Rect::cell(corner)) && app.can_choose() {
        let corner = (col_x(app.sheet(), corner.col + 1), layer.y(corner.row));
        out.push(check::opener(t, corner));
    }
    if let Some(e) = app.editing_here()
        && meets(layer, app.sheet().block(e.pos))
    {
        out.push(editor(app, t, layer, e.pos, e.place));
    }
    out
}

/// Whether a row is the one just above those that scroll.
fn is_last_kept(app: &App, row: u32) -> bool {
    row < first_row(app) && app.hidden.place(row) + 1 == kept_rows(app)
}

fn cell_text(app: &App, t: &Theme, p: Pos, x: f32, y: f32, w: f32) -> El {
    let sheet = app.sheet();
    let style = app.drawn_style(p);
    let computed = app.calc().values().get(&p);
    let value = computed.map_or(&Value::Empty, |c| &c.value);
    if let Value::Spark(ns) = value {
        let line = Shape::new().stroke(spark_points(ns, w), 1.5, spark_ink(t, style));
        return canvas(line)
            .key(p.to_string())
            .label(app.calc().display(sheet, p))
            .absolute(x, y)
            .size(w, ROW_H)
            .inert();
    }
    if let (Value::Bool(on), Format::Checkbox) = (value, style.format) {
        let ink = style.color.map_or(t.accent, |tint| t.ink(tint));
        return ui::check_mark(t, *on, ink)
            .key(p.to_string())
            .border(1.0, if *on { ink } else { t.muted })
            .absolute(x + box_left(style.align, w), y + (ROW_H - BOX) / 2.0)
            .inert();
    }
    let shown = shown(app, t, p, x, w);
    let e = text(shown.text)
        .key(p.to_string())
        .font(cell_font(style.bold, style.italic))
        .color(shown.ink)
        .align(match shown.align {
            HAlign::Left => Align::Start,
            HAlign::Center => Align::Center,
            HAlign::Right => Align::End,
        })
        .align_y(Align::Center)
        .truncate_fade()
        .absolute(shown.x, y)
        .size(shown.w, ROW_H)
        .px(PAD);
    e.inert()
}

/// What a cell shows, and where.
pub struct Shown {
    pub text: String,
    pub x: f32,
    pub w: f32,
    pub align: HAlign,
    pub ink: Color,
}

/// Fits what a cell shows into its place at `x`, `w` wide, or over empty neighbours.
pub fn shown(app: &App, t: &Theme, p: Pos, x: f32, w: f32) -> Shown {
    let sheet = app.sheet();
    let style = app.drawn_style(p);
    let computed = app.calc().values().get(&p);
    let value = computed.map_or(&Value::Empty, |c| &c.value);
    let mut text = app.calc().display(sheet, p);
    let align = style.align.unwrap_or(match value {
        Value::Num(_) => HAlign::Right,
        Value::Bool(_) | Value::Err(_) => HAlign::Center,
        _ => HAlign::Left,
    });
    let need = text_width(&text, style.bold);
    let room = w - 2.0 * PAD;
    let (mut x, mut w) = (x, w);
    if let Value::Num(n) = value {
        if need > room {
            text = squeeze(
                *n,
                computed.map_or(Format::Auto, |c| c.format),
                style.decimals,
                room,
                style.bold,
            );
        }
    } else if need > room && align != HAlign::Center && sheet.merged(p).is_none() {
        // Text runs on over empty neighbours.
        let free = |c: u32| {
            let q = Pos::new(c, p.row);
            sheet.input(q).is_empty()
                && sheet.merged(q).is_none()
                && app.editing_here().is_none_or(|e| e.pos != q)
        };
        let mut c = p.col;
        while need > w - 2.0 * PAD {
            if align == HAlign::Right {
                if c == 0 || !free(c - 1) {
                    break;
                }
                c -= 1;
                x -= sheet.width(c);
            } else {
                c += 1;
                if c >= sheet.cols() || !free(c) {
                    break;
                }
            }
            w += sheet.width(c);
        }
    }
    let ink = match (value, style.color) {
        (Value::Err(_), _) => t.danger,
        (_, Some(tint)) => t.ink(tint),
        _ => t.text_on(style.fill),
    };
    Shown {
        text,
        x,
        w,
        align,
        ink,
    }
}

pub fn spark_ink(t: &Theme, style: Style) -> Color {
    match (style.color, style.fill) {
        (Some(tint), _) => t.ink(tint),
        (None, Some(_)) => t.text_on(style.fill),
        (None, None) => t.accent,
    }
}

/// A line through `ns` across a cell `w` wide, flat when there is only one.
pub fn spark_points(ns: &[f64], w: f32) -> Vec<[f32; 2]> {
    const MARGIN: f32 = 6.0;
    let (left, right) = (PAD, (w - PAD).max(PAD));
    let step = (right - left) / (ns.len().max(2) - 1) as f32;
    let mut points: Vec<[f32; 2]> = (value::heights(ns).into_iter().enumerate())
        .map(|(i, h)| {
            let y = MARGIN + (ROW_H - 2.0 * MARGIN) * (1.0 - h as f32);
            [left + step * i as f32, y]
        })
        .collect();
    if let [[_, y]] = points[..] {
        points.push([right, y]);
    }
    points
}

/// A number too wide for its column, with fewer decimals until it fits, or `###`.
fn squeeze(n: f64, format: Format, decimals: Option<u8>, room: f32, bold: bool) -> String {
    if format == Format::Auto && decimals.is_none() {
        for digits in (1..10).rev() {
            let s = value::general(n, digits);
            let whole = s
                .trim_start_matches('-')
                .split('.')
                .next()
                .map_or(0, str::len);
            if whole > digits {
                break;
            }
            if text_width(&s, bold) <= room {
                return s;
            }
        }
    }
    let shown = value::display(&Value::Num(n), format, decimals);
    // The width is an estimate, so allow a little over before giving up on the number.
    if text_width(&shown, bold) <= room + 5.0 {
        shown
    } else {
        "###".into()
    }
}

/// The selection, the fill preview, the copied block, and references in the open formula.
fn marks(app: &App, t: &Theme, layer: Layer) -> Vec<El> {
    let mut out = Vec::new();
    let r = app.selected();
    if let Some(c) = &app.clip
        && c.doc == app.doc().id
        && c.sheet == app.doc().sheet().id
        && meets(layer, c.rect)
    {
        out.push(
            boxed(app, layer, c.rect)
                .key("copied")
                .border(1.0, t.accent.alpha(0.55))
                .radius(2.0),
        );
    }
    if let Some(e) = &app.editing {
        if app.input.text.starts_with('=') {
            for (i, (reference, _)) in parse::references(&app.input.text).iter().enumerate() {
                let is_here = match &reference.sheet {
                    Some(name) => same_name(name, &app.doc().sheet().name),
                    None => app.editing_here().is_some(),
                };
                if !is_here {
                    continue;
                }
                let r = app.sheet().trim(clamp(app, reference.rect()));
                let r = if r.is_single() {
                    app.sheet().block(r.min)
                } else {
                    r
                };
                if meets(layer, r) {
                    let c = t.reference(i);
                    out.push(
                        boxed(app, layer, r)
                            .key(format!("ref-{i}"))
                            .fill(c.alpha(0.08))
                            .border(1.5, c)
                            .radius(2.0),
                    );
                }
            }
        }
        let at = app.sheet().block(e.pos);
        if e.place == Place::Bar && app.editing_here().is_some() && meets(layer, at) {
            out.push(
                boxed(app, layer, at)
                    .key("selection")
                    .border(2.0, t.accent)
                    .radius(2.0),
            );
        }
        return out;
    }
    if !meets(layer, r) {
        return out;
    }
    if !app.sel().rect().is_single() {
        out.push(
            boxed(app, layer, r)
                .key("range")
                .fill(t.accent.alpha(if t.dark { 0.16 } else { 0.09 })),
        );
        let active = app.sheet().block(app.sel().active);
        if meets(layer, active) && r.holds(&active) {
            let one = boxed(app, layer, active);
            out.push(one.key("active").border(1.0, t.accent.alpha(0.6)));
        }
    }
    out.push(
        boxed(app, layer, r)
            .key("selection")
            .border(2.0, t.accent)
            .radius(2.0),
    );
    if let Some(Hold::Fill(dst)) = app.hold
        && meets(layer, dst)
    {
        out.push(
            boxed(app, layer, dst)
                .key("fill")
                .fill(t.accent.alpha(0.06))
                .border(1.0, t.accent)
                .radius(2.0),
        );
    }
    out
}

/// Where the fill handle goes: the selection's bottom-right cell, unless a cell is open or the
/// selection reaches the last row or column.
fn handle_corner(app: &App) -> Option<Pos> {
    if app.viewing.is_some() {
        return None;
    }
    let r = app.selected();
    let whole = r.max.row + 1 == app.sheet().rows() || r.max.col + 1 == app.sheet().cols();
    (app.editing.is_none() && !whole).then_some(r.max)
}

/// A small dot in a larger target, centred on the selection's bottom-right corner at `(x, y)`.
fn fill_handle(t: &Theme, (x, y): (f32, f32)) -> El {
    el().absolute(x - 8.0, y - 8.0)
        .size(14.0, 14.0)
        .center()
        .cursor(Cursor::Crosshair)
        .on_drag(fill_drag)
        .child(
            el().size(8.0, 8.0)
                .radius(4.0)
                .fill(t.accent)
                .border(1.5, t.bg),
        )
}

fn clamp(app: &App, r: Rect) -> Rect {
    let last = Pos::new(app.sheet().cols() - 1, app.sheet().rows() - 1);
    let cut = |p: Pos| Pos::new(p.col.min(last.col), p.row.min(last.row));
    Rect {
        min: cut(r.min),
        max: cut(r.max),
    }
}

fn editor(app: &App, t: &Theme, layer: Layer, p: Pos, place: Place) -> El {
    let sheet = app.sheet();
    let style = app.drawn_style(p);
    let max = sheet.block(p).max;
    let (x, y) = (col_x(sheet, p.col), layer.y(p.row));
    let w = col_x(sheet, max.col + 1) - x;
    let h = (layer.y(max.row + 1) - y).max(ROW_H);
    // Typing in the cell covers its fill.
    let fill = style.fill.filter(|_| place == Place::Bar);
    let ink = style.color.map_or(t.text_on(fill), |c| t.ink(c));
    if place == Place::Bar {
        let shown = text(app.input.text.clone())
            .font(cell_font(style.bold, style.italic))
            .color(ink);
        return shown
            .truncate_fade()
            .align_y(Align::Center)
            .absolute(x, y)
            .size(w, h)
            .px(PAD)
            .inert();
    }
    // Grows with its text, to the edge of the view.
    let scrolled = if p.col < kept_cols(app) {
        0.0
    } else {
        app.scroll.get()[0]
    };
    let edge = scrolled + app.viewport[2] - GUTTER - 8.0;
    let want = text_width(&app.input.text, style.bold) + 2.0 * PAD + 16.0;
    let w = want.min(edge - x).max(w);
    el().key("editor")
        .absolute(x - 1.0, y - 1.0)
        .size(w + 2.0, h + 2.0)
        .fill(t.bg)
        .border(2.0, t.accent)
        .radius(4.0)
        .shadow(2.0, 10.0, t.shadow)
        .child(
            text_input(&app.input, cell_font(style.bold, style.italic))
                .key(Place::Cell.key())
                .label(format!("Edit {p}"))
                .single_line()
                .color(ink)
                .caret(t.accent, t.accent.alpha(0.25))
                .align_y(Align::Center)
                .no_focus_ring()
                .grow(1.0)
                .h_full()
                .px(PAD + 1.0)
                .on_edit(|s: &mut App| &mut s.input)
                .on_input_key(App::edit_key),
        )
}

fn letters(app: &App, t: &Theme, cols: (u32, u32)) -> Vec<El> {
    let sheet = app.sheet();
    let sel = app.selected();
    let mut out = Vec::new();
    let mut x = col_x(sheet, cols.0);
    for c in cols.0..cols.1 {
        let w = sheet.width(c);
        let on = (sel.min.col..=sel.max.col).contains(&c);
        out.push(
            heading(t, on, col_name(c))
                .key(format!("col-{c}"))
                .label(format!("Column {}", col_name(c)))
                .absolute(x, 0.0)
                .size(w, HEAD_H),
        );
        out.extend(filter::mark(app, t, c, x + w));
        x += w;
        out.push(
            el().key(format!("resize-{c}"))
                .absolute(x - 5.0, 0.0)
                .size(9.0, HEAD_H)
                .center()
                .cursor(Cursor::ResizeColumn)
                .hover_group()
                .on_drag(move |s: &mut App, d: &mut Drag, tx: &mut Tx| resize(s, d, tx, c))
                .child(
                    el().size(2.0, HEAD_H - 8.0)
                        .radius(1.0)
                        .fill(t.accent)
                        .group_opacity(0.0, 1.0),
                ),
        );
    }
    out
}

fn heading(t: &Theme, on: bool, label: String) -> El {
    let (ink, weight) = if on {
        (t.accent, 600.0)
    } else {
        (t.muted, 500.0)
    };
    let e = text(label)
        .font(font(11.0, weight))
        .color(ink)
        .align(Align::Center)
        .align_y(Align::Center);
    if on {
        e.fill(t.accent.alpha(if t.dark { 0.18 } else { 0.10 }))
    } else {
        e
    }
}

pub fn view(app: &App, t: &Theme, kit: &Kit, hair: f32) -> El {
    let sheet = app.sheet();
    let sel = app.selected();
    let (width, top) = (col_x(sheet, sheet.cols()), strip_height(app));
    let (cols, rows, wide) = (kept_cols(app), kept_rows(app), kept_width(app));
    let height = (places(app) - rows) as f32 * ROW_H;
    let rule = |x: f32, y: f32, w: f32, h: f32, c: Color| el().absolute(x, y).size(w, h).fill(c);

    let rows_layer = |cols: (u32, u32)| Layer {
        cols,
        rows: app.band.rows,
        origin: (first_row(app), 0.0),
        hidden: &app.hidden,
    };
    let head_layer = |cols: (u32, u32)| Layer {
        cols,
        rows: (0, first_row(app)),
        origin: (0, HEAD_H),
        hidden: &app.hidden,
    };
    let body_layer = rows_layer(app.band.cols);
    let body = el()
        .key("cells")
        .role("grid")
        .label("Cells")
        .absolute(GUTTER, 0.0)
        .size(width, height)
        .cursor(Cursor::Default)
        .on_drag(|s: &mut App, d: &mut Drag, tx: &mut Tx| pointer(s, d, tx, Zone::Body))
        .on_secondary_press(|s: &mut App, at, tx| context_menu(s, at, tx, Zone::Body))
        .children(layer(app, t, hair, body_layer))
        .children(chart::over(
            app,
            t,
            [col_x(sheet, app.band.cols.0), body_layer.y(app.band.rows.0)],
            [col_x(sheet, app.band.cols.1), body_layer.y(app.band.rows.1)],
        ))
        .children(over(app, t, body_layer));
    let kept_layer = rows_layer((0, cols));
    let kept = (cols > 0).then(|| {
        el().key("kept-cells")
            .absolute(GUTTER, 0.0)
            .size(wide, height)
            .fill(t.bg)
            .sticky_left(GUTTER)
            .cursor(Cursor::Default)
            .on_drag(|s: &mut App, d: &mut Drag, tx: &mut Tx| pointer(s, d, tx, Zone::Body))
            .on_secondary_press(|s: &mut App, at, tx| context_menu(s, at, tx, Zone::Body))
            .child(
                el().absolute(0.0, 0.0)
                    .size(wide, height)
                    .clip_soft(0.0)
                    .children(layer(app, t, hair, kept_layer)),
            )
            .child(rule(wide - hair, 0.0, hair, height, t.edge))
            .children(over(app, t, kept_layer))
    });

    let numbers = app.hidden.within(app.band.rows).map(|r| {
        let y = (app.hidden.place(r) - rows) as f32 * ROW_H;
        let on = (sel.min.row..=sel.max.row).contains(&r);
        heading(t, on, (r + 1).to_string())
            .key(format!("row-{r}"))
            .label(format!("Row {}", r + 1))
            .absolute(0.0, y)
            .size(GUTTER, ROW_H)
    });
    let gutter = el()
        .key("gutter")
        .size(GUTTER, height)
        .fill(t.header)
        .sticky_left(0.0)
        .on_drag(|s: &mut App, d: &mut Drag, tx: &mut Tx| pointer(s, d, tx, Zone::Gutter))
        .on_secondary_press(|s: &mut App, at, tx| context_menu(s, at, tx, Zone::Gutter))
        .children(numbers)
        .child(rule(GUTTER - hair, 0.0, hair, height, t.edge));

    let mut strip = el()
        .key("strip")
        .absolute(GUTTER, 0.0)
        .size(width, top)
        .clip_soft(0.0)
        .on_drag(|s: &mut App, d: &mut Drag, tx: &mut Tx| pointer(s, d, tx, Zone::Strip))
        .on_secondary_press(|s: &mut App, at, tx| context_menu(s, at, tx, Zone::Strip))
        .children(letters(app, t, app.band.cols));
    if rows > 0 {
        let head = head_layer(app.band.cols);
        strip = strip
            .child(rule(0.0, HEAD_H - hair, width, hair, t.edge))
            .children(layer(app, t, hair, head))
            .children(over(app, t, head));
    }
    let kept_strip = (cols > 0).then(|| {
        let head = head_layer((0, cols));
        el().key("kept-strip")
            .absolute(GUTTER, 0.0)
            .size(wide, top)
            .fill(t.bg)
            .sticky_left(GUTTER)
            .on_drag(|s: &mut App, d: &mut Drag, tx: &mut Tx| pointer(s, d, tx, Zone::Strip))
            .on_secondary_press(|s: &mut App, at, tx| context_menu(s, at, tx, Zone::Strip))
            .child(
                el().absolute(0.0, 0.0)
                    .size(wide, top)
                    .clip_soft(0.0)
                    .child(rule(0.0, 0.0, wide, HEAD_H, t.header))
                    .children(letters(app, t, (0, cols)))
                    .child(rule(0.0, HEAD_H - hair, wide, hair, t.edge))
                    .children(layer(app, t, hair, head)),
            )
            .child(rule(0.0, top - hair, wide, hair, t.edge))
            .child(rule(wide - hair, 0.0, hair, top, t.edge))
            .children(over(app, t, head))
    });
    let mut corner = el()
        .key("corner")
        .label("Select all")
        .size(GUTTER, top)
        .fill(t.header)
        .sticky_left(0.0)
        .on_drag(|s: &mut App, d: &mut Drag, tx: &mut Tx| pointer(s, d, tx, Zone::Corner))
        .child(rule(GUTTER - hair, 0.0, hair, top, t.edge));
    if rows > 0 {
        let numbers = (0..rows).map(|place| {
            let r = app.hidden.at(place);
            let on = (sel.min.row..=sel.max.row).contains(&r);
            heading(t, on, (r + 1).to_string())
                .absolute(0.0, HEAD_H + place as f32 * ROW_H)
                .size(GUTTER, ROW_H)
        });
        corner = corner
            .children(numbers)
            .child(rule(0.0, HEAD_H - hair, GUTTER, hair, t.edge));
    }
    corner = corner.child(rule(0.0, top - hair, GUTTER, hair, t.edge));

    let mut head = el()
        .key("head")
        .size(GUTTER + width, top)
        .fill(if rows > 0 { t.bg } else { t.header })
        .sticky_top(0.0)
        .child(
            el().absolute(0.0, 0.0)
                .size(GUTTER + width, HEAD_H)
                .fill(t.header),
        )
        .child(strip)
        .child(rule(0.0, top - hair, GUTTER + width, hair, t.edge));
    // The top of a handle on the last kept row, over the divider and under the corner. The kept
    // columns cover it, unless it is on one of them.
    let handle = handle_corner(app).filter(|p| is_last_kept(app, p.row));
    let half = handle.map(|p| {
        let x = GUTTER + col_x(sheet, p.col + 1) - 8.0;
        let half = el()
            .absolute(x, top - 8.0)
            .size(14.0, 8.0)
            .clip_soft(0.0)
            .child(
                fill_handle(t, (8.0, 8.0))
                    .key("fill-handle")
                    .label("Fill handle"),
            );
        if p.col < cols {
            half.sticky_left(x)
        } else {
            half
        }
    });
    let (half_over, half_under) = match handle {
        Some(p) if p.col < cols => (half, None),
        _ => (None, half),
    };
    head = head
        .children(half_under)
        .children(kept_strip)
        .children(half_over);

    let content = col()
        .key("sheet")
        .w(GUTTER + width)
        .h(top + height)
        .child(head.child(corner))
        .child(
            el().key("rows")
                .size(GUTTER + width, height)
                .child(body)
                .children(kept)
                .child(gutter),
        )
        .on_layout_tx(|s: &mut App, _, tx| {
            if band_covers(s) {
                tx.live_only();
            } else {
                s.band = band(s);
                tx.instant();
            }
        })
        // Nothing in the sheet moves or fades: every change lands in the next frame.
        .instant_changes()
        .motion(Spring::NONE);

    let scroll = app.scroll.clone();
    col()
        .key(SCROLLER)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll_xy()
        .on_scroll_offset(move |at| scroll.set([at.offset[0].max(0.0), at.offset[1].max(0.0)]))
        .on_layout_tx(|s: &mut App, r, tx| {
            let same = s.viewport == r;
            let kept = (kept_cols(s), kept_rows(s));
            s.viewport = r;
            if same || (kept == (kept_cols(s), kept_rows(s)) && band_covers(s)) {
                tx.live_only();
            } else {
                s.band = band(s);
            }
        })
        .child(content)
        .scroll_bars_xy(kit)
}
