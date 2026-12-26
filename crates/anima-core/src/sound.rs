//! Sound: files kept inside the project, and mixing them for playback and
//! movies.
//!
//! A [`Clip`] is a sound file, a [`Sound`] is a clip placed on the timeline.
//! The file is stored as it was imported and decoded when it is first needed.

use crate::doc::{Project, MAX_FRAME};
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::TrackType;
use symphonia::core::io::MediaSourceStream;

/// File name endings that can be imported.
pub const EXTENSIONS: [&str; 12] =
    ["wav", "mp3", "m4a", "aac", "flac", "ogg", "oga", "aif", "aiff", "mp4", "mov", "wave"];

/// Decoded sound, always stereo.
#[derive(Debug, Default)]
pub struct Audio {
    pub rate: u32,
    pub frames: Vec<[i16; 2]>,
    /// Lowest and highest value of every [`PEAK`] frames, for drawing.
    peaks: Vec<(i16, i16)>,
}

const PEAK: usize = 256;
/// Four hours at 48 kHz. Longer files are cut off.
const MAX_FRAMES: usize = 4 * 3600 * 48_000;

impl Audio {
    pub fn new(rate: u32, frames: Vec<[i16; 2]>) -> Audio {
        let peaks = frames
            .chunks(PEAK)
            .map(|c| c.iter().flatten().fold((i16::MAX, i16::MIN), |r, v| (r.0.min(*v), r.1.max(*v))))
            .collect();
        Audio { rate: rate.max(1), frames, peaks }
    }

    pub fn seconds(&self) -> f64 {
        self.frames.len() as f64 / self.rate.max(1) as f64
    }

    /// Lowest and highest value (-1..=1) between two times.
    pub fn peak(&self, from: f64, to: f64) -> Option<(f32, f32)> {
        let at = |t: f64| (t * self.rate as f64).max(0.0) as usize;
        let (a, b) = (at(from), at(to).max(at(from) + 1));
        let range = |v: (i16, i16)| (v.0 as f32 / 32768.0, v.1 as f32 / 32768.0);
        let widest = |r: (i16, i16), v: (i16, i16)| (r.0.min(v.0), r.1.max(v.1));
        if b <= a + 2 * PEAK {
            let part = self.frames.get(a..b.min(self.frames.len()))?;
            let part = part.iter().map(|f| (f[0].min(f[1]), f[0].max(f[1])));
            return part.reduce(widest).map(range);
        }
        let part = self.peaks.get(a / PEAK..(b / PEAK).min(self.peaks.len()))?;
        part.iter().copied().reduce(widest).map(range)
    }
}

/// A sound file.
pub struct Clip {
    pub id: u64,
    pub name: String,
    file: Vec<u8>,
    audio: OnceLock<Audio>,
}

impl std::fmt::Debug for Clip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Clip({}, {} bytes)", self.name, self.file.len())
    }
}

fn new_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Clip {
    /// Keeps the file without looking into it.
    pub fn new(name: impl Into<String>, file: Vec<u8>) -> Clip {
        Clip { id: new_id(), name: name.into(), file, audio: OnceLock::new() }
    }

    /// Reads a sound file and makes sure that it can be played.
    pub fn read(path: &Path) -> Result<Clip, String> {
        let file = std::fs::read(path).map_err(|e| e.to_string())?;
        let audio = decode(&file, path.extension().and_then(|e| e.to_str()))?;
        let clip = Clip::new(path.file_name().unwrap_or_default().to_string_lossy(), file);
        let _ = clip.audio.set(audio);
        Ok(clip)
    }

    pub fn file(&self) -> &[u8] {
        &self.file
    }

    /// The decoded sound. Slow the first time; silent if it cannot be read.
    pub fn audio(&self) -> &Audio {
        self.audio.get_or_init(|| {
            let ending = Path::new(&self.name).extension().and_then(|e| e.to_str());
            decode(&self.file, ending).unwrap_or_else(|_| Audio::new(48_000, Vec::new()))
        })
    }

    /// The decoded sound if it is there already.
    pub fn ready(&self) -> Option<&Audio> {
        self.audio.get()
    }
}

fn decode(file: &[u8], ending: Option<&str>) -> Result<Audio, String> {
    // Damaged files must never take the program down with them.
    let result = std::panic::catch_unwind(|| decode_inner(file, ending));
    result.unwrap_or_else(|_| Err("the sound file is damaged".into()))
}

fn decode_inner(file: &[u8], ending: Option<&str>) -> Result<Audio, String> {
    let mut hint = Hint::new();
    if let Some(e) = ending {
        hint.with_extension(e);
    }
    let stream = MediaSourceStream::new(Box::new(Cursor::new(file.to_vec())), Default::default());
    let unknown = |e: Error| match e {
        Error::Unsupported(_) | Error::IoError(_) => "this kind of sound file is not supported".to_owned(),
        e => e.to_string(),
    };
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, Default::default(), Default::default())
        .map_err(unknown)?;
    let track = format.default_track(TrackType::Audio).ok_or("there is no sound in this file")?;
    let id = track.id;
    let params = track.codec_params.as_ref().and_then(|c| c.audio()).ok_or("there is no sound in this file")?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(unknown)?;
    let (mut rate, mut out, mut part) = (0, Vec::new(), Vec::<i16>::new());
    // What was read before an error is still good.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buffer) => {
                rate = buffer.spec().rate();
                let n = buffer.num_planes().max(1);
                buffer.copy_to_vec_interleaved(&mut part);
                out.extend(part.chunks_exact(n).map(|f| [f[0], f[n.min(2) - 1]]));
            }
            Err(Error::DecodeError(_)) => {}
            Err(_) => break,
        }
        if out.len() > MAX_FRAMES {
            break;
        }
    }
    if rate == 0 || out.is_empty() {
        return Err("there is no sound in this file".into());
    }
    Ok(Audio::new(rate, out))
}

/// A clip on the timeline.
#[derive(Clone, Debug)]
pub struct Sound {
    pub id: u64,
    pub clip: Arc<Clip>,
    /// Frame at which the file begins. May be negative.
    pub start: i64,
    /// 1 is as recorded.
    pub volume: f32,
    pub muted: bool,
}

impl Sound {
    pub const MAX_VOLUME: f32 = 4.0;

    pub fn new(clip: Arc<Clip>, start: i64) -> Sound {
        let limit = MAX_FRAME as i64;
        Sound { id: new_id(), clip, start: start.clamp(-limit, limit), volume: 1.0, muted: false }
    }
    /// The same with an id of its own.
    pub fn copy(&self) -> Sound {
        Sound { id: new_id(), ..self.clone() }
    }
}

/// One clip in a [`Mix`]. All times are in seconds on the clock of the mix.
#[derive(Clone)]
struct Part {
    clip: Arc<Clip>,
    /// When the file begins.
    at: f64,
    /// It is only heard between these.
    from: f64,
    to: f64,
    gain: f32,
}

/// All sounds of a shot or project, ready to be played.
#[derive(Clone, Default)]
pub struct Mix {
    parts: Vec<Part>,
}

impl Mix {
    fn add(&mut self, sounds: &[Sound], fps: f64, offset: i64, from: f64, to: f64) {
        for s in sounds.iter().filter(|s| !s.muted && s.volume > 0.0) {
            let at = (s.start + offset) as f64 / fps;
            self.parts.push(Part { clip: s.clip.clone(), at, from, to, gain: s.volume });
        }
    }

    /// What is heard in one shot. Its frame 0 is at 0 seconds.
    pub fn shot(p: &Project, shot: usize) -> Mix {
        let (mut m, fps) = (Mix::default(), p.fps.max(1.0) as f64);
        let s = &p.shots[shot];
        m.add(&s.sounds, fps, 0, f64::MIN, f64::MAX);
        let offset = s.range().start as i64 - p.shot_start(shot) as i64;
        m.add(&p.sounds, fps, offset, f64::MIN, f64::MAX);
        m
    }

    /// The whole project as it plays. The first frame that plays is at 0
    /// seconds.
    pub fn project(p: &Project) -> Mix {
        let (mut m, fps) = (Mix::default(), p.fps.max(1.0) as f64);
        let mut start = 0;
        for s in &p.shots {
            let r = s.range();
            let end = start + r.len() as i64;
            m.add(&s.sounds, fps, start - r.start as i64, start as f64 / fps, end as f64 / fps);
            start = end;
        }
        m.add(&p.sounds, fps, 0, 0.0, start as f64 / fps);
        m
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Decodes everything, so that [`Mix::render`] never has to wait.
    pub fn prepare(&self) {
        self.parts.iter().for_each(|p| {
            p.clip.audio();
        });
    }

    /// Fills `out` with what is heard from `time` on. Clips that are not
    /// decoded yet are left out.
    pub fn render(&self, time: f64, rate: u32, out: &mut [[f32; 2]]) {
        out.fill([0.0; 2]);
        let step = 1.0 / rate.max(1) as f64;
        for p in &self.parts {
            let Some(audio) = p.clip.ready() else { continue };
            let n = audio.frames.len() as i64;
            // The samples during which this part is heard.
            let first = (((p.from.max(p.at) - time) / step).ceil().max(0.0) as usize).min(out.len());
            let last = (((p.to.min(p.at + audio.seconds()) - time) / step).ceil().max(0.0) as usize).min(out.len());
            let at = |i: i64| audio.frames[i.clamp(0, n - 1) as usize];
            let gain = p.gain / 32768.0;
            for i in first..last {
                let pos = (time + i as f64 * step - p.at) * audio.rate as f64;
                let base = pos.floor();
                let (t, i0) = ((pos - base) as f32, base as i64);
                let near = [at(i0 - 1), at(i0), at(i0 + 1), at(i0 + 2)];
                for c in 0..2 {
                    let [a, b, d, e] = near.map(|f| f[c] as f32);
                    // Catmull-Rom.
                    let v = b + 0.5 * t * (d - a + t * (2.0 * a - 5.0 * b + 4.0 * d - e + t * (3.0 * (b - d) + e - a)));
                    out[i][c] += v * gain;
                }
            }
        }
        out.iter_mut().flatten().for_each(|v| *v = v.clamp(-1.0, 1.0));
    }

    /// Writes `seconds` of sound from `time` on as a 16 bit wave file.
    pub fn write_wav(&self, path: &Path, time: f64, seconds: f64) -> std::io::Result<()> {
        const RATE: u32 = 48_000;
        self.prepare();
        let total = (seconds * RATE as f64).round() as usize;
        let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
        let bytes = u32::try_from(total * 4).map_err(std::io::Error::other)?;
        f.write_all(b"RIFF")?;
        f.write_all(&(36 + bytes).to_le_bytes())?;
        f.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x02\0")?;
        f.write_all(&RATE.to_le_bytes())?;
        f.write_all(&(RATE * 4).to_le_bytes())?;
        f.write_all(b"\x04\0\x10\0data")?;
        f.write_all(&bytes.to_le_bytes())?;
        let mut done = 0;
        let mut buffer = vec![[0f32; 2]; 1 << 14];
        while done < total {
            let n = buffer.len().min(total - done);
            self.render(time + done as f64 / RATE as f64, RATE, &mut buffer[..n]);
            for v in buffer[..n].iter().flatten() {
                f.write_all(&((v * 32767.0).round() as i16).to_le_bytes())?;
            }
            done += n;
        }
        f.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Layer, Shot};

    /// A tone as a clip that is already decoded.
    fn tone(rate: u32, seconds: f64, hz: f64) -> Arc<Clip> {
        let n = (rate as f64 * seconds) as usize;
        let v = |i: usize| ((i as f64 / rate as f64 * hz * std::f64::consts::TAU).sin() * 16000.0) as i16;
        let clip = Clip::new("tone.wav", Vec::new());
        clip.audio.set(Audio::new(rate, (0..n).map(|i| [v(i), -v(i)]).collect())).unwrap();
        Arc::new(clip)
    }
    fn loud(m: &Mix, time: f64) -> bool {
        let mut out = [[0f32; 2]; 480];
        m.render(time, 48_000, &mut out);
        out.iter().any(|v| v[0].abs() > 0.1)
    }

    #[test]
    fn resampling_keeps_the_pitch_and_level() {
        let m = Mix { parts: vec![Part { clip: tone(22_050, 1.0, 440.0), at: 0.0, from: 0.0, to: 9.0, gain: 1.0 }] };
        let mut out = vec![[0f32; 2]; 48_000];
        m.render(0.0, 48_000, &mut out);
        for (i, v) in out.iter().enumerate().take(47_000) {
            let want = (i as f64 / 48_000.0 * 440.0 * std::f64::consts::TAU).sin() as f32 * 16000.0 / 32768.0;
            assert!((v[0] - want).abs() < 0.005 && (v[1] + want).abs() < 0.005, "{i}: {v:?} {want}");
        }
        m.render(1.0, 48_000, &mut out);
        assert!(out.iter().all(|v| *v == [0.0; 2]), "silent after the end");
    }

    #[test]
    fn sounds_stay_with_their_shot_or_run_through() {
        let mut p = Project::new("p", 10, 10, 24.0);
        let layer = |n| Arc::new(Layer::with_instances("a", 0, vec![crate::doc::Instance::blank(n)]));
        p.shot_mut(0).layers = vec![layer(48)];
        let mut two = Shot::new("two");
        two.layers = vec![layer(100)];
        two.marks = Some((12, 59));
        // Heard from frame 24 of the second shot on, for half a second.
        two.sounds = vec![Sound::new(tone(48_000, 0.5, 300.0), 24)];
        p.shots.push(Arc::new(two));
        assert_eq!(p.shot_start(1), 48);
        let own = Mix::shot(&p, 1);
        assert!(!loud(&own, 0.9) && loud(&own, 1.1) && !loud(&own, 1.6));
        // In the project that is 2 s + (24 - 12) frames.
        let all = Mix::project(&p);
        assert!(!loud(&all, 2.4) && loud(&all, 2.6) && !loud(&all, 3.1));
        // A sound of the project that starts 1.5 s in and lasts for 1 s.
        p.shot_mut(1).sounds.clear();
        p.sounds = vec![Sound::new(tone(48_000, 1.0, 300.0), 36)];
        let first = Mix::shot(&p, 0);
        assert!(!loud(&first, 1.4) && loud(&first, 1.6));
        let second = Mix::shot(&p, 1);
        assert!(loud(&second, 0.6) && loud(&second, 0.9) && !loud(&second, 1.1), "2.0 s is frame 12 of the shot");
        p.sounds[0].muted = true;
        assert!(Mix::project(&p).is_empty());
    }

    #[test]
    fn wave_files_round_trip() {
        let m = Mix { parts: vec![Part { clip: tone(48_000, 1.0, 440.0), at: 0.5, from: 0.0, to: 9.0, gain: 0.5 }] };
        let path = std::env::temp_dir().join(format!("anima-sound-{}.wav", std::process::id()));
        m.write_wav(&path, 0.25, 1.0).unwrap();
        let clip = Clip::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let a = clip.audio();
        assert_eq!((a.rate, a.frames.len()), (48_000, 48_000));
        assert!(a.frames[..12_000].iter().all(|f| *f == [0; 2]));
        let (low, high) = a.peak(0.3, 0.9).unwrap();
        assert!((high - 0.244).abs() < 0.01 && (low + 0.244).abs() < 0.01, "{low} {high}");
        assert_eq!(a.peak(2.0, 2.1), None);
        // Whatever happens to a file, it is refused or cut short, not crashed on.
        assert!(Clip::read(Path::new("/nowhere.wav")).is_err());
        assert!(decode(b"not a sound", Some("wav")).is_err());
        let file = clip.file();
        for i in 0..60 {
            let mut bad = file[..file.len() / 40].to_vec();
            bad[i] ^= 0xA5;
            let _ = decode(&bad, Some("wav"));
        }
    }
}
