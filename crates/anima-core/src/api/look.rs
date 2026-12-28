//! Looking things up and looking at pictures.

use super::*;
use crate::doc::{Behavior, Instance, Mark};
use crate::export::{frame_rgba, Movies, Still};
use crate::film::{Align, Title};
use crate::geom::IRect;
use crate::image::Px;
use crate::{render, timing::Timing};
use image::imageops::FilterType;
use image::{Rgb, RgbImage};
use rayon::prelude::*;

pub fn tools() -> Vec<Tool> {
    let shot = json!({ "type": "string", "description": "Id or name of a shot" });
    vec![
        Tool {
            name: "get_project",
            title: "Look at the project",
            about: "Overview of the project that is open in Anima: its size and frame rate, all shots with their ids \
                    and lengths, the layer groups, the film, and what the user is looking at right now (\"user\"). \
                    Start here. When the user says \"this shot\" or \"this layer\", it is the one in \"user\".",
            kind: Kind::Looks,
            takes: json!({}),
            needs: &[],
        },
        Tool {
            name: "get_shot",
            title: "Look at a shot",
            about: "The layers of a shot from top to bottom, and the drawings on them with the frame each begins on, \
                    how many frames it is held and its mark. What is as usual is left out: a layer is visible, not \
                    locked, at 100 percent and in blend mode Normal, a drawing has something on it and no mark, \
                    unless it says otherwise.",
            kind: Kind::Looks,
            takes: json!({
                "shot": shot,
                "layer": { "type": "string", "description": "Only this layer, by id or name" },
                "from": { "type": "integer", "description": "Only drawings seen from this frame on" },
                "to": { "type": "integer", "description": "Only drawings seen up to this frame" },
            }),
            needs: &["shot"],
        },
        Tool {
            name: "find_drawings",
            title: "Find drawings",
            about: "Finds drawings in all shots by their mark, or those that are still empty. For questions such as \
                    \"what is left to fix\" or \"which in-betweens are not drawn yet\".",
            kind: Kind::Looks,
            takes: json!({
                "marks": {
                    "type": "array",
                    "items": { "type": "string", "enum": names(&Mark::ALL, Mark::label) },
                    "description": "Only drawings with one of these marks",
                },
                "empty": { "type": "boolean", "description": "true: only drawings with nothing on them. false: only drawn ones" },
                "shots": { "type": "array", "items": { "type": "string" }, "description": "Only in these shots, by id or name" },
                "layer": { "type": "string", "description": "Only on layers that have this in their name" },
            }),
            needs: &[],
        },
        Tool {
            name: "view_frames",
            title: "Look at frames",
            about:
                "Shows pictures of a shot or of the film. One frame comes large, several on one sheet with their \
                    frame numbers. Use it to see what is drawn, to check a change, or to judge an animation from \
                    frames that follow each other. Pictures are the finished ones, with camera and effects. With \
                    region or grid they show the canvas itself instead, to look closely and to find positions for draw.",
            kind: Kind::Looks,
            takes: json!({
                "shot": { "type": "string", "description": "Id or name of a shot. Leave it out for the film" },
                "frames": {
                    "type": "array",
                    "items": { "type": "integer" },
                    "description": "Which frames, 24 at most. Left out: some that are spread evenly from start to end",
                },
                "count": { "type": "integer", "description": "How many to spread evenly, if there are no frames given. 6 if left out" },
                "layer": { "type": "string", "description": "Of a shot: only this layer, by id or name, without camera and effects" },
                "region": {
                    "type": "array",
                    "items": { "type": "number" },
                    "description": "Of a shot: only this part of the canvas, enlarged. [x, y, width, height] in pixels",
                },
                "grid": { "type": "boolean", "description": "Of a shot: lines and numbers that show the pixels of the canvas" },
            }),
            needs: &[],
        },
    ]
}

/// The project at a glance.
pub fn overview(p: &Project) -> Value {
    let shots = p.shots.iter().map(|s| {
        let len = s.range().len() as u32;
        let drawn = |f: &dyn Fn(&&Instance) -> bool| s.layers.iter().flat_map(|l| &l.instances).filter(f).count();
        let mut v = json!({
            "id": format!("s{}", s.id),
            "name": s.name,
            "frames": len,
            "seconds": seconds(len, p.fps),
            "layers": s.layers.len(),
            "drawings": drawn(&|i| !i.image.is_blank()),
        });
        let fix = drawn(&|i| i.mark == Mark::Fix);
        if fix > 0 {
            v["marked_to_fix"] = json!(fix);
        }
        v
    });
    let shots = shots.collect();
    let film = p.film();
    let frames: u32 = p.shots.iter().map(|s| s.range().len() as u32).sum();
    let mut out = json!({
        "name": p.name,
        "width": p.width,
        "height": p.height,
        "frames_per_second": p.fps,
        "paper": p.background.map(hex),
        "groups": p.groups.iter().map(|g| &g.name).collect::<Vec<_>>(),
        "all_shots": { "frames": frames, "seconds": seconds(frames, p.fps) },
        "film": {
            "version": film.name,
            "versions": p.cuts.iter().map(|c| &c.name).collect::<Vec<_>>(),
            "frames": film.len(),
            "seconds": seconds(film.len(), p.fps),
            "edited": !p.cuts.is_empty(),
        },
    });
    if p.cuts.is_empty() {
        out["film"]["note"] = json!("Nobody has edited the film yet. It is simply all shots in their order.");
    }
    put_list(&mut out, "shots", shots, "");
    out
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetShot {
    shot: String,
    layer: Option<String>,
    from: Option<Frame>,
    to: Option<Frame>,
}

pub fn shot(p: &Project, a: GetShot) -> Result<Value, String> {
    let s = &p.shots[find_shot(p, &a.shot)?];
    let only = a.layer.map(|l| find_layer_in(s, &l)).transpose()?;
    let span = a.from.map_or(0, |f| f.0)..=a.to.map_or(u32::MAX, |f| f.0);
    let len = s.range().len() as u32;
    let mut out = json!({
        "id": format!("s{}", s.id),
        "name": s.name,
        "frames": len,
        "seconds": seconds(len, p.fps),
    });
    if let Some((a, b)) = s.marks {
        out["plays_from"] = json!(a + 1);
        out["plays_to"] = json!(b + 1);
    }
    if !s.sounds.is_empty() {
        let sound = |s: &crate::sound::Sound| {
            let mut out = json!({ "name": s.clip.name, "start": s.start + 1, "muted": s.muted });
            if let (Some(path), Some(_)) = (s.clip.path(), s.clip.lost()) {
                out["file_not_found"] = json!(path);
            }
            out
        };
        out["sounds"] = s.sounds.iter().map(sound).collect();
    }
    if !s.camera.is_untouched() {
        out["camera"] = json!("The camera of this shot moves or shows only part of the canvas.");
    }
    if let Some(l) = p.look_of(s) {
        out["look"] = json!(l.name);
    }
    if let Some(l) = p.look_of_film() {
        out["look_of_the_film"] = json!(l.name);
    }
    let mut room = MOST;
    let mut left = 0;
    let mut layers = Vec::new();
    for (i, l) in s.layers.iter().enumerate().rev().filter(|(i, _)| only.is_none_or(|o| o == *i)) {
        let mut v = layer(p, s, i);
        if !l.folder {
            let mut head = l.start;
            let mut list = Vec::new();
            for d in &l.instances {
                let r = head..head + d.len;
                head = r.end;
                if r.start > *span.end() || r.end <= *span.start() {
                    continue;
                }
                if room == 0 {
                    left += 1;
                    continue;
                }
                room -= 1;
                list.push(drawing(d, r.start));
            }
            v["drawings"] = list.into();
        }
        layers.push(v);
    }
    out["layers"] = layers.into();
    if left > 0 {
        out["left_out"] = json!(format!("{left} more drawings. Ask for one layer, or for part of the frames"));
    }
    Ok(out)
}

/// A layer without its drawings.
pub(super) fn layer(p: &Project, s: &Shot, idx: usize) -> Value {
    let l = &s.layers[idx];
    let mut v = json!({ "id": format!("l{}", l.id), "name": l.name });
    if l.folder {
        v["kind"] = json!("folder");
    } else if l.coloring.is_some() {
        v["kind"] = json!("colouring");
    }
    if let Some(f) = s.parent(idx) {
        v["in_folder"] = json!(format!("l{}", s.layers[f].id));
    }
    for (name, on) in [("hidden", !l.visible), ("locked", l.locked), ("clipped", l.clip)] {
        if on {
            v[name] = json!(true);
        }
    }
    if l.opacity != 1.0 {
        v["opacity"] = json!(percent(l.opacity));
    }
    if l.blend != BlendMode::Normal {
        v["blend"] = json!(l.blend.label());
    }
    if l.tag != 0 {
        v["colour"] = json!(colour_name(l.tag));
    }
    if let Some(g) = l.group.and_then(|g| p.group(g)) {
        v["group"] = json!(g.name);
    }
    for (name, b) in [("before", l.pre), ("after", l.post)] {
        if b != Behavior::None {
            v[name] = json!(b.label());
        }
    }
    if let Timing::Follows(of) = l.timing {
        v["timing_follows"] = json!(format!("l{of}"));
    }
    if let Some(m) = super::motion::describe(&l.motion) {
        v["motion"] = m;
    }
    v
}

pub(super) fn drawing(d: &Instance, head: u32) -> Value {
    let mut v = json!({ "id": format!("d{}", d.id), "frame": head + 1, "length": d.len });
    if d.mark != Mark::None {
        v["mark"] = json!(d.mark.label());
    }
    if d.image.is_blank() {
        v["empty"] = json!(true);
    }
    v
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindDrawings {
    marks: Option<Vec<String>>,
    empty: Option<bool>,
    shots: Option<Vec<String>>,
    layer: Option<String>,
}

pub(super) fn mark(name: &str) -> Result<Mark, String> {
    by_name(Mark::ALL.iter().map(|m| m.label()), name, "mark").map(|i| Mark::ALL[i])
}

pub fn drawings(p: &Project, a: FindDrawings) -> Result<Value, String> {
    let marks = a.marks.map(|m| m.iter().map(|m| mark(m)).collect::<Result<Vec<_>, _>>()).transpose()?;
    let shots = a.shots.map(|s| s.iter().map(|s| find_shot(p, s)).collect::<Result<Vec<_>, _>>()).transpose()?;
    let named = a.layer.map(|l| l.to_lowercase());
    let mut list = Vec::new();
    for (i, s) in p.shots.iter().enumerate().filter(|(i, _)| shots.as_ref().is_none_or(|s| s.contains(i))) {
        for l in s.layers.iter().rev().filter(|l| !l.folder) {
            if named.as_ref().is_some_and(|n| !l.name.to_lowercase().contains(n)) {
                continue;
            }
            for (n, d) in l.instances.iter().enumerate() {
                if marks.as_ref().is_some_and(|m| !m.contains(&d.mark))
                    || a.empty.is_some_and(|e| e != d.image.is_blank())
                {
                    continue;
                }
                let mut v = drawing(d, l.head(n));
                v["shot"] = json!(p.shots[i].name);
                v["shot_id"] = json!(format!("s{}", s.id));
                v["layer"] = json!(l.name);
                v["layer_id"] = json!(format!("l{}", l.id));
                list.push(v);
            }
        }
    }
    let mut out = json!({ "found": list.len() });
    put_list(&mut out, "drawings", list, "Ask for some of the shots, or for one kind of layer");
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewFrames {
    shot: Option<String>,
    frames: Option<Vec<Frame>>,
    count: Option<u32>,
    layer: Option<String>,
    region: Option<Vec<f32>>,
    #[serde(default)]
    grid: bool,
}

/// Longest side of a sheet. More would only be made smaller again by those who
/// look at it.
const SHEET: u32 = 1536;
const MOST_FRAMES: usize = 24;
/// Small parts are not made larger than this many times.
const CLOSEST: f32 = 8.0;
/// Room for the numbers of the grid, left and above.
const RULER: (u32, u32) = (44, 18);
/// Lines of the grid are at least this far apart.
const LINES: f32 = 45.0;

pub fn frames(p: &Project, a: ViewFrames) -> Result<Found, String> {
    let shot = a.shot.as_deref().map(|s| find_shot(p, s)).transpose()?;
    let layer = match (&a.layer, shot) {
        (Some(l), Some(s)) => Some(find_layer_in(&p.shots[s], l)?),
        (Some(_), None) => return Err("Say of which shot the layer is".into()),
        _ => None,
    };
    let canvas = a.grid || a.region.is_some();
    if canvas && shot.is_none() {
        return Err("Say of which shot. The film has no canvas of its own".into());
    }
    let part = a.region.map_or(Ok(p.canvas()), |r| region(p, &r))?;
    let film = p.film();
    let (range, end, title) = match shot {
        Some(s) => (p.shots[s].range(), p.shots[s].len(), p.shots[s].name.clone()),
        None => (film.range(), film.len(), film.name.clone()),
    };
    if range.is_empty() {
        return Err("The film is empty".into());
    }
    let list: Vec<u32> = match a.frames {
        Some(f) if f.is_empty() => return Err("Say which frames".into()),
        Some(f) if f.len() > MOST_FRAMES => return Err(format!("At most {MOST_FRAMES} frames at once")),
        Some(f) => f.into_iter().map(|f| f.0).collect(),
        None => {
            let n = (a.count.unwrap_or(6).clamp(1, MOST_FRAMES as u32)).min(range.len() as u32);
            // The middle of each part, so that no picture is of a cut.
            (0..n).map(|i| range.start + ((i as f64 + 0.5) / n as f64 * range.len() as f64) as u32).collect()
        }
    };
    if let Some(f) = list.iter().find(|f| **f >= end) {
        return Err(format!("There is no frame {}. “{title}” ends with frame {end}", f + 1));
    }
    let (own_w, own_h) = (part.width() as u32, part.height() as u32);
    let ruler = if a.grid { RULER } else { (0, 0) };
    let columns = columns(list.len() as u32, own_w as f32 / own_h as f32);
    let rows = (list.len() as u32).div_ceil(columns);
    let label = if list.len() > 1 { 26 } else { 0 };
    let gap = if list.len() > 1 { 6 } else { 0 };
    let fit =
        |n: u32, less: u32, own: u32| ((SHEET - gap * (n - 1)) as f32 / n as f32 - less as f32).max(16.0) / own as f32;
    let k = fit(columns, ruler.0, own_w).min(fit(rows, label + ruler.1, own_h));
    let k = k.min(if part == p.canvas() { 1.0 } else { CLOSEST });
    let (pw, ph) = (((own_w as f32 * k) as u32).max(1), ((own_h as f32 * k) as u32).max(1));
    let (w, h) = (pw + ruler.0, ph + ruler.1);
    let small = |f: &u32| -> RgbImage {
        let rgba = match (shot, layer) {
            (Some(s), Some(l)) => one_layer(p, &p.shots[s], l, *f),
            (Some(s), None) if canvas => on_canvas(p, &p.shots[s], *f),
            (Some(s), None) => frame_rgba(p, Still::Shot(s, *f), true),
            (None, _) => frame_rgba(p, Still::Film(*f), true),
        };
        let mut pic = on_grey(p.width, p.height, &rgba);
        if part != p.canvas() {
            pic = image::imageops::crop_imm(&pic, part.x0 as u32, part.y0 as u32, own_w, own_h).to_image();
        }
        if (pw, ph) != (own_w, own_h) {
            pic = image::imageops::resize(&pic, pw, ph, FilterType::Triangle);
        }
        if a.grid {
            with_grid(&pic, part, ruler)
        } else {
            pic
        }
    };
    let _movies = Movies(p);
    let mut pictures = Vec::new();
    // A few at a time: each of them needs memory for a full picture.
    for chunk in list.chunks(4) {
        pictures.par_extend(chunk.par_iter().map(small));
    }
    let mut sheet = if label == 0 {
        pictures.remove(0)
    } else {
        RgbImage::from_pixel(columns * (w + gap) - gap, rows * (h + label + gap) - gap, Rgb([40, 40, 42]))
    };
    for (i, (pic, f)) in pictures.iter().zip(&list).enumerate() {
        let (x, y) = (i as u32 % columns * (w + gap), i as u32 / columns * (h + label + gap));
        write(&mut sheet, x, y, w, label, &format!("{}", f + 1));
        image::imageops::replace(&mut sheet, pic, x as i64, (y + label) as i64);
    }
    let what = if shot.is_some() { "shot" } else { "film" };
    let mut value = json!({ what: title, "frames": list.iter().map(|f| f + 1).collect::<Vec<_>>() });
    if canvas {
        value["region"] = json!([part.x0, part.y0, own_w, own_h]);
        value["canvas"] = json!([p.width, p.height]);
    }
    Ok(Found { value, pictures: vec![encode(&sheet)?] })
}

/// How many pictures next to each other make the best use of a square.
fn columns(n: u32, aspect: f32) -> u32 {
    let size = |c: u32| (1.0 / c as f32).min(aspect / n.div_ceil(c) as f32);
    (1..=n.max(1)).max_by(|a, b| size(*a).total_cmp(&size(*b)).then(b.cmp(a))).unwrap_or(1)
}

/// One layer on the paper, or a folder with what is in it.
fn one_layer(p: &Project, s: &Shot, idx: usize, frame: u32) -> Vec<u8> {
    let mut alone = s.clone();
    for i in 0..alone.layers.len() {
        let inside = s.span(idx).contains(&i);
        let l = alone.layer_mut(i);
        l.visible = inside && (l.visible || i == idx);
        // Whatever it is in or clipped to must not hide it.
        if i == idx {
            (l.clip, l.opacity, l.blend) = (false, 1.0, BlendMode::Normal);
        } else if l.folder && s.span(i).contains(&idx) {
            (l.visible, l.clip, l.opacity, l.blend) = (true, false, 1.0, BlendMode::Normal);
        }
    }
    on_canvas(p, &alone, frame)
}

/// All layers on the paper, without camera and effects.
fn on_canvas(p: &Project, s: &Shot, frame: u32) -> Vec<u8> {
    let mut px: Vec<Px> = render::compose(p, s, frame, true);
    px.iter_mut().for_each(|p| *p = crate::color::unpremultiply(*p));
    px.into_flattened()
}

/// A part of the canvas as [x, y, width, height].
fn region(p: &Project, r: &[f32]) -> Result<IRect, String> {
    let [x, y, w, h] = r[..] else {
        return Err("A region is [x, y, width, height]".into());
    };
    let part = IRect::new(x.floor() as i32, y.floor() as i32, (x + w).ceil() as i32, (y + h).ceil() as i32);
    let part = part.intersect(&p.canvas());
    if part.is_empty() {
        return Err(format!("Nothing of that is on the canvas, which is {} × {} pixels", p.width, p.height));
    }
    Ok(part)
}

/// Lines over a picture of `part` of the canvas, and beside it the pixels of
/// the canvas they stand for. Every hundred is red.
fn with_grid(pic: &RgbImage, part: IRect, ruler: (u32, u32)) -> RgbImage {
    let (w, h) = pic.dimensions();
    let mut out = RgbImage::from_pixel(w + ruler.0, h + ruler.1, Rgb([40, 40, 42]));
    image::imageops::replace(&mut out, pic, ruler.0 as i64, ruler.1 as i64);
    let k = (w as f32 / part.width() as f32, h as f32 / part.height() as f32);
    let steps = [5, 10, 25, 50, 100, 200, 500, 1000, 2000];
    let step = steps.into_iter().find(|s| *s as f32 * k.0.min(k.1) >= LINES).unwrap_or(5000);
    let lines = |from: i32, to: i32| (from..to).filter(move |v| v % step == 0);
    let mut tint = |x: u32, y: u32, v: i32| {
        let c = if v % 100 == 0 { [235, 60, 60] } else { [70, 150, 240] };
        let at = out.get_pixel_mut(x + ruler.0, y + ruler.1);
        at.0 = std::array::from_fn(|i| ((at.0[i] as u16 + c[i] as u16) / 2) as u8);
    };
    let place = |v: i32, from: i32, k: f32, most: u32| (((v - from) as f32 * k) as u32).min(most - 1);
    for v in lines(part.x0, part.x1) {
        (0..h).for_each(|y| tint(place(v, part.x0, k.0, w), y, v));
    }
    for v in lines(part.y0, part.y1) {
        (0..w).for_each(|x| tint(x, place(v, part.y0, k.1, h), v));
    }
    // Each number begins at its line.
    for v in lines(part.x0, part.x1) {
        let x = place(v, part.x0, k.0, w) + ruler.0;
        write(&mut out, x, 0, ruler.0.min(w + ruler.0 - x), ruler.1, &v.to_string());
    }
    for v in lines(part.y0, part.y1) {
        let y = place(v, part.y0, k.1, h) + ruler.1;
        write(&mut out, 0, y, ruler.0, ruler.1.min(h + ruler.1 - y), &v.to_string());
    }
    out
}

/// Projects without paper get a grey one, on which dark and light lines show.
fn on_grey(w: u32, h: u32, rgba: &[u8]) -> RgbImage {
    let over = |p: &[u8]| {
        let a = p[3] as u32;
        [0, 1, 2].map(|i| ((p[i] as u32 * a + 176 * (255 - a) + 127) / 255) as u8)
    };
    let (px, _) = rgba.as_chunks::<4>();
    RgbImage::from_raw(w, h, px.iter().flat_map(|p| over(p)).collect()).expect("has that many pixels")
}

/// Writes a line into a box of the sheet.
fn write(sheet: &mut RgbImage, x: u32, y: u32, w: u32, h: u32, text: &str) {
    if h == 0 {
        return;
    }
    let t = Title { text: text.into(), size: 0.72, x: 0.0, align: Align::Left, ..Title::default() };
    let px = t.draw(w, h).to_px();
    for (i, p) in px.iter().enumerate().filter(|(_, p)| p[3] > 0) {
        let at = sheet.get_pixel_mut(x + i as u32 % w, y + i as u32 / w);
        at.0 = std::array::from_fn(|c| p[c] + (at.0[c] as u32 * (255 - p[3] as u32) / 255) as u8);
    }
}

/// As PNG, which is small for drawings. Paintings are smaller as JPEG.
fn encode(pic: &RgbImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    pic.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    if png.len() < 700_000 {
        return Ok(png);
    }
    let mut jpeg = Vec::new();
    let mut to = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 88);
    to.encode_image(pic).map_err(|e| e.to_string())?;
    Ok(jpeg)
}
