//! Scenes that are projects of their own. The film shows them, but they never
//! become a part of it, and it never changes them.
//!
//! The film works with a copy of the file in a folder for temporary things. So
//! nobody is kept from saving a scene, it does no harm if a shared folder is
//! only half done with a new version, and the film still plays when the folder
//! is not there. When the file has changed, [`Linked::refresh`] gets the new
//! version, and the film shows that.

use super::part::{Alone, Part, Piece, Which};
use super::{Cut, Source, Strip};
use crate::doc::{new_id, Project, MAX_FRAME};
use crate::{file, sound::Clip};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// Scenes that show scenes that show scenes... Nobody goes further than that.
const MAX_DEPTH: usize = 8;

/// Where the copies are. The program says so once, when it starts.
static COPIES: OnceLock<PathBuf> = OnceLock::new();

/// Goes up whenever there is something new in any scene.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// Different once a scene has changed. What was worked out before that may not
/// be right any more.
pub fn changes() -> u64 {
    CHANGES.load(Relaxed)
}

pub fn keep_copies_in(dir: PathBuf) {
    let _ = COPIES.set(dir);
}

fn copies() -> &'static Path {
    COPIES.get_or_init(|| std::env::temp_dir().join("anima-scenes"))
}

/// What has to be known of a scene to give it its place in a film. This is saved
/// with the film, so that nothing moves when a scene is not there.
#[derive(Clone, Debug, PartialEq)]
pub struct Extent {
    pub size: (u32, u32),
    pub fps: f32,
    /// The frames that are played, in its own frames, and how many there are.
    pub range: Range<u32>,
    pub len: u32,
    /// Its clips, one after the other.
    pub pieces: Arc<[Piece]>,
}

impl Default for Extent {
    fn default() -> Self {
        Extent { size: (1920, 1080), fps: 24.0, range: 0..1, len: 1, pieces: Arc::new([]) }
    }
}

impl Extent {
    fn of(l: &Loaded) -> Extent {
        let (p, range) = (&l.project, l.cut.range());
        let end = range.end.clamp(1, MAX_FRAME);
        let range = range.start.min(end - 1)..end;
        let len = l.cut.len().clamp(1, MAX_FRAME);
        Extent { size: (p.width, p.height), fps: p.fps, len, range, pieces: l.pieces.clone() }
    }

    /// Frames of the scene per frame of a film.
    pub fn rate(&self, fps: f32) -> f64 {
        self.fps.max(0.1) as f64 / fps.max(0.1) as f64
    }

    /// How long all of it is in frames of a film.
    pub fn frames(&self, fps: f32) -> f64 {
        self.len as f64 / self.rate(fps)
    }

    /// The part that is played: where it begins and its length in frames of a
    /// film.
    pub fn span(&self, fps: f32) -> (f64, u32) {
        let (from, len) = (self.range.start as f64, self.range.len() as f64);
        let rate = self.rate(fps);
        (from / rate, (len / rate).round().clamp(1.0, MAX_FRAME as f64) as u32)
    }

    /// The same of one of its clips: the frame of its shot that it begins with,
    /// its length, both in frames of a film, and how fast it runs.
    pub fn part(&self, which: &Which, fps: f32) -> Option<(f64, u32, f64)> {
        let (p, rate) = (Piece::find(&self.pieces, which)?, self.rate(fps));
        // Where it is in the whole scene decides, so that all of them together
        // are as long as that.
        let at = |f: u32| ((f as f64 - self.range.start as f64) / rate).round();
        Some((p.from / rate, (at(p.end()) - at(p.at)).clamp(1.0, MAX_FRAME as f64) as u32, p.speed))
    }
}

/// What tells one version of a file from another.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Version {
    len: u64,
    time: Option<SystemTime>,
}

impl Version {
    /// None if there is no such file.
    fn of(path: &Path) -> Option<Version> {
        let m = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
        Some(Version { len: m.len(), time: m.modified().ok() })
    }
}

/// A scene as it was read last.
#[derive(Clone)]
pub struct Loaded {
    pub project: Arc<Project>,
    /// Its film, which is what is seen.
    pub cut: Arc<Cut>,
    /// The clips of it, and each of them without the others.
    pub pieces: Arc<[Piece]>,
    pub(super) alone: Arc<[Alone]>,
    /// Every shot of it, by its key, for clips that its film does not have.
    pub(super) spare: Arc<HashMap<u64, Alone>>,
}

impl Loaded {
    fn new(project: Project) -> Loaded {
        let cut = project.film();
        let (pieces, alone): (Vec<_>, Vec<_>) = cut.pieces(&project).into_iter().unzip();
        let spare = |s: &Arc<crate::Shot>| {
            let strip = Strip::new(Source::Shot(s.id), 0, s.len());
            (s.key, Alone::of(strip, 0.0, 1.0))
        };
        let spare = Arc::new(project.shots.iter().map(spare).collect());
        Loaded { project: Arc::new(project), cut, pieces: pieces.into(), alone: alone.into(), spare }
    }
}

#[derive(Clone, Default)]
struct State {
    loaded: Option<Loaded>,
    extent: Extent,
    version: Option<Version>,
    /// The copy that was read.
    copy: PathBuf,
    /// Where its file really is, as long as that is the same version.
    real: Option<PathBuf>,
    /// Sounds and movies of the scene as they were when it was read.
    files: HashMap<PathBuf, Option<Version>>,
    /// Why the newest version is not what is seen.
    trouble: Option<String>,
    /// After something went wrong: when to try again, and how long to wait
    /// after that.
    again: Option<(Instant, Duration)>,
}

/// Another project that is shown in the film.
pub struct Linked {
    pub id: u64,
    pub name: String,
    pub path: PathBuf,
    state: Mutex<State>,
    /// Held by whoever is reading it.
    busy: Mutex<()>,
}

impl std::fmt::Debug for Linked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Linked({}, {:?})", self.name, self.path)
    }
}

impl Linked {
    /// One that nobody has looked at yet, with what was known of it.
    pub fn new(name: String, path: PathBuf, extent: Extent) -> Linked {
        let state = Mutex::new(State { extent, ..State::default() });
        Linked { id: new_id(), name, path, state, busy: Mutex::new(()) }
    }

    /// A project to be shown in a film. It is an error if it cannot be read.
    pub fn open(path: &Path) -> Result<Linked, String> {
        let path = std::path::absolute(path).map_err(|e| e.to_string())?;
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let new = Linked::new(name, path, Extent::default());
        new.refresh(&mut Vec::new());
        // What could be found of it may be an old copy.
        match new.trouble() {
            Some(e) => Err(e),
            None => Ok(new),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The scene, once it was read.
    pub fn loaded(&self) -> Option<Loaded> {
        self.state().loaded.clone()
    }

    pub fn extent(&self) -> Extent {
        self.state().extent.clone()
    }

    /// Why it cannot be seen, or only as it was once.
    pub fn trouble(&self) -> Option<String> {
        self.state().trouble.clone()
    }

    /// Nobody has tried to read it yet.
    pub fn is_waiting(&self) -> bool {
        let s = self.state();
        s.loaded.is_none() && s.trouble.is_none()
    }

    /// Does not wait before it is tried again, if something went wrong.
    pub fn insist(&self) {
        self.state().again = None;
        // Nothing is inside of itself, or it would not have been read.
        let inside = self.loaded();
        inside.iter().flat_map(|l| l.project.scenes()).for_each(|l| l.insist());
    }

    /// One that stays as this one is now.
    fn frozen(&self) -> Linked {
        let mut state = self.state().clone();
        if let Some(l) = &mut state.loaded {
            if !l.project.scenes().is_empty() {
                *l = Loaded::new(l.project.frozen());
            }
        }
        Linked { id: new_id(), name: self.name.clone(), path: self.path.clone(), state: state.into(), busy: ().into() }
    }

    /// Reads the scene if there is a new version of it, and the scenes that are
    /// in it. `above` are the files that show it, where they really are: nothing
    /// can be a part of itself. True if there is something new to be seen. Slow.
    pub fn refresh(&self, above: &mut Vec<PathBuf>) -> bool {
        let _one = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Version::of(&self.path);
        let known = {
            let s = self.state();
            s.real.clone().filter(|_| now.is_some() && s.version == now)
        };
        let own = known.unwrap_or_else(|| real(&self.path));
        self.state().real = Some(own.clone());
        if above.len() >= MAX_DEPTH || above.contains(&own) {
            return self.fail("it would be shown inside of itself".into(), false);
        }
        let mut new = self.read(now);
        let Some(Loaded { project, .. }) = self.loaded() else { return new };
        above.push(own);
        let inside = project.scenes().iter().fold(false, |new, l| l.refresh(above) | new);
        above.pop();
        if inside {
            // Its film may have to make room for them.
            let mut p = (*project).clone();
            if p.follow_shots() {
                let loaded = Loaded::new(p);
                let mut s = self.state();
                (s.extent, s.loaded) = (Extent::of(&loaded), Some(loaded));
                drop(s);
                CHANGES.fetch_add(1, Relaxed);
            }
        }
        new |= inside;
        new
    }

    /// True if that is news. Something that takes long and is no use is not
    /// done over and over, but after a while.
    fn fail(&self, why: String, wait: bool) -> bool {
        let mut s = self.state();
        let longer = s.again.map_or(Duration::from_secs(2), |a| (a.1 * 2).min(Duration::from_secs(60)));
        s.again = wait.then(|| (Instant::now() + longer, longer));
        let news = s.trouble.as_ref() != Some(&why);
        s.trouble = Some(why);
        if news {
            CHANGES.fetch_add(1, Relaxed);
        }
        news
    }

    fn read(&self, now: Option<Version>) -> bool {
        let Some(now) = now else {
            let old = self.read_last();
            return self.fail("its file was not found".into(), false) | old;
        };
        {
            let mut s = self.state();
            if s.version == Some(now) {
                // It is back.
                s.again = None;
                let news = s.trouble.take().is_some();
                CHANGES.fetch_add(news as u64, Relaxed);
                return news;
            }
            if s.again.is_some_and(|a| Instant::now() < a.0) {
                return false;
            }
        }
        match copy_of(&self.path, now).and_then(|copy| {
            if self.is_the_same(&copy) {
                let mut s = self.state();
                (s.version, s.again, s.copy) = (Some(now), None, copy.clone());
                let news = s.trouble.take().is_some();
                drop(s);
                CHANGES.fetch_add(news as u64, Relaxed);
                forget_copies(&self.path, &copy);
                return Ok(news);
            }
            let taken = self.take(&copy, Some(now));
            if taken.is_err() {
                let _ = std::fs::remove_file(&copy);
            }
            taken.map(|_| true)
        }) {
            Ok(news) => news,
            Err(e) => {
                let old = self.read_last();
                self.fail(e, true) | old
            }
        }
    }

    /// Better what it was than nothing: reads the last copy if nothing is there
    /// yet.
    fn read_last(&self) -> bool {
        let last = self.state().loaded.is_none().then(|| last_copy(&self.path)).flatten();
        last.is_some_and(|copy| {
            let taken = self.take(&copy, None);
            if taken.is_err() {
                let _ = std::fs::remove_file(&copy);
            }
            taken.is_ok()
        })
    }

    /// Whether what was read is just like this. Programs that keep folders in
    /// step sometimes only give a file another time.
    fn is_the_same(&self, copy: &Path) -> bool {
        let (old, files) = {
            let s = self.state();
            (s.loaded.as_ref().map(|_| s.copy.clone()), s.files.clone())
        };
        old.is_some_and(|old| same_bytes(&old, copy)) && files.iter().all(|(f, v)| Version::of(f) == *v)
    }

    /// Shows a copy from now on.
    fn take(&self, copy: &Path, version: Option<Version>) -> Result<(), String> {
        let mut p = file::open(copy, self.path.parent()).map_err(|e| e.to_string())?;
        let clips = p.clips().into_iter().filter_map(|c| c.path());
        let files = clips.chain(p.movies().into_iter().map(|m| &*m.path));
        let files: HashMap<_, _> = files.map(|f| (f.to_owned(), Version::of(f))).collect();
        let (old, before) = {
            let mut s = self.state();
            (s.loaded.clone(), std::mem::take(&mut s.files))
        };
        if let Some(old) = old {
            let same = |f: &Path| before.contains_key(f) && before.get(f) == files.get(f);
            keep(&mut p, &old.project, &same);
        }
        p.follow_shots();
        let loaded = Loaded::new(p);
        let mut s = self.state();
        s.extent = Extent::of(&loaded);
        (s.loaded, s.version, s.files, s.copy) = (Some(loaded), version, files, copy.to_owned());
        (s.trouble, s.again) = (None, None);
        drop(s);
        CHANGES.fetch_add(1, Relaxed);
        forget_copies(&self.path, copy);
        Ok(())
    }
}

/// Takes over from the last version what takes long to get ready. `same` says
/// which files have not changed since.
fn keep(new: &mut Project, old: &Project, same: &dyn Fn(&Path) -> bool) {
    let sound = |a: &Clip, b: &Clip| match (a.path(), b.path()) {
        (Some(a), Some(b)) => a == b && same(a),
        (None, None) => a.inside().is_some() && a.name == b.name && a.inside() == b.inside(),
        _ => false,
    };
    let mut swaps: Vec<(Source, Source)> = Vec::new();
    for c in new.clips() {
        let known = old.clips().into_iter().find(|o| sound(c, o) && o.lost().is_none());
        swaps.extend(known.map(|o| (Source::Sound(c.clone()), Source::Sound(o.clone()))));
    }
    for m in new.movies() {
        let known = old.movies().into_iter().find(|o| o.path == m.path && same(&m.path));
        swaps.extend(known.map(|o| (Source::Movie(m.clone()), Source::Movie(o.clone()))));
    }
    for l in new.scenes() {
        let known = old.scenes().into_iter().find(|o| o.path == l.path);
        swaps.extend(known.map(|o| (Source::Linked(l.clone()), Source::Linked(o.clone()))));
    }
    swaps.iter().for_each(|(from, to)| new.replace_media(from, to));
}

/// The one of all paths to a file that is the same for all of them.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// Whether two paths lead to the same file.
pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || real(a) == real(b)
}

fn hash(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// Copies of the same file begin with the same letters.
fn copy_name(path: &Path, version: Version) -> String {
    format!("{:016x}-{:016x}.{}", hash(path), hash(version), file::EXTENSION)
}

/// A copy of this version of a file that nobody will change.
fn copy_of(path: &Path, version: Version) -> Result<PathBuf, String> {
    let to = copies().join(copy_name(path, version));
    if !to.is_file() {
        std::fs::create_dir_all(copies()).map_err(|e| e.to_string())?;
        let tmp = to.with_extension(format!("{}-{}.tmp", std::process::id(), new_id()));
        let copied = std::fs::copy(path, &tmp).map_err(|e| e.to_string());
        // Whoever saves it, or brings it here, may not be done yet.
        let whole = |n: u64| n == version.len && Version::of(path) == Some(version);
        let result = match copied {
            Ok(n) if whole(n) => std::fs::rename(&tmp, &to).map_err(|e| e.to_string()),
            Ok(_) => Err("its file is being written".into()),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    touch(&to);
    Ok(to)
}

fn same_bytes(a: &Path, b: &Path) -> bool {
    let len = |f: &std::fs::File| f.metadata().map(|m| m.len()).ok();
    let (Ok(a), Ok(b)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    if len(&a).is_none() || len(&a) != len(&b) {
        return false;
    }
    const PART: usize = 1 << 16;
    let (mut a, mut b) = (BufReader::with_capacity(PART, a), BufReader::with_capacity(PART, b));
    loop {
        let n = match (a.fill_buf(), b.fill_buf()) {
            (Ok(x), Ok(y)) if x.is_empty() || y.is_empty() => return x.len() == y.len(),
            (Ok(x), Ok(y)) => {
                let n = x.len().min(y.len());
                if x[..n] != y[..n] {
                    return false;
                }
                n
            }
            _ => return false,
        };
        a.consume(n);
        b.consume(n);
    }
}

/// So that it counts as used.
fn touch(file: &Path) {
    let open = std::fs::OpenOptions::new().append(true).open(file).or_else(|_| std::fs::File::open(file));
    let _ = open.and_then(|f| f.set_modified(SystemTime::now()));
}

/// All copies of a file.
fn copies_of(path: &Path) -> impl Iterator<Item = PathBuf> {
    let start = format!("{:016x}-", hash(path));
    let list = std::fs::read_dir(copies()).into_iter().flatten().flatten();
    let ours = move |name: &str| name.starts_with(&start) && name.ends_with(file::EXTENSION);
    list.filter(move |e| e.file_name().to_str().is_some_and(&ours)).map(|e| e.path())
}

fn last_copy(path: &Path) -> Option<PathBuf> {
    let time = |f: &PathBuf| std::fs::metadata(f).and_then(|m| m.modified()).ok();
    copies_of(path).max_by_key(time).inspect(|f| touch(f))
}

/// Deletes copies of older versions. Whoever has one open can go on with it.
fn forget_copies(path: &Path, but: &Path) {
    copies_of(path).filter(|c| c != but).for_each(|c| _ = std::fs::remove_file(c));
}

/// Deletes copies that nobody needed for a long time.
pub fn tidy() {
    const DAYS: u64 = 45;
    for e in std::fs::read_dir(copies()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = name.len() > 17 && name.as_bytes()[16] == b'-' && name[..16].chars().all(|c| c.is_ascii_hexdigit());
        let used = e.metadata().and_then(|m| m.modified()).ok();
        let age = used.and_then(|t| t.elapsed().ok()).map_or(0, |d| d.as_secs());
        // One that was never finished is of no use to anybody.
        let most = if name.ends_with(".tmp") { 1 } else { DAYS };
        if ours && age > most * 24 * 3600 {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

impl Project {
    /// The scenes that the film is linked to, each of them once.
    pub fn scenes(&self) -> Vec<&Arc<Linked>> {
        let film = self.cuts.iter().flat_map(|c| c.strips()).map(|(_, s)| &s.source);
        let mut out: Vec<&Arc<Linked>> = Vec::new();
        for l in film.chain(&self.media).filter_map(Source::scene) {
            // Most often it is the same as the one before.
            if out.iter().rev().all(|o| o.id != l.id) {
                out.push(l);
            }
        }
        out
    }

    /// The part of [`Project::replace_media`] that is about scenes that were
    /// broken up.
    pub(super) fn replace_scene(&mut self, old: &Arc<Linked>, new: &Arc<Linked>) {
        let of = |s: &Source| matches!(s, Source::Part(p) if p.scene.id == old.id);
        for n in self.notes.iter_mut().filter(|n| n.is_about(old)) {
            Arc::make_mut(n).scene = Some(new.clone());
        }
        for s in self.shots.iter_mut().filter(|s| s.home == Some(old.id)) {
            Arc::make_mut(s).home = Some(new.id);
        }
        let uses = |c: &Cut| c.apart(old.id).is_some() || c.strips().any(|(_, s)| of(&s.source));
        for cut in self.cuts.iter_mut().filter(|c| uses(c)) {
            let cut = Arc::make_mut(cut);
            for s in cut.tracks_mut().flat_map(|t| &mut t.strips).filter(|s| of(&s.source)) {
                let Source::Part(p) = &s.source else { continue };
                let part = Part::new(new.clone(), p.which.clone());
                Arc::make_mut(s).source = Source::Part(Arc::new(part));
            }
            cut.apart.iter_mut().filter(|a| a.scene.id == old.id).for_each(|a| a.scene = new.clone());
        }
    }

    /// All of them as far as they were read, with those inside of them.
    pub fn loaded_scenes(&self) -> Vec<Loaded> {
        let mut out: Vec<Loaded> = self.scenes().into_iter().filter_map(|l| l.loaded()).collect();
        let mut i = 0;
        // They cannot go round in circles, see [`Linked::refresh`].
        while i < out.len() {
            let more: Vec<Loaded> = out[i].project.scenes().into_iter().filter_map(|l| l.loaded()).collect();
            out.extend(more);
            i += 1;
        }
        out
    }

    /// Reads all scenes that have changed. `own` is the file of this project.
    /// True if there is something new to be seen. Slow.
    pub fn refresh_scenes(&self, own: Option<&Path>) -> bool {
        const AT_ONCE: usize = 4;
        let (scenes, next, new) = (self.scenes(), AtomicUsize::new(0), AtomicBool::new(false));
        let own = own.map(real);
        let work = || {
            let mut above: Vec<PathBuf> = own.iter().cloned().collect();
            while let Some(l) = scenes.get(next.fetch_add(1, Relaxed)) {
                new.fetch_or(l.refresh(&mut above), Relaxed);
            }
        };
        // Threads of their own: one that others share its work with could end up
        // waiting for itself.
        std::thread::scope(|s| (0..AT_ONCE.min(scenes.len())).for_each(|_| _ = s.spawn(work)));
        new.into_inner()
    }

    /// The film as it is exported: with the newest version of each scene, which
    /// stays the same until the export is over. Also says what somebody has to
    /// know about it. An error if a scene cannot be shown at all. Slow.
    pub fn to_export(&self, own: Option<&Path>) -> Result<(Project, Vec<String>), String> {
        self.scenes().into_iter().for_each(|l| l.insist());
        self.refresh_scenes(own);
        let (p, mut notes) = (self.frozen(), Vec::new());
        for (l, why) in p.scenes_in_trouble() {
            if l.loaded().is_none() {
                return Err(format!("The scene “{}” cannot be shown: {why}. Nothing was exported", l.name));
            }
            notes.push(format!("The scene “{}” is not up to date in it: {why}.", l.name));
        }
        Ok((p, notes))
    }

    /// The project with its scenes as they are now, whatever happens to them
    /// from here on. For what takes a while, such as an export.
    pub fn frozen(&self) -> Project {
        let mut p = self.clone();
        for l in self.scenes() {
            p.replace_media(&Source::Linked(l.clone()), &Source::Linked(Arc::new(l.frozen())));
        }
        p.follow_shots();
        p
    }

    /// The scenes that the film shows somewhere and that are not there, or are
    /// not what is in their files now: which one, and why.
    pub fn scenes_in_trouble(&self) -> Vec<(Arc<Linked>, String)> {
        let film = self.film();
        let on = |s: &Arc<Strip>| s.on && s.start < film.range().end && film.range().start < s.end();
        let strips = [true, false].into_iter().flat_map(|v| film.active(v)).flat_map(|t| &t.strips);
        let seen: HashSet<u64> = strips.filter(|s| on(s)).filter_map(|s| Some(s.source.scene()?.id)).collect();
        let shown = |l: &Arc<Linked>| seen.contains(&l.id);
        let mut out = Vec::new();
        for l in self.scenes().into_iter().filter(|l| shown(l)) {
            out.extend(l.trouble().map(|e| (l.clone(), e)));
            out.extend(l.loaded().map(|l| l.project.scenes_in_trouble()).unwrap_or_default());
        }
        out
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::comp::{Kind, Look, Looks, Node};
    use crate::doc::{Instance, Layer, Shot};
    use crate::film::{final_px, movie::Progress, Moment, Movie, Place, Strip, Trim};
    use crate::image::Px;
    use crate::sound::{Audio, Mix, Sound};
    use crate::{IRect, Image};

    /// A folder that goes away at the end, with the copies of what is in it.
    pub struct Folder(PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Folder {
            let dir = std::env::temp_dir().join(format!("anima-linked-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }
        pub fn at(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            for e in std::fs::read_dir(&self.0).into_iter().flatten().flatten() {
                forget_copies(&e.path(), Path::new(""));
            }
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub const W: u32 = 64;
    pub const H: u32 = 32;

    /// A drawing that is different for each `n` and not the same everywhere.
    pub fn drawing(n: u32) -> Instance {
        let r = IRect::new(4, 4, 40, 28);
        let px: Vec<Px> = (0..r.area()).map(|i| [(i % 200) as u8, (n as u8).wrapping_mul(5), 7, 255]).collect();
        Instance::new(Arc::new(Image::from_pixels(r, &px)), 1)
    }

    pub fn shot(name: &str, first: u32, len: u32) -> Arc<Shot> {
        let mut s = Shot::new(name);
        let list = (0..len).map(|i| drawing(first + i)).collect();
        s.layers = vec![Arc::new(Layer::with_instances("L", 0, list))];
        Arc::new(s)
    }

    /// A scene with two shots of these lengths, all frames of it different.
    pub fn scene(a: u32, b: u32) -> Project {
        let mut p = Project::new("scene", W, H, 24.0);
        p.shots = vec![shot("a", 0, a), shot("b", a, b)];
        p
    }

    pub fn save(p: &Project, path: &Path) {
        // Files may keep the time only roughly.
        std::thread::sleep(Duration::from_millis(12));
        file::save(p, path).unwrap();
    }

    pub fn link(p: &mut Project, path: &Path) -> Arc<Linked> {
        let Source::Linked(l) = p.add_media(Source::read(path).unwrap()) else { panic!("it is a project") };
        l
    }

    /// A film with nothing but these in a row.
    pub fn film(sources: &[&Arc<Linked>]) -> Project {
        let mut p = Project::new("film", W, H, 24.0);
        let mut cut = Cut::new("Edit 1");
        for l in sources {
            let s = Strip { start: cut.len(), ..Strip::all_of(&p, &Source::Linked(Arc::clone(l))) };
            cut.video[0].strips.push(Arc::new(s));
        }
        p.cuts = vec![Arc::new(cut)];
        p
    }

    pub fn lengths(p: &Project) -> Vec<(u32, u32)> {
        p.film().strips().map(|(_, s)| (s.start, s.len)).collect()
    }

    pub fn px(p: &Project, frame: u32) -> Vec<Px> {
        final_px(p, &p.film(), frame, true)
    }

    #[test]
    fn the_film_shows_what_the_scene_exports_and_is_never_part_of_it() {
        let dir = Folder::new("shows");
        let (path, s) = (dir.at("SC010.anima"), scene(3, 4));
        save(&s, &path);
        let before = std::fs::read(&path).unwrap();
        let l = Arc::new(Linked::open(&path).unwrap());
        let p = film(&[&l]);
        assert_eq!((l.name.as_str(), lengths(&p)), ("SC010", vec![(0, 7)]));
        for f in 0..7 {
            assert_eq!(px(&p, f), px(&s, f), "frame {f}");
        }
        assert_ne!(px(&p, 0), px(&p, 1));
        // Smaller, as it is seen while editing, it is the same as well.
        let small = |p: &Project| Moment { scale: 0.5, ..Moment::new(p, &p.film(), 5) }.picture().unwrap().to_px();
        assert_eq!(small(&p), small(&s));
        save(&p, &dir.at("film.anima"));
        let size = std::fs::metadata(dir.at("film.anima")).unwrap().len();
        assert!(size < 4000 && size < before.len() as u64, "{size}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_scene_that_was_saved_again_is_in_the_film_and_keeps_its_place() {
        let dir = Folder::new("again");
        let (a, b) = (dir.at("a.anima"), dir.at("b.anima"));
        save(&scene(3, 4), &a);
        save(&scene(2, 2), &b);
        let l = [&a, &b].map(|p| Arc::new(Linked::open(p).unwrap()));
        let mut p = film(&[&l[0], &l[1]]);
        let old = p.clone();
        assert_eq!(lengths(&p), [(0, 7), (7, 4)]);
        assert!(!p.refresh_scenes(None), "nothing has changed");
        let seen = changes();
        save(&scene(5, 4), &a);
        assert!(p.refresh_scenes(None) && changes() > seen);
        assert!(p.follow_shots());
        assert_eq!(lengths(&p), [(0, 9), (9, 4)]);
        assert_eq!(px(&p, 8), px(&scene(5, 4), 8));
        assert_eq!(copies_of(&a).count(), 1, "old copies are not kept");
        // Undoing something in the film does not bring the old scene back.
        assert_eq!(px(&old, 0), px(&scene(5, 4), 0));
        // Once it is trimmed, its length is up to whoever did that.
        let mut cut = (*p.film()).clone();
        let id = cut.video[0].strips[0].id;
        cut.trim(&p, id, crate::film::Edge::End, -4, Trim::Ripple);
        p.cuts = vec![Arc::new(cut)];
        save(&scene(9, 9), &a);
        assert!(p.refresh_scenes(None) && !p.follow_shots());
        assert_eq!(lengths(&p), [(0, 5), (5, 4)]);
        // Only what is between its marks is played.
        let mut s = scene(3, 7);
        s.film_mut().marks = Some((2, 6));
        save(&s, &b);
        assert!(p.refresh_scenes(None) && p.follow_shots());
        assert_eq!((lengths(&p), p.film().video[0].strips[1].from), (vec![(0, 5), (5, 5)], 2.0));
        assert_eq!(px(&p, 5), px(&s, 2));
    }

    #[test]
    fn a_scene_that_is_not_there_is_seen_as_it_was() {
        let dir = Folder::new("gone");
        let (path, main) = (dir.at("a.anima"), dir.at("film.anima"));
        let s = scene(3, 4);
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        save(&film(&[&l]), &main);
        let read = || file::load(&main).unwrap();
        // Before anybody has read the scene, its length is known.
        let mut p = read();
        assert!(p.scenes()[0].is_waiting() && !p.follow_shots() && Moment::new(&p, &p.film(), 0).waits());
        assert_eq!((lengths(&p), l.extent()), (vec![(0, 7)], p.scenes()[0].extent()));
        assert!(p.refresh_scenes(Some(&main)) && !p.follow_shots());
        assert_eq!(px(&p, 4), px(&s, 4));
        std::fs::rename(&path, dir.at("elsewhere")).unwrap();
        assert!(p.refresh_scenes(None) && !p.refresh_scenes(None), "this is only news once");
        let p = read();
        assert_eq!(p.missing_files(), [&*path]);
        assert!(p.refresh_scenes(None));
        assert_eq!(px(&p, 4), px(&s, 4), "there is a copy");
        assert!(p.scenes()[0].trouble().unwrap().contains("not found"));
        assert_eq!(p.scenes_in_trouble().len(), 1);
        let (q, notes) = p.to_export(None).unwrap();
        assert!(px(&q, 4) == px(&s, 4) && notes.len() == 1 && notes[0].contains("“a” is not up to date"), "{notes:?}");
        std::fs::rename(dir.at("elsewhere"), &path).unwrap();
        assert!(p.refresh_scenes(None) && p.scenes_in_trouble().is_empty());
        // Without a copy there is nothing to see, but nothing moves.
        std::fs::remove_file(&path).unwrap();
        forget_copies(&path, Path::new(""));
        let mut p = read();
        assert!(p.refresh_scenes(None) && !p.follow_shots() && !Moment::new(&p, &p.film(), 0).waits());
        assert_eq!((lengths(&p), px(&p, 0)[0]), (vec![(0, 7)], [0, 0, 0, 255]));
        assert!(p.to_export(None).unwrap_err().contains("“a” cannot be shown"), "no holes in what is exported");
        assert!(Source::read(&path).is_err());
    }

    #[test]
    fn a_file_that_is_no_good_changes_nothing() {
        let dir = Folder::new("bad");
        let path = dir.at("a.anima");
        let s = scene(3, 4);
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let p = film(&[&l]);
        let good = std::fs::read(&path).unwrap();
        std::thread::sleep(Duration::from_millis(12));
        std::fs::write(&path, &good[..good.len() / 2]).unwrap();
        assert!(p.refresh_scenes(None) && !p.refresh_scenes(None));
        assert!(l.trouble().is_some() && copies_of(&path).count() == 1);
        assert_eq!(px(&p, 3), px(&s, 3), "the last good one stays");
        // It is not read over and over, unless somebody asks for it.
        save(&scene(1, 1), &path);
        assert!(!p.refresh_scenes(None));
        let (q, notes) = p.to_export(None).unwrap();
        assert!(notes.is_empty() && l.trouble().is_none());
        assert_eq!((l.extent().len, lengths(&q)), (2, vec![(0, 2)]));
        std::fs::write(&path, b"something else").unwrap();
        assert!(Linked::open(&path).unwrap_err().contains("not an Anima project"));
    }

    #[test]
    fn nothing_is_part_of_itself() {
        let dir = Folder::new("circle");
        let (a, b) = (dir.at("a.anima"), dir.at("b.anima"));
        save(&scene(3, 4), &a);
        // b shows a, and then a shows b.
        let mut p = scene(2, 2);
        let l = link(&mut p, &a);
        let s = Strip { start: 4, ..Strip::all_of(&p, &Source::Linked(l)) };
        p.film_mut().place(vec![(Place::video(0), s)], false);
        save(&p, &b);
        let mut q = scene(3, 4);
        let l = link(&mut q, &b);
        assert_eq!(l.extent().len, 11);
        let s = Strip { start: 7, ..Strip::all_of(&q, &Source::Linked(l)) };
        q.film_mut().place(vec![(Place::video(0), s)], false);
        assert_eq!(px(&q, 7 + 4), px(&scene(3, 4), 0), "scenes can have scenes in them");
        save(&q, &a);
        let mut film = film(&[&Arc::new(Linked::open(&a).unwrap())]);
        film.refresh_scenes(None);
        film.follow_shots();
        assert_eq!(film.loaded_scenes().len(), 2);
        assert!(film.scenes_in_trouble()[0].1.contains("inside of itself"));
        assert_eq!(px(&film, 7), px(&scene(2, 2), 0));
        // The same if it is the film itself.
        assert!(q.refresh_scenes(Some(&b)));
        assert!(q.scenes()[0].trouble().is_some());
    }

    #[test]
    fn a_scene_inside_of_a_scene_makes_both_longer() {
        let dir = Folder::new("nested");
        let (a, b) = (dir.at("a.anima"), dir.at("b.anima"));
        save(&scene(3, 4), &a);
        let reel = film(&[&Arc::new(Linked::open(&a).unwrap())]);
        save(&reel, &b);
        let l = Arc::new(Linked::open(&b).unwrap());
        let mut p = film(&[&l]);
        let same = p.frozen();
        assert_eq!(lengths(&p), [(0, 7)]);
        save(&scene(6, 4), &a);
        assert!(p.refresh_scenes(None) && p.follow_shots());
        assert_eq!(lengths(&p), [(0, 10)]);
        assert_eq!(px(&p, 9), px(&scene(6, 4), 9));
        // What is being exported stays as it was when that began.
        assert_eq!((lengths(&same), px(&same, 3)), (vec![(0, 7)], px(&scene(3, 4), 3)));
    }

    #[test]
    fn other_sizes_and_speeds_fit_into_the_film() {
        let dir = Folder::new("fit");
        let path = dir.at("a.anima");
        let mut s = scene(3, 5);
        (s.fps, s.width, s.background) = (12.0, 32, Some([255; 3]));
        save(&s, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = film(&[&l]);
        assert_eq!(lengths(&p), [(0, 16)]);
        let col = |v: &[Px], x: usize| v[(H / 2 * W) as usize + x];
        let shown = |p: &Project, f: u32| px(p, f);
        // It is not as wide, so there is black beside it.
        assert_eq!((col(&shown(&p, 0), 2), col(&shown(&p, 0), 61)), ([0, 0, 0, 255], [0, 0, 0, 255]));
        assert_eq!(col(&shown(&p, 0), 17), [255; 4]);
        assert_eq!(col(&shown(&p, 5), 30), px(&s, 2)[(H / 2 * 32 + 14) as usize]);
        assert_eq!(shown(&p, 4), shown(&p, 5));
        assert_ne!(shown(&p, 5), shown(&p, 6));
        // Backwards every frame is seen for as long as forwards.
        let forwards: Vec<_> = (0..16).map(|f| shown(&p, f)).collect();
        let mut cut = (*p.film()).clone();
        Arc::make_mut(&mut cut.video[0].strips[0]).run_at(-1.0);
        p.cuts = vec![Arc::new(cut)];
        let back: Vec<_> = (0..16).rev().map(|f| shown(&p, f)).collect();
        assert!(back == forwards);
        // Without paper one can see through it.
        let strip = |p: &mut Project, f: &dyn Fn(&mut Strip)| f(Arc::make_mut(&mut p.film_mut().video[0].strips[0]));
        strip(&mut p, &|s| s.paper = false);
        assert_eq!(col(&shown(&p, 0), 17), [0, 0, 0, 255]);
    }

    #[test]
    fn a_scene_can_be_shown_without_its_looks() {
        let dir = Folder::new("looks");
        let path = dir.at("a.anima");
        let level = |name: &str, high: f32| {
            let mut l = Look::new(name);
            let id = l.add(Node::new(Kind::Levels, [0.0; 2]));
            l.node_mut(id).unwrap().set_number("high", high);
            assert!(l.insert_in(l.links[0], id));
            Arc::new(l)
        };
        let plain = scene(2, 2);
        let mut own = plain.clone();
        own.looks = vec![level("own", 60.0), level("all", 30.0)];
        own.shot_mut(0).look = Some(own.looks[0].id);
        let mut all = own.clone();
        all.film_look = Some(all.looks[1].id);
        save(&all, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = film(&[&l, &l]);
        let small = |p: &Project, f: u32| {
            let cut = p.film();
            let m = Moment { scale: 0.5, ..Moment::new(p, &cut, f) };
            (m.picture().unwrap().to_px(), m.stamp())
        };
        let shows = |p: &Project, f: u32, as_in: &Project| {
            assert!(px(p, f) == px(as_in, f % 4), "frame {f}");
            assert!(small(p, f).0 == small(as_in, f % 4).0, "frame {f}, smaller");
        };
        assert!(px(&plain, 0) != px(&own, 0) && px(&own, 0) != px(&all, 0));
        (0..8).for_each(|f| shows(&p, f, &all));
        let stamps = |p: &Project| (0..8).map(|f| small(p, f).1).collect::<Vec<_>>();
        let mut known = vec![stamps(&p)];
        // Only the first clip.
        let id = p.film().video[0].strips[0].id;
        for (looks, as_in) in [(Looks::Shot, &own), (Looks::None, &plain)] {
            p.film_mut().strip_mut(id).unwrap().looks = looks;
            (0..4).for_each(|f| shows(&p, f, as_in));
            (4..8).for_each(|f| shows(&p, f, &all));
            known.push(stamps(&p));
        }
        assert!(known[0][0] != known[1][0] && known[1][0] != known[2][0] && known[0][4..] == known[2][4..]);
        // All of them. What a clip leaves out stays out.
        p.film_mut().looks = Looks::Shot;
        (0..4).for_each(|f| shows(&p, f, &plain));
        (4..8).for_each(|f| shows(&p, f, &own));
        p.film_mut().looks = Looks::None;
        (0..8).for_each(|f| shows(&p, f, &plain));
        // It is kept, and also for the shots of a scene. New clips are like the
        // others of the same scene.
        let film_path = dir.at("film.anima");
        save(&p, &film_path);
        let q = file::load(&film_path).unwrap();
        assert_eq!((q.film().looks, q.film().video[0].strips[0].looks), (Looks::None, Looks::None));
        p.film_mut().looks = Looks::All;
        p.film_mut().strip_mut(id).unwrap().looks = Looks::Shot;
        assert_eq!(p.film().looks_for(&Source::Linked(l.clone())), Looks::All, "they are not the same");
        let cut = p.film_mut();
        cut.remove(&[cut.video[0].strips[1].id], false);
        let made = cut.break_up(&[id], 24.0);
        assert_eq!((made.len(), cut.looks_for(&Source::Linked(l.clone()))), (2, Looks::Shot));
        (0..4).for_each(|f| shows(&p, f, &own));
        let as_it_is = p.clone();
        let whole = p.film_mut().put_together(&as_it_is, &l, &made)[0];
        assert_eq!(p.film().strip(whole).unwrap().looks, Looks::Shot);
        // A film in a film: only the outer one decides about all of them, but
        // what a clip of the inner one leaves out stays out.
        let mut reel = film(&[&l, &l]);
        reel.film_mut().looks = Looks::None;
        let second = reel.film().video[0].strips[1].id;
        reel.film_mut().strip_mut(second).unwrap().looks = Looks::Shot;
        save(&reel, &film_path);
        let mut outer = film(&[&Arc::new(Linked::open(&film_path).unwrap())]);
        let id = outer.film().video[0].strips[0].id;
        for broken_up in [false, true] {
            outer.film_mut().looks = Looks::All;
            if broken_up {
                assert!(outer.film_mut().break_up(&[id], 24.0).len() > 1);
            }
            (0..4).for_each(|f| shows(&outer, f, &all));
            (4..8).for_each(|f| shows(&outer, f, &own));
            outer.film_mut().looks = Looks::None;
            (0..8).for_each(|f| shows(&outer, f, &plain));
        }
    }

    #[test]
    fn a_film_can_be_shown_without_any_looks() {
        let dir = Folder::new("no-looks");
        let level = |name: &str, high: f32| {
            let mut l = Look::new(name);
            let id = l.add(Node::new(Kind::Levels, [0.0; 2]));
            l.node_mut(id).unwrap().set_number("high", high);
            assert!(l.insert_in(l.links[0], id));
            Arc::new(l)
        };
        // Two shots, one with a look of its own, and one for the whole film.
        let plain = scene(2, 2);
        let mut own = plain.clone();
        own.looks = vec![level("own", 60.0), level("all", 30.0)];
        own.shot_mut(0).look = Some(own.looks[0].id);
        let mut all = own.clone();
        all.film_look = Some(all.looks[1].id);
        let small = |p: &Project, f: u32| {
            let cut = p.film();
            Moment { scale: 0.5, ..Moment::new(p, &cut, f) }.picture().unwrap().to_px()
        };
        let same = |a: &Project, b: &Project| (0..4).all(|f| px(a, f) == px(b, f) && small(a, f) == small(b, f));
        assert!(!same(&all, &own) && !same(&own, &plain));
        for (looks, as_in) in [(Looks::None, &plain), (Looks::Shot, &own), (Looks::All, &all)] {
            let mut p = all.clone();
            p.film_mut().looks = looks;
            assert!(same(&p, as_in), "{looks:?}");
        }
        // Only one clip.
        let mut p = all.clone();
        p.film_mut();
        let id = p.film().video[0].strips[0].id;
        p.film_mut().strip_mut(id).unwrap().looks = Looks::None;
        assert!((0..2).all(|f| px(&p, f) == px(&plain, f)) && (2..4).all(|f| px(&p, f) == px(&all, f)));
        // Its own switch does not matter where it is a scene.
        let mut off = all.clone();
        off.film_mut().looks = Looks::None;
        save(&off, &dir.at("a.anima"));
        let mut outer = film(&[&Arc::new(Linked::open(&dir.at("a.anima")).unwrap())]);
        assert!(same(&outer, &all));
        outer.film_mut().looks = Looks::None;
        assert!(same(&outer, &plain));
    }

    #[test]
    fn the_sounds_of_a_scene_are_heard_where_it_is() {
        let dir = Folder::new("sound");
        let (path, voice) = (dir.at("a.anima"), dir.at("voice.wav"));
        // A second of sound that gets louder, after half a second.
        let up = (0..4800).map(|i| [(i * 5) as i16; 2]).collect();
        let mut one = Project::new("p", W, H, 24.0);
        one.shots = vec![shot("a", 0, 48)];
        one.sounds = vec![Sound::new(Arc::new(Clip::from_audio("up", Audio::new(4800, up))), 0)];
        Mix::film(&one, &one.film()).write_wav(&voice, 0.0, 1.0).unwrap();
        one.sounds = vec![Sound::new(Arc::new(Clip::read(&voice).unwrap()), 12)];
        one.film_mut();
        let id = one.film().audio[0].strips[0].id;
        one.film_mut().strip_mut(id).unwrap().fade = [6, 6];
        save(&one, &path);
        let l = Arc::new(Linked::open(&path).unwrap());
        let mut p = film(&[&l, &l]);
        let at = |m: &Mix, t: f64| {
            m.prepare();
            let mut out = [[0f32; 2]; 1];
            m.render(t, 48_000, &mut out);
            out[0][0]
        };
        let alone = Mix::film(&one, &one.film());
        let mix = Mix::film(&p, &p.film());
        for t in [0.2, 0.55, 0.7, 1.0, 1.4, 1.49, 1.7] {
            assert!((at(&mix, t) - at(&alone, t)).abs() < 1e-3 && (at(&mix, t + 2.0) - at(&alone, t)).abs() < 1e-3);
        }
        assert!(at(&mix, 1.0) > 0.2);
        // What is painted of it is as loud as what is heard.
        for t in [0.7, 1.0, 1.4, 3.0] {
            let (low, high) = mix.peaks().between(t, t + 0.001).unwrap();
            assert!((high - at(&mix, t)).abs() < 0.02 && low <= high, "{t}: {low} {high}");
        }
        assert!(mix.peaks().between(0.1, 0.3).is_none() && mix.peaks().between(1.6, 2.4).is_none());
        // Louder, later in the scene, twice as fast, and backwards.
        let mut change = |f: &dyn Fn(&mut Strip)| {
            f(Arc::make_mut(&mut p.film_mut().video[0].strips[1]));
            Mix::film(&p, &p.film())
        };
        let m = change(&|s| (s.volume.value, s.from) = (0.5, 6.0));
        assert!((at(&m, 2.75) - at(&alone, 1.0) * 0.5).abs() < 1e-3);
        let m = change(&|s| (s.speed, s.len) = (2.0, 21));
        assert!((at(&m, 2.375) - at(&alone, 1.0) * 0.5).abs() < 1e-3);
        assert!(at(&m, 2.9) == 0.0);
        let m = change(&|s| (s.speed, s.from, s.len) = (-1.0, 48.0, 48));
        for t in [0.55, 0.7, 1.0, 1.4] {
            assert!((at(&m, 4.0 - t) - at(&alone, t) * 0.5).abs() < 1e-3, "{t}");
        }
        let m = change(&|s| s.silent = true);
        assert_eq!((at(&m, 3.0), at(&m, 1.0) > 0.2), (0.0, true));
        // What was read once does not have to be read again with the next
        // version, unless it is another file.
        let clip = |l: &Linked| l.loaded().unwrap().project.clips()[0].clone();
        let before = clip(&l);
        assert!(before.ready().is_some());
        one.name = "changed".into();
        save(&one, &path);
        assert!(l.refresh(&mut Vec::new()) && Arc::ptr_eq(&clip(&l), &before));
        std::fs::write(&voice, &std::fs::read(&voice).unwrap()[..9000]).unwrap();
        save(&one, &path);
        assert!(l.refresh(&mut Vec::new()) && !Arc::ptr_eq(&clip(&l), &before));
    }

    #[test]
    fn a_movie_in_a_scene_is_kept_as_long_as_its_file_is() {
        let dir = Folder::new("movie");
        let (path, file) = (dir.at("a.anima"), dir.at("m.mp4"));
        std::fs::write(&file, b"x").unwrap();
        let mut s = scene(2, 2);
        s.add_media(Source::Movie(Arc::new(Movie::new("m".into(), file, (8, 8), 24.0, 1.0))));
        save(&s, &path);
        let l = Linked::open(&path).unwrap();
        let movie = || l.loaded().unwrap().project.movies()[0].clone();
        let before = movie();
        // Only the time of it is another one.
        let old = l.loaded().unwrap().project;
        save(&s, &path);
        assert!(!l.refresh(&mut Vec::new()) && Arc::ptr_eq(&l.loaded().unwrap().project, &old));
        s.name = "changed".into();
        save(&s, &path);
        assert!(l.refresh(&mut Vec::new()) && Arc::ptr_eq(&movie(), &before));
        assert_eq!(movie().progress(), Progress::Missing);
    }

    #[test]
    fn a_file_that_cannot_be_read_when_the_film_is_opened_is_seen_as_it_was() {
        let dir = Folder::new("half");
        let (path, film_path) = (dir.at("a.anima"), dir.at("film.anima"));
        save(&scene(3, 4), &path);
        let p = film(&[&Arc::new(Linked::open(&path).unwrap())]);
        save(&p, &film_path);
        // Only half of it has come from the others so far.
        let all = std::fs::read(&path).unwrap();
        std::fs::write(&path, &all[..all.len() / 2]).unwrap();
        let q = file::load(&film_path).unwrap();
        q.refresh_scenes(None);
        let l = q.scenes()[0].clone();
        assert!(l.trouble().is_some() && px(&q, 5) == px(&p, 5));
        std::thread::sleep(Duration::from_millis(12));
        std::fs::write(&path, &all).unwrap();
        l.insist();
        q.refresh_scenes(None);
        assert!(l.trouble().is_none() && px(&q, 5) == px(&p, 5));
    }
}
