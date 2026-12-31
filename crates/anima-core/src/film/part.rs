//! One clip of a scene on its own. When a scene is broken up, each clip of its
//! film becomes one in ours. It still shows the scene and changes with it, but
//! it can be moved, trimmed and thrown away like any other.
//!
//! Which clip it is does not go by its place, because that changes on both
//! sides, but by the key of its shot. A position in it is one in that shot. So
//! whatever anybody does to the timing of the scene, the same drawing stays
//! under the same frame of our film.

use super::{Cut, Edge, Linked, Loaded, Moment, Place, Source, Strip};
use crate::comp::Looks;
use crate::doc::{new_id, Project, MAX_FRAME};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

/// Names a clip in the film of a scene.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Which {
    /// The key of its shot, or for other things a number made from what they
    /// are.
    pub key: u64,
    /// 0 for the first one with this key, 1 for the second one.
    #[serde(default)]
    pub nth: u32,
    pub name: String,
}

impl PartialEq for Which {
    fn eq(&self, o: &Which) -> bool {
        (self.key, self.nth) == (o.key, o.nth)
    }
}

/// A clip in the film of a scene.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Piece {
    pub which: Which,
    /// Where it is in the film of the scene, in frames of that.
    pub at: u32,
    pub len: u32,
    /// The frame of its shot that it begins with, and how many of those go by
    /// in each frame of the scene.
    pub from: f64,
    pub speed: f64,
    /// How many there are in the shot. Without that it goes on forever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<f64>,
}

impl Piece {
    pub fn end(&self) -> u32 {
        self.at + self.len
    }

    /// Where a frame of its shot is in the film of the scene.
    pub fn place(&self, own: f64) -> f64 {
        self.at as f64 + (own - self.from) / self.speed
    }

    /// The frame of its shot that is seen at a place in the film of the scene.
    pub fn own(&self, at: f64) -> f64 {
        self.from + (at - self.at as f64) * self.speed
    }

    /// Finds the one that is meant. If its shot was made anew, one that is
    /// called the same will do.
    pub fn index(list: &[Piece], w: &Which) -> Option<usize> {
        let same = |p: &Piece| p.which.nth == w.nth && !w.name.is_empty() && p.which.name == w.name;
        list.iter().position(|p| p.which == *w).or_else(|| list.iter().position(same))
    }
    pub fn find<'a>(list: &'a [Piece], w: &Which) -> Option<&'a Piece> {
        Self::index(list, w).map(|i| &list[i])
    }
}

/// A clip of the film of a scene, without the rest of it.
#[derive(Clone, Debug)]
pub(super) struct Alone {
    /// All that there is of it, also what the film of the scene leaves out,
    /// and then its last picture for as long as anybody wants.
    pub cut: Arc<Cut>,
    /// The frame of the shot at the start of that, and how many go by in each.
    pub from: f64,
    pub speed: f64,
    /// The strip that it is in the film of the scene.
    pub strip: Option<u64>,
}

/// What is heard of a clip of a scene.
pub(crate) struct Heard {
    pub cut: Arc<Cut>,
    /// The second of it at the start, and how fast it runs.
    pub begin: f64,
    pub speed: f64,
    /// The seconds of it that belong to the clip.
    pub heard: Range<f64>,
}

/// Something of a scene that the film shows.
#[derive(Clone, Debug)]
pub struct Part {
    pub scene: Arc<Linked>,
    pub which: Which,
    /// What it is called: the scene and the shot.
    pub label: String,
}

impl PartialEq for Part {
    fn eq(&self, o: &Part) -> bool {
        self.scene.id == o.scene.id && self.which == o.which
    }
}

/// A scene that was broken up.
#[derive(Clone, Debug)]
pub struct Apart {
    pub scene: Arc<Linked>,
    /// What there was in it. What is not in the film any more was thrown away
    /// by whoever edits it, and what is not in here is new in the scene. Shared,
    /// as the film is copied at every step.
    pub known: Arc<Vec<Which>>,
}

impl PartialEq for Apart {
    fn eq(&self, o: &Apart) -> bool {
        self.scene.id == o.scene.id && self.known == o.known
    }
}

/// The same number in every version of the program.
pub(crate) fn key_of(kind: &str, name: &str) -> u64 {
    let mix = |h: u64, b: &u8| (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3);
    kind.as_bytes().iter().chain(&[0]).chain(name.as_bytes()).fold(0xcbf2_9ce4_8422_2325, mix).max(1)
}

/// What a piece is called where nothing is seen.
pub const BLACK: &str = "Black";

impl Part {
    pub fn new(scene: Arc<Linked>, which: Which) -> Part {
        Part { label: format!("{} · {}", scene.name, which.name), scene, which }
    }

    /// What is known of it, if it is in the film of its scene.
    pub fn piece(&self) -> Option<Piece> {
        let pieces = self.scene.extent().pieces;
        self.index(&pieces, self.scene.loaded().as_ref()).map(|i| pieces[i].clone())
    }

    /// Another one that is called the same will do, but not while its own shot
    /// is still drawn and only left out there.
    fn index(&self, pieces: &[Piece], scene: Option<&Loaded>) -> Option<usize> {
        let own = pieces.iter().position(|p| p.which == self.which);
        let drawn = || scene.is_some_and(|l| l.spare.contains_key(&self.which.key));
        own.or_else(|| if drawn() { None } else { Piece::index(pieces, &self.which) })
    }

    /// How many frames there are of its shot, or `None` if there are always
    /// more.
    pub(super) fn available(&self) -> Option<f64> {
        match self.piece() {
            Some(p) => p.all,
            None => self.shot(&self.scene.loaded()?).map(|s| s.len() as f64),
        }
    }

    fn shot<'a>(&self, scene: &'a Loaded) -> Option<&'a Arc<crate::Shot>> {
        scene.project.shots.iter().find(|s| s.key == self.which.key)
    }

    /// Where it is seen, and what is seen there. `own` is a frame of its shot,
    /// `back` if it runs backwards.
    pub(super) fn frame(&self, scene: &Loaded, own: f64, back: bool) -> Option<(Arc<Cut>, u32)> {
        let i = self.index(&scene.pieces, Some(scene));
        let whole = |t: f64, back: bool| if back { (t - 1e-4).ceil() - 1.0 } else { (t + 1e-4).floor() };
        if let Some(p) = i.map(|i| &scene.pieces[i]) {
            let (first, last) = (p.at as f64, p.end() as f64 - 1.0);
            let t = whole(p.place(own), back != (p.speed < 0.0));
            if (first..=last).contains(&t) {
                return Some((scene.cut.clone(), t as u32));
            }
        }
        let alone = match i {
            Some(i) => &scene.alone[i],
            // It is not in the film of the scene any more, but still drawn.
            None => scene.spare.get(&self.which.key)?,
        };
        // The scene leaves out what is seen here. After the last drawing that one
        // stays.
        let t = whole((own - alone.from) / alone.speed, back != (alone.speed < 0.0));
        Some((alone.cut.clone(), t.clamp(0.0, MAX_FRAME as f64 - 1.0) as u32))
    }

    /// What is heard of it if it runs from its frame `own` on, `speed` of them
    /// per frame of the scene.
    pub(crate) fn heard(&self, scene: &Loaded, own: f64, speed: f64) -> Vec<Heard> {
        let fps = scene.project.fps.max(1.0) as f64;
        let alone = |a: &Alone, heard: Range<f64>| Heard {
            cut: a.cut.clone(),
            begin: (own - a.from) / a.speed / fps,
            speed: speed / a.speed,
            heard: (heard.start - a.from) / a.speed / fps..(heard.end - a.from) / a.speed / fps,
        };
        let Some(i) = self.index(&scene.pieces, Some(scene)) else {
            let Some((shot, a)) = self.shot(scene).zip(scene.spare.get(&self.which.key)) else { return Vec::new() };
            return vec![alone(a, 0.0..shot.len() as f64)];
        };
        let p = &scene.pieces[i];
        let mut out = vec![Heard {
            cut: scene.cut.clone(),
            begin: p.place(own) / fps,
            speed: speed / p.speed,
            heard: p.at as f64 / fps..p.end() as f64 / fps,
        }];
        if let Some(all) = p.all {
            let (a, b) = (p.own(p.at as f64), p.own(p.end() as f64));
            let (low, high) = (a.min(b), a.max(b));
            let rest = [0.0..low, high..all].into_iter().filter(|r| r.end - r.start > 1e-3);
            out.extend(rest.map(|r| alone(&scene.alone[i], r)));
        }
        out
    }

    /// Nobody can see it any more: it is not in the scene.
    pub fn is_gone(&self) -> bool {
        self.piece().is_none() && self.scene.loaded().is_some_and(|l| self.shot(&l).is_none())
    }
}

impl Strip {
    /// What a clip of a scene is called there now, if that is something else.
    fn new_name(&self) -> Option<Which> {
        let Source::Part(p) = &self.source else { return None };
        let now = p.piece()?.which;
        (now != p.which || now.name != p.which.name).then_some(now)
    }

    /// It was trimmed, but now the scene has it the same way.
    pub(super) fn agrees(&self, p: &Project) -> bool {
        let same = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let fits = |(from, len, speed)| same(from, self.from) && len == self.len && same(speed, self.speed);
        !self.whole && matches!(self.source, Source::Part(_)) && self.whole_of(p).is_some_and(fits)
    }
}

impl Alone {
    pub(super) fn of(strip: Strip, from: f64, speed: f64) -> Alone {
        let strip = Strip { len: MAX_FRAME, ..strip };
        let mut cut = Cut { audio: Vec::new(), ..Cut::new("") };
        cut.video[0].strips.push(Arc::new(strip));
        Alone { strip: None, cut: Arc::new(cut), from, speed }
    }

    fn new(p: &Project, s: Option<&Strip>) -> Alone {
        let Some(s) = s else {
            return Alone { strip: None, cut: Arc::new(Cut::new("")), from: 0.0, speed: 1.0 };
        };
        let mut all = Strip { start: 0, dissolve: 0, fade: [0; 2], whole: false, link: None, on: true, ..s.clone() };
        if s.available(p).is_some() && s.speed != 0.0 {
            // Far enough to the right that it has room to grow.
            all.start = MAX_FRAME;
            let before = all.room(p, Edge::Start).start;
            all.move_start(before);
            all.start = 0;
            let (from, speed) = (all.from, all.speed);
            return Alone { strip: Some(s.id), ..Alone::of(all, from, speed) };
        }
        Alone { strip: Some(s.id), ..Alone::of(all, 0.0, 1.0) }
    }
}

impl Cut {
    /// The strip that a moment is about: the one that hides what is below it,
    /// or else the lowest.
    pub(super) fn main_at(&self, p: &Project, frame: u32) -> Option<&Arc<Strip>> {
        let id = Moment::new(p, self, frame).main()?;
        self.strip(id)
    }

    /// The film as one clip after the other. What lies on top of them, and the
    /// sound, goes along with whatever it is at the same time as.
    pub(super) fn pieces(&self, p: &Project) -> Vec<(Piece, Alone)> {
        let all = self.range();
        let mut edges: Vec<u32> = self.video.iter().flat_map(|t| &t.strips).flat_map(|s| [s.start, s.end()]).collect();
        edges.retain(|e| all.start < *e && *e < all.end);
        edges.extend([all.start, all.end]);
        edges.sort_unstable();
        edges.dedup();
        let mut runs: Vec<(Option<&Arc<Strip>>, Range<u32>)> = Vec::new();
        // Cut in two, but nothing is left out: that is one clip for everybody
        // else.
        let goes_on = |a: Option<&Arc<Strip>>, b: Option<&Arc<Strip>>| {
            let (Some(a), Some(b)) = (a, b) else { return false };
            let same = a.source == b.source && a.speed == b.speed && a.speed != 0.0 && a.end() == b.start;
            same && (a.position(a.len as f64) - b.from).abs() < 1e-3
        };
        for (a, b) in edges.iter().zip(&edges[1..]) {
            let main = self.main_at(p, a + (b - a) / 2);
            match runs.last_mut().filter(|r| r.0.map(|s| s.id) == main.map(|s| s.id) || goes_on(r.0, main)) {
                Some(r) => r.1.end = *b,
                None => runs.push((main, *a..*b)),
            }
        }
        let mut seen: HashMap<u64, u32> = HashMap::new();
        let piece = |(s, r): (Option<&Arc<Strip>>, Range<u32>)| {
            let name = s.map_or(BLACK, |s| s.title(p)).to_owned();
            let key = match s.map(|s| &s.source) {
                Some(Source::Shot(id)) => p.shot_by_id(*id).map_or(1, |s| s.key),
                Some(Source::Sound(_)) | None => key_of("black", ""),
                Some(Source::Picture(f)) => key_of("picture", &f.name),
                Some(Source::Movie(m)) => key_of("movie", &m.name),
                Some(Source::Linked(l)) => key_of("scene", &l.name),
                Some(Source::Part(o)) => key_of(&o.scene.name, &format!("{} {}", o.which.key, o.which.nth)),
                Some(Source::Title(t)) => key_of("title", &t.text),
            };
            let nth = seen.entry(key).or_insert(0);
            *nth += 1;
            let which = Which { key, nth: *nth - 1, name };
            let before = s.map_or(0, |s| r.start - s.start.min(r.start)) as f64;
            let (from, speed, all) = match s {
                Some(s) if s.speed != 0.0 && s.available(p).is_some() => {
                    (s.position(before), s.speed, s.available(p).map(|a| a.end))
                }
                _ => (before, 1.0, None),
            };
            let piece = Piece { which, at: r.start, len: r.end - r.start, from, speed, all };
            let mut alone = Alone::new(p, s.map(|s| &**s));
            if let Some((at, _)) = s.and_then(|s| self.find(s.id)).filter(|_| self.is_mixed()) {
                // It sounds as it does in the film.
                let cut = Arc::make_mut(&mut alone.cut);
                (cut.groups, cut.video[0].sound) = (self.groups.clone(), self.track(at).sound.clone());
            }
            (piece, alone)
        };
        runs.into_iter().map(piece).collect()
    }

    /// Clips of scenes go by the names they have there now. Those that both
    /// sides have cut the same way go along with the scene from then on.
    pub(super) fn follow_parts(&mut self, p: &Project) {
        self.correct();
        self.find_pieces(p);
        let mut new = Vec::new();
        for s in self.tracks_mut().flat_map(|t| &mut t.strips) {
            if let (Some(which), Source::Part(part)) = (s.new_name(), &s.source) {
                let scene = part.scene.clone();
                Arc::make_mut(s).source = Source::Part(Arc::new(Part::new(scene.clone(), which.clone())));
                new.push((scene, which));
            }
            if s.agrees(p) {
                Arc::make_mut(s).whole = true;
            }
        }
        new.into_iter().for_each(|(scene, which)| self.know(&scene, [which]));
    }

    /// Titles and pictures go by what is in them. If somebody has corrected one,
    /// what stands in its place now is the same clip. Returns those: the scene,
    /// what it was, and what it is.
    pub(super) fn corrected(&self) -> Vec<(Arc<Linked>, Which, Which)> {
        let mut out = Vec::new();
        for a in &self.apart {
            let Some(scene) = a.scene.loaded() else { continue };
            let there = |w: &Which| scene.pieces.iter().position(|p| p.which == *w);
            let other = |w: &Which| w.name != BLACK && !scene.spare.contains_key(&w.key);
            for (i, w) in a.known.iter().enumerate().filter(|(_, w)| other(w) && there(w).is_none()) {
                // If its neighbours are still there, there is one between them.
                let from = i.checked_sub(1).map_or(Some(0), |i| Some(there(&a.known[i])? + 1));
                let to = a.known.get(i + 1).map_or(Some(scene.pieces.len()), there);
                let Some((from, to)) = from.zip(to) else { continue };
                if let Some([new]) = scene.pieces.get(from..to) {
                    if other(&new.which) && !a.known.contains(&new.which) {
                        out.push((a.scene.clone(), w.clone(), new.which.clone()));
                    }
                }
            }
        }
        out
    }

    fn correct(&mut self) {
        for (scene, old, new) in self.corrected() {
            let part = Arc::new(Part::new(scene.clone(), new.clone()));
            for s in self.tracks_mut().flat_map(|t| &mut t.strips) {
                if matches!(&s.source, Source::Part(o) if o.scene.id == scene.id && o.which == old) {
                    Arc::make_mut(s).source = Source::Part(part.clone());
                }
            }
            let known =
                self.apart.iter_mut().filter(|a| a.scene.id == scene.id).flat_map(|a| Arc::make_mut(&mut a.known));
            known.filter(|w| **w == old).for_each(|w| *w = new.clone());
        }
    }

    /// A shot that is seen in several pieces: which of them is the first one may
    /// be another one now, so each strip gets the one that has its frames.
    fn find_pieces(&mut self, p: &Project) {
        struct Use {
            id: u64,
            part: Arc<Part>,
            /// Frames of its shot that are seen in it.
            own: Range<f64>,
            /// The same with the clips that go on from it or that it goes on from.
            used: Range<f64>,
            speed: f64,
            whole: bool,
        }
        let mut all: Vec<Use> = Vec::new();
        // Those that go on as if nobody had cut them in two are one for the scene.
        let mut runs: Vec<usize> = Vec::new();
        let mut last: Option<(Place, &Arc<Strip>)> = None;
        for (at, s) in self.strips() {
            let Source::Part(o) = &s.source else { continue };
            let goes_on = last.is_some_and(|(place, l)| {
                let same =
                    matches!(&l.source, Source::Part(b) if b.scene.id == o.scene.id && b.which.key == o.which.key);
                let on = place == at && l.end() == s.start && l.speed == s.speed && s.speed != 0.0;
                same && on && (l.position(l.len as f64) - s.from).abs() < 1e-3
            });
            last = Some((at, s));
            let (r, rate) = (s.used(), o.scene.extent().rate(p.fps));
            let own = r.start * rate..r.end * rate;
            let mut used = own.clone();
            let run = if goes_on { runs[runs.len() - 1] } else { all.len() };
            if goes_on {
                used = all[run].used.start.min(used.start)..all[run].used.end.max(used.end);
                all[run..].iter_mut().for_each(|u| u.used = used.clone());
            }
            runs.push(run);
            all.push(Use { id: s.id, part: o.clone(), own, used, speed: s.speed, whole: s.whole });
        }
        let mut uses: HashMap<(u64, u64), u32> = HashMap::new();
        all.iter().for_each(|u| *uses.entry((u.part.scene.id, u.part.which.key)).or_default() += 1);
        let mut found: Vec<Option<Which>> = vec![None; all.len()];
        for (i, u) in all.iter().enumerate() {
            let (which, scene) = (&u.part.which, &u.part.scene);
            let pieces = scene.extent().pieces;
            let same: Vec<&Piece> = pieces.iter().filter(|p| p.which.key == which.key).collect();
            let only = same.len() == 1 && uses[&(scene.id, which.key)] == 1;
            if same.is_empty() || only && same[0].which == *which {
                continue;
            }
            let shared = |p: &Piece, r: &Range<f64>| {
                let (a, b) = (p.from, p.from + p.len as f64 * p.speed);
                r.end.min(a.max(b)) - r.start.max(a.min(b))
            };
            // In slow motion a clip may have less than one frame.
            let sizes = |p: &Piece| [(p.len as f64 * p.speed).abs(), u.used.end - u.used.start];
            let has = |p: &Piece| sizes(p).iter().all(|n| shared(p, &u.used) > 0.5f64.min(n * 0.6));
            let exact = |p: &Piece| sizes(p).iter().all(|n| n - shared(p, &u.used) < 0.5f64.min(n * 0.4));
            // It goes on being the same one if that was trimmed there. But not if
            // another one is just what this one was.
            let own = same.iter().find(|p| p.which == *which && has(p));
            let moved = |own: &Piece| !exact(own) && same.iter().any(|p| exact(p) && p.speed == u.speed);
            if u.whole && own.is_some_and(|p| !moved(p)) {
                found[i] = Some(which.clone());
                continue;
            }
            // If there are several just as good, one with the same frames and no
            // more, then one that is as fast, for one that is faster leaves out
            // drawings, and then its own one.
            let bonus = |yes: bool, by: f64| if yes { by } else { 0.0 };
            let of = |p: &Piece| {
                let more = bonus(exact(p), 0.04) + bonus(p.speed == u.speed, 0.02) + bonus(p.which == *which, 0.01);
                shared(p, &u.used) + more
            };
            let best = same.iter().max_by(|a, b| of(a).total_cmp(&of(b))).filter(|p| has(p));
            if let Some(best) = best {
                found[i] = Some(best.which.clone());
                if best.which != *which {
                    let part = Source::Part(Arc::new(Part::new(scene.clone(), best.which.clone())));
                    self.strip_mut(u.id).into_iter().for_each(|s| s.source = part.clone());
                    self.know(scene, [best.which.clone()]);
                }
                continue;
            }
            // Somebody else has the piece that goes by its number now.
            let taken = |o: &Use| {
                let own = |p: &&Piece| p.which == *which && shared(p, &o.used) > 0.5;
                o.id != u.id && o.part.scene.id == scene.id && same.iter().any(own)
            };
            if u.whole && all.iter().any(taken) {
                self.strip_mut(u.id).into_iter().for_each(|s| s.whole = false);
            }
        }
        // Those that were apart are one there now, because nothing is between them
        // any more. Each of them is only a part of that.
        let mut same: HashMap<(u64, u64, u32), Vec<usize>> = HashMap::new();
        let name = |i: usize| found[i].as_ref().map(|w| (all[i].part.scene.id, w.key, w.nth));
        (0..all.len()).for_each(|i| same.entry(name(i).unwrap_or_default()).or_default().push(i));
        for (i, u) in all.iter().enumerate().filter(|(_, u)| u.whole) {
            let Some(which) = &found[i] else { continue };
            let pieces = u.part.scene.extent().pieces;
            let Some(p) = pieces.iter().find(|p| p.which == *which) else { continue };
            let (a, b) = (p.from, p.from + p.len as f64 * p.speed);
            let (low, high) = (a.min(b), a.max(b));
            if u.own.start < low + 0.5 && u.own.end > high - 0.5 {
                continue;
            }
            let ours = same.get(&(u.part.scene.id, which.key, which.nth));
            let mut used: Vec<&Range<f64>> = ours.into_iter().flatten().map(|k| &all[*k].own).collect();
            used.sort_by(|a, b| a.start.total_cmp(&b.start));
            let end = used.iter().fold(low, |end, r| if r.start < end + 0.5 { end.max(r.end) } else { end });
            if end > high - 0.5 {
                self.strip_mut(u.id).into_iter().for_each(|s| s.whole = false);
            }
        }
    }

    /// What is known of a scene that was broken up.
    pub fn apart(&self, scene: u64) -> Option<&Apart> {
        self.apart.iter().find(|a| a.scene.id == scene)
    }

    /// From now on these clips of a scene are known.
    pub(super) fn know(&mut self, scene: &Arc<Linked>, more: impl IntoIterator<Item = Which>) {
        let i = self.apart.iter().position(|a| a.scene.id == scene.id).unwrap_or_else(|| {
            self.apart.push(Apart { scene: scene.clone(), known: Default::default() });
            self.apart.len() - 1
        });
        for w in more {
            if !self.apart[i].known.contains(&w) {
                Arc::make_mut(&mut self.apart[i].known).push(w);
            }
        }
    }

    /// Breaks up strips that show a scene into one for each clip of it, with
    /// their sounds if those have strips of their own. Returns what there is in
    /// their place.
    pub fn break_up(&mut self, ids: &[u64], fps: f32) -> Vec<u64> {
        let mut made = Vec::new();
        let mut links: HashMap<(u64, usize), u64> = HashMap::new();
        for id in self.linked(ids) {
            let Some((at, i)) = self.find(id).filter(|(at, _)| !self.track(*at).locked) else { continue };
            let s = self.track(at).strips[i].clone();
            let Source::Linked(scene) = &s.source else { continue };
            let mut parts = parts_of(&s, scene, fps);
            if parts.is_empty() {
                continue;
            }
            for (n, part) in &mut parts {
                part.link = s.link.map(|l| *links.entry((l, *n)).or_insert_with(new_id));
                made.push(part.id);
            }
            let parts = parts.into_iter().map(|p| Arc::new(p.1));
            self.track_mut(at).strips.splice(i..=i, parts);
            self.know(scene, scene.extent().pieces.iter().map(|p| p.which.clone()));
        }
        made
    }

    /// Whether a strip shows a clip of this scene.
    fn is_part_of(s: &Strip, scene: u64) -> bool {
        matches!(&s.source, Source::Part(p) if p.scene.id == scene)
    }

    /// The looks that a new clip of a scene comes with: those of its other
    /// clips, if they all have the same.
    pub fn looks_for(&self, source: &Source) -> Looks {
        let Some(scene) = source.scene() else { return Looks::All };
        let same = |s: &&Arc<Strip>| s.source.scene().is_some_and(|l| l.id == scene.id);
        let mut all = self.video.iter().flat_map(|t| &t.strips).filter(same).map(|s| s.looks);
        let first = all.next().unwrap_or_default();
        if all.all(|l| l == first) {
            first
        } else {
            Looks::All
        }
    }

    /// The clips of a scene that was broken up. If the film shows it more than
    /// once, those of each time are together.
    fn times(&self, scene: u64) -> Vec<Vec<u64>> {
        let ours = |s: &&Arc<Strip>| Self::is_part_of(s, scene);
        let mut video: Vec<_> = self.video.iter().flat_map(|t| &t.strips).filter(ours).collect();
        video.sort_by_key(|s| s.start);
        let mut out: Vec<(u32, Vec<&Arc<Strip>>)> = Vec::new();
        for s in video {
            // The same pictures again: that is another time.
            let r = s.used();
            let again = |o: &&Arc<Strip>| {
                let u = o.used();
                o.source == s.source && r.end.min(u.end) - r.start.max(u.start) > 0.5
            };
            match out.last_mut().filter(|t| !t.1.iter().any(again)) {
                Some(t) => t.1.push(s),
                None => out.push((s.start, vec![s])),
            }
        }
        for s in self.audio.iter().flat_map(|t| &t.strips).filter(ours) {
            let tied = |t: &(u32, Vec<&Arc<Strip>>)| s.link.is_some() && t.1.iter().any(|o| o.link == s.link);
            let i = out.iter().position(tied).or_else(|| out.iter().rposition(|t| t.0 <= s.start)).unwrap_or(0);
            out.get_mut(i).into_iter().for_each(|t| t.1.push(s));
        }
        out.into_iter().map(|t| t.1.iter().map(|s| s.id).collect()).collect()
    }

    /// Puts what a scene was broken up into back in one strip, where the first
    /// clip of it is. What was changed about its timing is gone. If the film
    /// shows the scene more than once, only that with one of these clips.
    pub fn put_together(&mut self, p: &Project, scene: &Arc<Linked>, ids: &[u64]) -> Vec<u64> {
        let with = self.linked(ids);
        let mut made = Vec::new();
        for all in self.times(scene.id).into_iter().rev().filter(|t| t.iter().any(|id| with.contains(id))) {
            let first = all.iter().filter_map(|id| self.find(*id)).filter(|(at, _)| at.video);
            let first = first.min_by_key(|(at, i)| (self.track(*at).strips[*i].start, at.track));
            let Some((at, i)) = first.filter(|_| all.iter().all(|i| self.is_free(*i))) else { continue };
            let start = self.track(at).strips[i].start;
            let source = Source::Linked(scene.clone());
            let looks = self.looks_for(&source);
            self.remove(&all, true);
            let strip = Strip { start, looks, ..Strip::all_of(p, &source) };
            made.push(strip.id);
            self.place(vec![(at, strip)], true);
        }
        if !self.strips().any(|(_, s)| Self::is_part_of(s, scene.id)) {
            self.apart.retain(|a| a.scene.id != scene.id);
        }
        made
    }

    /// What is new in a scene since it was broken up.
    pub fn new_parts(&self, scene: &Linked) -> Vec<Which> {
        let Some(apart) = self.apart(scene.id) else { return Vec::new() };
        let shown = |w: &Which| {
            self.strips().any(|(_, s)| match &s.source {
                Source::Part(p) => p.scene.id == scene.id && p.which == *w,
                Source::Linked(l) => l.id == scene.id,
                _ => false,
            })
        };
        let pieces = scene.extent().pieces;
        let new = pieces.iter().map(|p| &p.which).filter(|w| !apart.known.contains(w) && !shown(w));
        // Black is nothing that anybody has to be told about.
        new.filter(|w| w.name != BLACK).cloned().collect()
    }

    /// Puts what is new in a scene where it is there: after the clip that comes
    /// before it. The rest makes room. What belongs on a locked track stays new.
    /// Returns the new strips.
    pub fn add_new_parts(&mut self, p: &Project, scene: &Arc<Linked>) -> Vec<u64> {
        let new = self.new_parts(scene);
        let pieces = scene.extent().pieces;
        let mut made = Vec::new();
        for w in &new {
            let i = pieces.iter().position(|p| p.which == *w).unwrap_or(0);
            let shown = |o: &Piece, last: bool| {
                let same =
                    |s: &Strip| matches!(&s.source, Source::Part(p) if p.scene.id == scene.id && p.which == o.which);
                let all = self.strips().filter(|(at, s)| at.video && same(s)).map(|(at, s)| (at, s.range()));
                let edge = |r: &(Place, Range<u32>)| if last { r.1.end } else { u32::MAX - r.1.start };
                all.max_by_key(edge)
            };
            let before = pieces[..i].iter().rev().find_map(|o| shown(o, true)).map(|(at, r)| (at, r.end));
            let after = || pieces[i + 1..].iter().find_map(|o| shown(o, false)).map(|(at, r)| (at, r.start));
            let (at, start) = before.or_else(after).unwrap_or((Place::video(0), self.len()));
            if self.track(at).locked {
                continue;
            }
            let part = Source::Part(Arc::new(Part::new(scene.clone(), w.clone())));
            let strip = Strip { start, looks: self.looks_for(&part), ..Strip::all_of(p, &part) };
            made.push(strip.id);
            self.place(vec![(at, strip)], true);
            self.know(scene, [w.clone()]);
        }
        made
    }
}

/// A strip that shows a scene as one for each clip of that, with the place each
/// has in the scene. One that shows such a clip already stays as it is.
pub(super) fn parts_of(s: &Strip, scene: &Arc<Linked>, fps: f32) -> Vec<(usize, Strip)> {
    let extent = scene.extent();
    let (pieces, rate) = (&extent.pieces, extent.rate(fps));
    if pieces.is_empty() {
        return Vec::new();
    }
    let edges = pieces.iter().skip(1).map(|p| p.at as f64 / rate);
    let mut cuts: Vec<u32> = match s.speed {
        0.0 => Vec::new(),
        // The first frame that shows what is on the other side.
        v => edges
            .map(|e| ((e - s.from) / v - 1e-4).ceil())
            .filter(|n| *n > 0.0 && *n < s.len as f64)
            .map(|n| n as u32)
            .collect(),
    };
    cuts.sort_unstable();
    cuts.dedup();
    let (mut rest, mut out, mut done) = (s.clone(), Vec::new(), 0);
    for n in cuts {
        let next = rest.split(n - done, &mut Default::default());
        out.push(std::mem::replace(&mut rest, next));
        done = n;
    }
    out.push(rest);
    let part = |mut o: Strip| {
        // What is seen in the middle of it.
        let seen = o.position(((o.len - 1) / 2) as f64) * rate + if s.speed < 0.0 { -1e-3 } else { 1e-3 };
        let i = pieces.iter().rposition(|p| p.at as f64 <= seen).unwrap_or(0);
        let p = &pieces[i];
        let used = o.used();
        let near = |a: f64, b: u32| (a * rate - b as f64).abs() < 0.6 * rate;
        o.whole = s.speed == 1.0 && near(used.start, p.at) && near(used.end, p.end());
        o.from = if o.whole { p.from } else { p.own(o.from * rate) } / rate;
        o.speed = s.speed * p.speed;
        o.name = String::new();
        o.source = Source::Part(Arc::new(Part::new(scene.clone(), p.which.clone())));
        (i, o)
    };
    out.into_iter().map(part).collect()
}

#[cfg(test)]
mod tests {
    use super::super::linked::tests::*;
    use super::super::{Title, Trim};
    use super::*;
    use crate::file;
    use crate::sound::{Audio, Clip, Mix, Sound};

    /// A film with nothing but this scene, broken up.
    fn broken(l: &Arc<Linked>) -> Project {
        let mut p = film(&[l]);
        let id = p.film().video[0].strips[0].id;
        let fps = p.fps;
        assert!(!p.film_mut().break_up(&[id], fps).is_empty());
        p.follow_shots();
        p
    }

    fn change(p: &Project, path: &std::path::Path, film: &mut Project) -> bool {
        save(p, path);
        film.refresh_scenes(None) && film.follow_shots()
    }

    fn names(p: &Project) -> Vec<String> {
        p.film().video[0].strips.iter().map(|s| s.title(p).to_owned()).collect()
    }

    fn id(p: &Project, i: usize) -> u64 {
        p.film().video[0].strips[i].id
    }

    #[test]
    fn a_scene_in_pieces_looks_as_it_did_and_goes_on_changing() {
        let dir = Folder::new("pieces");
        let (path, main) = (dir.at("a.anima"), dir.at("film.anima"));
        let mut s = scene(3, 4);
        s.shots.push(shot("c", 7, 2));
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = broken(&l);
        assert_eq!(
            (lengths(&p), names(&p)),
            (vec![(0, 3), (3, 4), (7, 2)], vec!["a · a".into(), "a · b".into(), "a · c".into()])
        );
        assert!(p.film().strips().all(|(_, s)| s.whole) && !p.follow_shots());
        (0..9).for_each(|f| assert_eq!(px(&p, f), px(&s, f), "{f}"));
        // Another order, and one of them is gone.
        let ids = [id(&p, 0), id(&p, 2)];
        p.film_mut().shift(&ids[..1], 9, (0, 0), true);
        p.film_mut().remove(&ids[1..], true);
        assert_eq!(lengths(&p), [(0, 4), (4, 3)]);
        assert_eq!((px(&p, 0), px(&p, 4)), (px(&s, 3), px(&s, 0)));
        // It is the same after it was saved, also before the scene was read.
        file::save(&p, &main).unwrap();
        let mut back = file::load(&main).unwrap();
        assert!(!back.follow_shots() && lengths(&back) == lengths(&p) && names(&back) == names(&p));
        assert_eq!(back.film().apart[0].known, p.film().apart[0].known);
        back.refresh_scenes(None);
        assert!(!back.follow_shots() && px(&back, 4) == px(&s, 0));
        // A shot that gets longer is longer here, wherever it is by now.
        let longer = shot("a", 0, 5);
        let key = s.shots[0].key;
        s.shots[0] = Arc::new(crate::Shot { key, name: "first".into(), ..(*longer).clone() });
        assert!(change(&s, &path, &mut p));
        assert_eq!((lengths(&p), names(&p)), (vec![(0, 4), (4, 5)], vec!["a · b".into(), "a · first".into()]));
        assert_eq!((px(&p, 0), px(&p, 8)), (px(&s, 5), px(&s, 4)));
        // Another order in the scene changes nothing here.
        s.shots.reverse();
        assert!(!change(&s, &path, &mut p));
        assert_eq!((px(&p, 0), px(&p, 8)), (px(&s, 2), px(&s, 10)));
    }

    #[test]
    fn a_trimmed_piece_stays_on_its_picture() {
        let dir = Folder::new("trimmed");
        let path = dir.at("a.anima");
        let mut s = scene(6, 6);
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = broken(&l);
        let q = p.clone();
        let second = id(&p, 1);
        p.film_mut().trim(&q, second, Edge::Start, 2, Trim::Ripple);
        p.film_mut().trim(&q, second, Edge::End, -1, Trim::Ripple);
        assert_eq!(lengths(&p), [(0, 6), (6, 3)]);
        let drawn = |n: u32| px(&s, 6 + n);
        let all: Vec<_> = (0..6).map(drawn).collect();
        assert!(px(&p, 6) == all[2] && px(&p, 8) == all[4]);
        // The scene leaves out more than we do. What it leaves out can still be
        // seen here.
        let b = s.film().video[0].strips[1].id;
        let r = s.clone();
        s.film_mut().trim(&r, b, Edge::Start, 4, Trim::Ripple);
        change(&s, &path, &mut p);
        assert_eq!(lengths(&p), [(0, 6), (6, 3)]);
        (0..3).for_each(|n| assert!(px(&p, 6 + n) == all[2 + n as usize], "{n}"));
        // Both have it the same way: from now on it goes along again.
        let r = s.clone();
        s.film_mut().trim(&r, b, Edge::Start, -2, Trim::Ripple);
        s.film_mut().trim(&r, b, Edge::End, -1, Trim::Ripple);
        assert!(change(&s, &path, &mut p));
        assert!(p.film().video[0].strips[1].whole && lengths(&p) == [(0, 6), (6, 3)]);
        // Longer than it is drawn, the last picture stays.
        let q = p.clone();
        p.film_mut().trim(&q, second, Edge::End, 4, Trim::Ripple);
        assert_eq!(lengths(&p), [(0, 6), (6, 7)]);
        assert!(px(&p, 9) == all[5] && px(&p, 12) == all[5]);
        // The scene does not show it any more, but it is still there.
        s.film_mut().remove(&[b], true);
        change(&s, &path, &mut p);
        assert!(px(&p, 6) == all[2] && px(&p, 12) == all[5]);
        s.shots.remove(1);
        change(&s, &path, &mut p);
        assert_eq!((lengths(&p), px(&p, 6)[0]), (vec![(0, 6), (6, 7)], [0, 0, 0, 255]));
        assert!(matches!(&p.film().video[0].strips[1].source, Source::Part(o) if o.is_gone()));
        // Made anew under the same name it is found again.
        s.shots.push(shot("b", 6, 6));
        s.cuts.clear();
        change(&s, &path, &mut p);
        assert!(px(&p, 6) == all[2] && p.film().new_parts(&l).is_empty());
    }

    #[test]
    fn what_lies_on_top_goes_along() {
        let dir = Folder::new("top");
        let path = dir.at("a.anima");
        let mut s = scene(6, 6);
        // Another shot over the first one, a title over both, and black.
        s.shots.push(shot("c", 12, 2));
        let title = Source::Title(Arc::new(Title { text: "Hi".into(), ..Title::default() }));
        let cut = s.film_mut();
        let c = cut.video[0].strips[2].id;
        cut.remove(&[c], false);
        let c = Strip { start: 2, ..Strip::all_of(&s, &Source::Shot(s.shots[2].id)) };
        let title = Strip::new(title, 4, 6);
        s.film_mut().place(vec![(Place::video(1), c), (Place::video(2), title)], false);
        let b = s.film().video[0].strips[1].id;
        s.film_mut().shift(&[b], 5, (0, 0), false);
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let extent = l.extent();
        let got: Vec<_> = extent.pieces.iter().map(|p| (&*p.which.name, p.which.nth, p.at, p.len, p.from)).collect();
        let (a, c, more) = (("a", 0, 0, 2, 0.0), ("c", 0, 2, 2, 0.0), ("a", 1, 4, 2, 4.0));
        assert_eq!(got, [a, c, more, ("Hi", 0, 6, 4, 2.0), (BLACK, 0, 10, 1, 0.0), ("b", 0, 11, 6, 0.0)]);
        let p = broken(&l);
        (0..17).for_each(|f| assert_eq!(px(&p, f), px(&s, f), "{f}"));
    }

    #[test]
    fn what_is_new_in_a_scene_is_put_where_it_is_there() {
        let dir = Folder::new("new");
        let path = dir.at("a.anima");
        let mut s = scene(3, 4);
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = broken(&l);
        let last = id(&p, 1);
        p.film_mut().remove(&[last], true);
        s.shots.insert(1, shot("new", 10, 2));
        change(&s, &path, &mut p);
        assert_eq!(lengths(&p), [(0, 3)], "that is up to whoever edits the film");
        let new = p.film().new_parts(&l);
        assert_eq!(new.iter().map(|w| &*w.name).collect::<Vec<_>>(), ["new"], "not what was thrown away");
        let q = p.clone();
        assert_eq!(p.film_mut().add_new_parts(&q, &l).len(), 1);
        assert_eq!((lengths(&p), px(&p, 3)), (vec![(0, 3), (3, 2)], px(&s, 3)));
        assert!(p.film().new_parts(&l).is_empty());
        // And all of it in one again.
        let q = p.clone();
        let first = p.film().video[0].strips[0].id;
        assert_eq!(p.film_mut().put_together(&q, &l, &[first]).len(), 1);
        assert_eq!((lengths(&p), p.film().apart.len()), (vec![(0, 9)], 0));
    }

    #[test]
    fn what_is_new_waits_until_its_track_is_open() {
        let dir = Folder::new("locked");
        let path = dir.at("a.anima");
        let mut s = scene(3, 4);
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = broken(&l);
        s.shots.insert(1, shot("new", 9, 2));
        change(&s, &path, &mut p);
        let q = p.clone();
        let c = p.film_mut();
        c.video[0].locked = true;
        assert!(c.add_new_parts(&q, &l).is_empty() && c.new_parts(&l).len() == 1);
        c.video[0].locked = false;
        assert_eq!((c.add_new_parts(&q, &l).len(), c.new_parts(&l).len()), (1, 0));
        assert_eq!((names(&p)[1].as_str(), lengths(&p)), ("a · new", vec![(0, 3), (3, 2), (5, 4)]));
    }

    #[test]
    fn pieces_at_any_speed_and_frame_rate() {
        let dir = Folder::new("rates");
        let path = dir.at("a.anima");
        for (fps, speed) in [(24.0, -1.0), (24.0, 2.0), (24.0, 0.5), (12.0, 1.0), (48.0, 1.0), (12.0, -1.0)] {
            let mut s = scene(8, 6);
            s.fps = fps;
            let b = s.film().video[0].strips[1].id;
            s.film_mut().set_speed(&[b], if fps == 48.0 { 1.0 } else { -0.5 }, true);
            save(&s, &path);
            let l = Arc::new(Linked::open(&path).unwrap());
            let mut p = film(&[&l]);
            let whole = p.film().video[0].strips[0].clone();
            Arc::make_mut(&mut p.film_mut().video[0].strips[0]).run_at(speed);
            let n = p.film().len();
            let before: Vec<_> = (0..n).map(|f| px(&p, f)).collect();
            let fps = p.fps;
            assert_eq!(p.film_mut().break_up(&[whole.id], fps).len(), 2);
            assert_eq!((p.film().len(), p.film().video[0].strips[0].whole), (n, speed == 1.0));
            (0..n).for_each(|f| assert!(px(&p, f) == before[f as usize], "{fps} {speed}: {f}"));
        }
    }

    #[test]
    fn pieces_sound_like_the_scene() {
        let dir = Folder::new("pieces-sound");
        let (path, voice) = (dir.at("a.anima"), dir.at("voice.wav"));
        let up = (0..4800).map(|i| [(i * 5) as i16; 2]).collect();
        let mut one = Project::new("p", W, H, 24.0);
        one.shots = vec![shot("a", 0, 24), shot("b", 0, 24)];
        one.sounds = vec![Sound::new(Arc::new(Clip::from_audio("up", Audio::new(4800, up))), 0)];
        Mix::film(&one, &one.film()).write_wav(&voice, 0.0, 1.0).unwrap();
        // It goes on from one shot into the next, and the second one has a sound
        // of its own.
        let clip = Arc::new(Clip::read(&voice).unwrap());
        one.sounds = vec![Sound::new(clip.clone(), 12)];
        one.shot_mut(1).sounds = vec![Sound { volume: 0.5, ..Sound::new(clip, 0) }];
        one.film_mut();
        save(&one, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = broken(&l);
        let at = |p: &Project, t: f64| {
            let m = Mix::film(p, &p.film());
            m.prepare();
            let mut out = [[0f32; 2]; 1];
            m.render(t, 48_000, &mut out);
            out[0][0]
        };
        for t in [0.2, 0.55, 0.9, 0.99, 1.01, 1.4, 1.7] {
            assert!((at(&p, t) - at(&one, t)).abs() < 1e-3, "{t}");
        }
        // The other way round, each has what it had.
        let first = id(&p, 0);
        p.film_mut().shift(&[first], 48, (0, 0), true);
        assert_eq!(lengths(&p), [(0, 24), (24, 24)]);
        for t in [0.01, 0.4, 0.7] {
            assert!((at(&p, t) - at(&one, t + 1.0)).abs() < 1e-3, "{t}");
        }
        assert!((at(&p, 1.9) - at(&one, 0.9)).abs() < 1e-3 && at(&p, 1.3) == 0.0);
        // Where the scene leaves something out there is only the shot itself.
        let (b, r) = (one.film().video[0].strips[1].id, one.clone());
        one.film_mut().trim(&r, b, Edge::Start, 12, Trim::Ripple);
        let part = Arc::make_mut(&mut p.film_mut().video[0].strips[0]);
        part.whole = false;
        change(&one, &path, &mut p);
        let alone = {
            let mut q = one.clone();
            (q.cuts, q.sounds) = (Vec::new(), Vec::new());
            q
        };
        assert!((at(&p, 0.3) - at(&alone, 1.3)).abs() < 1e-3 && at(&p, 0.3) > 0.05);
        assert!((at(&p, 0.7) - at(&one, 1.2)).abs() < 1e-3);
        // A sound with a strip of its own is broken up along with its picture.
        let mut p = film(&[&l]);
        let whole = id(&p, 0);
        p.film_mut().detach_sound(whole);
        let fps = p.fps;
        assert_eq!(p.film_mut().break_up(&[whole], fps).len(), 4);
        let cut = p.film();
        let link = |i: usize| (cut.video[0].strips[i].link, cut.audio[0].strips[i].link);
        assert!(link(0).0 == link(0).1 && link(1).0 == link(1).1 && link(0) != link(1) && link(0).0.is_some());
    }

    fn title(text: &str) -> Source {
        Source::Title(Arc::new(Title { text: text.into(), ..Title::default() }))
    }

    #[test]
    fn a_title_that_was_corrected_is_the_same_clip() {
        let dir = Folder::new("typo");
        let path = dir.at("a.anima");
        let mut s = scene(3, 4);
        s.film_mut().video[0].strips.push(Arc::new(Strip::new(title("Teh end"), 7, 5)));
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = broken(&l);
        let old = (*s.film().video[0].strips[2]).clone();
        s.film_mut().video[0].strips[2] = Arc::new(Strip { source: title("The end"), len: 6, ..old });
        assert!(change(&s, &path, &mut p));
        assert_eq!((p.film().len(), p.film().new_parts(&l).len()), (13, 0));
        assert_eq!((names(&p), px(&p, 8)), (names(&broken(&l)), px(&s, 8)));
        assert!(!p.film().draft(&p, &l).is_news() && !p.follow_shots());
    }

    #[test]
    fn cuts_that_change_nothing_are_not_seen() {
        let dir = Folder::new("razor");
        let path = dir.at("a.anima");
        let mut s = scene(6, 4);
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = broken(&l);
        let before = names(&p);
        s.film_mut();
        let first = s.film().video[0].strips[0].id;
        s.film_mut().split_at(Some(&[first]), 2);
        change(&s, &path, &mut p);
        assert_eq!((names(&p), p.film().new_parts(&l).len()), (before, 0));
    }

    #[test]
    fn pieces_are_found_again_when_others_go() {
        let dir = Folder::new("others");
        let path = dir.at("a.anima");
        // The first shot, the second one, and the rest of the first.
        let mut s = scene(6, 4);
        s.film_mut();
        let first = s.film().video[0].strips[0].id;
        let rest = s.film_mut().split_at(Some(&[first]), 2)[0];
        s.film_mut().shift(&[rest], 8, (0, 0), true);
        save(&s, &path);
        let mut p = broken(&Arc::new(Linked::open(&path).unwrap()));
        let before = px(&p, 6);
        s.film_mut().remove(&[first], true);
        change(&s, &path, &mut p);
        assert!(p.film().video[0].strips[2].start == 6 && px(&p, 6) == before);
        // Of two shots with the same name, one is taken out: nothing changes.
        let path = dir.at("b.anima");
        let mut s = Project::new("s", W, H, 24.0);
        s.shots = vec![shot("x", 0, 3), shot("x", 10, 5), shot("y", 20, 2)];
        save(&s, &path);
        let mut p = broken(&Arc::new(Linked::open(&path).unwrap()));
        let before: Vec<_> = (0..10).map(|i| px(&p, i)).collect();
        s.film_mut();
        let one = s.film().video[0].strips[0].id;
        s.film_mut().remove(&[one], true);
        change(&s, &path, &mut p);
        assert_eq!((0..10).map(|i| px(&p, i)).collect::<Vec<_>>(), before);
    }

    #[test]
    fn only_the_clips_of_one_time_are_put_together() {
        let dir = Folder::new("times");
        let path = dir.at("a.anima");
        save(&scene(3, 4), &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = film(&[&l, &l]);
        let ids: Vec<u64> = p.film().strips().map(|s| s.1.id).collect();
        p.film_mut().break_up(&ids, 24.0);
        let all: Vec<_> = (0..14).map(|i| px(&p, i)).collect();
        let q = p.clone();
        let last = p.film().video[0].strips[3].id;
        assert_eq!(p.film_mut().put_together(&q, &l, &[last]).len(), 1);
        let lens = |p: &Project| p.film().video[0].strips.iter().map(|s| s.len).collect::<Vec<_>>();
        assert_eq!((lens(&p), p.film().apart.len()), (vec![3, 4, 7], 1));
        assert_eq!((0..14).map(|i| px(&p, i)).collect::<Vec<_>>(), all);
        let first = p.film().video[0].strips[0].id;
        p.film_mut().put_together(&q, &l, &[first]);
        assert_eq!((lens(&p), p.film().apart.len()), (vec![7, 7], 0));
        // Both at once.
        let mut p = q.clone();
        let ids: Vec<u64> = p.film().strips().map(|s| s.1.id).collect();
        assert_eq!(p.film_mut().put_together(&q, &l, &ids).len(), 2);
        assert_eq!((lens(&p), p.film().apart.len()), (vec![7, 7], 0));
    }
}
