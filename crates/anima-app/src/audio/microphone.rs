//! Recording from the microphone. The device is open only while something is
//! recorded.

use super::output::listen;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Loudest samples are kept for pieces of this many seconds, to be looked at.
pub const PIECE: f64 = 0.01;

#[derive(Default)]
struct State {
    rate: u32,
    samples: Vec<[f32; 2]>,
    peaks: Vec<f32>,
    /// When the first sample was in the air.
    first: Option<Instant>,
    error: Option<String>,
}

/// What the device gives, on its way to whoever wanted it.
#[derive(Default)]
pub struct Tape {
    state: Mutex<State>,
    done: AtomicBool,
}

impl Tape {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    /// Takes samples of which the first was recorded at `at`.
    pub fn add(&self, at: Instant, rate: u32, list: impl Iterator<Item = [f32; 2]>) {
        let mut s = self.lock();
        s.first.get_or_insert(at);
        s.rate = rate;
        let piece = (rate as f64 * PIECE) as usize;
        for v in list {
            if s.samples.len().is_multiple_of(piece.max(1)) {
                s.peaks.push(0.0);
            }
            s.samples.push(v);
            let loud = v[0].abs().max(v[1].abs());
            if let Some(p) = s.peaks.last_mut() {
                *p = p.max(loud);
            }
        }
    }
}

pub struct Microphone {
    tape: Arc<Tape>,
}

/// A finished recording.
pub struct Take {
    /// A WAV file.
    pub wav: Vec<u8>,
    pub first: Instant,
    pub seconds: f64,
}

impl Microphone {
    pub fn open() -> Microphone {
        let tape = Arc::new(Tape::default());
        let (t, thread) = (tape.clone(), std::thread::Builder::new().name("microphone".into()));
        let r = thread.spawn(move || {
            if let Err(e) = listen(&t) {
                t.lock().error = Some(e);
            }
        });
        if let Err(e) = r {
            tape.lock().error = Some(e.to_string());
        }
        Microphone { tape }
    }

    pub fn error(&self) -> Option<String> {
        self.tape.lock().error.clone()
    }

    /// When the first sample was recorded.
    pub fn first(&self) -> Option<Instant> {
        self.tape.lock().first
    }

    /// The loudest sample of the last moment.
    pub fn level(&self) -> f32 {
        let s = self.tape.lock();
        s.peaks.iter().rev().take(8).copied().fold(0.0, f32::max)
    }

    /// The loudest samples of each [`PIECE`] from a time on.
    pub fn peaks(&self, from: Instant) -> Vec<f32> {
        let s = self.tape.lock();
        let Some(first) = s.first else { return Vec::new() };
        let skip = from.saturating_duration_since(first).as_secs_f64() / PIECE;
        s.peaks.iter().skip(skip as usize).copied().collect()
    }

    pub fn finish(self) -> Result<Take, String> {
        // What was said last is still in the device.
        std::thread::sleep(Duration::from_millis(60));
        self.tape.done.store(true, Ordering::Relaxed);
        let mut s = self.tape.lock();
        let error = s.error.take();
        // If it was pulled out on the way, what was recorded before is still good.
        let Some(first) = s.first.filter(|_| !s.samples.is_empty()) else {
            return Err(error.unwrap_or_else(|| "the microphone gave no sound".into()));
        };
        if s.samples.iter().all(|v| *v == [0.0; 2]) {
            return Err(SILENT.into());
        }
        Ok(Take { seconds: s.samples.len() as f64 / s.rate as f64, wav: wav(&s.samples, s.rate), first })
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.tape.done.store(true, Ordering::Relaxed);
    }
}

const SILENT: &str = if cfg!(target_os = "macos") {
    "nothing was heard at all. Allow Anima to use the microphone in System Settings, Privacy & Security, Microphone"
} else if cfg!(target_os = "windows") {
    "nothing was heard at all. Allow apps to use the microphone in Settings, Privacy, Microphone"
} else {
    "nothing was heard at all. Is the microphone switched off?"
};

/// A WAV file with 24 bits. Microphones on one of two channels, or the same on
/// both, become one channel.
fn wav(samples: &[[f32; 2]], rate: u32) -> Vec<u8> {
    let power = |c: usize| samples.iter().map(|s| (s[c] as f64).powi(2)).sum::<f64>();
    let (a, b) = (power(0), power(1));
    let same = samples.iter().all(|s| s[0] == s[1]);
    let one = if same || b < a * 1e-3 {
        Some(0)
    } else if a < b * 1e-3 {
        Some(1)
    } else {
        None
    };
    let channels = if one.is_some() { 1u32 } else { 2 };
    let size = samples.len() as u32 * channels * 3;
    let mut out = Vec::with_capacity(size as usize + 45);
    out.extend(b"RIFF");
    out.extend((36 + size + size % 2).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    out.extend((channels as u16).to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * channels * 3).to_le_bytes());
    out.extend((channels as u16 * 3).to_le_bytes());
    out.extend(b"\x18\0data");
    out.extend(size.to_le_bytes());
    let mut put = |v: f32| {
        let v = (v.clamp(-1.0, 1.0) as f64 * 8_388_607.0).round() as i32;
        out.extend(&v.to_le_bytes()[..3]);
    };
    for s in samples {
        match one {
            Some(c) => put(s[c]),
            None => s.iter().for_each(|v| put(*v)),
        }
    }
    if size % 2 == 1 {
        out.push(0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::sound::Clip;

    #[test]
    fn takes_become_files_that_can_be_read() {
        let wave = |i: usize| (i as f32 * 0.05).sin() * 0.5;
        let left: Vec<[f32; 2]> = (0..4801).map(|i| [wave(i), 0.0]).collect();
        let clip = Clip::new("voice", wav(&left, 48_000));
        let audio = clip.audio();
        assert!((audio.seconds() - 4801.0 / 48_000.0).abs() < 1e-3);
        let loud = audio.peak(0.0, 0.1).unwrap().1;
        assert!((loud - 0.5).abs() < 0.02, "as loud as it was, though it was on one side");
    }

    #[test]
    fn what_was_recorded_before_the_microphone_failed_is_kept() {
        let tape = Arc::new(Tape::default());
        let failed = |tape: &Arc<Tape>| {
            tape.lock().error = Some("it was pulled out".into());
            Microphone { tape: tape.clone() }.finish()
        };
        assert!(failed(&tape).is_err());
        tape.add(Instant::now(), 48_000, (0..4800).map(|_| [0.5, 0.5]));
        assert!(failed(&tape).is_ok());
    }

    #[test]
    fn peaks_begin_where_they_are_wanted() {
        let tape = Arc::new(Tape::default());
        let mic = Microphone { tape: tape.clone() };
        assert_eq!((mic.first(), mic.level()), (None, 0.0));
        let now = Instant::now();
        let ramp = |a: usize, n: usize| (a..a + n).map(|i| [i as f32 / 48_000.0, 0.0]);
        tape.add(now, 48_000, ramp(0, 700));
        tape.add(now + Duration::from_millis(15), 48_000, ramp(700, 1700));
        let all = mic.peaks(now);
        assert_eq!(all.len(), 5);
        assert!(all.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(mic.peaks(now + Duration::from_millis(20)), all[2..]);
        assert_eq!(mic.first(), Some(now));
        let take = mic.finish().unwrap();
        assert!((take.seconds - 0.05).abs() < 1e-9);
        assert!(tape.done());
    }
}
