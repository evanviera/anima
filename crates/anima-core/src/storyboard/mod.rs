//! Storyboard Pro project import: a packed project (`.sbpz`), or the `.sboard`
//! in the folder of one that is not.
//!
//! Such a folder holds the board itself, which is XML (see [`board`]), and
//! every drawing in a file of its own (see [`tvg`]):
//!
//! ```text
//! Name/Name.sboard
//! Name/elements/Draw/Draw-12.tvg
//! Name/audio/…
//! ```
//!
//! A `.sbpz` is a 7z archive of the folder (see [`archive`]). Palettes and the
//! small pictures of the panels are left alone; drawings carry their colours.
//!
//! Scenes become shots. The panels of a scene follow each other in it, and
//! layers of the same name in one panel after another become one layer. Where a
//! layer or a group stands still, its place, size and angle are part of the
//! pixels, which are made straight from the curves; where it moves, the layer
//! gets keys. So does the camera.

mod archive;
mod board;
mod lzma;
mod paint;
#[cfg(test)]
mod tests;
mod tvg;
mod xml;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use rayon::prelude::*;

use self::archive::Archive;
use self::board::Board;
use self::tvg::Affine;
use crate::camera::Camera;
use crate::doc::{Instance, Layer, Project, Shot};
use crate::export::Progress;
use crate::film::{Marker, Strip};
use crate::geom::IRect;
use crate::image::Image;
use crate::keyed::Ease;
use crate::motion::{Channel, Curve, Key, Motion};
use crate::sound::{Clip, Sound};

#[derive(Debug, thiserror::Error)]
pub enum SbError {
    #[error("this is not a Storyboard Pro project")]
    NotOne,
    #[error("the project is damaged")]
    Broken,
    #[error("the project is protected by a password")]
    Secret,
    #[error("the archive is packed in a way Anima cannot read; unpack it and open the .sboard in its folder")]
    Packing,
    #[error("the project contains no scenes")]
    Empty,
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug)]
pub struct Import {
    pub project: Project,
    /// What could not be carried over, in plain words.
    pub notes: Vec<String>,
}

/// Opens a `.sbpz`, a `.sboard`, or the folder of a project. `progress` counts
/// drawings.
pub fn open(path: &Path, progress: &Progress) -> Result<Import, SbError> {
    let source = Source::open(path)?;
    let text = source.board()?;
    let text = String::from_utf8_lossy(&text);
    let doc = xml::Doc::read(&text).ok_or(SbError::Broken)?;
    let board = Board::read(&doc).ok_or(SbError::NotOne)?;
    if board.shots.is_empty() {
        return Err(SbError::Empty);
    }
    let name = if path.is_dir() { path.file_name() } else { path.file_stem() };
    let name = name.map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    build(&board, &source, &name, progress)
}

/// Whether this is the folder of a project that is not packed.
pub fn is_folder(path: &Path) -> bool {
    path.is_dir() && std::fs::read_dir(path).is_ok_and(|mut l| l.any(|e| e.is_ok_and(|e| is_board(&e.path()))))
}

/// Where the files of a project are.
enum Source {
    Folder { root: PathBuf, board: PathBuf },
    Packed { archive: Archive, names: HashMap<String, usize>, root: String, board: usize },
}

impl Source {
    fn open(path: &Path) -> Result<Source, SbError> {
        if path.is_dir() {
            let mut boards: Vec<PathBuf> = std::fs::read_dir(path)?.flatten().map(|e| e.path()).collect();
            boards.retain(|p| is_board(p));
            let names: Vec<String> = boards.iter().map(|p| p.to_string_lossy().into_owned()).collect();
            let folder = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let i = best_board(&names, &folder).ok_or(SbError::NotOne)?;
            return Ok(Source::Folder { root: path.into(), board: boards.swap_remove(i) });
        }
        if is_board(path) {
            return Ok(Source::Folder { root: path.parent().unwrap_or(Path::new("")).into(), board: path.into() });
        }
        let archive = Archive::open(path)?;
        // The nearest to the top.
        let depth = |name: &str| name.matches('/').count();
        let boards = archive.files.iter().enumerate().filter(|(_, f)| is_board(Path::new(&f.name)));
        let top = boards.clone().map(|(_, f)| depth(&f.name)).min().ok_or(SbError::NotOne)?;
        let (at, list): (Vec<usize>, Vec<String>) =
            boards.filter(|(_, f)| depth(&f.name) == top).map(|(i, f)| (i, f.name.clone())).unzip();
        let first = list.first().and_then(|n| n.rsplit_once('/')).map_or("", |(folder, _)| folder);
        let folder = first.rsplit('/').next().unwrap_or_default().to_owned();
        let i = best_board(&list, &folder).ok_or(SbError::NotOne)?;
        let root = list[i].rsplit_once('/').map(|(folder, _)| format!("{folder}/")).unwrap_or_default();
        let names = archive.files.iter().enumerate().map(|(i, f)| (f.name.clone(), i)).collect();
        Ok(Source::Packed { archive, names, root, board: at[i] })
    }

    fn board(&self) -> Result<Vec<u8>, SbError> {
        match self {
            Source::Folder { board, .. } => Ok(std::fs::read(board)?),
            Source::Packed { archive, board, .. } => {
                let out = Mutex::new(Vec::new());
                archive.read(&[*board], &|_, data| *out.lock().unwrap_or_else(|e| e.into_inner()) = data)?;
                Ok(out.into_inner().unwrap_or_else(|e| e.into_inner()))
            }
        }
    }

    /// Reads files, named from the project's folder on, and hands them on by
    /// their number in the list. Those that are not there come as nothing.
    fn read(&self, files: &[String], each: &(dyn Fn(usize, Option<Vec<u8>>) + Sync)) -> Result<(), SbError> {
        match self {
            Source::Folder { root, .. } => {
                files.par_iter().with_max_len(1).enumerate().for_each(|(i, f)| {
                    // Nothing outside of the folder is any business of ours.
                    let inside = Path::new(f).components().all(|c| matches!(c, std::path::Component::Normal(_)));
                    each(i, inside.then(|| std::fs::read(root.join(f)).ok()).flatten());
                });
                Ok(())
            }
            Source::Packed { archive, names, root, .. } => {
                let mut wanted = Vec::new();
                let mut back: HashMap<usize, Vec<usize>> = HashMap::new();
                for (i, f) in files.iter().enumerate() {
                    match names.get(&format!("{root}{f}")) {
                        Some(at) => {
                            wanted.push(*at);
                            back.entry(*at).or_default().push(i);
                        }
                        None => each(i, None),
                    }
                }
                archive.read(&wanted, &|at, data| {
                    for i in back.get(&at).into_iter().flatten() {
                        each(*i, Some(data.clone()));
                    }
                })
            }
        }
    }

    /// Where a file is, if it is one of its own.
    fn path(&self, file: &str) -> Option<PathBuf> {
        match self {
            Source::Folder { root, .. } => Some(root.join(file)),
            Source::Packed { .. } => None,
        }
    }

    /// Sound files of the project, from its folder on.
    fn sounds(&self) -> Vec<String> {
        let mut out: Vec<String> = match self {
            Source::Folder { root, .. } => ["audio", "sound", "sounds"]
                .iter()
                .flat_map(|folder| std::fs::read_dir(root.join(folder)).into_iter().flatten().flatten())
                .filter_map(|e| Some(e.path().strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/")))
                .collect(),
            Source::Packed { names, root, .. } => {
                names.keys().filter_map(|n| n.strip_prefix(root.as_str())).map(str::to_owned).collect()
            }
        };
        out.retain(|n| board::is_sound(n));
        out.sort();
        out
    }
}

fn is_board(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("sboard"))
}

/// A folder can hold several versions. The one named like it is the one it was
/// last saved as; otherwise the last by name.
fn best_board(names: &[String], folder: &str) -> Option<usize> {
    let stem = |n: &str| n.rsplit(['/', '\\']).next().unwrap_or(n).rsplit_once('.').map(|(s, _)| s.to_lowercase());
    let same = names.iter().position(|n| stem(n) == Some(folder.to_lowercase()));
    same.or_else(|| (0..names.len()).max_by_key(|i| stem(&names[*i])))
}

// --------------------------------------------------------------- the project

/// A drawing at one place.
struct Job {
    file: usize,
    map: Affine,
}

/// A layer of a shot while it is put together from panels.
struct Row {
    name: String,
    groups: Vec<String>,
    hidden: bool,
    parts: Vec<Part>,
}

/// What one panel gives to a layer. Frames are those of the shot.
struct Part {
    start: u32,
    /// First frame, the one after the last, and which job.
    cells: Vec<(u32, u32, usize)>,
    opacity: Vec<f32>,
    /// Where it goes from its picture, frame by frame. None if it stays.
    way: Option<Vec<Affine>>,
    pivot: (f64, f64),
}

fn build(board: &Board, source: &Source, name: &str, progress: &Progress) -> Result<Import, SbError> {
    let mut notes = Notes::default();
    let mut project = Project::new(name, board.size.0, board.size.1, board.fps);
    if (project.width, project.height) != board.size {
        let (w, h) = board.size;
        notes.add(format!("The picture size of {w} × {h} was cut to {} × {}.", project.width, project.height));
    }
    let sheet = project.sheet();

    let mut jobs: Vec<Job> = Vec::new();
    let mut known = HashMap::new();
    let shots: Vec<Vec<Row>> = board
        .shots
        .iter()
        .map(|shot| {
            let mut rows = Vec::new();
            for panel in &shot.panels {
                add_panel(&mut rows, panel, shot, board, sheet, &mut |job| {
                    let key = (job.file, job.map.0.map(f64::to_bits));
                    *known.entry(key).or_insert_with(|| {
                        jobs.push(job);
                        jobs.len() - 1
                    })
                });
            }
            rows
        })
        .collect();

    let pictures = pictures(board, source, &jobs, sheet, progress)?;
    let mut damaged = BTreeMap::new();
    let mut texts = BTreeMap::new();
    let mut cut = BTreeMap::new();
    project.shots.clear();
    for (from, rows) in board.shots.iter().zip(shots) {
        for (_, _, job) in rows.iter().flat_map(|r| &r.parts).flat_map(|p| &p.cells) {
            let p = &pictures[*job];
            for (list, is) in [(&mut damaged, p.damaged), (&mut texts, p.text), (&mut cut, p.cut)] {
                if is {
                    list.entry(from.name.clone()).or_insert_with(Vec::new).push(*job);
                }
            }
        }
        let mut shot = Shot::new(from.name.clone());
        let mut layers = stack(rows, &pictures, from.len);
        if layers.is_empty() {
            layers.push(Arc::new(Layer::with_instances("Layer 1", 0, vec![Instance::blank(from.len)])));
        }
        shot.set_layers(layers);
        shot.camera = camera(board, from, project.canvas());
        project.shots.push(Arc::new(shot));
    }
    let mut about = |what: &str, list: BTreeMap<String, Vec<usize>>| {
        let names = list.into_iter().map(|(shot, mut jobs)| {
            jobs.sort_unstable();
            jobs.dedup();
            format!("{shot} ({})", jobs.len())
        });
        let names: Vec<String> = names.collect();
        if !names.is_empty() {
            notes.about(what, names);
        }
    };
    about("Some drawings could not be read and are empty, in these scenes", damaged);
    about("Text boxes were left out in these scenes", texts);
    about("Some drawings reach further than Anima's sheet and were cut there, in these scenes", cut);
    // A pinned layer that is seen by a camera that moves would have to follow it.
    for shot in board.shots.iter().filter(|s| !s.camera.is_still()) {
        let mut names: Vec<&str> =
            shot.panels.iter().flat_map(|p| &p.layers).filter(|l| l.pinned).map(|l| &*l.name).collect();
        names.dedup();
        if !names.is_empty() {
            let names = format!("{} ({})", shot.name, names.join(", "));
            notes.about("These layers were pinned to a camera that moves, and are now fixed to the paper", [names]);
        }
    }
    for (kind, shot) in &board.transitions {
        notes.about(&format!("The transition “{kind}” became a dissolve"), [shot.clone()]);
    }
    sound(board, source, &mut project, &mut notes)?;
    film(board, &mut project, &mut notes);
    Ok(Import { project, notes: notes.finish() })
}

/// Lays the layers of a panel over those of the panels before it.
fn add_panel(
    rows: &mut Vec<Row>,
    panel: &board::Panel,
    shot: &board::Shot,
    board: &Board,
    sheet: IRect,
    job: &mut dyn FnMut(Job) -> usize,
) {
    // Both from the bottom up.
    let new: Vec<&board::Layer> = panel.layers.iter().rev().collect();
    let same = |row: &Row, l: &board::Layer| row.name == l.name && row.hidden == l.hidden && row.groups == l.groups;
    let pairs = common(rows.len(), new.len(), |i, k| same(&rows[i], new[k]));
    let mut at = 0;
    let mut pairs = pairs.into_iter().peekable();
    let mut added = 0;
    for (k, layer) in new.iter().enumerate() {
        let part = part(layer, panel, shot, board, sheet, job);
        if let Some((i, _)) = pairs.next_if(|p| p.1 == k) {
            at = i + added;
        } else {
            // Right over the one below it.
            let empty =
                Row { name: layer.name.clone(), groups: layer.groups.clone(), hidden: layer.hidden, parts: vec![] };
            rows.insert(at, empty);
            added += 1;
        }
        rows[at].parts.extend(part);
        at += 1;
    }
}

/// The longest list of pairs (i, k) for which `same` is true and in which both
/// go up: which layers go on in a panel, without two of them changing places.
fn common(n: usize, m: usize, same: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    let mut best = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, k: usize| i * (m + 1) + k;
    for i in (0..n).rev() {
        for k in (0..m).rev() {
            best[at(i, k)] =
                if same(i, k) { best[at(i + 1, k + 1)] + 1 } else { best[at(i + 1, k)].max(best[at(i, k + 1)]) };
        }
    }
    let (mut i, mut k) = (0, 0);
    let mut out = Vec::new();
    while i < n && k < m {
        if same(i, k) {
            out.push((i, k));
            (i, k) = (i + 1, k + 1);
        } else if best[at(i + 1, k)] >= best[at(i, k + 1)] {
            i += 1;
        } else {
            k += 1;
        }
    }
    out
}

fn part(
    layer: &board::Layer,
    panel: &board::Panel,
    shot: &board::Shot,
    board: &Board,
    sheet: IRect,
    job: &mut dyn FnMut(Job) -> usize,
) -> Option<Part> {
    let (start, end) = (panel.start.min(shot.len), (panel.start + panel.len).min(shot.len));
    if start >= end {
        return None;
    }
    // Curves count from one.
    let own = |frame: u32| (frame - panel.start + panel.from + 1) as f64;
    let place = |frame: u32| board.place(layer, own(frame), &shot.camera, (frame + 1) as f64);
    let (mut map, mut way) = (place(start), None);
    if !layer.is_still(&shot.camera) {
        let places: Vec<Affine> = (start..end).map(place).collect();
        // The first of those that are as good as equal.
        let big = places.iter().fold(map, |a, b| if b.stretch() > a.stretch() * 1.000_1 { *b } else { a });
        let small = places.iter().map(|m| m.stretch()).fold(f64::MAX, f64::min);
        // As big as it ever gets, to stay sharp, but not so big that what the
        // frame shows when it is small does not fit on the sheet.
        let room = sheet.width() as f64 / board.size.0 as f64 * 0.9;
        let k = (room * small / big.stretch()).min(1.0);
        let (x, y) = (board.size.0 as f64 / 2.0, board.size.1 as f64 / 2.0);
        let base = big.then(&Affine([k, 0.0, 0.0, k, x * (1.0 - k), y * (1.0 - k)]));
        if let Some(back) = base.invert() {
            map = base;
            way = Some(places.iter().map(|m| back.then(m)).collect());
        }
    }
    let mut cells = Vec::new();
    for (a, b, file) in &layer.drawings {
        let frame = |f: u32| (f as i64 - panel.from as i64 + panel.start as i64).clamp(start as i64, end as i64) as u32;
        if frame(*a) < frame(*b) {
            cells.push((frame(*a), frame(*b), job(Job { file: *file, map })));
        }
    }
    let opacity = |f: u32| (layer.opacity.at(own(f)) / 100.0).clamp(0.0, 1.0) as f32;
    let frames = if layer.opacity.is_still() { start..start + 1 } else { start..end };
    let opacity = frames.map(opacity).collect();
    Some(Part { start, cells, opacity, way, pivot: map.apply(layer.pivot()) })
}

struct Picture {
    image: Arc<Image>,
    damaged: bool,
    text: bool,
    cut: bool,
}

fn pictures(
    board: &Board,
    source: &Source,
    jobs: &[Job],
    sheet: IRect,
    progress: &Progress,
) -> Result<Vec<Picture>, SbError> {
    let mut by_file: Vec<Vec<usize>> = vec![Vec::new(); board.files.len()];
    jobs.iter().enumerate().for_each(|(i, j)| by_file[j.file].push(i));
    // Files only seen where a panel is cut off are not needed.
    let used: Vec<usize> = (0..by_file.len()).filter(|f| !by_file[*f].is_empty()).collect();
    let files: Vec<String> = used.iter().map(|f| board.files[*f].clone()).collect();
    progress.total.store(files.len() as u32, Ordering::Relaxed);
    let out: Mutex<Vec<Option<Picture>>> = Mutex::new(jobs.iter().map(|_| None).collect());
    source.read(&files, &|i, data| {
        if progress.cancel.load(Ordering::Relaxed) {
            return;
        }
        let drawing = data.and_then(|d| tvg::read(&d).ok());
        for at in &by_file[used[i]] {
            let map = &jobs[*at].map;
            let (image, cut) = drawing.as_ref().map(|d| paint::paint(d, map, sheet)).unwrap_or_default();
            let text = drawing.as_ref().is_some_and(|d| d.text);
            let picture = Picture { image: Arc::new(image), damaged: drawing.is_none(), text, cut };
            out.lock().unwrap_or_else(|e| e.into_inner())[*at] = Some(picture);
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
    })?;
    if progress.cancel.load(Ordering::Relaxed) {
        return Err(SbError::Cancelled);
    }
    let out = out.into_inner().unwrap_or_else(|e| e.into_inner());
    // One that never came out of a damaged archive is empty.
    let empty = || Picture { image: Arc::default(), damaged: true, text: false, cut: false };
    Ok(out.into_iter().map(|p| p.unwrap_or_else(empty)).collect())
}

/// Makes the layers of a shot, with a folder for every group.
fn stack(rows: Vec<Row>, pictures: &[Picture], len: u32) -> Vec<Arc<Layer>> {
    let mut out: Vec<Arc<Layer>> = Vec::new();
    let mut open: Vec<String> = Vec::new();
    let close = |open: &mut Vec<String>, keep: usize, out: &mut Vec<Arc<Layer>>| {
        while open.len() > keep {
            let Some(name) = open.pop() else { break };
            out.push(Arc::new(Layer { depth: open.len() as u8, ..Layer::folder(name) }));
        }
    };
    let mut end = 0;
    for row in rows {
        let same = open.iter().zip(&row.groups).take_while(|(a, b)| a == b).count();
        close(&mut open, same, &mut out);
        open.extend(row.groups[same..].iter().cloned());
        let mut layer = layer(&row, pictures);
        layer.depth = open.len() as u8;
        end = end.max(layer.end());
        out.push(Arc::new(layer));
    }
    close(&mut open, 0, &mut out);
    // The last panel can be empty and still has its time.
    if let Some(l) = out.first_mut().filter(|_| end < len) {
        let l = Arc::make_mut(l);
        l.instances.push(Instance::blank(len - l.end()));
    }
    out
}

fn layer(row: &Row, pictures: &[Picture]) -> Layer {
    let mut list: Vec<Instance> = Vec::new();
    let mut start = None;
    let mut at = 0;
    for (from, to, job) in row.parts.iter().flat_map(|p| &p.cells) {
        if start.is_none() {
            (start, at) = (Some(*from), *from);
        }
        // Panels follow each other, so this is only for a damaged board.
        if *from < at {
            continue;
        }
        if *from > at {
            list.push(Instance::blank(from - at));
        }
        let image = &pictures[*job].image;
        match list.last_mut() {
            Some(l) if *from == at && (Arc::ptr_eq(&l.image, image) || l.image.same_pixels(image)) => {
                l.len += to - from
            }
            _ => list.push(Instance::new(image.clone(), to - from)),
        }
        at = *to;
    }
    let mut out = match start {
        Some(start) => Layer::with_instances(&row.name, start, list),
        None => Layer::new(&row.name),
    };
    out.visible = !row.hidden;
    // Only what is seen counts; a panel without the layer can say anything.
    let parts: Vec<&Part> = row.parts.iter().filter(|p| !p.cells.is_empty()).collect();
    let first = parts.first().map_or(1.0, |p| p.opacity[0]);
    if parts.iter().all(|p| p.opacity.iter().all(|o| *o == first)) {
        out.opacity = first;
    } else {
        let steps = parts.iter().map(|p| (p.start, p.opacity.iter().map(|o| [*o]).collect())).collect();
        let [curve] = curves(steps, [1.0], [1.0 / 512.0]);
        *out.motion.curve_mut(Channel::Opacity) = curve;
    }
    if let Some(moving) = parts.iter().find(|p| p.way.is_some()) {
        let pivot = (moving.pivot.0 as f32, moving.pivot.1 as f32);
        let steps =
            parts.iter().map(|p| (p.start, p.way.as_ref().map_or(vec![still()], |w| poses(w, pivot)))).collect();
        // A quarter of a pixel, also at the edges of the frame.
        let curves = curves(steps, still(), [0.25, 0.25, 0.000_3, 0.000_3, 0.02]);
        let opacity = out.motion.curve(Channel::Opacity).clone();
        out.motion = Motion::around(Some(pivot));
        *out.motion.curve_mut(Channel::Opacity) = opacity;
        for (channel, curve) in Channel::PLACE.into_iter().zip(curves) {
            *out.motion.curve_mut(channel) = curve;
        }
    }
    out
}

/// Position, scale and turn of a layer that stays where it is.
fn still() -> [f32; 5] {
    Channel::PLACE.map(Channel::still)
}

/// How a layer has to be moved, scaled and turned around `pivot` for each of
/// the places it goes to.
fn poses(way: &[Affine], pivot: (f32, f32)) -> Vec<[f32; 5]> {
    let pivot = (pivot.0 as f64, pivot.1 as f64);
    let mut last = 0.0;
    way.iter()
        .map(|m| {
            let [a, b, c, d, ..] = m.0;
            let (x, y) = m.apply(pivot);
            let wide = a.hypot(b);
            let turn = b.atan2(a).to_degrees();
            // The short way round from the frame before.
            last = turn + ((last - turn) / 360.0_f64).round() * 360.0;
            let high = (a * d - b * c) / wide.max(1e-9);
            [x - pivot.0, y - pivot.1, wide, high, last].map(|v| v as f32)
        })
        .collect()
}

/// Curves with keys only where they are needed to stay within `near` of the
/// values given for every frame. Each step begins at its frame; one with a
/// single value keeps it until the next step.
fn curves<const N: usize>(steps: Vec<(u32, Vec<[f32; N]>)>, usual: [f32; N], near: [f32; N]) -> [Curve; N] {
    let mut keys: [Vec<Key>; N] = std::array::from_fn(|_| Vec::new());
    for (start, values) in &steps {
        let mut at = vec![0, values.len() - 1];
        at.dedup();
        // One more at the worst place, as long as there is one.
        let mut todo = vec![(0, values.len() - 1)];
        while let Some((a, b)) = todo.pop() {
            let off = |i: usize| {
                let t = (i - a) as f32 / (b - a) as f32;
                (0..N)
                    .map(|c| (values[a][c] + (values[b][c] - values[a][c]) * t - values[i][c]).abs() / near[c])
                    .fold(0.0, f32::max)
            };
            let worst = (a + 1..b).map(|i| (i, off(i))).max_by(|x, y| x.1.total_cmp(&y.1));
            if let Some((i, _)) = worst.filter(|w| w.1 > 1.0) {
                at.push(i);
                todo.extend([(a, i), (i, b)]);
            }
        }
        at.sort_unstable();
        for (c, keys) in keys.iter_mut().enumerate() {
            let first = values[0][c];
            let level = values.iter().all(|v| (v[c] - first).abs() <= near[c] * 0.01);
            // Nothing new since the last step.
            if level && keys.last().is_some_and(|k| k.ease == Ease::Hold && k.value == first) {
                continue;
            }
            let used = if level { &at[..1] } else { &at[..] };
            for i in used {
                let ease = if Some(i) == used.last() { Ease::Hold } else { Ease::Linear };
                keys.push(Key { ease, ..Key::new((*start as usize + i) as i32, values[*i][c]) });
            }
        }
    }
    let mut keys = keys.into_iter();
    std::array::from_fn(|c| match keys.next().unwrap_or_default().as_slice() {
        [] => Curve::new(usual[c]),
        [one] => Curve::new(one.value),
        list => Curve::with_keys(list[0].value, list.iter().copied()),
    })
}

fn camera(board: &Board, shot: &board::Shot, canvas: IRect) -> Camera {
    let frames = if shot.camera.is_still() { 1 } else { shot.len.max(1) };
    let middle = (canvas.width() as f64 / 2.0, canvas.height() as f64 / 2.0);
    let mut last = 0.0;
    let values = (0..frames).map(|f| {
        let ((x, y), zoom, turn) = board.camera(&shot.camera, (f + 1) as f64);
        last = turn + ((last - turn) / 360.0_f64).round() * 360.0;
        [x - middle.0, y - middle.1, zoom, last].map(|v| v as f32)
    });
    // One that never left its place is not worth a number like 1.0000001.
    let tidy = |v: [f32; 4]| {
        let usual = [0.0, 0.0, 1.0, 0.0];
        std::array::from_fn(|c| if (v[c] - usual[c]).abs() < 1e-4 { usual[c] } else { v[c] })
    };
    let curves = curves(vec![(0, values.map(tidy).collect())], [0.0, 0.0, 1.0, 0.0], [0.25, 0.25, 0.000_3, 0.02]);
    let mut motion = Motion::default();
    for (channel, curve) in [Channel::X, Channel::Y, Channel::ScaleX, Channel::Turn].into_iter().zip(curves) {
        *motion.curve_mut(channel) = curve;
    }
    let is_still = !motion.is_keyed();
    let whole = Camera::from_curves(&motion);
    if is_still {
        Camera::new(whole.at(0))
    } else {
        whole
    }
}

/// Puts the shots together where they do not simply follow each other, and the
/// texts below the panels where they belong.
fn film(board: &Board, project: &mut Project, notes: &mut Notes) {
    let mut end = 0;
    let plain = board.shots.iter().all(|s| s.start == std::mem::replace(&mut end, s.start + s.len) && !s.dissolve);
    let mut markers: BTreeMap<u32, String> = BTreeMap::new();
    for shot in &board.shots {
        for panel in shot.panels.iter().filter(|p| !p.captions.is_empty() && p.start < shot.len) {
            let text = panel.captions.iter().map(|(what, text)| match what.as_str() {
                "" => text.clone(),
                what => format!("{what}: {text}"),
            });
            let text = text.collect::<Vec<_>>().join(" / ");
            let all = markers.entry(shot.start + panel.start).or_default();
            all.push_str(if all.is_empty() { "" } else { " / " });
            all.push_str(&text);
        }
    }
    if plain && markers.is_empty() {
        return;
    }
    if !markers.is_empty() {
        notes.add(format!(
            "The texts below the panels, such as dialogue and notes, are markers in the film now ({}).",
            markers.len()
        ));
    }
    let cut = project.film_mut();
    cut.markers = markers.into_iter().map(|(frame, name)| Marker { frame, name, tag: 0 }).collect();
    if plain {
        return;
    }
    let Some(track) = cut.video.first_mut() else { return };
    let list = &board.shots;
    let mut strips: Vec<Arc<Strip>> = Vec::new();
    for (i, (shot, strip)) in list.iter().zip(&track.strips).enumerate() {
        let mut strip = Strip::clone(strip);
        // Two shots that lie over each other are cut in the middle of that.
        let over = |a: &board::Shot, b: &board::Shot| (a.start + a.len).saturating_sub(b.start).min(a.len).min(b.len);
        let before = i.checked_sub(1).and_then(|i| list.get(i)).map_or(0, |last| over(last, shot));
        let after = list.get(i + 1).map_or(0, |next| over(shot, next));
        let (skip, less) = (before / 2, after - after / 2);
        strip.start = shot.start + skip;
        strip.len = shot.len.saturating_sub(skip + less).max(1);
        if skip + less > 0 {
            strip.from += skip as f64;
            strip.whole = false;
        }
        strip.dissolve = if shot.dissolve { before } else { 0 };
        // Never on top of the last one, whatever the board says.
        if strips.last().is_none_or(|last| last.end() <= strip.start) {
            strips.push(Arc::new(strip));
        }
    }
    track.strips = strips;
}

fn sound(board: &Board, source: &Source, project: &mut Project, notes: &mut Notes) -> Result<(), SbError> {
    let files = source.sounds();
    if files.is_empty() {
        let lost: Vec<String> = board.sounds.iter().map(|s| short(&s.0).to_owned()).collect();
        if !lost.is_empty() {
            notes.about("These sounds are not in the project's folder", lost);
        }
        return Ok(());
    }
    let read = Mutex::new(BTreeMap::new());
    let done = source.read(&files, &|i, data| {
        // Only what is packed has to become part of the project.
        let clip = data.map(|d| match source.path(&files[i]) {
            Some(path) => Clip::at(&path),
            None => Clip::new(short(&files[i]), d),
        });
        let clip = clip.filter(|c| c.audio().seconds() > 0.0);
        read.lock().unwrap_or_else(|e| e.into_inner()).insert(i, clip);
    });
    // Drawings are worth having without the sounds.
    if let Err(e @ (SbError::Io(_) | SbError::Cancelled)) = done {
        return Err(e);
    }
    let mut read = read.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut loose = Vec::new();
    let mut sounds = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let name = short(file);
        let Some(clip) = read.remove(&i).flatten().map(Arc::new) else {
            notes.about("These sounds could not be read", [name.to_owned()]);
            continue;
        };
        let mut starts = board.sounds.iter().filter(|s| short(&s.0) == name).filter_map(|s| s.1).peekable();
        if starts.peek().is_none() {
            loose.push(name.to_owned());
            sounds.push(Sound { muted: true, ..Sound::new(clip, 0) });
            continue;
        }
        sounds.extend(starts.map(|start| Sound::new(clip.clone(), start as i64)));
    }
    if !loose.is_empty() {
        notes.about("It is not known when these sounds play. They are muted, at the start of the project", loose);
    }
    project.sounds.extend(sounds);
    Ok(())
}

/// The name of a file without its folders.
fn short(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Collects names under a common explanation.
#[derive(Default)]
struct Notes {
    lines: Vec<String>,
    named: Vec<(String, Vec<String>)>,
}

impl Notes {
    fn add(&mut self, line: String) {
        self.lines.push(line);
    }

    fn about(&mut self, what: &str, names: impl IntoIterator<Item = String>) {
        let at = self.named.iter().position(|n| n.0 == what).unwrap_or_else(|| {
            self.named.push((what.to_owned(), Vec::new()));
            self.named.len() - 1
        });
        self.named[at].1.extend(names);
    }

    fn finish(mut self) -> Vec<String> {
        for (what, names) in self.named {
            let more = names.len().saturating_sub(12);
            let mut list = names[..names.len() - more].join(", ");
            if more > 0 {
                list.push_str(&format!(" and {more} more"));
            }
            self.lines.push(format!("{what}: {list}"));
        }
        self.lines
    }
}
