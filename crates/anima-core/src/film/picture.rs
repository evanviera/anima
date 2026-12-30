//! The picture of the film at one moment. What is seen while editing is made
//! by the same code as what is exported, only smaller.

use super::linked::Loaded;
use super::{Cut, Source, Strip};
use crate::blend::{self, BlendMode};
use crate::camera::Pose;
use crate::comp::{self, Decoded, Looks, Memo, Scene};
use crate::doc::Project;
use crate::geom::{Affine, IRect};
use crate::image::Px;
use crate::pic::{self, Outside, Pic, Rgba, CLEAR};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// One frame of the film to work out, and how.
#[derive(Clone, Copy)]
pub struct Moment<'a> {
    pub project: &'a Project,
    pub cut: &'a Cut,
    pub frame: u32,
    /// 1 is the size of the project.
    pub scale: f32,
    /// With the paper of the shots.
    pub paper: bool,
    /// The looks that everything here is shown with at most. Those that the
    /// film says, but in a scene those of the film around it: whether whoever
    /// works on the scene has them turned off just now does not matter.
    pub looks: Looks,
    /// On black, not on nothing.
    pub black: bool,
    /// Reads movies themselves instead of their small copies.
    pub full: bool,
    pub cancel: Option<&'a AtomicBool>,
    pub memo: Option<&'a Mutex<Memo>>,
}

/// A strip that is seen, `n` frames after its start.
struct Shown<'a> {
    strip: &'a Strip,
    n: i64,
    alpha: f32,
}

/// What a track shows: a strip, or two on the way from one to the other.
enum Row<'a> {
    One(Shown<'a>),
    Two(Option<Shown<'a>>, Option<Shown<'a>>, f32),
}

impl Strip {
    /// How much is left of it because it is fading in or out.
    fn faded(&self, n: i64) -> f32 {
        let part = |left: i64, len: u32| if left < len as i64 { (left + 1) as f32 / (len + 1) as f32 } else { 1.0 };
        if n < 0 || n >= self.len as i64 {
            return 1.0;
        }
        part(n, self.fade[0]) * part(self.len as i64 - 1 - n, self.fade[1])
    }
}

fn rows(cut: &Cut, frame: u32) -> Vec<Row<'_>> {
    let shown = |strip: &'_ Arc<Strip>| {
        let n = frame as i64 - strip.start as i64;
        let alpha = strip.opacity.at(n as i32).clamp(0.0, 1.0) * strip.faded(n);
        (strip.on && alpha > 0.0).then_some((n, alpha))
    };
    let mut out = Vec::new();
    for t in cut.active(true) {
        let shown = |i: usize| {
            let strip = &t.strips[i];
            shown(strip).map(|(n, alpha)| Shown { strip, n, alpha })
        };
        let i = t.strips.partition_point(|s| s.end() <= frame);
        let two = [i, i + 1].into_iter().filter(|i| *i < t.strips.len()).find_map(|i| {
            let (from, len) = t.dissolve(i)?;
            let k = (frame as f32 - from as f32 + 1.0) / (len + 1) as f32;
            (frame >= from && frame < from + len).then(|| Row::Two(shown(i - 1), shown(i), k))
        });
        match two {
            Some(Row::Two(None, None, _)) => {}
            Some(two) => out.push(two),
            None if t.strips.get(i).is_some_and(|s| s.start <= frame) => out.extend(shown(i).map(Row::One)),
            None => {}
        }
    }
    out
}

/// The frame of a scene that a strip shows, as a frame of that scene.
struct Inside {
    scene: Loaded,
    /// Its film, or one clip of that.
    cut: Arc<Cut>,
    frame: u32,
}

/// Zooms are rounded up to these, so that a slow push does not need another
/// picture of a drawing for every frame.
fn step(zoom: f32) -> f32 {
    [1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 6.0].into_iter().find(|s| *s >= zoom * 0.999).unwrap_or(8.0)
}

impl<'a> Moment<'a> {
    pub fn new(project: &'a Project, cut: &'a Cut, frame: u32) -> Self {
        Moment {
            project,
            cut,
            frame,
            scale: 1.0,
            paper: true,
            looks: cut.looks,
            black: true,
            full: false,
            cancel: None,
            memo: None,
        }
    }

    /// Size of the picture.
    pub fn size(&self) -> (u32, u32) {
        let s = |v: u32| (v as f32 * self.scale).round().max(1.0) as u32;
        (s(self.project.width), s(self.project.height))
    }
    fn rect(&self) -> IRect {
        let (w, h) = self.size();
        IRect::from_size(w, h)
    }
    fn reduce(&self) -> Affine {
        let (w, h) = self.size();
        Affine::scale(w as f32 / self.project.width as f32, h as f32 / self.project.height as f32)
    }
    fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// The canvas fills the whole frame with this view.
    fn fills(&self, pose: &Pose) -> bool {
        let c = self.project.canvas();
        let inside = |(x, y): (f32, f32)| {
            x >= c.x0 as f32 - 0.02 && x <= c.x1 as f32 + 0.02 && y >= c.y0 as f32 - 0.02 && y <= c.y1 as f32 + 0.02
        };
        *pose == Pose::default() || pose.corners(c).into_iter().all(inside)
    }

    fn with_paper(&self, s: &Strip) -> bool {
        self.paper && s.paper
    }

    fn looks(&self, s: &Strip) -> Looks {
        self.looks.max(s.looks)
    }

    /// Nothing below can be seen.
    fn hides(&self, row: &Row) -> bool {
        let Row::One(s) = row else { return false };
        let opaque = match &s.strip.source {
            Source::Shot(_) => self.project.background.is_some() && self.shot(s).is_some(),
            Source::Linked(l) => l.loaded().is_some_and(|l| l.project.background.is_some() && self.covers(&l)),
            Source::Part(p) => {
                let l = p.scene.loaded();
                !p.is_gone() && l.is_some_and(|l| l.project.background.is_some() && self.covers(&l))
            }
            _ => false,
        };
        opaque
            && self.with_paper(s.strip)
            && s.alpha >= 1.0
            && s.strip.blend == BlendMode::Normal
            && self.fills(&s.strip.view.at(s.n as i32))
    }

    /// What is seen, the lowest first.
    fn rows(&self) -> Vec<Row<'a>> {
        let mut rows = rows(self.cut, self.frame);
        if let Some(i) = rows.iter().rposition(|r| self.hides(r)) {
            rows.drain(..i);
        }
        rows
    }

    /// The strip that all of this is about, see [`Cut::pieces`].
    pub(super) fn main(&self) -> Option<u64> {
        let of = |s: &Shown| s.strip.id;
        match self.rows().into_iter().next()? {
            Row::One(s) => Some(of(&s)),
            Row::Two(a, Some(b), _) if self.frame >= b.strip.start || a.is_none() => Some(of(&b)),
            Row::Two(a, _, _) => a.as_ref().map(of),
        }
    }

    /// The shot and the frame of it that a strip shows. After its end the last
    /// one stays.
    fn shot(&self, s: &Shown) -> Option<(&'a Arc<crate::Shot>, u32)> {
        let Source::Shot(id) = s.strip.source else { return None };
        let shot = self.project.shot_by_id(id)?;
        Some((shot, s.strip.source_frame(s.n).clamp(0, shot.len() as i64 - 1) as u32))
    }

    fn scene(&self, s: &Shown, zoom: f32) -> Option<Scene<'a>> {
        let (shot, frame) = self.shot(s)?;
        // A camera that is far away can show more than the pixels of the
        // project when it is looked at closely.
        let most = (1.0 / shot.camera.at(frame as i32).zoom).clamp(1.0, 2.0).max(self.scale);
        let scale = (self.scale * step(zoom)).min(most);
        let (paper, looks) = (self.with_paper(s.strip), self.looks(s.strip));
        let scene = Scene::new(self.project, shot, frame);
        Some(Scene { scale, paper, looks, cancel: self.cancel, memo: self.memo, ..scene })
    }

    /// A scene has the shape of the film, with no bars beside it.
    fn covers(&self, l: &Loaded) -> bool {
        l.project.width as u64 * self.project.height as u64 == l.project.height as u64 * self.project.width as u64
    }

    fn inside(&self, s: &Shown) -> Option<Inside> {
        let scene = s.strip.source.scene()?.loaded()?;
        // Not the same frame for all of a second if it has fewer of them.
        let rate = scene.project.fps as f64 / self.project.fps as f64;
        let at = s.strip.position(s.n as f64) * rate;
        let back = s.strip.speed < 0.0;
        if let Source::Part(p) = &s.strip.source {
            let (cut, frame) = p.frame(&scene, at, back)?;
            return Some(Inside { scene, cut, frame });
        }
        let frame = if back { (at - 1e-4).ceil() - 1.0 } else { (at + 1e-4).floor() };
        let frame = frame.clamp(0.0, scene.cut.len().max(1) as f64 - 1.0) as u32;
        Some(Inside { cut: scene.cut.clone(), scene, frame })
    }

    /// That frame as a picture of its own, as large as it is seen here but not
    /// larger than it is.
    fn moment<'b>(&'b self, s: &Shown, inside: &'b Inside, zoom: f32) -> Moment<'b> {
        let p = &*inside.scene.project;
        let fit = (self.project.width as f32 / p.width as f32).min(self.project.height as f32 / p.height as f32);
        let paper = self.with_paper(s.strip);
        Moment {
            scale: (self.scale * fit * step(zoom)).min(if zoom > 1.0 { 2.0 } else { 1.0 }),
            paper,
            looks: self.looks(s.strip),
            black: paper && p.background.is_some(),
            full: self.full,
            cancel: self.cancel,
            memo: self.memo,
            ..Moment::new(p, &inside.cut, inside.frame)
        }
    }

    fn movie_frame(&self, s: &Shown) -> u32 {
        s.strip.source_frame(s.n).max(0) as u32
    }

    fn hash_shown(&self, s: &Shown, h: &mut DefaultHasher) {
        let pose = s.strip.view.at(s.n as i32);
        ([pose.x, pose.y, pose.zoom, pose.turn, s.alpha].map(f32::to_bits), s.strip.blend).hash(h);
        match &s.strip.source {
            Source::Shot(_) => self.scene(s, pose.zoom).map(|s| comp::stamp(&s)).hash(h),
            Source::Picture(f) => (1, f.id).hash(h),
            Source::Movie(m) => {
                let frame = self.movie_frame(s).min(m.frames(self.project.fps) - 1);
                (2, m.id, frame, m.is_ready(frame)).hash(h)
            }
            Source::Title(t) => (3, title_key(t)).hash(h),
            Source::Linked(_) | Source::Part(_) => {
                let id = s.strip.source.scene().map(|l| l.id);
                let inside = self.inside(s);
                (4, id, inside.map(|i| self.moment(s, &i, pose.zoom).stamp())).hash(h)
            }
            Source::Sound(_) => {}
        }
    }

    /// A number that is the same for moments with the same picture. It takes
    /// next to no time to work out.
    pub fn stamp(&self) -> u64 {
        let mut h = DefaultHasher::new();
        (self.size(), self.paper, self.black, self.full, self.project.width, self.project.height).hash(&mut h);
        for row in self.rows() {
            match row {
                Row::One(s) => self.hash_shown(&s, &mut h),
                Row::Two(a, b, k) => {
                    k.to_bits().hash(&mut h);
                    for s in [a, b] {
                        s.is_some().hash(&mut h);
                        s.iter().for_each(|s| self.hash_shown(s, &mut h));
                    }
                }
            }
        }
        h.finish()
    }

    /// A movie or a scene that is seen is still being prepared.
    pub fn waits(&self) -> bool {
        let one = |s: &Shown| match &s.strip.source {
            Source::Movie(m) => {
                !self.full && !m.is_ready(self.movie_frame(s)) && m.progress() != super::movie::Progress::Failed
            }
            Source::Linked(_) | Source::Part(_) => {
                s.strip.source.scene().is_some_and(|l| l.is_waiting())
                    || self.inside(s).is_some_and(|i| self.moment(s, &i, 1.0).waits())
            }
            _ => false,
        };
        self.rows().iter().any(|r| match r {
            Row::One(s) => one(s),
            Row::Two(a, b, _) => [a, b].into_iter().flatten().any(one),
        })
    }

    /// Something that may have been made before.
    fn known(&self, key: impl Hash, make: impl FnOnce() -> Pic) -> Arc<Pic> {
        let mut h = DefaultHasher::new();
        ("film", key).hash(&mut h);
        let key = h.finish();
        if let Some(p) = self.memo.and_then(|m| m.lock().unwrap().get(key)) {
            return p;
        }
        let p = Arc::new(make());
        if let Some(m) = self.memo {
            m.lock().unwrap().put(key, p.clone());
        }
        p
    }

    /// A picture of any size, fitted into the frame and seen through `pose`.
    fn fitted(&self, px: &Decoded, key: Option<u64>, pose: &Pose) -> Pic {
        let (w, h) = (px.0 as f32, px.1 as f32);
        let (fw, fh) = (self.project.width as f32, self.project.height as f32);
        let fit = (fw / w).min(fh / h);
        // Large pictures are reduced by half once, not for every frame.
        let shrink = 1.0 / (fit * pose.zoom * self.scale);
        let halves = if shrink >= 2.0 { (shrink.log2() + 1e-3).floor().min(8.0) as u32 } else { 0 };
        let make = || {
            let rect = IRect::from_size(px.0, px.1);
            (0..halves).fold(Pic::from_px(rect, &px.2), |p, _| p.halved(Outside::Frame))
        };
        let base = match key {
            Some(k) => self.known((k, halves), make),
            None => Arc::new(make()),
        };
        let k = (1u32 << halves) as f32;
        let m = Affine::scale(fit * k, fit * k)
            .then(&Affine::translate((fw - w * fit) / 2.0, (fh - h * fit) / 2.0))
            .then(&pose.to_frame(self.project.canvas(), 1.0))
            .then(&self.reduce());
        pic::warp_as(&base, &m, self.rect(), Outside::Frame)
    }

    /// A picture that shows all of `size`, fitted into the frame and seen
    /// through `pose`.
    fn placed(&self, pic: &Pic, of: (u32, u32), size: (u32, u32), pose: &Pose) -> Pic {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let (fw, fh) = (self.project.width as f32, self.project.height as f32);
        let fit = (fw / w).min(fh / h);
        let m = Affine::scale(w / of.0 as f32 * fit, h / of.1 as f32 * fit)
            .then(&Affine::translate((fw - w * fit) / 2.0, (fh - h * fit) / 2.0))
            .then(&pose.to_frame(self.project.canvas(), 1.0))
            .then(&self.reduce());
        pic::warp_as(pic, &m, self.rect(), Outside::Frame)
    }

    /// What a strip shows, without its opacity. None if there is nothing, or
    /// if it was cancelled.
    fn source(&self, s: &Shown) -> Option<Pic> {
        let pose = s.strip.view.at(s.n as i32).sane();
        let plain = pose == Pose::default();
        match &s.strip.source {
            Source::Shot(_) => {
                let scene = self.scene(s, pose.zoom)?;
                if plain {
                    return comp::picture(&scene);
                }
                let pic = match self.memo.filter(|_| s.strip.view.is_keyed()) {
                    None => Arc::new(comp::picture(&scene)?),
                    // The same drawing is often seen for several frames.
                    Some(m) => {
                        let key = comp::stamp(&scene);
                        let known = m.lock().unwrap().get(key);
                        known.or_else(|| {
                            let p = Arc::new(comp::picture(&scene)?);
                            m.lock().unwrap().put(key, p.clone());
                            Some(p)
                        })?
                    }
                };
                let back = scene.reduce().invert().unwrap_or(Affine::IDENTITY);
                let m = back.then(&pose.to_frame(self.project.canvas(), 1.0)).then(&self.reduce());
                Some(pic::warp_as(&pic, &m, self.rect(), Outside::Frame))
            }
            Source::Picture(f) => {
                let px = f.pixels();
                (px.0 > 0).then(|| self.fitted(&px, Some(f.id), &pose))
            }
            Source::Movie(m) => {
                let n = self.movie_frame(s);
                let px = if self.full { m.full(n, self.project.fps)? } else { Arc::new(m.small(n)?) };
                Some(self.fitted(&px, None, &pose))
            }
            Source::Linked(_) | Source::Part(_) => {
                let inside = self.inside(s)?;
                let m = self.moment(s, &inside, pose.zoom);
                let pic = match self.memo.filter(|_| s.strip.view.is_keyed()) {
                    None => Arc::new(m.picture()?),
                    // The same picture is often seen for several frames.
                    Some(memo) => {
                        let key = m.stamp();
                        let known = memo.lock().unwrap().get(key);
                        known.or_else(|| {
                            let p = Arc::new(m.picture()?);
                            memo.lock().unwrap().put(key, p.clone());
                            Some(p)
                        })?
                    }
                };
                if plain && self.covers(&inside.scene) && m.size() == self.size() {
                    return Some(Arc::unwrap_or_clone(pic));
                }
                let p = &inside.scene.project;
                Some(self.placed(&pic, m.size(), (p.width, p.height), &pose))
            }
            Source::Title(t) => {
                // Letters are drawn as large as they are seen.
                let size = |k: f32| (self.project.width as f32 * k, self.project.height as f32 * k);
                let most = 6000.0 / self.project.width.max(self.project.height) as f32;
                let scale = (self.scale * step(pose.zoom)).min(most).max(self.scale);
                let (w, h) =
                    if plain { self.size() } else { (size(scale).0.round() as u32, size(scale).1.round() as u32) };
                let pic = self.known((title_key(t), w, h), || t.draw(w.max(1), h.max(1)));
                if plain {
                    return Some((*pic).clone());
                }
                let back = Affine::scale(self.project.width as f32 / w as f32, self.project.height as f32 / h as f32);
                let m = back.then(&pose.to_frame(self.project.canvas(), 1.0)).then(&self.reduce());
                Some(pic::warp_as(&pic, &m, self.rect(), Outside::Frame))
            }
            Source::Sound(_) => None,
        }
    }

    /// The finished picture. None if it was cancelled.
    pub fn picture(&self) -> Option<Pic> {
        let mut out: Option<Pic> = None;
        let back: Rgba = if self.black { [0.0, 0.0, 0.0, 1.0] } else { CLEAR };
        for row in self.rows() {
            if self.cancelled() {
                return None;
            }
            let hides = self.hides(&row);
            let (pic, alpha, mode) = match &row {
                Row::One(s) => match self.source(s) {
                    Some(p) => (p, s.alpha, s.strip.blend),
                    None => continue,
                },
                Row::Two(a, b, k) => {
                    let of = |s: &Option<Shown>| s.as_ref().and_then(|s| Some((self.source(s)?, s.alpha)));
                    let mode = [b, a].into_iter().flatten().map(|s| s.strip.blend).next().unwrap_or_default();
                    let part = |p: Rgba, k: f32| p.map(|v| v * k);
                    let pic = match (of(a), of(b)) {
                        (Some((a, x)), Some((b, y))) => {
                            let (x, y) = (x * (1.0 - k), y * k);
                            a.with(&b, |a, b| std::array::from_fn(|i| a[i] * x + b[i] * y))
                        }
                        (Some((a, x)), None) => a.map(|p| part(p, x * (1.0 - k))),
                        (None, Some((b, y))) => b.map(|p| part(p, y * k)),
                        (None, None) => continue,
                    };
                    (pic, 1.0, mode)
                }
            };
            out = Some(if hides {
                pic
            } else {
                let below = out.unwrap_or_else(|| Pic::filled(self.rect(), back));
                below.with(&pic, |d, s| {
                    let s = s.map(|v| v * alpha);
                    match mode {
                        _ if s[3] <= 0.0 && s[0] <= 0.0 && s[1] <= 0.0 && s[2] <= 0.0 => d,
                        BlendMode::Normal => std::array::from_fn(|i| s[i] + d[i] * (1.0 - s[3])),
                        mode => blend::over(d, s, mode, false),
                    }
                })
            });
        }
        if self.cancelled() {
            return None;
        }
        Some(out.unwrap_or_else(|| Pic::filled(self.rect(), back)))
    }

    /// The same in the size of the project, the way it is exported.
    fn exact(&self) -> Vec<Px> {
        let rows = self.rows();
        let as_it_is = |row: &Row, s: &Shown| self.hides(row) && s.strip.view.at(s.n as i32) == Pose::default();
        if let [row @ Row::One(s)] = &rows[..] {
            if as_it_is(row, s) {
                // A shot gives exactly the picture that exporting the shot gives.
                if let Some((shot, frame)) = self.shot(s) {
                    return comp::final_px_with(self.project, shot, frame, self.paper, self.looks(s.strip));
                }
                // And so does a scene of the same size.
                if let Some(i) = self.inside(s) {
                    let p = &i.scene.project;
                    if (p.width, p.height) == (self.project.width, self.project.height) {
                        return self.moment(s, &i, 1.0).exact();
                    }
                }
            }
        }
        self.picture().expect("nobody can cancel it").to_px()
    }
}

fn title_key(t: &super::Title) -> u64 {
    let mut h = DefaultHasher::new();
    (&t.text, &t.font, &t.style, t.colour, t.align, t.shadow, t.card).hash(&mut h);
    [t.size, t.line, t.track, t.x, t.y].map(f32::to_bits).hash(&mut h);
    h.finish()
}

/// A frame of the film in the size of the project, the way it is exported.
pub fn final_px(project: &Project, cut: &Cut, frame: u32, paper: bool) -> Vec<Px> {
    Moment { paper, black: paper, full: true, ..Moment::new(project, cut, frame) }.exact()
}
