//! Sparse, copy-on-write tiled bitmaps.
//!
//! An [`Image`] is a map of 128x128 tiles of premultiplied 8-bit RGBA. Fully
//! transparent tiles are never stored. Tiles sit behind `Arc`s, so duplicating
//! a drawing or snapshotting it for undo shares all of its pixels, and a brush
//! stroke only ever copies the tiles it touches.
//!
//! Every tile has a process-unique id that changes whenever its pixels do. The
//! GPU cache keys on it, which makes "what needs uploading" a hash lookup.

use crate::geom::IRect;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Premultiplied RGBA.
pub type Px = [u8; 4];
pub type TileKey = (i32, i32);

/// Tile edge length in pixels.
pub const TILE: i32 = 128;
pub const TILE_US: usize = TILE as usize;
pub const TILE_LEN: usize = TILE_US * TILE_US;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

pub struct Tile {
    id: u64,
    px: Box<[Px]>,
}

impl Tile {
    /// `px` must hold exactly `TILE_LEN` pixels.
    pub fn new(px: Vec<Px>) -> Self {
        assert_eq!(px.len(), TILE_LEN);
        Self { id: next_id(), px: px.into_boxed_slice() }
    }
    /// Unique per tile content for the lifetime of the process.
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn px(&self) -> &[Px] {
        &self.px
    }
    pub fn is_blank(&self) -> bool {
        self.px.iter().all(|p| p[3] == 0)
    }
}

pub fn tile_rect(key: TileKey) -> IRect {
    let (x, y) = (key.0 * TILE, key.1 * TILE);
    IRect::new(x, y, x + TILE, y + TILE)
}

/// Keys of all tiles overlapping `r`, row by row.
pub fn tiles_in(r: IRect) -> impl Iterator<Item = TileKey> {
    let (tx0, ty0) = (r.x0.div_euclid(TILE), r.y0.div_euclid(TILE));
    let (tx1, ty1) =
        if r.is_empty() { (tx0, ty0) } else { ((r.x1 - 1).div_euclid(TILE) + 1, (r.y1 - 1).div_euclid(TILE) + 1) };
    (ty0..ty1).flat_map(move |y| (tx0..tx1).map(move |x| (x, y)))
}

#[derive(Clone)]
pub struct Image {
    rev: u64,
    tiles: BTreeMap<TileKey, Arc<Tile>>,
}

impl Default for Image {
    fn default() -> Self {
        Self::new()
    }
}

impl Image {
    pub fn new() -> Self {
        Self { rev: next_id(), tiles: BTreeMap::new() }
    }

    /// Changes whenever the pixels change. Clones share it.
    pub fn rev(&self) -> u64 {
        self.rev
    }
    pub fn tiles(&self) -> impl ExactSizeIterator<Item = (TileKey, &Arc<Tile>)> {
        self.tiles.iter().map(|(k, t)| (*k, t))
    }
    pub fn tile(&self, key: TileKey) -> Option<&Arc<Tile>> {
        self.tiles.get(&key)
    }
    pub fn is_blank(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Whether both look the same, however they came about.
    pub fn same_pixels(&self, o: &Image) -> bool {
        let same = |a: &Arc<Tile>, b: &Arc<Tile>| a.id == b.id || a.px == b.px;
        self.rev == o.rev
            || (self.tiles.len() == o.tiles.len() && {
                self.tiles.iter().zip(&o.tiles).all(|((k, a), (l, b))| k == l && same(a, b))
            })
    }

    /// Stores a tile, or removes it when it is `None` or fully transparent.
    pub fn set_tile(&mut self, key: TileKey, tile: Option<Arc<Tile>>) {
        self.rev = next_id();
        match tile {
            Some(t) if !t.is_blank() => {
                self.tiles.insert(key, t);
            }
            _ => {
                self.tiles.remove(&key);
            }
        }
    }

    pub fn get(&self, x: i32, y: i32) -> Px {
        match self.tiles.get(&(x.div_euclid(TILE), y.div_euclid(TILE))) {
            Some(t) => t.px[(y.rem_euclid(TILE) * TILE + x.rem_euclid(TILE)) as usize],
            None => [0; 4],
        }
    }

    /// Bounds of the stored tiles (a cheap superset of the content bounds).
    pub fn tile_bounds(&self) -> IRect {
        self.tiles.keys().fold(IRect::new(0, 0, 0, 0), |r, k| r.union(&tile_rect(*k)))
    }

    /// Tight bounds of all pixels with non-zero alpha.
    pub fn content_bounds(&self) -> IRect {
        let mut out = IRect::new(0, 0, 0, 0);
        for (k, t) in &self.tiles {
            let r = tile_rect(*k);
            if r.intersect(&out) == r {
                continue;
            }
            for (y, row) in t.px.as_chunks::<TILE_US>().0.iter().enumerate() {
                let first = row.iter().position(|p| p[3] != 0);
                let last = row.iter().rposition(|p| p[3] != 0);
                if let (Some(a), Some(b)) = (first, last) {
                    let y = r.y0 + y as i32;
                    out = out.union(&IRect::new(r.x0 + a as i32, y, r.x0 + b as i32 + 1, y + 1));
                }
            }
        }
        out
    }

    /// Copies a region into a dense row-major buffer.
    pub fn read_rect(&self, r: IRect) -> Vec<Px> {
        let (w, h) = (r.width() as usize, r.height() as usize);
        let mut out = vec![[0u8; 4]; w * h];
        if w == 0 {
            return out;
        }
        out.par_chunks_mut(w * 64).enumerate().for_each(|(band, rows)| {
            let y0 = r.y0 + (band * 64) as i32;
            let band_rect = IRect::new(r.x0, y0, r.x1, y0 + (rows.len() / w) as i32);
            for key in tiles_in(band_rect) {
                let Some(t) = self.tiles.get(&key) else {
                    continue;
                };
                let tr = tile_rect(key);
                let c = tr.intersect(&band_rect);
                for y in c.y0..c.y1 {
                    let s = ((y - tr.y0) * TILE + (c.x0 - tr.x0)) as usize;
                    let d = (y - y0) as usize * w + (c.x0 - r.x0) as usize;
                    let n = c.width() as usize;
                    rows[d..d + n].copy_from_slice(&t.px[s..s + n]);
                }
            }
        });
        out
    }

    /// Builds an image from a dense premultiplied buffer placed at `r`.
    pub fn from_pixels(r: IRect, px: &[Px]) -> Self {
        assert_eq!(px.len(), r.area());
        let w = r.width() as usize;
        let keys: Vec<_> = tiles_in(r).collect();
        let tiles = keys
            .into_par_iter()
            .filter_map(|key| {
                let tr = tile_rect(key);
                let c = tr.intersect(&r);
                let mut out = vec![[0u8; 4]; TILE_LEN];
                for y in c.y0..c.y1 {
                    let d = ((y - tr.y0) * TILE + (c.x0 - tr.x0)) as usize;
                    let s = (y - r.y0) as usize * w + (c.x0 - r.x0) as usize;
                    let n = c.width() as usize;
                    out[d..d + n].copy_from_slice(&px[s..s + n]);
                }
                let t = Tile::new(out);
                (!t.is_blank()).then(|| (key, Arc::new(t)))
            })
            .collect::<Vec<_>>();
        Self { rev: next_id(), tiles: tiles.into_iter().collect() }
    }

    /// Rewrites every tile overlapping `region` through `f(key, pixels)`.
    /// `f` sees existing pixels (transparent where there was no tile).
    pub fn update_tiles(&mut self, region: IRect, f: impl Fn(TileKey, &mut [Px]) + Sync) {
        let keys: Vec<_> = tiles_in(region).collect();
        let out: Vec<_> = keys
            .into_par_iter()
            .map(|key| {
                let mut px = match self.tiles.get(&key) {
                    Some(t) => t.px.to_vec(),
                    None => vec![[0u8; 4]; TILE_LEN],
                };
                f(key, &mut px);
                (key, Arc::new(Tile::new(px)))
            })
            .collect();
        for (key, t) in out {
            self.set_tile(key, Some(t));
        }
    }

    /// Moves the content by whole pixels, losslessly.
    pub fn translated(&self, dx: i32, dy: i32) -> Image {
        if dx.rem_euclid(TILE) == 0 && dy.rem_euclid(TILE) == 0 {
            let (kx, ky) = (dx / TILE, dy / TILE);
            let tiles = self.tiles.iter().map(|(k, t)| ((k.0 + kx, k.1 + ky), t.clone()));
            return Image { rev: next_id(), tiles: tiles.collect() };
        }
        let b = self.tile_bounds();
        Image::from_pixels(b.translate(dx, dy), &self.read_rect(b))
    }

    /// Bytes held by this image's pixels, ignoring sharing.
    pub fn byte_size(&self) -> usize {
        self.tiles.len() * TILE_LEN * 4
    }
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image(rev {}, {} tiles)", self.rev, self.tiles.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(x: i32, y: i32) -> Image {
        Image::from_pixels(IRect::new(x, y, x + 1, y + 1), &[[1, 2, 3, 255]])
    }

    #[test]
    fn negative_coordinates_work() {
        let img = dot(-1, -129);
        assert_eq!(img.get(-1, -129), [1, 2, 3, 255]);
        assert_eq!(img.get(0, 0), [0; 4]);
        assert_eq!(img.content_bounds(), IRect::new(-1, -129, 0, -128));
        assert_eq!(img.tiles().len(), 1);
    }

    #[test]
    fn read_rect_round_trips_across_tiles() {
        let r = IRect::new(-70, 100, 200, 300);
        let px: Vec<Px> = (0..r.area()).map(|i| [(i % 251) as u8, 0, 0, 255]).collect();
        let img = Image::from_pixels(r, &px);
        assert_eq!(img.read_rect(r), px);
        assert_eq!(img.content_bounds(), r);
    }

    #[test]
    fn blank_tiles_are_dropped_and_clones_share() {
        let mut img = dot(5, 5);
        let copy = img.clone();
        assert_eq!(copy.rev(), img.rev());
        assert_eq!(copy.tile((0, 0)).unwrap().id(), img.tile((0, 0)).unwrap().id());
        img.update_tiles(IRect::new(0, 0, 10, 10), |_, px| px.fill([0; 4]));
        assert!(img.is_blank());
        assert!(!copy.is_blank());
        assert_ne!(copy.rev(), img.rev());
    }

    #[test]
    fn translate_shares_tiles_when_aligned() {
        let img = dot(3, 4);
        let far = img.translated(TILE, -TILE);
        assert_eq!(far.get(3 + TILE, 4 - TILE), [1, 2, 3, 255]);
        assert_eq!(far.tile((1, -1)).unwrap().id(), img.tile((0, 0)).unwrap().id());
        assert_eq!(img.translated(-10, 7).get(-7, 11), [1, 2, 3, 255]);
    }
}
