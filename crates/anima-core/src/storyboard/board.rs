//! What a `.sboard` says: which shots there are, which drawings are seen when
//! in which layers, and how layers and cameras move.
//!
//! It is XML. Everything that takes time is a `scene` with an id: the one
//! named by `timeline` lists the shots, a shot lists its panels, a panel its
//! drawings. The list is a column of `warpSeq` (another scene) or `elementSeq`
//! (a drawing), both with the frames they are seen in, counted from one.
//! `module`s say what is done with it: `READ` is a layer, `PEG` moves what is
//! linked to it (a group of layers, or the camera), `CAMERA` looks at it. Any
//! number in a module can follow a column with a curve instead.

use std::collections::HashMap;

use super::tvg::Affine;
use super::xml::{unescape, Doc, Elem};
use crate::doc::MAX_FRAME;

/// How many units of a drawing the frame is high at the usual angle of view.
const FRAME: f64 = 3750.0;
/// How far the camera is from the paper, and the tangent of half the angle it
/// sees at that.
const AWAY: f64 = 12.0;
const HALF_VIEW: f64 = 0.375;

pub(super) struct Board {
    pub size: (u32, u32),
    pub fps: f32,
    pub shots: Vec<Shot>,
    /// Files of drawings, from the project's folder on.
    pub files: Vec<String>,
    /// From drawings to the canvas.
    pub to_canvas: Affine,
    /// Sounds in the timeline: the file, and the frame it begins at if that is
    /// said in a way that is understood.
    pub sounds: Vec<(String, Option<u32>)>,
    /// Kinds of transitions other than a dissolve, with the shot they lead to.
    pub transitions: Vec<(String, String)>,
}

pub(super) struct Shot {
    pub name: String,
    /// Where it is in the film.
    pub start: u32,
    pub len: u32,
    /// Its first frames lie over the last ones of the shot before.
    pub dissolve: bool,
    pub camera: Camera,
    pub panels: Vec<Panel>,
}

pub(super) struct Panel {
    /// In the shot.
    pub start: u32,
    pub len: u32,
    /// The first of its own frames that is seen.
    pub from: u32,
    /// The topmost first.
    pub layers: Vec<Layer>,
    /// What stands below the picture, each with what it is about.
    pub captions: Vec<(String, String)>,
}

pub(super) struct Layer {
    pub name: String,
    /// The groups it is in, the outermost first.
    pub groups: Vec<String>,
    pub hidden: bool,
    /// Stays in the same place of the frame when the camera moves.
    pub pinned: bool,
    pub opacity: Track,
    /// What moves it, itself first and then the groups it is in.
    pub pegs: Vec<Peg>,
    /// First frame, frame after the last one, and which of the files.
    pub drawings: Vec<(u32, u32, usize)>,
}

/// A number over time.
#[derive(Clone, Default)]
pub(super) struct Track {
    value: f64,
    curve: Vec<Point>,
}

/// A key of a curve, with its handles as steps from it.
#[derive(Clone, Copy)]
struct Point {
    at: f64,
    value: f64,
    before: (f64, f64),
    after: (f64, f64),
    /// Stays as it is until the next one.
    holds: bool,
}

/// Moves, turns and scales what is linked to it.
#[derive(Clone, Default)]
pub(super) struct Peg {
    place: [Track; 3],
    path: Option<Path>,
    scale: [Track; 2],
    turn: Track,
    skew: Track,
    pivot: (f64, f64),
    /// From the units of the board to those of drawings.
    unit: (f64, f64),
}

#[derive(Clone)]
struct Path {
    first: [f64; 3],
    /// From key to key, with their frames: places close together, each with
    /// how far it is from the key along the path.
    parts: Vec<(f64, f64, Vec<([f64; 3], f64)>)>,
    /// How much of the path is behind at a time, 0 to 1.
    gone: Track,
}

#[derive(Clone, Default)]
pub(super) struct Camera {
    pub pegs: Vec<Peg>,
}

impl Board {
    /// None if it is no storyboard.
    pub(super) fn read(doc: &Doc) -> Option<Board> {
        let root = doc.root();
        let options = root.find("options")?;
        let size = options.find("resolution")?;
        let (w, h) = size.raw("size")?.split_once(',')?;
        let size_px: (u32, u32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
        let fps = options.find("framerate").and_then(|e| e.number("val")).unwrap_or(24.0);
        // The camera can have another angle of view than drawings are made for.
        let view = size.number("fov").filter(|v| (1.0..179.0).contains(v));
        let wide = view.map_or(1.0, |v| (v.to_radians() / 2.0).tan() / HALF_VIEW);
        // It is often written with too few digits. Bitmaps stay sharp without
        // a scale so near to one.
        let wide = if (wide - 1.0).abs() < 1e-3 { 1.0 } else { wide };
        let k = size_px.1 as f64 / (FRAME * wide);
        let to_canvas = Affine([k, 0.0, 0.0, -k, size_px.0 as f64 / 2.0, size_px.1 as f64 / 2.0]);

        let metrics = options.find("metrics");
        let metric = |key: &str, usual: f64| metrics.and_then(|m| m.number(key)).filter(|v| *v > 0.0).unwrap_or(usual);
        let high = FRAME / metric("numberOfUnitsY", 24.0);
        let wide =
            FRAME / metric("numberOfUnitsX", 24.0) * metric("unitAspectRatioX", 4.0) / metric("unitAspectRatioY", 3.0);

        let scenes: HashMap<&str, Elem> = root.all("scenes").filter_map(|s| Some((s.raw("id")?, s))).collect();
        let first = root.all("timeline").find_map(|t| scenes.get(t.raw("id")?).copied());
        let top = first.or_else(|| root.all("scenes").find(|s| s.raw("name") == Some("Top")))?;

        let mut files = Files { elements: HashMap::new(), known: HashMap::new(), list: Vec::new() };
        for e in root.all("elements") {
            let folder = [e.attr("rootFolder"), e.attr("elementFolder").or(e.attr("elementName"))];
            let folder: Vec<String> =
                folder.into_iter().flatten().filter(|f| !f.is_empty()).map(|f| f.into()).collect();
            if let (Some(id), Some(name)) = (e.raw("id"), e.attr("elementName")) {
                files.elements.insert(id, format!("{}/{name}-", folder.join("/")));
            }
        }
        let titles: HashMap<&str, String> = root
            .all("metas")
            .find_map(|m| m.find("scenePanelInfoFieldList"))
            .into_iter()
            .flat_map(|l| l.children())
            .filter_map(|f| Some((f.raw("id")?, f.attr("name")?.into())))
            .collect();

        let mut out = Board {
            size: size_px,
            fps: fps as f32,
            shots: Vec::new(),
            files: Vec::new(),
            to_canvas,
            sounds: sounds(top),
            transitions: Vec::new(),
        };
        let mut names = Vec::new();
        for column in columns(top) {
            // Lies over the end of the last shot and the start of the next.
            let mut blend = None;
            for e in column.children() {
                match e.name() {
                    "transitionSeq" => blend = Some(e.attr("type").unwrap_or_default()),
                    "warpSeq" => {
                        let Some(scene) = e.raw("id").and_then(|id| scenes.get(id)) else { continue };
                        let Some((start, end)) = span(e) else { continue };
                        let blend = blend.take();
                        let mut shot = shot(*scene, &scenes, &mut files, &titles, (wide, high));
                        (shot.start, shot.len) = (start, end - start);
                        shot.dissolve = blend.is_some();
                        names.push(shot_name(*scene, out.shots.len()));
                        out.shots.push(shot);
                        if let Some(kind) = blend.filter(|k| k != "Dissolve") {
                            out.transitions.push((kind.into(), names.last()?.1.clone()));
                        }
                    }
                    _ => {}
                }
            }
        }
        // Shots of two sequences can have the same name.
        let mut seen: Vec<&str> = names.iter().map(|n| n.1.as_str()).collect();
        seen.sort_unstable();
        let twice = seen.windows(2).any(|w| w[0] == w[1]);
        for (shot, (sequence, name)) in out.shots.iter_mut().zip(names) {
            shot.name = if twice && !sequence.is_empty() { format!("{sequence}-{name}") } else { name };
        }
        out.files = files.list;
        Some(out)
    }

    /// Where the camera is: its centre on the canvas, how near it is and how
    /// far it is turned, clockwise in degrees.
    pub(super) fn camera(&self, camera: &Camera, frame: f64) -> ((f64, f64), f64, f64) {
        let (m, z) = chain(&camera.pegs, frame);
        let [a, b, ..] = m.0;
        let near = AWAY / (AWAY + z).max(0.01) / a.hypot(b).max(1e-6);
        let centre = self.to_canvas.apply(m.apply((0.0, 0.0)));
        (centre, near, -b.atan2(a).to_degrees())
    }

    /// Takes a drawing in a layer to the canvas. `at` is the frame of the
    /// panel, `seen` that of the shot.
    pub(super) fn place(&self, layer: &Layer, at: f64, camera: &Camera, seen: f64) -> Affine {
        let (mut m, z) = chain(&layer.pegs, at);
        if z != 0.0 {
            // Nearer to the camera it is bigger, and further from its centre.
            let (eye, height) = chain(&camera.pegs, seen);
            let (x, y) = eye.apply((0.0, 0.0));
            let height = AWAY + height;
            let k = height / (height - z).max(0.01);
            m = m.then(&Affine([k, 0.0, 0.0, k, x * (1.0 - k), y * (1.0 - k)]));
        }
        m.then(&self.to_canvas)
    }
}

/// All of them after each other, and how near to the camera that brings it.
fn chain(pegs: &[Peg], frame: f64) -> (Affine, f64) {
    pegs.iter().fold((Affine::IDENTITY, 0.0), |(m, z), p| {
        let (next, more) = p.at(frame);
        (m.then(&next), z + more)
    })
}

/// The drawings that are asked for, each once.
struct Files<'a> {
    /// Their names up to that of the drawing.
    elements: HashMap<&'a str, String>,
    known: HashMap<(&'a str, &'a str), usize>,
    list: Vec<String>,
}

impl<'a> Files<'a> {
    fn get(&mut self, element: &'a str, drawing: &'a str) -> Option<usize> {
        if let Some(i) = self.known.get(&(element, drawing)) {
            return Some(*i);
        }
        let name = format!("{}{}.tvg", self.elements.get(element)?, unescape(drawing));
        self.list.push(name);
        self.known.insert((element, drawing), self.list.len() - 1);
        Some(self.list.len() - 1)
    }
}

/// The columns that say what is seen.
fn columns<'d>(scene: Elem<'d>) -> impl Iterator<Item = Elem<'d>> {
    scene.all("columns").filter(|c| c.raw("type") == Some("0"))
}

/// The frames `exposures` names, from zero: the first and the one after the
/// last.
fn span(e: Elem) -> Option<(u32, u32)> {
    let text = e.raw("exposures")?;
    let (a, b) = text.split_once('-').unwrap_or((text, text));
    let (a, b): (u32, u32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (1..=b).contains(&a).then_some((a - 1, b)).filter(|_| b <= MAX_FRAME)
}

/// Its sequence and its own name.
fn shot_name(scene: Elem, before: usize) -> (String, String) {
    let info = scene.all("metas").find_map(|m| m.find("sceneInfo"));
    let get = |key: &str| info.and_then(|i| i.attr(key)).unwrap_or_default().trim().to_owned();
    let name = Some(get("name")).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{}", before + 1));
    (get("sequenceName"), name)
}

fn shot<'a>(
    scene: Elem<'a>,
    scenes: &HashMap<&'a str, Elem<'a>>,
    files: &mut Files<'a>,
    titles: &HashMap<&'a str, String>,
    unit: (f64, f64),
) -> Shot {
    let modules = Modules::new(scene, unit);
    let camera = modules.list.iter().find(|m| m.raw("type") == Some("CAMERA"));
    let pegs = camera.and_then(|c| c.raw("name")).map(|name| modules.above(name)).unwrap_or_default();
    let mut panels = Vec::new();
    for e in columns(scene).flat_map(|c| c.children()).filter(|e| e.name() == "warpSeq") {
        let (Some((start, end)), Some(scene)) = (span(e), e.raw("id").and_then(|id| scenes.get(id))) else { continue };
        let from = e.number("start").filter(|v| *v >= 1.0).map_or(0, |v| v as u32 - 1);
        panels.push(Panel {
            start,
            len: end - start,
            from,
            layers: layers(*scene, files, unit),
            captions: captions(*scene, titles),
        });
    }
    panels.sort_by_key(|p| p.start);
    let camera = Camera { pegs: pegs.into_iter().map(|(_, peg, _)| peg).collect() };
    Shot { name: String::new(), start: 0, len: 0, dissolve: false, camera, panels }
}

/// The modules of a scene and what is linked to what.
struct Modules<'a> {
    list: Vec<Elem<'a>>,
    /// What a module is moved by.
    links: HashMap<&'a str, &'a str>,
    /// The same from the other side: what a module moves, the topmost first.
    below: HashMap<&'a str, Vec<&'a str>>,
    columns: HashMap<&'a str, Elem<'a>>,
    unit: (f64, f64),
}

impl<'a> Modules<'a> {
    fn new(scene: Elem<'a>, unit: (f64, f64)) -> Self {
        let named = |c: Elem<'a>| Some((c.raw("name")?, c));
        let links = || scene.all("rootgroup/linkedlist").filter_map(|l| Some((l.raw("in")?, l.raw("out")?)));
        let mut below: HashMap<_, Vec<_>> = HashMap::new();
        links().for_each(|(name, by)| below.entry(by).or_default().push(name));
        Modules {
            list: scene.all("rootgroup/nodeslist").filter(|m| m.name() == "module").collect(),
            links: links().collect(),
            below,
            columns: scene.all("columns").filter_map(named).collect(),
            unit,
        }
    }

    /// The layers, the topmost first. Those of a group are where the group is,
    /// in the order of its links, whatever their own place in the list.
    fn layers(&self) -> Vec<Elem<'a>> {
        let place: HashMap<_, _> =
            self.list.iter().enumerate().filter_map(|(i, m)| Some((m.raw("name")?, i))).collect();
        let grouped = |m: &Elem| {
            let by = m.raw("name").and_then(|n| place.get(self.links.get(n)?));
            by.is_some_and(|i| self.list[*i].raw("type") == Some("PEG"))
        };
        let mut out = Vec::new();
        let mut seen = vec![false; self.list.len()];
        let mut todo: Vec<usize> = (0..self.list.len()).rev().filter(|i| !grouped(&self.list[*i])).collect();
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            match self.list[i].raw("type") {
                Some("READ") => out.push(self.list[i]),
                Some("PEG") => {
                    let below = self.list[i].raw("name").and_then(|n| self.below.get(n));
                    todo.extend(below.into_iter().flatten().rev().filter_map(|n| place.get(n)));
                }
                _ => {}
            }
        }
        out
    }

    /// The pegs that move a module, the nearest first, with their names and
    /// whether they are switched on.
    fn above(&self, name: &str) -> Vec<(&'a str, Peg, bool)> {
        let mut out = Vec::new();
        let mut at = name;
        // A ring of links would never end.
        while let Some(next) = self.links.get(at).filter(|_| out.len() < 32) {
            at = next;
            let Some(m) = self.list.iter().find(|m| m.raw("name") == Some(next)) else { break };
            if m.raw("type") == Some("PEG") {
                out.push((*next, self.peg(*m, "position"), is_on(*m)));
            }
        }
        out
    }

    fn peg(&self, module: Elem<'a>, place: &str) -> Peg {
        let Some(attrs) = module.find("attrs") else { return Peg::default() };
        let at = |path: &str, usual: f64| self.track(attrs.find(path), usual);
        let still = |path: &str| attrs.find(path).and_then(|e| e.number("val")).unwrap_or(0.0);
        let path = attrs.find(&format!("{place}/attr3dpath")).and_then(|e| self.columns.get(e.raw("col")?));
        let together = attrs.find("scale/separate").and_then(|e| e.raw("val")) == Some("false");
        let scale = if together { ["scale/xy"; 2] } else { ["scale/x", "scale/y"] };
        Peg {
            place: ["x", "y", "z"].map(|c| at(&format!("{place}/{c}"), 0.0)),
            path: path.and_then(|c| Path::new(*c)),
            scale: scale.map(|p| at(p, 1.0)),
            turn: at("rotation/anglez", 0.0),
            skew: at("skew", 0.0),
            pivot: (still("pivot/x"), still("pivot/y")),
            unit: self.unit,
        }
    }

    fn track(&self, attr: Option<Elem<'a>>, usual: f64) -> Track {
        let Some(attr) = attr else { return Track { value: usual, curve: Vec::new() } };
        let column = attr.raw("col").and_then(|c| self.columns.get(c));
        Track { value: attr.number("val").unwrap_or(usual), curve: column.map(|c| curve(*c)).unwrap_or_default() }
    }
}

fn is_on(module: Elem) -> bool {
    module.find("options/disabled").and_then(|e| e.raw("val")) != Some("true")
}

fn layers<'a>(scene: Elem<'a>, files: &mut Files<'a>, unit: (f64, f64)) -> Vec<Layer> {
    let modules = Modules::new(scene, unit);
    let mut out = Vec::new();
    for m in modules.layers() {
        let (Some(name), Some(attrs)) = (m.raw("name"), m.find("attrs")) else { continue };
        let above = modules.above(name);
        let column = attrs.find("drawing/element").and_then(|e| modules.columns.get(e.raw("col")?));
        let mut drawings = Vec::new();
        for e in column.into_iter().flat_map(|c| c.children()).filter(|e| e.name() == "elementSeq") {
            let file = e.raw("id").zip(e.raw("val")).and_then(|(id, val)| files.get(id, val));
            if let (Some((start, end)), Some(file)) = (span(e), file) {
                drawings.push((start, end, file));
            }
        }
        drawings.sort_unstable();
        out.push(Layer {
            name: unescape(name).into(),
            groups: above.iter().rev().map(|(name, ..)| unescape(name).into()).collect(),
            hidden: !is_on(m) || above.iter().any(|(_, _, on)| !on),
            pinned: attrs.find("cameraAlignment").and_then(|e| e.raw("val")).is_some_and(|v| v.starts_with("PIN")),
            opacity: modules.track(attrs.find("opacity"), 100.0),
            pegs: std::iter::once(modules.peg(m, "offset")).chain(above.into_iter().map(|(_, p, _)| p)).collect(),
            drawings,
        });
    }
    out
}

/// The fields below a panel that have something in them.
fn captions(scene: Elem, titles: &HashMap<&str, String>) -> Vec<(String, String)> {
    let fields = scene.all("metas").find_map(|m| m.find("infoFields"));
    let mut out = Vec::new();
    for f in fields.into_iter().flat_map(|f| f.children()) {
        let text = plain(&f.attr("value").unwrap_or_default());
        if !text.is_empty() {
            out.push((f.raw("id").and_then(|id| titles.get(id)).cloned().unwrap_or_default(), text));
        }
    }
    out
}

/// The words of a text that is written as a web page.
fn plain(text: &str) -> String {
    let body = text.find("<body").map_or(text, |at| &text[at..]);
    if !body.contains('<') {
        return unescape(body).trim().into();
    }
    let mut out = String::new();
    let mut rest = body;
    while let Some(at) = rest.find('<') {
        out.push_str(&unescape(&rest[..at]));
        let end = rest[at..].find('>').map_or(rest.len(), |end| at + end + 1);
        // Paragraphs and lines are kept apart, words in bold are not.
        if ["</p", "<br", "</li", "</div"].iter().any(|t| rest[at..].starts_with(t)) {
            out.push(' ');
        }
        rest = &rest[end..];
    }
    out.push_str(&unescape(rest));
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// No board with sounds was at hand, so this takes what looks like one: an
/// entry in a sound column that names a sound file, at the frames it gives.
fn sounds(top: Elem) -> Vec<(String, Option<u32>)> {
    let mut out = Vec::new();
    let mut todo: Vec<Elem> = top.all("columns").filter(|c| c.raw("type") == Some("1")).collect();
    while let Some(e) = todo.pop() {
        todo.extend(e.children());
        let file = e.attrs().map(|(_, v)| unescape(v)).find(|v| is_sound(v));
        out.extend(file.map(|f| (f.replace('\\', "/"), span(e).map(|s| s.0))));
    }
    out.reverse();
    out
}

pub(super) fn is_sound(name: &str) -> bool {
    let end = name.rsplit_once('.').map_or("", |(_, end)| end).to_ascii_lowercase();
    ["wav", "mp3", "aif", "aiff", "m4a", "ogg", "flac"].contains(&end.as_str())
}

fn curve(column: Elem) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::new();
    // How many frames a key is eased for: after it, and before it.
    let mut eases: Vec<(f64, f64)> = Vec::new();
    for p in column.all("points") {
        let (Some(at), Some(value)) = (p.number("x"), p.number("y")) else { continue };
        // `lhx` and so on would be the steps, but not in the curve of a path.
        let step = |x: &str, y: &str| (p.number(x).map_or(0.0, |v| v - at), p.number(y).map_or(0.0, |v| v - value));
        if out.last().is_none_or(|l| l.at < at) {
            let (before, after) = (step("lx", "ly"), step("rx", "ry"));
            out.push(Point { at, value, before, after, holds: p.raw("constSeg") == Some("true") });
            eases.push((frames(p, "easeIn"), frames(p, "easeOut")));
        }
    }
    eased(out, &eases)
}

/// Velocities can be written as `easeIn="frames,angle"` instead of handles. Going
/// by the angles, `easeIn` points on from its key and `easeOut` back from it.
fn frames(p: Elem, name: &str) -> f64 {
    let first = p.raw(name).and_then(|v| v.split(',').next()?.trim().parse::<f64>().ok());
    first.filter(|v| v.is_finite()).map_or(0.0, |v| v.max(0.0))
}

/// Even speed in between, and a third of the way at an end that is eased. This
/// was found by measuring where the camera is in the pictures of real boards.
fn eased(points: Vec<Point>, eases: &[(f64, f64)]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(points.len());
    for (i, mut b) in points.into_iter().enumerate() {
        if let Some(a) = out.last_mut().filter(|a| !a.holds) {
            let long = b.at - a.at;
            let (from, to) = (eases[i - 1].0, eases[i].1);
            // Two that would overlap share the time there is.
            let fit = (long / (from + to).max(1e-9)).min(1.0);
            let (from, to) = (from * fit, to * fit);
            let speed = (b.value - a.value) / (long - (from + to) * 2.0 / 3.0);
            let (start, first) = (a.at, a.value);
            let still = (0.0, 0.0);
            if from > 0.0 {
                a.after = (from / 3.0, 0.0);
                let part = speed * from / 3.0;
                let before = (-from / 3.0, -part);
                out.push(Point { at: start + from, value: first + part, before, after: still, holds: false });
            }
            if to > 0.0 {
                let part = speed * to / 3.0;
                let after = (to / 3.0, part);
                out.push(Point { at: b.at - to, value: b.value - part, before: still, after, holds: false });
                b.before = (-to / 3.0, 0.0);
            }
        }
        out.push(b);
    }
    out
}

impl Track {
    pub(super) fn at(&self, frame: f64) -> f64 {
        let (Some(first), Some(last)) = (self.curve.first(), self.curve.last()) else { return self.value };
        if frame <= first.at {
            return first.value;
        }
        if frame >= last.at {
            return last.value;
        }
        let next = self.curve.partition_point(|p| p.at <= frame);
        let (a, b) = (&self.curve[next - 1], &self.curve[next]);
        if a.holds {
            return a.value;
        }
        let long = b.at - a.at;
        // A handle that reaches past the next key would turn time around.
        let h = (a.after.0.clamp(0.0, long), a.after.1);
        let g = (b.before.0.clamp(-long, 0.0), b.before.1);
        let along = |from: f64, h: f64, g: f64, to: f64, t: f64| {
            let u = 1.0 - t;
            u * u * u * from + 3.0 * u * u * t * (from + h) + 3.0 * u * t * t * (to + g) + t * t * t * to
        };
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..40 {
            let mid = (low + high) / 2.0;
            if along(a.at, h.0, g.0, b.at, mid) < frame {
                low = mid;
            } else {
                high = mid;
            }
        }
        along(a.value, h.1, g.1, b.value, (low + high) / 2.0)
    }

    pub(super) fn is_still(&self) -> bool {
        self.curve.len() < 2
    }
}

impl Path {
    fn new(column: Elem) -> Option<Path> {
        let mut keys: Vec<(f64, [f64; 3])> = Vec::new();
        for p in column.all("path3D/points") {
            let mut parts = p.raw("val")?.split(',').map(|v| v.trim().parse::<f64>().ok().filter(|v| v.is_finite()));
            let at = [parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0.0)];
            let time = p.number("lockedInTime").unwrap_or(1.0);
            if keys.last().is_none_or(|l| l.0 < time) {
                keys.push((time, at));
            }
        }
        let far = |a: [f64; 3], b: [f64; 3]| (0..3).map(|c| (b[c] - a[c]).powi(2)).sum::<f64>().sqrt();
        let long: Vec<f64> = keys.windows(2).map(|k| far(k[0].1, k[1].1)).collect();
        let step = |i: usize, c: usize| keys[i + 1].1[c] - keys[i].1[c];
        // Which way it goes at a key: between the ways to both neighbours, more
        // like that to the nearer one. This and the ends were found by trying
        // what gives the camera frames that Storyboard Pro shows.
        let inner = |i: usize| -> [f64; 3] {
            let whole = (long[i - 1] + long[i]).max(1e-9);
            std::array::from_fn(|c| (step(i - 1, c) * long[i] + step(i, c) * long[i - 1]) / whole)
        };
        // At an end, so that it bends evenly up to the next key.
        let end = |i: usize, next: [f64; 3]| -> [f64; 3] { std::array::from_fn(|c| 2.0 * step(i, c) - next[c]) };
        let n = keys.len();
        let mut parts = Vec::new();
        for i in 1..n {
            let (a, b) = (keys[i - 1].1, keys[i].1);
            let mut points = vec![(a, 0.0)];
            let (m, k, steps) = match n {
                2 => ([0.0; 3], [0.0; 3], 1),
                _ if i == 1 => (end(0, inner(1)), inner(1), 32),
                _ if i == n - 1 => (inner(i - 1), end(i - 1, inner(i - 1)), 32),
                _ => (inner(i - 1), inner(i), 32),
            };
            for s in 1..=steps {
                let t = s as f64 / steps as f64;
                let (t2, t3) = (t * t, t * t * t);
                let p = std::array::from_fn(|c| {
                    (2.0 * t3 - 3.0 * t2 + 1.0) * a[c]
                        + (t3 - 2.0 * t2 + t) * m[c]
                        + (3.0 * t2 - 2.0 * t3) * b[c]
                        + (t3 - t2) * k[c]
                });
                let last = points[points.len() - 1];
                points.push((p, last.1 + far(last.0, p)));
            }
            parts.push((keys[i - 1].0, keys[i].0, points));
        }
        let gone = Track { value: 0.0, curve: column.find("velocity").map(curve).unwrap_or_default() };
        Some(Path { first: keys.first()?.1, parts, gone })
    }

    fn at(&self, frame: f64) -> [f64; 3] {
        let Some((from, to, points)) = self.parts.iter().take_while(|p| p.0 <= frame).last() else { return self.first };
        let frame = frame.min(*to);
        // How much of this part is behind. The curve says it for the whole
        // path, but does not always know its length, and the keys are exact.
        let (a, b) = (self.gone.at(*from), self.gone.at(*to));
        let k = if b != a { (self.gone.at(frame) - a) / (b - a) } else { (frame - from) / (to - from) };
        let far = k.clamp(0.0, 1.0) * points[points.len() - 1].1;
        let next = points.partition_point(|p| p.1 < far).min(points.len() - 1);
        let (b, a) = (points[next], points[next.saturating_sub(1)]);
        let k = if b.1 > a.1 { (far - a.1) / (b.1 - a.1) } else { 1.0 };
        std::array::from_fn(|c| a.0[c] + (b.0[c] - a.0[c]) * k)
    }

    fn points(&self) -> impl Iterator<Item = &[f64; 3]> {
        std::iter::once(&self.first).chain(self.parts.iter().flat_map(|p| p.2.iter().map(|p| &p.0)))
    }
}

impl Peg {
    /// In the units of drawings, and how much nearer to the camera.
    fn at(&self, frame: f64) -> (Affine, f64) {
        let [x, y, z] = match &self.path {
            Some(path) => path.at(frame),
            None => [0, 1, 2].map(|c| self.place[c].at(frame)),
        };

        let (px, py) = (self.pivot.0 * self.unit.0, self.pivot.1 * self.unit.1);
        let (sx, sy) = (self.scale[0].at(frame), self.scale[1].at(frame));
        let (sin, cos) = self.turn.at(frame).to_radians().sin_cos();
        let skew = self.skew.at(frame).to_radians().tan();
        let m = Affine([1.0, 0.0, 0.0, 1.0, -px, -py])
            .then(&Affine([sx, 0.0, 0.0, sy, 0.0, 0.0]))
            .then(&Affine([1.0, 0.0, -skew, 1.0, 0.0, 0.0]))
            .then(&Affine([cos, sin, -sin, cos, 0.0, 0.0]))
            .then(&Affine([1.0, 0.0, 0.0, 1.0, px + x * self.unit.0, py + y * self.unit.1]));
        (m, z)
    }

    fn is_still(&self) -> bool {
        let tracks = [&self.turn, &self.skew].into_iter().chain(&self.scale);
        tracks.into_iter().all(Track::is_still)
            && self.path.as_ref().map_or(self.place.iter().all(Track::is_still), |p| p.parts.is_empty())
    }

    /// Whether it is nearer to the camera or further away than the paper.
    fn is_off(&self) -> bool {
        let off = |v: f64| v != 0.0;
        match &self.path {
            Some(p) => p.points().any(|p| off(p[2])),
            None => off(self.place[2].value) || self.place[2].curve.iter().any(|p| off(p.value)),
        }
    }
}

impl Layer {
    /// Whether it stays where it is, also seen from a camera that moves.
    pub(super) fn is_still(&self, camera: &Camera) -> bool {
        self.pegs.iter().all(Peg::is_still)
            && (camera.pegs.iter().all(Peg::is_still) || !self.pegs.iter().any(Peg::is_off))
    }

    /// The point it is turned and scaled around, as it is drawn.
    pub(super) fn pivot(&self) -> (f64, f64) {
        self.pegs.first().map_or((0.0, 0.0), |p| (p.pivot.0 * p.unit.0, p.pivot.1 * p.unit.1))
    }
}

impl Camera {
    pub(super) fn is_still(&self) -> bool {
        self.pegs.iter().all(Peg::is_still)
    }
}
