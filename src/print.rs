//! Lays a sheet out on pages, to print or to save as a PDF.

use rune::{Color, LiveRegion, Tx};
use serde::Serialize;

use crate::app::App;
use crate::engine::date::Order;
use crate::engine::value::grouped;
use crate::engine::{Format, HAlign, Pos, Value};
use crate::grid::{self, PAD, ROW_H};
use crate::plot::{Mark, plot};
use crate::theme::{FONT_SIZE, Theme, theme};
use crate::ui;

/// Drawing takes the Mac about 40 ms a page.
const PAGE_LIMIT: usize = 500;
const MARGIN: f32 = 36.0;
/// Room below the rows for the page's number.
const FOOT: f32 = 18.0;
/// Points for each of the screen's pixels: at most this many, which makes text just under 10
/// points, and fewer to fit the columns on a page.
const LARGEST: f32 = 0.75;
/// Smaller than this nobody can read it, so columns that still don't fit go on more pages.
const SMALLEST: f32 = 0.35;

/// One thing to draw. Places and sizes are in points from the page's top left.
#[derive(Debug, Serialize)]
#[serde(tag = "is")]
pub enum Item {
    Fill {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: String,
    },
    /// A filled shape with these corners.
    Area {
        points: Vec<[f32; 2]>,
        color: String,
    },
    Text {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        text: String,
        size: f32,
        align: &'static str,
        bold: bool,
        italic: bool,
        color: String,
    },
    Line {
        points: Vec<[f32; 2]>,
        width: f32,
        color: String,
    },
}

#[derive(Serialize)]
pub struct Pages {
    title: String,
    pub w: f32,
    pub h: f32,
    pub pages: Vec<Vec<Item>>,
}

/// Width and height of the paper most used where dates are written this way.
fn paper(dates: Order) -> (f32, f32) {
    match dates {
        Order::Month => (612.0, 792.0),
        Order::Day => (595.0, 842.0),
    }
}

/// Splits columns into runs that each fit `room`, as few as there can be.
fn runs(widths: &[f32], room: f32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let (mut from, mut wide) = (0, 0.0);
    for (c, w) in widths.iter().enumerate() {
        if wide + w > room && c > from {
            out.push((from as u32, c as u32));
            (from, wide) = (c, 0.0);
        }
        wide += w;
    }
    out.push((from as u32, widths.len() as u32));
    out
}

/// The sheet on screen, one page wide where that can be read, with a kept heading row on each page.
pub fn lay_out(app: &App) -> Result<Pages, String> {
    let sheet = app.sheet();
    let (mut cols, rows) = sheet.used();
    if rows == 0 && sheet.charts().is_empty() {
        return Err("There is nothing on this sheet to print.".into());
    }
    let t = theme(false);
    let (short, long) = paper(app.dates);
    let [upright, sideways] = [short, long].map(|w| (w - 2.0 * MARGIN) / LARGEST);
    let mut total: f32 = (0..cols).map(|c| sheet.width(c)).sum();
    // Text at the end that runs on over empty columns takes them along, if a page has room.
    let end = (sheet.cells().iter())
        .filter(|(_, cell)| !cell.input.is_empty())
        .map(|(p, _)| {
            let shown = grid::shown(app, &t, *p, 0.0, sheet.width(p.col));
            grid::col_x(sheet, p.col) + shown.x + shown.w
        })
        .fold(0.0, f32::max);
    while total < end && total + sheet.width(cols) <= sideways {
        total += sheet.width(cols);
        cols += 1;
    }

    let (w, h) = if total > upright {
        (long, short)
    } else {
        (short, long)
    };
    let room = w - 2.0 * MARGIN;
    let scale = (room / total).clamp(SMALLEST, LARGEST);
    let widths: Vec<f32> = (0..cols).map(|c| sheet.width(c)).collect();
    // Without cells there are only the charts.
    let runs = if rows == 0 {
        Vec::new()
    } else {
        runs(&widths, room / scale)
    };
    let head = u32::from(sheet.header);
    let fit = ((h - 2.0 * MARGIN - FOOT) / (ROW_H * scale)) as u32 - head;
    let shown: Vec<u32> = app.hidden.within((head, rows)).collect();
    let sheets = (shown.len() as u32).div_ceil(fit).max(1);
    let charts = chart_pages(app, &t, [room, h - 2.0 * MARGIN - FOOT]);
    let count = runs.len() * sheets as usize + charts.len();
    if count > PAGE_LIMIT {
        return Err(format!(
            "This sheet takes {} pages. At most {PAGE_LIMIT} can be printed at once.",
            grouped(count as f64, 0)
        ));
    }

    let title = app.file_name();
    let mut pages = Vec::with_capacity(count);
    for run in runs {
        for k in 0..sheets {
            let on_page = shown.iter().skip((k * fit) as usize).take(fit as usize);
            let rows: Vec<u32> = (0..head).chain(on_page.copied()).collect();
            pages.push(page(app, run, &rows, scale));
        }
    }
    pages.extend(charts);
    if count > 1 {
        for (i, page) in pages.iter_mut().enumerate() {
            let foot = |text, align| Item::Text {
                x: MARGIN,
                y: h - MARGIN - FOOT + 6.0,
                w: room,
                h: 12.0,
                text,
                size: 8.0,
                align,
                bold: false,
                italic: false,
                color: t.muted.hex(),
            };
            page.push(foot(title.clone(), "left"));
            page.push(foot(format!("Page {} of {count}", i + 1), "right"));
        }
    }
    Ok(Pages { title, w, h, pages })
}

/// The charts, on pages of their own after the cells, where none is cut in two.
fn chart_pages(app: &App, t: &Theme, [wide, tall]: [f32; 2]) -> Vec<Vec<Item>> {
    let mut pages: Vec<Vec<Item>> = Vec::new();
    let mut y = f32::INFINITY;
    for (chart, data) in app.sheet().charts().iter().zip(&app.charts) {
        let (w, h) = (f32::from(chart.width), f32::from(chart.height));
        let scale = LARGEST.min(wide / w).min(tall / h);
        if y + h * scale > tall {
            pages.push(Vec::new());
            y = 0.0;
        }
        let at = |[px, py]: [f32; 2]| [MARGIN + px * scale, MARGIN + y + py * scale];
        let all = |points: Vec<[f32; 2]>| points.into_iter().map(at).collect();
        let items = (plot(chart, data, t, [w, h]).marks.into_iter()).map(|mark| match mark {
            Mark::Area(points, color) => Item::Area {
                points: all(points),
                color: color.hex(),
            },
            Mark::Line(points, width, color) => Item::Line {
                points: all(points),
                width: width * scale,
                color: color.hex(),
            },
            Mark::Text(l) => {
                let [x, y] = at([l.x, l.y]);
                Item::Text {
                    x,
                    y,
                    w: l.w * scale,
                    h: l.h * scale,
                    text: l.text,
                    size: l.size * scale,
                    align: align_name(l.align),
                    bold: l.bold,
                    italic: false,
                    color: l.ink.hex(),
                }
            }
        });
        if let Some(page) = pages.last_mut() {
            page.extend(items);
        }
        y += h * scale + 16.0;
    }
    pages
}

fn align_name(align: HAlign) -> &'static str {
    match align {
        HAlign::Left => "left",
        HAlign::Center => "center",
        HAlign::Right => "right",
    }
}

fn page(app: &App, (from, to): (u32, u32), rows: &[u32], scale: f32) -> Vec<Item> {
    let (sheet, t) = (app.sheet(), theme(false));
    let left = grid::col_x(sheet, from);
    let wide = grid::col_x(sheet, to) - left;
    let tall = rows.len() as f32 * ROW_H;
    let at = |x: f32, y: f32| [MARGIN + x * scale, MARGIN + y * scale];
    let line = |points: &[[f32; 2]], width: f32, color: Color| Item::Line {
        points: points.iter().map(|[x, y]| at(*x, *y)).collect(),
        width: width * scale,
        color: color.hex(),
    };
    let (mut fills, mut lines, mut texts) = (Vec::new(), Vec::new(), Vec::new());
    let mut merged = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let y = i as f32 * ROW_H;
        for c in from..to {
            let p = Pos::new(c, *row);
            let block = sheet.block(p);
            if !block.is_single() {
                // Drawn once, by the first of them that is on the page.
                let is_first = c == block.min.col.max(from)
                    && (i == 0 || !block.contains(Pos::new(c, rows[i - 1])));
                if !is_first {
                    continue;
                }
            }
            let end = grid::col_x(sheet, (block.max.col + 1).min(to)) - left;
            let deep = rows[i..].iter().take_while(|row| **row <= block.max.row);
            let (x, h) = (grid::col_x(sheet, c) - left, deep.count() as f32 * ROW_H);
            let w = end - x;
            // What it shows is on the page it begins on.
            let is_start =
                c == block.min.col && app.hidden.place(*row) == app.hidden.place(block.min.row);
            let p = block.min;
            let style = app.drawn_style(p);
            if !block.is_single() {
                // Over the lines between them.
                let [left, top] = at(x, y);
                merged.push(Item::Fill {
                    x: left,
                    y: top,
                    w: w * scale,
                    h: h * scale,
                    color: style.fill.map_or(t.bg, |tint| t.fill(tint)).hex(),
                });
                let around = [[x, y], [end, y], [end, y + h], [x, y + h], [x, y]];
                merged.push(line(&around, 0.7, t.edge));
            }
            if let Some(tint) = style.fill.filter(|_| block.is_single()) {
                let [x, y] = at(x, y);
                fills.push(Item::Fill {
                    x,
                    y,
                    w: w * scale,
                    h: ROW_H * scale,
                    color: t.fill(tint).hex(),
                });
            }
            if sheet.input(p).is_empty() || !is_start {
                continue;
            }
            let y = y + (h - ROW_H) / 2.0;
            match app.calc().value(p) {
                Value::Spark(ns) => {
                    let points: Vec<_> = (grid::spark_points(&ns, w).into_iter())
                        .map(|[px, py]| [x + px, y + py])
                        .collect();
                    texts.push(line(&points, 1.5, grid::spark_ink(&t, style)));
                }
                Value::Bool(on) if style.format == Format::Checkbox => {
                    let (x, y) = (
                        x + grid::box_left(style.align, w),
                        y + (ROW_H - grid::BOX) / 2.0,
                    );
                    let far = grid::BOX;
                    let around = [[0.0, 0.0], [far, 0.0], [far, far], [0.0, far], [0.0, 0.0]];
                    let ink = style.color.map_or(t.text, |tint| t.ink(tint));
                    texts.push(line(&around.map(|[a, b]| [x + a, y + b]), 1.0, ink));
                    if on {
                        let tick = [[3.6, 8.4], [6.4, 11.2], [12.4, 4.8]];
                        texts.push(line(&tick.map(|[a, b]| [x + a, y + b]), 1.6, ink));
                    }
                }
                _ => {
                    let shown = grid::shown(app, &t, p, x, w);
                    // Not past the page's columns.
                    let (start, end) = (shown.x.max(0.0), (shown.x + shown.w).min(wide));
                    let [x, y] = at(start + PAD, y);
                    texts.push(Item::Text {
                        x,
                        y,
                        w: (end - start - 2.0 * PAD) * scale,
                        h: ROW_H * scale,
                        text: shown.text.replace(['\n', '\r'], " "),
                        size: FONT_SIZE * scale,
                        align: align_name(shown.align),
                        bold: style.bold,
                        italic: style.italic,
                        color: shown.ink.hex(),
                    });
                }
            }
        }
    }
    for i in 0..=rows.len() {
        let y = i as f32 * ROW_H;
        lines.push(line(&[[0.0, y], [wide, y]], 0.7, t.edge));
    }
    for c in from..=to {
        let x = grid::col_x(sheet, c) - left;
        lines.push(line(&[[x, 0.0], [x, tall]], 0.7, t.edge));
    }
    fills.extend(lines);
    fills.extend(merged);
    fills.extend(texts);
    fills
}

impl App {
    /// Opens the print dialog, which can also save a PDF.
    pub fn print(&mut self, tx: &mut Tx) {
        match lay_out(self) {
            Ok(pages) => out::print(self, pages, tx),
            Err(why) => ui::tell("Can’t print this sheet.", &why),
        }
    }
}

#[cfg(target_os = "macos")]
mod out {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::*;

    /// Draws the pages. Nothing here can without unsafe code, and every Mac can run this.
    const DRAW: &str = include_str!("print.js");

    /// Draws the pages into a PDF at `to`, or shows the print dialog.
    pub fn draw(pages: &Pages, to: Option<&Path>) -> Result<(), String> {
        let json = serde_json::to_vec(pages).map_err(|e| e.to_string())?;
        let mut command = Command::new("/usr/bin/osascript");
        command.args(["-l", "JavaScript", "-e", DRAW]).args(to);
        let mut child = (command.stdin(Stdio::piped()))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let sent = child.stdin.take().map(|mut to| to.write_all(&json));
        let done = child.wait_with_output().map_err(|e| e.to_string())?;
        if !done.status.success() {
            return Err(String::from_utf8_lossy(&done.stderr).trim().into());
        }
        sent.transpose().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Draws on another thread, since a long sheet takes seconds.
    fn start(app: &App, pages: Pages, to: Option<std::path::PathBuf>) {
        let Some(handle) = app.handle.clone() else {
            return;
        };
        std::thread::spawn(move || {
            let done = draw(&pages, to.as_deref());
            handle.update(move |_, tx: &mut Tx| match done {
                Ok(()) if to.is_some() => tx.announce("Saved the PDF.", LiveRegion::Polite),
                Ok(()) => {}
                Err(why) if to.is_some() => ui::tell("Couldn’t save the PDF.", &why),
                Err(why) => ui::tell("Couldn’t print.", &why),
            });
        });
    }

    pub fn print(app: &App, pages: Pages, tx: &mut Tx) {
        tx.announce("Opening the print dialog.", LiveRegion::Polite);
        start(app, pages, None);
    }

    impl App {
        pub fn export_pdf(&mut self, tx: &mut Tx) {
            let pages = match lay_out(self) {
                Ok(pages) => pages,
                Err(why) => return ui::tell("Can’t make a PDF of this sheet.", &why),
            };
            let options = rune::FileDialogOptions {
                title: "Export PDF".into(),
                file_name: Some(format!("{}.pdf", pages.title)),
                ..Default::default()
            };
            tx.save_file(options, move |app: &mut Self, picked, _| match picked {
                Ok(Some(path)) => start(app, pages, Some(path)),
                Ok(None) => {}
                Err(e) => ui::tell("Couldn’t save the PDF.", &e.to_string()),
            });
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod out {
    use std::fmt::Write;

    use js_sys::wasm_bindgen::{JsCast, JsValue};
    use js_sys::{Array, Function, Promise, Reflect};

    use super::*;

    const FRAME: &str = "print-pages";

    fn escaped(s: &str) -> String {
        (s.replace('&', "&amp;").replace('<', "&lt;"))
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    fn joined(points: &[[f32; 2]]) -> String {
        let points: Vec<_> = points.iter().map(|[x, y]| format!("{x},{y}")).collect();
        points.join(" ")
    }

    fn html(pages: &Pages) -> String {
        let (w, h) = (pages.w, pages.h);
        let mut out = format!(
            "<!doctype html><meta charset=utf-8><title>{}</title><style>\
             @page{{size:{w}pt {h}pt;margin:0}}body{{margin:0;font-family:Inter,system-ui,sans-serif;\
             font-variant-numeric:tabular-nums;-webkit-print-color-adjust:exact;print-color-adjust:exact}}\
             section{{position:relative;width:{w}pt;height:{h}pt;overflow:hidden;break-after:page}}\
             section:last-child{{break-after:auto}}\
             section>*{{position:absolute}}p{{margin:0;white-space:pre;overflow:hidden;\
             text-overflow:ellipsis}}svg{{left:0;top:0}}</style>",
            escaped(&pages.title)
        );
        // Writing to a string can't fail.
        for page in &pages.pages {
            out.push_str("<section>");
            for item in page {
                let _ = match item {
                    Item::Fill { x, y, w, h, color } => write!(
                        out,
                        "<div style=\"left:{x}pt;top:{y}pt;width:{w}pt;height:{h}pt;\
                         background:{color}\"></div>"
                    ),
                    Item::Area { points, color } => write!(
                        out,
                        "<svg width=\"{w}pt\" height=\"{h}pt\" viewBox=\"0 0 {w} {h}\">\
                         <polygon points=\"{}\" fill=\"{color}\"/></svg>",
                        joined(points)
                    ),
                    Item::Text {
                        x,
                        y,
                        w,
                        h,
                        text,
                        size,
                        align,
                        bold,
                        italic,
                        color,
                    } => write!(
                        out,
                        "<p style=\"left:{x}pt;top:{y}pt;width:{w}pt;height:{h}pt;line-height:{h}pt;\
                         font-size:{size}pt;text-align:{align};font-weight:{};font-style:{};\
                         color:{color}\">{}</p>",
                        if *bold { 600 } else { 400 },
                        if *italic { "italic" } else { "normal" },
                        escaped(text)
                    ),
                    Item::Line {
                        points,
                        width,
                        color,
                    } => write!(
                        out,
                        "<svg width=\"{w}pt\" height=\"{h}pt\" viewBox=\"0 0 {w} {h}\">\
                         <polyline points=\"{}\" fill=\"none\" stroke=\"{color}\" \
                         stroke-width=\"{width}\"/></svg>",
                        joined(points)
                    ),
                };
            }
            out.push_str("</section>");
        }
        out
    }

    fn call(on: &JsValue, name: &str, args: &[&str]) -> Result<JsValue, JsValue> {
        let f: Function = Reflect::get(on, &name.into())?.dyn_into()?;
        f.apply(
            on,
            &args.iter().map(|a| JsValue::from_str(a)).collect::<Array>(),
        )
    }

    /// Prints from a frame of its own, so that the pages are all there is on paper.
    async fn show(html: String) -> Result<(), JsValue> {
        let document = Reflect::get(&js_sys::global(), &"document".into())?;
        // The one from last time. It can't go right after printing: some browsers still read it.
        let old = call(&document, "getElementById", &[FRAME])?;
        if !old.is_null() {
            call(&old, "remove", &[])?;
        }
        let frame = call(&document, "createElement", &["iframe"])?;
        call(&frame, "setAttribute", &["id", FRAME])?;
        call(&frame, "setAttribute", &["aria-hidden", "true"])?;
        // What is typed in a cell is only ever text there, and no script could run.
        call(
            &frame,
            "setAttribute",
            &["sandbox", "allow-same-origin allow-modals"],
        )?;
        let hidden = "position:fixed;right:0;bottom:0;width:0;height:0;border:0";
        call(&frame, "setAttribute", &["style", hidden])?;
        call(&frame, "setAttribute", &["srcdoc", &html])?;
        let loaded = Promise::new(&mut |done, _| {
            Reflect::set(&frame, &"onload".into(), &done).ok();
        });
        let body = Reflect::get(&document, &"body".into())?;
        let append: Function = Reflect::get(&body, &"appendChild".into())?.dyn_into()?;
        append.call1(&body, &frame)?;
        js_sys::futures::JsFuture::from(loaded).await?;
        let window = Reflect::get(&frame, &"contentWindow".into())?;
        call(&window, "print", &[])?;
        Ok(())
    }

    pub fn print(_: &App, pages: Pages, tx: &mut Tx) {
        tx.announce("Opening the print dialog.", LiveRegion::Polite);
        js_sys::futures::spawn_local(async move {
            if show(html(&pages)).await.is_err() {
                ui::tell(
                    "Couldn’t print.",
                    "The browser didn’t open its print dialog.",
                );
            }
        });
    }
}
