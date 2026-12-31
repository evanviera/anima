//! Plays a [`Mix`]. It remembers what it has played, for a reverb goes on when
//! what caused it is over. The speakers and the files that are exported get
//! their sound from here, so it is the same in both.

use super::dsp::{Frame, Heard, Unit};
use super::effects::{Effect, Kind};
use super::loudness::Loudness;
use super::{Clip, Mix};
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

/// One clip in a [`Mix`]. All times are in seconds on the clock of the mix.
#[derive(Clone)]
pub(super) struct Part {
    pub clip: Arc<Clip>,
    /// When its position in the file is `begin`.
    pub at: f64,
    pub begin: f64,
    /// Below 0 it runs backwards. Never 0.
    pub speed: f64,
    /// It is only heard between these.
    pub from: f64,
    pub to: f64,
    /// On the left and on the right.
    pub gain: [f32; 2],
    /// Each makes it louder or quieter over time.
    pub curves: Vec<Curve>,
    /// The node that it goes into.
    pub node: usize,
}

/// How loud a part is over time.
#[derive(Clone)]
pub(super) struct Curve {
    /// When the first point is.
    pub from: f64,
    /// Points per second. Below 0 they go backwards.
    pub rate: f64,
    pub points: Arc<[f32]>,
}

impl Curve {
    pub fn at(&self, time: f64) -> f32 {
        let pos = ((time - self.from) * self.rate).clamp(0.0, (self.points.len() - 1) as f64);
        let i = pos as usize;
        let (a, b) = (self.points[i], self.points[(i + 1).min(self.points.len() - 1)]);
        a + (b - a) * (pos - i as f64) as f32
    }
}

/// Where sounds come together: a track, a group, or the master at the end of it
/// all, which is the first one.
#[derive(Clone)]
pub(super) struct Node {
    /// Stays the same when something is changed, so that what is heard of it
    /// goes on.
    pub key: u64,
    /// The channel of the mixer that shows how loud it is.
    pub channel: Option<u64>,
    /// What it is called if it is a group.
    pub group: Option<String>,
    pub effects: Vec<(Effect, Listen)>,
    pub gain: [f32; 2],
    pub ways: Vec<Way>,
}

/// What an effect goes by.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Listen {
    Own,
    To(usize),
    Nothing,
}

/// From one node to another.
#[derive(Clone)]
pub(super) struct Way {
    pub to: usize,
    pub gain: [f32; 2],
    /// Of a scene, whose clip gets louder and quieter as a whole.
    pub curve: Option<Curve>,
    /// Not only a copy.
    pub main: bool,
}

impl Way {
    pub fn is_open(&self) -> bool {
        self.gain != [0.0; 2]
    }
}

/// In which order things have to happen, worked out once for a mix.
#[derive(Clone, Default)]
pub(super) struct Plan {
    /// Every node comes after all that go into it.
    order: Vec<usize>,
    /// How many limiters there are from a node on. Each needs to know a little
    /// earlier what comes.
    ahead: Vec<usize>,
    /// The same without its own.
    after: Vec<usize>,
    /// Whether something listens to it.
    tapped: Vec<bool>,
}

impl Plan {
    pub fn new(nodes: &[Node]) -> Plan {
        let mut waits = vec![0; nodes.len()];
        nodes.iter().flat_map(|n| &n.ways).for_each(|w| waits[w.to] += 1);
        let mut order: Vec<usize> = (0..nodes.len()).filter(|i| waits[*i] == 0).collect();
        let mut done = 0;
        while let Some(i) = order.get(done).copied() {
            done += 1;
            for w in &nodes[i].ways {
                waits[w.to] -= 1;
                if waits[w.to] == 0 {
                    order.push(w.to);
                }
            }
        }
        debug_assert_eq!(order.len(), nodes.len(), "sound goes round in circles");
        let (mut ahead, mut after) = (vec![0; nodes.len()], vec![0; nodes.len()]);
        let mut tapped = vec![false; nodes.len()];
        for n in nodes {
            for (_, l) in &n.effects {
                if let Listen::To(i) = l {
                    tapped[*i] = true;
                }
            }
        }
        for &i in order.iter().rev() {
            let own = nodes[i].effects.iter().filter(|e| e.0.kind == Kind::Limiter).count();
            let ways = &nodes[i].ways;
            after[i] = ways.iter().map(|w| ahead[w.to]).max().unwrap_or(0);
            ahead[i] = own + after[i];
            tapped[i] |= ways.iter().any(|w| tapped[w.to]);
        }
        Plan { order, ahead, after, tapped }
    }

    /// How many limiters a way has less than the longest one from that node. The
    /// sound waits for as long, so that all of it arrives together.
    fn waits(&self, from: usize, way: &Way) -> usize {
        self.after[from].saturating_sub(self.ahead[way.to])
    }

    /// Every node after all that go into it.
    pub fn order(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.order.iter().copied()
    }
}

/// How loud a channel is just now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Level {
    /// On the left and on the right. 1 is as loud as a file can be.
    pub peak: [f32; 2],
}

/// What the meters show.
#[derive(Clone, Debug, Default)]
pub struct Meters {
    pub channels: HashMap<u64, Level>,
    /// How much an effect holds back, in dB.
    pub held: HashMap<u64, f32>,
    /// The loudness of the last seconds and of all since it began, in LUFS.
    pub loudness: (Option<f32>, Option<f32>),
}

/// What is on its way from one node to another.
#[derive(Clone, Default)]
struct Flow {
    gain: Frame,
    waiting: VecDeque<Frame>,
}

/// How a node has been doing so far.
#[derive(Default)]
struct Past {
    effects: Vec<Unit>,
    /// They follow what is set, so that there is no crackle. Empty at first.
    gain: Option<[f32; 2]>,
    ways: Vec<Flow>,
    /// Samples since anything was heard.
    quiet: usize,
    level: Level,
}

/// This many samples are worked out at once.
const BLOCK: usize = 512;
/// So many samples it takes to change over from one mix to another.
const TURN: usize = 512;
/// Quieter than this, a reverb is over.
const OVER: f32 = 1e-5;
/// That long it may be silent and still come back, as an echo does.
const WAIT: usize = 3;
/// How many dB the meters fall in a second.
const FALL: f32 = 26.0;

type Block = Box<[Frame; BLOCK]>;

/// What goes into files of their own: each group, and the rest.
struct Apart {
    of: Vec<usize>,
    out: Vec<Block>,
}

pub struct Engine {
    mix: Mix,
    rate: u32,
    fresh: bool,
    past: Vec<Past>,
    /// What was heard before the mix was changed, and for how long both are.
    old: Option<(Vec<Part>, usize)>,
    /// What comes into a node, whether that is anything, and what another one may
    /// listen to.
    into: Vec<Block>,
    filled: Vec<bool>,
    raw: Vec<Block>,
    spare: Block,
    loudness: Option<Loudness>,
    apart: Option<Apart>,
}

/// Where a mix is at a sample: how far it is in time, how far apart the samples
/// are, below 0 if it runs backwards, and what is played over and over.
#[derive(Clone, Copy)]
struct Clock<'a> {
    time: f64,
    step: f64,
    round: Option<&'a Range<f64>>,
}

impl Clock<'_> {
    fn on(self, samples: usize) -> Self {
        Clock { time: self.time + samples as f64 * self.step, ..self }
    }

    /// The time that so many samples take up, or all that is played over and over
    /// if they go round.
    fn span(self, samples: usize) -> (f64, f64) {
        let (time, left) = self.within();
        match self.round {
            Some(r) if left <= samples => (r.start, r.end),
            _ => {
                let end = time + samples as f64 * self.step;
                (time.min(end), time.max(end))
            }
        }
    }

    /// Back into what is played over and over, and how many samples are left
    /// until it starts again.
    fn within(self) -> (f64, usize) {
        let Some(r) = self.round else { return (self.time, usize::MAX) };
        let len = (r.end - r.start).max(1e-3);
        let (time, left) = if self.step > 0.0 {
            let t = (self.time - r.start).rem_euclid(len);
            (r.start + t, len - t)
        } else {
            let t = (r.end - self.time).rem_euclid(len);
            (r.end - t, len - t)
        };
        (time, (left / self.step.abs()).ceil().max(1.0) as usize)
    }
}

impl Part {
    /// Adds what is heard of it. `much` is how much of it there is at the first
    /// sample, and how that changes with each.
    fn add(&self, clock: Clock, much: (f32, f32), out: &mut [Frame]) -> bool {
        let Some(audio) = self.clip.ready() else { return false };
        let n = audio.frames.len() as i64;
        if n == 0 {
            return false;
        }
        // When it is heard.
        let ends = [0.0, audio.seconds()].map(|s| self.at + (s - self.begin) / self.speed);
        let (start, end) = (ends[0].min(ends[1]).max(self.from), ends[0].max(ends[1]).min(self.to));
        // What runs as it was recorded is taken sample by sample. In between two
        // of them some of the treble would be lost.
        let exact = ((self.speed * clock.step).abs() * audio.rate as f64 - 1.0).abs() < 1e-9;
        let mut any = false;
        let mut done = 0;
        while done < out.len() {
            let (time, left) = clock.on(done).within();
            let piece = left.min(out.len() - done);
            let step = clock.step;
            let place = |t: f64| (t.max(0.0) as usize).min(piece);
            let (first, last) = match step > 0.0 {
                true => (place(((start - time) / step).ceil()), place(((end - time) / step).ceil())),
                false => (place(((end - time) / step).floor() + 1.0), place(((start - time) / step).floor() + 1.0)),
            };
            let at = |i: i64| audio.frames[i.clamp(0, n - 1) as usize];
            for i in first..last {
                let now = time + i as f64 * step;
                let pos = (self.begin + (now - self.at) * self.speed) * audio.rate as f64;
                let turn = (much.0 + (done + i) as f32 * much.1).clamp(0.0, 1.0) / 32768.0;
                let gain = self.curves.iter().fold(turn, |g, c| g * c.at(now));
                if exact {
                    // Not quite the middle, which would go once here and once there.
                    let v = at((pos + 0.5001).floor() as i64);
                    for c in 0..2 {
                        out[done + i][c] += v[c] as f32 * gain * self.gain[c];
                    }
                    continue;
                }
                let base = pos.floor();
                let (t, i0) = ((pos - base) as f32, base as i64);
                let near = [at(i0 - 1), at(i0), at(i0 + 1), at(i0 + 2)];
                for c in 0..2 {
                    let [a, b, d, e] = near.map(|f| f[c] as f32);
                    // Catmull-Rom.
                    let v = b + 0.5 * t * (d - a + t * (2.0 * a - 5.0 * b + 4.0 * d - e + t * (3.0 * (b - d) + e - a)));
                    out[done + i][c] += v * gain * self.gain[c];
                }
            }
            any |= first < last;
            done += piece;
        }
        any
    }
}

/// Goes a little further towards what is wanted.
fn follow(now: &mut Frame, to: Frame) -> Frame {
    if *now != to {
        for (n, t) in now.iter_mut().zip(to) {
            *n = if (t - *n).abs() < 1e-5 { t } else { *n + (t - *n) * 0.006 };
        }
    }
    *now
}

fn block() -> Block {
    Box::new([[0.0; 2]; BLOCK])
}

impl Engine {
    pub fn new(mix: Mix) -> Engine {
        let past = mix.nodes.iter().map(|_| Past::default()).collect();
        Engine {
            mix,
            rate: 0,
            fresh: true,
            past,
            old: None,
            into: Vec::new(),
            filled: Vec::new(),
            raw: Vec::new(),
            spare: block(),
            loudness: None,
            apart: None,
        }
    }

    /// Measures how loud it is from now on.
    pub fn measure(mut self) -> Engine {
        self.loudness = Some(Loudness::new(48_000));
        self
    }

    pub fn loudness(&self) -> Option<&Loudness> {
        self.loudness.as_ref()
    }

    /// Whether a mix can take over without a gap. It cannot if there are other
    /// limiters on the way, as each of them takes its time, or if something is
    /// gone that others went through.
    pub fn can_become(&self, mix: &Mix) -> bool {
        let ahead = |m: &Mix| -> HashMap<u64, (usize, Vec<u64>)> {
            let own = |n: &Node| n.effects.iter().filter(|e| e.0.kind == Kind::Limiter).map(|e| e.0.id).collect();
            m.nodes.iter().zip(&m.plan.ahead).map(|(n, ahead)| (n.key, (*ahead, own(n)))).collect()
        };
        let (a, b) = (ahead(&self.mix), ahead(mix));
        let nodes = &self.mix.nodes;
        let used = |i: usize| nodes.iter().flat_map(|n| &n.ways).any(|w| w.to == i);
        let gone = |(i, n): (usize, &Node)| !b.contains_key(&n.key) && (!n.effects.is_empty() || used(i));
        a.is_empty() == b.is_empty()
            && a.iter().all(|(k, n)| b.get(k).is_none_or(|m| m == n))
            && !nodes.iter().enumerate().any(gone)
    }

    /// Goes on with another mix. What is still there sounds on as it did.
    pub fn change(&mut self, mix: Mix) {
        let keys: HashMap<u64, usize> = mix.nodes.iter().enumerate().map(|(i, n)| (n.key, i)).collect();
        let mut was = std::mem::replace(&mut self.mix, mix);
        let parts = std::mem::take(&mut was.parts);
        let to = |i: usize| keys.get(&was.nodes.get(i)?.key).copied();
        // What was in a channel that is gone fades out where that went.
        let last = |mut i: usize| {
            let mut gain = [1.0; 2];
            while let Some(n) = was.nodes.get(i) {
                if let Some(to) = to(i) {
                    return (to, gain);
                }
                let way = n.ways.iter().find(|w| w.main);
                let more = way.map_or([1.0; 2], |w| w.gain);
                gain = [0, 1].map(|c| gain[c] * n.gain[c] * more[c]);
                let Some(w) = way else { break };
                i = w.to;
            }
            (0, gain)
        };
        // The last change may still be under way. Then some of what was there
        // before it is heard, and only a part of what came.
        let (before, turn) = self.old.take().unwrap_or((Vec::new(), TURN));
        let came = turn as f32 / TURN as f32;
        let old = before.into_iter().map(|p| (p, 1.0 - came)).chain(parts.into_iter().map(|p| (p, came)));
        let old = old.map(|(p, much)| {
            let (node, gain) = last(p.node);
            Part { node, gain: [0, 1].map(|c| p.gain[c] * gain[c] * much), ..p }
        });
        self.old = Some((old.filter(|p| p.gain.iter().any(|g| *g > OVER)).collect(), 0));
        let mut past: HashMap<u64, (Past, usize)> =
            was.nodes.iter().zip(self.past.drain(..)).enumerate().map(|(i, (n, p))| (n.key, (p, i))).collect();
        let mut turn = vec![0; self.mix.nodes.len()];
        self.mix.plan.order.iter().enumerate().for_each(|(k, i)| turn[*i] = k);
        for (at, n) in self.mix.nodes.iter_mut().enumerate() {
            let Some((mut p, i)) = past.remove(&n.key) else {
                self.past.push(Past::default());
                continue;
            };
            if p.gain.is_some() {
                let had = &was.nodes[i];
                // The ways that are new begin with nothing, and those that are
                // gone end with it.
                let same = |o: &Way, w: &Way| to(o.to) == Some(w.to) && o.main == w.main;
                let before = |w: &Way| p.ways.get(had.ways.iter().position(|o| same(o, w))?).cloned();
                let mut ways: Vec<Flow> = n.ways.iter().map(|w| before(w).unwrap_or_default()).collect();
                for (o, now) in had.ways.iter().zip(&p.ways).filter(|(_, now)| now.gain != [0.0; 2]) {
                    let Some(to) = to(o.to).filter(|to| turn[at] < turn[*to]) else { continue };
                    if !n.ways.iter().any(|w| same(o, w)) {
                        n.ways.push(Way { to, gain: [0.0; 2], curve: o.curve.clone(), main: false });
                        ways.push(now.clone());
                    }
                }
                p.ways = ways;
                // The same goes for effects.
                let there = |l: &[(Effect, Listen)], id: u64| l.iter().any(|(e, _)| e.id == id);
                for (e, _) in n.effects.iter().filter(|(e, _)| !there(&had.effects, e.id)) {
                    p.effects.push(Unit::off(e, self.rate as f32));
                }
                for (k, (e, _)) in had.effects.iter().enumerate() {
                    if !there(&n.effects, e.id) && p.effects.iter().any(|u| u.id == e.id && u.is_heard()) {
                        let e = Effect { on: false, ..e.clone() };
                        n.effects.insert(k.min(n.effects.len()), (e, Listen::Nothing));
                    }
                }
            }
            self.past.push(p);
        }
    }

    /// Forgets what was heard so far.
    fn reset(&mut self) {
        self.past.iter_mut().for_each(|p| *p = Past::default());
        self.old = None;
        self.fresh = true;
    }

    /// Fills `out` with what is heard from `time` on, `step` seconds from one
    /// sample to the next. Below 0 it runs backwards. What is `round` is played
    /// over and over. Clips that are not decoded yet are left out.
    pub fn render(&mut self, time: f64, step: f64, rate: u32, round: Option<&Range<f64>>, out: &mut [Frame]) {
        if self.rate != rate.max(1) {
            self.rate = rate.max(1);
            self.reset();
            self.loudness = self.loudness.take().map(|_| Loudness::new(self.rate));
        }
        // A limiter only lets go of the beginning after a moment.
        let ahead = self.mix.plan.ahead.iter().max().map_or(0, |n| n * Unit::late(Kind::Limiter, self.rate as f32));
        if std::mem::take(&mut self.fresh) && ahead > 0 {
            let (measure, apart) = (self.loudness.take(), self.apart.take());
            let clock = Clock { time: time - ahead as f64 * step, step, round: None };
            let mut before = vec![[0.0; 2]; ahead];
            before.chunks_mut(BLOCK).enumerate().for_each(|(i, o)| self.block(clock.on(i * BLOCK), o));
            (self.loudness, self.apart) = (measure, apart);
        }
        let clock = Clock { time, step, round };
        for (i, piece) in out.chunks_mut(BLOCK).enumerate() {
            self.block(clock.on(i * BLOCK), piece);
        }
        if out.iter().flatten().any(|v| !v.is_finite()) {
            // Whatever it was, it must not stay like that.
            out.fill([0.0; 2]);
            self.reset();
        }
    }

    fn block(&mut self, clock: Clock, out: &mut [Frame]) {
        out.fill([0.0; 2]);
        let mix = std::mem::take(&mut self.mix);
        let turn = self.old.as_ref().map(|o| o.1);
        // The new one comes as the old one goes.
        let much = turn.map_or((1.0, 0.0), |t| (t as f32 / TURN as f32, 1.0 / TURN as f32));
        let less = (1.0 - much.0, -much.1);
        let old = self.old.take();
        let gone = old.iter().flat_map(|(parts, _)| parts).map(|p| (p, less));
        let parts = mix.parts.iter().map(|p| (p, much)).chain(gone);
        if mix.nodes.is_empty() {
            parts.for_each(|(p, much)| _ = p.add(clock, much, out));
        } else {
            self.through(&mix, clock, parts, out);
        }
        self.old = old.map(|(p, t)| (p, t + out.len())).filter(|o| o.1 < TURN);
        self.mix = mix;
        if let Some(l) = &mut self.loudness {
            l.add(out);
        }
    }

    /// Through all channels of the mixer.
    fn through<'a>(
        &mut self,
        mix: &Mix,
        clock: Clock,
        parts: impl Iterator<Item = (&'a Part, (f32, f32))>,
        out: &mut [Frame],
    ) {
        let (n, rate) = (out.len(), self.rate as f32);
        let late = Unit::late(Kind::Limiter, rate);
        let clock_of = |i: usize| clock.on(mix.plan.ahead[i] * late);
        self.into.resize_with(mix.nodes.len(), block);
        let mut filled = std::mem::take(&mut self.filled);
        filled.clear();
        filled.resize(mix.nodes.len(), false);
        // Most clips of a film are not heard just now.
        let spans: Vec<(f64, f64)> = (0..=mix.plan.ahead.iter().copied().max().unwrap_or(0))
            .map(|ahead| clock.on(ahead * late).span(n))
            .collect();
        for (p, much) in parts {
            let (from, to) = spans[mix.plan.ahead[p.node]];
            if p.to < from || p.from > to {
                continue;
            }
            if !filled[p.node] {
                self.into[p.node][..n].fill([0.0; 2]);
            }
            filled[p.node] |= p.add(clock_of(p.node), much, &mut self.into[p.node][..n]);
        }
        if mix.plan.tapped.contains(&true) {
            self.listen(mix, clock_of, &filled, n);
        }
        for &i in &mix.plan.order {
            let (node, past) = (&mix.nodes[i], &mut self.past[i]);
            let fall = super::dsp::from_db(-FALL * n as f32 / rate);
            past.level.peak = past.level.peak.map(|v| if v < OVER { 0.0 } else { v * fall });
            if !filled[i] {
                let longest = node.ways.iter().map(|w| mix.plan.waits(i, w)).max().unwrap_or(0) * late;
                let rest = if past.effects.is_empty() { longest } else { WAIT * self.rate as usize };
                // One that gives way to another has to be down before it begins.
                let listens = node.effects.iter().any(|(_, l)| matches!(l, Listen::To(_)));
                if past.quiet >= rest && !listens {
                    // It begins with whatever is set by then.
                    past.effects.clear();
                    past.ways.clear();
                    past.gain = None;
                    continue;
                }
                self.into[i][..n].fill([0.0; 2]);
            }
            let sound = &mut self.spare[..n];
            sound.copy_from_slice(&self.into[i][..n]);
            // Effects that came or went, and those that have moved.
            let units = &mut past.effects;
            if !units.iter().map(|u| u.id).eq(node.effects.iter().map(|(e, _)| e.id)) {
                let mut had: Vec<Unit> = std::mem::take(units);
                for (e, _) in &node.effects {
                    let at = had.iter().position(|u| u.id == e.id);
                    units.push(at.map_or_else(|| Unit::new(e, rate), |i| had.swap_remove(i)));
                }
            }
            let mut fader = |sound: &mut [Frame]| {
                let now = past.gain.get_or_insert(node.gain);
                for s in sound {
                    let g = follow(now, node.gain);
                    *s = [s[0] * g[0], s[1] * g[1]];
                }
            };
            // Nothing comes after the limiter of the master.
            if i == 0 {
                fader(sound);
            }
            for (unit, (e, listen)) in units.iter_mut().zip(&node.effects) {
                let heard = match listen {
                    Listen::Own => Heard::Own,
                    Listen::To(k) => Heard::Other(&self.raw[*k][..n]),
                    Listen::Nothing => Heard::Nothing,
                };
                unit.run(e, heard, sound);
            }
            let any = sound.iter().flatten().any(|v| v.abs() > OVER);
            past.quiet = if any { 0 } else { past.quiet + n };
            if i != 0 {
                fader(sound);
            }
            for s in sound.iter() {
                past.level.peak = [0, 1].map(|c| past.level.peak[c].max(s[c].abs()));
            }
            if i == 0 {
                out.copy_from_slice(sound);
                continue;
            }
            if past.ways.len() != node.ways.len() {
                past.ways = node.ways.iter().map(|w| Flow { gain: w.gain, ..Flow::default() }).collect();
            }
            for (way, flow) in node.ways.iter().zip(&mut past.ways) {
                if !way.is_open() && flow.gain == [0.0; 2] {
                    flow.waiting.clear();
                    continue;
                }
                if !filled[way.to] {
                    self.into[way.to][..n].fill([0.0; 2]);
                    filled[way.to] = true;
                }
                let apart = self.apart.as_mut().filter(|_| way.to == 0).map(|a| &mut a.out[a.of[i]]);
                let into = &mut self.into[way.to];
                let clock = clock_of(way.to);
                let louder = |k: usize| way.curve.as_ref().map_or(1.0, |c| c.at(clock.on(k).within().0));
                let mut apart = apart;
                let wait = mix.plan.waits(i, way) * late;
                for (k, s) in sound.iter().enumerate() {
                    let mut s = *s;
                    if wait > 0 {
                        flow.waiting.push_back(s);
                        s = if flow.waiting.len() > wait { flow.waiting.pop_front() } else { None }.unwrap_or_default();
                    }
                    let (g, l) = (follow(&mut flow.gain, way.gain), louder(k));
                    for c in 0..2 {
                        let v = s[c] * g[c] * l;
                        into[k][c] += v;
                        if let Some(a) = &mut apart {
                            a[k][c] += v;
                        }
                    }
                }
            }
        }
        self.filled = filled;
    }

    /// What is heard of the channels that others listen to, without any effects:
    /// music that gives way to speech has to know at once.
    fn listen<'a>(&mut self, mix: &Mix, clock_of: impl Fn(usize) -> Clock<'a>, filled: &[bool], n: usize) {
        self.raw.resize_with(mix.nodes.len(), block);
        let tapped = &mix.plan.tapped;
        for i in (0..mix.nodes.len()).filter(|i| tapped[*i]) {
            match filled[i] {
                true => self.raw[i][..n].copy_from_slice(&self.into[i][..n]),
                false => self.raw[i][..n].fill([0.0; 2]),
            }
        }
        for &i in mix.plan.order.iter().filter(|i| tapped[**i]) {
            let node = &mix.nodes[i];
            self.raw[i][..n].iter_mut().for_each(|s| *s = [s[0] * node.gain[0], s[1] * node.gain[1]]);
            std::mem::swap(&mut self.raw[i], &mut self.spare);
            for way in node.ways.iter().filter(|w| w.is_open() && tapped[w.to]) {
                let clock = clock_of(way.to);
                for (k, (into, s)) in self.raw[way.to][..n].iter_mut().zip(self.spare.iter()).enumerate() {
                    let l = way.curve.as_ref().map_or(1.0, |c| c.at(clock.on(k).within().0));
                    *into = [into[0] + s[0] * way.gain[0] * l, into[1] + s[1] * way.gain[1] * l];
                }
            }
            std::mem::swap(&mut self.raw[i], &mut self.spare);
        }
    }

    /// What the meters show now.
    pub fn meters(&self) -> Meters {
        let all = || self.mix.nodes.iter().zip(&self.past);
        let level = |(n, p): (&Node, &Past)| Some((n.channel?, p.level));
        let held = all().filter(|(n, _)| n.channel.is_some()).flat_map(|(_, p)| &p.effects).map(|u| (u.id, u.down()));
        let loudness = self.loudness.as_ref().map_or((None, None), |l| (l.now(), l.whole()));
        Meters { channels: all().filter_map(level).collect(), held: held.collect(), loudness }
    }

    /// Like [`Engine::render`], but every group goes into a sound of its own.
    /// `of` says which that is for every node that goes to the master.
    pub(super) fn render_apart(&mut self, of: &[usize], time: f64, rate: u32, out: &mut [Vec<Frame>]) {
        let n = out.first().map_or(0, Vec::len);
        let step = 1.0 / rate as f64;
        let mut apart = Apart { of: of.to_vec(), out: Vec::new() };
        apart.out.resize_with(out.len(), block);
        self.apart = Some(apart);
        let mut whole = [[0.0; 2]; BLOCK];
        let mut done = 0;
        while done < n {
            let size = BLOCK.min(n - done);
            let clean = |a: &mut Apart| a.out.iter_mut().for_each(|o| o.fill([0.0; 2]));
            self.apart.iter_mut().for_each(clean);
            self.render(time + done as f64 * step, step, rate, None, &mut whole[..size]);
            for (o, a) in out.iter_mut().zip(self.apart.iter().flat_map(|a| &a.out)) {
                o[done..done + size].copy_from_slice(&a[..size]);
            }
            done += size;
        }
        self.apart = None;
    }
}
