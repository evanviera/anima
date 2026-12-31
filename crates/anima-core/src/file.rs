//! The `.anima` project file.
//!
//! ```text
//! magic(8) | start offset u64 | start length u64 | tiles, sounds, pictures... | manifest | start
//! ```
//!
//! The start is a line of JSON with the version and where the manifest is, which
//! is JSON as well, but packed. Before version 11 the start was the manifest.
//!
//! Every tile is stored once: duplicated drawings cost nothing on disk, and
//! neither do parts of a drawing that look the same as in another one. Tiles are
//! packed to be small when a project is saved, which is only work for those
//! that have changed. Saving goes to a temporary file that is renamed into
//! place: a crash never damages the previous version.
//!
//! [`load`] reads all of a file. [`open`] only looks at what is in it and gets
//! the drawings when they are seen, for scenes that a film is linked to.

use crate::blend::BlendMode;
use crate::camera::{Camera, Pose, View};
use crate::comp::{Backdrop, Dial, File, Kind, Look, Looks, Node, Source, Value, OLD_OUTLINE};
use crate::doc::{new_id, Behavior, Coloring, Group, Instance, Layer, Mark, Project, Shot, MAX_FRAME};
use crate::export::has_ffmpeg;
use crate::film::Channel as Mixed;
use crate::film::{
    self, key_of, Answer, Apart, Cut, Letter, Linked, Marker, Movie, Note, Part, Piece, Strip, Title, Track, Which,
};
use crate::guide::{self, Guide};
use crate::image::{Image, Shelf, Tile};
use crate::keyed::{Between, Ease, Key, Keyed};
use crate::motion::{self, Beyond, Channel, Curve, Grip, Motion};
use crate::sound::effects::{self, Effect};
use crate::sound::{Clip, Sound};
use crate::timing::Timing;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hasher};
use std::io::{BufWriter, Read as _, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

pub const EXTENSION: &str = "anima";
const MAGIC: &[u8; 8] = b"ANIMA\x01\r\n";
const HEADER: u64 = 24;
/// 1: the first one. 2: sound, and layers that colour in lines. 3: cameras,
/// groups and looks. 4: the edited film. 5: layers that move. 6: motion that goes
/// on beyond its keys, kinds of handles and more ways to ease. 7: cameras that go
/// by curves. 8: guides for drawing. 9: more nodes for looks, groups of nodes, and
/// a look for the whole film. 10: outlines that follow a shape. 11: everything is
/// packed better, and sounds stay where they are. 12: films that are linked to
/// other projects. 13: scenes that were broken up, and what is sent to them.
/// 14: shots that were drawn for a scene. 15: a mixer with groups and effects.
const VERSION: u32 = 15;
/// What it is as long as nobody has touched the mixer.
const UNMIXED: u32 = 14;
/// What it is as long as there are no shots that were drawn for a scene.
const APART: u32 = 13;
/// What it is as long as its scenes are whole.
const WHOLE: u32 = 12;
/// What a project is that is not linked to others. The last version of the
/// program can still open those.
const UNLINKED: u32 = 11;
/// The first one with a manifest that is packed, and marks in front of tiles
/// that say how they are.
const SMALL: u32 = 11;
/// The manifest of a film with a million drawings is not as large as that.
const MAX_MANIFEST: u64 = 1 << 32;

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

/// Older versions of the program read as much of a newer file, and can say so.
#[derive(Serialize, Deserialize)]
struct Start {
    version: u32,
    /// (offset, length) of the manifest. Older files have it right here.
    #[serde(default)]
    manifest: (u64, u64),
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    #[serde(default)]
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
    /// Where those are that are not part of the file, by their place in the list.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    clip_paths: BTreeMap<u32, String>,
    /// The folder the project was saved in, to find what has moved with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sounds: Vec<SoundDto>,
    /// Absent if they are the usual ones and nothing makes use of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    groups: Option<Vec<GroupDto>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    looks: Vec<LookDto>,
    /// By place in that list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    film_look: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    node_groups: Vec<LookDto>,
    /// Picture files of the looks: (name, offset, length)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pictures: Vec<(String, u64, u64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    movies: Vec<MovieDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    scenes: Vec<SceneDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    media: Vec<SourceDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cuts: Vec<CutDto>,
    #[serde(default, skip_serializing_if = "is_default")]
    cut: u32,
    /// With the scene that they are about, unless that is this project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<(Option<u32>, Note)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    answers: Vec<Answer>,
    /// Only if there are scenes.
    #[serde(default, skip_serializing_if = "is_default")]
    film_key: u64,
    /// Only in the file of a letter. The shots are those that come with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    letter: Option<Letter>,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Movies are not part of the file, only where they are.
#[derive(Serialize, Deserialize)]
struct MovieDto {
    name: String,
    path: String,
    size: (u32, u32),
    fps: f64,
    seconds: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    alpha: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    unsaid: bool,
    /// It has sound, which is read from the movie as well.
    #[serde(default, skip_serializing_if = "is_default")]
    heard: bool,
    /// Its sound among the clips, from when that was a part of the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sound: Option<u32>,
}

/// Another project that the film shows: where it is, and what was known of it,
/// so that the film keeps its timing when it cannot be found.
#[derive(Serialize, Deserialize)]
struct SceneDto {
    name: String,
    path: String,
    size: (u32, u32),
    fps: f32,
    /// First frame that is played, the one after the last, and all there are.
    from: u32,
    to: u32,
    len: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pieces: Vec<Piece>,
}

/// By place in the lists of shots, clips, pictures, movies and scenes.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SourceDto {
    Shot(u32),
    Sound(u32),
    Picture(u32),
    Movie(u32),
    Scene(u32),
    Part(u32, Which),
    Title(Title),
}

#[derive(Serialize, Deserialize)]
struct CutDto {
    name: String,
    video: Vec<TrackDto>,
    audio: Vec<TrackDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    markers: Vec<(u32, String, u8)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    marks: Option<(u32, u32)>,
    /// Scenes that were broken up, and what was known of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    apart: Vec<(u32, Vec<Which>)>,
    /// What scenes are shown with.
    #[serde(default, skip_serializing_if = "is_default")]
    looks: Looks,
    /// The groups of the mixer, and its master.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<(String, ChannelDto)>,
    #[serde(default, skip_serializing_if = "is_default")]
    master: ChannelDto,
}

/// What the mixer does with a track or a group. Only what is not as usual.
#[derive(Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
struct ChannelDto {
    /// Tracks have theirs somewhere else.
    #[serde(skip_serializing_if = "Option::is_none")]
    volume: Option<f32>,
    #[serde(skip_serializing_if = "is_default")]
    pan: f32,
    #[serde(skip_serializing_if = "is_default")]
    mute: bool,
    #[serde(skip_serializing_if = "is_default")]
    solo: bool,
    /// The place of a group.
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sends: Vec<(u32, f32)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    effects: Vec<EffectDto>,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct EffectDto {
    kind: String,
    #[serde(default, skip_serializing_if = "is_default")]
    off: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    values: BTreeMap<String, f32>,
    /// Counts the picture tracks, then the sound tracks, then the groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    listens: Option<u32>,
}

#[derive(Serialize, Deserialize)]
struct TrackDto {
    name: String,
    on: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    locked: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    solo: bool,
    volume: f32,
    #[serde(default, skip_serializing_if = "is_default")]
    sound: ChannelDto,
    strips: Vec<StripDto>,
}

#[derive(Serialize, Deserialize)]
struct StripDto {
    #[serde(default, skip_serializing_if = "is_default")]
    name: String,
    source: SourceDto,
    start: u32,
    len: u32,
    from: f64,
    speed: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    whole: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    off: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    link: Option<u32>,
    #[serde(default, skip_serializing_if = "is_default")]
    tag: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    view: Option<KeyedDto<PoseDto>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opacity: Option<KeyedDto<f32>>,
    #[serde(default, skip_serializing_if = "is_default")]
    blend: BlendMode,
    #[serde(default, skip_serializing_if = "is_default")]
    bare: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    looks: Looks,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    volume: Option<KeyedDto<f32>>,
    #[serde(default, skip_serializing_if = "is_default")]
    silent: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    fade: [u32; 2],
    #[serde(default, skip_serializing_if = "is_default")]
    dissolve: u32,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    dials: Vec<DialDto>,
}

/// A value inside of a node group that is on show outside.
#[derive(Serialize, Deserialize)]
struct DialDto {
    key: String,
    name: String,
    /// By place in the list of nodes.
    node: u32,
    of: String,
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
    /// By place in the list of node groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<u32>,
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

/// Only what is not as usual, by the name of the channel.
#[derive(Serialize, Deserialize)]
struct MotionDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pivot: Option<(f32, f32)>,
    #[serde(default)]
    curves: BTreeMap<String, CurveDto>,
}

#[derive(Default, Serialize, Deserialize)]
struct CurveDto {
    value: f32,
    /// Frame, value, easing and the handles before and after it, if they were
    /// set by hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    keys: Vec<(i32, f32, Ease, Handle, Handle)>,
    #[serde(default, skip_serializing_if = "is_usual")]
    before: Beyond,
    #[serde(default, skip_serializing_if = "is_usual")]
    after: Beyond,
    /// Frames of keys whose handles are held in another way than usual.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    grips: Vec<(i32, Grip)>,
}

fn is_usual<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

type Handle = Option<(f32, f32)>;

fn motion_out(m: &Motion) -> Option<MotionDto> {
    if *m == Motion::default() {
        return None;
    }
    let used = |c: &Channel| *m.curve(*c) != Curve::new(c.still());
    let curve = |c: Channel| (c.id().to_owned(), curve_out(m.curve(c)));
    Some(MotionDto { pivot: m.pivot, curves: Channel::ALL.into_iter().filter(used).map(curve).collect() })
}

fn curve_out(c: &Curve) -> CurveDto {
    CurveDto {
        value: c.value,
        keys: c.keys().iter().map(|k| (k.frame, k.value, k.ease, k.left, k.right)).collect(),
        before: c.before,
        after: c.after,
        grips: c.keys().iter().filter(|k| !is_usual(&k.grip)).map(|k| (k.frame, k.grip)).collect(),
    }
}

/// Whether numbers are such that one can go on with them.
fn is_point(p: (f32, f32)) -> bool {
    p.0.is_finite() && p.1.is_finite() && p.0.abs() < 1e7 && p.1.abs() < 1e7
}

fn motion_in(d: MotionDto) -> Motion {
    let mut out = Motion::around(d.pivot.filter(|p| is_point(*p)));
    for (name, curve) in d.curves {
        let Some(c) = Channel::from_id(&name) else { continue };
        *out.curve_mut(c) = curve_in(curve, |v| c.sane(v));
    }
    out
}

fn curve_in(d: CurveDto, sane: impl Fn(f32) -> f32) -> Curve {
    let limit = 2 * MAX_FRAME as i32;
    let grips: HashMap<i32, Grip> = d.grips.into_iter().take(MAX_KEYS).collect();
    let ok = d.keys.into_iter().filter(|k| (-limit..=limit).contains(&k.0)).take(MAX_KEYS);
    let keys = ok.map(|(frame, v, ease, left, right)| motion::Key {
        frame,
        value: sane(v),
        ease,
        left: left.filter(|h| is_point(*h) && h.0 <= 0.0),
        right: right.filter(|h| is_point(*h) && h.0 >= 0.0),
        grip: grips.get(&frame).copied().unwrap_or_default(),
    });
    let mut out = Curve::with_keys(sane(d.value), keys);
    (out.before, out.after) = (d.before, d.after);
    out
}

fn view_out(v: &View) -> KeyedDto<PoseDto> {
    keyed_out(v, |p| {
        let p = p.sane();
        [p.x, p.y, p.zoom, p.turn]
    })
}

fn view_in(d: KeyedDto<PoseDto>) -> View {
    keyed_in(d, |[x, y, zoom, turn]| Pose { x, y, zoom, turn }.sane())
}

/// What the curves of a camera are called in a file.
const CAMERA: [(&str, Channel); 4] =
    [("x", Channel::X), ("y", Channel::Y), ("zoom", Channel::ScaleX), ("turn", Channel::Turn)];

fn camera_out(c: &Camera) -> BTreeMap<String, CurveDto> {
    let m = c.curves();
    CAMERA.into_iter().map(|(name, c)| (name.to_owned(), curve_out(m.curve(c)))).collect()
}

fn camera_in(d: BTreeMap<String, CurveDto>) -> Camera {
    let mut m = Motion::default();
    for (name, curve) in d {
        let Some((_, c)) = CAMERA.into_iter().find(|c| c.0 == name) else { continue };
        *m.curve_mut(c) = curve_in(curve, |v| Pose::default().with(c, v).sane().get(c));
    }
    Camera::from_curves(&m)
}

/// The files that a project makes use of, in the order they are written.
#[derive(Default)]
struct Files<'a> {
    clips: Vec<&'a Clip>,
    pictures: Vec<Arc<File>>,
    movies: Vec<&'a Movie>,
    scenes: Vec<&'a Linked>,
}

/// The place of an item with this id. If it is new, it is added.
fn place<T>(list: &mut Vec<T>, same: impl Fn(&T) -> bool, new: impl FnOnce() -> T) -> u32 {
    list.iter().position(same).unwrap_or_else(|| {
        list.push(new());
        list.len() - 1
    }) as u32
}

impl<'a> Files<'a> {
    fn scene(&mut self, l: &'a Linked) -> u32 {
        place(&mut self.scenes, |o| o.id == l.id, || l)
    }

    fn clip(&mut self, c: &'a Clip) -> u32 {
        place(&mut self.clips, |o| o.id == c.id, || c)
    }

    fn sounds(&mut self, sounds: &'a [Sound]) -> Vec<SoundDto> {
        let one =
            |s: &'a Sound| SoundDto { clip: self.clip(&s.clip), start: s.start, volume: s.volume, muted: s.muted };
        sounds.iter().map(one).collect()
    }

    /// None if the shot is gone.
    fn source(&mut self, p: &Project, s: &'a film::Source) -> Option<SourceDto> {
        Some(match s {
            film::Source::Shot(id) => SourceDto::Shot(p.shots.iter().position(|s| s.id == *id)? as u32),
            film::Source::Sound(c) => SourceDto::Sound(self.clip(c)),
            film::Source::Picture(f) => SourceDto::Picture(place(&mut self.pictures, |o| o.id == f.id, || f.clone())),
            film::Source::Movie(m) => SourceDto::Movie(place(&mut self.movies, |o| o.id == m.id, || m)),
            film::Source::Linked(l) => SourceDto::Scene(self.scene(l)),
            film::Source::Part(o) => SourceDto::Part(self.scene(&o.scene), o.which.clone()),
            film::Source::Title(t) => SourceDto::Title(Title::clone(t).sane()),
        })
    }

    fn cut(&mut self, p: &Project, c: &'a Cut) -> CutDto {
        let mut links = Vec::new();
        let mut track = |t: &'a Track| TrackDto {
            name: t.name.clone(),
            on: t.on,
            locked: t.locked,
            solo: t.solo,
            volume: t.sound.volume,
            sound: ChannelDto { volume: None, ..channel_out(c, &t.sound) },
            strips: t.strips.iter().filter_map(|s| self.strip(p, s, &mut links)).collect(),
        };
        CutDto {
            name: c.name.clone(),
            video: c.video.iter().map(&mut track).collect(),
            audio: c.audio.iter().map(&mut track).collect(),
            markers: c.markers.iter().map(|m| (m.frame, m.name.clone(), m.tag)).collect(),
            marks: c.marks,
            apart: c.apart.iter().map(|a| (self.scene(&a.scene), a.known.clone())).collect(),
            looks: c.looks,
            groups: c.groups.iter().map(|g| (g.name.clone(), channel_out(c, &g.channel))).collect(),
            master: channel_out(c, &c.master),
        }
    }

    fn strip(&mut self, p: &Project, s: &'a Strip, links: &mut Vec<u64>) -> Option<StripDto> {
        let number = |k: &Keyed<f32>| (*k != Keyed::new(1.0)).then(|| keyed_out(k, |v| *v));
        Some(StripDto {
            name: s.name.clone(),
            source: self.source(p, &s.source)?,
            start: s.start,
            len: s.len,
            from: s.from,
            speed: s.speed,
            whole: s.whole,
            off: !s.on,
            link: s.link.map(|l| place(links, |o| *o == l, || l)),
            tag: s.tag,
            view: (s.view != View::default()).then(|| view_out(&s.view)),
            opacity: number(&s.opacity),
            blend: s.blend,
            bare: !s.paper,
            looks: s.looks,
            volume: number(&s.volume),
            silent: s.silent,
            fade: s.fade,
            dissolve: s.dissolve,
        })
    }
}

fn channel_out(c: &Cut, from: &Mixed) -> ChannelDto {
    let group = |id: u64| c.groups.iter().position(|g| g.id == id).map(|i| i as u32);
    let ids: Vec<u64> = c.tracks().map(|(_, t)| t.id).chain(c.groups.iter().map(|g| g.id)).collect();
    let effect = |e: &Effect| EffectDto {
        kind: e.kind.key().into(),
        off: !e.on,
        values: e.kind.knobs().iter().map(|k| (k.key.into(), e.value(k.key))).collect(),
        listens: e.listens.and_then(|id| ids.iter().position(|o| *o == id)).map(|i| i as u32),
    };
    ChannelDto {
        volume: (from.volume != 1.0).then_some(from.volume),
        pan: from.pan,
        mute: from.mute,
        solo: from.solo,
        to: from.to.and_then(group),
        sends: from.sends.iter().filter_map(|s| Some((group(s.to)?, s.amount))).collect(),
        effects: from.effects.iter().map(effect).collect(),
    }
}

/// `groups` and `ids` are what the numbers in it stand for.
fn channel_in(d: ChannelDto, volume: f32, groups: &[u64], ids: &[u64]) -> Mixed {
    let group = |i: u32| groups.get(i as usize).copied();
    let effect = |d: EffectDto| {
        let mut e = Effect::new(effects::Kind::from_key(&d.kind)?);
        d.values.iter().for_each(|(k, v)| e.set(k, *v));
        e.on = !d.off;
        let listens = d.listens.filter(|_| e.kind == effects::Kind::Compressor);
        e.listens = listens.and_then(|i| ids.get(i as usize).copied());
        Some(e)
    };
    let mut out = Mixed {
        volume: or(d.volume.unwrap_or(volume), 1.0).clamp(0.0, Track::MAX_VOLUME),
        pan: or(d.pan, 0.0).clamp(-1.0, 1.0),
        mute: d.mute,
        solo: d.solo,
        to: d.to.and_then(group),
        effects: d.effects.into_iter().take(MAX_EFFECTS).filter_map(effect).collect(),
        ..Mixed::default()
    };
    let sends = d.sends.into_iter().filter_map(|(i, v)| Some((group(i)?, or(v, 1.0).clamp(0.0, Track::MAX_VOLUME))));
    sends.for_each(|(to, v)| out.send(to, Some(v)));
    out
}

/// The same files, when they are read again.
struct Read {
    shots: Vec<u64>,
    clips: Vec<Arc<Clip>>,
    pictures: Vec<Arc<File>>,
    movies: Vec<Arc<Movie>>,
    scenes: Vec<Arc<Linked>>,
}

impl Read {
    fn source(&self, s: SourceDto) -> Option<film::Source> {
        Some(match s {
            SourceDto::Shot(i) => film::Source::Shot(*self.shots.get(i as usize)?),
            SourceDto::Sound(i) => film::Source::Sound(self.clips.get(i as usize)?.clone()),
            SourceDto::Picture(i) => film::Source::Picture(self.pictures.get(i as usize)?.clone()),
            SourceDto::Movie(i) => film::Source::Movie(self.movies.get(i as usize)?.clone()),
            SourceDto::Scene(i) => film::Source::Linked(self.scenes.get(i as usize)?.clone()),
            SourceDto::Part(i, which) => {
                film::Source::Part(Arc::new(Part::new(self.scenes.get(i as usize)?.clone(), which)))
            }
            SourceDto::Title(t) => film::Source::Title(Arc::new(t.sane())),
        })
    }

    fn cut(&self, d: CutDto) -> Cut {
        let mut links: HashMap<u32, u64> = HashMap::new();
        // Channels stand for others by their number.
        let mut channels = Vec::new();
        let mut track = |t: TrackDto| {
            let mut out = Track::new(t.name);
            (out.on, out.locked, out.solo) = (t.on, t.locked, t.solo);
            channels.push((out.id, t.volume, t.sound));
            // In a damaged file they might overlap.
            let mut end = 0;
            for s in t.strips.into_iter().take(MAX_STRIPS) {
                if let Some(s) = self.strip(s, &mut links).filter(|s| s.start >= end && s.end() <= MAX_FRAME) {
                    end = s.end();
                    out.strips.push(Arc::new(s));
                }
            }
            out
        };
        let mut out = Cut::new(d.name);
        let (video, audio): (Vec<_>, Vec<_>) = (
            d.video.into_iter().take(MAX_TRACKS).map(&mut track).collect(),
            d.audio.into_iter().take(MAX_TRACKS).map(&mut track).collect(),
        );
        if !video.is_empty() {
            out.video = video;
        }
        out.audio = audio;
        let (groups, sounds): (Vec<_>, Vec<_>) = d.groups.into_iter().take(film::mixer::MAX_GROUPS).unzip();
        out.groups =
            groups.into_iter().map(|name| film::Group { id: new_id(), name, channel: Mixed::default() }).collect();
        let groups: Vec<u64> = out.groups.iter().map(|g| g.id).collect();
        let ids: Vec<u64> = channels.iter().map(|c| c.0).chain(groups.iter().copied()).collect();
        for (id, volume, sound) in channels {
            let sound = channel_in(sound, volume, &groups, &ids);
            out.channel_mut(id).into_iter().for_each(|c| *c = sound.clone());
        }
        for (id, sound) in groups.iter().zip(sounds) {
            let sound = Mixed { to: None, ..channel_in(sound, 1.0, &groups, &ids) };
            out.channel_mut(*id).into_iter().for_each(|c| *c = sound.clone());
        }
        out.master = Mixed { to: None, sends: Vec::new(), ..channel_in(d.master, 1.0, &groups, &ids) };
        let mut room = MAX_ALL_EFFECTS;
        for id in ids.iter().copied().chain([film::MASTER]) {
            if let Some(c) = out.channel_mut(id) {
                c.effects.truncate(room);
                room -= c.effects.len();
            }
        }
        // Sound that goes round in circles would never end.
        for id in ids {
            let sends = out.channel(id).map(|c| c.sends.clone()).unwrap_or_default();
            let wrong: Vec<u64> = sends.iter().map(|s| s.to).filter(|to| !out.can_send(id, *to)).collect();
            out.channel_mut(id).into_iter().for_each(|c| c.sends.retain(|s| !wrong.contains(&s.to)));
        }
        let apart = |(i, known): (u32, Vec<Which>)| Some(Apart { scene: self.scenes.get(i as usize)?.clone(), known });
        out.apart = d.apart.into_iter().filter_map(apart).collect();
        out.looks = d.looks;
        out.marks = d.marks.filter(|(a, b)| a <= b && *b <= MAX_FRAME);
        for (frame, name, tag) in d.markers.into_iter().take(MAX_STRIPS).filter(|m| m.0 <= MAX_FRAME) {
            if out.markers.last().is_none_or(|m| m.frame < frame) {
                out.markers.push(Marker { frame, name, tag });
            }
        }
        out
    }

    fn strip(&self, s: StripDto, links: &mut HashMap<u32, u64>) -> Option<Strip> {
        let number = |k: Option<KeyedDto<f32>>, most: f32| match k {
            Some(k) => keyed_in(k, |v| or(v, 1.0).clamp(0.0, most)),
            None => Keyed::new(1.0),
        };
        let limit = MAX_FRAME as f64;
        let sane = |v: f64, d: f64| if v.is_finite() { v.clamp(-limit, limit) } else { d };
        let len = s.len.clamp(1, MAX_FRAME);
        Some(Strip {
            name: s.name,
            from: sane(s.from, 0.0),
            speed: sane(s.speed, 1.0).clamp(-Strip::MAX_SPEED, Strip::MAX_SPEED),
            whole: s.whole,
            on: !s.off,
            link: s.link.map(|l| *links.entry(l).or_insert_with(crate::doc::new_id)),
            tag: s.tag,
            view: s.view.map(view_in).unwrap_or_default(),
            opacity: number(s.opacity, 1.0),
            blend: s.blend,
            paper: !s.bare,
            looks: s.looks,
            volume: number(s.volume, Track::MAX_VOLUME),
            silent: s.silent,
            fade: s.fade.map(|f| f.min(len)),
            dissolve: s.dissolve.min(MAX_FRAME),
            ..Strip::new(self.source(s.source)?, s.start.min(MAX_FRAME), len)
        })
    }
}

fn or(v: f32, d: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        d
    }
}

const MAX_TRACKS: usize = 1000;
const MAX_EFFECTS: usize = 64;
/// Of all channels together.
const MAX_ALL_EFFECTS: usize = 500;
const MAX_STRIPS: usize = 1 << 18;

fn look_out(l: &Look, p: &Project, pictures: &mut Vec<Arc<File>>) -> LookDto {
    // One that is gone gets a number that nothing has.
    let at = |i: Option<usize>| i.map_or(u32::MAX, |i| i as u32);
    let mut value = |v: &Value| match v {
        Value::Number(k) => ValueDto::Number(keyed_out(k, |v| *v)),
        Value::Colour(k) => ValueDto::Colour(keyed_out(k, |v| *v)),
        Value::Source(Source::Shot) => ValueDto::Shot,
        Value::Source(Source::Rest) => ValueDto::Rest,
        Value::Source(Source::Layer(n)) => ValueDto::Layer(n.clone()),
        Value::Source(Source::Group(id)) => ValueDto::Group(at(p.groups.iter().position(|g| g.id == *id))),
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
                let keys: Vec<&str> = match &n.group {
                    Some(g) => g.keys.iter().map(String::as_str).collect(),
                    None => spec.params.iter().map(|p| p.key).collect(),
                };
                NodeDto {
                    kind: spec.id.into(),
                    pos: n.pos,
                    muted: n.muted,
                    folded: n.folded,
                    name: n.name.clone(),
                    group: n.group.as_ref().map(|g| at(p.node_groups.iter().position(|o| o.id == g.id))),
                    values: keys.into_iter().zip(&n.values).map(|(k, v)| (k.into(), value(v))).collect(),
                }
            })
            .collect(),
        links: l.links.iter().filter_map(|k| Some((place(k.from)?, place(k.to)?, k.input as u32))).collect(),
        backdrops: l
            .backdrops
            .iter()
            .map(|b| BackdropDto { name: b.name.clone(), rect: b.rect, colour: b.colour })
            .collect(),
        dials: l
            .dials
            .iter()
            .filter_map(|d| {
                Some(DialDto { key: d.key.clone(), name: d.name.clone(), node: place(d.node)?, of: d.of.clone() })
            })
            .collect(),
        name: l.name,
    }
}

/// `node_groups` are the ids that the node groups of the file have now.
fn look_in(d: LookDto, groups: &[Group], node_groups: &[u64], pictures: &[Arc<File>]) -> Look {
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
            if kind == Kind::Group {
                let id = n.group.and_then(|i| node_groups.get(i as usize)).copied().unwrap_or(0);
                node = Node::group(id, n.pos);
            }
            (node.muted, node.folded, node.name) = (n.muted, n.folded, std::mem::take(&mut n.name));
            if kind == Kind::Outline {
                // Before one could choose. Files that have it say so below.
                node.set_number("follow", OLD_OUTLINE);
            }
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
    for d in d.dials.into_iter().take(MAX_NODES) {
        look.dials.extend(id(d.node).map(|node| Dial { key: d.key, name: d.name, node, of: d.of }));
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
    /// Older versions do not know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<u64>,
    name: String,
    #[serde(default)]
    marks: Option<(u32, u32)>,
    layers: Vec<LayerDto>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sounds: Vec<SoundDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera: Option<KeyedDto<PoseDto>>,
    /// Instead of that, if it goes by curves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera_curves: Option<BTreeMap<String, CurveDto>>,
    /// By place in the list of looks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guide: Option<GuideDto>,
    /// The scene that it was drawn for, by its place in the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    home: Option<u32>,
}

#[derive(Serialize, Deserialize)]
struct GuideDto {
    kind: guide::Kind,
    eye: (f32, f32),
    #[serde(default)]
    tilt: f32,
    one: f32,
    two: [f32; 2],
    third: (f32, f32),
    corner: (f32, f32),
    spacing: f32,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion: Option<MotionDto>,
}

pub fn save(project: &Project, path: &Path) -> Result<(), FileError> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let file = std::fs::File::create(&tmp).map_err(FileError::from);
    let folder = std::path::absolute(path).ok().and_then(|p| p.parent().map(Path::to_owned));
    let result = file.and_then(|f| write(project, None, f, &mut Written::default(), folder.as_deref(), true));
    let result = result.and_then(|_| Ok(std::fs::rename(&tmp, path)?));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// What is in a file already, by id, and where.
#[derive(Default)]
struct Written {
    tiles: HashMap<u64, (u64, u32)>,
    clips: HashMap<u64, u64>,
    pictures: HashMap<u64, u64>,
    /// Where the file ends, and how much of it is needed.
    end: u64,
    used: u64,
}

/// A file that is written over and over, such as the one for recovery. Only
/// what is new gets added to it, at its end, so that this takes next to no time
/// for a project of any size. Whatever happens meanwhile, it holds either the
/// old project or the new one. It is not as small as it could be, because it is
/// written while somebody draws.
pub struct Journal {
    path: PathBuf,
    written: Written,
}

impl Journal {
    pub fn new(path: PathBuf) -> Journal {
        Journal { path, written: Written::default() }
    }

    pub fn save(&mut self, project: &Project) -> Result<(), FileError> {
        let w = &mut self.written;
        let file = std::fs::OpenOptions::new().read(true).write(true).open(&self.path);
        let same = |f: &std::fs::File| f.metadata().is_ok_and(|m| w.end > 0 && m.len() == w.end);
        // More than half of it may be old, but not of a big file.
        let tidy = w.end < w.used * 2 + (64 << 20);
        let result = match file.ok().filter(same).filter(|_| tidy) {
            Some(f) => write(project, None, f, w, None, false),
            None => {
                *w = Written::default();
                let mut tmp = self.path.clone().into_os_string();
                tmp.push(".tmp");
                let all = std::fs::File::create(&tmp)
                    .map_err(FileError::from)
                    .and_then(|f| write(project, None, f, w, None, false));
                all.and_then(|_| Ok(std::fs::rename(&tmp, &self.path)?)).inspect_err(|_| {
                    let _ = std::fs::remove_file(&tmp);
                })
            }
        };
        if result.is_err() {
            // Who knows what is in it. All of it is written next time.
            self.written = Written::default();
        }
        result
    }
}

/// Where things get small. Half of the computer is left to whoever draws.
static PACKERS: LazyLock<Option<rayon::ThreadPool>> = LazyLock::new(|| {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    rayon::ThreadPoolBuilder::new().num_threads(threads).thread_name(|i| format!("pack {i}")).build().ok()
});

fn packing<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    match &*PACKERS {
        Some(pool) => pool.install(f),
        None => f(),
    }
}

/// Finds things that are the same without comparing each with all.
fn hash(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(bytes);
    h.finish()
}

/// Adds what is new to the end of `file`, which is in `folder`, and then makes
/// that the project. It takes longer the first time if it is to be `small`.
fn write(
    project: &Project,
    letter: Option<&Letter>,
    file: std::fs::File,
    w: &mut Written,
    folder: Option<&Path>,
    small: bool,
) -> Result<(), FileError> {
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
    let mut files = Files::default();
    let sounds = files.sounds(&project.sounds);
    let usual = Group::usual();
    let groups = project.groups.len() != usual.len()
        || project.groups.iter().zip(&usual).any(|(a, b)| !a.same_as(b))
        || project.shots.iter().flat_map(|s| &s.layers).any(|l| l.group.is_some())
        || !project.looks.is_empty()
        || !project.node_groups.is_empty();
    let mut out = |l: &Arc<Look>| look_out(l, project, &mut files.pictures);
    let looks: Vec<LookDto> = project.looks.iter().map(&mut out).collect();
    let place = |look: Option<u64>| project.looks.iter().position(|l| Some(l.id) == look).map(|i| i as u32);
    let node_groups: Vec<LookDto> = project.node_groups.iter().map(&mut out).collect();
    let shots: Vec<ShotDto> = project
        .shots
        .iter()
        .map(|s| ShotDto {
            key: Some(s.key),
            name: s.name.clone(),
            marks: s.marks,
            sounds: files.sounds(&s.sounds),
            camera: s.camera.whole().filter(|v| **v != View::default()).map(view_out),
            camera_curves: s.camera.whole().is_none().then(|| camera_out(&s.camera)),
            look: place(s.look),
            guide: s.guide.map(|g| {
                let Guide { kind, eye, tilt, one, two, third, corner, spacing } = g.sane();
                GuideDto { kind, eye, tilt, one, two, third, corner, spacing }
            }),
            home: project.home_of(s).map(|l| files.scene(l)),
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
                    motion: motion_out(&l.motion),
                })
                .collect(),
        })
        .collect();
    let cuts: Vec<CutDto> = project.cuts.iter().map(|c| files.cut(project, c)).collect();
    let media: Vec<SourceDto> = project.media.iter().filter_map(|s| files.source(project, s)).collect();
    let mut notes = Vec::new();
    for n in &project.notes {
        notes.push((n.scene.as_ref().map(|s| files.scene(s)), Note::clone(n)));
    }
    let movies: Vec<MovieDto> = std::mem::take(&mut files.movies)
        .into_iter()
        .map(|m| MovieDto {
            name: m.name.clone(),
            path: m.path.to_string_lossy().into_owned(),
            size: (m.width, m.height),
            fps: m.fps,
            seconds: m.seconds,
            alpha: m.alpha,
            unsaid: m.unsaid,
            heard: m.sound.is_some(),
            sound: m.sound.as_ref().filter(|c| !c.is_of_movie()).map(|c| files.clip(c)),
        })
        .collect();
    let scene = |l: &Linked| {
        let film::Extent { size, fps, range, len, pieces } = l.extent();
        let path = l.path.to_string_lossy().into_owned();
        let pieces = pieces.to_vec();
        SceneDto { name: l.name.clone(), path, size, fps, from: range.start, to: range.end, len, pieces }
    };
    let scenes: Vec<SceneDto> = files.scenes.iter().map(|l| scene(l)).collect();
    let Files { clips, pictures, .. } = files;

    let mut f = BufWriter::with_capacity(1 << 20, file);
    if w.end == 0 {
        f.write_all(&[0; HEADER as usize])?;
        w.end = HEADER;
    }
    f.seek(SeekFrom::Start(w.end))?;
    let new: Vec<&Arc<Tile>> = tiles.iter().filter(|t| !w.tiles.contains_key(&t.id())).collect();
    // Tiles are often the same without anybody knowing, above all in imported
    // drawings, where each one brings everything that stands still.
    let mut same: HashMap<u64, Vec<(Arc<[u8]>, u64)>> = HashMap::new();
    for chunk in new.chunks(512) {
        let pack = |t: &&Arc<Tile>| {
            let p = if small { t.small() } else { t.packed() };
            (hash(&p), p)
        };
        let all = || chunk.par_iter().map(pack).collect();
        let packed: Vec<(u64, Arc<[u8]>)> = if small { packing(all) } else { all() };
        for (t, (hash, p)) in chunk.iter().zip(packed) {
            let len = p.len() as u32;
            let known = same.entry(hash).or_default();
            let at = match known.iter().find(|k| k.0 == p) {
                Some(k) => k.1,
                None => {
                    f.write_all(&p)?;
                    known.push((p, w.end));
                    w.end += len as u64;
                    w.end - len as u64
                }
            };
            w.tiles.insert(t.id(), (at, len));
        }
    }
    drop(same);
    let mut blobs: Vec<(u64, u32)> = Vec::new();
    let mut places: HashMap<u64, u32> = HashMap::new();
    let blob = |t: &Arc<Tile>| {
        let (at, len) = w.tiles[&t.id()];
        *places.entry(at).or_insert_with(|| {
            blobs.push((at, len));
            blobs.len() as u32 - 1
        })
    };
    let blob: Vec<u32> = tiles.iter().map(blob).collect();
    images.iter_mut().flatten().for_each(|t| t.2 = blob[t.2 as usize]);
    let end = &mut w.end;
    let mut store = |known: &mut HashMap<u64, u64>, id: u64, name: &str, bytes: &[u8]| -> std::io::Result<_> {
        let len = bytes.len() as u64;
        if let Some(at) = known.get(&id) {
            return Ok((name.to_owned(), *at, len));
        }
        f.write_all(bytes)?;
        known.insert(id, *end);
        *end += len;
        Ok((name.to_owned(), *end - len, len))
    };
    let path = |(i, c): (usize, &&Clip)| Some((i as u32, c.path()?.to_string_lossy().into_owned()));
    let clip_paths = clips.iter().enumerate().filter_map(path).collect();
    let clips = clips.iter().map(|c| match c.inside() {
        Some(bytes) => store(&mut w.clips, c.id, &c.name, bytes),
        None => Ok((c.name.clone(), 0, 0)),
    });
    let clips: Vec<_> = clips.collect::<Result<_, _>>()?;
    let pictures = pictures.iter().map(|p| store(&mut w.pictures, p.id, &p.name, &p.bytes));
    let pictures: Vec<_> = pictures.collect::<Result<_, _>>()?;
    let apart = |c: &CutDto| {
        let mut strips = c.video.iter().chain(&c.audio).flat_map(|t| &t.strips);
        let new = |s: &StripDto| matches!(s.source, SourceDto::Part(..)) || s.looks != Looks::All;
        !c.apart.is_empty() || c.looks != Looks::All || strips.any(new)
    };
    let version = match () {
        _ if project.cuts.iter().any(|c| c.is_mixed()) => VERSION,
        _ if shots.iter().any(|s| s.home.is_some()) => UNMIXED,
        _ if cuts.iter().any(apart) || !notes.is_empty() || !project.answers.is_empty() => APART,
        _ if !scenes.is_empty() => WHOLE,
        _ => UNLINKED,
    };
    let manifest = Manifest {
        version,
        name: project.name.clone(),
        width: project.width,
        height: project.height,
        fps: project.fps,
        background: project.background,
        shots,
        images,
        blobs,
        clips,
        clip_paths,
        folder: folder.map(|f| f.to_string_lossy().into_owned()),
        sounds,
        groups: groups.then(|| {
            let of = |g: &Group| GroupDto { name: g.name.clone(), tag: g.tag, depth: g.depth };
            project.groups.iter().map(of).collect()
        }),
        looks,
        film_look: place(project.film_look),
        node_groups,
        pictures,
        movies,
        scenes,
        media,
        cuts,
        cut: project.cut as u32,
        notes,
        answers: project.answers.clone(),
        film_key: if project.scenes().is_empty() { 0 } else { project.film_key },
        letter: letter.cloned(),
    };
    let json = serde_json::to_vec(&manifest).map_err(std::io::Error::other)?;
    let packed = zstd::bulk::compress(&json, 3)?;
    f.write_all(&packed)?;
    let start = Start { version, manifest: (w.end, packed.len() as u64) };
    w.end += packed.len() as u64;
    let start = serde_json::to_vec(&start).map_err(std::io::Error::other)?;
    f.write_all(&start)?;
    // Only once all of that is there for sure does the start point to it.
    f.flush()?;
    f.get_ref().sync_data()?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(MAGIC)?;
    f.write_all(&w.end.to_le_bytes())?;
    f.write_all(&(start.len() as u64).to_le_bytes())?;
    f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    w.end += start.len() as u64;
    let media = manifest.clips.iter().chain(&manifest.pictures).map(|m| m.2);
    w.used = manifest.blobs.iter().map(|b| b.1 as u64).chain(media).sum::<u64>() + packed.len() as u64;
    Ok(())
}

pub fn load(path: &Path) -> Result<Project, FileError> {
    parse(Data::Memory(&std::fs::read(path)?), path.parent())
}

/// Reads a project without its drawings, which are read when they are looked
/// at. So this takes no time and next to no memory, but nobody may change the
/// file as long as the project is around. `folder` is where the project really
/// is, if this is a copy of it. Files of older versions are read as a whole.
pub fn open(path: &Path, folder: Option<&Path>) -> Result<Project, FileError> {
    parse(Data::Shelf(Arc::new(Shelf::open(path)?)), folder)
}

/// Writes a letter with the shots that come with it, which are all there is in
/// `parcel`.
pub(crate) fn save_letter(parcel: &Project, letter: &Letter, path: &Path) -> Result<(), FileError> {
    write(parcel, Some(letter), std::fs::File::create(path)?, &mut Written::default(), None, true)
}

/// Reads a letter from such a file, without its shots, which takes no time. None
/// if it is another kind of file.
pub(crate) fn read_letter(path: &Path) -> Option<Result<Letter, FileError>> {
    let data = Data::Shelf(Arc::new(Shelf::open(path).ok()?));
    if data.get(0, HEADER).ok()?[..8] != *MAGIC {
        return None;
    }
    Some(contents(&data).and_then(|m| m.0.letter.ok_or_else(|| damaged("there is no letter in it"))))
}

/// The same with its shots.
pub(crate) fn load_letter(path: &Path) -> Result<(Letter, Project), FileError> {
    let bytes = std::fs::read(path)?;
    let data = Data::Memory(&bytes);
    let letter = contents(&data)?.0.letter.ok_or_else(|| damaged("there is no letter in it"))?;
    Ok((letter, parse(data, path.parent())?))
}

/// What a project is read from.
enum Data<'a> {
    Memory(&'a [u8]),
    Shelf(Arc<Shelf>),
}

impl Data<'_> {
    fn get(&self, at: u64, len: u64) -> Result<Cow<'_, [u8]>, FileError> {
        let all = match self {
            Data::Memory(d) => d.len() as u64,
            Data::Shelf(s) => s.len(),
        };
        let end = at.checked_add(len).filter(|e| *e <= all).ok_or_else(|| damaged("it is cut short"))?;
        Ok(match self {
            Data::Memory(d) => d[at as usize..end as usize].into(),
            Data::Shelf(s) => s.read(at, len as usize)?.into(),
        })
    }

    fn tile(&self, at: u64, len: u32, small: bool) -> Result<Tile, FileError> {
        if let (Data::Shelf(s), true) = (self, small) {
            let fits = at.checked_add(len as u64).is_some_and(|end| end <= s.len());
            return if fits { Ok(Tile::on_shelf(s.clone(), at, len)) } else { Err(damaged("it is cut short")) };
        }
        let bytes = self.get(at, len as u64)?;
        let t = if small { Tile::unpack(&bytes) } else { Tile::unpack_old(&bytes) };
        t.ok_or_else(|| damaged("incomplete tile"))
    }
}

/// Where a file is that was at `path` when the project was saved in the folder
/// `then`. If the project is somewhere else now and the file has come along, it
/// is that one: a copy of a whole film has nothing to do with the other. If it
/// is not where it was, it may be right beside the project.
fn find(path: &str, then: Option<&str>, now: Option<&Path>) -> PathBuf {
    let old = PathBuf::from(path);
    let Some(now) = now else { return old };
    // The path may be one of another system.
    let parts = |p: &str| -> Vec<String> { p.split(['/', '\\']).map(str::to_owned).collect() };
    let all = parts(path);
    let Some(name) = all.last().filter(|n| !n.is_empty() && *n != "..") else { return old };
    // As far away from the project as it was, be that below it or in a folder
    // next to its own.
    let moved = then.map(parts).and_then(|then| {
        let common = all.iter().zip(&then).take_while(|(a, b)| a == b).count();
        let base = now.ancestors().nth(then.len() - common).filter(|_| common > 1)?;
        Some(base.join(all[common..].iter().collect::<PathBuf>()))
    });
    moved.into_iter().chain([old.clone(), now.join(name)]).find(|p| p.is_file()).unwrap_or(old)
}

/// None if it is damaged or longer than `most`.
fn inflate(packed: &[u8], most: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    zstd::stream::read::Decoder::new(packed).ok()?.take(most + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= most).then_some(out)
}

/// What there is in a file, and whether it is packed the new way.
fn contents(data: &Data) -> Result<(Manifest, bool), FileError> {
    let head = data.get(0, HEADER).map_err(|e| if let FileError::Io(_) = e { e } else { FileError::NotAProject })?;
    if &head[..8] != MAGIC {
        return Err(FileError::NotAProject);
    }
    let int = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().unwrap());
    let json = data.get(int(8), int(16))?;
    let start: Start = serde_json::from_slice(&json).map_err(damaged)?;
    if start.version > VERSION {
        return Err(FileError::TooNew(start.version));
    }
    let small = start.version >= SMALL;
    let m: Manifest = if small {
        let packed = data.get(start.manifest.0, start.manifest.1)?;
        let json = inflate(&packed, MAX_MANIFEST).ok_or_else(|| damaged("the list of contents is broken"))?;
        serde_json::from_slice(&json).map_err(damaged)?
    } else {
        serde_json::from_slice(&json).map_err(damaged)?
    };
    Ok((m, small))
}

/// `folder` is where files are looked for that are not where they were.
fn parse(data: Data, folder: Option<&Path>) -> Result<Project, FileError> {
    let (m, small) = contents(&data)?;
    if !(1..=Project::MAX_SIZE).contains(&m.width) || !(1..=Project::MAX_SIZE).contains(&m.height) {
        return Err(damaged("bad canvas size"));
    }

    let tiles = m
        .blobs
        .par_iter()
        .map(|(at, len)| data.tile(*at, *len, small).map(Arc::new))
        .collect::<Result<Vec<_>, FileError>>()?;
    let mut images = Vec::with_capacity(m.images.len());
    for list in &m.images {
        let tile = |(x, y, blob): &(i32, i32, u32)| {
            let t = tiles.get(*blob as usize).ok_or_else(|| damaged("missing tile"))?;
            Ok(((*x, *y), t.clone()))
        };
        let list = list.iter().map(tile).collect::<Result<Vec<_>, FileError>>()?;
        images.push(Arc::new(match data {
            Data::Memory(_) => Image::from_tiles(list.into_iter().filter(|(_, t)| !t.is_blank())),
            Data::Shelf(_) => Image::from_tiles(list),
        }));
    }

    let mut project = Project::new(m.name, m.width, m.height, m.fps);
    project.background = m.background;
    let mut clips = Vec::new();
    let find = |path: &str| find(path, m.folder.as_deref(), folder);
    for (i, (name, at, len)) in m.clips.into_iter().enumerate() {
        clips.push(Arc::new(match m.clip_paths.get(&(i as u32)) {
            Some(path) => {
                let mut clip = Clip::at(&find(path));
                clip.name = name;
                clip
            }
            None => {
                let clip = Clip::new(name, data.get(at, len)?.into_owned());
                // Older versions made all sounds a part of the project. If the
                // file is right beside it, that one will do.
                let near = folder.filter(|_| Path::new(&clip.name).file_name().is_some_and(|n| *n == *clip.name));
                near.map(|f| f.join(&clip.name)).filter(|n| clip.is_copy_of(n)).map_or(clip, |n| Clip::at(&n))
            }
        }));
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
        pictures.push(Arc::new(File::new(name, data.get(at, len)?.into_owned())));
    }
    // They can use each other, so all have their ids before any is read.
    let ids: Vec<u64> = m.node_groups.iter().map(|_| crate::doc::new_id()).collect();
    let inside = |l: LookDto| look_in(l, &project.groups, &ids, &pictures);
    let looks = m.looks.into_iter().map(|l| Arc::new(inside(l))).collect();
    let node_groups = m.node_groups.into_iter().zip(&ids).map(|(l, id)| Arc::new(Look { id: *id, ..inside(l) }));
    let node_groups = node_groups.collect();
    (project.looks, project.node_groups) = (looks, node_groups);
    project.film_look = m.film_look.and_then(|i| project.looks.get(i as usize)).map(|l| l.id);
    let mut shots = Vec::new();
    let homes: Vec<Option<u32>> = m.shots.iter().map(|s| s.home).collect();
    let mut keys = HashSet::new();
    for s in m.shots {
        let mut shot = Shot::new(s.name);
        // In a file without them they are the same each time that it is read.
        let more = (0..).map(|n| key_of(&format!("shot {n}"), &shot.name));
        shot.key = s.key.filter(|k| *k != 0).into_iter().chain(more).find(|k| keys.insert(*k)).unwrap();
        shot.marks = s.marks.filter(|(a, b)| a <= b && *b <= MAX_FRAME);
        shot.sounds = sounds(s.sounds)?;
        shot.camera = match s.camera_curves {
            Some(curves) => camera_in(curves),
            None => s.camera.map(|v| view_in(v).into()).unwrap_or_default(),
        };
        shot.look = s.look.and_then(|i| project.looks.get(i as usize)).map(|l| l.id);
        shot.guide = s.guide.map(|g| {
            let GuideDto { kind, eye, tilt, one, two, third, corner, spacing } = g;
            Guide { kind, eye, tilt, one, two, third, corner, spacing }.sane()
        });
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
                motion: l.motion.map(motion_in).unwrap_or_default(),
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
    let movie = |d: MovieDto| {
        let sane = |v: f64, d: f64, most: f64| if v.is_finite() && v > 0.0 { v.min(most) } else { d };
        let size = (d.size.0.min(Project::MAX_SIZE), d.size.1.min(Project::MAX_SIZE));
        let mut m = Movie::new(d.name, find(&d.path), size, sane(d.fps, 24.0, 1000.0), sane(d.seconds, 1.0, 1e6));
        (m.alpha, m.unsaid) = (d.alpha, d.unsaid);
        m.sound = d.sound.and_then(|i| clips.get(i as usize)).cloned();
        // Older versions kept the sound. It can go once it can be had from the
        // movie.
        let there = || m.path.is_file() && has_ffmpeg();
        if (m.sound.is_none() && d.heard) || (m.sound.is_some() && there()) {
            m.sound = Some(Arc::new(Clip::of_movie(&m.path)));
        }
        Arc::new(m)
    };
    let movies = m.movies.into_iter().map(movie).collect();
    let scene = |d: SceneDto| {
        let fps = if d.fps.is_finite() && d.fps > 0.0 { d.fps.clamp(0.1, 1000.0) } else { m.fps };
        let size = (d.size.0.clamp(1, Project::MAX_SIZE), d.size.1.clamp(1, Project::MAX_SIZE));
        let len = d.len.clamp(1, MAX_FRAME);
        let from = d.from.min(MAX_FRAME - 1);
        let sane = |p: &Piece| {
            let real = p.from.is_finite() && p.speed.is_finite() && p.all.is_none_or(|a| a.is_finite());
            real && p.speed != 0.0 && p.len > 0 && p.at < MAX_FRAME && p.len <= MAX_FRAME
        };
        let pieces = d.pieces.into_iter().filter(sane).collect();
        let extent = film::Extent { size, fps, range: from..d.to.clamp(from + 1, MAX_FRAME), len, pieces };
        Arc::new(Linked::new(d.name, find(&d.path), extent))
    };
    let scenes: Vec<Arc<Linked>> = m.scenes.into_iter().map(scene).collect();
    for (s, home) in shots.iter_mut().zip(homes) {
        if let Some(l) = home.and_then(|i| scenes.get(i as usize)) {
            Arc::make_mut(s).home = Some(l.id);
        }
    }
    let read = Read { shots: shots.iter().map(|s| s.id).collect(), clips, pictures, movies, scenes };
    project.media = m.media.into_iter().filter_map(|s| read.source(s)).collect();
    project.cuts = m.cuts.into_iter().take(MAX_TRACKS).map(|c| Arc::new(read.cut(c))).collect();
    project.cut = (m.cut as usize).min(project.cuts.len().saturating_sub(1));
    let note = |(scene, note): (Option<u32>, Note)| {
        let scene = match scene {
            Some(i) => Some(read.scenes.get(i as usize)?.clone()),
            None => None,
        };
        Some(Arc::new(Note { scene, ..note }))
    };
    project.notes = m.notes.into_iter().filter_map(note).collect();
    (project.answers, project.film_key) = (m.answers, m.film_key);
    if !shots.is_empty() {
        project.shots = shots;
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Pose;
    use crate::image::Px;

    fn parse(data: &[u8]) -> Result<Project, FileError> {
        super::parse(Data::Memory(data), None)
    }

    use crate::geom::IRect;

    #[test]
    fn a_journal_only_writes_what_is_new() {
        let dir = std::env::temp_dir().join(format!("anima-journal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.anima");
        let mut p = Project::new("p", 1000, 1000, 24.0);
        let paint = |n: u32| {
            let r = IRect::new(0, 0, 1000, 1000);
            let noise = |i: usize| (i as u32 + n).wrapping_mul(0x9E37_79B1) >> 8;
            let px: Vec<Px> =
                (0..r.area()).map(|i| noise(i).to_le_bytes()).map(|[a, b, c, _]| [a, b, c, 255]).collect();
            Arc::new(Image::from_pixels(r, &px))
        };
        p.shot_mut(0).layer_mut(0).instances[0].image = paint(1);
        let mut j = Journal::new(path.clone());
        j.save(&p).unwrap();
        let size = || std::fs::metadata(&path).unwrap().len();
        let first = size();
        let mut img = (*p.shots[0].layers[0].instances[0].image).clone();
        img.update_tiles(IRect::new(5, 5, 6, 6), |_, px| px[0] = [1, 2, 3, 255]);
        p.shot_mut(0).layer_mut(0).instances[0].image = Arc::new(img);
        j.save(&p).unwrap();
        assert!(size() - first < first / 10, "{} after {first}", size());
        let same = |p: &Project| {
            let back = load(&path).unwrap();
            let at = |p: &Project| p.shots[0].layers[0].instances[0].image.clone();
            at(&back).same_pixels(&at(p))
        };
        assert!(same(&p));
        // Somebody cut it short: it is written anew.
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(500).unwrap();
        j.save(&p).unwrap();
        assert!(same(&p));
        // And so it is when most of it is old.
        for n in 0..40 {
            p.shot_mut(0).layer_mut(0).instances[0].image = paint(100 + n);
            j.save(&p).unwrap();
        }
        assert!(same(&p));
        assert!(size() < first * 3 + (64 << 20), "{} after {first}", size());
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
        let clip = Arc::new(Clip::new("voice.wav", vec![1, 2, 3, 4, 5]));
        p.sounds = vec![Sound { volume: 0.5, ..Sound::new(clip.clone(), -7) }];
        let shot = p.shot_mut(0);
        shot.sounds = vec![Sound { muted: true, ..Sound::new(clip, 12) }];
        shot.layer_mut(0).instances[2].mark = Mark::Breakdown;
        shot.insert_coloring(0, "Colour");
        save(&p, &path).unwrap();
        let q = load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let (a, b) = (&q.sounds[0], &q.shots[0].sounds[0]);
        assert_eq!((a.start, a.volume, a.muted, a.clip.inside()), (-7, 0.5, false, Some(&[1u8, 2, 3, 4, 5][..])));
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
        let path = temp("timing");
        save(&p, &path).unwrap();
        let q = load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let l = &q.shots[0].layers;
        let timing: Vec<Timing> = l.iter().map(|l| l.timing).collect();
        assert_eq!(timing, [Timing::Follows(l[1].id), Timing::Free, Timing::Locked, Timing::Free]);
        assert!(l[0].same_timing(&l[1]) && q.has_followers());
    }

    fn start(file: &[u8]) -> Start {
        let int = |at: usize| u64::from_le_bytes(file[at..at + 8].try_into().unwrap()) as usize;
        serde_json::from_slice(&file[int(8)..int(8) + int(16)]).unwrap()
    }

    fn bytes(p: &Project, name: &str) -> Vec<u8> {
        let path = temp(name);
        save(p, &path).unwrap();
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        data
    }

    /// What a file says it has.
    fn manifest(file: &[u8]) -> String {
        let (at, len) = start(file).manifest;
        String::from_utf8(inflate(&file[at as usize..(at + len) as usize], MAX_MANIFEST).unwrap()).unwrap()
    }

    /// The same file, but it says this.
    fn with_manifest(file: &[u8], json: &[u8]) -> Vec<u8> {
        let at = start(file).manifest.0;
        let packed = zstd::bulk::compress(json, 1).unwrap();
        let start = Start { version: VERSION, manifest: (at, packed.len() as u64) };
        let start = serde_json::to_vec(&start).unwrap();
        let mut out = [&file[..at as usize], &packed, &start].concat();
        out[8..16].copy_from_slice(&(at + packed.len() as u64).to_le_bytes());
        out[16..24].copy_from_slice(&(start.len() as u64).to_le_bytes());
        out
    }

    #[test]
    fn files_of_older_versions_can_be_opened() {
        // Made by version 0.10.0 of the program.
        let old = include_bytes!("../tests/data/old.anima");
        let p = parse(old).unwrap();
        assert_eq!((p.name.as_str(), p.width, p.height, p.sounds[0].start), ("Old", 300, 200, -7));
        let l = &p.shots[0].layers[0].instances;
        assert!(Arc::ptr_eq(&l[0].image, &l[2].image) && l[1].image.is_blank());
        let r = IRect::new(-20, 0, 280, 190);
        let px = |i: usize| match i as i32 % r.width() {
            x @ 0..150 => [(x / 2) as u8, 9, 40, 200],
            _ => [1, 2, 3, 255],
        };
        let px: Vec<Px> = (0..r.area()).map(px).collect();
        assert!(l[0].image.read_rect(r) == px);
        assert_eq!(p.sounds[0].clip.inside(), Some(&[1, 2, 3, 4, 5][..]));
        // Once it is saved it is smaller, and the same.
        let new = bytes(&p, "old");
        assert!(new.len() < old.len() / 2, "{} of {}", new.len(), old.len());
        let q = parse(&new).unwrap();
        assert!(q.shots[0].layers[0].instances[0].image.read_rect(r) == px);
        assert_eq!(q.sounds[0].clip.inside(), Some(&[1, 2, 3, 4, 5][..]));
    }

    #[test]
    fn older_versions_can_tell_that_they_are_too_old() {
        /// All that they look at first.
        #[derive(Deserialize)]
        struct Probe {
            version: u32,
        }
        let file = bytes(&project(), "probe");
        let int = |at: usize| u64::from_le_bytes(file[at..at + 8].try_into().unwrap()) as usize;
        assert_eq!(&file[..8], MAGIC);
        let probe: Probe = serde_json::from_slice(&file[int(8)..int(8) + int(16)]).unwrap();
        assert_eq!(probe.version, 11);
        // And so can this one.
        let mut newer = file.clone();
        let json = br#"{"version":99}"#;
        newer.extend(json);
        newer[8..16].copy_from_slice(&(file.len() as u64).to_le_bytes());
        newer[16..24].copy_from_slice(&(json.len() as u64).to_le_bytes());
        assert!(matches!(parse(&newer), Err(FileError::TooNew(99))));
    }

    #[test]
    fn shots_are_the_same_ones_whenever_a_file_is_read() {
        let mut p = project();
        for name in ["a", "b", "a"] {
            p.shots.push(Arc::new(Shot::new(name)));
        }
        let keys = |p: &Project| p.shots.iter().map(|s| s.key).collect::<Vec<_>>();
        let file = bytes(&p, "keys");
        assert_eq!(keys(&parse(&file).unwrap()), keys(&p));
        // One that was written before there were any has some as well.
        let mut json: serde_json::Value = serde_json::from_str(&manifest(&file)).unwrap();
        for s in json["shots"].as_array_mut().unwrap() {
            assert!(s.as_object_mut().unwrap().remove("key").is_some());
        }
        let old = with_manifest(&file, &serde_json::to_vec(&json).unwrap());
        let (a, b) = (keys(&parse(&old).unwrap()), keys(&parse(&old).unwrap()));
        let all: std::collections::HashSet<u64> = a.iter().copied().collect();
        assert!(a == b && all.len() == 5 && !all.contains(&0) && a != keys(&p));
    }

    #[test]
    fn a_project_can_be_opened_without_reading_all_of_it() {
        let path = temp("open");
        let p = with_film();
        save(&p, &path).unwrap();
        let (all, some) = (load(&path).unwrap(), open(&path, None).unwrap());
        assert_eq!((some.cuts.len(), some.media.len(), &some.name), (2, 3, &all.name));
        let clips = |p: &Project| p.clips().iter().map(|c| c.inside().map(<[u8]>::to_vec)).collect::<Vec<_>>();
        assert_eq!(clips(&all), clips(&some));
        for (a, b) in all.shots.iter().flat_map(|s| &s.layers).zip(some.shots.iter().flat_map(|s| &s.layers)) {
            for (i, j) in a.instances.iter().zip(&b.instances) {
                assert!(i.image.same_pixels(&j.image) && i.image.content_bounds() == j.image.content_bounds());
            }
        }
        // It can even be saved again.
        assert_eq!(bytes(&some, "o1").len(), bytes(&all, "o2").len());
        let whole = std::fs::read(&path).unwrap();
        for n in [0, 5, 30, whole.len() / 2, whole.len() - 1] {
            std::fs::write(&path, &whole[..n]).unwrap();
            assert!(open(&path, None).is_err(), "{n} bytes");
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_link_to_another_project_is_kept() {
        let mut p = project();
        let extent = film::Extent { size: (4096, 2160), fps: 25.0, range: 10..90, len: 100, ..Default::default() };
        let l = Arc::new(Linked::new("SC010".into(), "/somewhere/SC010.anima".into(), extent.clone()));
        let s = p.add_media(film::Source::Linked(l));
        let strip = film::Strip::all_of(&p, &s);
        let (from, len) = (strip.from, strip.len);
        p.film_mut().place(vec![(film::Place::video(0), strip)], true);
        let file = bytes(&p, "linked");
        assert_eq!(start(&file).version, 12, "older versions would lose it");
        let mut q = parse(&file).unwrap();
        let l = q.scenes()[0].clone();
        assert_eq!((l.name.as_str(), &*l.path, l.extent()), ("SC010", Path::new("/somewhere/SC010.anima"), extent));
        assert_eq!((q.scenes().len(), q.media.len()), (1, 1));
        let s = q.film().strips().find(|(_, s)| s.source == film::Source::Linked(l.clone())).unwrap().1.clone();
        assert_eq!((s.from, s.len, s.whole), (from, len, true));
        assert!(!q.follow_shots() && q.missing_files() == [&*l.path]);
        // Damaged numbers are no danger.
        let text = manifest(&file);
        let at = text.find("\"scenes\"").unwrap();
        for i in 0..400usize {
            let mut bad = text.clone().into_bytes();
            bad[at + i % 140] = b"0123456789-.e\",[]{}nul"[i % 22];
            if let Ok(p) = parse(&with_manifest(&file, &bad)) {
                for l in p.scenes() {
                    let e = l.extent();
                    assert!(e.range.start < e.range.end && e.fps > 0.0 && e.span(24.0).1 > 0 && e.size.0 > 0);
                }
                film::Moment { scale: 0.1, ..film::Moment::new(&p, &p.film(), 3) }.picture();
            }
        }
    }

    #[test]
    fn what_looks_the_same_is_stored_once() {
        let r = IRect::new(0, 0, 512, 512);
        // As if each drawing had been imported on its own.
        let drawing = |n: i32| {
            let px = |i: i32| match (i % 512, i / 512) {
                (x, y) if x < 128 && y < 128 => [(x * (n + 3)) as u8, (y * (n + 5)) as u8, 0, 255],
                (x, y) if x < 384 => [(x * x / 50 + y * 7) as u8, (y * y / 30 + x) as u8, 9, 255],
                _ => [50, 60, 70, 255],
            };
            Arc::new(Image::from_pixels(r, &(0..512 * 512).map(px).collect::<Vec<_>>()))
        };
        let mut p = Project::new("p", 512, 512, 24.0);
        let l = p.shot_mut(0).layer_mut(0);
        l.instances = vec![Instance::new(drawing(0), 1)];
        let one = bytes(&p, "one");
        let l = p.shot_mut(0).layer_mut(0);
        l.instances = (0..10).map(|n| Instance::new(drawing(n), 1)).collect();
        for small in [true, false] {
            let path = temp("same");
            match small {
                true => save(&p, &path).unwrap(),
                false => Journal::new(path.clone()).save(&p).unwrap(),
            }
            let file = std::fs::read(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            let q = parse(&file).unwrap();
            let l = &q.shots[0].layers[0].instances;
            assert!((0..10).all(|n| l[n].image.same_pixels(&drawing(n as i32))));
            let ids: std::collections::HashSet<u64> =
                l.iter().flat_map(|i| i.image.tiles().map(|t| t.1.id())).collect();
            assert_eq!(ids.len(), 11 + 1 + 10, "what stands still, one colour, and what moves");
            assert!(!small || file.len() < one.len() * 2, "{} after {}", file.len(), one.len());
        }
    }

    #[test]
    fn sounds_stay_where_they_are_and_are_found_again() {
        let top = std::env::temp_dir().join(format!("anima-sounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let (home, away) = (top.join("home"), top.join("away"));
        std::fs::create_dir_all(home.join("audio")).unwrap();
        let (wav, voice) = (home.join("audio/mix.wav"), vec![7; 300]);
        std::fs::write(&wav, [5; 100_000]).unwrap();
        let mut p = project();
        let clip = |c: Clip| Sound::new(Arc::new(c), 0);
        p.sounds = vec![clip(Clip::at(&wav)), clip(Clip::new("Voice 1", voice.clone()))];
        let path = home.join("p.anima");
        save(&p, &path).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() < 10_000, "only what has no other file is in it");
        let at = |path: &Path| {
            let p = load(path).unwrap();
            assert_eq!((p.sounds[0].clip.name.as_str(), p.sounds[1].clip.name.as_str()), ("mix.wav", "Voice 1"));
            assert_eq!(p.sounds[1].clip.inside(), Some(&voice[..]), "a recording is never lost");
            p.sounds[0].clip.path().unwrap().to_owned()
        };
        assert_eq!(at(&path), wav);
        // A copy of the whole folder uses its own files, a copy of only the
        // project those that are there.
        let copy = top.join("copy");
        std::fs::create_dir_all(copy.join("audio")).unwrap();
        std::fs::copy(&path, copy.join("p.anima")).unwrap();
        assert_eq!(at(&copy.join("p.anima")), wav);
        std::fs::copy(&wav, copy.join("audio/mix.wav")).unwrap();
        assert_eq!(at(&copy.join("p.anima")), copy.join("audio/mix.wav"));
        // The whole folder moves, and then only the project.
        std::fs::rename(&home, &away).unwrap();
        assert_eq!(at(&away.join("p.anima")), away.join("audio/mix.wav"));
        std::fs::rename(away.join("audio/mix.wav"), away.join("mix.wav")).unwrap();
        assert_eq!(at(&away.join("p.anima")), away.join("mix.wav"));
        // In a folder next to that of the project, on another computer.
        let there = [top.join("a/film/scenes"), top.join("b/film/scenes")];
        for dir in &there {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::create_dir_all(dir.with_file_name("audio")).unwrap();
        }
        let next = there[0].with_file_name("audio").join("mix.wav");
        std::fs::write(&next, [5; 10]).unwrap();
        p.sounds[0].clip = Arc::new(Clip::at(&next));
        save(&p, &there[0].join("p.anima")).unwrap();
        for file in ["scenes/p.anima", "audio/mix.wav"] {
            std::fs::rename(top.join("a/film").join(file), top.join("b/film").join(file)).unwrap();
        }
        assert_eq!(at(&there[1].join("p.anima")), top.join("b/film/audio/mix.wav"));
        // If it is gone, the project still knows what was there, also when it
        // is saved again.
        std::fs::remove_file(away.join("mix.wav")).unwrap();
        let lost = load(&away.join("p.anima")).unwrap();
        save(&lost, &away.join("p.anima")).unwrap();
        assert_eq!(at(&away.join("p.anima")), wav);
        // And the same with a recovery file, which is somewhere else.
        Journal::new(top.join("r.anima")).save(&lost).unwrap();
        assert_eq!(at(&top.join("r.anima")), wav);
        std::fs::remove_dir_all(&top).unwrap();
        // From Windows, with everything moved.
        assert_eq!(
            find("C:\\film\\a.wav", Some("C:\\film"), Some(Path::new("/nowhere"))),
            Path::new("C:\\film\\a.wav")
        );
    }

    #[test]
    fn sounds_in_older_projects_become_files_only_if_they_are_the_same() {
        let dir = std::env::temp_dir().join(format!("anima-beside-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.anima");
        std::fs::write(&path, include_bytes!("../tests/data/old.anima")).unwrap();
        let clip = || load(&path).unwrap().sounds[0].clip.clone();
        assert_eq!(clip().inside(), Some(&[1, 2, 3, 4, 5][..]));
        std::fs::write(dir.join("voice.wav"), [1, 2, 3, 4, 6]).unwrap();
        assert_eq!(clip().inside(), Some(&[1, 2, 3, 4, 5][..]), "another one of that name");
        std::fs::write(dir.join("voice.wav"), [1, 2, 3, 4, 5]).unwrap();
        assert_eq!(clip().path(), Some(&*dir.join("voice.wav")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn layers_keep_their_motion() {
        let mut p = project();
        let m = &mut p.shot_mut(0).layer_mut(0).motion;
        m.pivot = Some((12.5, -3.0));
        m.add_key(-4);
        m.set_pose(10, &motion::Pose { x: 40.0, turn: 30.0, opacity: 0.5, ..motion::Pose::default() });
        m.set_ease(-4, Ease::Out);
        m.add_key(20);
        m.curve_mut(Channel::X).set_handle(10, motion::Side::Right, (4.0, 9.0), false);
        let back = parse(&bytes(&p, "motion")).unwrap();
        assert_eq!(back.shots[0].layers[0].motion, p.shots[0].layers[0].motion);
        let m = &mut p.shot_mut(0).layer_mut(0).motion;
        m.curve_mut(Channel::Y).after = Beyond::Offset;
        m.curve_mut(Channel::X).set_handles(10, motion::Handles::Straight);
        let back = parse(&bytes(&p, "motion-beyond")).unwrap();
        assert_eq!(back.shots[0].layers[0].motion, p.shots[0].layers[0].motion);
        p.shot_mut(0).camera.add_key(4, Default::default());
        p.shot_mut(0).camera.set_ease(4, Ease::Bounce);
        assert_eq!(parse(&bytes(&p, "motion-ease")).unwrap().shots[0].camera, p.shots[0].camera);
        // Nonsense does no harm.
        let key = (3, f32::INFINITY, Ease::Smooth, Some((5.0, 1.0)), Some((f32::NAN, 0.0)));
        let far = (i32::MAX, 0.0, Ease::Smooth, None, None);
        let curve = CurveDto { value: f32::NAN, keys: vec![key, far], ..Default::default() };
        let curves =
            [("scale_x".to_owned(), curve), ("what".to_owned(), CurveDto { value: 1.0, ..Default::default() })];
        let m = motion_in(MotionDto { pivot: Some((f32::NAN, 0.0)), curves: curves.into() });
        assert_eq!((m.pivot, m.curve(Channel::ScaleX).keys()), (None, &[motion::Key::new(3, 1.0)][..]));
        assert_eq!(m.pose(0), motion::Pose::default());
    }

    #[test]
    fn a_shot_keeps_its_guide() {
        let mut p = project();
        for kind in crate::guide::Kind::ALL {
            let mut g = Guide::new(kind, p.canvas());
            g.move_by(12.0, -7.5);
            g.spacing = 77.0;
            p.shot_mut(0).guide = Some(g);
            let back = parse(&bytes(&p, "guide")).unwrap();
            assert_eq!(back.shots[0].guide, p.shots[0].guide, "{kind:?}");
        }
    }

    #[test]
    fn a_camera_keeps_its_curves() {
        let mut p = project();
        let c = &mut p.shot_mut(0).camera;
        c.add_key(-4, Pose::default());
        c.add_key(20, Pose { x: 90.0, y: -4.0, zoom: 2.0, turn: 15.0 });
        let mut m = p.shots[0].camera.curves();
        m.curve_mut(Channel::X).set_handle(20, motion::Side::Left, (-9.0, 30.0), false);
        m.curve_mut(Channel::Turn).set_handles(-4, motion::Handles::Straight);
        m.curve_mut(Channel::ScaleX).after = Beyond::Mirror;
        m.curve_mut(Channel::Y).clear_keys(0);
        p.shot_mut(0).camera = Camera::from_curves(&m);
        let back = parse(&bytes(&p, "camera-curves")).unwrap();
        assert!(back.shots[0].camera == p.shots[0].camera && back.shots[0].camera.whole().is_none());
        // Nonsense does no harm.
        let key = (3, f32::NAN, Ease::Smooth, None, Some((-2.0, 0.0)));
        let curves = [("zoom", vec![key]), ("what", Vec::new())];
        let curves = curves.map(|(n, keys)| (n.to_owned(), CurveDto { value: 0.0, keys, ..Default::default() }));
        assert_eq!(camera_in(curves.into()).at(5), Pose::default());
        assert_eq!(camera_in(BTreeMap::new()), Camera::default());
    }

    /// Uses everything version 3 has, and with `new` the nodes that came later.
    fn with_nodes() -> Project {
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
        p.film_look = Some(p.looks[0].id);
        p
    }

    #[test]
    fn cameras_groups_and_looks_are_kept() {
        let p = with_nodes();
        let q = parse(&bytes(&p, "v3c")).unwrap();
        assert!(p.groups.iter().zip(&q.groups).all(|(a, b)| a.same_as(b)) && q.groups.len() == 5);
        let (a, b) = (&p.shots[0], &q.shots[0]);
        assert_eq!(a.camera, b.camera);
        assert_eq!(b.layers[0].group, Some(q.groups[4].id));
        assert_eq!(b.look, Some(q.looks[1].id));
        assert_eq!(q.film_look, p.film_look.map(|_| q.looks[0].id));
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
    fn outlines_from_before_stay_what_they_were() {
        let p = with_nodes();
        let mut dto = look_out(&p.looks[0], &p, &mut Vec::new());
        let follow = |l: &Look| {
            let n = l.nodes.iter().find(|n| n.kind == Kind::Outline).unwrap();
            n.value("follow").cloned()
        };
        let is = |v: f32| Some(Value::Number(Keyed::new(v)));
        assert_eq!(follow(&look_in(look_out(&p.looks[0], &p, &mut Vec::new()), &p.groups, &[], &[])), is(0.0));
        for n in dto.nodes.iter_mut().filter(|n| n.kind == "outline") {
            assert!(n.values.remove("follow").is_some());
        }
        assert_eq!(follow(&look_in(dto, &p.groups, &[], &[])), is(OLD_OUTLINE), "around all that is painted");
    }

    #[test]
    fn node_groups_are_kept() {
        let mut p = with_nodes();
        let look = p.looks[0].id;
        let blur = p.looks[0].nodes.iter().find(|n| n.kind.spec().params.iter().any(|p| p.key == "size")).unwrap().id;
        let a = p.make_node_group(look, &[blur], "Inner").unwrap();
        let ga = p.node_groups[0].id;
        p.graph_mut(ga).unwrap().show_value(blur, "size", "Size");
        let key = p.node_groups[0].dials[0].key.clone();
        let b = p.make_node_group(look, &[a], "Outer").unwrap();
        let gb = p.node_groups[1].id;
        p.graph_mut(gb).unwrap().show_value(a, &key, "How large");
        let key = p.node_groups[1].dials[0].key.clone();
        p.graph_mut(look).unwrap().node_mut(b).unwrap().set_number(&key, 33.0);
        // The outer one first: it uses one that is read later.
        p.node_groups.reverse();
        let q = parse(&bytes(&p, "g2")).unwrap();
        assert_eq!(q.node_groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Outer", "Inner"]);
        let outer = |n: &&Node| n.group.as_ref().is_some_and(|g| g.id == q.node_groups[0].id);
        let n = q.looks[0].nodes.iter().find(outer).unwrap();
        let all = crate::comp::group::shown(n, &q.node_groups);
        assert_eq!((all.len(), all[0].label, all[0].own), (1, "How large", true));
        assert_eq!(*all[0].value, Value::Number(Keyed::new(33.0)));
        assert_eq!(all[0].param.key, "size");
        // Without any look they are still there.
        let mut only = Project::new("p", 8, 8, 24.0);
        only.node_groups = p.node_groups.clone();
        assert_eq!(parse(&bytes(&only, "g4")).unwrap().node_groups.len(), 2);
        // Links to groups and nodes that do not exist.
        let good = bytes(&p, "g5");
        let text = manifest(&good);
        for (from, to) in [("\"group\":0", "\"group\":7"), ("\"group\":1", "\"group\":0"), ("\"node\":0", "\"node\":9")]
        {
            assert!(text.contains(from), "{from}");
            let q = parse(&with_manifest(&good, text.replace(from, to).as_bytes())).unwrap();
            crate::comp::final_px(&q, &q.shots[0], 0, true);
        }
    }

    #[test]
    fn damaged_looks_are_loaded_as_well_as_possible() {
        let good = bytes(&with_nodes(), "v3d");
        let text = manifest(&good);
        // Numbers, names and brackets of the description changed at random.
        for i in 0..6000usize {
            let mut bad = text.clone().into_bytes();
            let place = i.wrapping_mul(7919) % bad.len();
            bad[place] = b"0123456789-.e\",[]{}nul"[i % 22];
            let bad = with_manifest(&good, &bad);
            if let Ok(p) = parse(&bad) {
                let small = p.width as u64 * p.height as u64 <= 1 << 18;
                if i % 40 == 0 && small && p.shots.first().is_some_and(|s| !s.is_empty()) {
                    let scene = crate::comp::Scene { scale: 0.1, ..crate::comp::Scene::new(&p, &p.shots[0], 1) };
                    let _ = crate::comp::picture(&scene);
                }
            }
        }
        // Circles, sockets and nodes that do not exist.
        for (from, to) in [
            ("\"links\":[", "\"links\":[[2,2,0],[5,2,0],[2,5,0],[1,2,900],[4000000000,1,0],"),
            ("\"kind\":\"mix\"", "\"kind\":\"unheard_of\""),
            ("{\"group\":4}", "{\"group\":77}"),
            ("\"look\":1", "\"look\":9"),
            ("\"pictures\":[0,0]", "\"pictures\":[0,8]"),
        ] {
            assert!(text.contains(from), "{from}");
            let bad = with_manifest(&good, text.replace(from, to).as_bytes());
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

    /// Uses everything version 4 has.
    fn with_film() -> Project {
        let mut p = project();
        let clip = Arc::new(Clip::new("music.flac", vec![4; 90]));
        let voice = Arc::new(Clip::new("voice.wav", vec![5; 40]));
        let still = Arc::new(File::new("still.png", vec![6; 30]));
        let mut movie = Movie::new("m.mp4".into(), "/somewhere/m.mp4".into(), (320, 240), 29.97, 3.5);
        (movie.alpha, movie.sound) = (true, Some(voice));
        let movie = Arc::new(movie);
        let sound = p.add_media(film::Source::Sound(clip.clone()));
        p.add_media(film::Source::Movie(movie.clone()));
        p.add_media(film::Source::Picture(Arc::new(File::new("unused.png", vec![7; 20]))));
        let c = p.film_mut();
        c.name = "First".into();
        c.add_track(true);
        c.audio[0].sound.volume = 0.7;
        c.audio[0].locked = true;
        c.markers =
            vec![Marker { frame: 3, name: "Beat".into(), tag: 2 }, Marker { frame: 9, name: String::new(), tag: 0 }];
        c.marks = Some((1, 30));
        let first = c.video[0].strips[0].id;
        let s = c.strip_mut(first).unwrap();
        s.view.add_key(0, Pose { x: 3.0, y: 4.0, zoom: 2.0, turn: 5.0 });
        s.view.add_key(2, Pose::default());
        (s.fade, s.silent, s.paper, s.blend, s.tag) = ([2, 1], true, false, BlendMode::Multiply, 4);
        s.link = Some(77);
        let title = Title { text: "The End\n→".into(), size: 0.2, ..Title::default() };
        let mut t = film::Strip::new(film::Source::Title(Arc::new(title)), 5, 20);
        t.opacity.add_key(3, 0.5);
        let mut m = film::Strip::new(film::Source::Movie(movie), 25, 30);
        (m.from, m.speed, m.dissolve, m.name, m.on) = (12.5, -0.5, 8, "Mine".into(), false);
        let mut a = film::Strip::new(sound, 0, 40);
        a.volume.add_key(1, 0.25);
        a.link = Some(77);
        let still = film::Strip::new(film::Source::Picture(still), 60, 10);
        let at = [film::Place::video(1), film::Place::video(1), film::Place::audio(0), film::Place::video(1)];
        c.audio[0].locked = false;
        c.place(at.into_iter().zip([t, m, a, still]).collect(), false);
        c.audio[0].locked = true;
        let copy = c.duplicate("Second");
        p.cuts.push(Arc::new(copy));
        p.cut = 1;
        p
    }

    #[test]
    fn the_edited_film_is_kept() {
        let p = with_film();
        let q = parse(&bytes(&p, "v4b")).unwrap();
        assert_eq!((q.cuts.len(), q.cut, q.media.len()), (2, 1, 3));
        for (a, b) in p.cuts.iter().zip(&q.cuts) {
            assert_eq!((&a.name, &a.markers, a.marks), (&b.name, &b.markers, b.marks));
            for ((i, t), (j, u)) in a.tracks().zip(b.tracks()) {
                assert_eq!((i, &t.name, t.on, t.locked), (j, &u.name, u.on, u.locked));
                assert_eq!(t.strips.len(), u.strips.len());
                for (s, t) in t.strips.iter().zip(&u.strips) {
                    assert_eq!(s.title(&p), t.title(&q));
                    assert_eq!((s.start, s.len, s.from, s.speed), (t.start, t.len, t.from, t.speed));
                    assert_eq!((&s.view, &s.opacity, &s.volume), (&t.view, &t.opacity, &t.volume));
                    assert_eq!((s.whole, s.on, s.tag, s.blend, s.paper), (t.whole, t.on, t.tag, t.blend, t.paper));
                    assert_eq!((s.silent, s.fade, s.dissolve), (t.silent, t.fade, t.dissolve));
                    assert_eq!((&s.name, s.link.is_some()), (&t.name, t.link.is_some()));
                }
            }
        }
        let c = &q.cuts[0];
        let first = &c.video[0].strips[0];
        assert_eq!(first.link, c.audio[0].strips[0].link, "still linked");
        assert_eq!(first.source, film::Source::Shot(q.shots[0].id));
        let movies = q.movies();
        assert_eq!((movies.len(), movies[0].width, movies[0].fps, movies[0].alpha), (1, 320, 29.97, true));
        assert_eq!(movies[0].path, Path::new("/somewhere/m.mp4"));
        assert_eq!(movies[0].sound.as_ref().unwrap().inside(), Some(&[5; 40][..]));
        assert_eq!(q.media[0], c.audio[0].strips[0].source, "stored once");
        // Its sound is a copy that only older versions made. It stays until the
        // movie is there again. Of others there is none in the file.
        let mut now = p.clone();
        let mut m = Movie::new("n.mp4".into(), "/somewhere/n.mp4".into(), (320, 240), 24.0, 3.5);
        m.sound = Some(Arc::new(Clip::of_movie(&m.path)));
        now.media = vec![film::Source::Movie(Arc::new(m))];
        now.cuts.clear();
        let file = bytes(&now, "n");
        assert!(!manifest(&file).contains("\"clips\""));
        assert!(parse(&file).unwrap().movies()[0].sound.as_ref().is_some_and(|s| s.is_of_movie()));
        // Movies are found beside the project when they are gone from their place.
        let dir = std::env::temp_dir().join(format!("anima-near-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("m.mp4"), b"x").unwrap();
        save(&p, &dir.join("p.anima")).unwrap();
        assert_eq!(load(&dir.join("p.anima")).unwrap().movies()[0].path, dir.join("m.mp4"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A film with something in every place that the mixer has.
    fn with_mixer() -> Project {
        use crate::film::{Channel, Feed};
        let mut p = with_film();
        p.cuts.truncate(1);
        p.cut = 0;
        let c = p.film_mut();
        c.add_track(false);
        let [speech, room] = [c.add_group("Dialogue"), c.add_reverb()];
        let (voice, music) = (c.audio[0].id, c.audio[1].id);
        c.audio[0].sound = Channel { volume: 0.7, to: Some(speech), ..Default::default() };
        c.audio[0].sound.sends = vec![Feed { to: room, amount: 0.25 }];
        let mut duck = Effect::new(effects::Kind::Compressor);
        duck.set("amount", 14.0);
        (duck.listens, duck.on) = (Some(speech), false);
        let mut other = duck.copy();
        other.listens = Some(voice);
        c.channel_mut(music).unwrap().effects = vec![Effect::new(effects::Kind::Eq), duck, other];
        c.video[0].sound = Channel { volume: 1.5, pan: -0.5, mute: true, solo: true, ..Default::default() };
        c.channel_mut(speech).unwrap().sends = vec![Feed { to: room, amount: 1.0 }];
        c.channel_mut(speech).unwrap().volume = 0.9;
        c.master.volume = 0.8;
        c.master.effects = vec![Effect::new(effects::Kind::Limiter)];
        p
    }

    #[test]
    fn the_mixer_is_kept() {
        let p = with_mixer();
        let file = bytes(&p, "mixer");
        assert_eq!(start(&file).version, 15, "older versions would lose it");
        let q = parse(&file).unwrap();
        let (a, b) = (p.film(), q.film());
        // Everything has other ids now.
        let ids = |c: &Cut| -> Vec<u64> {
            c.tracks().map(|(_, t)| t.id).chain(c.groups.iter().map(|g| g.id)).chain([film::MASTER]).collect()
        };
        let place = |c: &Cut, id: u64| ids(c).iter().position(|o| *o == id);
        assert_eq!(ids(&a).len(), ids(&b).len());
        for (i, j) in ids(&a).into_iter().zip(ids(&b)) {
            let (x, y) = (a.channel(i).unwrap(), b.channel(j).unwrap());
            assert_eq!(a.channel_name(i), b.channel_name(j));
            assert_eq!((x.volume, x.pan, x.mute, x.solo), (y.volume, y.pan, y.mute, y.solo));
            assert_eq!(x.to.map(|t| place(&a, t)), y.to.map(|t| place(&b, t)));
            let sends = |c: &Cut, m: &Mixed| m.sends.iter().map(|s| (place(c, s.to), s.amount)).collect::<Vec<_>>();
            assert_eq!(sends(&a, x), sends(&b, y));
            assert_eq!(x.effects.len(), y.effects.len());
            for (e, f) in x.effects.iter().zip(&y.effects) {
                assert_eq!((e.kind, e.on, e.values), (f.kind, f.on, f.values));
                assert_eq!(e.listens.map(|t| place(&a, t)), f.listens.map(|t| place(&b, t)));
            }
        }
        // Who does not use it can go on with an older version.
        assert_eq!(start(&bytes(&with_film(), "plain")).version, 11);
    }

    #[test]
    fn a_mixer_with_too_much_in_it_still_opens() {
        let mut p = with_film();
        let c = p.film_mut();
        let groups: Vec<u64> = (0..300).map(|i| c.add_group(&format!("Group {i}"))).collect();
        for id in &groups {
            let channel = c.channel_mut(*id).unwrap();
            groups.iter().for_each(|to| channel.send(*to, Some(1.0)));
            channel.effects = (0..80).map(|_| Effect::new(effects::Kind::Delay)).collect();
        }
        let start = std::time::Instant::now();
        let p = parse(&bytes(&p, "much")).unwrap();
        let c = p.film();
        assert_eq!(c.groups.len(), film::mixer::MAX_GROUPS);
        assert_eq!(c.groups.iter().map(|g| g.channel.effects.len()).sum::<usize>(), MAX_ALL_EFFECTS);
        let sends = |id: &u64| c.channel(*id).map_or(0, |c| c.sends.len());
        assert!(c.groups.iter().all(|g| g.channel.sends.iter().all(|s| sends(&s.to) == 0)), "none goes on");
        crate::sound::Mix::film(&p, &c);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn damaged_films_never_break_the_rules() {
        let whole = [bytes(&with_film(), "v4c"), bytes(&with_mixer(), "v15c")];
        whole.iter().for_each(|good| damage_film(good));
    }

    fn damage_film(good: &[u8]) {
        let text = manifest(good);
        let mut opened = 0;
        for i in 0..6000usize {
            let mut bad = text.clone().into_bytes();
            let place = i.wrapping_mul(7919) % bad.len();
            bad[place] = b"0123456789-.e\",[]{}nul"[i % 22];
            let bad = with_manifest(good, &bad);
            let Ok(p) = parse(&bad) else { continue };
            opened += 1;
            for c in &p.cuts {
                assert!(!c.video.is_empty() && p.cut < p.cuts.len());
                for (_, t) in c.tracks() {
                    assert!(t.strips.windows(2).all(|w| w[0].end() <= w[1].start));
                    assert!(t.strips.iter().all(|s| s.len > 0 && s.from.is_finite() && s.speed.is_finite()));
                }
            }
            if i % 60 == 0 && p.width as u64 * p.height as u64 <= 1 << 18 {
                let m = film::Moment { scale: 0.1, ..film::Moment::new(&p, &p.film(), 8) }.picture();
                assert!(m.is_some());
                crate::sound::Mix::film(&p, &p.film());
            }
        }
        assert!(opened > 1000, "{opened}");
    }
}
