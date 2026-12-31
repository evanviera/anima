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
    /// Leaves out what the edit does not use.
    edit: bool,
    /// Go back to where playback was started from.
    home: Option<Cursor>,
    /// 1 is as fast as it will be in the end.
    speed: f32,
    /// Waits on the last frame instead of going around.
    once: bool,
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

/// Stretches of shots that are played one after the other. Never empty.
struct Sections(Vec<(usize, Range<u32>)>);

impl Sections {
    /// What there is to play of a project. With `edit` only what the film uses
    /// of its shots. Playing begins in the shot `on`, which is there in any case.
    fn new(p: &Project, part: &Part, edit: bool, on: usize) -> Sections {
        let cut = p.cut().filter(|_| edit);
        // There may be hundreds of shots.
        let mut all = cut.filter(|_| *part == Part::Project).map(|c| c.parts(p));
        let mut used = |s: usize| {
            let whole = vec![p.shots[s].range()];
            let Some(cut) = cut else { return whole };
            let parts = match &mut all {
                Some(all) => all.remove(&p.shots[s].id).unwrap_or_default(),
                None => cut.parts_of(&p.shots[s]),
            };
            if parts.is_empty() && s == on {
                whole
            } else {
                parts
            }
        };
        let mut of = |s: usize| used(s).into_iter().map(move |r| (s, r));
        Sections(match part {
            Part::Project => (0..p.shots.len()).flat_map(of).collect(),
            Part::Shot(s) => of(*s).collect(),
            Part::Section(s, r) => vec![(*s, r.clone())],
        })
    }

    /// (shot, frame) of the `n`th picture.
    fn locate(&self, n: u32) -> (usize, u32) {
        let mut left = n;
        for (s, r) in &self.0 {
            let len = r.end - r.start;
            if left < len {
                return (*s, r.start + left);
            }
            left -= len;
        }
        (self.0[0].0, self.0[0].1.start)
    }

    fn total(&self) -> u32 {
        self.0.iter().map(|(_, r)| r.end - r.start).sum::<u32>().max(1)
    }

    /// Which picture a frame is, or the next one of the shot that is played.
    fn offset(&self, shot: usize, frame: u32) -> u32 {
        let (mut before, mut first) = (0, None);
        for (s, r) in &self.0 {
            if *s == shot {
                if frame < r.end {
                    return before + frame.saturating_sub(r.start);
                }
                first = first.or(Some(before));
            }
            before += r.end - r.start;
        }
        first.unwrap_or(0)
    }
}

impl Player {
    pub fn start(p: &Project, at: Cursor, now: f64, prefs: &Prefs) -> Player {
        let part = if prefs.play_project { Part::Project } else { Part::Shot(at.shot) };
        // From the end of the shot (or what is played of it), start over.
        let here = Sections::new(p, &Part::Shot(at.shot), prefs.play_edit, at.shot);
        let end = here.0.last().map_or(0, |(_, r)| r.end);
        let n = if at.frame + 1 >= end { 0 } else { here.offset(at.shot, at.frame) };
        let frame = here.locate(n).1;
        Player {
            from: Cursor { frame, ..at },
            started: now,
            part,
            edit: prefs.play_edit,
            home: None,
            speed: 1.0,
            once: false,
            shown: Default::default(),
        }
    }

    /// Plays some frames around the cursor over and over.
    pub fn around(at: Cursor, frames: Range<u32>, now: f64) -> Player {
        let from = Cursor { frame: frames.start, ..at };
        let (part, home) = (Part::Section(at.shot, frames), Some(at));
        Player { from, started: now, part, edit: false, home, speed: 1.0, once: false, shown: Default::default() }
    }

    /// Plays some frames of the shot a single time, for as long as somebody
    /// records a move. They begin at the cursor.
    pub fn once(at: Cursor, frames: Range<u32>, now: f64, speed: f32) -> Player {
        Player { speed, once: true, home: None, ..Player::around(at, frames, now) }
    }

    /// When it began, by the clock of the window.
    pub fn since(&self) -> f64 {
        self.started
    }

    pub fn goes_around(&self, prefs: &Prefs) -> bool {
        !self.once && (prefs.loop_playback || self.home.is_some())
    }

    /// Starts a little later, so that sound and picture begin together.
    pub fn wait(&mut self, seconds: f64) {
        self.started += seconds;
    }

    /// Begins again where the playhead is. Not if it always goes the same way.
    pub fn go_on(&mut self, at: Cursor, now: f64) -> bool {
        let free = self.home.is_none() && !self.once;
        if free {
            (self.from, self.started) = (at, now);
        }
        free
    }

    fn frames_since(&self, now: f64, fps: f32) -> u32 {
        ((now - self.started).max(0.0) * (fps * self.speed) as f64) as u32
    }

    /// The next `n` frames, with their shots.
    pub fn ahead<'a>(&'a self, p: &'a Project, now: f64, n: usize) -> impl Iterator<Item = (usize, u32)> + 'a {
        let list = self.sections(p);
        let (at, total) = (self.offset(&list) + self.frames_since(now, p.fps), list.total());
        (1..=n as u32).take(total as usize).map(move |i| list.locate((at + i) % total))
    }

    /// Seconds until the next frame.
    pub fn left(&self, p: &Project, now: f64) -> f64 {
        let fps = (p.fps * self.speed).max(0.01) as f64;
        let at = (now - self.started) * fps;
        (at.floor() + 1.0 - at) / fps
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
        let list = self.sections(p);
        let (mix, first) = match (&self.part, &list.0[..]) {
            // Frames of the shot are at the same time in the mix.
            (Part::Shot(_) | Part::Section(..), [(s, r)]) => (Mix::shot(p, *s, place), r.start),
            (_, pieces) => (Mix::pieces(p, pieces, film, place), 0),
        };
        (mix, time(first + self.offset(&list)), time(first)..time(first + list.total()))
    }

    fn sections(&self, p: &Project) -> Sections {
        Sections::new(p, &self.part, self.edit, self.from.shot)
    }

    /// Measured pictures per second.
    pub fn shown_fps(&self) -> Option<f64> {
        let (first, last) = (self.shown.front()?, self.shown.back()?);
        (self.shown.len() > 6).then(|| (self.shown.len() - 1) as f64 / (last - first).max(1e-3))
    }

    fn offset(&self, list: &Sections) -> u32 {
        list.offset(self.from.shot, self.from.frame)
    }
}

impl App {
    pub fn advance_playback(&mut self, ctx: &egui::Context) {
        let Some(player) = &mut self.player else { return };
        let now = ctx.input(|i| i.time);
        let p = &self.project;
        let list = player.sections(p);
        let n = list.total();
        let at = player.offset(&list) + player.frames_since(now, p.fps);
        // Whoever records decides when it is over.
        let at = if player.once { at.min(n - 1) } else { at };
        if at >= n && !player.goes_around(&self.prefs) {
            let (shot, frame) = list.locate(n - 1);
            self.stop();
            self.cursor.shot = shot;
            self.cursor.frame = frame;
            return;
        }
        let (shot, frame) = list.locate(at % n);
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
        let list = all.sections(&p);
        assert_eq!((list.total(), all.offset(&list)), (60, 51));
        assert_eq!(list.locate(51), (1, 9));
        let (_, from, part) = all.sound(&p, true, None);
        assert_eq!((from, part), (51.0 / 24.0, 0.0..60.0 / 24.0));
        let shot = Player::start(&p, at, 0.0, &Prefs::default());
        let (_, from, part) = shot.sound(&p, true, None);
        assert_eq!((from, part), (9.0 / 24.0, 6.0 / 24.0..18.0 / 24.0));
        let take = Player::once(at, 9..18, 0.0, 0.5);
        assert_eq!((take.frames_since(1.0, 24.0), take.goes_around(&Prefs::default())), (12, false));
        assert!((take.left(&p, 1.01) - (1.0 / 12.0 - 0.01)).abs() < 1e-6);
        let near = Player::around(at, 8..12, 0.0);
        assert_eq!((near.sections(&p).total(), near.sections(&p).locate(3)), (4, (1, 11)));
        let (_, from, part) = near.sound(&p, true, None);
        assert_eq!((from, part), (8.0 / 24.0, 8.0 / 24.0..12.0 / 24.0));
    }

    /// Everything that is played, from where playing begins.
    fn played(p: &Project, at: (usize, u32), prefs: &Prefs) -> Vec<(usize, u32)> {
        let player = Player::start(p, Cursor { shot: at.0, layer: 0, frame: at.1 }, 0.0, prefs);
        let (_, from, part) = player.sound(p, true, None);
        let list = player.sections(p);
        assert_eq!(((part.end - part.start) * 24.0).round() as u32, list.total(), "the sound is as long");
        assert!(part.contains(&from));
        let first = (player.from.shot, player.from.frame);
        assert_eq!(list.locate(player.offset(&list)), first);
        std::iter::once(first).chain(player.ahead(p, 0.0, list.total() as usize - 1)).collect()
    }

    #[test]
    fn playing_keeps_to_the_ins_and_outs_of_the_edit() {
        let mut p = Project::new("p", 10, 10, 24.0);
        let layer = |n| Arc::new(Layer::with_instances("a", 0, vec![Instance::blank(n)]));
        p.shot_mut(0).layers = vec![layer(20)];
        for name in ["b", "c"] {
            p.shots.push(Arc::new(Shot { layers: vec![layer(10)], ..Shot::new(name) }));
        }
        let (all, one) = (Prefs { play_project: true, ..Default::default() }, Prefs::default());
        assert!(one.play_edit, "on until somebody turns it off");
        let frames = |s: usize, r: Range<u32>| r.map(move |f| (s, f)).collect::<Vec<_>>();
        // Nothing is edited yet.
        assert_eq!(played(&p, (0, 0), &all).len(), 40);

        // The first shot from 5 to 12, the second twice, the third not at all.
        let ids: Vec<u64> = p.shots.iter().map(|s| s.id).collect();
        let clip = |shot: usize, from: f64, start, len| {
            let source = anima_core::film::Source::Shot(ids[shot]);
            (anima_core::film::Place::video(0), Strip { from, ..Strip::new(source, start, len) })
        };
        let cut = p.film_mut();
        cut.video[0].strips.clear();
        cut.place(vec![clip(0, 5.0, 0, 8), clip(1, 7.0, 8, 3), clip(1, 1.0, 11, 2)], false);
        let film = [frames(0, 5..13), frames(1, 1..3), frames(1, 7..10)].concat();
        assert_eq!(played(&p, (0, 0), &all), film, "from its in, also with the playhead before it");
        assert_eq!(played(&p, (0, 8), &all)[..5], frames(0, 8..13));
        assert_eq!(played(&p, (0, 8), &all)[5..], [&film[8..], &film[..3]].concat());
        assert_eq!(played(&p, (0, 15), &one), frames(0, 5..13), "after its out it starts over");
        assert_eq!(played(&p, (1, 4), &one), [frames(1, 7..10), frames(1, 1..3)].concat());
        // A shot that the film leaves out can still be played.
        assert_eq!(played(&p, (2, 0), &one), frames(2, 0..10));
        assert_eq!(played(&p, (2, 0), &all).len(), film.len() + 10);

        // All of it, as if there was no edit.
        let (all, one) = (Prefs { play_edit: false, ..all }, Prefs { play_edit: false, ..one });
        assert_eq!(played(&p, (0, 0), &all).len(), 40);
        assert_eq!(played(&p, (0, 0), &one), frames(0, 0..20));
        // Around the playhead it is always about the drawings.
        let near = Player::around(Cursor { shot: 0, layer: 0, frame: 2 }, 0..4, 0.0);
        assert_eq!(near.sections(&p).0, [(0, 0..4)]);
    }
}
