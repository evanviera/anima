//! Playback. The frame shown is always derived from the clock, so a slow
//! frame is skipped rather than slowing the animation down.

use crate::app::App;
use crate::prefs::Prefs;
use anima_core::film::Strip;
use anima_core::history::Cursor;
use anima_core::sound::Mix;
use anima_core::{Image, Project};
use std::ops::Range;
use std::sync::Arc;

pub struct Player {
    /// Where playback began; the playhead stays put when it stops.
    pub from: Cursor,
    started: f64,
    part: Part,
    /// Go back to where playback was started from.
    home: Option<Cursor>,
    /// When the last pictures appeared, to measure the real frame rate.
    shown: std::collections::VecDeque<f64>,
}

/// What is being played.
#[derive(Clone, PartialEq, Debug)]
pub enum Part {
    Project,
    Shot(usize),
    /// Some frames of a shot.
    Section(usize, Range<u32>),
}

impl Part {
    fn sections(&self, p: &Project) -> Vec<(usize, Range<u32>)> {
        match self {
            Part::Project => (0..p.shots.len()).map(|s| (s, p.shots[s].range())).collect(),
            Part::Shot(s) => vec![(*s, p.shots[*s].range())],
            Part::Section(s, r) => vec![(*s, r.clone())],
        }
    }

    /// (shot, frame) of the `n`th picture.
    fn locate(&self, p: &Project, n: u32) -> (usize, u32) {
        let mut left = n;
        let sections = self.sections(p);
        for (s, r) in &sections {
            let len = r.end - r.start;
            if left < len {
                return (*s, r.start + left);
            }
            left -= len;
        }
        (sections[0].0, 0)
    }

    fn total(&self, p: &Project) -> u32 {
        self.sections(p).iter().map(|(_, r)| r.end - r.start).sum::<u32>().max(1)
    }
}

impl Player {
    pub fn start(p: &Project, at: Cursor, now: f64, prefs: &Prefs) -> Player {
        let r = p.shots[at.shot].range();
        // From the end (or outside the marks), start over.
        let frame = if at.frame + 1 >= r.end || at.frame < r.start { r.start } else { at.frame };
        Player {
            from: Cursor { frame, ..at },
            started: now,
            part: if prefs.play_project { Part::Project } else { Part::Shot(at.shot) },
            home: None,
            shown: Default::default(),
        }
    }

    /// Plays some frames around the cursor over and over.
    pub fn around(at: Cursor, frames: Range<u32>, now: f64) -> Player {
        let from = Cursor { frame: frames.start, ..at };
        Player { from, started: now, part: Part::Section(at.shot, frames), home: Some(at), shown: Default::default() }
    }

    /// Starts a little later, so that sound and picture begin together.
    pub fn wait(&mut self, seconds: f64) {
        self.started += seconds;
    }

    fn frames_since(&self, now: f64, fps: f32) -> u32 {
        ((now - self.started).max(0.0) * fps as f64) as u32
    }

    /// The next `n` frames, with their shots.
    pub fn ahead<'a>(&'a self, p: &'a Project, now: f64, n: usize) -> impl Iterator<Item = (usize, u32)> + 'a {
        let (at, total) = (self.offset(p) + self.frames_since(now, p.fps), self.part.total(p));
        (1..=n as u32).take(total as usize).map(move |i| self.part.locate(p, (at + i) % total))
    }

    /// Seconds until the next frame.
    pub fn left(&self, p: &Project, now: f64) -> f64 {
        let at = (now - self.started) * p.fps as f64;
        (at.floor() + 1.0 - at) / p.fps.max(1.0) as f64
    }

    /// Where the playhead goes when playback is stopped.
    pub fn home(&self) -> Option<Cursor> {
        self.home
    }

    /// The part of the sound that goes with this: a mix, the time in it where
    /// playback starts, and the stretch that is played. With `film`, the sound
    /// tracks of the film are heard as well, and `place` is where it shows the
    /// shot that is on.
    pub fn sound(&self, p: &Project, film: bool, place: Option<&Strip>) -> (Mix, f64, Range<f64>) {
        let fps = p.fps.max(1.0) as f64;
        let time = |f: u32| f as f64 / fps;
        let place = place.filter(|_| film);
        let (mix, first) = match &self.part {
            Part::Project => (Mix::project(p, film, place), 0),
            Part::Shot(s) => (Mix::shot(p, *s, place), p.shots[*s].range().start),
            Part::Section(s, r) => (Mix::shot(p, *s, place), r.start),
        };
        (mix, time(first + self.offset(p)), time(first)..time(first + self.part.total(p)))
    }

    /// Measured pictures per second.
    pub fn shown_fps(&self) -> Option<f64> {
        let (first, last) = (self.shown.front()?, self.shown.back()?);
        (self.shown.len() > 6).then(|| (self.shown.len() - 1) as f64 / (last - first).max(1e-3))
    }

    fn offset(&self, p: &Project) -> u32 {
        let before: u32 = match self.part {
            Part::Project => p.shots[..self.from.shot].iter().map(|s| s.range().len() as u32).sum(),
            _ => 0,
        };
        let sections = self.part.sections(p);
        let start = sections.iter().find(|s| s.0 == self.from.shot).map_or(0, |s| s.1.start);
        before + self.from.frame.saturating_sub(start)
    }
}

impl App {
    pub fn advance_playback(&mut self, ctx: &egui::Context) {
        let Some(player) = &mut self.player else { return };
        let now = ctx.input(|i| i.time);
        let p = &self.project;
        let n = player.part.total(p);
        let at = player.offset(p) + player.frames_since(now, p.fps);
        if at >= n && !self.prefs.loop_playback && player.home.is_none() {
            let (shot, frame) = player.part.locate(p, n - 1);
            self.stop();
            self.cursor.shot = shot;
            self.cursor.frame = frame;
            return;
        }
        let (shot, frame) = player.part.locate(p, at % n);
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
                if l.coloring.is_some() {
                    out.extend(self.prepare_colors(shot, i, frame));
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
                let now = self.files.ctx.input(|i| i.time);
                p.ahead(&self.project, now, 12).for_each(|(s, f)| add(s, f));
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

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::{Instance, Layer, Shot};

    #[test]
    fn frames_and_sound_agree() {
        let mut p = Project::new("p", 10, 10, 24.0);
        let layer = |n| Arc::new(Layer::with_instances("a", 0, vec![Instance::blank(n)]));
        p.shot_mut(0).layers = vec![layer(48)];
        p.shots.push(Arc::new(Shot { layers: vec![layer(24)], marks: Some((6, 17)), ..Shot::new("b") }));
        let at = Cursor { shot: 1, layer: 0, frame: 9 };
        let prefs = Prefs { play_project: true, ..Default::default() };
        let all = Player::start(&p, at, 0.0, &prefs);
        assert_eq!((all.part.total(&p), all.offset(&p)), (60, 51));
        assert_eq!(all.part.locate(&p, 51), (1, 9));
        let (_, from, part) = all.sound(&p, true, None);
        assert_eq!((from, part), (51.0 / 24.0, 0.0..60.0 / 24.0));
        let shot = Player::start(&p, at, 0.0, &Prefs::default());
        let (_, from, part) = shot.sound(&p, true, None);
        assert_eq!((from, part), (9.0 / 24.0, 6.0 / 24.0..18.0 / 24.0));
        let near = Player::around(at, 8..12, 0.0);
        assert_eq!((near.part.total(&p), near.part.locate(&p, 3)), (4, (1, 11)));
        let (_, from, part) = near.sound(&p, true, None);
        assert_eq!((from, part), (8.0 / 24.0, 8.0 / 24.0..12.0 / 24.0));
    }
}
