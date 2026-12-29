//! Movie files in the film, read with ffmpeg.
//!
//! The file stays where it is; the project remembers its path. For playing and
//! going back and forth, a small copy is made in a folder for temporary things,
//! one picture per frame of the film. Exports read the movie itself.

use crate::comp::Decoded;
use crate::export::{self, program};
use crate::image::Px;
use crate::sound::{self, Audio, Clip};
use std::collections::hash_map::DefaultHasher;
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// File name endings of movies.
pub const EXTENSIONS: [&str; 9] = ["mp4", "mov", "m4v", "mkv", "webm", "avi", "mpg", "mpeg", "mxf"];

/// Width of the small copy.
const SMALL: u32 = 1280;

pub struct Movie {
    pub id: u64,
    pub name: String,
    pub path: PathBuf,
    /// As it is shown.
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub seconds: f64,
    /// Has see-through parts.
    pub alpha: bool,
    /// HD that does not say how its colours are meant, which is as in all HD.
    pub unsaid: bool,
    pub sound: Option<Arc<Clip>>,
    small: Mutex<Option<Arc<Small>>>,
    /// Two, as a dissolve may lead from one part of it to another. The one
    /// used last is the last.
    full: Arc<Mutex<Vec<Reader>>>,
}

impl std::fmt::Debug for Movie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Movie({}, {}x{}, {} s)", self.name, self.width, self.height, self.seconds)
    }
}

/// The small copy for one frame rate.
pub struct Small {
    dir: PathBuf,
    fps: f32,
    png: bool,
    /// Pictures that are there, and how many there will be.
    ready: AtomicU32,
    total: AtomicU32,
    state: AtomicU32,
}

const WORKING: u32 = 0;
const DONE: u32 = 1;
const FAILED: u32 = 2;

/// How far the small copy is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Progress {
    Missing,
    /// From 0 to 1.
    Working(f32),
    Done,
    Failed,
}

impl Movie {
    pub fn new(name: String, path: PathBuf, size: (u32, u32), fps: f64, seconds: f64) -> Movie {
        Movie {
            id: crate::doc::new_id(),
            name,
            path,
            width: size.0.max(1),
            height: size.1.max(1),
            fps,
            seconds,
            alpha: false,
            unsaid: false,
            sound: None,
            small: Mutex::new(None),
            full: Arc::default(),
        }
    }

    /// Looks into a movie file and reads its sound. Slow.
    pub fn open(path: &Path) -> Result<Movie, String> {
        let ffmpeg = export::ffmpeg()?;
        if !path.is_file() {
            return Err("the file does not exist".into());
        }
        // The first picture tells the size, with everything that ffmpeg does
        // to it: phones store their movies lying on the side.
        let mut cmd = program(ffmpeg);
        cmd.arg("-i").arg(path).args(["-map", "0:v:0", "-frames:v", "1", "-vf", &square(""), "-f", "image2pipe"]);
        let out = cmd.args(["-c:v", "ppm", "-"]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        let about = String::from_utf8_lossy(&out.stderr);
        let size =
            std::str::from_utf8(out.stdout[..out.stdout.len().min(40)].split(|b| *b == b'\n').nth(1).unwrap_or(b""))
                .ok()
                .and_then(|l| l.split_once(' '))
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
        let size = size.ok_or("there is no movie in this file that ffmpeg can read")?;
        let info = Info::parse(&about);
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let seconds = info.seconds.ok_or("its length is not known")?;
        let path = std::path::absolute(path).map_err(|e| e.to_string())?;
        let mut movie = Movie::new(name, path.clone(), size, info.fps.unwrap_or(24.0), seconds);
        movie.alpha = info.alpha;
        movie.unsaid = info.unsaid && size.1 > 576;
        if info.sound {
            let clip = Clip::of_movie(&path);
            clip.audio();
            movie.sound = clip.lost().is_none().then(|| Arc::new(clip));
        }
        Ok(movie)
    }

    /// Frames of the film it lasts for.
    pub fn frames(&self, fps: f32) -> u32 {
        ((self.seconds * fps as f64) - 0.01).ceil().clamp(1.0, crate::doc::MAX_FRAME as f64) as u32
    }

    /// Makes the small copy in the background, unless it is there. `changed`
    /// is called whenever there is something new to show.
    pub fn prepare(self: &Arc<Self>, fps: f32, cache: &Path, changed: impl Fn() + Send + 'static) {
        let mut slot = self.small.lock().unwrap();
        if slot.as_ref().is_some_and(|s| s.fps == fps) {
            return;
        }
        let mut h = DefaultHasher::new();
        let meta = std::fs::metadata(&self.path).ok();
        let time = meta.as_ref().and_then(|m| m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok());
        (&self.path, meta.as_ref().map(|m| m.len()), time, fps.to_bits(), SMALL).hash(&mut h);
        let dir = cache.join(format!("{:016x}", h.finish()));
        let small = Arc::new(Small {
            dir,
            fps,
            png: self.alpha,
            ready: AtomicU32::new(0),
            total: AtomicU32::new(self.frames(fps)),
            state: AtomicU32::new(WORKING),
        });
        *slot = Some(small.clone());
        let (path, filter, of) = (self.path.clone(), self.filter(fps), Arc::downgrade(self));
        std::thread::spawn(move || {
            let ok = small.make(&path, &filter, &of, &changed);
            small.state.store(if ok { DONE } else { FAILED }, Ordering::Release);
            changed();
        });
    }

    /// What to do with every frame.
    fn filter(&self, fps: f32) -> String {
        format!("{},fps={fps}:start_time=0", square(if self.unsaid { ":in_color_matrix=bt709" } else { "" }))
    }

    pub fn progress(&self) -> Progress {
        let slot = self.small.lock().unwrap();
        let Some(s) = &*slot else { return Progress::Missing };
        match s.state.load(Ordering::Acquire) {
            DONE => Progress::Done,
            FAILED => Progress::Failed,
            _ => Progress::Working(
                s.ready.load(Ordering::Acquire) as f32 / s.total.load(Ordering::Relaxed).max(1) as f32,
            ),
        }
    }

    /// Whether [`Movie::small`] has this frame, or will never have it.
    pub fn is_ready(&self, frame: u32) -> bool {
        self.small.lock().unwrap().as_ref().is_some_and(|s| s.last(frame).is_some())
    }

    /// A frame of the small copy.
    pub fn small(&self, frame: u32) -> Option<Decoded> {
        let s = self.small.lock().unwrap().clone()?;
        let n = s.last(frame)?;
        let pic = export::decode(&std::fs::read(s.file(n)).ok()?).ok()?.to_rgba8();
        let (w, h) = pic.dimensions();
        Some((w, h, pic.pixels().map(|p| crate::color::premultiply(p.0)).collect()))
    }

    /// A frame in full size. Fast for one after the other, or almost.
    pub fn full(&self, frame: u32, fps: f32) -> Option<Arc<Decoded>> {
        let frame = frame.min(self.frames(fps) - 1);
        // The sound may go on when there are no more pictures.
        let small =
            self.small.lock().unwrap().clone().filter(|s| s.fps == fps && s.state.load(Ordering::Acquire) == DONE);
        let frame = small.and_then(|s| s.last(frame)).unwrap_or(frame);
        let mut open = self.full.lock().unwrap();
        let usable = |r: &Reader| r.fps == fps && (r.has(frame) || (r.next..r.next + 60).contains(&frame));
        let mut reader = match open.iter().position(usable) {
            Some(i) => open.remove(i),
            None => {
                if open.len() > 1 {
                    open.remove(0);
                }
                // Going backwards, the ones before it come next.
                let new = Reader::start(self, frame.saturating_sub(12), fps).ok()?;
                self.opened();
                new
            }
        };
        let found = reader.get(frame);
        open.push(reader);
        found
    }

    /// Each of them runs a program and keeps many pictures, so there are only
    /// a few at a time: the one that was opened first goes.
    fn opened(&self) {
        const MOST: usize = 4;
        static OPEN: Mutex<Vec<Weak<Mutex<Vec<Reader>>>>> = Mutex::new(Vec::new());
        let mut open = OPEN.lock().unwrap();
        open.retain(|o| o.strong_count() > 0 && !std::ptr::eq(o.as_ptr(), Arc::as_ptr(&self.full)));
        open.push(Arc::downgrade(&self.full));
        while open.len() > MOST {
            let Some(old) = open.remove(0).upgrade() else { continue };
            // Whoever reads from it right now may go on.
            let closed = old.try_lock().map(|mut o| std::mem::take(&mut *o));
            drop(closed);
        }
    }

    /// Lets go of the file.
    pub fn close(&self) {
        self.full.lock().unwrap().clear();
    }
}

/// The first sound track of a movie.
pub fn sound(path: &Path) -> Result<Audio, String> {
    const RATE: usize = 48_000;
    let ffmpeg = export::ffmpeg()?;
    if !path.is_file() {
        return Err("the file does not exist".into());
    }
    let mut cmd = program(ffmpeg);
    cmd.args(["-loglevel", "error", "-i"]).arg(path).args(["-map", "0:a:0", "-ac", "2"]);
    // Starts with the picture, even if the sound begins later.
    cmd.args(["-af", "aresample=48000:async=1:first_pts=0", "-t", &(sound::MAX_FRAMES / RATE).to_string()]);
    let out = cmd.args(["-f", "s16le", "-"]).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(format!("ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let v = |b: &[u8]| i16::from_le_bytes([b[0], b[1]]);
    Ok(Audio::new(RATE as u32, out.stdout.chunks_exact(4).map(|b| [v(b), v(&b[2..])]).collect()))
}

/// Makes pixels square, which they are not in all movies.
fn square(more: &str) -> String {
    format!("scale='max(2,trunc(iw*sar/2+0.5)*2)':ih{more},setsar=1")
}

impl Small {
    fn file(&self, n: u32) -> PathBuf {
        self.dir.join(format!("{:06}.{}", n + 1, if self.png { "png" } else { "jpg" }))
    }

    /// The frame to show for this one, if it is there.
    fn last(&self, frame: u32) -> Option<u32> {
        // In this order: it is only done after all of them are there.
        let state = self.state.load(Ordering::Acquire);
        let ready = self.ready.load(Ordering::Acquire);
        match state {
            WORKING => (frame < ready).then_some(frame),
            _ => Some(frame.min(ready.checked_sub(1)?)),
        }
    }

    fn make(&self, path: &Path, filter: &str, of: &Weak<Movie>, changed: &dyn Fn()) -> bool {
        let mark = self.dir.join("done");
        if let Some(n) = std::fs::read_to_string(&mark).ok().and_then(|t| t.trim().parse::<u32>().ok()) {
            if n > 0 && self.file(n - 1).is_file() {
                // So that it counts as used.
                let _ = std::fs::write(&mark, n.to_string());
                self.ready.store(n, Ordering::Release);
                return true;
            }
        }
        if !path.is_file() || std::fs::create_dir_all(&self.dir).is_err() {
            return false;
        }
        let Ok(ffmpeg) = export::ffmpeg() else { return false };
        // The colours of JPEG pictures are always written down like this.
        let colours = if self.png { "" } else { ":out_color_matrix=bt601:out_range=full,format=yuvj420p" };
        let filter = format!("{filter},scale='min({SMALL},iw)':-2{colours}");
        let mut cmd = program(ffmpeg);
        cmd.args(["-y", "-loglevel", "error", "-progress", "pipe:1", "-i"]).arg(path);
        cmd.args(["-map", "0:v:0", "-vf", &filter]);
        cmd.args(if self.png { &["-compression_level", "1"][..] } else { &["-q:v", "4"][..] });
        cmd.arg(self.dir.join(if self.png { "%06d.png" } else { "%06d.jpg" }));
        let Ok(child) = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
            return false;
        };
        let mut child = Running(child);
        let out = BufReader::new(child.0.stdout.take().expect("it is piped"));
        let mut n = 0u32;
        for line in out.lines().map_while(Result::ok) {
            if of.strong_count() == 0 {
                return false;
            }
            if let Some(v) = line.strip_prefix("frame=").and_then(|v| v.trim().parse::<u32>().ok()) {
                n = v;
                // The last one may be half written.
                self.ready.store(n.saturating_sub(1), Ordering::Release);
                changed();
            }
        }
        // A damaged end does not spoil the rest.
        let _ = child.0.wait();
        while n > 0 && !self.file(n - 1).is_file() {
            n -= 1;
        }
        self.ready.store(n, Ordering::Release);
        n > 0 && std::fs::write(mark, n.to_string()).is_ok()
    }
}

/// Deletes small copies that nobody needed for a long time.
pub fn tidy(cache: &Path) {
    const DAYS: u64 = 45;
    let Ok(list) = std::fs::read_dir(cache) else { return };
    for e in list.flatten() {
        let name = e.file_name();
        let ours = name.len() == 16 && name.to_string_lossy().chars().all(|c| c.is_ascii_hexdigit());
        let used = std::fs::metadata(e.path().join("done")).or_else(|_| e.metadata()).and_then(|m| m.modified());
        let age = used.ok().and_then(|t| t.elapsed().ok()).map_or(0, |d| d.as_secs());
        if ours && age > DAYS * 24 * 3600 {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// A program that is stopped when nobody waits for it any more.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Reads one frame after the other.
struct Reader {
    _child: Running,
    out: BufReader<ChildStdout>,
    size: (u32, u32),
    fps: f32,
    /// The frame that comes next.
    next: u32,
    /// The ones read last, oldest first.
    recent: VecDeque<(u32, Arc<Decoded>)>,
    keep: usize,
    ended: bool,
}

impl Reader {
    fn start(m: &Movie, from: u32, fps: f32) -> Result<Reader, String> {
        // Starts a little early: the first frame may have begun before.
        let early = (fps as f64 / m.fps.max(1.0)).ceil() as u32 + 1;
        let first = from.saturating_sub(early);
        let mut cmd = program(export::ffmpeg()?);
        cmd.args(["-loglevel", "error", "-threads", "2"]);
        if first > 0 {
            cmd.args(["-ss", &format!("{:.6}", first as f64 / fps as f64)]);
        }
        cmd.arg("-i").arg(&m.path).args(["-map", "0:v:0", "-vf", &m.filter(fps)]);
        cmd.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = Running(cmd.spawn().map_err(|e| e.to_string())?);
        let out = BufReader::with_capacity(1 << 20, child.0.stdout.take().ok_or("no output")?);
        let bytes = m.width as usize * m.height as usize * 4;
        let keep = ((512usize << 20) / bytes.max(1)).clamp(14, 48);
        let size = (m.width, m.height);
        Ok(Reader { _child: child, out, size, fps, next: first, recent: VecDeque::new(), keep, ended: false })
    }

    fn has(&self, frame: u32) -> bool {
        self.recent.iter().any(|r| r.0 == frame) || self.ended && self.recent.back().is_some_and(|r| r.0 < frame)
    }

    fn get(&mut self, frame: u32) -> Option<Arc<Decoded>> {
        while !self.ended && self.next <= frame {
            let (w, h) = self.size;
            let mut px: Vec<Px> = vec![[0; 4]; w as usize * h as usize];
            if self.out.read_exact(px.as_flattened_mut()).is_err() {
                self.ended = true;
                break;
            }
            px.iter_mut().filter(|p| p[3] != 255).for_each(|p| *p = crate::color::premultiply(*p));
            if self.recent.len() >= self.keep {
                self.recent.pop_front();
            }
            self.recent.push_back((self.next, Arc::new((w, h, px))));
            self.next += 1;
        }
        // After the end the last one stays.
        let found = self.recent.iter().find(|r| r.0 == frame).or_else(|| self.recent.back().filter(|r| r.0 < frame));
        found.map(|r| r.1.clone())
    }
}

/// What ffmpeg says about a file.
#[derive(Debug, PartialEq)]
struct Info {
    seconds: Option<f64>,
    fps: Option<f64>,
    alpha: bool,
    unsaid: bool,
    sound: bool,
}

impl Info {
    fn parse(text: &str) -> Info {
        let mut out = Info { seconds: None, fps: None, alpha: false, unsaid: false, sound: false };
        // Only the part about the input, which comes first.
        for line in text.lines().map(str::trim).take_while(|l| !l.starts_with("Output #")) {
            if let Some(d) = line.strip_prefix("Duration: ").and_then(|d| d.split(',').next()) {
                let parts: Option<Vec<f64>> = d.split(':').map(|p| p.trim().parse().ok()).collect();
                out.seconds =
                    parts.filter(|p| p.len() == 3).map(|p| p[0] * 3600.0 + p[1] * 60.0 + p[2]).filter(|s| *s > 0.0);
            } else if line.starts_with("Stream #") && line.contains(" Video: ") && out.fps.is_none() {
                let mut parts = line.split(", ");
                out.fps = parts.clone().find_map(|p| p.strip_suffix(" fps")?.trim().parse().ok()).filter(|f| *f > 0.0);
                let format = parts.nth(1).unwrap_or("");
                out.unsaid = format.starts_with("yuv")
                    && !line.contains("bt709")
                    && !line.contains("bt2020")
                    && !line.contains("smpte");
                out.alpha = ["yuva", "rgba", "bgra", "argb", "abgr", "gbrap", "ya8", "ya16", "pal8"]
                    .iter()
                    .any(|f| format.starts_with(f));
            } else if line.starts_with("Stream #") && line.contains(" Audio: ") {
                out.sound = true;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_ffmpeg_says_is_understood() {
        let text = "Input #0, mov, from 'a.mov':\n  Duration: 01:02:03.50, start: 0.000000, bitrate: 1 kb/s\n  \
            Stream #0:0[0x1](eng): Video: prores (4444) (ap4h / 0x68), yuva444p12le(tv, bt709, progressive), \
            1920x1080, 200 kb/s, SAR 1:1 DAR 16:9, 23.98 fps, 23.98 tbr (default)\n  \
            Stream #0:1: Audio: aac (LC), 48000 Hz, stereo\nOutput #0, image2pipe\n  Stream #0:0: Video: ppm, 1 fps";
        let want = Info { seconds: Some(3723.5), fps: Some(23.98), alpha: true, unsaid: false, sound: true };
        assert_eq!(Info::parse(text), want);
        let text =
            "Input #0\n Duration: N/A\n Stream #0:0: Video: h264 (High), yuv420p(tv), 640x480, 25 fps\nOutput #0";
        assert_eq!(
            Info::parse(text),
            Info { seconds: None, fps: Some(25.0), alpha: false, unsaid: true, sound: false }
        );
    }

    /// Two seconds in which the brightness goes up by one step per frame, with
    /// a sound that begins after one second.
    pub(crate) fn sample(dir: &Path, name: &str, fps: u32) -> Option<PathBuf> {
        let ffmpeg = export::ffmpeg().ok()?;
        let path = dir.join(name);
        let n = fps * 2;
        let video = format!("color=black:s=64x36:r={fps}:d=2,format=gray,geq=lum='16+N*200/{n}',format=yuv420p");
        let mut cmd = program(ffmpeg);
        cmd.args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", &video]);
        cmd.args(["-f", "lavfi", "-i", "sine=440:r=48000:d=2,volume=20dB,volume='gte(t,1)':eval=frame"]);
        cmd.args(["-c:v", "libx264", "-qp", "0", "-c:a", "aac", "-shortest"]).arg(&path);
        cmd.status().ok()?.success().then_some(path)
    }

    #[test]
    fn small_copies_and_the_movie_itself_agree() {
        let dir = std::env::temp_dir().join(format!("anima-movies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for fps in [24, 30, 12] {
            let Some(path) = sample(&dir, &format!("{fps}.mp4"), fps) else { return };
            let m = Arc::new(Movie::open(&path).unwrap());
            assert_eq!((m.width, m.height, m.fps, m.frames(24.0)), (64, 36, fps as f64, 48), "{m:?}");
            let sound = m.sound.as_ref().unwrap().audio();
            assert!(sound.peak(0.1, 0.9).unwrap().1 < 0.02 && sound.peak(1.1, 1.9).unwrap().1 > 0.2);
            let (tx, rx) = std::sync::mpsc::channel();
            m.prepare(24.0, &dir.join("cache"), move || _ = tx.send(()));
            while !matches!(m.progress(), Progress::Done | Progress::Failed) {
                rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
            }
            assert_eq!(m.progress(), Progress::Done);
            let grey = |d: &Decoded| d.2[64 * 18 + 32][1] as i32;
            // In any order, also past the end.
            for f in [0, 1, 2, 13, 14, 47, 46, 45, 20, 19, 18, 5, 30, 99] {
                let (small, full) = (m.small(f).unwrap(), m.full(f, 24.0).unwrap());
                assert_eq!((small.0, small.1, full.0, full.1), (64, 36, 64, 36));
                assert!((grey(&small) - grey(&full)).abs() <= 2, "{fps} {f}: {} {}", grey(&small), grey(&full));
                let want = 16.0 + f.min(47) as f32 / 48.0 * 200.0;
                assert!((grey(&full) as f32 - want).abs() < 11.0, "{fps} {f}: {} {want}", grey(&full));
            }
            // The next time it is there at once.
            let again = Arc::new(Movie::new("m".into(), path.clone(), (64, 36), fps as f64, 2.0));
            again.prepare(24.0, &dir.join("cache"), || {});
            let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while again.progress() != Progress::Done && std::time::Instant::now() < end {
                std::thread::yield_now();
            }
            assert!(again.is_ready(47));
        }
        assert!(Movie::open(Path::new("/nowhere.mp4")).is_err());
        std::fs::write(dir.join("bad.mp4"), b"not a movie").unwrap();
        assert!(Movie::open(&dir.join("bad.mp4")).is_err());
        tidy(&dir.join("cache"));
        assert_eq!(std::fs::read_dir(dir.join("cache")).unwrap().count(), 3, "all of them are new");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
