//! Charts over the cells: making and changing them, moving them about, and drawing them.

use std::collections::BTreeSet;

use rune::{
    Align, Cursor, Drag, El, Phase, PopupItem, PopupMenu, Shape, TextEdit, Tx, canvas, col, el,
    icon, row, text, text_input,
};
use rune_kit::{Dialog, Kit};

use crate::app::App;
use crate::engine::chart::{CHART_LIMIT, Chart, Data, Filled, Kind, TALL, WIDE};
use crate::engine::refs::{MAX_COLS, MAX_ROWS};
use crate::engine::{Format, HAlign, Pos, Rect, Value, col_name, parse};
use crate::grid;
use crate::plot::{Label, Mark, Plot, plot};
use crate::store::SheetId;
use crate::theme::{Theme, font, icons};
use crate::ui;

const TITLE: &str = "chart-title";
const CELLS: &str = "chart-cells";
/// How large a new chart is.
const SIZE: (u16, u16) = (400, 240);
const KINDS: [Kind; 4] = [Kind::Column, Kind::Bar, Kind::Line, Kind::Pie];

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Column => "Columns",
        Kind::Bar => "Bars",
        Kind::Line => "Lines",
        Kind::Pie => "Pie",
    }
}

/// A chart being set up, or dragged.
#[derive(Default)]
pub struct Charting {
    pub open: bool,
    /// The table and sheet it is for, and the revision its cells were chosen in.
    on: (String, SheetId),
    revision: u64,
    /// The chart it takes the place of, and which one that is. Two can be the same in all else.
    old: Option<(usize, Chart)>,
    kind: Kind,
    by_row: bool,
    title: TextEdit,
    cells: TextEdit,
    trouble: Option<String>,
    pub drag: Option<Dragged>,
}

/// A chart held by the pointer, which has moved this far.
pub struct Dragged {
    at: usize,
    revision: u64,
    chart: Chart,
    /// Its corner is held, which changes its size.
    is_corner: bool,
    by: [f32; 2],
}

/// The cells of a chart as they are typed.
fn cells_text(range: Rect) -> String {
    if range.min.row == 0 && range.max.row + 1 == MAX_ROWS {
        return format!("{}:{}", col_name(range.min.col), col_name(range.max.col));
    }
    range.to_string()
}

pub fn typed_cells(typed: &str) -> Option<Rect> {
    let input = format!("={}", typed.trim());
    match &parse::references(&input)[..] {
        [(cells, span)] if cells.sheet.is_none() && *span == (1..input.len()) => Some(cells.rect()),
        _ => None,
    }
}

impl App {
    /// The columns around the active one, up to an empty one on either side.
    fn columns_around(&self) -> Rect {
        let cells = self.sheet().cells().iter();
        let filled: BTreeSet<u32> = (cells.filter(|(_, c)| !c.input.is_empty()))
            .map(|(p, _)| p.col)
            .collect();
        let active = self.sel().active.col;
        let at = if filled.contains(&active) {
            active
        } else {
            filled.first().copied().unwrap_or(active)
        };
        let is_filled = |c: &u32| filled.contains(c);
        let min = (0..at).rev().take_while(is_filled).last().unwrap_or(at);
        let max = (at + 1..MAX_COLS).take_while(is_filled).last();
        Rect::new(Pos::new(min, 0), Pos::new(max.unwrap_or(at), MAX_ROWS - 1))
    }

    /// Sets up a chart of the selected cells, or of the columns around when only one is selected.
    pub fn open_chart(&mut self) {
        let range = if self.sel().rect().is_single() {
            self.columns_around()
        } else {
            self.widened()
        };
        let first = self.sheet().used().1.min(range.max.row + 1);
        let has_dates = (range.min.row..first)
            .take(20)
            .filter_map(|row| self.calc().values().get(&Pos::new(range.min.col, row)))
            .any(|c| c.format == Format::Date && matches!(c.value, Value::Num(_)));
        self.charting = Charting {
            open: true,
            on: (self.doc().id.clone(), self.doc().sheet().id),
            revision: self.doc().revision,
            kind: if has_dates { Kind::Line } else { Kind::Column },
            by_row: Chart::goes_across(self.sheet(), self.calc(), range),
            cells: TextEdit::new(cells_text(range)),
            ..Charting::default()
        };
    }

    fn change_chart(&mut self, i: usize) {
        let Some(old) = self.sheet().charts().get(i).cloned() else {
            return;
        };
        self.charting = Charting {
            open: true,
            on: (self.doc().id.clone(), self.doc().sheet().id),
            revision: self.doc().revision,
            kind: old.kind,
            by_row: old.by_row,
            title: TextEdit::new(old.title.clone()),
            cells: TextEdit::new(cells_text(old.range)),
            old: Some((i, old)),
            ..Charting::default()
        };
    }

    /// The chart as set up in the dialog, or what is wrong.
    fn asked_chart(&self) -> Result<Chart, String> {
        let c = &self.charting;
        let range = typed_cells(&c.cells.text)
            .ok_or("Type the cells to draw, such as A1:C12, or A:C for whole columns.")?;
        let title = c.title.text.trim().to_string();
        let chart = match &c.old {
            Some((_, old)) => Chart {
                kind: c.kind,
                by_row: c.by_row,
                title,
                range,
                ..old.clone()
            },
            None => {
                let at = self.place_beside(range);
                Chart {
                    kind: c.kind,
                    range,
                    by_row: c.by_row,
                    title,
                    col: at.col,
                    row: at.row,
                    width: SIZE.0,
                    height: SIZE.1,
                }
            }
        };
        if !chart.is_sound() {
            return Err("Make the title shorter.".into());
        }
        Ok(chart)
    }

    /// Where a new chart goes: right of the sheet's cells, and below the charts already there.
    fn place_beside(&self, range: Rect) -> Pos {
        let sheet = self.sheet();
        let col = sheet.used().0.max(1).min(sheet.cols() - 1);
        // Not at a row that is kept, which would leave it out of view after scrolling.
        let mut row = range
            .min
            .row
            .max(grid::kept_rows(self))
            .min(sheet.rows() - 1);
        let tall = |height: u16| (f32::from(height) / grid::ROW_H).ceil() as u32 + 1;
        let mut taken: Vec<&Chart> = sheet.charts().iter().filter(|c| c.col >= col).collect();
        taken.sort_by_key(|c| c.row);
        for c in taken {
            if row < c.row + tall(c.height) && c.row < row + tall(SIZE.1) {
                row = c.row + tall(c.height);
            }
        }
        Pos::new(col, row.min(sheet.rows() - 1))
    }

    pub fn save_chart(&mut self, tx: &mut Tx) {
        if self.charting.on != (self.doc().id.clone(), self.doc().sheet().id) {
            self.charting.open = false;
            return;
        }
        let mut charts = self.sheet().charts().to_vec();
        let place = self.charting.old.as_ref().map(|(i, _)| *i);
        let made = if self.charting.revision != self.doc().revision {
            // An agent or the shared folder may have moved the cells or changed the chart since.
            Err("The table has changed. Close this and open it again.".into())
        } else if place.is_none() && charts.len() >= CHART_LIMIT {
            Err(format!(
                "A sheet can have {CHART_LIMIT} charts. Delete one first."
            ))
        } else {
            self.asked_chart()
        };
        let chart = match made {
            Ok(chart) => chart,
            Err(why) => {
                self.charting.trouble = Some(why);
                return;
            }
        };
        if !self.may_have_charts() {
            return;
        }
        self.charting.open = false;
        let is_new = place.is_none();
        let at = Pos::new(chart.col, chart.row);
        match place {
            Some(k) => charts[k] = chart,
            None => charts.push(chart),
        }
        self.change(tx, |s| s.set_charts(charts));
        if is_new {
            // First its far corner, so that all of it is in view where it fits.
            let far = grid::cell_near(self, {
                let [x, y] = grid::place_of(self, at);
                [x + f32::from(SIZE.0), y + f32::from(SIZE.1)]
            });
            grid::reveal(self, far, tx);
            grid::reveal(self, at, tx);
            tx.announce("Added a chart.", rune::LiveRegion::Polite);
        }
    }

    fn delete_chart(&mut self, i: usize, tx: &mut Tx) {
        let mut charts = self.sheet().charts().to_vec();
        if i < charts.len() {
            charts.remove(i);
            self.change(tx, |s| s.set_charts(charts));
            tx.announce("Deleted the chart.", rune::LiveRegion::Polite);
        }
    }

    /// Works out what the charts on screen draw.
    pub fn redraw_charts(&mut self) {
        let sheet = self.sheet();
        if sheet.charts().is_empty() {
            self.charts.clear();
            return;
        }
        let filled = Filled::of(sheet);
        self.charts = (sheet.charts().iter())
            .map(|c| c.data(sheet, self.calc(), &self.hidden, filled))
            .collect();
    }
}

/// What a chart's menu does. The table can change while it is open, and then the chart may be
/// another one.
fn menu(app: &App, i: usize) -> impl Fn(&mut App, Option<&str>, &mut Tx) + 'static {
    let on = |s: &App| (s.doc().id.clone(), s.doc().sheet().id, s.doc().revision);
    let was = on(app);
    move |s, id, tx| match id {
        Some(_) if on(s) != was => {
            tx.announce(
                "The table has changed. Try again.",
                rune::LiveRegion::Polite,
            );
        }
        Some("change") => s.change_chart(i),
        Some("delete") => s.delete_chart(i, tx),
        _ => {}
    }
}

fn menu_items() -> PopupMenu {
    PopupMenu::new()
        .item(PopupItem::new("change", "Change Chart…"))
        .item(PopupItem::new("delete", "Delete Chart"))
}

/// Moves a chart, or changes its size when its corner is held.
fn drag(app: &mut App, d: &mut Drag, tx: &mut Tx, i: usize, is_corner: bool) {
    if app.viewing.is_some() {
        return;
    }
    match d.phase {
        Phase::Down if d.clicks == 2 && !is_corner => {
            if !grid::ends_away(app, tx) {
                app.change_chart(i);
            }
        }
        Phase::Down => {
            if grid::ends_away(app, tx) {
                return;
            }
            let revision = app.doc().revision;
            app.charting.drag = app.sheet().charts().get(i).map(|chart| Dragged {
                at: i,
                revision,
                chart: chart.clone(),
                is_corner,
                by: [0.0; 2],
            });
        }
        Phase::Move => {
            if let Some(held) = &mut app.charting.drag {
                held.by = [d.dx, d.dy];
                tx.instant();
            }
        }
        Phase::Up => {
            let Some(held) = app.charting.drag.take() else {
                return;
            };
            tx.instant();
            // The table may have changed while it was held.
            let is_other = held.revision != app.doc().revision;
            if is_other || d.cancelled || held.by == [0.0; 2] {
                return;
            }
            let [x, y, w, h] = held.shown(app);
            let mut charts = app.sheet().charts().to_vec();
            let c = &mut charts[held.at];
            if is_corner {
                (c.width, c.height) = (w as u16, h as u16);
            } else {
                let at = grid::cell_near(app, [x, y]);
                (c.col, c.row) = (at.col, at.row);
            }
            app.change(tx, |s| s.set_charts(charts));
        }
    }
}

/// Where a chart is among the cells that scroll, and how large.
fn frame(app: &App, c: &Chart) -> [f32; 4] {
    let [x, y] = grid::place_of(app, Pos::new(c.col, c.row));
    let (w, h) = (f32::from(c.width), f32::from(c.height));
    let [wide, tall] = grid::extent(app);
    [x.min(wide - w).max(0.0), y.min(tall - h).max(0.0), w, h]
}

impl Dragged {
    fn shown(&self, app: &App) -> [f32; 4] {
        let [x, y, w, h] = frame(app, &self.chart);
        let [dx, dy] = self.by;
        if self.is_corner {
            let within = |n: f32, (min, max): (u16, u16)| n.clamp(min.into(), max.into()).round();
            [x, y, within(w + dx, WIDE), within(h + dy, TALL)]
        } else {
            [(x + dx).max(0.0), (y + dy).max(0.0), w, h]
        }
    }
}

/// What a chart shows, in words.
fn told(chart: &Chart, data: &Data) -> String {
    let names: Vec<&str> = data.series.iter().map(|s| &*s.name).collect();
    let title = if chart.title.is_empty() {
        String::new()
    } else {
        format!("{}. ", chart.title)
    };
    format!(
        "{title}Chart with {} of {}, {} points",
        kind_name(chart.kind).to_lowercase(),
        if names.is_empty() {
            "nothing".into()
        } else {
            names.join(", ")
        },
        data.labels.len()
    )
}

/// The marks of a plot, in a box of its size.
fn drawing(plot: Plot, [w, h]: [f32; 2]) -> Vec<El> {
    let mut shape = Shape::new();
    let mut texts = Vec::new();
    for mark in plot.marks {
        match mark {
            Mark::Area(points, color) => shape = shape.fill(points, color),
            Mark::Line(points, width, color) => shape = shape.stroke(points, width, color),
            Mark::Text(label) => texts.push(words(label)),
        }
    }
    let mut out = vec![canvas(shape).absolute(0.0, 0.0).size(w, h).inert()];
    out.extend(texts);
    out.extend(plot.spots.into_iter().enumerate().map(|(i, spot)| {
        let [x, y, w, h] = spot.at;
        el().key(format!("spot-{i}"))
            .absolute(x, y)
            .size(w, h)
            .help(spot.says)
    }));
    out
}

fn words(l: Label) -> El {
    text(l.text)
        .font(font(l.size, if l.bold { 600.0 } else { 400.0 }))
        .color(l.ink)
        .align(match l.align {
            HAlign::Left => Align::Start,
            HAlign::Center => Align::Center,
            HAlign::Right => Align::End,
        })
        .align_y(Align::Center)
        .truncate()
        .absolute(l.x, l.y)
        .size(l.w, l.h)
        .inert()
}

/// The charts that reach into the part of the cells between `from` and `to`.
pub fn over(app: &App, t: &Theme, from: [f32; 2], to: [f32; 2]) -> Vec<El> {
    let charts = app.sheet().charts().iter().zip(&app.charts).enumerate();
    charts
        .filter_map(|(i, (chart, data))| {
            let held = app.charting.drag.as_ref();
            let held = held.filter(|d| d.at == i && d.chart == *chart);
            let [x, y, w, h] = held.map_or_else(|| frame(app, chart), |d| d.shown(app));
            if held.is_none() && (x > to[0] || y > to[1] || x + w < from[0] || y + h < from[1]) {
                return None;
            }
            let card = el()
                .key(format!("chart-{i}"))
                .role("group")
                .label(told(chart, data))
                .absolute(x, y)
                .size(w, h)
                .fill(t.bg)
                .border(1.0, if held.is_some() { t.accent } else { t.edge })
                .radius(8.0)
                .shadow(1.0, 4.0, t.shadow.alpha(0.08))
                .cursor(Cursor::Default)
                .on_drag(move |s: &mut App, d: &mut Drag, tx: &mut Tx| drag(s, d, tx, i, false))
                .children(drawing(plot(chart, data, t, [w, h]), [w, h]));
            if app.viewing.is_some() {
                return Some(card);
            }
            let key = format!("chart-menu-{i}");
            let more = ui::button(t, &key, "Chart Options")
                .absolute(w - 30.0, 4.0)
                .min_w(0.0)
                .size(24.0, 24.0)
                .child(icon(&icons::MORE, 16.0).color(t.muted))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    if !grid::ends_away(s, tx) {
                        tx.popup_menu(menu_items(), &key, menu(s, i));
                    }
                });
            let corner = el()
                .key(format!("chart-corner-{i}"))
                .label("Resize Chart")
                .absolute(w - 14.0, h - 14.0)
                .size(14.0, 14.0)
                .cursor(Cursor::Crosshair)
                .on_drag(move |s: &mut App, d: &mut Drag, tx: &mut Tx| drag(s, d, tx, i, true))
                .child(
                    canvas(
                        Shape::new()
                            .stroke(vec![[3.0, 10.0], [10.0, 3.0]], 1.0, t.faint)
                            .stroke(vec![[7.0, 10.0], [10.0, 7.0]], 1.0, t.faint),
                    )
                    .size(14.0, 14.0)
                    .inert(),
                );
            Some(
                card.on_secondary_press(move |s: &mut App, at, tx: &mut Tx| {
                    if !grid::ends_away(s, tx) {
                        tx.popup_menu(menu_items(), at, menu(s, i));
                    }
                })
                .child(more)
                .child(corner),
            )
        })
        .collect()
}

fn kind_menu(now: Kind) -> PopupMenu {
    PopupMenu::new().items(
        (KINDS.iter().enumerate())
            .map(|(i, k)| PopupItem::new(i.to_string(), kind_name(*k)).checked(*k == now)),
    )
}

pub fn dialog(app: &App, t: &Theme, kit: &Kit, layer: &mut Vec<El>) {
    let c = &app.charting;
    if !c.open {
        return;
    }
    let kit = ui::dialog_kit(kit, t);
    let close = |s: &mut App| s.charting.open = false;
    let field = |key: &'static str, edit: &TextEdit, asks: &'static str| {
        text_input(edit, font(13.0, 400.0))
            .key(key)
            .label(asks)
            .placeholder(asks, t.muted)
            .color(t.text)
            .caret(t.accent, t.accent.alpha(0.25))
            .no_focus_ring()
            .single_line()
            .align_y(Align::Center)
            .min_w(0.0)
            .h(26.0)
            .px(8.0)
            .radius(7.0)
            .fill(t.field)
            .on_submit(App::save_chart)
    };
    let kind = c.kind;
    let picker = ui::picker(t, "chart-kind", "Kind of Chart", kind_name(kind)).on_press(
        move |_: &mut App, tx: &mut Tx| {
            tx.popup_menu(kind_menu(kind), "chart-kind", |s: &mut App, id, _| {
                let kind = (id.and_then(|id| id.parse().ok())).and_then(|i: usize| KINDS.get(i));
                if let Some(kind) = kind {
                    s.charting.kind = *kind;
                }
            });
        },
    );
    let across = ui::check(t, "chart-across", "Draw Each Row", c.by_row)
        .on_press(|s: &mut App| s.charting.by_row = !s.charting.by_row);
    let size = [f32::from(SIZE.0), 200.0];
    let preview = el()
        .key("chart-preview")
        .size(size[0], size[1])
        .border(1.0, t.edge)
        .radius(8.0)
        .instant_changes()
        .children(app.asked_chart().ok().into_iter().flat_map(|chart| {
            let data = chart.data(
                app.sheet(),
                app.calc(),
                &app.hidden,
                Filled::of(app.sheet()),
            );
            drawing(plot(&chart, &data, t, size), size)
        }));
    let trouble = c.trouble.clone().map(|why| {
        text(why)
            .key("chart-trouble")
            .role("status")
            .font(font(13.0, 400.0))
            .color(t.text)
            .wrap()
            .w_full()
    });
    let (title, go) = match c.old {
        Some(_) => ("Change Chart", "Save"),
        None => ("New Chart", "Add"),
    };
    Dialog::new("chart", title)
        .open(true)
        .close_button(false)
        .fit()
        .width(432.0)
        .body_padded(true)
        .body_scrollable(true)
        .on_close(close)
        .child(
            col()
                .w_full()
                .gap(10.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(picker)
                        .child(
                            field(CELLS, &c.cells, "Cells")
                                .grow(1.0)
                                .on_edit(|s: &mut App| &mut s.charting.cells),
                        )
                        .child(across),
                )
                .child(
                    field(TITLE, &c.title, "Title")
                        .autofocus()
                        .w_full()
                        .on_edit(|s: &mut App| &mut s.charting.title),
                )
                .child(preview)
                .children(trouble),
        )
        .footer(
            row()
                .gap(8.0)
                .child(ui::push(t, "chart-cancel", "Cancel", false).on_press(close))
                .child(
                    ui::push(t, "chart-save", go, true)
                        .default_button()
                        .on_press(App::save_chart),
                ),
        )
        .build(&kit, layer);
}
