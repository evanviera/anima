//! Drawing with strokes. Whoever draws here keeps to layers of their own, so
//! that nothing the user drew is ever painted on.

use super::look::drawing;
use super::shots::unlocked;
use super::*;
use crate::brush::{builtin, Brush, InputSample, Stroke, StrokeMode, StrokeParams};
use crate::color::Rgb;
use crate::doc::Instance;
use crate::geom::IRect;
use crate::image::Image;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

/// What was drawn with [`put`], as far as it is still as it was left.
#[derive(Clone, Debug, Default)]
pub struct Mine {
    layers: HashSet<u64>,
    /// [`Image::rev`]s. One that the user has drawn on has another.
    images: HashSet<u64>,
}

static BRUSHES: LazyLock<Vec<Brush>> = LazyLock::new(builtin);

/// Follows a pencil line well: thin ends, and thicker where it is pressed.
const USUAL: &str = "Ink Pen";
const MOST_STROKES: usize = 2000;
const MOST_POINTS: usize = 40_000;
/// All lines of one call together, in pixels.
const LONGEST: f32 = 2_000_000.0;
/// Length times width of all of them, so that it is done before the one who
/// asked gives up.
const MOST_INK: f32 = 200_000_000.0;
const SIZES: std::ops::RangeInclusive<f32> = 0.5..=500.0;
/// Pixels from one pen position to the next.
const STEP: f32 = 4.0;
const PRESSURE: f32 = 0.75;

pub fn tools() -> Vec<Tool> {
    let brushes: Vec<&str> = BRUSHES.iter().map(|b| b.name.as_str()).collect();
    let brush = json!({ "type": "string", "enum": brushes, "description": format!("{USUAL} if left out") });
    let size = json!({ "type": "number", "description": "Width in pixels. That of the brush if left out" });
    let colour = json!({ "type": "string", "description": "Such as #202020. Black if left out" });
    vec![Tool {
        name: "draw",
        title: "Draw",
        about: "Draws strokes with a brush, on a layer of your own. With shot and name it makes a new see-through \
                layer on top, with a drawing for each frame given. With the ids of drawings it goes on with those, \
                but only on a layer that this tool made, and not on a drawing that the user has changed since. \
                Positions are pixels of the canvas, from the top left. To clean up or follow a drawing, first look \
                at it closely with view_frames, with grid and a region for each part, and read the positions from \
                the grid. A curve goes through all of its points: a few well placed ones are smoother than many. \
                Draw one stroke for each line, as with a pen. Look at the result over the rough, then correct it.",
        kind: Kind::Changes,
        takes: json!({
            "shot": { "type": "string", "description": "For a new layer: id or name of the shot" },
            "name": { "type": "string", "description": "For a new layer: what it is called" },
            "brush": brush,
            "size": size,
            "colour": colour,
            "drawings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "frame": {
                            "type": "integer",
                            "description": "On a new layer: where the drawing begins. It is held until the next one, \
                                            the last one to the end. A single one without it is held for the whole shot",
                        },
                        "drawing": { "type": "string", "description": "Id of a drawing to go on with" },
                        "replace": { "type": "boolean", "description": "Take away what is on that drawing first" },
                        "strokes": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "points": {
                                        "type": "array",
                                        "items": { "type": "array", "items": { "type": "number" } },
                                        "description": "[x, y] or [x, y, pressure] with a pressure from 0 to 1. \
                                                        Without pressure the ends get thin. One point is a dot. If \
                                                        the last is the same as the first, the line is closed. A circle takes 8",
                                    },
                                    "straight": { "type": "boolean", "description": "Straight from point to point, with corners" },
                                    "erase": { "type": "boolean", "description": "Take away instead of drawing" },
                                    "brush": brush,
                                    "size": size,
                                    "colour": colour,
                                },
                                "required": ["points"],
                                "additionalProperties": false,
                            },
                        },
                    },
                    "required": ["strokes"],
                    "additionalProperties": false,
                },
            },
        }),
        needs: &["drawings"],
    }]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draw {
    shot: Option<String>,
    name: Option<String>,
    brush: Option<String>,
    size: Option<f32>,
    colour: Option<String>,
    drawings: Vec<Sheet>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sheet {
    frame: Option<Frame>,
    drawing: Option<String>,
    #[serde(default)]
    replace: bool,
    strokes: Vec<Line>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    points: Vec<Vec<f32>>,
    #[serde(default)]
    straight: bool,
    #[serde(default)]
    erase: bool,
    brush: Option<String>,
    size: Option<f32>,
    colour: Option<String>,
}

/// A stroke that is ready to be drawn.
struct Ready {
    pen: Vec<InputSample>,
    brush: Brush,
    color: Rgb,
    erase: bool,
}

/// What has been drawn, but is not in the project yet.
pub struct Painted {
    asked: Draw,
    strokes: usize,
    /// In the order of the drawings asked for: [`Image::rev`] of what was there
    /// before, and what is to be there.
    images: Vec<(u64, Arc<Image>)>,
}

/// Draws the strokes. With large brushes this takes a while, so the project is
/// left alone until [`put`].
pub fn paint(p: &Project, args: Value, mine: &Mine) -> Result<Painted, String> {
    let mut a: Draw = parse(args)?;
    let strokes: usize = a.drawings.iter().map(|d| d.strokes.len()).sum();
    let points: usize = a.drawings.iter().flat_map(|d| &d.strokes).map(|s| s.points.len()).sum();
    if strokes > MOST_STROKES || points > MOST_POINTS {
        return Err(format!("At most {MOST_STROKES} strokes and {MOST_POINTS} points at once"));
    }
    let way = |s: &Line| s.points.windows(2).map(|w| length(&w[0], &w[1])).sum::<f32>();
    let far: f32 = a.drawings.iter().flat_map(|d| &d.strokes).map(way).sum();
    if far > LONGEST {
        return Err(format!("That is too much at once: {far:.0} pixels of line, and at most {LONGEST}"));
    }
    let ready = |d: &Sheet| d.strokes.iter().map(|s| s.ready(&a)).collect::<Result<Vec<_>, _>>();
    let ready = a.drawings.iter().map(ready).collect::<Result<Vec<_>, _>>()?;
    let ink = |s: &Ready| s.pen.len() as f32 * STEP * s.brush.shape.size;
    if ready.iter().flatten().map(ink).sum::<f32>() > MOST_INK {
        return Err("That is too much at once with brushes as large as this. Do it in several calls".into());
    }
    let before: Vec<Arc<Image>> = match places(p, &a, mine)? {
        Places::New { shot, heads, .. } => {
            // Another project may have a shot of that name.
            a.shot = Some(format!("s{}", p.shots[shot].id));
            heads.iter().map(|_| Arc::default()).collect()
        }
        Places::There(list) => {
            list.iter().map(|(s, l, i)| p.shots[*s].layers[*l].instances[*i].image.clone()).collect()
        }
    };
    let mut images = Vec::new();
    for ((d, strokes), old) in a.drawings.iter().zip(&ready).zip(before) {
        let base = if d.replace { Arc::new(Image::new()) } else { old.clone() };
        images.push((old.rev(), brushed(p, &base, strokes)?));
    }
    Ok(Painted { asked: a, strokes, images })
}

/// Puts what was drawn into the project.
pub fn put(p: &mut Project, new: Painted, mine: &mut Mine) -> Result<Done, String> {
    let Painted { asked, strokes, images } = new;
    let revs: Vec<u64> = images.iter().map(|(_, image)| image.rev()).collect();
    let layers = match places(p, &asked, mine)? {
        Places::New { shot, name, heads } => {
            let mut list: Vec<_> = heads.into_iter().zip(images).map(|(head, (_, image))| (head, image)).collect();
            list.sort_by_key(|(head, _)| *head);
            let ends = list.iter().skip(1).map(|(head, _)| *head).chain([p.shots[shot].len()]).collect::<Vec<_>>();
            let start = list[0].0;
            let list = list.into_iter().zip(ends).map(|((head, image), end)| Instance::new(image, end - head));
            let layer = Layer::with_instances(name, start, list.collect());
            mine.layers.insert(layer.id);
            let s = p.shot_mut(shot);
            s.layers.push(Arc::new(layer));
            vec![(shot, s.layers.len() - 1)]
        }
        Places::There(list) => {
            let now = |(s, l, i): (usize, usize, usize)| p.shots[s].layers[l].instances[i].image.rev();
            if list.iter().zip(&images).any(|(at, (before, _))| now(*at) != *before) {
                return Err("It was changed in the meantime, so nothing was drawn. Look at it again".into());
            }
            let mut layers = Vec::new();
            for ((s, l, i), (_, image)) in list.into_iter().zip(images) {
                p.shot_mut(s).layer_mut(l).instances[i].image = image;
                if !layers.contains(&(s, l)) {
                    layers.push((s, l));
                }
            }
            layers
        }
    };
    mine.images.extend(revs);
    let mut list = Vec::new();
    for (s, l) in &layers {
        let (shot, layer) = (&p.shots[*s], &p.shots[*s].layers[*l]);
        let all = layer.instances.iter().enumerate().map(|(i, d)| drawing(d, layer.head(i)));
        let mut v = json!({ "shot": shot.name, "layer": format!("l{}", layer.id), "name": layer.name });
        put_list(&mut v, "drawings", all.collect(), "get_shot lists them");
        list.push(v);
    }
    let one = &p.shots[layers[0].0].layers[layers[0].1].name;
    let label = format!("Draw {} on “{one}”", count(strokes, "stroke"));
    Ok(Done { value: json!({ "strokes": strokes, "drawn_on": list }), label })
}

/// Where drawings go.
enum Places {
    /// On a new layer. `heads` are the frames they begin at, in the order in
    /// which they were asked for.
    New { shot: usize, name: String, heads: Vec<u32> },
    /// On drawings that are there: shot, layer and drawing.
    There(Vec<(usize, usize, usize)>),
}

fn places(p: &Project, a: &Draw, mine: &Mine) -> Result<Places, String> {
    if a.drawings.is_empty() {
        return Err("Say what to draw".into());
    }
    if a.drawings.iter().all(|d| d.drawing.is_none()) {
        let shot = a.shot.as_deref().ok_or("Say in which shot, or give the ids of drawings to go on with")?;
        let shot = find_shot(p, shot)?;
        let s = &p.shots[shot];
        let name = a.name.as_deref().map(clean).filter(|n| !n.is_empty()).ok_or("The new layer needs a name")?;
        if s.layers.len() >= 1000 {
            return Err("That would be too many layers".into());
        }
        let mut heads = Vec::new();
        for d in &a.drawings {
            match d.frame {
                Some(f) if f.0 >= s.len() => return Err(format!("“{}” ends with frame {}", s.name, s.len())),
                Some(f) if heads.contains(&f.0) => {
                    return Err(format!("There are two drawings for frame {}", f.0 + 1));
                }
                Some(f) => heads.push(f.0),
                None if a.drawings.len() == 1 => heads.push(0),
                None => return Err("Several drawings need a frame each".into()),
            }
        }
        return Ok(Places::New { shot, name, heads });
    }
    if a.shot.is_some() || a.name.is_some() {
        return Err("Either shot and name for a new layer, or the ids of drawings to go on with".into());
    }
    let mut list = Vec::new();
    for d in &a.drawings {
        let (Some(id), None) = (&d.drawing, d.frame) else {
            return Err("Either all drawings have an id, or none has. With an id there is no frame".into());
        };
        let at = find_drawing(p, id)?;
        if list.contains(&at) {
            return Err(format!("{id} is there twice"));
        }
        let layer = &p.shots[at.0].layers[at.1];
        unlocked(layer)?;
        let image = &layer.instances[at.2].image;
        let instead = "Draw on a new layer instead: give shot and name";
        if !mine.layers.contains(&layer.id) {
            let name = &layer.name;
            return Err(format!("“{name}” is not a layer that draw has made since the project was opened. {instead}"));
        }
        if !image.is_blank() && !mine.images.contains(&image.rev()) {
            return Err(format!("The user has changed {id}, so it is theirs now. {instead}"));
        }
        list.push(at);
    }
    Ok(Places::There(list))
}

fn brushed(p: &Project, base: &Arc<Image>, strokes: &[Ready]) -> Result<Arc<Image>, String> {
    let clip = p.sheet();
    let mut image = base.clone();
    for (i, s) in strokes.iter().enumerate() {
        let mode = if s.erase { StrokeMode::Erase } else { StrokeMode::Color };
        let params = StrokeParams { mode, seed: i as u64 + 1, ..StrokeParams::new(s.color, clip) };
        let mut stroke = Stroke::new(&s.brush, params, image.clone());
        s.pen.iter().for_each(|at| stroke.push(*at));
        stroke.finish();
        let mut out = Image::clone(&image);
        if stroke.render(&mut out).is_some() {
            image = Arc::new(out);
        }
    }
    let seen = image.content_bounds().intersect(&IRect::from_size(p.width, p.height));
    if seen.is_empty() && strokes.iter().any(|s| !s.erase) {
        return Err(format!("Nothing of that is on the canvas, which is {} × {} pixels", p.width, p.height));
    }
    Ok(image)
}

impl Line {
    /// What is not said here is as for all strokes.
    fn ready(&self, all: &Draw) -> Result<Ready, String> {
        let name = self.brush.as_deref().or(all.brush.as_deref()).unwrap_or(USUAL);
        let i = by_name(BRUSHES.iter().map(|b| b.name.as_str()), name, "brush")?;
        let mut brush = BRUSHES[i].clone();
        // The points are where the line has to go, not where a hand trembled.
        brush.smoothing = 0.0;
        match self.size.or(all.size) {
            Some(size) if !SIZES.contains(&size) => {
                return Err(format!(
                    "{size} is not possible as a size. It is from {} to {}",
                    SIZES.start(),
                    SIZES.end()
                ))
            }
            Some(size) => brush.set_size(size),
            None => {}
        }
        let color = self.colour.as_deref().or(all.colour.as_deref()).map_or(Ok([0; 3]), from_hex)?;
        let pen = pen(&self.points, self.straight)?;
        Ok(Ready { pen, brush, color: color.map(|c| c as f32 / 255.0), erase: self.erase })
    }
}

/// How the pen moves to draw a line through these points.
fn pen(points: &[Vec<f32>], straight: bool) -> Result<Vec<InputSample>, String> {
    let given = points.iter().any(|p| p.len() == 3);
    let mut at: Vec<[f32; 3]> = Vec::with_capacity(points.len());
    for p in points {
        let new = match p[..] {
            [x, y] => [x, y, PRESSURE],
            [x, y, pressure] => [x, y, pressure.clamp(0.0, 1.0)],
            _ => return Err("A point is [x, y] or [x, y, pressure]".into()),
        };
        // Far more than anyone can paint on.
        if new.iter().any(|v| v.abs() > 100_000.0) {
            return Err(format!("{}, {} is too far away", new[0], new[1]));
        }
        if at.last().is_none_or(|last| gap(last, &new) > 0.01) {
            at.push(new);
        }
    }
    let (Some(first), Some(last)) = (at.first(), at.last()) else {
        return Err("Every stroke needs points".into());
    };
    let closed = at.len() > 3 && gap(first, last) < 0.01;
    let mut line = vec![at[0]];
    for i in 1..at.len() {
        let (a, b) = (at[i - 1], at[i]);
        // Beyond an end the line would go on as it came.
        let past = |a: [f32; 3], b: [f32; 3]| [2.0 * a[0] - b[0], 2.0 * a[1] - b[1], a[2]];
        let before = if i > 1 {
            at[i - 2]
        } else if closed {
            at[at.len() - 2]
        } else {
            past(a, b)
        };
        let after = if i + 1 < at.len() {
            at[i + 1]
        } else if closed {
            at[1]
        } else {
            past(b, a)
        };
        let n = (gap(&a, &b) / STEP).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f32 / n as f32;
            let [x, y] =
                if straight { [0, 1].map(|c| a[c] + (b[c] - a[c]) * t) } else { curve(&before, &a, &b, &after, t) };
            line.push([x, y, a[2] + (b[2] - a[2]) * t]);
        }
    }
    let n = (line.len() - 1).max(1) as f32;
    let thin = !given && !closed && line.len() > 1;
    let sample = |(i, [x, y, pressure]): (usize, [f32; 3])| {
        let t = i as f32 / n;
        let ends = if thin { (0.25 + 0.75 * t.min(1.0 - t) / 0.18).min(1.0) } else { 1.0 };
        InputSample { x, y, pressure: pressure * ends, pen: true, time: i as f64 * 0.01, ..Default::default() }
    };
    Ok(line.into_iter().enumerate().map(sample).collect())
}

/// 0 if one of them is no point. [`pen`] says so.
fn length(a: &[f32], b: &[f32]) -> f32 {
    match (a, b) {
        ([x, y, ..], [u, v, ..]) => (x - u).hypot(y - v),
        _ => 0.0,
    }
}

fn gap(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Between `b` and `c` on a curve through all four. It is centripetal: points
/// at uneven distances make no loops or bumps.
fn curve(a: &[f32; 3], b: &[f32; 3], c: &[f32; 3], d: &[f32; 3], t: f32) -> [f32; 2] {
    let [ab, bc, cd] = [(a, b), (b, c), (c, d)].map(|(p, q)| gap(p, q).sqrt().max(0.01));
    let (t2, t3) = (t * t, t * t * t);
    [0, 1].map(|i| {
        let (a, b, c, d) = (a[i], b[i], c[i], d[i]);
        let from = c - b + bc * ((b - a) / ab - (c - a) / (ab + bc));
        let to = c - b + bc * ((d - c) / cd - (d - b) / (bc + cd));
        b * (2.0 * t3 - 3.0 * t2 + 1.0) + from * (t3 - 2.0 * t2 + t) + c * (3.0 * t2 - 2.0 * t3) + to * (t3 - t2)
    })
}
