//! How the pixels of a tile are packed.
//!
//! There are two ways. The *quick* one (LZ4) is for memory: it takes no time,
//! but painted areas hardly get smaller. The *small* one is for files. It
//! writes down how each pixel differs from what one would expect there, and
//! zstd does the rest. That needs less than half of the space for most
//! drawings and takes a millisecond, once for each tile that has changed.
//! Either way every pixel stays exactly as it is.
//!
//! What one expects depends on the drawing, so a few guesses are tried:
//!
//! * nothing, for tiles where the same few pixels repeat
//! * the pixel to the left, for soft shading and textures
//! * what the last pixel of the same opacity looked like. Colours are
//!   premultiplied, so along the edge of a stroke each pixel has another
//!   colour, but one that follows from its opacity.
//! * the same, with opacity compared to the left, for soft brushes

use super::{Px, TILE_LEN, TILE_US};
use std::cell::RefCell;
use std::sync::Arc;
use zstd::bulk::{Compressor, Decompressor};

/// Bytes of an unpacked tile.
pub(super) const RAW: usize = TILE_LEN * 4;

/// The first byte of a packed tile.
const QUICK: u8 = 0;
/// All pixels are the one that follows.
const SOLID: u8 = 1;
const PLAIN: u8 = 2;
const LEFT: u8 = 3;
const EDGE: u8 = 4;
const SOFT: u8 = 5;

/// How hard zstd tries when guesses are compared, and for the best of them.
/// More than that takes several times as long for a few percent.
const TRY: i32 = 1;
const BEST: i32 = 9;

pub(super) fn quick(px: &[Px]) -> Arc<[u8]> {
    old(&lz4_flex::block::compress(px.as_flattened()))
}

/// From a file of before there was a small way, which has LZ4 without a mark.
pub(super) fn old(lz4: &[u8]) -> Arc<[u8]> {
    [&[QUICK], lz4].concat().into()
}

pub(super) fn solid(p: Px) -> Arc<[u8]> {
    [&[SOLID], &p[..]].concat().into()
}

pub(super) fn is_small(packed: &[u8]) -> bool {
    packed.first() != Some(&QUICK)
}

/// What packing works in, used again and again.
struct Room {
    tries: Compressor<'static>,
    best: Compressor<'static>,
    unpack: Decompressor<'static>,
    planes: Vec<u8>,
    check: Vec<Px>,
}

thread_local!(static ROOM: RefCell<Room> = RefCell::new(Room::new().expect("there is memory for it")));

impl Room {
    fn new() -> std::io::Result<Room> {
        // A tile is always of the same size, and the mark says what it is.
        let level = |l| {
            let mut c = Compressor::new(l)?;
            c.include_contentsize(false)?;
            c.include_magicbytes(false)?;
            std::io::Result::Ok(c)
        };
        let mut unpack = Decompressor::new()?;
        unpack.include_magicbytes(false)?;
        let (planes, check) = (vec![0; RAW], vec![[0; 4]; TILE_LEN]);
        Ok(Room { tries: level(TRY)?, best: level(BEST)?, unpack, planes, check })
    }

    fn small(&mut self, px: &[Px]) -> Option<Vec<u8>> {
        let mut found: Option<(usize, u8)> = None;
        for how in [PLAIN, LEFT, EDGE, SOFT] {
            let len = self.tries.compress(planes(how, px, &mut self.planes)).ok()?.len();
            if found.is_none_or(|f| len < f.0) {
                found = Some((len, how));
            }
        }
        let how = found?.1;
        let mut out = vec![how];
        out.extend(self.best.compress(planes(how, px, &mut self.planes)).ok()?);
        // Nobody would notice a mistake until it is too late.
        let mut check = std::mem::take(&mut self.check);
        let same = self.unpack(&out, &mut check).is_some() && check == px;
        self.check = check;
        same.then_some(out)
    }

    fn unpack(&mut self, packed: &[u8], px: &mut [Px]) -> Option<()> {
        let (how, data) = packed.split_first()?;
        let n = match *how {
            QUICK => lz4_flex::block::decompress_into(data, px.as_flattened_mut()).ok()?,
            SOLID => {
                px.fill(data.try_into().ok()?);
                RAW
            }
            PLAIN => self.unpack.decompress_to_buffer(data, px.as_flattened_mut()).ok()?,
            LEFT | EDGE | SOFT => {
                let n = self.unpack.decompress_to_buffer(data, &mut self.planes[..]).ok()?;
                match *how {
                    LEFT => from_left(&self.planes, px),
                    how => from_edge(&self.planes, px, how == SOFT),
                }
                n
            }
            _ => return None,
        };
        (n == RAW).then_some(())
    }
}

/// As small as it gets without taking too long.
pub(super) fn small(px: &[Px]) -> Arc<[u8]> {
    ROOM.with_borrow_mut(|r| r.small(px)).map_or_else(|| quick(px), Into::into)
}

/// Either way back. `px` must have room for a tile. None if it is damaged.
pub(super) fn unpack(packed: &[u8], px: &mut [Px]) -> Option<()> {
    assert_eq!(px.len(), TILE_LEN);
    ROOM.with_borrow_mut(|r| r.unpack(packed, px))
}

/// What zstd gets to see: the pixels, or all that is unexpected about them, first
/// of red, then of green, blue and opacity.
fn planes<'a>(how: u8, px: &'a [Px], room: &'a mut [u8]) -> &'a [u8] {
    match how {
        PLAIN => return px.as_flattened(),
        LEFT => to_left(px, room),
        how => to_edge(px, room, how == SOFT),
    }
    room
}

// ---- Four channels in one number -------------------------------------------

const HIGH: u32 = 0x8080_8080;
const COLOUR: u32 = 0x00ff_ffff;

fn add(a: u32, b: u32) -> u32 {
    ((a & !HIGH) + (b & !HIGH)) ^ ((a ^ b) & HIGH)
}

fn sub(a: u32, b: u32) -> u32 {
    ((a | HIGH) - (b & !HIGH)) ^ ((a ^ !b) & HIGH)
}

fn put(out: &mut [u8], i: usize, v: u32) {
    for (c, v) in v.to_le_bytes().into_iter().enumerate() {
        out[c * TILE_LEN + i] = v;
    }
}

/// The channels of a tile, each on its own.
fn channels(planes: &[u8]) -> [&[u8]; 4] {
    std::array::from_fn(|c| &planes[c * TILE_LEN..(c + 1) * TILE_LEN])
}

// ---- Compared to the left ---------------------------------------------------

/// The first pixel of a row is compared to the one above.
fn to_left(px: &[Px], out: &mut [u8]) {
    let mut above = 0;
    for (y, row) in px.chunks_exact(TILE_US).enumerate() {
        let mut left = above;
        for (x, p) in row.iter().enumerate() {
            let v = u32::from_le_bytes(*p);
            put(out, y * TILE_US + x, sub(v, left));
            left = v;
        }
        above = u32::from_le_bytes(row[0]);
    }
}

fn from_left(planes: &[u8], px: &mut [Px]) {
    let [r, g, b, a] = channels(planes).map(|c| c.as_chunks::<TILE_US>().0);
    let mut above = 0;
    for (y, row) in px.as_chunks_mut::<TILE_US>().0.iter_mut().enumerate() {
        let (r, g, b, a) = (&r[y], &g[y], &b[y], &a[y]);
        for x in 0..TILE_US {
            row[x] = [r[x], g[x], b[x], a[x]];
        }
        let mut left = above;
        for p in row.iter_mut() {
            left = add(u32::from_le_bytes(*p), left);
            *p = left.to_le_bytes();
        }
        above = u32::from_le_bytes(row[0]);
    }
}

// ---- Compared to the last one of the same opacity ---------------------------

/// The last pixel of each opacity, and what one expects of the next.
struct Seen([u32; 256]);

impl Seen {
    /// If there was none of this opacity `a`, it is the more opaque neighbour,
    /// made as thin as this one. `px` is only looked at before `i`.
    fn expect(&self, px: &[Px], i: usize, a: u8) -> u32 {
        let seen = self.0[a as usize];
        if seen != 0 {
            return seen & COLOUR;
        }
        let left = if i > 0 { px[i - 1] } else { [0; 4] };
        let above = if i >= TILE_US { px[i - TILE_US] } else { [0; 4] };
        let n = if left[3] >= above[3] { left } else { above };
        let (a, full) = (a as u32, n[3] as u32);
        if full == 0 {
            return 0;
        }
        let thin = |c: usize| ((n[c] as u32 * a + full / 2) / full).min(255) as u8;
        u32::from_le_bytes([thin(0), thin(1), thin(2), 0])
    }
}

fn to_edge(px: &[Px], out: &mut [u8], soft: bool) {
    let mut seen = Seen([0; 256]);
    for (i, p) in px.iter().enumerate() {
        let v = u32::from_le_bytes(*p);
        put(out, i, sub(v, seen.expect(px, i, p[3])));
        seen.0[p[3] as usize] = v;
        if soft {
            out[3 * TILE_LEN + i] = p[3].wrapping_sub(opacity_before(px, i));
        }
    }
}

fn from_edge(planes: &[u8], px: &mut [Px], soft: bool) {
    let [r, g, b, a] = channels(planes);
    let mut seen = Seen([0; 256]);
    for (i, (((r, g), b), a)) in r.iter().zip(g).zip(b).zip(a).enumerate() {
        let a = if soft { a.wrapping_add(opacity_before(px, i)) } else { *a };
        let v = add(u32::from_le_bytes([*r, *g, *b, a]), seen.expect(px, i, a));
        seen.0[a as usize] = v;
        px[i] = v.to_le_bytes();
    }
}

/// Of the pixel to the left, or of the one above for the first of a row.
fn opacity_before(px: &[Px], i: usize) -> u8 {
    match i % TILE_US {
        0 if i == 0 => 0,
        0 => px[i - TILE_US][3],
        _ => px[i - 1][3],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random(seed: u32) -> impl FnMut() -> u8 {
        let mut v = seed | 1;
        move || {
            v = v.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
            (v >> 24) as u8
        }
    }

    fn tile(f: impl FnMut(usize) -> Px) -> Vec<Px> {
        (0..TILE_LEN).map(f).collect()
    }

    /// Drawings of all kinds, and pixels that no drawing has.
    fn all() -> Vec<(&'static str, Vec<Px>)> {
        let mut r = random(3);
        let at = |i: usize| ((i % TILE_US) as f32, (i / TILE_US) as f32);
        // A stroke of one colour, premultiplied, with an edge that is `soft`.
        let stroke = |soft: f32| {
            tile(|i| {
                let (x, y) = at(i);
                let away = (y - 64.0 - 30.0 * (x / 20.0).sin()).abs();
                let a = ((12.0 - away) / soft + 0.5).clamp(0.0, 1.0);
                [180.0, 90.0, 40.0, 255.0].map(|c| (c * a).round() as u8)
            })
        };
        vec![
            ("ink", stroke(1.5)),
            ("soft", stroke(20.0)),
            ("shading", tile(|i| [(at(i).0 + at(i).1) as u8, at(i).1 as u8, 40, 255])),
            ("noise", tile(|_| [r(), r(), r(), r()])),
            ("one", tile(|i| [(i == 5000) as u8; 4])),
            ("colour without opacity", tile(|i| [i as u8, 7, (i >> 7) as u8, 0])),
            ("opacity without colour", tile(|i| [0, 0, 0, (i * 7) as u8])),
            ("more colour than opacity", tile(|i| [255, (i * 3) as u8, 200, (i >> 6) as u8])),
        ]
    }

    #[test]
    fn every_guess_keeps_every_pixel() {
        for (name, px) in all() {
            for how in [PLAIN, LEFT, EDGE, SOFT] {
                let mut room = vec![0; RAW];
                let seen = planes(how, &px, &mut room).to_vec();
                let mut back = vec![[9; 4]; TILE_LEN];
                match how {
                    PLAIN => back.as_flattened_mut().copy_from_slice(&seen),
                    LEFT => from_left(&seen, &mut back),
                    how => from_edge(&seen, &mut back, how == SOFT),
                }
                assert!(back == px, "{name} with {how}");
            }
            for packed in [quick(&px), small(&px)] {
                let mut back = vec![[9; 4]; TILE_LEN];
                unpack(&packed, &mut back).unwrap();
                assert!(back == px, "{name}");
            }
        }
    }

    #[test]
    fn small_is_smaller() {
        for (name, px) in all() {
            let (q, s) = (quick(&px), small(&px));
            assert!(!is_small(&q) && is_small(&s), "{name}");
            let most = match name {
                "noise" => q.len() + 100,
                "ink" | "soft" | "shading" => q.len() / 2,
                _ => q.len(),
            };
            assert!(s.len() <= most, "{name}: {} instead of {}", s.len(), q.len());
        }
        assert_eq!(solid([1, 2, 3, 4]).len(), 5);
    }

    #[test]
    fn what_is_damaged_is_not_unpacked() {
        let mut px = vec![[0; 4]; TILE_LEN];
        let good = small(&all()[1].1);
        assert!(unpack(&good, &mut px).is_some());
        for bad in [&[][..], &[QUICK], &[SOLID, 1, 2], &[LEFT], &[99, 1, 2, 3], &good[..good.len() / 2]] {
            assert!(unpack(bad, &mut px).is_none(), "{:?}", &bad[..bad.len().min(4)]);
        }
        // Whatever else is wrong, it must not take the program down.
        let mut r = random(8);
        for i in 0..2000 {
            let mut bad = good.to_vec();
            let at = (r() as usize * 256 + r() as usize) % bad.len();
            bad[at] ^= r() | 1;
            bad[0] = i as u8 % 7;
            unpack(&bad, &mut px);
        }
    }
}
