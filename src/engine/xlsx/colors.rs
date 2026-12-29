//! Excel's colours are any there are, and a table's are a palette.

use super::super::Tint;

/// What a table's colours look like, as sRGB.
pub struct Colors<'a> {
    pub fill: &'a dyn Fn(Tint) -> u32,
    /// Text of a colour, if it has one, on a fill, if there is one.
    pub text: &'a dyn Fn(Option<Tint>, Option<Tint>) -> u32,
}

/// Less difference than this between a colour's strongest and weakest part looks gray.
const GRAY: i32 = 20;

fn parts(rgb: u32) -> [i32; 3] {
    [16, 8, 0].map(|shift| (rgb >> shift & 0xFF) as i32)
}

fn strength(rgb: u32) -> i32 {
    let [r, g, b] = parts(rgb);
    r.max(g).max(b) - r.min(g).min(b)
}

/// Its place around the colour wheel, from 0 to 6.
fn hue(rgb: u32) -> f32 {
    let [r, g, b] = parts(rgb);
    let by = strength(rgb).max(1) as f32;
    let most = r.max(g).max(b);
    if most == r {
        ((g - b) as f32 / by).rem_euclid(6.0)
    } else if most == g {
        (b - r) as f32 / by + 2.0
    } else {
        (r - g) as f32 / by + 4.0
    }
}

fn apart(a: u32, b: u32) -> i32 {
    let (a, b) = (parts(a), parts(b));
    (0..3).map(|i| (a[i] - b[i]).pow(2)).sum()
}

/// The place in [`Tint::ALL`] of the colour nearest to `rgb`, where `look` shows each.
fn nearest(rgb: u32, look: impl Fn(Tint) -> u32) -> u8 {
    if strength(rgb) < GRAY {
        return 0;
    }
    let far = |t: Tint| {
        let d = (hue(look(t)) - hue(rgb)).abs();
        d.min(6.0 - d)
    };
    (1..Tint::ALL.len())
        .min_by(|a, b| far(Tint::ALL[*a]).total_cmp(&far(Tint::ALL[*b])))
        .expect("there are colours besides gray") as u8
}

impl Colors<'_> {
    /// The fill nearest to a colour, or none for white.
    pub fn as_fill(&self, rgb: u32) -> Option<Tint> {
        let fills = || Tint::fills().flatten();
        if let Some(same) = fills().find(|t| (self.fill)(*t) == rgb) {
            return Some(same);
        }
        if rgb == 0xFF_FFFF {
            return None;
        }
        // The deepest shade shows its colour best.
        let color = nearest(rgb, |t| {
            (self.fill)(t.place().map_or(t, |(c, _)| Tint::shaded(c, 3)))
        });
        (0..super::super::sheet::SHADES.len() as u8)
            .map(|shade| Tint::shaded(color, shade))
            .min_by_key(|t| apart((self.fill)(*t), rgb))
    }

    /// The colour of text nearest to one, or none for black and white, which are what text of no
    /// chosen colour is.
    pub fn as_text(&self, rgb: u32) -> Option<Tint> {
        let look = |t: Tint| (self.text)(Some(t), None);
        if let Some(same) = Tint::ALL.into_iter().find(|t| look(*t) == rgb) {
            return Some(same);
        }
        let light = parts(rgb).into_iter().sum::<i32>() / 3;
        if strength(rgb) < GRAY && !(0x50..0xD0).contains(&light) {
            return None;
        }
        Some(Tint::ALL[usize::from(nearest(rgb, look))])
    }
}
