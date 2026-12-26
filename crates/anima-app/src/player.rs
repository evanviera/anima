//! Playback. The frame shown is always derived from the clock, so a slow
//! frame is skipped rather than slowing the animation down.

use crate::app::App;
use crate::prefs::Prefs;
use anima_core::history::Cursor;
use anima_core::{Image, Project};
use std::sync::Arc;

pub struct Player {
    /// Where playback began; the playhead stays put when it stops.
    pub from: Cursor,
    started: f64,
    whole_project: bool,
    /// When the last pictures appeared, to measure the real frame rate.
    shown: std::collections::VecDeque<f64>,
}

/// (shot, frame) of the `n`th picture, and how many there are.
fn locate(p: &Project, only: Option<usize>, n: u32) -> (usize, u32) {
    let mut left = n;
    for s in shots(p, only) {
        let r = p.shots[s].range();
        let len = r.end - r.start;
        if left < len {
            return (s, r.start + left);
        }
        left -= len;
    }
    (only.unwrap_or(0), 0)
}

fn shots(p: &Project, only: Option<usize>) -> std::ops::Range<usize> {
    only.map_or(0..p.shots.len(), |s| s..s + 1)
}

fn total(p: &Project, only: Option<usize>) -> u32 {
    shots(p, only).map(|s| p.shots[s].range().len() as u32).sum()
}

impl Player {
    pub fn start(p: &Project, at: Cursor, now: f64, prefs: &Prefs) -> Player {
        let r = p.shots[at.shot].range();
        // From the end (or outside the marks), start over.
        let frame = if at.frame + 1 >= r.end || at.frame < r.start { r.start } else { at.frame };
        Player {
            from: Cursor { frame, ..at },
            started: now,
            whole_project: prefs.play_project,
            shown: Default::default(),
        }
    }

    /// Measured pictures per second.
    pub fn shown_fps(&self) -> Option<f64> {
        let (first, last) = (self.shown.front()?, self.shown.back()?);
        (self.shown.len() > 6).then(|| (self.shown.len() - 1) as f64 / (last - first).max(1e-3))
    }

    fn only(&self) -> Option<usize> {
        (!self.whole_project).then_some(self.from.shot)
    }

    fn offset(&self, p: &Project) -> u32 {
        let before: u32 =
            if self.whole_project { p.shots[..self.from.shot].iter().map(|s| s.range().len() as u32).sum() } else { 0 };
        before + self.from.frame - p.shots[self.from.shot].range().start
    }
}

impl App {
    pub fn advance_playback(&mut self, ctx: &egui::Context) {
        let Some(player) = &mut self.player else { return };
        let now = ctx.input(|i| i.time);
        let p = &self.project;
        let n = total(p, player.only()).max(1);
        let at = player.offset(p) + ((now - player.started) * p.fps as f64) as u32;
        if at >= n && !self.prefs.loop_playback {
            let (shot, frame) = locate(p, player.only(), n - 1);
            self.player = None;
            self.cursor.shot = shot;
            self.cursor.frame = frame;
            return;
        }
        let (shot, frame) = locate(p, player.only(), at % n);
        if (shot, frame) != (self.cursor.shot, self.cursor.frame) {
            player.shown.push_back(now);
            if player.shown.len() > 48 {
                player.shown.pop_front();
            }
            if shot != self.cursor.shot {
                self.cursor.shot = shot;
                self.cursor.layer = 0;
                self.timeline.reveal_shot = true;
            }
            self.cursor.frame = frame;
            self.timeline.reveal_frame = true;
        }
        ctx.request_repaint();
    }

    /// Drawings that will be on screen in the next moments.
    pub fn upcoming(&self) -> Vec<Arc<Image>> {
        let mut out: Vec<Arc<Image>> = Vec::new();
        let mut add = |shot: usize, frame: u32| {
            for (i, l) in self.project.shots[shot].layers.iter().enumerate() {
                if l.folder || !self.project.shots[shot].shown(i) {
                    continue;
                }
                if let Some(inst) = l.resolve(frame).map(|i| &l.instances[i]) {
                    if !out.iter().any(|o| Arc::ptr_eq(o, &inst.image)) {
                        out.push(inst.image.clone());
                    }
                }
            }
        };
        match &self.player {
            Some(p) => {
                let n = total(&self.project, p.only()).max(1);
                let now = self.files.ctx.input(|i| i.time);
                let at = p.offset(&self.project) + ((now - p.started) * self.project.fps as f64) as u32;
                for ahead in 1..=12 {
                    let (s, f) = locate(&self.project, p.only(), (at + ahead) % n);
                    add(s, f);
                }
            }
            None => {
                let c = self.cursor;
                add(c.shot, c.frame + 1);
                add(c.shot, c.frame.saturating_sub(1));
            }
        }
        out
    }
}
