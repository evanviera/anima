//! Sound while playing and scrubbing. The picture sets the pace: what is heard
//! is worked out from the same clock that chooses the frames, so the two can
//! never drift apart.

pub mod microphone;
#[cfg_attr(any(target_os = "windows", target_os = "macos"), path = "system.rs")]
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), path = "alsa.rs")]
mod output;

use crate::app::App;
use anima_core::sound::{Clip, Engine, Meters, Mix};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The sound may be this far off, in seconds, before it jumps to catch up.
const SLACK: f64 = 0.035;
/// How long the device is kept open after the last sound.
const IDLE: Duration = Duration::from_secs(60);
/// Samples to fade in or out, against clicks.
const FADE: f32 = 256.0;
const UNKNOWN: f64 = f64::NEG_INFINITY;

struct Playing {
    engine: Engine,
    /// What it goes on with once it is silent, as it cannot do so at once.
    next: Option<Mix>,
    /// Time in the mix that is heard at `began`.
    from: f64,
    part: Range<f64>,
    looped: bool,
    /// Twice as fast is 2, below 0 is backwards.
    speed: f64,
    began: Instant,
    /// Seconds since `began` of the next sample. [`UNKNOWN`] at first, so that
    /// the first samples are put in exactly the right place.
    clock: f64,
    gain: f32,
    ending: bool,
}

impl Playing {
    fn new(mix: Mix, from: f64, part: Range<f64>, looped: bool, speed: f64, began: Instant) -> Playing {
        let (engine, clock) = (Engine::new(mix).measure(), UNKNOWN);
        Playing { engine, next: None, from, part, looped, speed, began, clock, gain: 0.0, ending: false }
    }
}

struct State {
    playing: Option<Playing>,
    /// Somebody wants the device to be open.
    wanted: bool,
    used: Instant,
    /// The device asks for samples.
    open: bool,
    /// Time between handing over a sample and hearing it.
    delay: f64,
    error: Option<String>,
}

impl State {
    /// The next samples for the device. The first one is heard in `delay`
    /// seconds from `now`.
    fn fill(&mut self, now: Instant, delay: f64, rate: u32, out: &mut [[f32; 2]]) {
        out.fill([0.0; 2]);
        self.open = true;
        self.delay += (delay.clamp(0.0, 0.5) - self.delay) * 0.2;
        let Some(p) = &mut self.playing else { return };
        self.used = now;
        let since = match now.checked_duration_since(p.began) {
            Some(d) => d.as_secs_f64(),
            None => -(p.began - now).as_secs_f64(),
        };
        let want = since + delay;
        if (p.clock - want).abs() > SLACK {
            p.clock = want;
            p.gain = 0.0;
        }
        let stopped = p.ending || p.next.is_some();
        let (step, len) = (1.0 / rate as f64, (p.part.end - p.part.start).max(1e-3));
        let (fast, back) = (p.speed.abs().max(0.05), p.speed < 0.0);
        // Where in the part it starts, counted in the direction it plays.
        let first = if back { p.part.end - p.from } else { p.from - p.part.start };
        let mut done = ((-p.clock / step).ceil().max(0.0) as usize).min(out.len());
        p.clock += done as f64 * step;
        // Where the piece is over, counted from here; perhaps much later.
        let end = match p.looped {
            true => usize::MAX,
            false => done + (((len - first) / fast - p.clock) / step).ceil().max(0.0) as usize,
        };
        while done < out.len() {
            let mut t = first + p.clock * fast;
            if p.looped {
                t = t.rem_euclid(len);
            }
            let left = ((len - t) / (step * fast)).ceil();
            if left <= 0.0 && !p.looped {
                p.ending = true;
                break;
            }
            let n = (left.max(1.0) as usize).min(out.len() - done);
            let (time, way) = if back { (p.part.end - t, -step * fast) } else { (p.part.start + t, step * fast) };
            let round = p.looped.then_some(&p.part);
            p.engine.render(time, way, rate, round, &mut out[done..done + n]);
            p.clock += n as f64 * step;
            done += n;
        }
        for (i, s) in out[..done].iter_mut().enumerate() {
            let falls = stopped || i.saturating_add(FADE as usize) >= end;
            p.gain = (p.gain + if falls { -1.0 } else { 1.0 } / FADE).clamp(0.0, 1.0);
            *s = s.map(|v| (v * p.gain).clamp(-1.0, 1.0));
        }
        if let Some(mix) = p.next.take_if(|_| p.gain == 0.0) {
            p.engine = Engine::new(mix).measure();
        }
        if p.ending && (p.gain == 0.0 || done < out.len()) {
            self.playing = None;
        }
    }

    fn idle(&self) -> bool {
        self.playing.is_none() && self.used.elapsed() > IDLE
    }
}

/// What the program and the sound thread have in common.
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens the device when it is needed and closes it when it is not.
    fn run(self: &Arc<Self>) {
        loop {
            let mut s = self.lock();
            while !s.wanted {
                s = self.wake.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
            s.wanted = false;
            s.used = Instant::now();
            drop(s);
            let result = output::run(self);
            let mut s = self.lock();
            s.open = false;
            if let Err(e) = result {
                log::warn!("sound output: {e}");
                // A device that was unplugged is replaced by the next one.
                s.wanted = s.playing.is_some() && s.error.is_none();
                s.error = Some(e);
            }
            drop(s);
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

pub struct Speaker {
    shared: Arc<Shared>,
    started: bool,
}

impl Default for Speaker {
    fn default() -> Self {
        let state = State { playing: None, wanted: false, open: false, used: Instant::now(), delay: 0.03, error: None };
        Speaker { shared: Arc::new(Shared { state: Mutex::new(state), wake: Condvar::new() }), started: false }
    }
}

impl Speaker {
    /// Opens the device, so that it is ready when playback starts.
    fn warm_up(&mut self) {
        if !self.started {
            self.started = true;
            let shared = self.shared.clone();
            let thread = std::thread::Builder::new().name("sound".into());
            if let Err(e) = thread.spawn(move || shared.run()) {
                log::warn!("sound thread: {e}");
            }
        }
        let mut s = self.shared.lock();
        s.wanted = true;
        s.used = Instant::now();
        drop(s);
        self.shared.wake.notify_all();
    }

    /// Starts at `from` seconds. Returns how long it takes until something is
    /// heard, for the picture to wait.
    pub fn play(&mut self, mix: Mix, from: f64, part: Range<f64>, looped: bool, speed: f64) -> f64 {
        let mut s = self.shared.lock();
        // The next samples are asked for a moment from now, or once the device
        // is open; nothing of the beginning should be lost until then.
        let delay = if s.open { (s.delay + 0.02).min(0.25) } else { 0.15 };
        let began = Instant::now() + Duration::from_secs_f64(delay);
        s.playing = Some(Playing::new(mix, from, part, looped, speed, began));
        s.error = None;
        drop(s);
        self.warm_up();
        delay
    }

    /// Other sounds, at the same time.
    pub fn change(&self, mix: Mix) {
        if let Some(p) = &mut self.shared.lock().playing {
            p.next = None;
            if p.engine.can_become(&mix) {
                p.engine.change(mix);
            } else {
                p.next = Some(mix);
            }
        }
    }

    /// How loud everything is right now, if something plays.
    pub fn meters(&self) -> Option<Meters> {
        self.shared.lock().playing.as_ref().map(|p| p.engine.meters())
    }

    pub fn stop(&self) {
        if let Some(p) = &mut self.shared.lock().playing {
            p.ending = true;
        }
    }
}

/// Reads clips in the background, so that they are ready to be heard and seen.
/// Many can take long, and nobody has to wait for them to open or save.
pub fn prepare(clips: Vec<Arc<Clip>>, ctx: &egui::Context) {
    static POOL: LazyLock<rayon::ThreadPool> = LazyLock::new(|| {
        let name = |i| format!("sounds {i}");
        rayon::ThreadPoolBuilder::new().num_threads(2).thread_name(name).build().expect("threads")
    });
    static BEGUN: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(Default::default);
    for clip in clips.into_iter().filter(|c| c.ready().is_none() && c.lost().is_none()) {
        if !BEGUN.lock().unwrap_or_else(PoisonError::into_inner).insert(clip.id) {
            continue;
        }
        let ctx = ctx.clone();
        POOL.spawn(move || {
            clip.audio();
            ctx.request_repaint();
        });
    }
}

impl App {
    /// Starts the sound that goes with the player.
    pub fn play_sound(&mut self) {
        let place = self.film_under();
        let Some(p) = &mut self.player else { return };
        let (mix, from, part) = p.sound(&self.project, self.prefs.film.under, place.as_deref());
        if mix.is_empty() {
            return;
        }
        let looped = p.goes_around(&self.prefs);
        let delay = self.speaker.play(mix, from, part, looped, 1.0);
        p.wait(delay);
    }

    /// After a change to the sounds while they are playing.
    pub fn refresh_sound(&mut self) {
        if let Some(p) = &self.player {
            let place = self.film_under();
            self.speaker.change(p.sound(&self.project, self.prefs.film.under, place.as_deref()).0);
        }
    }

    /// Lets one hear the frame the playhead was dragged to.
    pub fn scrub_sound(&mut self) {
        if !self.prefs.scrub_sound || self.player.is_some() {
            return;
        }
        let under = self.film_under().filter(|_| self.prefs.film.under);
        let mix = Mix::shot(&self.project, self.cursor.shot, under.as_deref());
        if mix.is_empty() {
            return;
        }
        let fps = self.project.fps.max(1.0) as f64;
        let from = self.cursor.frame as f64 / fps;
        self.speaker.play(mix, from, from..from + (1.0 / fps).max(0.07), false, 1.0);
    }

    /// Reads all sounds of the project and opens the device if there are any.
    pub fn prepare_sounds(&mut self) {
        let p = &self.project;
        let mut clips: Vec<Arc<Clip>> = p.clips().into_iter().cloned().collect();
        p.loaded_scenes().iter().for_each(|l| clips.extend(l.project.clips().into_iter().cloned()));
        if !clips.is_empty() {
            prepare(clips, &self.files.ctx);
            self.speaker.warm_up();
        }
    }

    pub fn report_sound_errors(&mut self) {
        let error = self.speaker.shared.lock().error.take();
        if let Some(e) = error {
            self.error(format!("No sound: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::sound::Sound;
    use anima_core::{Instance, Layer, Project};

    /// A wave file with these samples.
    fn wav(n: u32, sample: impl Fn(u32) -> i16) -> Vec<u8> {
        let (mut wav, rate) = (Vec::new(), 48_000u32);
        wav.extend(b"RIFF");
        wav.extend((36 + n * 2).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend(rate.to_le_bytes());
        wav.extend((rate * 2).to_le_bytes());
        wav.extend(b"\x02\0\x10\0data");
        wav.extend((n * 2).to_le_bytes());
        wav.extend((0..n).flat_map(|i| sample(i).to_le_bytes()));
        wav
    }

    /// A second of sound that gets louder and louder.
    fn ramp() -> Mix {
        let wav = wav(48_000, |i| (i / 2) as i16);
        let mut p = Project::new("p", 8, 8, 24.0);
        p.shot_mut(0).layers = vec![Arc::new(Layer::with_instances("a", 0, vec![Instance::blank(24)]))];
        p.sounds.push(Sound::new(Arc::new(Clip::new("ramp", wav)), 0));
        let mix = Mix::project(&p, true, None);
        mix.prepare();
        mix
    }

    /// Time in the ramp that a sample comes from.
    fn time(s: [f32; 2]) -> f64 {
        s[0] as f64 * 32768.0 / 24_000.0
    }

    #[test]
    fn sound_follows_the_clock() {
        let began = Instant::now();
        let at = |ms: u64| began + Duration::from_millis(ms);
        let playing = Playing::new(ramp(), 0.25, 0.2..0.8, true, 1.0, began);
        let mut s = State { playing: Some(playing), wanted: false, open: false, used: began, delay: 0.0, error: None };
        let mut out = vec![[0.0; 2]; 480];
        let mut last = |s: &mut State, ms: u64, delay: f64| {
            s.fill(at(ms), delay, 48_000, &mut out);
            time(out[479])
        };
        let close = |a: f64, b: f64| assert!((a - b).abs() < 2e-3, "{a} {b}");
        close(last(&mut s, 0, 0.0), 0.26);
        close(last(&mut s, 10, 0.0), 0.27);
        // A little late: no jump. A lot: it catches up.
        close(last(&mut s, 45, 0.0), 0.28);
        close(last(&mut s, 200, 0.0), 0.46);
        // The device needs some time as well.
        close(last(&mut s, 210, 0.1), 0.57);
        // Round and round: 0.25 + 0.65 is past the end.
        close(last(&mut s, 640, 0.0), 0.3);
        // It ends without a click, and stays silent.
        s.playing.as_mut().unwrap().ending = true;
        close(last(&mut s, 650, 0.0), 0.0);
        assert!(s.playing.is_none());
    }

    #[test]
    fn pieces_fade_out_across_buffers() {
        let began = Instant::now();
        // Two buffers exactly.
        let playing = Playing::new(ramp(), 0.5, 0.5..0.52, false, 1.0, began);
        let mut s = State { playing: Some(playing), wanted: false, open: false, used: began, delay: 0.0, error: None };
        let mut heard = Vec::new();
        for ms in [0, 10, 20] {
            let mut out = vec![[0.0; 2]; 480];
            s.fill(began + Duration::from_millis(ms), 0.0, 48_000, &mut out);
            heard.extend(out);
        }
        assert!(s.playing.is_none());
        let jump = heard.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.003, "a click: {jump}");
        assert!((time(heard[480]) - 0.51).abs() < 2e-3);
    }

    #[test]
    fn a_short_piece_ends_by_itself() {
        let began = Instant::now() + Duration::from_millis(5);
        let playing = Playing { gain: 1.0, ..Playing::new(ramp(), 0.5, 0.5..0.52, false, 1.0, began) };
        let mut s = State { playing: Some(playing), wanted: false, open: false, used: began, delay: 0.0, error: None };
        let mut out = vec![[0.0; 2]; 1440];
        s.fill(began - Duration::from_millis(5), 0.0, 48_000, &mut out);
        assert_eq!(out[230], [0.0; 2], "not yet");
        assert!((time(out[720]) - 0.51).abs() < 2e-3, "{}", time(out[720]));
        assert!(out[1199][0].abs() < 0.01, "faded out");
        assert_eq!(out[1210], [0.0; 2], "over");
        assert!(s.playing.is_none());
    }

    #[test]
    fn faster_and_backwards() {
        let play = |speed: f64, looped: bool, ms: u64| {
            let began = Instant::now();
            let playing = Playing::new(ramp(), 0.5, 0.2..0.8, looped, speed, began);
            let mut s =
                State { playing: Some(playing), wanted: false, open: false, used: began, delay: 0.0, error: None };
            let mut out = vec![[0.0; 2]; 480];
            s.fill(began + Duration::from_millis(ms), 0.0, 48_000, &mut out);
            (time(out[479]), s.playing.is_some())
        };
        let close = |a: (f64, bool), b: f64| assert!((a.0 - b).abs() < 2e-3, "{a:?} {b}");
        close(play(2.0, false, 0), 0.52);
        close(play(-1.0, false, 0), 0.49);
        close(play(-2.0, false, 40), 0.4);
        close(play(-1.0, true, 390), 0.7);
        assert_eq!(play(-4.0, false, 100), (0.0, false), "it is over");
        close(play(4.0, true, 100), 0.34);
    }

    #[test]
    fn it_stays_in_time_at_any_speed() {
        for (speed, looped) in [(1.0, false), (2.0, false), (-1.0, false), (-2.0, true), (4.0, true), (0.5, true)] {
            let began = Instant::now();
            let playing = Playing::new(ramp(), 0.5, 0.2..0.8, looped, speed, began);
            let mut s =
                State { playing: Some(playing), wanted: false, open: false, used: began, delay: 0.0, error: None };
            for i in 0..14 {
                let mut out = vec![[0.0; 2]; 480];
                s.fill(began + Duration::from_millis(i * 10), 0.0, 48_000, &mut out);
                let p = s.playing.as_ref().expect("it goes on");
                assert!((p.clock - (i + 1) as f64 * 0.01).abs() < 1e-9 && p.gain > 0.9, "{speed} {i}");
                let want = 0.2 + (0.3 + (i + 1) as f64 * 0.01 * speed).rem_euclid(0.6);
                assert!((time(out[479]) - want).abs() < 2e-3, "{speed} {i}: {} {want}", time(out[479]));
            }
        }
    }

    #[test]
    fn other_sounds_come_without_a_click() {
        use anima_core::sound::effects::{Effect, Kind};
        let with = |volume: f32, limited: bool| {
            let mut p = Project::new("p", 8, 8, 24.0);
            p.shot_mut(0).layers = vec![Arc::new(Layer::with_instances("a", 0, vec![Instance::blank(48)]))];
            let tone = wav(96_000, |i| ((i as f64 * 0.02).sin() * 9000.0) as i16);
            p.sounds.push(Sound::new(Arc::new(Clip::new("tone", tone)), 0));
            let master = &mut p.film_mut().master;
            master.volume = volume;
            master.effects.extend(limited.then(|| Effect::new(Kind::Limiter)));
            let mix = Mix::film(&p, &p.film());
            mix.prepare();
            mix
        };
        let began = Instant::now();
        let playing = Playing::new(with(1.0, false), 0.0, 0.0..2.0, false, 1.0, began);
        let state = State { playing: Some(playing), wanted: false, open: false, used: began, delay: 0.0, error: None };
        let speaker =
            Speaker { shared: Arc::new(Shared { state: Mutex::new(state), wake: Condvar::new() }), started: true };
        let mut heard = Vec::new();
        for i in 0..40 {
            match i {
                10 => speaker.change(with(0.5, false)),
                20 => speaker.change(with(0.5, true)),
                30 => speaker.change(with(1.0, true)),
                _ => {}
            }
            let mut out = vec![[0.0; 2]; 480];
            speaker.shared.lock().fill(began + Duration::from_millis(i * 10), 0.0, 48_000, &mut out);
            heard.extend(out);
        }
        let jump = heard.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.012, "a click: {jump}");
        let loud = |i: usize| heard[i * 480..(i + 1) * 480].iter().fold(0.0, |m: f32, s| m.max(s[0]));
        let close = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert!(close(loud(8), 0.275) && close(loud(18), 0.137) && close(loud(28), 0.137) && close(loud(38), 0.275));
        let m = speaker.meters().unwrap();
        assert!(m.channels[&anima_core::film::MASTER].peak[0] > 0.26);
    }
}
