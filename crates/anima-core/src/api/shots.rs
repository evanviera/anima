//! Changes to shots, layers and drawings.

use super::look::{drawing, layer as told, mark};
use super::*;
use crate::doc::{Behavior, Group, Instance, Mark};
use crate::export::Progress;
use crate::resize::{Fit, Method, Resize};
use std::collections::HashSet;
use std::sync::Arc;

pub fn tools() -> Vec<Tool> {
    let layer_props = json!({
        "name": { "type": "string" },
        "visible": { "type": "boolean" },
        "locked": { "type": "boolean" },
        "opacity": { "type": "number", "description": "In percent, 100 is usual" },
        "blend": { "type": "string", "enum": blend_names() },
        "colour": { "type": "string", "enum": TAG_NAMES, "description": "Colour label in the timeline" },
        "group": {
            "type": "string",
            "description": "Name of a layer group, which is made if there is none. Empty for no group",
        },
        "before": { "type": "string", "enum": behaviours(), "description": "What is seen before the first drawing" },
        "after": { "type": "string", "enum": behaviours(), "description": "What is seen after the last drawing" },
        "above": { "type": "string", "description": "Puts it right above this layer of the same shot" },
        "below": { "type": "string", "description": "Puts it right below this layer of the same shot" },
    });
    let with = |more: Value| {
        let mut all = more;
        let (to, from) = (all.as_object_mut().expect("an object"), layer_props.as_object().expect("an object"));
        from.iter().for_each(|(k, v)| {
            to.entry(k.clone()).or_insert(v.clone());
        });
        all
    };
    let marks = json!({ "type": "string", "enum": names(&Mark::ALL, Mark::label) });
    vec![
        Tool {
            name: "change_project",
            title: "Change the project settings",
            about: "Changes the name, picture size, frame rate or paper of the project. When the size changes, \
                    drawings keep theirs and stay centred, unless scale_drawings is true.",
            kind: Kind::Changes,
            takes: json!({
                "name": { "type": "string" },
                "width": { "type": "integer" },
                "height": { "type": "integer" },
                "scale_drawings": { "type": "boolean", "description": "Everything grows or shrinks with the picture size: drawings, also outside of the frame, motion, camera moves and effects. All of the picture stays in the frame" },
                "frames_per_second": { "type": "number" },
                "paper": { "type": ["string", "null"], "description": "Colour such as #ffffff, or null for see-through" },
            }),
            needs: &[],
        },
        Tool {
            name: "add_shots",
            title: "Add shots",
            about: "Adds empty shots, in the order given, for instance to set up a whole sequence from a script or \
                    shot list. Their layers are ready to be drawn on. If the film has been edited, new shots are not \
                    part of it until add_clips puts them there.",
            kind: Kind::Changes,
            takes: json!({
                "shots": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Left out: the next number, such as Shot 040, or one between the shots around it" },
                            "length": { "type": "integer", "description": "In frames. Two seconds if left out" },
                            "layers": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Names of its layers from top to bottom. One layer if left out",
                            },
                        },
                        "additionalProperties": false,
                    },
                },
                "after": { "type": "string", "description": "Id or name of the shot they come after, or \"start\". The last one if left out" },
            }),
            needs: &["shots"],
        },
        Tool {
            name: "change_shots",
            title: "Change shots",
            about: "Renames shots, changes how long they are, or moves them to another place in the order. A shorter \
                    shot keeps its drawings: only its in and out marks change. In a longer one the last drawings are \
                    held.",
            kind: Kind::Changes,
            takes: json!({
                "shots": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "shot": { "type": "string", "description": "Id or name" },
                            "name": { "type": "string", "description": "New name" },
                            "length": { "type": "integer", "description": "In frames" },
                            "after": { "type": "string", "description": "Moves it after this shot, or to the \"start\"" },
                        },
                        "required": ["shot"],
                        "additionalProperties": false,
                    },
                },
            }),
            needs: &["shots"],
        },
        Tool {
            name: "add_layers",
            title: "Add layers",
            about: "Adds layers to a shot. Each has one empty drawing that is held for the whole shot. They go on top \
                    of the others in the order given, the first one topmost, unless above or below says otherwise. \
                    Use set_timing to give them more drawings.",
            kind: Kind::Changes,
            takes: json!({
                "shot": { "type": "string", "description": "Id or name of the shot" },
                "layers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": layer_props,
                        "required": ["name"],
                        "additionalProperties": false,
                    },
                },
            }),
            needs: &["shot", "layers"],
        },
        Tool {
            name: "change_layers",
            title: "Change layers",
            about: "Renames layers, or changes how they are shown, what they belong to or where they are in the \
                    stack. Several layers, also of different shots, can be changed at once. Only say what changes.",
            kind: Kind::Changes,
            takes: json!({
                "layers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": with(json!({
                            "layer": { "type": "string", "description": "Id, or name if shot is given" },
                            "shot": { "type": "string", "description": "Id or name of its shot. Not needed with an id" },
                        })),
                        "required": ["layer"],
                        "additionalProperties": false,
                    },
                },
            }),
            needs: &["layers"],
        },
        Tool {
            name: "set_timing",
            title: "Set the timing of a layer",
            about: "Lays out all drawings of a layer like a timing sheet: which drawings it has in which order, how \
                    many frames each is held, and their marks. An entry with \"drawing\" is one that is there \
                    already, given twice it is shown twice. An entry without it is a new empty drawing. Every drawing \
                    that has something on it must be in the list, use delete to get rid of one. To change only a few \
                    lengths or marks, use change_drawings.",
            kind: Kind::Changes,
            takes: json!({
                "layer": { "type": "string", "description": "Id, or name if shot is given" },
                "shot": { "type": "string", "description": "Id or name of its shot. Not needed with an id" },
                "start": { "type": "integer", "description": "Frame of the first drawing. As it was if left out" },
                "drawings": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "drawing": { "type": "string", "description": "Id of a drawing of this layer" },
                            "length": { "type": "integer", "description": "In frames" },
                            "mark": marks,
                        },
                        "required": ["length"],
                        "additionalProperties": false,
                    },
                },
            }),
            needs: &["layer", "drawings"],
        },
        Tool {
            name: "change_drawings",
            title: "Change drawings",
            about: "Marks drawings as key, breakdown, in-between or to fix, or changes how many frames they are held. \
                    What comes after a drawing moves along. The drawings can be on different layers and shots.",
            kind: Kind::Changes,
            takes: json!({
                "drawings": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "drawing": { "type": "string", "description": "Id" },
                            "mark": marks,
                            "length": { "type": "integer", "description": "In frames" },
                        },
                        "required": ["drawing"],
                        "additionalProperties": false,
                    },
                },
            }),
            needs: &["drawings"],
        },
        Tool {
            name: "delete",
            title: "Delete",
            about: "Deletes shots, layers, drawings or clips of the film. The user can undo it, but only delete what \
                    they asked for. A folder goes with everything in it. When a drawing goes, those after it move up.",
            kind: Kind::Removes,
            takes: json!({
                "ids": { "type": "array", "items": { "type": "string" }, "description": "Such as s3, l12, d40 or c7. Not names" },
                "close_gaps": { "type": "boolean", "description": "Of clips: what comes after them moves up. true if left out" },
            }),
            needs: &["ids"],
        },
    ]
}

fn behaviours() -> Vec<&'static str> {
    names(&Behavior::ALL, Behavior::label)
}

fn behaviour(name: &str) -> Result<Behavior, String> {
    by_name(Behavior::ALL.iter().map(|b| b.label()), name, "way to go on").map(|i| Behavior::ALL[i])
}

/// What is said about the names or ids of what was changed.
fn step(verb: &str, n: usize, what: &str, one: &str) -> String {
    if n == 1 && !one.is_empty() {
        format!("{verb} {what} “{one}”")
    } else {
        format!("{verb} {}", count(n, what))
    }
}

// ---- Project -------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeProject {
    name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    #[serde(default)]
    scale_drawings: bool,
    frames_per_second: Option<f32>,
    /// Not there, null, or a colour.
    #[serde(default, deserialize_with = "some")]
    paper: Option<Option<String>>,
}

fn some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(d).map(Some)
}

pub fn project(p: &mut Project, a: ChangeProject) -> Result<Done, String> {
    if let Some(name) = a.name.map(|n| clean(&n)).filter(|n| !n.is_empty()) {
        p.name = name;
    }
    let (w, h) = (a.width.unwrap_or(p.width), a.height.unwrap_or(p.height));
    if ![w, h].iter().all(|v| (16..=Project::MAX_SIZE).contains(v)) {
        return Err(format!("{w} × {h} is not possible. Each side can have 16 to {} pixels", Project::MAX_SIZE));
    }
    if a.scale_drawings {
        let to = Resize { width: w, height: h, fit: Fit::Whole, method: Method::Sharp };
        *p = to.run(p, &Progress::default())?.0;
    } else {
        p.resize_canvas(w, h);
    }
    if let Some(fps) = a.frames_per_second {
        if !(1.0..=120.0).contains(&fps) {
            return Err("The frame rate can be 1 to 120".into());
        }
        p.fps = fps;
    }
    if let Some(paper) = a.paper {
        p.background = paper.map(|c| from_hex(&c)).transpose()?;
    }
    let value = json!({
        "name": p.name, "width": p.width, "height": p.height,
        "frames_per_second": p.fps, "paper": p.background.map(hex),
    });
    Ok(Done { value, label: "Project settings".into() })
}

// ---- Shots ---------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddShots {
    shots: Vec<NewShot>,
    after: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewShot {
    name: Option<String>,
    length: Option<Length>,
    layers: Option<Vec<String>>,
}

/// Where a shot goes that is to come after another one.
fn place_after(p: &Project, after: &str) -> Result<usize, String> {
    if after == "start" {
        return Ok(0);
    }
    find_shot(p, after).map(|i| i + 1)
}

fn told_shot(p: &Project, i: usize) -> Value {
    let s = &p.shots[i];
    json!({ "id": format!("s{}", s.id), "name": s.name, "frames": s.range().len() })
}

pub fn add(p: &mut Project, a: AddShots) -> Result<Done, String> {
    if a.shots.is_empty() {
        return Err("Say which shots to add".into());
    }
    if p.shots.len() + a.shots.len() > 5000 {
        return Err("That would be too many shots".into());
    }
    let mut at = a.after.map_or(Ok(p.shots.len()), |s| place_after(p, &s))?;
    let first = at;
    for new in a.shots {
        let name = new.name.map(|n| clean(&n)).filter(|n| !n.is_empty()).unwrap_or_else(|| p.shot_name_at(at));
        let len = new.length.map_or((p.fps * 2.0).round().max(1.0) as u32, |l| l.0);
        let mut shot = Shot::new(name);
        let names = new.layers.filter(|l| !l.is_empty()).unwrap_or_else(|| vec!["Layer 1".into()]);
        let layers = names.iter().rev().map(|n| Layer::with_instances(clean(n), 0, vec![Instance::blank(len)]));
        shot.set_layers(layers.map(Arc::new).collect());
        p.shots.insert(at, Arc::new(shot));
        at += 1;
    }
    let mut value = json!({ "added": (first..at).map(|i| told_shot(p, i)).collect::<Vec<_>>() });
    if !p.cuts.is_empty() {
        value["note"] = json!("The film has been edited, so these shots are not in it yet. add_clips puts them there.");
    }
    Ok(Done { value, label: step("Add", at - first, "shot", &p.shots[first].name) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeShots {
    shots: Vec<ShotChange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShotChange {
    shot: String,
    name: Option<String>,
    length: Option<Length>,
    after: Option<String>,
}

pub fn change(p: &mut Project, a: ChangeShots) -> Result<Done, String> {
    let mut ids = Vec::new();
    // Before any of them has a new name.
    let found = a.shots.iter().map(|c| find_shot(p, &c.shot)).collect::<Result<Vec<_>, _>>()?;
    let found: Vec<u64> = found.into_iter().map(|i| p.shots[i].id).collect();
    for (c, id) in a.shots.into_iter().zip(found) {
        let find = |p: &Project| p.shots.iter().position(|s| s.id == id).expect("it was there");
        let mut i = find(p);
        if let Some(name) = c.name.map(|n| clean(&n)).filter(|n| !n.is_empty()) {
            p.shot_mut(i).name = name;
        }
        if let Some(len) = c.length {
            p.shot_mut(i).set_len(len.0);
        }
        if let Some(after) = c.after {
            let to = place_after(p, &after)?;
            p.move_shot(i, if to > i { to - 1 } else { to });
            i = find(p);
        }
        ids.push(p.shots[i].id);
    }
    let all: Vec<usize> = ids.iter().filter_map(|id| p.shots.iter().position(|s| s.id == *id)).collect();
    let one = all.first().map_or("", |i| p.shots[*i].name.as_str());
    let value = json!({ "changed": all.iter().map(|i| told_shot(p, *i)).collect::<Vec<_>>() });
    Ok(Done { value, label: step("Change", all.len(), "shot", one) })
}

impl Shot {
    /// Makes the shot play this many frames. Nothing gets lost: a shorter shot
    /// has marks, and in a longer one what is seen last is held.
    pub fn set_len(&mut self, len: u32) {
        let from = self.marks.map_or(0, |m| m.0);
        let end = from + len;
        let have = self.layers.iter().map(|l| l.end()).max().unwrap_or(1);
        if end > have {
            for i in 0..self.layers.len() {
                if self.layers[i].end() == have && !self.layers[i].folder {
                    self.layer_mut(i).instances.last_mut().expect("never empty").len += end - have;
                }
            }
        }
        self.marks = (from > 0 || end < have).then_some((from, end - 1));
    }
}

// ---- Layers --------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddLayers {
    shot: String,
    layers: Vec<LayerChange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeLayers {
    layers: Vec<LayerChange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerChange {
    layer: Option<String>,
    shot: Option<String>,
    name: Option<String>,
    visible: Option<bool>,
    locked: Option<bool>,
    opacity: Option<f32>,
    blend: Option<String>,
    colour: Option<String>,
    group: Option<String>,
    before: Option<String>,
    after: Option<String>,
    above: Option<String>,
    below: Option<String>,
}

/// The group of that name, made if there is none.
fn group(p: &mut Project, name: &str) -> Option<u64> {
    let name = clean(name);
    if name.is_empty() {
        return None;
    }
    if let Some(g) = p.groups.iter().find(|g| g.name.eq_ignore_ascii_case(&name)) {
        return Some(g.id);
    }
    let tag = (p.groups.len() % (TAG_NAMES.len() - 1) + 1) as u8;
    p.groups.push(Group::new(name, tag));
    p.groups.last().map(|g| g.id)
}

impl LayerChange {
    /// Changes a layer and returns where it is afterwards.
    fn apply(self, p: &mut Project, s: usize, mut i: usize) -> Result<usize, String> {
        let group = self.group.map(|g| group(p, &g));
        let shot = p.shot_mut(s);
        let l = shot.layer_mut(i);
        if let Some(name) = self.name.map(|n| clean(&n)).filter(|n| !n.is_empty()) {
            l.name = name;
        }
        l.visible = self.visible.unwrap_or(l.visible);
        l.locked = self.locked.unwrap_or(l.locked);
        l.opacity = self.opacity.map_or(Ok(l.opacity), |v| part(v, 100.0, "the opacity"))?;
        l.blend = self.blend.map_or(Ok(l.blend), |b| blend(&b))?;
        l.tag = self.colour.map_or(Ok(l.tag), |c| colour(&c))?;
        l.group = group.unwrap_or(l.group);
        l.pre = self.before.map_or(Ok(l.pre), |b| behaviour(&b))?;
        l.post = self.after.map_or(Ok(l.post), |b| behaviour(&b))?;
        let (next, up) = match (self.above, self.below) {
            (Some(_), Some(_)) => return Err("Either above or below, not both".into()),
            (Some(n), _) => (n, true),
            (_, Some(n)) => (n, false),
            _ => return Ok(i),
        };
        let n = find_layer_in(shot, &next)?;
        if shot.span(i).contains(&n) {
            return Err(format!("“{}” cannot go next to itself or into itself", shot.layers[i].name));
        }
        let depth = shot.layers[n].depth;
        let gap = if up { n + 1 } else { shot.span(n).start };
        i = shot.move_layer(i, gap, depth);
        Ok(i)
    }
}

pub fn add_layers(p: &mut Project, a: AddLayers) -> Result<Done, String> {
    let s = find_shot(p, &a.shot)?;
    if a.layers.is_empty() {
        return Err("Say which layers to add".into());
    }
    if p.shots[s].layers.len() + a.layers.len() > 1000 {
        return Err("That would be too many layers".into());
    }
    let len = p.shots[s].len();
    let mut ids = Vec::new();
    // The first one ends up on top.
    for new in a.layers.into_iter().rev() {
        if new.layer.is_some() || new.shot.is_some() {
            return Err("New layers have a name, but no layer or shot".into());
        }
        let name = new.name.as_deref().map(clean).filter(|n| !n.is_empty()).ok_or("Every new layer needs a name")?;
        let layer = Layer::with_instances(name, 0, vec![Instance::blank(len)]);
        ids.push(layer.id);
        let shot = p.shot_mut(s);
        shot.layers.push(Arc::new(layer));
        let top = shot.layers.len() - 1;
        new.apply(p, s, top)?;
    }
    ids.reverse();
    let shot = &p.shots[s];
    let list: Vec<Value> = ids.iter().filter_map(|id| Some(told(p, shot, shot.find(*id)?))).collect();
    let one = list[0]["name"].as_str().unwrap_or_default().to_owned();
    let value = json!({ "shot": shot.name, "added": list });
    Ok(Done { value, label: step("Add", ids.len(), "layer", &one) })
}

pub fn change_layers(p: &mut Project, a: ChangeLayers) -> Result<Done, String> {
    let find = |c: &LayerChange| {
        let layer = c.layer.as_deref().ok_or("Say which layer to change")?;
        let (s, l) = find_layer(p, c.shot.as_deref(), layer)?;
        Ok::<_, String>((p.shots[s].id, p.shots[s].layers[l].id))
    };
    let found = a.layers.iter().map(find).collect::<Result<Vec<_>, _>>()?;
    let mut list = Vec::new();
    for (c, (shot, layer)) in a.layers.into_iter().zip(&found) {
        let s = p.shots.iter().position(|s| s.id == *shot).expect("it was there");
        let l = p.shots[s].find(*layer).expect("it was there");
        c.apply(p, s, l)?;
    }
    for (shot, layer) in &found {
        let s = p.shot_by_id(*shot).expect("it was there");
        let l = s.find(*layer).expect("it was there");
        let mut v = told(p, s, l);
        v["shot"] = json!(s.name);
        list.push(v);
    }
    let one = list.first().and_then(|l| l["name"].as_str()).unwrap_or_default().to_owned();
    let label = step("Change", list.len(), "layer", &one);
    Ok(Done { value: json!({ "changed": list }), label })
}

// ---- Drawings ------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetTiming {
    layer: String,
    shot: Option<String>,
    start: Option<Frame>,
    drawings: Vec<Timed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Timed {
    drawing: Option<String>,
    length: Length,
    mark: Option<String>,
}

pub(super) fn unlocked(l: &Layer) -> Result<(), String> {
    match (l.locked, l.folder) {
        (true, _) => Err(format!("The layer “{}” is locked", l.name)),
        (_, true) => Err(format!("“{}” is a folder. It has no drawings of its own", l.name)),
        _ => Ok(()),
    }
}

pub fn set_timing(p: &mut Project, a: SetTiming) -> Result<Done, String> {
    let (s, l) = find_layer(p, a.shot.as_deref(), &a.layer)?;
    let old = p.shots[s].layers[l].clone();
    unlocked(&old)?;
    if a.drawings.is_empty() || a.drawings.len() > 20_000 {
        return Err("Say which drawings the layer has".into());
    }
    let mut used = HashSet::new();
    let mut list = Vec::new();
    for t in a.drawings {
        let new = match t.drawing {
            Some(d) => {
                let id = id_of('d', &d);
                let i = old.instances.iter().find(|i| Some(i.id) == id);
                let i = i.ok_or_else(|| format!("There is no drawing {d} on “{}”", old.name))?;
                // Shown a second time it is a copy.
                if used.insert(i.id) {
                    i.clone()
                } else {
                    i.copy()
                }
            }
            None => Instance::blank(1),
        };
        let mark = t.mark.map_or(Ok(new.mark), |m| mark(&m))?;
        list.push(Instance { len: t.length.0, mark, ..new });
    }
    let start = a.start.map_or(old.start, |f| f.0);
    if list.iter().map(|i| i.len as u64).sum::<u64>() + start as u64 > MAX_FRAME as u64 {
        return Err("That is too long".into());
    }
    let lost = old.instances.iter().filter(|i| !i.image.is_blank() && !used.contains(&i.id));
    let lost: Vec<String> = lost.map(|i| format!("d{}", i.id)).collect();
    if !lost.is_empty() {
        return Err(format!("These drawings have something on them and are not in the list: {}", lost.join(", ")));
    }
    let shot = p.shot_mut(s);
    let layer = shot.layer_mut(l);
    (layer.start, layer.instances) = (start, list);
    let all: Vec<Value> = layer.instances.iter().enumerate().map(|(i, d)| drawing(d, layer.head(i))).collect();
    let (frames, label) = (shot.range().len(), format!("Timing of “{}”", old.name));
    let mut value = json!({ "layer": format!("l{}", old.id), "shot_frames": frames });
    put_list(&mut value, "drawings", all, "get_shot lists them");
    Ok(Done { value, label })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeDrawings {
    drawings: Vec<DrawingChange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DrawingChange {
    drawing: String,
    mark: Option<String>,
    length: Option<Length>,
}

pub fn change_drawings(p: &mut Project, a: ChangeDrawings) -> Result<Done, String> {
    let n = a.drawings.len();
    let marks = a.drawings.iter().all(|d| d.length.is_none());
    for d in a.drawings {
        let (s, l, i) = find_drawing(p, &d.drawing)?;
        unlocked(&p.shots[s].layers[l])?;
        let layer = p.shot_mut(s).layer_mut(l);
        if let Some(m) = d.mark {
            layer.instances[i].mark = mark(&m)?;
        }
        if let Some(len) = d.length {
            layer.set_exposure(i, len.0);
        }
    }
    let label = format!("{} {}", if marks { "Mark" } else { "Change" }, count(n, "drawing"));
    Ok(Done { value: json!({ "changed": n }), label })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delete {
    ids: Vec<String>,
    close_gaps: Option<bool>,
}

pub fn delete(p: &mut Project, a: Delete) -> Result<Done, String> {
    if a.ids.is_empty() {
        return Err("Say what to delete".into());
    }
    let mut n = [0; 4];
    let mut one = String::new();
    let mut clips = Vec::new();
    // Clips first: they go away with their shots.
    let (c, rest): (Vec<_>, Vec<_>) = a.ids.iter().partition(|i| id_of('c', i).is_some());
    if !c.is_empty() {
        let cut = p.film();
        for id in c {
            let id = find_clip(&cut, id)?;
            if !cut.is_free(id) {
                return Err(format!("The clip c{id} is on a locked track"));
            }
            clips.push(id);
        }
        let all = cut.linked(&clips);
        n[3] = clips.len();
        if let Some(s) = cut.strip(clips[0]) {
            one = s.title(p).to_owned();
        }
        p.film_mut().remove(&all, a.close_gaps.unwrap_or(true));
    }
    // Then from the small to the large, so that all of them are still there.
    let kind = |k: char| rest.iter().filter(move |i| i.starts_with(k)).map(|i| i.as_str());
    if let Some(odd) = rest.iter().find(|i| !['s', 'l', 'd'].iter().any(|k| id_of(*k, i).is_some())) {
        return Err(format!("“{odd}” is not an id, such as s3, l12, d40 or c7"));
    }
    for id in kind('d') {
        let (s, l, i) = find_drawing(p, id)?;
        unlocked(&p.shots[s].layers[l])?;
        p.shot_mut(s).layer_mut(l).remove_instance(i);
        n[2] += 1;
    }
    let mut gone = HashSet::new();
    for id in kind('l') {
        if gone.contains(id) {
            continue;
        }
        let (s, l) = find_layer(p, None, id)?;
        let shot = p.shot_mut(s);
        if shot.layers[l].locked {
            return Err(format!("The layer “{}” is locked", shot.layers[l].name));
        }
        one = shot.layers[l].name.clone();
        // What is in a folder may be in the list as well.
        gone.extend(shot.layers[shot.span(l)].iter().map(|l| format!("l{}", l.id)));
        shot.remove_layer(l);
        n[1] += 1;
    }
    for id in kind('s') {
        let s = find_shot(p, id)?;
        one = p.shots[s].name.clone();
        p.remove_shot(s);
        n[0] += 1;
    }
    let said: Vec<String> =
        n.iter().zip(["shot", "layer", "drawing", "clip"]).filter(|n| *n.0 > 0).map(|(n, w)| count(*n, w)).collect();
    let label = match n.iter().sum::<usize>() {
        1 if n[2] == 0 => format!("Delete “{one}”"),
        _ => format!("Delete {}", said.join(", ")),
    };
    Ok(Done { value: json!({ "deleted": said.join(", ") }), label })
}
