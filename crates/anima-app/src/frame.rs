//! Bringing things into view: with one key, all of what the pointer is over
//! fills its place exactly, and with another one only what is selected.

use crate::app::App;
use crate::glide::View;
use crate::timeline::{Timeline, CELL};
use egui::{Context, Rect, Ui};

impl App {
    pub fn frame_view(&mut self, ctx: &Context, only_selected: bool) {
        match self.glide.under(ctx) {
            Some(View::Timeline) => self.frame_timeline(only_selected),
            Some(View::Graph) => self.frame_graph(only_selected),
            Some(View::Nodes) => self.frame_nodes(only_selected),
            Some(View::Film) => self.frame_film(only_selected),
            None if self.film.on => self.frame_film(only_selected),
            None if only_selected => self.frame_drawing(),
            None => self.canvas.fit = true,
        }
        ctx.request_repaint();
    }

    /// The part that is played, or the selected drawings.
    pub fn frame_timeline(&mut self, only_selected: bool) {
        let s = self.shot();
        let range = if only_selected {
            let l = self.layer();
            let of =
                |r: std::ops::RangeInclusive<usize>| l.head(*r.start())..l.head(*r.end()) + l.instances[*r.end()].len;
            self.chosen().filter(|_| !l.folder).map_or(s.range(), of)
        } else {
            s.range()
        };
        self.timeline.show_frames(range.start as f32..range.end as f32);
        self.timeline.reveal_layer = true;
    }

    /// All of the film, or the selected clips.
    fn frame_film(&mut self, only_selected: bool) {
        let cut = self.cut();
        let picked = || self.film.selected.iter().filter_map(|id| cut.strip(*id));
        let ends = (picked().map(|s| s.start).min(), picked().map(|s| s.end()).max());
        match ends {
            (Some(a), Some(b)) if only_selected => self.film.view.fit_to = Some((a as f32, b as f32)),
            _ => self.film.view.fit = true,
        }
    }

    /// The selection, or what is drawn here.
    fn frame_drawing(&mut self) {
        let (s, layer) = (self.shot(), self.cursor.layer);
        let l = &s.layers[layer];
        let picked = self.selection.as_ref().map(|s| s.mask.bounds());
        let drawn = || l.resolve(self.cursor.frame).map(|i| l.instances[i].image.content_bounds());
        let Some(area) = picked.or_else(drawn).filter(|r| !r.is_empty()) else { return self.canvas.fit = true };
        // Where the layer has been moved to.
        self.canvas.fit_to = Some(self.place_of(layer).map_or(area, |m| m.map_rect(&area)));
    }
}

impl Timeline {
    /// Goes to where these frames fill the timeline from side to side.
    pub fn show_frames(&mut self, frames: std::ops::Range<f32>) {
        // A little more, so that both ends can be seen as ends.
        let room = ((frames.end - frames.start) * 0.015).max(0.3);
        self.goal = Some((frames.start - room, frames.end + room));
    }

    /// Gets there in a few steps, so that the eye can follow.
    pub fn go_to_goal(&mut self, ui: &Ui, body: Rect) {
        let Some((from, to)) = self.goal else { return };
        let w = body.width();
        let cell = (w / (to - from)).clamp(CELL.0, CELL.1);
        // In the middle if it cannot be as large as that.
        let from = ((from + to) / 2.0 - w / cell / 2.0).max(0.0);
        let to = from + w / cell;
        let (a, b) = (self.scroll.x / self.cell, (self.scroll.x + w) / self.cell);
        let k = 1.0 - (-ui.input(|i| i.stable_dt).min(0.05) * 24.0).exp();
        let (a, b) = (a + (from - a) * k, b + (to - b) * k);
        if ((a - from).abs() + (b - to).abs()) * cell < 1.0 {
            (self.cell, self.scroll.x, self.goal) = (cell, from * cell, None);
        } else {
            self.cell = (w / (b - a)).clamp(CELL.0, CELL.1);
            self.scroll.x = (a * self.cell).max(0.0);
        }
        ui.ctx().request_repaint();
    }
}
