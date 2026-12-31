//! The film: which clips it has, and changes to them.

use super::*;
use crate::camera::Pose;
use crate::film::{Align, Channel, Edge, Group, Marker, Place, Strip, Title, Track, Trim};
use crate::keyed::{Ease, Key, Keyed};
use crate::sound::effects::Effect;
use std::sync::Arc;

pub fn tools() -> Vec<Tool> {
    let title = json!({
        "type": "object",
        "properties": {
            "text": { "type": "string", "description": "Can have several lines" },
            "size": { "type": "number", "description": "Height of the letters in percent of the picture height, 10 is usual" },
            "colour": { "type": "string", "description": "Such as #ffffff" },
            "background": { "type": ["string", "null"], "description": "Fills the picture behind the text with this colour, for a title card" },
            "shadow": { "type": "boolean" },
            "align": { "type": "string", "enum": ALIGN },
            "x": { "type": "number", "description": "Where the text is, in percent of the width: 0 left, 50 middle, 100 right. With align it is its left end, middle or right end" },
            "y": { "type": "number", "description": "Middle of the text in percent of the height: 0 top, 50 middle, 100 bottom" },
        },
        "additionalProperties": false,
    });
    let view = |about: &str| {
        json!({
            "type": "object",
            "description": about,
            "properties": {
                "zoom": { "type": "number", "description": "In percent. 100 shows all of the picture, 200 half of its width" },
                "x": { "type": "number", "description": "Centre of the part that is shown, in percent of the picture width from its middle: -50 is the left edge" },
                "y": { "type": "number", "description": "The same in percent of the height: -50 is the top edge" },
                "turn": { "type": "number", "description": "In degrees, clockwise" },
            },
            "additionalProperties": false,
        })
    };
    let how = json!({
        "name": { "type": "string" },
        "speed": { "type": "number", "description": "In percent. 100 is usual, 200 twice as fast, below 0 backwards, 0 stands still" },
        "opacity": { "type": "number", "description": "In percent" },
        "volume": { "type": "number", "description": "In percent, 100 is as recorded, 400 the most" },
        "fade_in": { "type": "integer", "description": "Frames" },
        "fade_out": { "type": "integer", "description": "Frames" },
        "dissolve": { "type": "integer", "description": "Frames of dissolve from the clip right before it. 0 for none" },
        "view": view("Which part of the picture is shown, to punch in or to show a detail. This stays the same for the whole clip"),
        "view_end": view("If this is given as well, the picture moves from view to view_end over the length of the clip, such as for a slow push in"),
        "blend": { "type": "string", "enum": blend_names() },
        "colour": { "type": "string", "enum": TAG_NAMES, "description": "Colour label" },
        "enabled": { "type": "boolean", "description": "false: it stays there, but is not seen or heard" },
    });
    let with = |first: Value| {
        let mut all = first;
        let to = all.as_object_mut().expect("an object");
        how.as_object().expect("an object").iter().for_each(|(k, v)| _ = to.insert(k.clone(), v.clone()));
        all
    };
    vec![
        Tool {
            name: "get_film",
            title: "Look at the film",
            about: "The edit of the film: its tracks with all clips, where each begins, how long it is and what it \
                    shows, and the markers. Picture tracks are V1, V2 and so on, what is on a higher one covers those \
                    below. Sound tracks are A1, A2 and so on. Volume and pan are in percent. How tracks are mixed is \
                    only for looking at.",
            kind: Kind::Looks,
            takes: json!({
                "from": { "type": "integer", "description": "Only clips that are seen from this frame on" },
                "to": { "type": "integer", "description": "Only clips that are seen up to this frame" },
                "version": { "type": "string", "description": "Name of another version of the film. The current one if left out" },
            }),
            needs: &[],
        },
        Tool {
            name: "add_clips",
            title: "Add clips to the film",
            about: "Puts shots, titles, or files with sound, movies or pictures into the film. The file can also be \
                    another Anima project, such as one of the scenes of a longer film. It is only linked: the film \
                    shows what is in that file, also after it was changed, and never changes it. For an animatic, give \
                    all shots in their order: clips without \"at\" come one after the other at the end. Clips without \
                    a track go on the lowest one that is free there, so nothing is covered. This changes the film \
                    only. To change a drawing or a shot use the other actions.",
            kind: Kind::Changes,
            takes: json!({
                "clips": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": with(json!({
                            "shot": { "type": "string", "description": "Id or name of a shot. Give exactly one of shot, title and file" },
                            "title": title,
                            "file": { "type": "string", "description": "Full path of a sound, movie, picture or .anima file on the user's computer" },
                            "at": { "type": "integer", "description": "Frame of the film where it begins" },
                            "track": { "type": "string", "description": "Such as V1 or A2. The next new one is made if needed" },
                            "length": { "type": "integer", "description": "Frames. All there is of the source if left out, and then the clip of a shot or of another project gets longer and shorter with it. Three seconds for titles and pictures" },
                            "source_start": { "type": "integer", "description": "First frame of the source that is used. 1 if left out" },
                        })),
                        "additionalProperties": false,
                    },
                },
                "make_room": { "type": "boolean", "description": "What is at that place moves back instead of being in the way" },
                "overwrite": { "type": "boolean", "description": "What is at that place is written over" },
            }),
            needs: &["clips"],
        },
        Tool {
            name: "change_clips",
            title: "Change clips of the film",
            about: "Moves, trims, splits or restyles clips. Only say what changes. Linked clips, such as a picture \
                    and its sound, are moved and trimmed together. With ripple, what comes after a clip moves along \
                    when it gets longer or shorter. Without it a clip can only get as long as there is room. The \
                    answer says how the clips are now, which can differ from what was asked if there was not enough \
                    of the source or no room.",
            kind: Kind::Changes,
            takes: json!({
                "clips": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": with(json!({
                            "clip": { "type": "string", "description": "Id, such as c12" },
                            "at": { "type": "integer", "description": "Moves it so that it begins at this frame of the film" },
                            "track": { "type": "string", "description": "Moves it to this track, such as V2" },
                            "trim_start": { "type": "integer", "description": "Takes this many frames off its start. Below 0 gives frames back" },
                            "length": { "type": "integer", "description": "New length in frames, by moving its end" },
                            "source_start": { "type": "integer", "description": "Shows another part of the source, from this frame of it on, in the same place" },
                            "split_at": { "type": "array", "items": { "type": "integer" }, "description": "Cuts it in pieces at these frames of the film. Each is the first frame of a new piece" },
                            "title": title,
                        })),
                        "required": ["clip"],
                        "additionalProperties": false,
                    },
                },
                "ripple": { "type": "boolean", "description": "What comes after moves along. false if left out" },
                "overwrite": { "type": "boolean", "description": "Clips that are moved may write over others" },
            }),
            needs: &["clips"],
        },
        Tool {
            name: "set_markers",
            title: "Set markers in the film",
            about:
                "Adds, renames or removes markers on the time ruler of the film, for notes such as \"music starts\" \
                    or \"too slow\". There is one per frame: a new one takes the place of the old one.",
            kind: Kind::Changes,
            takes: json!({
                "add": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "frame": { "type": "integer" },
                            "name": { "type": "string" },
                            "colour": { "type": "string", "enum": TAG_NAMES },
                        },
                        "required": ["frame"],
                        "additionalProperties": false,
                    },
                },
                "remove": { "type": "array", "items": { "type": "integer" }, "description": "Frames of the markers to remove" },
            }),
            needs: &[],
        },
        Tool {
            name: "film_version",
            title: "Versions of the film",
            about: "The film can have several versions with the same shots. Make a copy before a larger change to the \
                    edit, so that the user can compare. switch: works on another version from now on. copy: \
                    duplicates the current one and goes on with the copy. from_shots: a new one with all shots in \
                    their order. empty: a new one without clips. rename: gives the current one another name.",
            kind: Kind::Changes,
            takes: json!({
                "action": { "type": "string", "enum": ["switch", "copy", "from_shots", "empty", "rename"] },
                "name": { "type": "string", "description": "Name of the one to switch to, or the new name" },
            }),
            needs: &["action"],
        },
    ]
}

const ALIGN: [&str; 3] = ["left", "centre", "right"];

// ---- Looking -------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetFilm {
    from: Option<Frame>,
    to: Option<Frame>,
    version: Option<String>,
}

fn find_version(p: &Project, name: &str) -> Result<usize, String> {
    by_name(p.cuts.iter().map(|c| c.name.as_str()), name, "version of the film")
}

pub fn get(p: &Project, a: GetFilm) -> Result<Value, String> {
    let cut = match a.version {
        Some(v) if !p.cuts.is_empty() => p.cuts[find_version(p, &v)?].clone(),
        _ => p.film(),
    };
    let span = a.from.map_or(0, |f| f.0)..=a.to.map_or(u32::MAX, |f| f.0);
    let mut room = MOST;
    let mut left = 0;
    let mut tracks = Vec::new();
    // From top to bottom, as on the screen.
    let order = (0..cut.video.len()).rev().map(Place::video).chain((0..cut.audio.len()).map(Place::audio));
    for at in order {
        let t = cut.track(at);
        let seen: Vec<&Arc<Strip>> =
            t.strips.iter().filter(|s| s.start <= *span.end() && s.end() > *span.start()).collect();
        left += seen.len().saturating_sub(room);
        let clips: Vec<Value> = seen.iter().take(room).map(|s| clip(p, &cut, s)).collect();
        room -= clips.len();
        let mut v = json!({ "name": t.name, "clips": clips });
        for (name, on) in [(if at.video { "hidden" } else { "muted" }, !t.on), ("locked", t.locked), ("solo", t.solo)] {
            if on {
                v[name] = json!(true);
            }
        }
        mixed(&mut v, &cut, &t.sound);
        tracks.push(v);
    }
    let mut out = json!({
        "version": cut.name,
        "frames": cut.len(),
        "seconds": seconds(cut.len(), p.fps),
        "tracks": tracks,
        "markers": cut.markers.iter().map(marker).collect::<Vec<_>>(),
    });
    if !cut.groups.is_empty() {
        let group = |g: &Group| {
            let mut v = json!({ "name": g.name });
            for (name, on) in [("muted", g.channel.mute), ("solo", g.channel.solo)] {
                if on {
                    v[name] = json!(true);
                }
            }
            mixed(&mut v, &cut, &g.channel);
            v
        };
        out["sound_groups"] = cut.groups.iter().map(group).collect();
    }
    let mut master = json!({});
    mixed(&mut master, &cut, &cut.master);
    if master != json!({}) {
        out["master"] = master;
    }
    if let Some((a, b)) = cut.marks {
        (out["plays_from"], out["plays_to"]) = (json!(a + 1), json!(b + 1));
    }
    if left > 0 {
        out["left_out"] = json!(format!("{left} more clips. Ask for part of the frames"));
    }
    Ok(out)
}

/// What the mixer does with a track, a group or everything. Only what is not
/// as usual.
fn mixed(v: &mut Value, cut: &Cut, c: &Channel) {
    let name = |id: u64| cut.group(id).map(|g| json!(g.name));
    if c.volume != 1.0 {
        v["volume"] = json!(percent(c.volume));
    }
    if c.pan != 0.0 {
        v["pan"] = json!(percent(c.pan));
    }
    if let Some(to) = c.to.and_then(name) {
        v["goes_to_group"] = to;
    }
    if !c.sends.is_empty() {
        v["also_sent_to"] = c.sends.iter().filter_map(|s| name(s.to)).collect();
    }
    if !c.effects.is_empty() {
        let effect = |e: &Effect| {
            let more = e.preset().map_or(String::new(), |p| format!(", {}", p.name));
            json!(format!("{}{more}{}", e.kind.label(), if e.on { "" } else { " (off)" }))
        };
        v["effects"] = c.effects.iter().map(effect).collect();
    }
}

fn marker(m: &Marker) -> Value {
    let mut v = json!({ "frame": m.frame + 1, "name": m.name });
    if m.tag != 0 {
        v["colour"] = json!(colour_name(m.tag));
    }
    v
}

/// What is said about a clip. What is as usual is left out.
fn clip(p: &Project, cut: &Cut, s: &Strip) -> Value {
    let (kind, of) = match &s.source {
        Source::Shot(id) => ("shot", Some(format!("s{id}"))),
        Source::Sound(_) => ("sound", None),
        Source::Picture(_) => ("picture", None),
        Source::Movie(_) => ("movie", None),
        Source::Linked(_) | Source::Part(_) => ("scene", None),
        Source::Title(_) => ("title", None),
    };
    let mut v =
        json!({ "id": format!("c{}", s.id), "name": s.title(p), "kind": kind, "at": s.start + 1, "length": s.len });
    if let Some(of) = of {
        v["shot"] = json!(of);
    }
    if let Source::Title(t) = &s.source {
        v["text"] = json!(t.text);
    }
    if let Source::Sound(c) = &s.source {
        if let (Some(path), Some(_)) = (c.path(), c.lost()) {
            v["file_not_found"] = json!(path);
        }
    }
    if let Source::Part(o) = &s.source {
        v["shot_of_scene"] = json!(o.which.name);
    }
    if let Some(l) = s.source.scene() {
        v["file"] = json!(l.path);
        if let Some(why) = l.trouble() {
            v["not_up_to_date"] = json!(why);
        }
    }
    let first = s.source_frame(0);
    if first > 0 && !s.whole {
        v["source_start"] = json!(first + 1);
    }
    if s.speed != 1.0 {
        v["speed"] = json!((s.speed * 1000.0).round() / 10.0);
    }
    if !s.on {
        v["enabled"] = json!(false);
    }
    if let Some(l) = s.link {
        let with = cut.strips().filter(|(_, o)| o.link == Some(l) && o.id != s.id);
        v["linked_to"] = with.map(|(_, o)| json!(format!("c{}", o.id))).collect();
    }
    for (name, k) in [("opacity", &s.opacity), ("volume", &s.volume)] {
        if k.is_keyed() {
            v[name] = json!("changes over time");
        } else if k.value != 1.0 {
            v[name] = json!(percent(k.value));
        }
    }
    let told = |c: Pose| {
        json!({
            "zoom": percent(c.zoom),
            "x": percent(c.x / p.width as f32),
            "y": percent(c.y / p.height as f32),
            "turn": c.turn,
        })
    };
    if s.view.is_keyed() {
        (v["view"], v["view_end"]) = (told(s.view.at(0)), told(s.view.at(s.len as i32 - 1)));
    } else if s.view.value != Pose::default() {
        v["view"] = told(s.view.value);
    }
    if s.blend != BlendMode::Normal {
        v["blend"] = json!(s.blend.label());
    }
    if s.tag != 0 {
        v["colour"] = json!(colour_name(s.tag));
    }
    for (name, n) in [("fade_in", s.fade[0]), ("fade_out", s.fade[1])] {
        if n > 0 {
            v[name] = json!(n);
        }
    }
    if let Some((_, len)) = cut.find(s.id).and_then(|(at, i)| cut.track(at).dissolve(i)) {
        v["dissolve"] = json!(len);
    }
    v
}

// ---- Changing ------------------------------------------------------------------

/// Changes the film, which from now on is an edit of its own.
fn edit<R>(p: &mut Project, f: impl FnOnce(&Project, &mut Cut) -> Result<R, String>) -> Result<R, String> {
    let mut cut = p.film_mut().clone();
    let r = f(p, &mut cut)?;
    *p.film_mut() = cut;
    Ok(r)
}

/// The files that have to be read before an action can be carried out.
pub fn files_in(tool: &str, args: &Value) -> Vec<String> {
    let clips = args["clips"].as_array().filter(|_| tool == "add_clips");
    clips.into_iter().flatten().filter_map(|c| c["file"].as_str()).map(str::to_owned).collect()
}

/// A track by its name. New ones can be made, but not hundreds.
fn track(cut: &mut Cut, name: &str) -> Result<Place, String> {
    if let Some((at, _)) = cut.tracks().find(|(_, t)| t.name.eq_ignore_ascii_case(name.trim())) {
        return Ok(at);
    }
    let video = match name.trim().chars().next().map(|c| c.to_ascii_uppercase()) {
        Some('V') => true,
        Some('A') => false,
        _ => return Err(format!("There is no track {name}. They are called V1, V2, … and A1, A2, …")),
    };
    let have = if video { cut.video.len() } else { cut.audio.len() };
    match name.trim()[1..].parse::<usize>() {
        Ok(n) if n > have && n <= have + 8 => {
            (have..n).for_each(|_| cut.add_track(video));
            Ok(Place { video, track: n - 1 })
        }
        _ => Err(format!("There is no track {name}, and it would not be the next one")),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TitleChange {
    text: Option<String>,
    size: Option<f32>,
    colour: Option<String>,
    background: Option<Option<String>>,
    shadow: Option<bool>,
    align: Option<String>,
    x: Option<f32>,
    y: Option<f32>,
}

impl TitleChange {
    fn apply(self, t: &mut Title) -> Result<(), String> {
        t.text = self.text.unwrap_or_else(|| t.text.clone());
        t.size = self.size.map_or(t.size, |s| s / 100.0);
        t.colour = self.colour.map_or(Ok(t.colour), |c| from_hex(&c))?;
        if let Some(b) = self.background {
            t.card = b.map(|c| from_hex(&c)).transpose()?;
        }
        t.shadow = self.shadow.unwrap_or(t.shadow);
        if let Some(a) = self.align {
            let all = [Align::Left, Align::Centre, Align::Right];
            t.align = by_name(ALIGN.into_iter(), &a, "way to align").map(|i| all[i])?;
        }
        t.x = self.x.map_or(t.x, |v| v / 100.0);
        t.y = self.y.map_or(t.y, |v| v / 100.0);
        *t = t.clone().sane();
        Ok(())
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct View {
    zoom: Option<f32>,
    x: Option<f32>,
    y: Option<f32>,
    turn: Option<f32>,
}

impl View {
    fn pose(self, p: &Project, from: Pose) -> Pose {
        let part = |v: Option<f32>, size: u32, old: f32| v.map_or(old, |v| v / 100.0 * size as f32);
        Pose {
            x: part(self.x, p.width, from.x),
            y: part(self.y, p.height, from.y),
            zoom: self.zoom.map_or(from.zoom, |z| z / 100.0),
            turn: self.turn.unwrap_or(from.turn),
        }
        .sane()
    }
}

/// What can be said about new clips and those that are there.
macro_rules! clip_struct {
    ($name:ident { $($more:tt)* }) => {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct $name {
            $($more)*
            name: Option<String>,
            speed: Option<f64>,
            opacity: Option<f32>,
            volume: Option<f32>,
            fade_in: Option<u32>,
            fade_out: Option<u32>,
            dissolve: Option<u32>,
            view: Option<View>,
            view_end: Option<View>,
            blend: Option<String>,
            colour: Option<String>,
            enabled: Option<bool>,
            title: Option<TitleChange>,
            track: Option<String>,
            at: Option<Frame>,
            length: Option<Length>,
            source_start: Option<Frame>,
        }

        impl $name {
            /// How a clip looks and sounds.
            fn style(&self, p: &Project, s: &mut Strip) -> Result<(), String> {
                if let Some(n) = &self.name {
                    s.name = clean(n);
                }
                if let Some(o) = self.opacity {
                    s.opacity = Keyed::new(part(o, 100.0, "the opacity")?);
                }
                if let Some(v) = self.volume {
                    s.volume = Keyed::new(part(v, Track::MAX_VOLUME * 100.0, "the volume")?);
                }
                for (i, f) in [self.fade_in, self.fade_out].into_iter().enumerate() {
                    s.fade[i] = f.map_or(s.fade[i], |f| f.min(s.len));
                }
                s.dissolve = self.dissolve.map_or(s.dissolve, |d| d.min(MAX_FRAME));
                s.blend = self.blend.as_deref().map_or(Ok(s.blend), blend)?;
                s.tag = self.colour.as_deref().map_or(Ok(s.tag), colour)?;
                s.on = self.enabled.unwrap_or(s.on);
                if self.view.is_some() || self.view_end.is_some() {
                    let from = s.view.at(0);
                    let from = self.view.map_or(from, |v| v.pose(p, from));
                    s.view = match self.view_end {
                        Some(end) if s.len > 1 => {
                            let key = |frame, value| Key { frame, value, ease: Ease::Smooth };
                            Keyed::with_keys(from, vec![key(0, from), key(s.len as i32 - 1, end.pose(p, from))])
                        }
                        _ => Keyed::new(from),
                    };
                }
                Ok(())
            }
        }
    };
}

clip_struct!(NewClip {
    shot: Option<String>,
    file: Option<String>,
});
clip_struct!(ClipChange {
    clip: String,
    trim_start: Option<i64>,
    split_at: Option<Vec<Frame>>,
});

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddClips {
    clips: Vec<NewClip>,
    #[serde(default)]
    make_room: bool,
    #[serde(default)]
    overwrite: bool,
}

/// The first clip on a track that is in the way.
fn in_the_way<'a>(t: &'a Track, s: &Strip, but: &[u64]) -> Option<&'a Arc<Strip>> {
    t.strips.iter().find(|o| o.start < s.end() && o.end() > s.start && !but.contains(&o.id))
}

pub fn add(p: &mut Project, a: AddClips, files: &HashMap<String, Source>) -> Result<Done, String> {
    if a.clips.is_empty() {
        return Err("Say which clips to add".into());
    }
    let mut sources = Vec::new();
    for c in &a.clips {
        let source = match (&c.shot, &c.title, &c.file) {
            (Some(s), None, None) => Source::Shot(p.shots[find_shot(p, s)?].id),
            (None, Some(_), None) => Source::Title(Arc::default()),
            (None, None, Some(f)) => {
                let read = files.get(f).ok_or_else(|| format!("{f} has not been read"))?.clone();
                p.film_mut();
                p.add_media(read)
            }
            _ => return Err("Give exactly one of shot, title and file for each clip".into()),
        };
        sources.push(source);
    }
    let n = a.clips.len();
    let list = edit(p, |p, cut| {
        let mut ids = Vec::new();
        // Where the last one ended, for pictures and for sounds.
        let mut ends = [cut.len(); 2];
        for (mut c, source) in a.clips.into_iter().zip(sources) {
            let sound = matches!(source, Source::Sound(_));
            let mut s = Strip::all_of(p, &source);
            if let Some(t) = c.title.take() {
                let (font, style) = crate::film::fonts::first_choice();
                let mut title = Title { font, style, shadow: true, ..Title::default() };
                t.apply(&mut title)?;
                if title.text.trim().is_empty() {
                    return Err("A title needs a text".into());
                }
                s.source = Source::Title(Arc::new(title));
            }
            if let Some(f) = c.source_start {
                (s.from, s.whole) = (f.0 as f64, false);
                let have = s.available(p).map_or(f64::MAX, |r| r.end) - s.from;
                if have < 1.0 {
                    return Err(format!("“{}” does not have {} frames", s.title(p), f.0 + 1));
                }
                s.len = s.len.min(have.min(MAX_FRAME as f64) as u32);
            }
            if let Some(v) = c.speed {
                s.run_at(speed(v)?);
            }
            if let Some(l) = c.length {
                (s.len, s.whole) = (l.0, s.whole && l.0 == s.len);
                if !s.holds() {
                    let have = s.available(p).map_or(f64::MAX, |r| (r.end - s.from) / s.speed.abs().max(1e-6));
                    s.len = s.len.min(have.clamp(1.0, MAX_FRAME as f64) as u32);
                }
            }
            c.style(p, &mut s)?;
            s.start = c.at.map_or(ends[sound as usize], |f| f.0);
            if s.end() > MAX_FRAME {
                return Err("The film would be too long".into());
            }
            let at = match &c.track {
                Some(t) => track(cut, t)?,
                None if a.make_room && c.at.is_some() => Place { video: !sound, track: 0 },
                None if sound => Place::audio(cut.free_audio(&s.range(), 0)),
                None => Place::video(cut.free_video(&s.range())),
            };
            if at.video == sound {
                return Err(match sound {
                    true => "Sound goes on tracks A1, A2, …".into(),
                    false => "Pictures go on tracks V1, V2, …".to_string(),
                });
            }
            let tracks = if at.video { &cut.video } else { &cut.audio };
            if let Some(t) = tracks.get(at.track) {
                if t.locked {
                    return Err(format!("Track {} is locked", t.name));
                }
                if let Some(o) = in_the_way(t, &s, &[]).filter(|_| !a.make_room && !a.overwrite) {
                    let (name, from, to) = (o.title(p), o.start + 1, o.end());
                    return Err(format!(
                        "“{name}” is on {} from frame {from} to {to}. Leave out the track to go above it, or use \
                         make_room or overwrite",
                        t.name
                    ));
                }
            }
            ends[sound as usize] = s.end();
            ids.push(s.id);
            cut.place(vec![(at, s)], a.make_room);
        }
        Ok(ids.iter().filter_map(|id| cut.strip(*id)).map(|s| clip_on(p, cut, s)).collect::<Vec<_>>())
    })?;
    let film = p.film();
    let label = match (n, list.first().and_then(|c| c["name"].as_str())) {
        (1, Some(name)) => format!("Add “{name}”"),
        _ => format!("Add {}", count(n, "clip")),
    };
    let mut value = json!({ "version": film.name, "film_frames": film.len() });
    put_list(&mut value, "added", list, "get_film lists them");
    Ok(Done { value, label })
}

/// A clip with its track.
fn clip_on(p: &Project, cut: &Cut, s: &Strip) -> Value {
    let mut v = clip(p, cut, s);
    if let Some((at, _)) = cut.find(s.id) {
        v["track"] = json!(cut.track(at).name);
    }
    v
}

fn speed(v: f64) -> Result<f64, String> {
    let most = Strip::MAX_SPEED * 100.0;
    match v {
        v if v == 0.0 || (1.0..=most).contains(&v.abs()) => Ok(v / 100.0),
        _ => Err(format!("{v} is not possible for the speed. It is in percent, from 1 to {most}, or 0 to stand still")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeClips {
    clips: Vec<ClipChange>,
    #[serde(default)]
    ripple: bool,
    #[serde(default)]
    overwrite: bool,
}

pub fn change(p: &mut Project, a: ChangeClips) -> Result<Done, String> {
    if a.clips.is_empty() {
        return Err("Say which clips to change".into());
    }
    let n = a.clips.len();
    let list = edit(p, |p, cut| {
        let mut ids = Vec::new();
        for c in a.clips {
            let id = find_clip(cut, &c.clip)?;
            if !cut.is_free(id) {
                return Err(format!("The clip {} is on a locked track", c.clip));
            }
            c.change(p, cut, id, a.ripple, a.overwrite, &mut ids)?;
        }
        Ok(ids.iter().filter_map(|id| cut.strip(*id)).map(|s| clip_on(p, cut, s)).collect::<Vec<_>>())
    })?;
    let label = match (n, list.first().and_then(|c| c["name"].as_str())) {
        (1, Some(name)) => format!("Change “{name}”"),
        _ => format!("Change {}", count(n, "clip")),
    };
    let mut value = json!({ "film_frames": p.film().len() });
    put_list(&mut value, "changed", list, "get_film lists them");
    Ok(Done { value, label })
}

impl ClipChange {
    fn change(
        mut self,
        p: &Project,
        cut: &mut Cut,
        id: u64,
        ripple: bool,
        overwrite: bool,
        ids: &mut Vec<u64>,
    ) -> Result<(), String> {
        let trim = if ripple { Trim::Ripple } else { Trim::Plain };
        let now = |cut: &Cut| cut.strip(id).cloned().ok_or("The clip is gone");
        if let Some(t) = self.title.take() {
            let s = cut.strip_mut(id).expect("just found");
            let Source::Title(title) = &mut s.source else {
                return Err(format!("“{}” is not a title", s.title(p)));
            };
            t.apply(Arc::make_mut(title))?;
        }
        if let Some(v) = self.speed {
            cut.set_speed(&[id], speed(v)?, ripple);
        }
        if let Some(f) = self.source_start {
            let s = now(cut)?;
            if s.speed == 0.0 {
                cut.strip_mut(id).expect("just found").from = f.0 as f64;
            } else {
                // The contents move left to show a later part.
                let by = (s.source_frame(0) as f64 - f.0 as f64) / s.speed;
                cut.slip(p, &[id], by.round() as i64);
            }
        }
        if let Some(by) = self.trim_start {
            cut.trim(p, id, Edge::Start, by, trim);
        }
        if let Some(l) = self.length {
            let by = l.0 as i64 - now(cut)?.len as i64;
            cut.trim(p, id, Edge::End, by, trim);
        }
        if self.at.is_some() || self.track.is_some() {
            let s = now(cut)?;
            let (old, _) = cut.find(id).expect("just found");
            let to = self.track.as_deref().map_or(Ok(old), |t| track(cut, t))?;
            if to.video != old.video {
                return Err("Pictures stay on V tracks and sounds on A tracks".into());
            }
            if cut.track(to).locked {
                return Err(format!("Track {} is locked", cut.track(to).name));
            }
            let by = self.at.map_or(0, |f| f.0 as i64 - s.start as i64);
            let step = to.track as i32 - old.track as i32;
            // Only the clip itself changes its track.
            let group = if step == 0 { cut.linked(&[id]) } else { vec![id] };
            let moved: Vec<(Place, Strip)> = group
                .iter()
                .filter_map(|i| {
                    let mut s = (**cut.strip(*i)?).clone();
                    s.start = (s.start as i64 + by).max(0) as u32;
                    let (mut at, _) = cut.find(*i)?;
                    at.track = if *i == id { to.track } else { at.track };
                    Some((at, s))
                })
                .collect();
            if !ripple && !overwrite {
                for (at, s) in &moved {
                    if let Some(o) = in_the_way(cut.track(*at), s, &group) {
                        return Err(format!(
                            "“{}” is on {} from frame {} to {}. Choose another place or track, or use ripple or \
                             overwrite",
                            o.title(p),
                            cut.track(*at).name,
                            o.start + 1,
                            o.end()
                        ));
                    }
                }
            }
            let steps = if old.video { (step, 0) } else { (0, step) };
            cut.shift(&group, by, steps, ripple);
        }
        self.style(p, cut.strip_mut(id).ok_or("The clip is gone")?)?;
        ids.push(id);
        for f in self.split_at.into_iter().flatten() {
            let inside = |i: &u64| cut.strip(*i).is_some_and(|s| s.start < f.0 && s.end() > f.0);
            let Some(piece) = ids.iter().copied().find(|i| inside(i)) else {
                return Err(format!("Frame {} is not inside that clip, or is its first one", f.0 + 1));
            };
            ids.extend(cut.split_at(Some(&[piece]), f.0));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetMarkers {
    #[serde(default)]
    add: Vec<NewMarker>,
    #[serde(default)]
    remove: Vec<Frame>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewMarker {
    frame: Frame,
    #[serde(default)]
    name: String,
    colour: Option<String>,
}

pub fn markers(p: &mut Project, a: SetMarkers) -> Result<Done, String> {
    if a.add.is_empty() && a.remove.is_empty() {
        return Err("Say which markers to add or remove".into());
    }
    let label = if a.add.is_empty() { "Remove markers" } else { "Markers" };
    let all = edit(p, |_, cut| {
        for f in &a.remove {
            if !cut.markers.iter().any(|m| m.frame == f.0) {
                return Err(format!("There is no marker at frame {}", f.0 + 1));
            }
        }
        cut.markers.retain(|m| !a.remove.iter().any(|f| f.0 == m.frame));
        for m in a.add {
            let tag = m.colour.as_deref().map_or(Ok(0), colour)?;
            let new = Marker { frame: m.frame.0, name: clean(&m.name), tag };
            match cut.markers.binary_search_by_key(&new.frame, |m| m.frame) {
                Ok(i) => cut.markers[i] = new,
                Err(i) => cut.markers.insert(i, new),
            }
        }
        Ok(cut.markers.iter().map(marker).collect::<Vec<_>>())
    })?;
    let mut value = json!({});
    put_list(&mut value, "markers", all, "");
    Ok(Done { value, label: label.into() })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    action: String,
    name: Option<String>,
}

pub fn version(p: &mut Project, a: Version) -> Result<Done, String> {
    let name = a.name.map(|n| clean(&n)).filter(|n| !n.is_empty());
    // The one there is gets kept, also if nobody has edited it so far.
    p.film_mut();
    let label = match a.action.as_str() {
        "switch" => {
            p.cut = find_version(p, &name.ok_or("Say which version to switch to")?)?;
            "Switch to another edit"
        }
        "rename" => {
            p.film_mut().name = name.ok_or("Say what it is to be called")?;
            "Rename edit"
        }
        "copy" | "from_shots" | "empty" => {
            let name = name.unwrap_or_else(|| p.free_cut_name());
            if p.cuts.iter().any(|c| c.name == name) {
                return Err(format!("There is a version “{name}” already"));
            }
            let new = match a.action.as_str() {
                "copy" => p.cuts[p.cut].duplicate(name),
                "from_shots" => Cut::from_shots(p).duplicate(name),
                _ => Cut::new(name),
            };
            p.cuts.push(Arc::new(new));
            p.cut = p.cuts.len() - 1;
            if a.action == "copy" {
                "Duplicate edit"
            } else {
                "New edit"
            }
        }
        other => return Err(format!("“{other}” is not one of switch, copy, from_shots, empty and rename")),
    };
    let cut = p.film();
    let value = json!({
        "version": cut.name,
        "versions": p.cuts.iter().map(|c| &c.name).collect::<Vec<_>>(),
        "frames": cut.len(),
    });
    Ok(Done { value, label: label.into() })
}
