//! Movie files in the film, read with ffmpeg.
//!
//! The file stays where it is; the project remembers its path. For playing and
//! going back and forth, a small copy is made in a folder for temporary things,
//! one picture per frame of the film. Exports read the movie itself.

use crate::big::Growing;
use crate::comp::Decoded;
use crate::export::{self, program};
use crate::image::Px;
use crate::sound::{self, Audio, Clip};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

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
    /// More than one, as a dissolve may lead from one part of it to another.
    /// The one used last is the last.
    full: Arc<Mutex<Vec<Reader>>>,
}

/// Counts the pictures in full size that were asked for, to see which movies
/// are still in use.
static ASKED: AtomicU64 = AtomicU64::new(0);
/// After so many others, a reader is not needed for the same frame any more, not
/// even if several frames are made at the same time.
const IDLE: u64 = 200;

impl std::fmt::Debug for Movie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Movie({}, {}x{}, {} s)", self.name, self.width, self.height, self.seconds)
    }
}

/// Tells somebody that there is something new to show.
type Changed = Box<dyn Fn() + Send>;

/// The small copy for one frame rate. The same movie in many scenes has only one.
pub struct Small {
    dir: PathBuf,
    fps: f32,
    png: bool,
    /// When it was last looked for in vain. The one that is on the screen is
    /// made first.
    wanted: AtomicU64,
    watch: Mutex<Vec<Changed>>,
    /// Pictures that are there, and how many there will be.
    ready: AtomicU32,
    total: AtomicU32,
    state: AtomicU32,
}

/// Those that are being made or used, by folder.
static COPIES: LazyLock<Mutex<HashMap<PathBuf, Weak<Small>>>> = LazyLock::new(Default::default);

/// Those that wait until they are made. There are never more than two at work,
/// as each of them uses all processors.
#[derive(Default)]
struct Queue {
    working: usize,
    waiting: Vec<Arc<Small>>,
}

static QUEUE: LazyLock<(Mutex<Queue>, Condvar)> = LazyLock::new(Default::default);

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.0.lock().unwrap_or_else(PoisonError::into_inner)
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
        let mut copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
        let there = copies.get(&dir).and_then(Weak::upgrade);
        // One that did not work gets another try.
        if let Some(small) = there.filter(|s| s.state.load(Ordering::Acquire) != FAILED) {
            // Looked at together with the list, or nobody would hear that it is done.
            let mut watch = small.watch.lock().unwrap_or_else(PoisonError::into_inner);
            if small.state.load(Ordering::Acquire) == WORKING {
                watch.push(Box::new(changed));
            }
            drop(watch);
            *slot = Some(small);
            return;
        }
        let small = Arc::new(Small {
            dir: dir.clone(),
            fps,
            png: self.alpha,
            wanted: AtomicU64::new(0),
            watch: Mutex::new(vec![Box::new(changed)]),
            ready: AtomicU32::new(0),
            total: AtomicU32::new(self.frames(fps)),
            state: AtomicU32::new(WORKING),
        });
        copies.retain(|_, s| s.strong_count() > 0);
        copies.insert(dir, Arc::downgrade(&small));
        *slot = Some(small.clone());
        let (path, filter) = (self.path.clone(), self.filter(fps));
        std::thread::spawn(move || {
            let ok = small.found() || small.wait() && small.make(&path, &filter);
            small.state.store(if ok { DONE } else { FAILED }, Ordering::Release);
            small.tell();
            // Nobody waits for more.
            small.watch.lock().unwrap_or_else(PoisonError::into_inner).clear();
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
        let slot = self.small.lock().unwrap();
        let ready = slot.as_ref().is_some_and(|s| s.last(frame).is_some());
        if let Some(s) = slot.as_ref().filter(|_| !ready) {
            static NOW: AtomicU64 = AtomicU64::new(1);
            s.wanted.store(NOW.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
        }
        ready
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
        let now = ASKED.fetch_add(1, Ordering::Relaxed);
        let mut open = self.full.lock().unwrap();
        let usable = |r: &Reader| r.fps == fps && (r.has(frame) || (r.next..r.next + 60).contains(&frame));
        let at = open.iter().position(usable);
        self.used(now, at.is_none());
        if let Some(i) = at {
            let mut reader = open.remove(i);
            reader.used = now;
            let found = reader.get(frame);
            open.push(reader);
            return found;
        }
        while open.len() > 1 && (open.len() >= 4 || now.saturating_sub(open[0].used) > IDLE) {
            open.remove(0);
        }
        if !self.path.is_file() {
            return None;
        }
        // Going backwards, the ones before it come next.
        let mut back = 12;
        loop {
            let from = frame.saturating_sub(back);
            let mut reader = Reader::start(self, from, fps).ok()?;
            reader.used = now;
            let found = reader.get(frame);
            if found.is_some() || from == 0 {
                open.push(reader);
                return found;
            }
            // The pictures end before that, and the last one stays.
            back = back.saturating_mul(8);
        }
    }

    /// Each reader runs a program and keeps many pictures, so there are only a few
    /// at a time, unless more of them are seen at once: the one that was used
    /// first goes.
    fn used(&self, now: u64, opens: bool) {
        const USUAL: usize = 4;
        const MOST: usize = 12;
        type Open = (Weak<Mutex<Vec<Reader>>>, u64);
        static OPEN: Mutex<Vec<Open>> = Mutex::new(Vec::new());
        let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
        let ours = |o: &Open| std::ptr::eq(o.0.as_ptr(), Arc::as_ptr(&self.full));
        match open.iter().position(ours) {
            Some(i) => {
                let o = open.remove(i);
                open.push((o.0, now));
            }
            None => open.push((Arc::downgrade(&self.full), now)),
        }
        if !opens {
            return;
        }
        open.retain(|o| o.0.strong_count() > 0);
        while open.len() > MOST || open.len() > USUAL && now.saturating_sub(open[0].1) > IDLE {
            let Some(old) = open.remove(0).0.upgrade() else { continue };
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
    cmd.args(["-f", "s16le", "-"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = Running(cmd.spawn().map_err(|e| e.to_string())?);
    let (mut out, mut said) = (child.0.stdout.take().ok_or("no output")?, child.0.stderr.take().ok_or("no output")?);
    // Read at the same time, or it would wait until somebody does.
    let said = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = said.read_to_end(&mut text);
        String::from_utf8_lossy(&text).trim().to_owned()
    });
    // It may be hours, so it goes to its file bit by bit.
    let mut all = Growing::default();
    let mut part = vec![[0i16; 2]; 1 << 16];
    loop {
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut part);
        let mut n = 0;
        while n < bytes.len() {
            match out.read(&mut bytes[n..]) {
                Ok(0) => break,
                Ok(more) => n += more,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        part[..n / 4].as_flattened_mut().iter_mut().for_each(|v| *v = i16::from_le(*v));
        all.add(&part[..n / 4]);
        if n < part.len() * 4 {
            break;
        }
    }
    let done = child.0.wait().map_err(|e| e.to_string())?;
    let said = said.join().unwrap_or_default();
    if !done.success() || all.len() == 0 {
        return Err(format!("ffmpeg: {said}"));
    }
    Ok(Audio::of(RATE as u32, all.end()))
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

    fn tell(&self) {
        self.watch.lock().unwrap_or_else(PoisonError::into_inner).iter().for_each(|changed| changed());
    }

    fn mark(&self) -> PathBuf {
        self.dir.join("done")
    }

    /// Whether it was made some time ago.
    fn found(&self) -> bool {
        let mark = self.mark();
        let n = std::fs::read_to_string(&mark).ok().and_then(|t| t.trim().parse::<u32>().ok());
        let Some(n) = n.filter(|n| *n > 0 && self.file(n - 1).is_file()) else { return false };
        // So that it counts as used.
        let _ = std::fs::write(&mark, n.to_string());
        self.ready.store(n, Ordering::Release);
        true
    }

    /// Whether no movie needs it any more. Then nobody gets it from now on.
    fn is_left(self: &Arc<Self>, others: usize) -> bool {
        let mut copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
        let left = Arc::strong_count(self) <= 1 + others;
        if left && copies.get(&self.dir).is_some_and(|c| std::ptr::eq(c.as_ptr(), Arc::as_ptr(self))) {
            copies.remove(&self.dir);
        }
        left
    }

    /// Waits until it can be made. Returns false if nobody needs it any more.
    fn wait(self: &Arc<Self>) -> bool {
        let mut q = queue();
        q.waiting.push(self.clone());
        loop {
            // One more of it is in the list.
            let left = self.is_left(1);
            let wanted = |s: &Small| s.wanted.load(Ordering::Relaxed);
            let first = q.waiting.iter().rev().max_by_key(|s| wanted(s)).is_some_and(|s| Arc::ptr_eq(s, self));
            if left || first && q.working < 2 {
                q.waiting.retain(|s| !Arc::ptr_eq(s, self));
                q.working += !left as usize;
                QUEUE.1.notify_all();
                return !left;
            }
            // What is wanted may change at any time.
            let time = std::time::Duration::from_millis(500);
            q = QUEUE.1.wait_timeout(q, time).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Makes it, when it is its turn.
    fn make(self: &Arc<Self>, path: &Path, filter: &str) -> bool {
        struct Turn;
        impl Drop for Turn {
            fn drop(&mut self) {
                queue().working -= 1;
                QUEUE.1.notify_all();
            }
        }
        let _turn = Turn;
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
            if self.is_left(0) {
                return false;
            }
            if let Some(v) = line.strip_prefix("frame=").and_then(|v| v.trim().parse::<u32>().ok()) {
                n = v;
                // The last one may be half written.
                self.ready.store(n.saturating_sub(1), Ordering::Release);
                self.tell();
            }
        }
        // A damaged end does not spoil the rest.
        let _ = child.0.wait();
        while n > 0 && !self.file(n - 1).is_file() {
            n -= 1;
        }
        self.ready.store(n, Ordering::Release);
        n > 0 && std::fs::write(self.mark(), n.to_string()).is_ok()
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
    /// When it was used last, see [`ASKED`].
    used: u64,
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
        let keep = ((256usize << 20) / bytes.max(1)).clamp(14, 48);
        let size = (m.width, m.height);
        Ok(Reader { _child: child, out, size, fps, next: first, recent: VecDeque::new(), keep, ended: false, used: 0 })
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
        // The same file in several scenes is made only once, and is shown in all of
        // them. One that nobody needs any more is given up.
        let path = dir.join("24.mp4");
        let open = || Arc::new(Movie::new("m".into(), path.clone(), (64, 36), 24.0, 2.0));
        let (all, told) = ([open(), open(), open()], Arc::new(AtomicU32::new(0)));
        for m in &all {
            let told = told.clone();
            m.prepare(20.0, &dir.join("cache"), move || _ = told.fetch_add(1, Ordering::Relaxed));
        }
        drop({
            let m = open();
            m.prepare(21.0, &dir.join("cache"), || {});
            m
        });
        let copy = |m: &Movie| Arc::as_ptr(m.small.lock().unwrap().as_ref().unwrap());
        assert!(all.iter().all(|m| copy(m) == copy(&all[0])));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let busy = || {
            let q = queue();
            q.working > 0 || !q.waiting.is_empty()
        };
        while (busy() || all[2].progress() != Progress::Done) && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(all.iter().all(|m| m.progress() == Progress::Done && m.is_ready(39)) && !busy());
        assert!(told.load(Ordering::Relaxed) >= 3);
        // Without a small copy it is not known where the pictures end.
        let long = Movie::new("m".into(), path.clone(), (64, 36), 24.0, 400.0);
        assert!(long.full(9000, 24.0).is_some_and(|d| d.2[64 * 18 + 32][1] > 200));
        // Many places at once: each of them is read on, not opened again.
        let many: Vec<Movie> = (0..6).map(|i| Movie::new(i.to_string(), path.clone(), (64, 36), 24.0, 2.0)).collect();
        let started = |m: &Movie| m.full.lock().unwrap().iter().map(|r| r._child.0.id()).collect::<Vec<_>>();
        many.iter().for_each(|m| assert!(m.full(0, 24.0).is_some()));
        let first: Vec<_> = many.iter().map(started).collect();
        (1..30).for_each(|f| many.iter().for_each(|m| assert!(m.full(f, 24.0).is_some())));
        assert_eq!(many.iter().map(started).collect::<Vec<_>>(), first);

        assert!(Movie::open(Path::new("/nowhere.mp4")).is_err());
        std::fs::write(dir.join("bad.mp4"), b"not a movie").unwrap();
        assert!(Movie::open(&dir.join("bad.mp4")).is_err());
        tidy(&dir.join("cache"));
        let copies = std::fs::read_dir(dir.join("cache")).unwrap().flatten();
        let whole = copies.filter(|c| c.path().join("done").is_file()).count();
        assert_eq!(whole, 4, "all of them are new");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
