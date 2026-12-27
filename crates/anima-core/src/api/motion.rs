//! Moving layers, and making drawings of that.

use super::look::layer as told;
use super::*;
use crate::bake::Baking;
use crate::keyed::Ease;
use crate::motion::{self, Beyond, Channel, Motion};

/// What a channel is called here, and what 1 of it is there.
const CHANNELS: [(&str, Channel, f32); 6] = [
    ("x", Channel::X, 1.0),
    ("y", Channel::Y, 1.0),
    ("scale_x", Channel::ScaleX, 100.0),
    ("scale_y", Channel::ScaleY, 100.0),
    ("rotation", Channel::Turn, 1.0),
    ("opacity", Channel::Opacity, 100.0),
];

pub fn tools() -> Vec<Tool> {
    let values = json!({
        "x": { "type": "number", "description": "Moved to the right by this many pixels, from where it was drawn" },
        "y": { "type": "number", "description": "Moved down by this many pixels" },
        "scale": { "type": "number", "description": "In percent, 100 is as drawn. Sets scale_x and scale_y" },
        "scale_x": { "type": "number", "description": "In percent. Below 0 it is mirrored" },
        "scale_y": { "type": "number" },
        "rotation": { "type": "number", "description": "Degrees, clockwise. 720 is two whole turns" },
        "opacity": { "type": "number", "description": "In percent, on top of the opacity of the layer" },
    });
    let mut key = values.clone();
    key["frame"] = json!({ "type": "integer", "description": "Frame of the shot, from 1" });
    key["easing"] = json!({
        "type": "string",
        "enum": names(&Ease::ALL, Ease::curve_label),
        "description": "How it goes from this key to the next one",
    });
    vec![
        Tool {
            name: "move_layers",
            title: "Move and animate layers",
            about:
                "Moves, scales, turns and fades whole layers or folders, with their drawings as they are. With keys \
                    they are animated: every key says where the layer is at a frame, and it moves in between. Movement \
                    needs at least two keys that differ in a value. Values that a key leaves out are not keyed there. \
                    A key without any values keeps the layer where it is at that frame. Use place instead for a layer \
                    that is somewhere else for the whole shot. get_shot tells how layers move now.",
            kind: Kind::Changes,
            takes: json!({
                "layers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "layer": { "type": "string", "description": "Id, or name if shot is given" },
                            "shot": { "type": "string", "description": "Id or name of its shot. Not needed with an id" },
                            "clear": { "type": "boolean", "description": "Takes away how it moved before anything else" },
                            "pivot": {
                                "type": "object",
                                "description": "The point of the canvas, in pixels from its top left corner, that the \
                                                layer is scaled and turned around where it was drawn. The middle of \
                                                its first drawing if this was never said",
                                "properties": { "x": { "type": "number" }, "y": { "type": "number" } },
                                "required": ["x", "y"],
                                "additionalProperties": false,
                            },
                            "remove_keys": {
                                "type": "array",
                                "items": { "type": "integer" },
                                "description": "Frames whose keys go away",
                            },
                            "place": {
                                "type": "object",
                                "description": "For the whole shot. Only for values without keys",
                                "properties": values,
                                "additionalProperties": false,
                            },
                            "keys": {
                                "type": "array",
                                "items": {
                                    "type": "object",
                                    "properties": key,
                                    "required": ["frame"],
                                    "additionalProperties": false,
                                },
                            },
                            "before": {
                                "type": "string",
                                "enum": names(&Beyond::ALL, Beyond::label),
                                "description": "How it goes on before the first key of every value",
                            },
                            "after": {
                                "type": "string",
                                "enum": names(&Beyond::ALL, Beyond::label),
                                "description": "How it goes on after the last key. For a loop the last key should be \
                                                like the first one. Cycle and add up is for what gets further with \
                                                every round, such as a turning wheel",
                            },
                        },
                        "required": ["layer"],
                        "additionalProperties": false,
                    },
                },
            }),
            needs: &["layers"],
        },
        Tool {
            name: "bake_motion",
            title: "Turn motion into drawings",
            about: "Makes real drawings of the way layers move, one for every place they are in, so that the user can \
                    change them by hand. After that the layers do not move by themselves any more. Only do this when \
                    the user asks for it. A folder passes its motion on to the layers in it.",
            kind: Kind::Removes,
            takes: json!({
                "layers": { "type": "array", "items": { "type": "string" }, "description": "Ids, or names if shot is given" },
                "shot": { "type": "string", "description": "Id or name of their shot. Not needed with ids" },
                "every": {
                    "type": "integer",
                    "description": "A new drawing every so many frames while it moves: 1 is smoothest and the usual, 2 is on twos",
                },
                "keep": { "type": "boolean", "description": "Leaves a hidden copy of the moving layers below. True if left out" },
            }),
            needs: &["layers"],
        },
    ]
}

/// How a layer moves, in the words that [`change`] takes.
pub(super) fn describe(m: &Motion) -> Option<Value> {
    if m.is_still() {
        return None;
    }
    let shown = |of: f32, v: f32| json!((v as f64 * of as f64 * 100.0).round() / 100.0);
    let mut out = json!({});
    if let Some((x, y)) = m.pivot {
        out["pivot"] = json!({ "x": shown(1.0, x), "y": shown(1.0, y) });
    }
    for (name, c, of) in CHANNELS {
        let k = m.curve(c);
        if !k.is_keyed() && k.value != c.still() {
            out["place"][name] = shown(of, k.value);
        }
    }
    let frames = m.key_frames(&Channel::ALL);
    let (mut keys, mut bent) = (Vec::new(), false);
    for f in frames.iter().take(MOST) {
        let mut key = json!({ "frame": f + 1 });
        for (name, c, of) in CHANNELS {
            if let Some(k) = m.curve(c).key_at(*f) {
                key[name] = shown(of, k.value);
                bent |= k.left.or(k.right).is_some();
            }
        }
        if let Some(e) = m.ease_at(*f) {
            key["easing"] = json!(e.curve_label());
        }
        keys.push(key);
    }
    if !keys.is_empty() {
        out["keys"] = keys.into();
    }
    for (name, of) in [("before", (|c| c.before) as fn(&motion::Curve) -> Beyond), ("after", |c| c.after)] {
        let used: Vec<Beyond> = Channel::ALL.map(|c| m.curve(c)).into_iter().filter(|c| c.is_keyed()).map(of).collect();
        match used.first() {
            Some(b) if used.iter().all(|o| o == b) && *b != Beyond::Hold => out[name] = json!(b.label()),
            Some(b) if used.iter().any(|o| o != b) => {
                let each = CHANNELS.iter().filter(|c| m.curve(c.1).is_keyed());
                out[name] = each.map(|c| (c.0.to_owned(), json!(of(m.curve(c.1)).label()))).collect();
            }
            _ => {}
        }
    }
    if bent {
        out["note"] = json!("The user has bent the curves between some keys by hand.");
    }
    if frames.len() > MOST {
        out["left_out"] = json!(format!("{} more keys", frames.len() - MOST));
    }
    Some(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveLayers {
    layers: Vec<Move>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    layer: String,
    shot: Option<String>,
    clear: Option<bool>,
    pivot: Option<Point>,
    remove_keys: Option<Vec<Frame>>,
    place: Option<Values>,
    keys: Option<Vec<KeyAt>>,
    before: Option<String>,
    after: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    x: f32,
    y: f32,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Values {
    x: Option<f32>,
    y: Option<f32>,
    scale: Option<f32>,
    scale_x: Option<f32>,
    scale_y: Option<f32>,
    rotation: Option<f32>,
    opacity: Option<f32>,
}

/// The same with a time. (Unknown fields cannot be found in flattened ones.)
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyAt {
    frame: Frame,
    easing: Option<String>,
    x: Option<f32>,
    y: Option<f32>,
    scale: Option<f32>,
    scale_x: Option<f32>,
    scale_y: Option<f32>,
    rotation: Option<f32>,
    opacity: Option<f32>,
}

impl Values {
    fn list(&self) -> Result<Vec<(&'static str, Channel, f32)>, String> {
        let given =
            [self.x, self.y, self.scale_x.or(self.scale), self.scale_y.or(self.scale), self.rotation, self.opacity];
        let mut out = Vec::new();
        for ((name, c, of), v) in CHANNELS.into_iter().zip(given) {
            let Some(v) = v.map(|v| v / of) else { continue };
            if !v.is_finite() || (c.sane(v) - v).abs() > 1e-3 * v.abs() {
                return Err(format!("{} is not possible for {name}", v * of));
            }
            out.push((name, c, v));
        }
        Ok(out)
    }
}

/// The middle of the first drawing with something on it.
fn middle(p: &Project, s: &Shot, idx: usize) -> (f32, f32) {
    let start = s.leaves(&[idx]).into_iter().map(|i| s.layers[i].start).min().unwrap_or(0);
    let r = motion::drawn_box(&s.layers, idx, start, &|i| i.content_bounds()).unwrap_or(p.canvas());
    ((r.x0 + r.x1) as f32 / 2.0, (r.y0 + r.y1) as f32 / 2.0)
}

fn apply(m: &mut Motion, a: Move) -> Result<(), String> {
    if a.clear == Some(true) {
        *m = Motion::around(m.pivot);
    }
    if let Some(to) = a.pivot {
        let frame = m.key_frames(&Channel::ALL).first().copied().unwrap_or(0);
        m.set_pivot(frame, (to.x, to.y));
    }
    a.remove_keys.into_iter().flatten().for_each(|f| m.remove_key(f.0 as i32));
    for (name, c, v) in a.place.unwrap_or_default().list()? {
        if m.curve(c).is_keyed() {
            return Err(format!("There are keys for {name}. Change those, or take them away with clear"));
        }
        m.curve_mut(c).value = v;
    }
    for k in a.keys.into_iter().flatten() {
        let frame = k.frame.0 as i32;
        let values = Values {
            x: k.x,
            y: k.y,
            scale: k.scale,
            scale_x: k.scale_x,
            scale_y: k.scale_y,
            rotation: k.rotation,
            opacity: k.opacity,
        };
        let list = values.list()?;
        if list.is_empty() && !m.has_key(frame) {
            m.add_key(frame);
        }
        for (_, c, v) in list {
            m.curve_mut(c).add_key(frame, v);
        }
        if let Some(e) = k.easing {
            // Its names from before are still understood.
            let ease = match Ease::named(&e) {
                Some(e) => e,
                None => by_name(Ease::ALL.iter().map(|e| e.curve_label()), &e, "easing").map(|i| Ease::ALL[i])?,
            };
            m.set_ease(frame, ease);
        }
    }
    let beyond = |name: &Option<String>, what| match name {
        Some(n) => by_name(Beyond::ALL.iter().map(|b| b.label()), n, what).map(|i| Some(Beyond::ALL[i])),
        None => Ok(None),
    };
    let (before, after) = (beyond(&a.before, "way to go on before")?, beyond(&a.after, "way to go on after")?);
    if before.or(after).is_some() && !m.is_keyed() {
        return Err("It needs keys before it can go on from them".into());
    }
    for c in Channel::ALL.into_iter().filter(|c| m.curve(*c).is_keyed()).collect::<Vec<_>>() {
        let c = m.curve_mut(c);
        (c.before, c.after) = (before.unwrap_or(c.before), after.unwrap_or(c.after));
    }
    Ok(())
}

pub fn change(p: &mut Project, a: MoveLayers) -> Result<Done, String> {
    if a.layers.is_empty() {
        return Err("Say which layers to move".into());
    }
    let mut found = Vec::new();
    for a in a.layers {
        let (s, l) = find_layer(p, a.shot.as_deref(), &a.layer)?;
        let layer = &p.shots[s].layers[l];
        if layer.locked {
            return Err(format!("The layer “{}” is locked", layer.name));
        }
        let mut m = layer.motion.clone();
        if m.pivot.is_none() && m.is_still() {
            m.pivot = Some(middle(p, &p.shots[s], l));
        }
        apply(&mut m, a)?;
        p.shot_mut(s).layer_mut(l).motion = m;
        found.push((s, l));
    }
    let list: Vec<Value> = found
        .iter()
        .map(|(s, l)| {
            let shot = &p.shots[*s];
            let mut v = told(p, shot, *l);
            v["shot"] = json!(shot.name);
            v
        })
        .collect();
    let label = match &found[..] {
        [(s, l)] => format!("Move “{}”", p.shots[*s].layers[*l].name),
        _ => format!("Move {}", count(found.len(), "layer")),
    };
    Ok(Done { value: json!({ "changed": list }), label })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bake {
    layers: Vec<String>,
    shot: Option<String>,
    every: Option<Length>,
    keep: Option<bool>,
}

pub fn bake(p: &mut Project, a: Bake) -> Result<Done, String> {
    let found = a.layers.iter().map(|l| find_layer(p, a.shot.as_deref(), l)).collect::<Result<Vec<_>, _>>()?;
    let Some((s, _)) = found.first().copied() else { return Err("Say which layers".into()) };
    if found.iter().any(|f| f.0 != s) {
        return Err("They have to be in the same shot".into());
    }
    let list: Vec<usize> = found.into_iter().map(|f| f.1).collect();
    let (canvas, area) = (p.canvas(), p.sheet());
    let how = Baking { step: a.every.map_or(1, |l| l.0), fades: false, area };
    let shot = p.shot_mut(s);
    let ids: Vec<u64> = list.iter().map(|i| shot.layers[*i].id).collect();
    if let Some(l) = shot.roots(&list).into_iter().flat_map(|r| shot.span(r)).find(|i| shot.layers[*i].locked) {
        return Err(format!("The layer “{}” is locked", shot.layers[l].name));
    }
    if !shot.can_bake(&list) {
        return Err("They do not move, so there is nothing to make drawings of".into());
    }
    let n = shot.count_baked(&list, how);
    if a.keep.unwrap_or(true) {
        shot.put_aside(&list);
    }
    let list: Vec<usize> = ids.iter().filter_map(|id| shot.find(*id)).collect();
    shot.bake_motion(&list, how, canvas);
    let shot = &p.shots[s];
    let layers: Vec<Value> = list.iter().map(|i| told(p, shot, *i)).collect();
    let value = json!({ "shot": shot.name, "drawings_made": n, "layers": layers });
    Ok(Done { value, label: "Turn motion into drawings".into() })
}
