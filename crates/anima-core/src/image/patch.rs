//! Reads parts of an image, one after the other, that lie close together.

use super::{tile_rect, tiles_in, Image, Pixels, Px, TileKey, TILE_US};
use crate::geom::IRect;

pub(crate) struct Patch<'a> {
    pub src: &'a Image,
    tiles: Vec<(TileKey, Option<Pixels>)>,
    /// What was read last, and where that is.
    pub px: Vec<Px>,
    pub rect: IRect,
}

/// All of a pixel in one number.
pub(crate) fn bits(p: Px) -> u32 {
    u32::from_ne_bytes(p)
}

impl<'a> Patch<'a> {
    pub fn new(src: &'a Image) -> Self {
        Patch { src, tiles: Vec::new(), px: Vec::new(), rect: IRect::new(0, 0, 0, 0) }
    }

    pub fn load(&mut self, r: IRect) {
        let mut px = std::mem::take(&mut self.px);
        px.resize(r.area(), [0; 4]);
        self.copy(r, &mut px);
        (self.px, self.rect) = (px, r);
    }

    /// The colour of all that was read last, if it is only one.
    pub fn plain(&self) -> Option<Px> {
        let first = *self.px.first()?;
        (self.px.iter().fold(0, |o, p| o | (bits(*p) ^ bits(first))) == 0).then_some(first)
    }

    pub fn copy(&mut self, r: IRect, out: &mut [Px]) {
        let w = r.width() as usize;
        for key in tiles_in(r) {
            let i = self.tiles.iter().position(|t| t.0 == key).unwrap_or_else(|| {
                self.tiles.push((key, self.src.tile(key).map(|t| t.px())));
                self.tiles.len() - 1
            });
            let tr = tile_rect(key);
            let c = tr.intersect(&r);
            let n = c.width() as usize;
            for y in c.y0..c.y1 {
                let d = (y - r.y0) as usize * w + (c.x0 - r.x0) as usize;
                match &self.tiles[i].1 {
                    Some(px) => {
                        let s = (y - tr.y0) as usize * TILE_US + (c.x0 - tr.x0) as usize;
                        out[d..d + n].copy_from_slice(&px[s..s + n]);
                    }
                    None => out[d..d + n].fill([0; 4]),
                }
            }
        }
    }
}
