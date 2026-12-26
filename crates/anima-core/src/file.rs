//! The `.anima` project file.
//!
//! ```text
//! magic(8) | manifest offset u64 | manifest length u64 | tile blobs... | manifest JSON
//! ```
//!
//! Tiles are stored once each (duplicated drawings cost nothing on disk) and
//! LZ4-compressed, so saving a feature-sized shot takes well under a second.
//! Saving goes to a temporary file that is renamed into place: a crash never
//! damages the previous version.

use crate::blend::BlendMode;
use crate::camera::{Camera, Pose};
use crate::comp::{Backdrop, File, Kind, Look, Node, Source, Value};
use crate::doc::{Behavior, Coloring, Group, Instance, Layer, Mark, Project, Shot, MAX_FRAME};
use crate::image::{Image, Px, Tile, TILE_LEN};
use crate::keyed::{Between, Ease, Key, Keyed};
use crate::sound::{Clip, Sound};
use crate::timing::Timing;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

pub const EXTENSION: &str = "anima";
const MAGIC: &[u8; 8] = b"ANIMA\x01\r\n";
const HEADER: u64 = 24;
/// 1: the first one. 2: sound, and layers that colour in lines. 3: cameras,
/// groups and looks. Files that do not use these are still written in the
/// oldest version that can hold them.
const VERSION: u32 = 3;

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("this is not an Anima project")]
    NotAProject,
    #[error("this project was made with a newer version of Anima (format {0})")]
    TooNew(u32),
    #[error("the project file is damaged: {0}")]
    Damaged(String),
}

fn damaged(what: impl std::fmt::Display) -> FileError {
    FileError::Damaged(what.to_string())
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    name: String,
    width: u32,
    height: u32,
    fps: f32,
    background: Option<[u8; 3]>,
    shots: Vec<ShotDto>,
    /// Per image: (tile x, tile y, blob index).
    images: Vec<Vec<(i32, i32, u32)>>,
    /// (offset, compressed length)
    blobs: Vec<(u64, u32)>,
    /// Sound files: (name, offset, length)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    clips: Vec<(String, u64, u64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sounds: Vec<SoundDto>,
    /// Absent if they are the usual ones and nothing makes use of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    groups: Option<Vec<GroupDto>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    looks: Vec<LookDto>,
    /// Picture files of the looks: (name, offset, length)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pictures: Vec<(String, u64, u64)>,
}

#[derive(Serialize, Deserialize)]
struct GroupDto {
    name: String,
    tag: u8,
    depth: f32,
}

#[derive(Serialize, Deserialize)]
struct KeyedDto<T> {
    value: T,
    /// (frame, value, how it goes on to the next)
    #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
    keys: Vec<(i32, T, Ease)>,
}

/// Position of the middle, zoom and turn.
type PoseDto = [f32; 4];

#[derive(Serialize, Deserialize)]
struct LookDto {
    name: String,
    nodes: Vec<NodeDto>,
    /// (from, to, socket), by place in the list of nodes.
    links: Vec<(u32, u32, u32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    backdrops: Vec<BackdropDto>,
}

#[derive(Serialize, Deserialize)]
struct BackdropDto {
    name: String,
    rect: [f32; 4],
    colour: [u8; 3],
}

#[derive(Serialize, Deserialize)]
struct NodeDto {
    kind: String,
    pos: [f32; 2],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    muted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    folded: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
    values: BTreeMap<String, ValueDto>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ValueDto {
    Number(KeyedDto<f32>),
    Colour(KeyedDto<[f32; 3]>),
    Shot,
    /// By place in the list of groups.
    Group(u32),
    Rest,
    Layer(String),
    Pictures(Vec<u32>),
    Curves(Vec<Vec<(f32, f32)>>),
    Gradient(Vec<(f32, [f32; 3])>),
    Palette(Vec<([u8; 3], [u8; 3])>),
}

/// More than anybody could need, so that a damaged file does not take forever.
const MAX_NODES: usize = 4096;
const MAX_KEYS: usize = 1 << 16;

fn keyed_out<T: Between, D>(k: &Keyed<T>, f: impl Fn(&T) -> D) -> KeyedDto<D> {
    KeyedDto { value: f(&k.value), keys: k.keys().iter().map(|k| (k.frame, f(&k.value), k.ease)).collect() }
}

fn keyed_in<T: Between, D>(d: KeyedDto<D>, f: impl Fn(D) -> T) -> Keyed<T> {
    let limit = 2 * MAX_FRAME as i32;
    let ok = d.keys.into_iter().filter(|k| (-limit..=limit).contains(&k.0)).take(MAX_KEYS);
    Keyed::with_keys(f(d.value), ok.map(|(frame, v, ease)| Key { frame, value: f(v), ease }).collect())
}

fn camera_out(c: &Camera) -> KeyedDto<PoseDto> {
    keyed_out(c, |p| {
        let p = p.sane();
        [p.x, p.y, p.zoom, p.turn]
    })
}

fn camera_in(d: KeyedDto<PoseDto>) -> Camera {
    keyed_in(d, |[x, y, zoom, turn]| Pose { x, y, zoom, turn }.sane())
}

fn look_out(l: &Look, groups: &[Group], pictures: &mut Vec<Arc<File>>) -> LookDto {
    let mut value = |v: &Value| match v {
        Value::Number(k) => ValueDto::Number(keyed_out(k, |v| *v)),
        Value::Colour(k) => ValueDto::Colour(keyed_out(k, |v| *v)),
        Value::Source(Source::Shot) => ValueDto::Shot,
        Value::Source(Source::Rest) => ValueDto::Rest,
        Value::Source(Source::Layer(n)) => ValueDto::Layer(n.clone()),
        Value::Source(Source::Group(id)) => {
            // One that is gone gets a number that nothing has.
            ValueDto::Group(groups.iter().position(|g| g.id == *id).map_or(u32::MAX, |i| i as u32))
        }
        Value::Pictures(files) => ValueDto::Pictures(
            files
                .iter()
                .map(|f| match pictures.iter().position(|p| p.id == f.id) {
                    Some(i) => i as u32,
                    None => {
                        pictures.push(f.clone());
                        pictures.len() as u32 - 1
                    }
                })
                .collect(),
        ),
        Value::Curves(c) => ValueDto::Curves(c.to_vec()),
        Value::Gradient(g) => ValueDto::Gradient(g.clone()),
        Value::Palette(p) => ValueDto::Palette(p.clone()),
    };
    // Numbers that are none cannot be written down.
    let l = l.clone().sane();
    let place = |id: u64| l.nodes.iter().position(|n| n.id == id).map(|i| i as u32);
    LookDto {
        nodes: l
            .nodes
            .iter()
            .map(|n| {
                let spec = n.kind.spec();
                NodeDto {
                    kind: spec.id.into(),
                    pos: n.pos,
                    muted: n.muted,
                    folded: n.folded,
                    name: n.name.clone(),
                    values: spec.params.iter().zip(&n.values).map(|(p, v)| (p.key.into(), value(v))).collect(),
                }
            })
            .collect(),
        links: l.links.iter().filter_map(|k| Some((place(k.from)?, place(k.to)?, k.input as u32))).collect(),
        backdrops: l
            .backdrops
            .iter()
            .map(|b| BackdropDto { name: b.name.clone(), rect: b.rect, colour: b.colour })
            .collect(),
        name: l.name,
    }
}

fn look_in(d: LookDto, groups: &[Group], pictures: &[Arc<File>]) -> Look {
    let value = |v: ValueDto| match v {
        ValueDto::Number(k) => Value::Number(keyed_in(k, |v| v)),
        ValueDto::Colour(k) => Value::Colour(keyed_in(k, |v| v)),
        ValueDto::Shot => Value::Source(Source::Shot),
        ValueDto::Rest => Value::Source(Source::Rest),
        ValueDto::Layer(n) => Value::Source(Source::Layer(n)),
        ValueDto::Group(i) => Value::Source(Source::Group(groups.get(i as usize).map_or(0, |g| g.id))),
        ValueDto::Pictures(p) => Value::Pictures(p.iter().filter_map(|i| pictures.get(*i as usize)).cloned().collect()),
        ValueDto::Curves(mut c) => {
            c.resize(4, Vec::new());
            Value::Curves(Box::new(c.try_into().expect("there are four now")))
        }
        ValueDto::Gradient(g) => Value::Gradient(g),
        ValueDto::Palette(p) => Value::Palette(p),
    };
    let mut look = Look::empty(d.name);
    // Nodes that are not known are left out, and with them their links.
    let mut ids = Vec::new();
    for mut n in d.nodes.into_iter().take(MAX_NODES) {
        ids.push(Kind::from_id(&n.kind).map(|kind| {
            let mut node = Node::new(kind, n.pos);
            (node.muted, node.folded, node.name) = (n.muted, n.folded, std::mem::take(&mut n.name));
            for (key, v) in n.values {
                node.set(&key, value(v));
            }
            look.add(node)
        }));
    }
    let id = |i: u32| ids.get(i as usize).copied().flatten();
    for (from, to, input) in d.links.into_iter().take(MAX_NODES * 4) {
        if let (Some(from), Some(to)) = (id(from), id(to)) {
            look.connect(from, to, input as usize);
        }
    }
    for b in d.backdrops.into_iter().take(MAX_NODES) {
        look.backdrops.push(Backdrop { rect: b.rect, colour: b.colour, ..Backdrop::new(b.name) });
    }
    look.sane()
}

#[derive(Serialize, Deserialize)]
struct SoundDto {
    clip: u32,
    start: i64,
    volume: f32,
    #[serde(default)]
    muted: bool,
}

#[derive(Serialize, Deserialize)]
struct ColoringDto {
    /// Indices into the layers of the shot.
    lines: Vec<u32>,
    gaps: u32,
    threshold: f32,
}

#[derive(Serialize, Deserialize)]
struct ShotDto {
    name: String,
    #[serde(default)]
    marks: Option<(u32, u32)>,
    layers: Vec<LayerDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sounds: Vec<SoundDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera: Option<KeyedDto<PoseDto>>,
    /// By place in the list of looks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look: Option<u32>,
}

#[derive(Serialize, Deserialize)]
struct LayerDto {
    name: String,
    start: u32,
    /// (image index, exposure)
    instances: Vec<(u32, u32)>,
    #[serde(default)]
    pre: Behavior,
    #[serde(default)]
    post: Behavior,
    opacity: f32,
    #[serde(default)]
    blend: BlendMode,
    visible: bool,
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    alpha_lock: bool,
    #[serde(default)]
    light_table: bool,
    #[serde(default)]
    tag: u8,
    #[serde(default)]
    clip: bool,
    #[serde(default)]
    depth: u8,
    /// Absent for paint layers, otherwise whether the folder is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<bool>,
    /// Per instance; absent if none is marked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    drawing_marks: Vec<Mark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    coloring: Option<ColoringDto>,
    /// By place in the list of groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    timing_locked: bool,
    /// The layer whose timing it has, by its place in the shot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    follows: Option<u32>,
}

pub fn save(project: &Project, path: &Path) -> Result<(), FileError> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let result = write(project, &tmp).and_then(|_| Ok(std::fs::rename(&tmp, path)?));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn write(project: &Project, path: &Path) -> Result<(), FileError> {
    let mut images: Vec<Vec<(i32, i32, u32)>> = Vec::new();
    let mut image_index: HashMap<u64, u32> = HashMap::new();
    let mut tile_index: HashMap<u64, u32> = HashMap::new();
    let mut tiles: Vec<Arc<Tile>> = Vec::new();
    let mut add_image = |img: &Image| -> u32 {
        *image_index.entry(img.rev()).or_insert_with(|| {
            let list = img.tiles().map(|((x, y), t)| {
                let blob = *tile_index.entry(t.id()).or_insert_with(|| {
                    tiles.push(t.clone());
                    tiles.len() as u32 - 1
                });
                (x, y, blob)
            });
            images.push(list.collect());
            images.len() as u32 - 1
        })
    };
    let mut clips: Vec<&Clip> = Vec::new();
    let mut add_sounds = |sounds: &'_ [Sound]| -> Vec<SoundDto> {
        let add = |s: &Sound| {
            let known = clips.iter().position(|c| c.id == s.clip.id);
            let clip = known.unwrap_or_else(|| {
                // Borrowed from the project, which outlives this function.
                clips.push(project_clip(project, s.clip.id));
                clips.len() - 1
            });
            SoundDto { clip: clip as u32, start: s.start, volume: s.volume, muted: s.muted }
        };
        sounds.iter().map(add).collect()
    };
    let sounds = add_sounds(&project.sounds);
    let usual = Group::usual();
    let groups = project.groups.len() != usual.len()
        || project.groups.iter().zip(&usual).any(|(a, b)| !a.same_as(b))
        || project.shots.iter().flat_map(|s| &s.layers).any(|l| l.group.is_some())
        || !project.looks.is_empty();
    let newest = groups || project.shots.iter().any(|s| s.camera != Camera::default());
    let mut pictures = Vec::new();
    let looks: Vec<LookDto> = project.looks.iter().map(|l| look_out(l, &project.groups, &mut pictures)).collect();
    let shots: Vec<ShotDto> = project
        .shots
        .iter()
        .map(|s| ShotDto {
            name: s.name.clone(),
            marks: s.marks,
            sounds: add_sounds(&s.sounds),
            camera: (s.camera != Camera::default()).then(|| camera_out(&s.camera)),
            look: s.look.and_then(|id| project.looks.iter().position(|l| l.id == id)).map(|i| i as u32),
            layers: s
                .layers
                .iter()
                .map(|l| LayerDto {
                    name: l.name.clone(),
                    start: l.start,
                    instances: l.instances.iter().map(|i| (add_image(&i.image), i.len)).collect(),
                    pre: l.pre,
                    post: l.post,
                    opacity: l.opacity,
                    blend: l.blend,
                    visible: l.visible,
                    locked: l.locked,
                    alpha_lock: l.alpha_lock,
                    light_table: l.light_table,
                    tag: l.tag,
                    clip: l.clip,
                    depth: l.depth,
                    folder: l.folder.then_some(l.open),
                    drawing_marks: match l.instances.iter().any(|i| i.mark != Mark::None) {
                        true => l.instances.iter().map(|i| i.mark).collect(),
                        false => Vec::new(),
                    },
                    coloring: l.coloring.as_ref().map(|c| ColoringDto {
                        lines: (0..s.layers.len())
                            .filter(|i| c.lines.contains(&s.layers[*i].id))
                            .map(|i| i as u32)
                            .collect(),
                        gaps: c.gaps,
                        threshold: c.threshold,
                    }),
                    group: l.group.and_then(|id| project.groups.iter().position(|g| g.id == id)).map(|i| i as u32),
                    timing_locked: l.timing == Timing::Locked,
                    follows: match l.timing {
                        Timing::Follows(id) => s.find(id).map(|i| i as u32),
                        _ => None,
                    },
                })
                .collect(),
        })
        .collect();

    let mut f = BufWriter::with_capacity(1 << 20, std::fs::File::create(path)?);
    f.write_all(&[0; HEADER as usize])?;
    let mut at = HEADER;
    let mut blobs = Vec::with_capacity(tiles.len());
    for chunk in tiles.chunks(512) {
        let packed: Vec<Vec<u8>> = chunk.par_iter().map(|t| lz4_flex::block::compress(t.px().as_flattened())).collect();
        for p in packed {
            f.write_all(&p)?;
            blobs.push((at, p.len() as u32));
            at += p.len() as u64;
        }
    }
    let mut store = |name: &str, bytes: &[u8]| -> std::io::Result<(String, u64, u64)> {
        f.write_all(bytes)?;
        at += bytes.len() as u64;
        Ok((name.to_owned(), at - bytes.len() as u64, bytes.len() as u64))
    };
    let clips: Vec<_> = clips.iter().map(|c| store(&c.name, c.file())).collect::<Result<_, _>>()?;
    let pictures: Vec<_> = pictures.iter().map(|p| store(&p.name, &p.bytes)).collect::<Result<_, _>>()?;
    let colored = shots.iter().flat_map(|s| &s.layers).any(|l| l.coloring.is_some());
    let manifest = Manifest {
        version: match (newest, colored || !clips.is_empty()) {
            (true, _) => 3,
            (_, true) => 2,
            _ => 1,
        },
        name: project.name.clone(),
        width: project.width,
        height: project.height,
        fps: project.fps,
        background: project.background,
        shots,
        images,
        blobs,
        clips,
        sounds,
        groups: groups.then(|| {
            let of = |g: &Group| GroupDto { name: g.name.clone(), tag: g.tag, depth: g.depth };
            project.groups.iter().map(of).collect()
        }),
        looks,
        pictures,
    };
    let json = serde_json::to_vec(&manifest).map_err(std::io::Error::other)?;
    f.write_all(&json)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(MAGIC)?;
    f.write_all(&at.to_le_bytes())?;
    f.write_all(&(json.len() as u64).to_le_bytes())?;
    f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(())
}

/// The clip with this id.
fn project_clip(p: &Project, id: u64) -> &Clip {
    let all = p.sounds.iter().chain(p.shots.iter().flat_map(|s| &s.sounds));
    all.map(|s| &*s.clip).find(|c| c.id == id).expect("it is in the project")
}

pub fn load(path: &Path) -> Result<Project, FileError> {
    parse(&std::fs::read(path)?)
}

fn parse(data: &[u8]) -> Result<Project, FileError> {
    if data.len() < HEADER as usize || &data[..8] != MAGIC {
        return Err(FileError::NotAProject);
    }
    let int = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    let slice = |at: u64, len: u64| -> Result<&[u8], FileError> {
        let end = at.checked_add(len).filter(|e| *e <= data.len() as u64);
        end.map(|e| &data[at as usize..e as usize]).ok_or_else(|| damaged("it is cut short"))
    };
    let json = slice(int(8), int(16))?;
    #[derive(Deserialize)]
    struct Probe {
        version: u32,
    }
    let probe: Probe = serde_json::from_slice(json).map_err(damaged)?;
    if probe.version > VERSION {
        return Err(FileError::TooNew(probe.version));
    }
    let m: Manifest = serde_json::from_slice(json).map_err(damaged)?;
    if !(1..=Project::MAX_SIZE).contains(&m.width) || !(1..=Project::MAX_SIZE).contains(&m.height) {
        return Err(damaged("bad canvas size"));
    }

    let tiles = m
        .blobs
        .par_iter()
        .map(|(at, len)| {
            let raw = lz4_flex::block::decompress(slice(*at, *len as u64)?, TILE_LEN * 4).map_err(damaged)?;
            if raw.len() != TILE_LEN * 4 {
                return Err(damaged("incomplete tile"));
            }
            let (px, _): (&[Px], _) = raw.as_chunks::<4>();
            Ok(Arc::new(Tile::new(px.to_vec())))
        })
        .collect::<Result<Vec<_>, FileError>>()?;
    let mut images = Vec::with_capacity(m.images.len());
    for list in &m.images {
        let mut img = Image::new();
        for (x, y, blob) in list {
            let t = tiles.get(*blob as usize).ok_or_else(|| damaged("missing tile"))?;
            img.set_tile((*x, *y), Some(t.clone()));
        }
        images.push(Arc::new(img));
    }

    let mut project = Project::new(m.name, m.width, m.height, m.fps);
    project.background = m.background;
    let mut clips = Vec::new();
    for (name, at, len) in m.clips {
        clips.push(Arc::new(Clip::new(name, slice(at, len)?.to_vec())));
    }
    let sounds = |list: Vec<SoundDto>| -> Result<Vec<Sound>, FileError> {
        let read = |s: SoundDto| {
            let clip = clips.get(s.clip as usize).ok_or_else(|| damaged("missing sound"))?;
            let volume = if s.volume.is_finite() { s.volume.clamp(0.0, Sound::MAX_VOLUME) } else { 1.0 };
            Ok(Sound { volume, muted: s.muted, ..Sound::new(clip.clone(), s.start) })
        };
        list.into_iter().map(read).collect()
    };
    project.sounds = sounds(m.sounds)?;
    if let Some(groups) = m.groups {
        let read = |g: GroupDto| {
            let depth = if g.depth.is_finite() { g.depth.clamp(0.0, Group::MAX_DEPTH) } else { 1.0 };
            Group { depth, ..Group::new(g.name, g.tag) }
        };
        project.groups = groups.into_iter().map(read).collect();
    }
    let mut pictures = Vec::new();
    for (name, at, len) in m.pictures {
        pictures.push(Arc::new(File::new(name, slice(at, len)?.to_vec())));
    }
    project.looks = m.looks.into_iter().map(|l| Arc::new(look_in(l, &project.groups, &pictures))).collect();
    let mut shots = Vec::new();
    for s in m.shots {
        let mut shot = Shot::new(s.name);
        shot.marks = s.marks.filter(|(a, b)| a <= b && *b <= MAX_FRAME);
        shot.sounds = sounds(s.sounds)?;
        shot.camera = s.camera.map(camera_in).unwrap_or_default();
        shot.look = s.look.and_then(|i| project.looks.get(i as usize)).map(|l| l.id);
        let mut layers = Vec::new();
        let mut colored = Vec::new();
        let mut follows = Vec::new();
        for l in s.layers {
            let mut instances = Vec::new();
            let mut total = l.start.min(MAX_FRAME) as u64;
            for (i, (img, len)) in l.instances.into_iter().enumerate() {
                let img = images.get(img as usize).ok_or_else(|| damaged("missing drawing"))?;
                total += len as u64;
                if total > 2 * MAX_FRAME as u64 {
                    return Err(damaged("a layer is impossibly long"));
                }
                let mark = l.drawing_marks.get(i).copied().unwrap_or_default();
                instances.push(Instance { mark, ..Instance::new(img.clone(), len) });
            }
            if instances.is_empty() {
                instances.push(Instance::blank(1));
            }
            if let Some(c) = l.coloring {
                colored.push((layers.len(), c));
            }
            follows.extend(l.follows.map(|of| (layers.len(), of as usize)));
            layers.push(Arc::new(Layer {
                pre: l.pre,
                post: l.post,
                opacity: if l.opacity.is_finite() { l.opacity.clamp(0.0, 1.0) } else { 1.0 },
                blend: l.blend,
                visible: l.visible,
                locked: l.locked,
                alpha_lock: l.alpha_lock,
                light_table: l.light_table,
                tag: l.tag,
                clip: l.clip,
                depth: l.depth,
                folder: l.folder.is_some(),
                open: l.folder.unwrap_or(true),
                group: l.group.and_then(|i| project.groups.get(i as usize)).map(|g| g.id),
                timing: if l.timing_locked { Timing::Locked } else { Timing::Free },
                ..Layer::with_instances(l.name, l.start.min(MAX_FRAME), instances)
            }));
        }
        for (at, c) in colored {
            let lines = c.lines.iter().filter_map(|i| layers.get(*i as usize).map(|l| l.id)).collect();
            let threshold = if c.threshold.is_finite() { c.threshold.clamp(0.01, 1.0) } else { 0.35 };
            Arc::make_mut(&mut layers[at]).coloring = Some(Coloring { lines, gaps: c.gaps.min(200), threshold });
        }
        for (at, of) in follows {
            let of: Option<u64> = layers.get(of).filter(|_| of != at).map(|l: &Arc<Layer>| l.id);
            Arc::make_mut(&mut layers[at]).timing = of.map_or(Timing::Free, Timing::Follows);
        }
        shot.set_layers(layers);
        shots.push(Arc::new(shot));
    }
    if !shots.is_empty() {
        project.shots = shots;
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::IRect;

    fn project() -> Project {
        let mut p = Project::new("Test ✏", 300, 200, 12.0);
        p.background = Some([1, 2, 3]);
        let r = IRect::new(-20, 0, 280, 190);
        let px: Vec<Px> = (0..r.area()).map(|i| [(i * 7 % 200) as u8, 9, 40, 200]).collect();
        let img = Arc::new(Image::from_pixels(r, &px));
        let shot = p.shot_mut(0);
        shot.marks = Some((1, 4));
        let l = shot.layer_mut(0);
        l.instances = vec![Instance::new(img.clone(), 2), Instance::blank(1), Instance::new(img, 3)];
        l.start = 2;
        l.blend = BlendMode::Multiply;
        l.post = Behavior::PingPong;
        l.opacity = 0.5;
        l.tag = 3;
        l.clip = true;
        shot.group(0, "Group");
        shot.layer_mut(1).open = false;
        p.shots.push(Arc::new(Shot::new("Two")));
        p
    }

    #[test]
    fn sound_marks_and_colouring_are_kept() {
        let (mut p, path) = (project(), temp("v2"));
        save(&p, &path).unwrap();
        let version = |path: &Path| {
            let data = std::fs::read(path).unwrap();
            let at = u64::from_le_bytes(data[8..16].try_into().unwrap()) as usize;
            serde_json::from_slice::<serde_json::Value>(&data[at..]).unwrap()["version"].as_u64()
        };
        assert_eq!(version(&path), Some(1), "older versions of the program can still open it");
        let clip = Arc::new(Clip::new("voice.wav", vec![1, 2, 3, 4, 5]));
        p.sounds = vec![Sound { volume: 0.5, ..Sound::new(clip.clone(), -7) }];
        let shot = p.shot_mut(0);
        shot.sounds = vec![Sound { muted: true, ..Sound::new(clip, 12) }];
        shot.layer_mut(0).instances[2].mark = Mark::Breakdown;
        shot.insert_coloring(0, "Colour");
        save(&p, &path).unwrap();
        assert_eq!(version(&path), Some(2));
        let q = load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let (a, b) = (&q.sounds[0], &q.shots[0].sounds[0]);
        assert_eq!((a.start, a.volume, a.muted, a.clip.file()), (-7, 0.5, false, &[1u8, 2, 3, 4, 5][..]));
        assert_eq!((b.start, b.muted, b.clip.name.as_str()), (12, true, "voice.wav"));
        assert!(Arc::ptr_eq(&a.clip, &b.clip), "stored once");
        let l = &q.shots[0].layers;
        assert_eq!(
            l[1].instances.iter().map(|i| i.mark).collect::<Vec<_>>(),
            [Mark::None, Mark::None, Mark::Breakdown]
        );
        assert_eq!(l[0].coloring, Some(Coloring::new(vec![l[1].id])));
    }

    #[test]
    fn who_decides_about_timing_is_kept() {
        let mut p = project();
        let shot = p.shot_mut(0);
        shot.duplicate_structure(0, Timing::Locked, true);
        let lines = Timing::Follows(shot.layers[0].id);
        shot.duplicate_structure(0, lines, false);
        assert_eq!(version(&p, "timing"), 1, "older versions show the same picture");
        let path = temp("timing");
        save(&p, &path).unwrap();
        let q = load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let l = &q.shots[0].layers;
        let timing: Vec<Timing> = l.iter().map(|l| l.timing).collect();
        assert_eq!(timing, [Timing::Follows(l[1].id), Timing::Free, Timing::Locked, Timing::Free]);
        assert!(l[0].same_timing(&l[1]) && q.has_followers());
    }

    /// The version a project is written in.
    fn version(p: &Project, name: &str) -> u64 {
        let data = bytes(p, name);
        let at = u64::from_le_bytes(data[8..16].try_into().unwrap()) as usize;
        serde_json::from_slice::<serde_json::Value>(&data[at..]).unwrap()["version"].as_u64().unwrap()
    }
    fn bytes(p: &Project, name: &str) -> Vec<u8> {
        let path = temp(name);
        save(p, &path).unwrap();
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        data
    }

    /// Uses everything version 3 has.
    fn with_looks() -> Project {
        let mut p = project();
        p.groups[1].depth = 0.5;
        p.groups.push(Group::new("Fog", 3));
        let fog = p.groups[4].id;
        let mut look = Look::for_shot("Night", &p.shots[0]);
        let file = Arc::new(File::new("paper.png", vec![9; 50]));
        for k in crate::comp::SPECS.iter().filter(|s| s.kind != Kind::Output) {
            let mut n = Node::new(k.kind, [3.0, -4.5]);
            n.muted = k.kind == Kind::Blur;
            let id = n.id;
            n.set("files", Value::Pictures(vec![file.clone(), file.clone()]));
            n.set("source", Value::Source(Source::Group(fog)));
            n.set("palette", Value::Palette(vec![([1, 2, 3], [4, 5, 6])]));
            let mut size = Keyed::new(5.0);
            size.add_key(-3, 7.0);
            size.add_key(9, 8.5);
            size.set_ease(-3, Ease::Hold);
            n.set("size", Value::Number(size));
            let first = look.nodes[0].id;
            look.add(n);
            look.connect(first, id, 0);
        }
        look.nodes[2].name = "Mine".into();
        look.backdrops.push(Backdrop::new("Fog"));
        let copy = look.duplicate("Copy");
        let shot = p.shot_mut(0);
        shot.look = Some(copy.id);
        shot.layer_mut(0).group = Some(fog);
        shot.camera.add_key(0, Pose::default());
        shot.camera.add_key(12, Pose { x: 5.0, y: -6.0, zoom: 0.5, turn: 15.0 });
        shot.camera.set_ease(12, Ease::Linear);
        p.looks = vec![Arc::new(look), Arc::new(copy)];
        p
    }

    #[test]
    fn cameras_groups_and_looks_are_kept() {
        let mut p = project();
        assert_eq!(version(&p, "v3a"), 1);
        p.shot_mut(1).camera.set(0, Pose { x: 1.0, ..Pose::default() });
        assert_eq!(version(&p, "v3a"), 3);
        let mut p = project();
        p.groups.swap(0, 1);
        assert_eq!(version(&p, "v3a"), 3);

        let p = with_looks();
        assert_eq!(version(&p, "v3b"), 3);
        let q = parse(&bytes(&p, "v3c")).unwrap();
        assert!(p.groups.iter().zip(&q.groups).all(|(a, b)| a.same_as(b)) && q.groups.len() == 5);
        let (a, b) = (&p.shots[0], &q.shots[0]);
        assert_eq!(a.camera, b.camera);
        assert_eq!(b.layers[0].group, Some(q.groups[4].id));
        assert_eq!(b.look, Some(q.looks[1].id));
        assert_eq!(q.shots[1].look, None);
        for (a, b) in p.looks.iter().zip(&q.looks) {
            assert_eq!((&a.name, a.nodes.len(), a.links.len()), (&b.name, b.nodes.len(), b.links.len()));
            assert_eq!((b.backdrops[0].name.as_str(), b.backdrops[0].rect), ("Fog", a.backdrops[0].rect));
            for (m, n) in a.nodes.iter().zip(&b.nodes) {
                assert_eq!((m.kind, m.pos, m.muted, &m.name), (n.kind, n.pos, n.muted, &n.name));
                for (v, w) in m.values.iter().zip(&n.values) {
                    match (v, w) {
                        (Value::Source(Source::Group(v)), Value::Source(Source::Group(w))) => {
                            assert_eq!((*v, *w), (p.groups[4].id, q.groups[4].id));
                        }
                        (Value::Pictures(v), Value::Pictures(w)) => {
                            assert_eq!(v.len(), w.len());
                            assert!(w.iter().all(|f| f.bytes == [9; 50] && f.name == "paper.png"));
                            assert!(w.is_empty() || Arc::ptr_eq(&w[0], &w[1]), "stored once");
                        }
                        _ => assert_eq!(v, w),
                    }
                }
            }
        }
    }

    #[test]
    fn damaged_looks_are_loaded_as_well_as_possible() {
        let good = bytes(&with_looks(), "v3d");
        let at = u64::from_le_bytes(good[8..16].try_into().unwrap()) as usize;
        // Numbers, names and brackets of the description changed at random.
        for i in 0..6000usize {
            let mut bad = good.clone();
            let place = at + i.wrapping_mul(7919) % (good.len() - at);
            bad[place] = b"0123456789-.e\",[]{}nul"[i % 22];
            if let Ok(p) = parse(&bad) {
                let small = p.width as u64 * p.height as u64 <= 1 << 18;
                if i % 40 == 0 && small && p.shots.first().is_some_and(|s| !s.is_empty()) {
                    let scene = crate::comp::Scene { scale: 0.1, ..crate::comp::Scene::new(&p, &p.shots[0], 1) };
                    let _ = crate::comp::picture(&scene);
                }
            }
        }
        // Circles, sockets and nodes that do not exist.
        let text = String::from_utf8(good[at..].to_vec()).unwrap();
        for (from, to) in [
            ("\"links\":[", "\"links\":[[2,2,0],[5,2,0],[2,5,0],[1,2,900],[4000000000,1,0],"),
            ("\"kind\":\"mix\"", "\"kind\":\"unheard_of\""),
            ("\"group\":4", "\"group\":77"),
            ("\"look\":1", "\"look\":9"),
            ("\"pictures\":[0,0]", "\"pictures\":[0,8]"),
        ] {
            assert!(text.contains(from), "{from}");
            let json = text.replace(from, to);
            let mut bad = good[..at].to_vec();
            bad[16..24].copy_from_slice(&(json.len() as u64).to_le_bytes());
            bad.extend(json.as_bytes());
            let p = parse(&bad).unwrap_or_else(|e| panic!("{to}: {e}"));
            let scene = crate::comp::Scene { scale: 0.1, ..crate::comp::Scene::new(&p, &p.shots[0], 1) };
            assert!(crate::comp::picture(&scene).is_some());
        }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("anima-test-{}-{name}.anima", std::process::id()))
    }

    #[test]
    fn round_trip() {
        let (p, path) = (project(), temp("rt"));
        save(&p, &path).unwrap();
        let q = load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!((q.name.as_str(), q.width, q.height, q.fps, q.background), ("Test ✏", 300, 200, 12.0, p.background));
        assert_eq!((q.shots.len(), q.shots[0].marks, q.shots[1].name.as_str()), (2, Some((1, 4)), "Two"));
        let (a, b) = (&p.shots[0].layers[0], &q.shots[0].layers[0]);
        assert_eq!((b.start, b.blend, b.post, b.opacity, b.tag), (2, a.blend, a.post, 0.5, 3));
        let g = &q.shots[0].layers[1];
        assert_eq!((b.clip, b.depth, b.folder), (true, 1, false));
        assert_eq!((g.folder, g.open, g.depth, g.name.as_str()), (true, false, 0, "Group"));
        let r = IRect::new(-50, -50, 400, 300);
        for (x, y) in a.instances.iter().zip(&b.instances) {
            assert_eq!(x.len, y.len);
            assert!(x.image.read_rect(r) == y.image.read_rect(r));
        }
        assert!(Arc::ptr_eq(&b.instances[0].image, &b.instances[2].image), "sharing survives");
    }

    #[test]
    fn damaged_files_are_rejected_not_crashed_on() {
        let path = temp("bad");
        save(&project(), &path).unwrap();
        let good = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(parse(b"hello"), Err(FileError::NotAProject)));
        for cut in [0, 7, 23, 24, good.len() / 2, good.len() - 1] {
            assert!(parse(&good[..cut]).is_err());
        }
        // Flip bytes all over the file; any outcome but a panic is fine.
        for i in (0..good.len()).step_by((good.len() / 400).max(1)) {
            let mut bad = good.clone();
            bad[i] ^= 0x5A;
            let _ = parse(&bad);
        }
    }
}
