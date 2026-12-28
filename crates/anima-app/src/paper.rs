//! How large the paper is. In Animate it is the frame of the film. In Paint it
//! is as large as what lies on it: a background can be much larger than what
//! the camera shows at any time, and one paints on all of it.

use crate::app::App;
use anima_core::image::TILE;
use anima_core::IRect;

impl App {
    /// The paper of this mode, up to its edges.
    pub fn paper(&self) -> IRect {
        if self.painting {
            self.whole_paper()
        } else {
            self.project.canvas()
        }
    }

    /// What fills, gradients and selecting everything go for: all that the
    /// camera sees, and in Paint all of the paper.
    pub fn work_area(&self) -> IRect {
        let stage = self.project.stage(self.shot());
        if self.painting {
            stage.union(&self.whole_paper())
        } else {
            stage
        }
    }

    /// Where there is paper on a layer. In Animate paint can go on past the
    /// frame. In Paint it ends with the paper, or every stroke that runs over
    /// the edge would make that larger.
    pub fn room_on(&self, layer: usize) -> IRect {
        let sheet = self.project.sheet();
        if !self.painting {
            return sheet;
        }
        let paper = self.whole_paper();
        let Some(place) = self.place_of(layer) else { return paper.intersect(&sheet) };
        let Some(back) = place.invert() else { return sheet };
        // Rounding may not add a pixel each time.
        let less = back.det().abs().sqrt().ceil() as i32 + 1;
        let l = &self.shot().layers[layer];
        let own = l.resolve(self.cursor.frame).map(|d| l.instances[d].image.content_bounds());
        let room = back.map_rect(&paper).inflate(-less);
        own.map_or(room, |r| room.union(&r)).intersect(&sheet)
    }

    /// The same for the current layer.
    pub fn room(&self) -> IRect {
        self.room_on(self.cursor.layer)
    }

    /// The frame, wherever the camera goes, and the paint of every layer where
    /// it lies now. Hidden ones count, or the paper would change with them.
    fn whole_paper(&self) -> IRect {
        let shot = self.shot();
        let mut known = self.canvas.extents.borrow_mut();
        if known.len() > 4096 {
            known.clear();
        }
        let mut all = self.project.seen(shot);
        for (i, l) in shot.layers.iter().enumerate().filter(|(_, l)| !l.folder) {
            let Some(d) = l.resolve(self.cursor.frame) else { continue };
            let image = &l.instances[d].image;
            let r = *known.entry(image.rev()).or_insert_with(|| image.content_bounds());
            all = all.union(&self.place_of(i).map_or(r, |m| m.map_rect(&r)));
        }
        fitting(all, self.project.sheet())
    }

    /// Does something that can make the paper larger or smaller. If all of it
    /// was in view, all of it still is.
    pub fn keep_in_view<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        let old = self.paper();
        let all = self.painting && self.canvas.shows_all(old, self.files.ctx.pixels_per_point());
        let r = f(self);
        self.canvas.fit |= all && self.paper() != old;
        r
    }
}

/// Paper that the graphics card can show. Layers that were moved can lie
/// anywhere, so only its size counts, unless there is too much of it.
fn fitting(all: IRect, sheet: IRect) -> IRect {
    let side = |a: (i32, i32), s: (i32, i32)| match a.1 - a.0 <= s.1 - s.0 - TILE {
        true => a,
        false => (a.0.max(s.0), a.1.min(s.1)),
    };
    let (x, y) = (side((all.x0, all.x1), (sheet.x0, sheet.x1)), side((all.y0, all.y1), (sheet.y0, sheet.y1)));
    IRect::new(x.0, y.0, x.1, y.1)
}

/// As much of `want` as there is room for. All of `paper` is in it, which can
/// lie outside of the usual sheet.
pub fn room_for(want: IRect, paper: IRect, sheet: IRect) -> IRect {
    let side = |w: (i32, i32), p: (i32, i32), s: (i32, i32)| {
        if p.0 >= s.0 && p.1 <= s.1 {
            return (w.0.max(s.0), w.1.min(s.1));
        }
        let from = p.0.div_euclid(TILE) * TILE;
        (from, w.1.min(from + s.1 - s.0))
    };
    let x = side((want.x0, want.x1), (paper.x0, paper.x1), (sheet.x0, sheet.x1));
    let y = side((want.y0, want.y1), (paper.y0, paper.y1), (sheet.y0, sheet.y1));
    IRect::new(x.0, y.0, x.1, y.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_that_was_moved_off_the_sheet_still_has_room() {
        let sheet = IRect::new(-3072, -3072, 4992, 4152);
        let inside = IRect::new(-1540, 0, 3460, 1080);
        assert_eq!(fitting(inside, sheet), inside);
        let want = IRect::new(-9000, -512, 3584, 1152);
        assert_eq!(room_for(want, inside, sheet), IRect::new(-3072, -512, 3584, 1152));
        // Pushed far to the left.
        let away = IRect::new(-4700, 0, 1920, 1080);
        assert_eq!(fitting(away, sheet), away);
        let room = room_for(IRect::new(-5120, 0, 2048, 1152), away, sheet);
        assert_eq!((room.x0 % TILE, room.union(&away)), (0, room));
        assert!(room.width() <= sheet.width());
        // More than can be shown at all.
        let huge = fitting(IRect::new(-9000, 0, 9000, 1080), sheet);
        assert_eq!((huge.x0, huge.x1), (sheet.x0, sheet.x1));
        assert_eq!(room_for(IRect::new(-9216, 0, 9216, 1152), huge, sheet).width(), sheet.width());
    }
}
