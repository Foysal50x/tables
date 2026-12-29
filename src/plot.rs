//! What a chart looks like: shapes and text placed in its box, for the screen and for paper.

use rune::Color;

use crate::engine::chart::{Chart, Data, Kind, Series};
use crate::engine::value::{self, general, grouped};
use crate::engine::{Format, HAlign, Value};
use crate::theme::{FONT_SIZE, Theme, text_width};

/// Text size of labels, and of the title.
const SMALL: f32 = 11.0;
const PAD: f32 = 12.0;
/// The line at the top that has the title, and on screen the button.
const HEAD: f32 = 32.0;
const BUTTON: f32 = 24.0;
const LINE: f32 = 16.0;
const SWATCH: f32 = 8.0;
/// The thickest a bar gets, and the room between two that touch.
const THICK: f32 = 24.0;
const GAP: f32 = 2.0;
/// The most parts a pie has. Smaller ones are drawn together.
const PARTS: usize = 6;

pub enum Mark {
    Area(Vec<[f32; 2]>, Color),
    Line(Vec<[f32; 2]>, f32, Color),
    Text(Label),
}

pub struct Label {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub text: String,
    pub size: f32,
    pub bold: bool,
    pub align: HAlign,
    pub ink: Color,
}

/// What the pointer over a part of a chart is told.
pub struct Spot {
    pub at: [f32; 4],
    pub says: String,
}

#[derive(Default)]
pub struct Plot {
    pub marks: Vec<Mark>,
    pub spots: Vec<Spot>,
}

/// The part of the box that values are drawn in.
#[derive(Clone, Copy)]
struct Area {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

fn wide(s: &str) -> f32 {
    text_width(s, false) * SMALL / FONT_SIZE
}

/// A value with few enough digits to go beside a chart.
fn short(n: f64, format: Format) -> String {
    let compact = |n: f64| match n {
        n if n >= 1e15 => general(n, 3),
        n if n >= 1e12 => format!("{}T", general(n / 1e12, 3)),
        n if n >= 1e9 => format!("{}B", general(n / 1e9, 3)),
        n if n >= 1e6 => format!("{}M", general(n / 1e6, 3)),
        n if n >= 1e4 => format!("{}K", general(n / 1e3, 3)),
        n if n.fract() == 0.0 => grouped(n, 0),
        n => general(n, 4),
    };
    let sign = if n < 0.0 { "-" } else { "" };
    match format {
        Format::Percent => format!("{}%", general(n * 100.0, 4)),
        Format::Currency(money) => format!("{sign}{}{}", money.symbol(), compact(n.abs())),
        _ => format!("{sign}{}", compact(n.abs())),
    }
}

/// The values lines go across at, a round number apart, from below the lowest value to above the
/// highest. `None` when they are too far apart to draw.
fn ticks(series: &[Series], is_line: bool) -> Option<Vec<f64>> {
    let all = || {
        series
            .iter()
            .flat_map(|s| s.values.iter().flatten().copied())
    };
    let (mut lo, mut hi) = all().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), n| {
        (lo.min(n), hi.max(n))
    });
    // How long a bar is only means something from 0. A line may show a change far from it.
    if !is_line || lo == hi || (lo > 0.0 && lo < hi / 2.0) || (hi < 0.0 && hi > lo / 2.0) {
        (lo, hi) = (lo.min(0.0), hi.max(0.0));
    }
    if lo == hi {
        hi = 1.0;
    }
    let rough = (hi - lo) / 4.0;
    if !rough.is_normal() {
        return None;
    }
    let unit = 10f64.powi(rough.log10().floor() as i32);
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .map(|n| n * unit)
        .into_iter()
        .find(|step| *step >= rough)?;
    let (from, to) = ((lo / step).floor(), (hi / step).ceil());
    let count = to - from;
    let is_drawn = (1.0..=8.0).contains(&count) && (to * step).is_finite();
    is_drawn.then(|| {
        (0..=count as u32)
            .map(|i| (from + f64::from(i)) * step)
            .collect()
    })
}

/// How a value is told in full.
fn full(n: f64, format: Format) -> String {
    value::display(&Value::Num(n), format, None)
}

pub fn plot(chart: &Chart, data: &Data, t: &Theme, [w, h]: [f32; 2]) -> Plot {
    let mut p = Plot::default();
    let title = match &data.series[..] {
        _ if !chart.title.is_empty() => chart.title.clone(),
        [one] => one.name.clone(),
        _ => String::new(),
    };
    let has_title = !title.is_empty();
    p.marks.push(Mark::Text(Label {
        x: PAD,
        y: 0.0,
        // Not under the button.
        w: w - 2.0 * PAD - BUTTON,
        h: HEAD,
        text: title,
        size: FONT_SIZE,
        bold: true,
        align: HAlign::Left,
        ink: t.text,
    }));
    let mut area = Area {
        left: PAD,
        // The names of the series go where there is no title.
        top: if has_title { HEAD } else { (HEAD - LINE) / 2.0 },
        right: w - PAD,
        bottom: h - PAD,
    };
    if let Some(note) = note(chart.kind, data) {
        let y = area.bottom - 12.0;
        p.text(&note, area.left, y, w - 2.0 * PAD, HAlign::Left, t);
        area.bottom -= LINE;
    }
    let drawn = match chart.kind {
        Kind::Pie => p.pie(&data.labels, data.series.first(), t, area),
        kind => p.lines_or_bars(kind, data, t, area),
    };
    if drawn.is_none() {
        let y = (area.top + area.bottom) / 2.0 - LINE;
        p.text(
            "No numbers to draw.",
            PAD,
            y,
            w - 2.0 * PAD,
            HAlign::Center,
            t,
        );
    }
    p
}

/// What a chart leaves out, so that nobody takes it for everything.
fn note(kind: Kind, data: &Data) -> Option<String> {
    if data.is_cut {
        return Some("Not all of the cells fit.".into());
    }
    if kind != Kind::Pie {
        return None;
    }
    let first = data.series.first()?;
    let is_below = first.values.iter().flatten().any(|n| *n < 0.0);
    match (data.series.len() > 1, is_below) {
        (true, false) => Some(format!("Only {} is drawn.", first.name)),
        (true, true) => Some(format!("Only what is above 0 in {} is drawn.", first.name)),
        (false, true) => Some("Only what is above 0 is drawn.".into()),
        (false, false) => None,
    }
}

impl Plot {
    /// A label whose line starts at `y`.
    fn text(&mut self, s: &str, x: f32, y: f32, w: f32, align: HAlign, t: &Theme) {
        self.marks.push(Mark::Text(Label {
            x,
            y,
            w,
            h: LINE,
            text: s.into(),
            size: SMALL,
            bold: false,
            align,
            ink: t.muted,
        }));
    }

    fn swatch(&mut self, x: f32, y: f32, color: Color) {
        let (r, b) = (x + SWATCH, y + SWATCH);
        let corners = vec![[x, y], [r, y], [r, b], [x, b]];
        self.marks.push(Mark::Area(corners, color));
    }

    /// Names each series beside its colour, and gives back the room that is left.
    fn legend(&mut self, series: &[Series], t: &Theme, mut area: Area) -> Area {
        if series.len() < 2 {
            return area;
        }
        let room = area.right - area.left - BUTTON;
        let (aside, apart) = (SWATCH + 5.0, 12.0);
        let mut widths: Vec<f32> = (series.iter())
            .map(|s| wide(&s.name).min(110.0).min(room - aside) + 2.0)
            .collect();
        // What the axis and the least worth drawing take. Names are cut shorter to leave it.
        let needs = 6.0 + LINE * 1.5 + 2.0 + 24.0;
        let fits = ((area.bottom - area.top - needs) / LINE).floor().max(1.0);
        let mut lines = 1.0;
        let mut taken = 0.0;
        for w in &widths {
            if taken > 0.0 && taken + aside + w > room {
                (lines, taken) = (lines + 1.0, 0.0);
            }
            taken += aside + w + apart;
        }
        if lines > fits {
            let on_line = (series.len() as f32 / fits).ceil();
            let each = (room - apart * (on_line - 1.0)) / on_line - aside;
            widths.fill(each.floor().max(0.0));
        }
        let (mut x, mut y) = (area.left, area.top);
        for (i, (s, w)) in series.iter().zip(widths).enumerate() {
            if x > area.left && x + aside + w > area.left + room {
                (x, y) = (area.left, y + LINE);
            }
            self.swatch(x, y + (LINE - SWATCH) / 2.0, t.series(i));
            self.text(&s.name, x + aside, y, w, HAlign::Left, t);
            x += aside + w + apart;
        }
        area.top = y + LINE + 6.0;
        area
    }

    fn lines_or_bars(&mut self, kind: Kind, data: &Data, t: &Theme, area: Area) -> Option<()> {
        let count = data.labels.len();
        if data.series.is_empty() || count == 0 {
            return None;
        }
        let ticks = ticks(&data.series, kind == Kind::Line)?;
        let mut area = self.legend(&data.series, t, area);
        let is_flat = kind == Kind::Bar;
        let format = data.series[0].format;
        let marks: Vec<String> = ticks.iter().map(|n| short(*n, format)).collect();
        let widest = |all: &[String]| all.iter().map(|s| wide(s)).fold(0.0, f32::max) + 2.0;
        let beside = if is_flat {
            widest(&data.labels).min((area.right - area.left) * 0.35)
        } else {
            widest(&marks)
        };
        area.left += beside + 6.0;
        area.bottom -= LINE + 2.0;
        // Half a line, so that the label beside the topmost one isn't cut off.
        area.top += if is_flat { 0.0 } else { LINE / 2.0 };
        // Values are written at the ends of a few bars, and need room there.
        let says_values = kind != Kind::Line && data.series.len() == 1 && count <= 12;
        let room = if !says_values {
            0.0
        } else if is_flat {
            32.0
        } else {
            LINE / 2.0
        };
        let (lo, hi) = (ticks[0], *ticks.last()?);
        let ends = if is_flat {
            (area.left, area.right - room)
        } else {
            (area.bottom, area.top + room)
        };
        let at = |n: f64| ends.0 + (ends.1 - ends.0) * ((n - lo) / (hi - lo)) as f32;

        // As many ticks as there is room for.
        let apart = (at(ticks[1]) - at(ticks[0])).abs();
        let needs = if is_flat { widest(&marks) + 8.0 } else { LINE };
        let every = (needs / apart).ceil().max(1.0) as usize;
        for (i, (n, mark)) in ticks.iter().zip(&marks).enumerate() {
            let v = at(*n);
            let line = if is_flat {
                vec![[v, area.top], [v, area.bottom]]
            } else {
                vec![[area.left, v], [area.right, v]]
            };
            let color = if *n == 0.0 { t.faint } else { t.edge };
            self.marks.push(Mark::Line(line, 1.0, color));
            if i % every != 0 {
                continue;
            }
            if is_flat {
                let w = wide(mark) + 4.0;
                // Not past the chart's edge.
                let x = (v - w / 2.0).min(area.right + PAD - w);
                self.text(mark, x, area.bottom + 2.0, w, HAlign::Center, t);
            } else {
                let x = area.left - 6.0 - beside;
                self.text(mark, x, v - LINE / 2.0, beside, HAlign::Right, t);
            }
        }

        let (start, end) = if is_flat {
            (area.top, area.bottom)
        } else {
            (area.left, area.right)
        };
        let band = (end - start) / count as f32;
        // Labels are left out evenly where they would run into each other.
        let every = if is_flat {
            (LINE / band).ceil()
        } else {
            ((widest(&data.labels).min(72.0) + 6.0) / band).ceil()
        };
        let every = every.max(1.0) as usize;
        for (i, label) in data.labels.iter().enumerate() {
            let middle = start + band * (i as f32 + 0.5);
            let told: Vec<String> = (data.series.iter())
                .filter_map(|s| Some(format!("{}: {}", s.name, full(s.values[i]?, s.format))))
                .collect();
            let says = format!("{label}\n{}", told.join("\n"));
            let from = start + band * i as f32;
            let spot = if is_flat {
                [area.left, from, area.right - area.left, band]
            } else {
                [from, area.top, band, area.bottom - area.top]
            };
            self.spots.push(Spot { at: spot, says });
            if i % every != 0 {
                continue;
            }
            if is_flat {
                let x = area.left - 6.0 - beside;
                self.text(label, x, middle - LINE / 2.0, beside, HAlign::Right, t);
            } else {
                let w = (band * every as f32 - 4.0).min(wide(label) + 4.0);
                // Not past the chart's edge.
                let x = (middle - w / 2.0).min(area.right + PAD - w).max(0.0);
                self.text(label, x, area.bottom + 2.0, w, HAlign::Center, t);
            }
        }

        if kind == Kind::Line {
            for (k, s) in data.series.iter().enumerate() {
                let point = |i: usize, n: f64| [start + band * (i as f32 + 0.5), at(n)];
                self.line(s, point, t.series(k), t);
            }
            return Some(());
        }
        let lines = data.series.len() as f32;
        let gap = if band * 0.8 / lines >= 4.0 { GAP } else { 0.0 };
        let thick = ((band * 0.8 - gap * (lines - 1.0)) / lines).min(THICK);
        let group = thick * lines + gap * (lines - 1.0);
        for i in 0..count {
            let from = start + band * (i as f32 + 0.5) - group / 2.0;
            for (k, s) in data.series.iter().enumerate() {
                let Some(n) = s.values[i] else { continue };
                let side = from + (thick + gap) * k as f32;
                let points = bar(side, thick, at(0.0), at(n)).into_iter();
                let points = points.map(|[u, v]| if is_flat { [v, u] } else { [u, v] });
                self.marks.push(Mark::Area(points.collect(), t.series(k)));
                let text = short(n, s.format);
                let w = wide(&text) + 2.0;
                if !says_values || (!is_flat && w > band) {
                    continue;
                }
                let middle = side + thick / 2.0;
                match (is_flat, n < 0.0) {
                    (true, false) => {
                        let y = middle - LINE / 2.0;
                        self.text(&text, at(n) + 4.0, y, w, HAlign::Left, t);
                    }
                    (false, false) => {
                        let y = at(n) - LINE;
                        self.text(&text, middle - w / 2.0, y, w, HAlign::Center, t);
                    }
                    // It would be over the labels below, or beside the bar's start.
                    (_, true) => {}
                }
            }
        }
        Some(())
    }

    /// A line through the values there are, broken where one is missing.
    fn line(&mut self, s: &Series, at: impl Fn(usize, f64) -> [f32; 2], ink: Color, t: &Theme) {
        let mut runs: Vec<Vec<[f32; 2]>> = vec![Vec::new()];
        for (i, n) in s.values.iter().enumerate() {
            match (n, runs.last_mut()) {
                (Some(n), Some(run)) => run.push(at(i, *n)),
                _ => runs.push(Vec::new()),
            }
        }
        let is_few = s.values.len() <= 12;
        for run in runs {
            // One alone has no line to be seen by.
            let dots = if is_few || run.len() == 1 {
                run.clone()
            } else {
                Vec::new()
            };
            if run.len() > 1 {
                self.marks.push(Mark::Line(run, 2.0, ink));
            }
            for dot in dots {
                self.marks.push(Mark::Area(round(dot, 5.0), t.bg));
                self.marks.push(Mark::Area(round(dot, 3.5), ink));
            }
        }
    }

    fn pie(
        &mut self,
        labels: &[String],
        series: Option<&Series>,
        t: &Theme,
        area: Area,
    ) -> Option<()> {
        let series = series?;
        // Only what is above 0 can be a part of a whole.
        let mut parts: Vec<(String, f64)> = (labels.iter().zip(&series.values))
            .filter_map(|(label, n)| Some((label.clone(), n.filter(|n| *n > 0.0)?)))
            .collect();
        let total: f64 = parts.iter().map(|(_, n)| n).sum();
        if parts.is_empty() || !total.is_finite() {
            return None;
        }
        let is_folded = parts.len() > PARTS;
        if is_folded {
            let mut largest: Vec<usize> = (0..parts.len()).collect();
            largest.sort_by(|a, b| parts[*b].1.total_cmp(&parts[*a].1));
            largest.truncate(PARTS - 1);
            // They keep their order.
            largest.sort_unstable();
            let kept: Vec<_> = largest.iter().map(|i| parts[*i].clone()).collect();
            let rest = total - kept.iter().map(|(_, n)| n).sum::<f64>();
            parts = kept;
            parts.push(("Other".into(), rest));
        }
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        let r = h.min(w * 0.5) / 2.0;
        let middle = [area.left + r, area.top + h / 2.0];
        let on = |turn: f64, r: f32| {
            let a = turn * std::f64::consts::TAU;
            [
                middle[0] + r * a.sin() as f32,
                middle[1] - r * a.cos() as f32,
            ]
        };
        let left = area.left + 2.0 * r + 20.0;
        let step = (LINE * 1.25).min(h / parts.len() as f32);
        let mut y = middle[1] - step * parts.len() as f32 / 2.0;
        let mut from = 0.0;
        let mut cuts = Vec::new();
        let is_whole = parts.len() == 1;
        for (i, (label, n)) in parts.iter().enumerate() {
            let share = n / total;
            let color = if is_folded && i + 1 == PARTS {
                t.faint
            } else {
                t.series(i)
            };
            if is_whole {
                self.marks.push(Mark::Area(round(middle, r), color));
            } else {
                // In steps small enough to look round.
                let steps = (share * 90.0).ceil().max(1.0);
                let edge = (0..=steps as u32).map(|k| on(from + share * f64::from(k) / steps, r));
                let mut points = vec![middle];
                points.extend(edge);
                self.marks.push(Mark::Area(points, color));
                cuts.push(from);
            }
            from += share;
            let percent = general((share * 1000.0).round() / 10.0, 3);
            self.swatch(left, y + (LINE - SWATCH) / 2.0, color);
            let x = left + SWATCH + 5.0;
            let text = format!("{label}, {percent}%");
            // As much of the name as fits, and always the share.
            let room = area.right - x;
            let aside = wide(&format!(" {percent}%")) + 4.0;
            if wide(&text) <= room {
                self.text(&text, x, y, room, HAlign::Left, t);
            } else {
                self.text(label, x, y, (room - aside).max(0.0), HAlign::Left, t);
                self.text(&format!("{percent}%"), x, y, room, HAlign::Right, t);
            }
            self.spots.push(Spot {
                at: [left, y, area.right - left, LINE],
                says: format!("{label}: {} ({percent}%)", full(*n, series.format)),
            });
            y += step;
        }
        for cut in cuts {
            self.marks
                .push(Mark::Line(vec![middle, on(cut, r + 1.0)], GAP, t.bg));
        }
        Some(())
    }
}

/// A bar `thick` wide from `base` to `tip`, with round corners at the tip.
fn bar(side: f32, thick: f32, base: f32, tip: f32) -> Vec<[f32; 2]> {
    let long = tip - base;
    let r = (4.0f32).min(thick / 2.0).min(long.abs());
    let back = r * long.signum();
    let corner = |x: f32, turn: std::ops::RangeInclusive<u32>, by: f32| {
        turn.map(move |k| {
            let a = (k as f32 * 22.5).to_radians();
            [x + by * r * a.cos(), tip - back + back * a.sin()]
        })
    };
    let mut points = vec![[side, base]];
    points.extend(corner(side + r, 0..=4, -1.0));
    let right: Vec<_> = corner(side + thick - r, 0..=4, 1.0).collect();
    points.extend(right.into_iter().rev());
    points.push([side + thick, base]);
    // The corners of a thin bar meet, and a point drawn twice leaves a step in its edge.
    points.dedup_by(|a, b| (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01);
    points
}

fn round([x, y]: [f32; 2], r: f32) -> Vec<[f32; 2]> {
    let steps = (r * 2.0).clamp(16.0, 120.0) as u32;
    (0..steps)
        .map(|k| {
            let a = std::f32::consts::TAU * k as f32 / steps as f32;
            [x + r * a.cos(), y + r * a.sin()]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Pos, Rect};
    use crate::theme::theme;

    fn chart(kind: Kind) -> Chart {
        Chart {
            kind,
            range: Rect::new(Pos::new(0, 0), Pos::new(1, 1)),
            by_row: false,
            title: String::new(),
            col: 0,
            row: 0,
            width: 200,
            height: 140,
        }
    }

    fn data(all: &[&[Option<f64>]]) -> Data {
        Data {
            labels: vec!["A label that is far too long for its place".into(); all[0].len()],
            series: (all.iter())
                .map(|values| Series {
                    name: "A name that is far too long for its place".into(),
                    values: values.to_vec(),
                    format: Format::Number,
                })
                .collect(),
            is_cut: true,
        }
    }

    #[test]
    fn nothing_is_drawn_outside_the_chart_whatever_the_numbers() {
        let many: Vec<_> = (0..400).map(|n| Some(f64::from(n) - 200.0)).collect();
        let cases = [
            data(&[&[Some(0.0)]]),
            data(&[&[Some(-5.0), None, Some(5.0)]]),
            data(&[&[Some(1e-300)], &[Some(-1e-300)]]),
            data(&[&[Some(f64::MAX), Some(f64::MIN)]]),
            data(&[&[Some(f64::MIN_POSITIVE), Some(1e300)]]),
            data(&[&[Some(1e15), Some(1e15 + 1.0)]]),
            data(&[&many[..]; 6]),
        ];
        let titled = |kind| Chart {
            title: "Title".into(),
            ..chart(kind)
        };
        for kind in [Kind::Column, Kind::Bar, Kind::Line, Kind::Pie] {
            for data in &cases {
                let drawn = plot(&titled(kind), data, &theme(false), [200.0, 140.0]);
                let is_in =
                    |[x, y]: &[f32; 2]| (-1.0..=201.0).contains(x) && (-1.0..=141.0).contains(y);
                for mark in &drawn.marks {
                    let points = match mark {
                        Mark::Area(points, _) | Mark::Line(points, ..) => points.clone(),
                        Mark::Text(l) => vec![[l.x, l.y], [l.x + l.w, l.y + l.h]],
                    };
                    assert!(points.iter().all(is_in), "{kind:?} {data:?} {points:?}");
                }
            }
        }
    }

    #[test]
    fn a_pie_shows_its_largest_parts_wherever_they_are() {
        let mut data = data(&[&[1.0, 1.0, 1.0, 1.0, 1.0, 10.0, 0.5].map(Some)]);
        data.labels = ["a", "b", "c", "d", "e", "f", "g"].map(String::from).into();
        let drawn = plot(&chart(Kind::Pie), &data, &theme(false), [400.0, 240.0]);
        let says: Vec<&str> = (drawn.spots.iter())
            .filter_map(|s| s.says.get(..1))
            .collect();
        assert_eq!(says, ["a", "b", "c", "d", "f", "O"]);
    }
}
