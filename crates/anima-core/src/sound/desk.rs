//! Puts a [`Mix`] together: which sounds of a film go through which channel of
//! its mixer.
//!
//! The groups of a scene go into those of the film that are called the same, and
//! everything else in it goes through the track that its clip is on. What is
//! done to a track or a group in the scene comes along, but not what its master
//! does.

use super::effects::Effect;
use super::engine::{Curve, Listen, Node, Part, Plan, Way};
use super::{level, Clip, Mix, Sound};
use crate::doc::Project;
use crate::film::mixer::Passes;
use crate::film::{Channel, Cut, Group, Place, Source, Strip, Track, MASTER};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

/// How the film of a scene runs in ours: second `x` of ours is second
/// `begin + (x - at) * speed` of the scene.
struct Inner {
    at: f64,
    begin: f64,
    speed: f64,
}

impl Inner {
    fn when(&self, t: f64) -> f64 {
        self.at + (t - self.begin) / self.speed
    }

    fn curve(&self, c: &Curve) -> Curve {
        Curve { from: self.when(c.from), rate: c.rate * self.speed, points: c.points.clone() }
    }
}

/// What is heard in the films of scenes. A scene that was broken up has many
/// clips, and all of them are parts of the same film.
#[derive(Default)]
pub(super) struct Scenes(HashMap<*const Cut, (Arc<Cut>, Arc<Mix>)>);

impl Scenes {
    fn heard(&mut self, p: &Project, cut: &Arc<Cut>) -> Arc<Mix> {
        let key = Arc::as_ptr(cut);
        if !self.0.contains_key(&key) {
            let mix = Arc::new(Desk::film(p, cut, &Stretch::ALL, self));
            self.0.insert(key, (cut.clone(), mix));
        }
        self.0[&key].1.clone()
    }
}

/// Which of the sounds of a film are heard, and when its frame 0 is.
#[derive(Clone)]
pub(super) struct Stretch {
    pub zero: f64,
    pub heard: Range<f64>,
}

impl Stretch {
    pub const ALL: Stretch = Stretch { zero: 0.0, heard: f64::MIN..f64::MAX };

    /// The strips of a track that may be heard then. A dissolve may reach as far
    /// as its neighbours do.
    pub fn strips(&self, t: &Track, fps: f64) -> Range<usize> {
        let (from, to) = ((self.heard.start - self.zero) * fps, (self.heard.end - self.zero) * fps);
        let first = t.strips.partition_point(|s| (s.end() as f64) < from).saturating_sub(1);
        let last = (t.strips.partition_point(|s| (s.start as f64) <= to) + 1).min(t.strips.len());
        first..last
    }
}

/// A track of the film with its place in the mix.
#[derive(Clone, Copy)]
struct Stand<'a> {
    track: &'a Track,
    node: usize,
}

/// The mixer of a film while sounds are put on it.
pub(super) struct Desk<'a> {
    p: &'a Project,
    cut: &'a Cut,
    passes: Passes,
    pub mix: Mix,
    nodes: HashMap<u64, usize>,
    /// Where the channels of scenes begin that have some of their own.
    scenes: HashMap<u64, usize>,
}

/// How much of a channel goes to another one.
fn way(to: usize, amount: f32, main: bool) -> Way {
    Way { to, gain: [amount; 2], curve: None, main }
}

fn hash(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

impl Mix {
    /// The channels of the film itself, and of those that scenes brought along the
    /// ones that anything goes through.
    fn used(&self) -> Vec<bool> {
        let mut used: Vec<bool> = self.nodes.iter().map(|n| n.channel.is_some()).collect();
        self.parts.iter().filter(|_| !self.nodes.is_empty()).for_each(|p| used[p.node] = true);
        let mut next: Vec<usize> = (0..used.len()).filter(|i| used[*i]).collect();
        while let Some(i) = next.pop() {
            let n = &self.nodes[i];
            let heard = n.effects.iter().filter_map(|(_, l)| if let Listen::To(i) = l { Some(*i) } else { None });
            for to in n.ways.iter().map(|w| w.to).chain(heard) {
                if !std::mem::replace(&mut used[to], true) {
                    next.push(to);
                }
            }
        }
        used
    }

    /// Leaves out the other ones.
    fn keep(&mut self, used: &[bool]) {
        // Where each of them is then.
        let new: Vec<usize> = used.iter().scan(0, |n, u| Some(std::mem::replace(n, *n + *u as usize))).collect();
        let mut used = used.iter();
        self.nodes.retain(|_| used.next() == Some(&true));
        for n in &mut self.nodes {
            n.ways.iter_mut().for_each(|w| w.to = new[w.to]);
            for (_, l) in &mut n.effects {
                if let Listen::To(i) = l {
                    *i = new[*i];
                }
            }
        }
        self.parts.iter_mut().for_each(|p| p.node = new[p.node]);
    }
}

impl<'a> Desk<'a> {
    pub fn new(p: &'a Project, cut: &'a Cut) -> Desk<'a> {
        let tracks = cut.tracks().map(|(_, t)| (t.id, &t.sound, None));
        let groups = cut.groups.iter().map(|g| (g.id, &g.channel, Some(g.name.clone())));
        let all: Vec<(u64, &Channel, Option<String>)> =
            std::iter::once((MASTER, &cut.master, None)).chain(tracks).chain(groups).collect();
        let nodes: HashMap<u64, usize> = all.iter().enumerate().map(|(i, c)| (c.0, i)).collect();
        let passes = cut.passes();
        let listen = |e: &Effect| match e.listens {
            None => Listen::Own,
            Some(id) => nodes.get(&id).map_or(Listen::Nothing, |i| Listen::To(*i)),
        };
        let node = |(id, c, group): (u64, &Channel, Option<String>)| {
            let mut ways = Vec::new();
            if id != MASTER {
                let open = |to: u64, amount: f32| if passes.from(id, to) { amount } else { 0.0 };
                let to = c.to.filter(|to| group.is_none() && nodes.contains_key(to)).unwrap_or(MASTER);
                ways.push(way(nodes[&to], open(to, 1.0), true));
                let sends = c.sends.iter().filter(|s| cut.can_send(id, s.to));
                ways.extend(sends.map(|s| way(nodes[&s.to], open(s.to, s.amount), false)));
            }
            let effects = c.effects.iter().map(|e| (e.clone(), listen(e))).collect();
            Node { key: id, channel: Some(id), group, effects, gain: c.gain(), ways }
        };
        let mix = Mix { nodes: all.into_iter().map(node).collect(), ..Mix::default() };
        Desk { p, cut, passes, mix, nodes, scenes: HashMap::new() }
    }

    pub fn film(p: &Project, cut: &Cut, stretch: &Stretch, scenes: &mut Scenes) -> Mix {
        let mut d = Desk::new(p, cut);
        for (at, t) in cut.tracks() {
            let heard = stretch.strips(t, d.fps()).filter(|i| !(at.video && t.strips[*i].silent));
            heard.for_each(|i| d.add_strip(at, i, stretch, scenes));
        }
        d.finish()
    }

    pub fn cut(&self) -> &'a Cut {
        self.cut
    }
    pub fn fps(&self) -> f64 {
        self.p.fps.max(1.0) as f64
    }

    /// The mix, without what nobody hears.
    pub fn finish(self) -> Mix {
        let mut m = self.mix;
        let used = m.used();
        if used.contains(&false) {
            m.keep(&used);
        }
        m.plan = Plan::new(&m.nodes);
        let mut open = vec![false; m.nodes.len()];
        // From the end of the way to its beginning.
        for i in m.plan.order().rev() {
            let n = &m.nodes[i];
            open[i] = n.gain != [0.0; 2] && (i == 0 || n.ways.iter().any(|w| w.is_open() && open[w.to]));
        }
        m.parts.retain(|p| open[p.node] && p.gain != [0.0; 2]);
        m
    }

    /// Whether anything gets from a node to the master.
    fn is_open(&self, node: usize) -> bool {
        let n = &self.mix.nodes[node];
        let on = n.ways.iter().find(|w| w.main);
        node == 0 || n.gain != [0.0; 2] && on.is_some_and(|w| w.is_open() && self.is_open(w.to))
    }

    /// Sounds that are heard all the time, whatever is muted, as they are what
    /// one is working on. They go through the channel of a track if it is open.
    pub fn add_own(&mut self, track: Option<u64>, sounds: &[Sound], offset: i64, from: f64, to: f64) {
        let node = track.filter(|t| self.passes.is_heard(*t)).and_then(|t| self.nodes.get(&t).copied());
        let node = node.filter(|n| self.is_open(*n)).unwrap_or(0);
        self.mix.add(sounds, self.p.fps.max(1.0) as f64, offset, from..to, node);
    }

    /// The `i`th strip of a track.
    pub fn add_strip(&mut self, at: Place, i: usize, stretch: &Stretch, scenes: &mut Scenes) {
        let (track, fps) = (self.cut.track(at), self.p.fps.max(1.0) as f64);
        let s = &track.strips[i];
        let stand = Stand { track, node: self.nodes[&track.id] };
        if !s.on || s.speed == 0.0 || !self.passes.is_heard(track.id) {
            return;
        }
        // Dissolves begin before the strip and end after it.
        let (into, out) = (track.dissolve(i), (i + 1 < track.strips.len()).then(|| track.dissolve(i + 1)).flatten());
        let (first, last) = (into.map_or(s.start, |d| d.0), out.map_or(s.end(), |d| d.0 + d.1));
        let when = |f: u32| stretch.zero + f as f64 / fps;
        let (from, to) = (when(first).max(stretch.heard.start), when(last).min(stretch.heard.end));
        if from >= to {
            return;
        }
        let curve = (s.volume.is_keyed() || s.fade != [0; 2] || into.is_some() || out.is_some()).then(|| {
            // From the last key on it stays as loud as it is, however long.
            let keys = s.volume.keys().last().map_or(0, |k| k.frame.max(0) as u32 + 1);
            let still = (s.fade[1] == 0 && out.is_none()).then(|| s.start + keys.max(s.fade[0]));
            let end = still.map_or(last, |f| f.max(into.map_or(0, |d| d.0 + d.1)).clamp(first, last));
            // Only of the frames that are heard.
            let frame = |t: f64| ((t - stretch.zero) * fps).clamp(0.0, last as f64);
            let first = first.max(frame(from) as u32).min(end);
            let end = end.min(frame(to).ceil() as u32 + 1).max(first);
            let points = (first..=end).map(|f| level(s, f, into, out)).collect();
            Curve { from: when(first), rate: fps, points }
        });
        let gain = if curve.is_some() { 1.0 } else { s.volume.value };
        let at = when(s.start);
        let mut add = |clip: &Arc<Clip>, begin: f64, gain: f32| {
            let (curves, node) = (curve.iter().cloned().collect(), stand.node);
            let part = Part { clip: clip.clone(), at, begin, speed: s.speed, from, to, gain: [gain; 2], curves, node };
            if gain > 0.0 {
                self.mix.parts.push(part);
            }
        };
        match &s.source {
            Source::Sound(c) => add(c, s.from / fps, gain),
            Source::Movie(m) => m.sound.iter().for_each(|c| add(c, s.from / fps, gain)),
            Source::Shot(id) => {
                let sounds = self.p.shot_by_id(*id).map(|s| &s.sounds[..]).unwrap_or(&[]);
                for o in sounds.iter().filter(|o| !o.muted) {
                    add(&o.clip, (s.from - o.start as f64) / fps, gain * o.volume);
                }
            }
            Source::Linked(l) => {
                let Some(l) = l.loaded() else { return };
                let inner = Inner { at, begin: s.from / fps, speed: s.speed };
                let mix = scenes.heard(&l.project, &l.cut);
                self.add_scene(&mix, &inner, from..to, stand, s, gain, &curve);
            }
            Source::Part(o) => {
                let Some(l) = o.scene.loaded() else { return };
                // The film of the scene as long as it shows this clip, and only
                // the clip where the scene leaves out what is seen here.
                let own = s.from * l.project.fps.max(1.0) as f64 / fps;
                for r in o.heard(&l, own, s.speed) {
                    let inner = Inner { at, begin: r.begin, speed: r.speed };
                    let ends = [inner.when(r.heard.start), inner.when(r.heard.end)];
                    let (start, end) = (ends[0].min(ends[1]).max(from), ends[0].max(ends[1]).min(to));
                    if start < end {
                        let mix = scenes.heard(&l.project, &r.cut);
                        self.add_scene(&mix, &inner, start..end, stand, s, gain, &curve);
                    }
                }
            }
            Source::Picture(_) | Source::Title(_) => {}
        }
    }

    /// Where something of a scene goes, by the group that it comes out of there,
    /// and how loud it is then.
    fn enter(&self, group: Option<&str>, stand: Stand) -> (usize, [f32; 2]) {
        let same = |g: &&Group| group.is_some_and(|n| Group::is_same(n, &g.name));
        match self.cut.groups.iter().find(same) {
            // The fader of the track counts all the same.
            Some(g) if self.passes.from(stand.track.id, g.id) => (self.nodes[&g.id], stand.track.sound.gain()),
            Some(g) => (self.nodes[&g.id], [0.0; 2]),
            None => (stand.node, [1.0; 2]),
        }
    }

    /// Adds what is heard in a scene during some seconds of our film.
    #[allow(clippy::too_many_arguments)]
    fn add_scene(
        &mut self,
        scene: &Mix,
        inner: &Inner,
        seconds: Range<f64>,
        stand: Stand,
        s: &Strip,
        gain: f32,
        curve: &Option<Curve>,
    ) {
        let simple = scene.nodes.iter().skip(1).all(|n| n.effects.is_empty() && n.ways.len() == 1);
        // Without any effects it makes no difference what comes first, so it is
        // as if the sounds were in our film. Otherwise the scene has its own
        // channels in the mix.
        let first = (!simple).then(|| self.channels(scene, inner, stand, s, gain, curve));
        for part in &scene.parts {
            let ends = [inner.when(part.from), inner.when(part.to)];
            let (from, to) = (ends[0].min(ends[1]).max(seconds.start), ends[0].max(ends[1]).min(seconds.end));
            if from >= to {
                continue;
            }
            let mut curves: Vec<Curve> = part.curves.iter().map(|c| inner.curve(c)).collect();
            let (node, gain) = match first {
                Some(first) => (first + part.node - 1, part.gain),
                None => {
                    curves.extend(curve.clone());
                    let (group, g) = scene.out_of(part.node);
                    let (node, own) = self.enter(group, stand);
                    (node, [0, 1].map(|c| part.gain[c] * g[c] * own[c] * gain))
                }
            };
            if gain == [0.0; 2] {
                continue;
            }
            self.mix.parts.push(Part {
                clip: part.clip.clone(),
                at: inner.at,
                begin: part.begin + (inner.begin - part.at) * part.speed,
                speed: part.speed * inner.speed,
                from,
                to,
                gain,
                curves,
                node,
            });
        }
    }

    /// Makes room for the channels of a scene and returns where they begin. Clips
    /// that go on where another one has ended share them, for a cut in the
    /// picture must not be heard.
    fn channels(
        &mut self,
        scene: &Mix,
        inner: &Inner,
        stand: Stand,
        s: &Strip,
        gain: f32,
        curve: &Option<Curve>,
    ) -> usize {
        // When the scene begins, to a fraction of a sample.
        let zero = (inner.when(0.0) * 1e5).round() as i64;
        let own = (gain != 1.0 || curve.is_some()).then_some(s.id);
        let names: Vec<u64> = scene.nodes.iter().map(|n| n.key).collect();
        let key = hash((names, zero, inner.speed.to_bits(), stand.track.id, own));
        if let Some(first) = self.scenes.get(&key) {
            return *first;
        }
        let first = self.mix.nodes.len();
        self.scenes.insert(key, first);
        for n in &scene.nodes[1..] {
            let ways = n.ways.iter().map(|w| {
                let inside = w.curve.as_ref().map(|c| inner.curve(c));
                if w.to != 0 {
                    return Way { to: first + w.to - 1, curve: inside, ..w.clone() };
                }
                let (to, g) = self.enter(n.group.as_deref(), stand);
                Way { to, gain: [0, 1].map(|c| w.gain[c] * g[c] * gain), curve: curve.clone(), main: true }
            });
            let listen = |l: &Listen| match l {
                Listen::To(0) => Listen::Nothing,
                Listen::To(i) => Listen::To(first + i - 1),
                l => *l,
            };
            let node = Node {
                key: hash((n.key, key)),
                channel: None,
                group: None,
                effects: n.effects.iter().map(|(e, l)| (e.clone(), listen(l))).collect(),
                gain: n.gain,
                ways: ways.collect(),
            };
            self.mix.nodes.push(node);
        }
        first
    }
}
