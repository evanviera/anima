//! What the effects do. They go through the sound sample by sample, so it makes
//! no difference in how large pieces they are given it.

use super::effects::{Effect, Kind, MOST};
use std::collections::VecDeque;
use std::f64::consts::TAU;

pub(super) type Frame = [f32; 2];

/// After this many samples the knobs are looked at again.
const TICK: usize = 32;
/// Quieter than this is silence. Numbers that get smaller and smaller would only
/// keep the computer busy.
const NOTHING: f32 = 1e-15;

pub(super) fn db(v: f32) -> f32 {
    20.0 * v.max(1e-6).log10()
}
pub(super) fn from_db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}
/// How much of the way to go with each sample to be there in `seconds`, more or
/// less.
fn pace(seconds: f32, rate: f32) -> f32 {
    1.0 - (-1.0 / (seconds * rate).max(1.0)).exp()
}
/// Silence, if it is as good as that.
fn calm(v: f32) -> f32 {
    if v.abs() < NOTHING {
        0.0
    } else {
        v
    }
}
fn loudest(f: Frame) -> f32 {
    f[0].abs().max(f[1].abs())
}

/// The numbers of a filter with two poles and two zeros.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shape {
    b: [f64; 3],
    a: [f64; 2],
}

impl Shape {
    pub fn new(b: [f64; 3], a: [f64; 3]) -> Shape {
        Shape { b: b.map(|v| v / a[0]), a: [a[1] / a[0], a[2] / a[0]] }
    }

    /// The angle of a pitch, and its cosine.
    fn turn(hz: f64, rate: f64) -> (f64, f64) {
        let w = TAU * hz.clamp(1.0, rate * 0.45) / rate;
        (w, w.cos())
    }

    fn low_cut(hz: f64, q: f64, rate: f64) -> Shape {
        let (w, c) = Shape::turn(hz, rate);
        let k = w.sin() / (2.0 * q);
        Shape::new([(1.0 + c) / 2.0, -1.0 - c, (1.0 + c) / 2.0], [1.0 + k, -2.0 * c, 1.0 - k])
    }

    fn high_cut(hz: f64, q: f64, rate: f64) -> Shape {
        let (w, c) = Shape::turn(hz, rate);
        let k = w.sin() / (2.0 * q);
        Shape::new([(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0], [1.0 + k, -2.0 * c, 1.0 - k])
    }

    /// Everything below louder or quieter, or with `high` everything above.
    fn shelf(high: bool, hz: f64, db: f64, rate: f64) -> Shape {
        let (w, c) = Shape::turn(hz, rate);
        let a = 10f64.powf(db / 40.0);
        let k = w.sin() * std::f64::consts::FRAC_1_SQRT_2 * 2.0 * a.sqrt();
        // The one for the highs is the other one, mirrored.
        let c = if high { -c } else { c };
        let (up, down) = (a + 1.0, a - 1.0);
        let b = [a * (up - down * c + k), 2.0 * a * (down - up * c), a * (up - down * c - k)];
        let d = [up + down * c + k, -2.0 * (down + up * c), up + down * c - k];
        let odd = if high { -1.0 } else { 1.0 };
        Shape::new([b[0], b[1] * odd, b[2]], [d[0], d[1] * odd, d[2]])
    }

    fn bell(hz: f64, db: f64, octaves: f64, rate: f64) -> Shape {
        let (w, c) = Shape::turn(hz, rate);
        let a = 10f64.powf(db / 40.0);
        let k = w.sin() * (std::f64::consts::LN_2 / 2.0 * octaves * w / w.sin()).sinh();
        Shape::new([1.0 + k * a, -2.0 * c, 1.0 - k * a], [1.0 + k / a, -2.0 * c, 1.0 - k / a])
    }

    /// How much louder it makes a pitch.
    fn gain_at(&self, hz: f64, rate: f64) -> f64 {
        let w = TAU * hz / rate;
        let size = |v: [f64; 3]| {
            let re = v[0] + v[1] * w.cos() + v[2] * (2.0 * w).cos();
            let im = v[1] * w.sin() + v[2] * (2.0 * w).sin();
            re.hypot(im)
        };
        size(self.b) / size([1.0, self.a[0], self.a[1]]).max(1e-12)
    }
}

/// What a filter remembers, for both sides: what came in last, and what went out.
/// As that is sound and nothing else, it goes on smoothly with other numbers.
#[derive(Clone, Copy, Default)]
pub(super) struct Filter([[f64; 4]; 2]);

impl Filter {
    pub fn run(&mut self, s: &Shape, x: [f64; 2]) -> [f64; 2] {
        let mut out = x;
        for (v, m) in out.iter_mut().zip(&mut self.0) {
            let x = *v;
            let y = s.b[0] * x + s.b[1] * m[0] + s.b[2] * m[1] - s.a[0] * m[2] - s.a[1] * m[3];
            let y = if y.abs() < NOTHING as f64 { 0.0 } else { y };
            *m = [x, m[0], y, m[2]];
            *v = y;
        }
        out
    }
}

/// The filters of an EQ, one after the other. Those that do nothing are left out.
fn eq(v: &[f32; MOST], rate: f64) -> [Option<Shape>; 7] {
    let [low_cut, low, low_at, mid, mid_at, width, high, high_at, high_cut] = v.map(|v| v as f64);
    let off = |i: usize| Kind::Eq.knobs()[i].is_off(v[i]);
    // Two of them, steeper than one, without a bump where they begin.
    let steep = [0.5412, 1.3066];
    [
        (!off(0)).then(|| Shape::low_cut(low_cut, steep[0], rate)),
        (!off(0)).then(|| Shape::low_cut(low_cut, steep[1], rate)),
        (low != 0.0).then(|| Shape::shelf(false, low_at, low, rate)),
        (mid != 0.0).then(|| Shape::bell(mid_at, mid, width, rate)),
        (high != 0.0).then(|| Shape::shelf(true, high_at, high, rate)),
        (!off(8)).then(|| Shape::high_cut(high_cut, steep[0], rate)),
        (!off(8)).then(|| Shape::high_cut(high_cut, steep[1], rate)),
    ]
}

/// How much louder or quieter an EQ makes a pitch, in dB, for drawing it.
pub fn eq_at(e: &Effect, hz: f32) -> f32 {
    // As in the files that are exported.
    const RATE: f64 = 48_000.0;
    let all = eq(e.values(), RATE).into_iter().flatten().map(|s| s.gain_at(hz as f64, RATE)).product::<f64>();
    db(all as f32)
}

#[derive(Default)]
struct Eq {
    shapes: [Option<Shape>; 7],
    filters: [Filter; 7],
}

impl Eq {
    fn run(&mut self, x: Frame) -> Frame {
        let all = self.shapes.iter().zip(&mut self.filters);
        let used = all.filter_map(|(s, f)| Some((s.as_ref()?, f)));
        used.fold(x.map(f64::from), |x, (s, f)| f.run(s, x)).map(|v| v as f32)
    }
}

/// How far below the top it begins to work, so that nobody hears when it does.
const KNEE: f32 = 8.0;

#[derive(Default)]
struct Compressor {
    /// How loud it is just now.
    loud: f32,
    /// By how much it is turned down, in dB.
    down: f32,
    fall: f32,
    threshold: f32,
    slope: f32,
    /// If it listens to something else: how far to turn down.
    duck: Option<f32>,
    attack: f32,
    release: f32,
    gain: f32,
}

impl Compressor {
    fn set(&mut self, v: &[f32; MOST], listens: bool, rate: f32) {
        let [threshold, ratio, amount, attack, release, gain, ..] = *v;
        (self.threshold, self.slope) = (threshold, 1.0 - 1.0 / ratio);
        self.duck = listens.then_some(amount);
        // Between two words is no pause.
        self.fall = 1.0 - pace(if listens { 0.08 } else { 0.015 }, rate);
        (self.attack, self.release) = (pace(attack / 1000.0, rate), pace(release / 1000.0, rate));
        self.gain = if listens { 0.0 } else { gain };
    }

    fn run(&mut self, x: Frame, heard: Frame) -> Frame {
        self.loud = calm(loudest(heard).max(self.loud * self.fall));
        let over = db(self.loud) - self.threshold;
        let want = match self.duck {
            Some(amount) => {
                let k = (over / KNEE + 0.5).clamp(0.0, 1.0);
                amount * k * k * (3.0 - 2.0 * k)
            }
            None if over <= -KNEE / 2.0 => 0.0,
            None if over >= KNEE / 2.0 => over * self.slope,
            None => (over + KNEE / 2.0).powi(2) / (2.0 * KNEE) * self.slope,
        };
        let step = if want > self.down { self.attack } else { self.release };
        self.down = calm(self.down + (want - self.down) * step);
        let gain = from_db(self.gain - self.down);
        x.map(|v| v * gain)
    }
}

/// How many samples [`Between`] looks at.
const TAPS: usize = 12;

/// Finds out how loud the sound gets between two samples. A player draws a curve
/// through them, which can go higher than any of them.
pub(super) struct Between {
    taps: [[f32; TAPS]; 3],
    last: [[f32; TAPS]; 2],
}

impl Between {
    /// It speaks of the sample this many before the one that it was given.
    pub const LATE: usize = TAPS / 2;

    pub fn new() -> Between {
        let tap = |k: usize, i: usize| {
            let x = i as f64 - (TAPS / 2 - 1) as f64 - (k + 1) as f64 / 4.0;
            let sinc = (x * std::f64::consts::PI).sin() / (x * std::f64::consts::PI);
            let edge = (x / (TAPS / 2) as f64 * std::f64::consts::FRAC_PI_2).cos();
            sinc * edge * edge
        };
        let row = |k: usize| {
            let all: [f64; TAPS] = std::array::from_fn(|i| tap(k, i));
            let sum: f64 = all.iter().sum();
            all.map(|v| (v / sum) as f32)
        };
        Between { taps: [row(0), row(1), row(2)], last: [[0.0; TAPS]; 2] }
    }

    /// The loudest between two samples, and the first of them itself.
    pub fn run(&mut self, x: Frame) -> f32 {
        let mut out = 0f32;
        for (last, x) in self.last.iter_mut().zip(x) {
            last.copy_within(1.., 0);
            last[TAPS - 1] = x;
            out = out.max(last[TAPS / 2 - 1].abs());
            for taps in &self.taps {
                out = out.max(taps.iter().zip(&*last).map(|(a, b)| a * b).sum::<f32>().abs());
            }
        }
        out
    }
}

/// How far ahead a limiter looks, in samples.
fn window(rate: f32) -> usize {
    (rate * 0.005).round().max(8.0) as usize
}

struct Limiter {
    between: Between,
    /// The loudest before the last sample.
    before: f32,
    line: Vec<Frame>,
    at: usize,
    /// When which gain was needed, only those that are still the lowest.
    lowest: VecDeque<(usize, f32)>,
    /// How far it has come back up.
    open: f32,
    recent: VecDeque<f32>,
    sum: f64,
    gain: f32,
    ceiling: f32,
    release: f32,
    down: f32,
}

impl Limiter {
    fn new(rate: f32) -> Limiter {
        let n = window(rate);
        Limiter {
            between: Between::new(),
            before: 0.0,
            line: vec![[0.0; 2]; n + Between::LATE],
            at: 0,
            lowest: VecDeque::with_capacity(n + 1),
            open: 1.0,
            recent: vec![1.0; n].into(),
            sum: n as f64,
            gain: 1.0,
            ceiling: 1.0,
            release: 0.0,
            down: 0.0,
        }
    }

    /// How late the sound comes out of it.
    fn late(rate: f32) -> usize {
        window(rate) + Between::LATE - 1
    }

    /// Returns the sound as it was as well, as late as the other one.
    fn run(&mut self, x: Frame) -> (Frame, Frame) {
        let (n, all) = (self.recent.len(), self.line.len());
        // What comes out now, before it is written over.
        self.line[self.at % all] = x;
        let out = self.line[(self.at + 1) % all];
        let next = self.between.run(x.map(|v| v * self.gain));
        let loud = next.max(self.before);
        self.before = next;
        let need = if loud > self.ceiling { self.ceiling / loud } else { 1.0 };
        while self.lowest.back().is_some_and(|l| l.1 >= need) {
            self.lowest.pop_back();
        }
        self.lowest.push_back((self.at, need));
        while self.lowest.front().is_some_and(|l| l.0 + n <= self.at) {
            self.lowest.pop_front();
        }
        self.at += 1;
        let lowest = self.lowest.front().map_or(1.0, |l| l.1);
        self.open = (self.open + (1.0 - self.open) * self.release).min(lowest);
        // On average it is never above what is needed, and it gets there slowly.
        self.sum += self.open as f64 - self.recent.pop_front().unwrap_or(1.0) as f64;
        self.recent.push_back(self.open);
        let gain = (self.sum / n as f64) as f32;
        self.down = -db(gain);
        let limit = |v: f32| (v * self.gain * gain).clamp(-self.ceiling, self.ceiling);
        (out, out.map(limit))
    }
}

/// Remembers what it was given for a while.
struct Line {
    all: Vec<f32>,
    at: usize,
}

impl Line {
    fn new(samples: f32) -> Line {
        Line { all: vec![0.0; (samples as usize + 8).next_power_of_two()], at: 0 }
    }

    fn push(&mut self, v: f32) {
        self.at = (self.at + 1) & (self.all.len() - 1);
        self.all[self.at] = calm(v);
    }

    /// What it was given some samples ago. 1 is the last one.
    fn back(&self, by: f32) -> f32 {
        let by = by.clamp(2.0, self.all.len() as f32 - 4.0);
        let whole = by as usize;
        let t = by - whole as f32;
        let at = |n: usize| self.all[(self.at + 1 + self.all.len() - n) & (self.all.len() - 1)];
        let (a, b, d, e) = (at(whole - 1), at(whole), at(whole + 1), at(whole + 2));
        // Catmull-Rom.
        b + 0.5 * t * (d - a + t * (2.0 * a - 5.0 * b + 4.0 * d - e + t * (3.0 * (b - d) + e - a)))
    }
}

/// How loud the sound itself and the effect are for an amount in percent. Up to
/// half, only the effect gets louder.
fn blend(mix: f32) -> (f32, f32) {
    let m = mix / 100.0;
    ((2.0 - 2.0 * m).min(1.0), (2.0 * m).min(1.0))
}

const LINES: usize = 8;
/// How long the sound goes from wall to wall in the largest room, in seconds. No
/// two of them have much in common, or one would hear a pitch.
const WALLS: [f32; LINES] = [0.0531, 0.0593, 0.0671, 0.0739, 0.0827, 0.0893, 0.0971, 0.1033];
/// What makes one echo into many, for the left and the right.
const SCATTER: [[f32; 4]; 2] = [[0.0047, 0.0036, 0.0127, 0.0093], [0.0051, 0.0039, 0.0119, 0.0097]];

struct Reverb {
    before: [Line; 2],
    scatter: [[Line; 4]; 2],
    walls: [Line; LINES],
    /// Walls swallow the highs first.
    dull: [f32; LINES],
    /// They move a little, or it would sound like a tin.
    sway: [[f32; 2]; LINES],
    turn: [[f32; 2]; LINES],
    cut: Filter,
    shape: Shape,
    rate: f32,
    pause: f32,
    size: f32,
    lengths: [f32; LINES],
    keep: [f32; LINES],
    damp: f32,
    level: f32,
    width: f32,
    blend: (f32, f32),
}

impl Reverb {
    fn new(rate: f32) -> Reverb {
        let turn = |i: usize| {
            let a = std::f32::consts::TAU * (0.31 + 0.083 * i as f32) / rate;
            [a.cos(), a.sin()]
        };
        let begin = |i: usize| {
            let a = std::f32::consts::TAU * i as f32 / LINES as f32;
            [a.cos(), a.sin()]
        };
        Reverb {
            before: [Line::new(0.21 * rate), Line::new(0.21 * rate)],
            scatter: SCATTER.map(|s| s.map(|s| Line::new(s * rate))),
            walls: WALLS.map(|s| Line::new((s + 0.001) * rate)),
            dull: [0.0; LINES],
            sway: std::array::from_fn(begin),
            turn: std::array::from_fn(turn),
            cut: Filter::default(),
            shape: Shape::low_cut(140.0, 0.707, rate as f64),
            rate,
            pause: 0.0,
            size: 1.0,
            lengths: [0.0; LINES],
            keep: [0.0; LINES],
            damp: 1.0,
            level: 1.0,
            width: 1.0,
            blend: (1.0, 0.0),
        }
    }

    fn set(&mut self, v: &[f32; MOST]) {
        let [mix, time, size, before, tone, low_cut, width, ..] = *v;
        self.pause = before / 1000.0 * self.rate;
        self.size = 0.1 + 0.9 * size / 100.0;
        self.lengths = WALLS.map(|s| s * self.size * self.rate);
        // A thousandth is left after that time.
        self.keep = self.lengths.map(|l| 10f32.powf(-3.0 * l / self.rate / time));
        let hz = 900.0 * 18f32.powf(tone / 100.0);
        self.damp = 1.0 - (-std::f32::consts::TAU * hz / self.rate).exp();
        // As loud as what goes in, however long it is.
        let kept = self.keep.iter().map(|k| k * k).sum::<f32>() / LINES as f32;
        self.level = 0.78 * (1.0 - kept).sqrt();
        self.shape = Shape::low_cut(low_cut as f64, 0.707, self.rate as f64);
        self.width = width / 100.0;
        self.blend = blend(mix);
        for [c, s] in &mut self.sway {
            let k = 1.0 / c.hypot(*s).max(1e-6);
            (*c, *s) = (*c * k, *s * k);
        }
    }

    fn run(&mut self, x: Frame) -> Frame {
        let y = self.cut.run(&self.shape, x.map(f64::from)).map(|v| v as f32);
        let mut into = [0.0; 2];
        for c in 0..2 {
            self.before[c].push(y[c]);
            let mut v = self.before[c].back(self.pause + 2.0);
            for (line, s) in self.scatter[c].iter_mut().zip(SCATTER[c]) {
                let old = line.back(s * self.size.max(0.25) * self.rate);
                let new = v + 0.62 * old;
                line.push(new);
                v = old - 0.62 * new;
            }
            into[c] = v;
        }
        let mut f = [0.0; LINES];
        for i in 0..LINES {
            let ([c, s], [tc, ts]) = (self.sway[i], self.turn[i]);
            self.sway[i] = [c * tc - s * ts, c * ts + s * tc];
            let sway = self.rate * 0.00012 * (1.0 + s);
            let v = self.walls[i].back(self.lengths[i] + sway);
            self.dull[i] = calm(self.dull[i] + (v - self.dull[i]) * self.damp);
            f[i] = self.dull[i] * self.keep[i];
        }
        let side = |c: usize| 0.5 * (f[c] - f[c + 2] + f[c + 4] - f[c + 6]);
        let tail = [side(0), side(1)];
        // Every wall gets something from all others.
        for gap in [1, 2, 4] {
            for i in (0..LINES).filter(|i| i & gap == 0) {
                (f[i], f[i + gap]) = (f[i] + f[i + gap], f[i] - f[i + gap]);
            }
        }
        for (i, line) in self.walls.iter_mut().enumerate() {
            let sign = if i & 2 == 0 { 1.0 } else { -1.0 };
            line.push(f[i] * 0.353_553_4 + into[i & 1] * self.level * sign);
        }
        let near = 0.35 * self.level.min(0.6);
        let wet = [tail[0] * 1.6 + into[0] * near, tail[1] * 1.6 + into[1] * near];
        let (mid, off) = ((wet[0] + wet[1]) / 2.0, (wet[0] - wet[1]) / 2.0 * self.width);
        let (dry, much) = self.blend;
        [x[0] * dry + (mid + off) * much, x[1] * dry + (mid - off) * much]
    }
}

struct Delay {
    lines: [Line; 2],
    dull: [f32; 2],
    rate: f32,
    time: f32,
    again: f32,
    damp: f32,
    sides: f32,
    blend: (f32, f32),
}

impl Delay {
    fn new(rate: f32) -> Delay {
        let line = || Line::new(2.05 * rate);
        let (lines, dull) = ([line(), line()], [0.0; 2]);
        Delay { lines, dull, rate, time: 0.0, again: 0.0, damp: 1.0, sides: 0.0, blend: (1.0, 0.0) }
    }

    fn set(&mut self, v: &[f32; MOST]) {
        let [mix, time, again, high_cut, sides, ..] = *v;
        (self.time, self.again) = (time / 1000.0 * self.rate, again / 100.0);
        self.damp = match Kind::Delay.knobs()[3].is_off(high_cut) {
            true => 1.0,
            false => 1.0 - (-std::f32::consts::TAU * high_cut / self.rate).exp(),
        };
        (self.sides, self.blend) = (sides, blend(mix));
    }

    fn run(&mut self, x: Frame) -> Frame {
        for c in 0..2 {
            self.dull[c] = calm(self.dull[c] + (self.lines[c].back(self.time) - self.dull[c]) * self.damp);
        }
        let (d, k) = (self.dull, self.again);
        let same = [x[0] + d[0] * k, x[1] + d[1] * k];
        // First on the left, then on the right, and back.
        let jump = [(x[0] + x[1]) / 2.0 + d[1] * k, d[0] * k.max(0.5)];
        for c in 0..2 {
            self.lines[c].push(same[c] + (jump[c] - same[c]) * self.sides);
        }
        let (dry, much) = self.blend;
        [x[0] * dry + d[0] * much, x[1] * dry + d[1] * much]
    }
}

enum Works {
    Eq(Box<Eq>),
    Compressor(Compressor),
    Limiter(Box<Limiter>),
    Reverb(Box<Reverb>),
    Delay(Box<Delay>),
}

impl Works {
    fn new(kind: Kind, rate: f32) -> Works {
        match kind {
            Kind::Eq => Works::Eq(Default::default()),
            Kind::Compressor => Works::Compressor(Default::default()),
            Kind::Limiter => Works::Limiter(Box::new(Limiter::new(rate))),
            Kind::Reverb => Works::Reverb(Box::new(Reverb::new(rate))),
            Kind::Delay => Works::Delay(Box::new(Delay::new(rate))),
        }
    }
}

/// What a compressor goes by.
#[derive(Clone, Copy)]
pub(super) enum Heard<'a> {
    Own,
    Other(&'a [Frame]),
    /// Something else that is not there.
    Nothing,
}

/// An effect at work.
pub(super) struct Unit {
    pub id: u64,
    kind: Kind,
    rate: f32,
    works: Works,
    /// Where the knobs are. They turn slowly, so that nobody hears a crackle.
    now: [f32; MOST],
    listens: bool,
    tick: usize,
    /// How much of it there is: 0 is off.
    much: f32,
}

impl Unit {
    pub fn new(e: &Effect, rate: f32) -> Unit {
        let listens = e.listens.is_some();
        let (works, much) = (Works::new(e.kind, rate), if e.on { 1.0 } else { 0.0 });
        let mut u = Unit { id: e.id, kind: e.kind, rate, works, now: *e.values(), listens, tick: 0, much };
        u.set();
        u
    }

    /// One that nothing is heard of yet, for an effect that comes while
    /// something plays.
    pub fn off(e: &Effect, rate: f32) -> Unit {
        Unit { much: 0.0, ..Unit::new(e, rate) }
    }

    pub fn is_heard(&self) -> bool {
        self.much > 0.0
    }

    /// How much later the sound comes out of an effect.
    pub fn late(kind: Kind, rate: f32) -> usize {
        if kind == Kind::Limiter {
            Limiter::late(rate)
        } else {
            0
        }
    }

    /// By how much it turns the sound down at the moment, in dB.
    pub fn down(&self) -> f32 {
        let down = match &self.works {
            Works::Compressor(c) => c.down,
            Works::Limiter(l) => l.down,
            _ => 0.0,
        };
        down * self.much
    }

    fn set(&mut self) {
        let (v, rate) = (&self.now, self.rate);
        match &mut self.works {
            Works::Eq(e) => e.shapes = eq(v, rate as f64),
            Works::Compressor(c) => c.set(v, self.listens, rate),
            Works::Limiter(l) => {
                (l.gain, l.ceiling, l.release) = (from_db(v[0]), from_db(v[1]), pace(v[2] / 1000.0, rate))
            }
            Works::Reverb(r) => r.set(v),
            Works::Delay(d) => d.set(v),
        }
    }

    /// Turns the knobs a little further towards where they should be.
    fn follow(&mut self, e: &Effect) {
        let mut moved = std::mem::replace(&mut self.listens, e.listens.is_some()) != self.listens;
        for ((now, to), knob) in self.now.iter_mut().zip(e.values()).zip(self.kind.knobs()) {
            if *now == *to {
                continue;
            }
            moved = true;
            let far = matches!((self.kind, knob.key), (Kind::Delay, "time") | (Kind::Reverb, "size" | "before"));
            let step = pace(if far { 0.12 } else { 0.012 }, self.rate / TICK as f32);
            let near = (knob.range.1 - knob.range.0) * 1e-5;
            *now = if (*to - *now).abs() < near { *to } else { *now + (*to - *now) * step };
        }
        if moved {
            self.set();
        }
    }

    pub fn run(&mut self, e: &Effect, heard: Heard, sound: &mut [Frame]) {
        let late = matches!(self.works, Works::Limiter(_));
        if !e.on && self.much == 0.0 && !late {
            return;
        }
        for (i, s) in sound.iter_mut().enumerate() {
            if self.tick == 0 {
                self.follow(e);
            }
            self.tick = (self.tick + 1) % TICK;
            let x = *s;
            let (dry, wet) = match &mut self.works {
                Works::Eq(q) => (x, q.run(x)),
                Works::Compressor(c) => {
                    let heard = match heard {
                        Heard::Own => x,
                        Heard::Other(o) => o[i],
                        Heard::Nothing => [0.0; 2],
                    };
                    (x, c.run(x, heard))
                }
                Works::Limiter(l) => l.run(x),
                Works::Reverb(r) => (x, r.run(x)),
                Works::Delay(d) => (x, d.run(x)),
            };
            self.much = (self.much + if e.on { 1.0 } else { -1.0 } / 512.0).clamp(0.0, 1.0);
            *s = if self.much == 1.0 { wet } else { [0, 1].map(|c| dry[c] + (wet[c] - dry[c]) * self.much) };
        }
        if self.much == 0.0 && !late {
            // Nothing of what was heard before comes back when it is switched on.
            self.works = Works::new(self.kind, self.rate);
            self.set();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn sine(hz: f32, level: f32, seconds: f32) -> Vec<Frame> {
        let v = |i: usize| level * (i as f32 / RATE * hz * std::f32::consts::TAU).sin();
        (0..(seconds * RATE) as usize).map(|i| [v(i); 2]).collect()
    }
    /// The same noise each time, up to `level`.
    fn noise(level: f32, seconds: f32) -> Vec<Frame> {
        let mut n = 0x2545_F491u32;
        let mut next = move || {
            n ^= n << 13;
            n ^= n >> 17;
            n ^= n << 5;
            (n as f32 / u32::MAX as f32 * 2.0 - 1.0) * level
        };
        (0..(seconds * RATE) as usize).map(|_| [next(), next()]).collect()
    }
    fn power(s: &[Frame]) -> f32 {
        let sum: f64 = s.iter().flatten().map(|v| (*v as f64).powi(2)).sum();
        db((sum / (2 * s.len()) as f64).sqrt() as f32)
    }
    fn peak(s: &[Frame]) -> f32 {
        s.iter().map(|f| loudest(*f)).fold(0.0, f32::max)
    }
    fn effect(kind: Kind, values: &[(&str, f32)]) -> Effect {
        let mut e = Effect::new(kind);
        values.iter().for_each(|(k, v)| e.set(k, *v));
        e
    }
    fn through(e: &Effect, mut sound: Vec<Frame>) -> Vec<Frame> {
        Unit::new(e, RATE).run(e, Heard::Own, &mut sound);
        sound
    }

    #[test]
    fn all_of_them_come_to_rest() {
        // Numbers that are almost nothing are many times slower than others.
        for kind in Kind::ALL {
            let e = effect(kind, &[("low_cut", 80.0), ("low", 3.0), ("time", 0.3), ("release", 50.0)]);
            let mut u = Unit::new(&e, RATE);
            u.run(&e, Heard::Own, &mut noise(0.5, 0.5));
            for second in 0..60 {
                let mut out = vec![[0.0; 2]; RATE as usize];
                u.run(&e, Heard::Own, &mut out);
                let held = [u.down()];
                let held = held.iter().chain(match &u.works {
                    Works::Compressor(c) => std::slice::from_ref(&c.loud),
                    Works::Reverb(r) => &r.dull[..],
                    Works::Delay(d) => &d.dull[..],
                    _ => &[],
                });
                let all = held.chain(out.iter().flatten());
                assert!(all.clone().all(|v| *v == 0.0 || v.is_normal()), "{kind:?} after {second} s");
            }
            let mut out = vec![[0.0; 2]; 100];
            u.run(&e, Heard::Own, &mut out);
            assert_eq!(peak(&out), 0.0, "{kind:?}");
        }
    }

    #[test]
    fn it_does_not_matter_how_large_the_pieces_are() {
        for kind in Kind::ALL {
            let e = effect(kind, &[("threshold", -30.0), ("mid", 6.0), ("gain", 6.0), ("mix", 50.0)]);
            let sound = noise(0.8, 0.4);
            let whole = through(&e, sound.clone());
            let (mut u, mut parts) = (Unit::new(&e, RATE), sound);
            let mut rest = &mut parts[..];
            for n in [1usize, 7, 480, 33, 1000].iter().cycle() {
                let (now, later) = rest.split_at_mut((*n).min(rest.len()));
                u.run(&e, Heard::Own, now);
                rest = later;
                if rest.is_empty() {
                    break;
                }
            }
            assert!(whole == parts, "{kind:?}");
        }
    }

    #[test]
    fn an_eq_does_what_is_drawn() {
        let presets = Kind::Eq.presets().iter().map(|p| {
            let mut e = Effect::new(Kind::Eq);
            e.use_preset(p);
            e
        });
        for e in presets.chain([effect(Kind::Eq, &[("high", -9.0), ("low", 12.0), ("mid", -12.0)])]) {
            for hz in [50.0, 120.0, 400.0, 1500.0, 5000.0, 11_000.0] {
                let out = through(&e, sine(hz, 0.1, 1.0));
                let got = power(&out[24_000..]) - power(&sine(hz, 0.1, 1.0));
                let want = eq_at(&e, hz);
                let close = if want < -30.0 { 1.0 } else { 0.4 };
                assert!((got - want).abs() < close || (got < -60.0 && want < -60.0), "{hz}: {got} {want}");
            }
        }
        let (flat, low) = (Effect::new(Kind::Eq), effect(Kind::Eq, &[("low", 6.0)]));
        assert_eq!(eq_at(&flat, 300.0), 0.0);
        assert!((eq_at(&low, 25.0) - 6.0).abs() < 0.3 && eq_at(&low, 4000.0).abs() < 0.1);
        let high = effect(Kind::Eq, &[("high", 6.0)]);
        assert!((eq_at(&high, 19_000.0) - 6.0).abs() < 0.4 && eq_at(&high, 300.0).abs() < 0.1);
        let bell = effect(Kind::Eq, &[("mid", -9.0), ("mid_at", 1000.0)]);
        assert!((eq_at(&bell, 1000.0) + 9.0).abs() < 0.01);
    }

    #[test]
    fn a_compressor_holds_back_what_is_loud() {
        let e = effect(Kind::Compressor, &[("threshold", -20.0), ("ratio", 4.0)]);
        let quiet = through(&e, sine(300.0, from_db(-30.0), 1.0));
        assert!((db(peak(&quiet)) + 30.0).abs() < 0.1);
        // 16 dB above it: 4 are left of that.
        let loud = through(&e, sine(300.0, from_db(-4.0), 1.0));
        assert!((db(peak(&loud[40_000..])) + 16.0).abs() < 1.0, "{}", db(peak(&loud[40_000..])));
        assert!(db(peak(&loud[..100])) > -8.0, "the first moment gets through");
    }

    #[test]
    fn music_gives_way_to_speech() {
        let mut e = effect(Kind::Compressor, &[("threshold", -40.0), ("amount", 12.0), ("release", 300.0)]);
        e.listens = Some(1);
        let (speech, silence) = (sine(200.0, 0.3, 1.0), vec![[0.0; 2]; 96_000]);
        let voice = [&speech[..], &silence].concat();
        let mut music = sine(500.0, 0.5, 3.0);
        let mut u = Unit::new(&e, RATE);
        u.run(&e, Heard::Other(&voice), &mut music);
        let at = |s: f32| db(peak(&music[(s * RATE) as usize..][..480]) / 0.5);
        assert!((at(0.9) + 12.0).abs() < 0.3 && at(2.9).abs() < 0.1 && at(0.0) > -3.0, "{} {}", at(0.9), at(2.9));
        let mut alone = sine(500.0, 0.5, 0.5);
        Unit::new(&e, RATE).run(&e, Heard::Nothing, &mut alone);
        assert_eq!(alone, sine(500.0, 0.5, 0.5));
    }

    #[test]
    fn nothing_gets_past_a_limiter() {
        let e = effect(Kind::Limiter, &[("gain", 12.0), ("ceiling", -1.0)]);
        let mut sound = noise(0.9, 0.5);
        // Its peaks lie between the samples.
        sound.extend((0..24_000).map(|i| [0.9 * (i as f32 * std::f32::consts::FRAC_PI_2 + 0.785).sin(); 2]));
        sound[10_000] = [1.0, -1.0];
        let out = through(&e, sound);
        assert!(db(peak(&out)) <= -0.999, "{}", db(peak(&out)));
        let mut b = Between::new();
        let real = out.iter().map(|f| b.run(*f)).fold(0.0, f32::max);
        assert!(db(real) < -0.9, "{}", db(real));
        // What is not too loud only comes later.
        let (e, quiet) = (Effect::new(Kind::Limiter), sine(700.0, 0.5, 0.2));
        let (out, late) = (through(&e, quiet.clone()), Unit::late(Kind::Limiter, RATE));
        assert!(out[late..].iter().zip(&quiet).all(|(a, b)| (a[0] - b[0]).abs() < 1e-6));
        // Switched off it is just as late, so that nothing jumps.
        let off = Effect { on: false, ..effect(Kind::Limiter, &[("gain", 20.0)]) };
        assert!(through(&off, quiet.clone())[late..].iter().zip(&quiet).all(|(a, b)| a == b));
    }

    #[test]
    fn a_reverb_is_as_long_as_it_says_and_dies_away() {
        for (time, size) in [(0.5, 15.0), (1.6, 45.0), (5.0, 90.0), (12.0, 100.0)] {
            let e = effect(Kind::Reverb, &[("mix", 100.0), ("time", time), ("size", size), ("tone", 100.0)]);
            let mut sound = noise(0.5, 0.05);
            sound.resize(((time * 1.2 + 0.5) * RATE) as usize, [0.0; 2]);
            let out = through(&e, sound);
            let at = |s: f32| power(&out[(s * RATE) as usize..][..(0.1 * RATE) as usize]);
            let (a, b) = (0.2 + time * 0.1, 0.2 + time * 0.5);
            // 60 dB in all of its time.
            let falls = (at(a) - at(b)) / (b - a) * time;
            assert!((40.0..85.0).contains(&falls), "{time} s, {size} %: {falls} dB");
        }
        // As loud as what went in, in any room. Not of everything there is as much
        // in the highs as in noise.
        let voice = through(&effect(Kind::Eq, &[("high_cut", 1500.0), ("low_cut", 150.0)]), noise(0.5, 8.0));
        let mut wrong = Vec::new();
        for p in Kind::Reverb.presets() {
            let mut e = Effect::new(Kind::Reverb);
            e.use_preset(p);
            e.set("mix", 100.0);
            let from = RATE as usize * 6;
            let got = power(&through(&e, voice.clone())[from..]) - power(&voice[from..]);
            wrong.push((p.name, got));
        }
        assert!(wrong.iter().all(|w| (-5.0..3.0).contains(&w.1)), "{wrong:?}");
    }

    #[test]
    fn echoes_come_when_they_should() {
        let mut click = vec![[0.0; 2]; 96_000];
        click[0] = [1.0; 2];
        let e = effect(Kind::Delay, &[("mix", 100.0), ("time", 500.0), ("again", 50.0), ("high_cut", 20_000.0)]);
        let out = through(&e, click.clone());
        let loud: Vec<usize> = (0..out.len()).filter(|i| loudest(out[*i]) > 0.1).collect();
        assert_eq!(loud, [24_000, 48_000, 72_000]);
        assert!((out[24_000][0] - 1.0).abs() < 1e-6 && (out[48_000][1] - 0.5).abs() < 1e-6);
        let mut e = e;
        e.set("sides", 1.0);
        let out = through(&e, click.clone());
        assert!(out[24_000][0] > 0.9 && out[24_000][1] == 0.0 && out[48_000][0] == 0.0 && out[48_000][1] > 0.4);
        // The sound itself is still there with less of it.
        e.set("mix", 30.0);
        assert_eq!(through(&e, click)[0], [1.0; 2]);
    }

    #[test]
    fn turning_a_knob_does_not_crackle() {
        for (kind, key, from, to) in [
            (Kind::Eq, "low", 0.0, 12.0),
            (Kind::Limiter, "gain", 0.0, 6.0),
            (Kind::Compressor, "gain", 0.0, 12.0),
            (Kind::Reverb, "size", 20.0, 90.0),
            (Kind::Delay, "time", 200.0, 300.0),
        ] {
            let (a, b) = (effect(kind, &[(key, from)]), effect(kind, &[(key, to)]));
            let mut sound = sine(100.0, 0.2, 1.0);
            let mut u = Unit::new(&a, RATE);
            let (first, rest) = sound.split_at_mut(24_000);
            let (second, third) = rest.split_at_mut(12_000);
            u.run(&a, Heard::Own, first);
            u.run(&b, Heard::Own, second);
            // And off, all of a sudden.
            u.run(&Effect { on: false, ..b }, Heard::Own, third);
            let jump = sound.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
            assert!(jump < 0.03, "{kind:?}: {jump}");
        }
    }
}
