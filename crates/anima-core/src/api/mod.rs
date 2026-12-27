//! What other programs can do with a project, in words and numbers: look
//! things up, look at frames and make changes. The app offers this to AI apps
//! on the same computer, but nothing in here knows about that.
//!
//! Every action takes a JSON object and gives one back. Frames count from 1,
//! as they do on the screen. Things are named by ids such as `s12` for a shot,
//! `l15` for a layer, `d40` for a drawing and `c7` for a clip of the film.

mod draw;
mod film;
mod look;
mod motion;
mod shots;
#[cfg(test)]
mod tests;

pub use draw::{paint, put, Mine, Painted};
pub use film::files_in;
pub use look::overview;

use crate::blend::BlendMode;
use crate::doc::{Layer, Project, Shot, MAX_FRAME, TAG_NAMES};
use crate::film::{Cut, Source};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

/// What an action does to the project.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Looks,
    Changes,
    /// Can take something away, or write over it.
    Removes,
}

pub struct Tool {
    pub name: &'static str,
    /// For people.
    pub title: &'static str,
    /// For the one who is to use it.
    pub about: &'static str,
    pub kind: Kind,
    /// Properties of the object it takes, and which of them it needs.
    pub takes: Value,
    pub needs: &'static [&'static str],
}

impl Tool {
    /// JSON schema of the object it takes.
    pub fn schema(&self) -> Value {
        json!({ "type": "object", "properties": self.takes, "required": self.needs, "additionalProperties": false })
    }
}

/// Everything that can be done with nothing but a project.
pub fn tools() -> Vec<Tool> {
    let lists = [look::tools(), shots::tools(), draw::tools(), motion::tools(), film::tools()];
    lists.into_iter().flatten().collect()
}

/// What was found: words, and pictures as PNG or JPEG files.
#[derive(Debug, Default)]
pub struct Found {
    pub value: Value,
    pub pictures: Vec<Vec<u8>>,
}

impl From<Value> for Found {
    fn from(value: Value) -> Found {
        Found { value, pictures: Vec::new() }
    }
}

/// What was changed.
#[derive(Debug)]
pub struct Done {
    pub value: Value,
    /// Name of the step, as in "Undo …".
    pub label: String,
}

type Found_ = Result<Found, String>;
type Done_ = Result<Done, String>;

/// Looks something up. Working out pictures can take a while.
pub fn look(p: &Project, tool: &str, args: Value) -> Found_ {
    match tool {
        "get_project" => Ok(overview(p).into()),
        "get_shot" => look::shot(p, parse(args)?).map(Found::from),
        "find_drawings" => look::drawings(p, parse(args)?).map(Found::from),
        "get_film" => film::get(p, parse(args)?).map(Found::from),
        "view_frames" => look::frames(p, parse(args)?),
        _ => Err(format!("There is no action called {tool}")),
    }
}

/// Changes the project. If this fails, it may be half done: work on a copy.
/// `files` has what is in the files that [`files_in`] asked for, `mine` what
/// was drawn before. Drawing can take a while: [`paint`] and [`put`] do it in
/// two steps.
pub fn change(p: &mut Project, tool: &str, args: Value, files: &HashMap<String, Source>, mine: &mut Mine) -> Done_ {
    match tool {
        "change_project" => shots::project(p, parse(args)?),
        "add_shots" => shots::add(p, parse(args)?),
        "change_shots" => shots::change(p, parse(args)?),
        "add_layers" => shots::add_layers(p, parse(args)?),
        "change_layers" => shots::change_layers(p, parse(args)?),
        "set_timing" => shots::set_timing(p, parse(args)?),
        "change_drawings" => shots::change_drawings(p, parse(args)?),
        "draw" => put(p, paint(p, args, mine)?, mine),
        "move_layers" => motion::change(p, parse(args)?),
        "bake_motion" => motion::bake(p, parse(args)?),
        "delete" => shots::delete(p, parse(args)?),
        "add_clips" => film::add(p, parse(args)?, files),
        "change_clips" => film::change(p, parse(args)?),
        "set_markers" => film::markers(p, parse(args)?),
        "film_version" => film::version(p, parse(args)?),
        _ => Err(format!("There is no action called {tool}")),
    }
}

/// Reads the arguments of an action.
pub fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    let args = if args.is_null() { json!({}) } else { args };
    serde_json::from_value(args).map_err(|e| format!("That could not be understood: {e}"))
}

/// Most things of one kind in one answer.
const MOST: usize = 400;

/// Adds a list to an answer, cut short if it is too long to be read.
fn put_list(out: &mut Value, name: &str, mut list: Vec<Value>, hint: &str) {
    let left = list.len().saturating_sub(MOST);
    list.truncate(MOST);
    out[name] = list.into();
    if left > 0 {
        out["left_out"] = json!(format!("{left} more {name}. {hint}"));
    }
}

/// "1 shot", "2 shots".
fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

// ---- Frames ------------------------------------------------------------------

/// A frame as people count them, from 1.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(try_from = "i64")]
struct Frame(u32);

impl TryFrom<i64> for Frame {
    type Error = String;
    fn try_from(n: i64) -> Result<Frame, String> {
        match n {
            1..=0x7fff_ffff if n <= MAX_FRAME as i64 => Ok(Frame(n as u32 - 1)),
            _ => Err(format!("{n} is not a frame. Frames count from 1")),
        }
    }
}

/// A number of frames, at least 1.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(try_from = "i64")]
struct Length(u32);

impl TryFrom<i64> for Length {
    type Error = String;
    fn try_from(n: i64) -> Result<Length, String> {
        match n {
            1..=0x7fff_ffff if n <= MAX_FRAME as i64 => Ok(Length(n as u32)),
            _ => Err(format!("{n} is not a length. It is a number of frames, 1 or more")),
        }
    }
}

fn seconds(frames: u32, fps: f32) -> f64 {
    (frames as f64 / fps.max(0.01) as f64 * 100.0).round() / 100.0
}

/// 0.5 as 50.
fn percent(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 10.0
}

/// 50 as 0.5.
fn part(v: f32, most: f32, what: &str) -> Result<f32, String> {
    match v {
        v if (0.0..=most).contains(&v) => Ok(v / 100.0),
        v => Err(format!("{v} is not possible for {what}. It is in percent, from 0 to {most}")),
    }
}

// ---- Finding things ----------------------------------------------------------

fn id_of(kind: char, text: &str) -> Option<u64> {
    text.strip_prefix(kind)?.parse().ok()
}

/// The one with that name. Capitals do not matter, unless they have to.
fn by_name<'a>(names: impl Iterator<Item = &'a str> + Clone, name: &str, what: &str) -> Result<usize, String> {
    let exact = names.clone().enumerate().filter(|(_, n)| *n == name).map(|(i, _)| i);
    let exact: Vec<usize> = exact.collect();
    let loose = || {
        let name = name.trim().to_lowercase();
        names.clone().enumerate().filter(|(_, n)| n.trim().to_lowercase() == name).map(|(i, _)| i).collect()
    };
    let found: Vec<usize> = if exact.is_empty() { loose() } else { exact };
    match found[..] {
        [i] => Ok(i),
        [] => {
            let all: Vec<&str> = names.clone().take(30).collect();
            let more = if names.count() > 30 { ", …" } else { "" };
            Err(format!("There is no {what} “{name}”. There are: {}{more}", all.join(", ")))
        }
        _ => Err(format!("{} {what}s are called “{name}”. Use the id", found.len())),
    }
}

/// Finds a shot by its id or name.
pub fn find_shot(p: &Project, text: &str) -> Result<usize, String> {
    let id = id_of('s', text).and_then(|id| p.shots.iter().position(|s| s.id == id));
    id.map_or_else(|| by_name(p.shots.iter().map(|s| s.name.as_str()), text, "shot"), Ok)
}

/// Finds a layer: by its id in any shot, by its name in the shot given.
pub fn find_layer(p: &Project, shot: Option<&str>, text: &str) -> Result<(usize, usize), String> {
    let shot = shot.map(|s| find_shot(p, s)).transpose()?;
    if let Some(id) = id_of('l', text) {
        let found = p.shots.iter().enumerate().find_map(|(s, shot)| Some((s, shot.find(id)?)));
        if let Some(found) = found {
            return match shot {
                Some(s) if s != found.0 => Err(format!("{text} is in “{}”", p.shots[found.0].name)),
                _ => Ok(found),
            };
        }
    }
    let shot = match shot {
        Some(s) => s,
        None if p.shots.len() == 1 => 0,
        None => return Err(format!("There is no layer {text}. To find one by its name, say in which shot")),
    };
    Ok((shot, find_layer_in(&p.shots[shot], text)?))
}

fn find_layer_in(shot: &Shot, text: &str) -> Result<usize, String> {
    let id = id_of('l', text).and_then(|id| shot.find(id));
    id.map_or_else(
        || by_name(shot.layers.iter().rev().map(|l| l.name.as_str()), text, "layer").map(|i| shot.layers.len() - 1 - i),
        Ok,
    )
}

/// Finds a drawing by its id: shot, layer and drawing.
fn find_drawing(p: &Project, text: &str) -> Result<(usize, usize, usize), String> {
    let id = id_of('d', text).ok_or_else(|| format!("“{text}” is not the id of a drawing, such as d12"))?;
    let in_layer = |l: &Layer| l.instances.iter().position(|i| i.id == id);
    let in_shot = |s: &Shot| s.layers.iter().enumerate().find_map(|(l, layer)| Some((l, in_layer(layer)?)));
    let found = p.shots.iter().enumerate().find_map(|(s, shot)| in_shot(shot).map(|(l, i)| (s, l, i)));
    found.ok_or_else(|| format!("There is no drawing {text} any more"))
}

fn find_clip(cut: &Cut, text: &str) -> Result<u64, String> {
    let id = id_of('c', text).ok_or_else(|| format!("“{text}” is not the id of a clip, such as c12"))?;
    cut.strip(id).map(|s| s.id).ok_or_else(|| format!("There is no clip {text} in “{}”", cut.name))
}

fn colour_name(tag: u8) -> &'static str {
    TAG_NAMES[tag as usize % TAG_NAMES.len()]
}

fn colour(name: &str) -> Result<u8, String> {
    by_name(TAG_NAMES.into_iter(), name, "colour label").map(|i| i as u8)
}

fn blend(name: &str) -> Result<BlendMode, String> {
    by_name(BlendMode::ALL.iter().map(|b| b.label()), name, "blend mode").map(|i| BlendMode::ALL[i])
}

/// `#rrggbb`.
fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn from_hex(text: &str) -> Result<[u8; 3], String> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    let read = |i: usize| u8::from_str_radix(digits.get(i * 2..i * 2 + 2)?, 16).ok();
    match (digits.len(), read(0), read(1), read(2)) {
        (6, Some(r), Some(g), Some(b)) => Ok([r, g, b]),
        _ => Err(format!("“{text}” is not a colour. Write it like #ff8800")),
    }
}

/// A name from outside, without what would break a line of the program.
fn clean(name: &str) -> String {
    let one_line: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    one_line.trim().chars().take(200).collect()
}

/// Names of modes, for schemas.
fn names<T: Copy>(all: &[T], label: impl Fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(|a| label(*a)).collect()
}

fn blend_names() -> Vec<&'static str> {
    names(&BlendMode::ALL, BlendMode::label)
}
