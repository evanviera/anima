//! Paints rows of pixels. Everything that puts colour on a drawing ends up
//! here, so it is written for computers that do many things at once: simple
//! steps for a whole row, one after the other, and nothing that has to be
//! decided or called for a single pixel.

use crate::brush::{StrokeMode, StrokeParams};
use crate::color::Rgb;
use crate::geom::IRect;
use crate::image::{tile_rect, Image, Px, Tile, TILE, TILE_LEN, TILE_US};
use crate::mask::Mask;
use std::sync::Arc;

/// Longest row that gets painted in one go.
pub const LONG: usize = TILE_US;
const FLAT: usize = LONG * 4;
const K: f32 = 1.0 / 255.0;

/// The same for all four parts of a colour. In contrast to `map` of arrays it
/// never becomes a call.
#[inline(always)]
pub fn four<T: Copy, U>(v: [T; 4], f: impl Fn(T) -> U) -> [U; 4] {
    [f(v[0]), f(v[1]), f(v[2]), f(v[3])]
}

/// Every value four times.
#[inline(always)]
fn spread(v: &[f32], out: &mut [f32]) {
    out.as_chunks_mut::<4>().0.iter_mut().zip(v).for_each(|(o, v)| *o = [*v; 4]);
}

/// Bytes to 0..=1.
#[inline(always)]
pub fn to_floats(px: &[Px], out: &mut [f32]) {
    px.as_flattened().iter().zip(out).for_each(|(p, o)| *o = *p as f32 * K);
}

/// 0..=1 to a byte. `up` is added before the rest is cut off: a half to go to
/// the nearest step.
#[inline(always)]
fn to_byte(v: f32, up: f32) -> u8 {
    (v * 255.0 + up).clamp(0.0, 255.0) as i32 as u8
}

/// The same for a whole row.
#[inline(always)]
fn to_bytes(v: &[f32], up: &[f32], out: &mut [Px]) {
    let out = out.as_flattened_mut();
    let n = out.len().min(v.len()).min(up.len());
    let (v, up, out) = (&v[..n], &up[..n], &mut out[..n]);
    for i in 0..n {
        out[i] = to_byte(v[i], up[i]);
    }
}

/// 0..=1 to bytes, to the nearest step.
#[inline(always)]
pub fn nearest(v: &[[f32; 4]], out: &mut [Px]) {
    out.as_flattened_mut().iter_mut().zip(v.as_flattened()).for_each(|(o, v)| *o = to_byte(*v, 0.5));
}

/// What the simple modes do to one part of a colour. `alpha` is what there is
/// of it on the drawing.
#[inline(always)]
fn simple<const MODE: usize>(old: f32, new: f32, a: f32, alpha: f32) -> f32 {
    match StrokeMode::ALL[MODE] {
        StrokeMode::Behind => old + new * (a * (1.0 - alpha)),
        StrokeMode::Erase => old * (1.0 - a),
        StrokeMode::Recolor => old + (new * alpha - old) * a,
        _ => new * a + old * (1.0 - a),
    }
}

/// Paints with one colour, each pixel with a coverage of its own. The same as
/// [`StrokeMode::apply`] on each of them.
pub fn run(mode: StrokeMode, px: &mut [Px], rgb: Rgb, cover: &[f32]) {
    fn go<const MODE: usize>(px: &mut [Px], rgb: Rgb, cover: &[f32]) {
        let (mut d, mut a, mut alpha) = ([0.0; FLAT], [0.0; FLAT], [0.0; LONG]);
        let n = px.len();
        to_floats(px, &mut d[..n * 4]);
        spread(cover, &mut a[..n * 4]);
        let new = [rgb[0], rgb[1], rgb[2], 1.0];
        let needs_alpha = matches!(StrokeMode::ALL[MODE], StrokeMode::Behind | StrokeMode::Recolor);
        if needs_alpha {
            px.iter().zip(&mut alpha).for_each(|(p, a)| *a = p[3] as f32 * K);
        }
        let of = d[..n * 4].as_chunks_mut::<4>().0.iter_mut().zip(a[..n * 4].as_chunks::<4>().0).zip(&alpha);
        for ((d, a), alpha) in of {
            for c in 0..4 {
                d[c] = simple::<MODE>(d[c], new[c], a[c], *alpha);
            }
        }
        nearest(d[..n * 4].as_chunks().0, px);
    }
    debug_assert_eq!(px.len(), cover.len());
    if cover.iter().fold(0.0, |m: f32, a| m.max(*a)) <= 0.0 {
        return;
    }
    let mut parts = px.chunks_mut(LONG).zip(cover.chunks(LONG));
    match mode {
        StrokeMode::Color => parts.for_each(|(p, c)| go::<{ StrokeMode::Color as usize }>(p, rgb, c)),
        StrokeMode::Behind => parts.for_each(|(p, c)| go::<{ StrokeMode::Behind as usize }>(p, rgb, c)),
        StrokeMode::Erase => parts.for_each(|(p, c)| go::<{ StrokeMode::Erase as usize }>(p, rgb, c)),
        StrokeMode::Recolor => parts.for_each(|(p, c)| go::<{ StrokeMode::Recolor as usize }>(p, rgb, c)),
        StrokeMode::Shade | StrokeMode::Light => {
            for (d, a) in px.iter_mut().zip(cover).filter(|p| *p.1 > 0.0) {
                *d = mode.apply(*d, rgb, *a);
            }
        }
        // See `direct` and `between`.
        StrokeMode::Smudge | StrokeMode::Blend => _ = parts.next(),
    }
}

/// Paints each pixel with a colour and a coverage of its own. `up` is added
/// before the rest is cut off when they become bytes.
pub fn shades(mode: StrokeMode, px: &mut [Px], new: &[[f32; 4]], up: &[f32]) {
    fn go<const MODE: usize>(px: &mut [Px], new: &[[f32; 4]], up: &[f32]) {
        let (mut d, mut ups) = ([0.0; FLAT], [0.0; FLAT]);
        let n = px.len();
        to_floats(px, &mut d[..n * 4]);
        for ((d, s), (up, u)) in
            d[..n * 4].as_chunks_mut::<4>().0.iter_mut().zip(new).zip(ups.as_chunks_mut::<4>().0.iter_mut().zip(up))
        {
            let (a, alpha) = (s[3], d[3]);
            let s = [s[0], s[1], s[2], 1.0];
            for c in 0..4 {
                d[c] = simple::<MODE>(d[c], s[c], a, alpha);
            }
            // Where nothing is painted nothing changes.
            *up = [if a > 0.0 { *u } else { 0.5 }; 4];
        }
        to_bytes(&d[..n * 4], &ups, px);
    }
    debug_assert!(px.len() <= LONG && px.len() == new.len() && px.len() == up.len());
    match mode {
        StrokeMode::Color => go::<{ StrokeMode::Color as usize }>(px, new, up),
        StrokeMode::Behind => go::<{ StrokeMode::Behind as usize }>(px, new, up),
        StrokeMode::Erase => go::<{ StrokeMode::Erase as usize }>(px, new, up),
        StrokeMode::Recolor => go::<{ StrokeMode::Recolor as usize }>(px, new, up),
        StrokeMode::Shade | StrokeMode::Light => {
            for ((d, s), up) in px.iter_mut().zip(new).zip(up).filter(|p| p.0 .1[3] > 0.0) {
                let v = mode.apply_f(four(*d, |v| v as f32 * K), [s[0], s[1], s[2]], s[3]);
                *d = four(v, |v| (v * 255.0 + up).clamp(0.0, 255.0) as i32 as u8);
            }
        }
        StrokeMode::Smudge | StrokeMode::Blend => {}
    }
}

/// Takes each pixel as far as it is covered towards another one, which has its
/// alpha multiplied in: also less of it can become left. With `lock` only the
/// colours change. `up` is as in [`shades`].
pub fn towards(px: &mut [Px], new: &[[f32; 4]], cover: &[f32], lock: bool, up: &[f32]) {
    fn go<const LOCK: bool>(px: &mut [Px], new: &[[f32; 4]], cover: &[f32], up: &[f32]) {
        let (mut d, mut ups) = ([0.0; FLAT], [0.0; FLAT]);
        let n = px.len();
        to_floats(px, &mut d[..n * 4]);
        let rows = d[..n * 4].as_chunks_mut::<4>().0.iter_mut().zip(ups.as_chunks_mut::<4>().0);
        for (((d, ups), s), (a, u)) in rows.zip(new).zip(cover.iter().zip(up)) {
            // Colour that is half there changes half as much.
            let (there, part) = if LOCK { (d[3], s[3]) } else { (1.0, 1.0) };
            for c in 0..4 {
                d[c] += (s[c] * there - d[c] * part) * a;
            }
            *ups = [if *a > 0.0 { *u } else { 0.5 }; 4];
        }
        to_bytes(&d[..n * 4], &ups, px);
    }
    debug_assert!(px.len() <= LONG && px.len() == new.len() && px.len() == up.len() && px.len() == cover.len());
    match lock {
        true => go::<true>(px, new, cover, up),
        false => go::<false>(px, new, cover, up),
    }
}

/// The same if nothing is left of what was there.
pub fn fresh(px: &mut [Px], new: &[[f32; 4]], up: &[f32]) {
    debug_assert!(px.len() <= LONG && px.len() == new.len() && px.len() == up.len());
    let mut ups = [0.0; FLAT];
    spread(up, &mut ups[..px.len() * 4]);
    to_bytes(new.as_flattened(), &ups, px);
}

/// How much of each pixel of a tile is painted: what is in the mask, within the
/// limits of `p`. None if that is nothing, and `true` if it is all of them.
pub(crate) fn covered(mask: &Mask, tr: IRect, p: &StrokeParams) -> Option<(Vec<f32>, bool)> {
    let r = tr.intersect(&mask.rect).intersect(&p.clip);
    if r.is_empty() {
        return None;
    }
    let n = r.width() as usize;
    let mut cover = vec![0.0; TILE_LEN];
    let (mut any, mut all) = (false, r == tr);
    for y in r.y0..r.y1 {
        let at = ((y - tr.y0) * TILE + r.x0 - tr.x0) as usize;
        let cover = &mut cover[at..at + n];
        if let Some((x, row)) = mask.row(r.x0, y, n) {
            cover[x..].iter_mut().zip(row).for_each(|(c, m)| *c = *m as f32 / 255.0);
        }
        if let Some(s) = &p.selection {
            let (x, row) = s.row(r.x0, y, n).unwrap_or((n, &[]));
            cover[..x].fill(0.0);
            cover[x + row.len()..].fill(0.0);
            cover[x..].iter_mut().zip(row).for_each(|(c, s)| *c *= *s as f32 / 255.0);
        }
        if p.hard {
            cover.iter_mut().for_each(|c| *c = if *c >= 0.5 { 1.0 } else { 0.0 });
        }
        any |= cover.iter().fold(false, |o, c| o | (*c > 0.0));
        all &= cover.iter().fold(true, |o, c| o & (*c == 1.0));
    }
    any.then_some((cover, all))
}

/// Paints one colour through a mask.
pub fn through(image: &Image, mask: &Mask, p: &StrokeParams) -> Image {
    let mut out = image.clone();
    let mode = p.mode.of_one_color();
    let area = mask.rect.intersect(&p.clip);
    out.replace_tiles(area, |key, old| {
        if old.is_none() && matches!(mode, StrokeMode::Erase | StrokeMode::Recolor) {
            return None;
        }
        let tr = tile_rect(key);
        let (cover, all) = covered(mask, tr, p)?;
        if all && mode == StrokeMode::Color {
            return Some(Arc::new(Tile::solid(mode.apply([0; 4], p.color, 1.0))));
        }
        let mut px = old.map_or_else(|| vec![[0; 4]; TILE_LEN], |t| t.px().to_vec());
        let r = tr.intersect(&area);
        for y in r.y0..r.y1 {
            let at = ((y - tr.y0) * TILE + r.x0 - tr.x0) as usize;
            let row = at..at + r.width() as usize;
            run(mode, &mut px[row.clone()], p.color, &cover[row]);
        }
        Some(Arc::new(Tile::new(px)))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::Rng;

    #[test]
    fn a_mask_is_painted_like_single_pixels() {
        use crate::geom::IRect;
        let mut rng = Rng::new(5);
        let area = IRect::new(-30, -20, 420, 300);
        let px: Vec<Px> = (0..area.area() as i32)
            .map(|i| match (i % area.width() / 60 + i / area.width() / 50) % 3 {
                0 => [0; 4],
                1 => [20, 40, 60, 90],
                _ => [(rng.unit() * 200.0) as u8, 0, 90, 200],
            })
            .collect();
        let base = Image::from_pixels(area, &px);
        let mask = Mask::polygon(area, &[(-20.0, -10.0), (410.0, 5.0), (400.0, 290.0), (150.0, 200.0), (0.0, 280.0)]);
        let sel = Arc::new(Mask::polygon(area, &[(10.0, 0.0), (300.0, 100.0), (20.0, 250.0)]));
        for mode in StrokeMode::ALL {
            for (hard, selection) in
                [(false, None), (true, None), (false, Some(sel.clone())), (true, Some(sel.clone()))]
            {
                let clip = IRect::new(0, -20, 420, 290);
                let p = StrokeParams { mode, hard, selection, ..StrokeParams::new([0.8, 0.3, 0.1], clip) };
                let new = through(&base, &mask, &p);
                let mode = mode.of_one_color();
                for (x, y) in (area.y0..area.y1).flat_map(|y| (area.x0..area.x1).map(move |x| (x, y))) {
                    let mut a = if clip.contains(x, y) { mask.get(x, y) as f32 / 255.0 } else { 0.0 };
                    if let Some(s) = &p.selection {
                        a *= s.get(x, y) as f32 / 255.0;
                    }
                    if hard {
                        a = if a >= 0.5 { 1.0 } else { 0.0 };
                    }
                    let old = base.get(x, y);
                    let one = if a > 0.0 { mode.apply(old, p.color, a) } else { old };
                    assert_eq!(new.get(x, y), one, "{mode:?} at {x} {y}");
                }
            }
        }
    }

    #[test]
    fn rows_are_painted_like_single_pixels() {
        let mut rng = Rng::new(3);
        for n in [1, 3, 4, 17, 100, 128, 300] {
            let mut unit = || rng.unit();
            let px: Vec<Px> = (0..n)
                .map(|_| {
                    let a = (unit() * 400.0).min(255.0);
                    [unit() * a, unit() * a, unit() * a, a].map(|c| c as u8)
                })
                .collect();
            let cover: Vec<f32> = (0..n).map(|_| (unit() * 1.6 - 0.3).clamp(0.0, 1.0)).collect();
            let rgb = [unit(), unit(), unit()];
            for mode in StrokeMode::ALL {
                let mut new = px.clone();
                run(mode, &mut new, rgb, &cover);
                for (i, p) in new.iter().enumerate() {
                    let one = if cover[i] > 0.0 { mode.apply(px[i], rgb, cover[i]) } else { px[i] };
                    assert_eq!(*p, one, "{mode:?} on {:?}, {} of {rgb:?}", px[i], cover[i]);
                }
                if n <= LONG {
                    let own: Vec<[f32; 4]> = cover.iter().map(|a| [rgb[0], rgb[1], rgb[2], *a]).collect();
                    let mut same = px.clone();
                    shades(mode, &mut same, &own, &vec![0.5; n]);
                    assert_eq!(same, new, "{mode:?}");
                }
            }
        }
    }
}
