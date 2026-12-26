//! Flipping: rolling through the neighbouring drawings to see them move, as
//! with paper on the pegs.

use crate::app::App;
use crate::commands::Cmd;
use crate::keys::Keymap;
use crate::player::Player;
use anima_core::history::Cursor;
use std::ops::RangeInclusive;

/// Seconds each drawing is shown in a quick roll.
const ROLL: f64 = 0.13;
/// A key held shorter than this was only tapped.
const TAP: f64 = 0.28;
/// How far the pen moves from one drawing to the next.
const STEP: f32 = 26.0;

pub struct Flipping {
    from: Cursor,
    range: Option<RangeInclusive<usize>>,
    /// Frames to go through, and which of them is the current drawing.
    list: Vec<u32>,
    home: usize,
    began: f64,
    /// Where the pen was.
    x: Option<f32>,
    scrubbed: bool,
    /// The key was only tapped, at this time.
    tapped: Option<f64>,
}

/// Previous, current, next, current.
fn roll(home: usize, len: usize, step: usize) -> usize {
    match step % 4 {
        0 => home.saturating_sub(1),
        2 => (home + 1).min(len - 1),
        _ => home,
    }
}

impl App {
    /// Heads of the drawings to flip through, and the place of the current one.
    fn flip_list(&self) -> (Vec<u32>, usize) {
        let (l, frame) = (self.layer(), self.cursor.frame);
        if l.folder {
            let r = self.shot().range();
            let list: Vec<u32> = r.collect();
            let home = list.iter().position(|f| *f == frame).unwrap_or(0);
            return (list, home);
        }
        let here = l.locate(frame).map(|(i, _)| i);
        let mut list: Vec<u32> = (0..l.instances.len())
            .filter(|i| Some(*i) == here || self.prefs.flip.which.includes(l.instances[*i].mark))
            .map(|i| if Some(i) == here { frame } else { l.head(i) })
            .collect();
        if here.is_none() {
            list.push(frame);
            list.sort();
        }
        let home = list.iter().position(|f| *f == frame).unwrap_or(0);
        (list, home)
    }

    pub fn update_flip(&mut self, ctx: &egui::Context) {
        let usable = self.dialog.is_none() && !ctx.egui_wants_keyboard_input();
        let keys = Keymap::get(ctx);
        let (held, now, x) =
            ctx.input(|i| (usable && keys.held(i, Cmd::Flip), i.time, i.pointer.latest_pos().map(|p| p.x)));
        if self.flip.is_none() {
            if !held || self.canvas.busy() {
                return;
            }
            self.commit_float();
            self.stop();
            let (list, home) = self.flip_list();
            let range = self.timeline.range.take();
            self.flip =
                Some(Flipping { from: self.cursor, range, list, home, began: now, x, scrubbed: false, tapped: None });
        }
        let Some(f) = &mut self.flip else { return };
        if !held && f.tapped.is_none() {
            if f.scrubbed || now - f.began > TAP {
                return self.end_flip();
            }
            f.tapped = Some(f.began);
        }
        if let (true, Some(x), None) = (held, x, f.tapped) {
            let steps = ((x - *f.x.get_or_insert(x)) / STEP).round() as i64;
            f.scrubbed |= steps != 0;
            if f.scrubbed {
                let at = (f.home as i64 + steps).clamp(0, f.list.len() as i64 - 1) as usize;
                self.cursor.frame = f.list[at];
                self.timeline.reveal_frame = true;
                return;
            }
        }
        // Until the pen moves, the neighbours take turns.
        let step = ((now - f.began) / ROLL) as usize;
        if f.tapped.is_some() && step >= 3 {
            return self.end_flip();
        }
        self.cursor.frame = f.list[roll(f.home, f.list.len(), step)];
        ctx.request_repaint();
    }

    /// Ends the short roll that a tap of the key starts.
    pub fn finish_flip(&mut self) {
        if self.flip.as_ref().is_some_and(|f| f.tapped.is_some()) {
            self.end_flip();
        }
    }

    fn end_flip(&mut self) {
        let Some(f) = self.flip.take() else { return };
        if !f.scrubbed || self.prefs.flip.back {
            self.cursor = f.from;
            self.timeline.range = f.range;
        }
        self.timeline.reveal_frame = true;
    }

    /// Plays the drawings around the current one in a loop.
    pub fn preview_around(&mut self) {
        if self.player.is_some() {
            return self.stop();
        }
        self.commit_float();
        let n = self.prefs.flip.around.max(1) as usize;
        let l = self.layer();
        let r = self.shot().range();
        let frame = self.cursor.frame;
        let section = match l.locate(frame).filter(|_| !l.folder) {
            Some((i, _)) => {
                let last = (i + n).min(l.instances.len() - 1);
                l.head(i.saturating_sub(n))..l.head(last) + l.instances[last].len
            }
            None => {
                let some = 4 * n as u32;
                frame.saturating_sub(some)..(frame + some).min(r.end.max(frame + 1))
            }
        };
        let now = self.files.ctx.input(|i| i.time);
        self.player = Some(Player::around(self.cursor, section, now));
        self.play_sound();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_roll_shows_both_neighbours() {
        let seen: Vec<usize> = (0..4).map(|s| roll(5, 9, s)).collect();
        assert_eq!(seen, [4, 5, 6, 5]);
        assert_eq!((roll(0, 1, 0), roll(0, 1, 2)), (0, 0));
    }
}
