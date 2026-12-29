//! Notes: a few words and lines over the picture of a shot, for whoever draws
//! it. They are never a part of the picture, and so never of an export either.
//!
//! A note is pinned to a frame of a shot, not of the film, so it stays with the
//! drawing that it is about whatever happens to the timing.

use super::{Cut, Linked, Piece, Source, Strip, Which};
use crate::camera::Pose;
use crate::doc::{new_key, Project, MAX_FRAME};
use crate::geom::Affine;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub colour: [u8; 3],
    /// Where it goes and how wide it is there, in pixels of the picture.
    pub points: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// Stays the same in every project that it gets to.
    pub key: u64,
    /// The scene that it is about. None if that is this project.
    #[serde(skip)]
    pub scene: Option<Arc<Linked>>,
    pub shot: Which,
    /// The frame of the shot, from 0.
    pub frame: u32,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub strokes: Vec<Stroke>,
    /// The film that it comes from.
    #[serde(default)]
    pub from: String,
    /// In seconds since 1970.
    pub time: u64,
    #[serde(default)]
    pub done: bool,
}

/// What a note is about, and where that is in the film.
#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub strip: u64,
    pub scene: Option<Arc<Linked>>,
    pub shot: Which,
    pub frame: u32,
}

impl PartialEq for Linked {
    fn eq(&self, o: &Linked) -> bool {
        self.id == o.id
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Note {
    pub fn new(pin: Pin) -> Note {
        let Pin { scene, shot, frame, .. } = pin;
        let (text, from) = (String::new(), String::new());
        Note { key: new_key(), scene, shot, frame, text, strokes: Vec::new(), from, time: now(), done: false }
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.strokes.is_empty()
    }

    pub fn is_about(&self, scene: &Linked) -> bool {
        self.scene.as_ref().is_some_and(|s| s.id == scene.id)
    }

    /// Nobody has to be told about the other one.
    pub fn says(&self, o: &Note) -> bool {
        (&self.shot, self.frame, &self.text, &self.strokes) == (&o.shot, o.frame, &o.text, &o.strokes)
    }

    /// The first line of it.
    pub fn title(&self) -> &str {
        let line = self.text.trim().lines().next().unwrap_or_default().trim();
        if line.is_empty() {
            "A drawing"
        } else {
            line
        }
    }
}

impl Project {
    pub fn shot_by_key(&self, key: u64) -> Option<usize> {
        self.shots.iter().position(|s| s.key == key)
    }

    /// Notes about a frame of a shot of this project.
    pub fn notes_at(&self, shot: usize, frame: u32) -> impl Iterator<Item = &Arc<Note>> {
        let key = self.shots.get(shot).map_or(0, |s| s.key);
        self.notes.iter().filter(move |n| n.scene.is_none() && n.shot.key == key && n.frame == frame)
    }

    /// From pixels of the picture that a strip shows, which notes go by, to
    /// those of the film. `n` is a frame of the strip.
    pub fn note_to_film(&self, s: &Strip, n: i32) -> Affine {
        let view = s.view.at(n).to_frame(self.canvas(), 1.0);
        let Some(scene) = s.source.scene() else { return view };
        let (w, h) = scene.extent().size;
        let (w, h, fw, fh) = (w as f32, h as f32, self.width as f32, self.height as f32);
        let fit = (fw / w).min(fh / h);
        let place = Affine::scale(fit, fit).then(&Affine::translate((fw - w * fit) / 2.0, (fh - h * fit) / 2.0));
        place.then(&view)
    }

    /// From there to the canvas of a shot, which its camera may see only a part
    /// of.
    pub fn note_to_canvas(&self, shot: usize, frame: u32) -> Affine {
        let pose: Pose = self.shots[shot].camera.at(frame as i32);
        pose.to_frame(self.canvas(), 1.0).invert().unwrap_or(Affine::IDENTITY)
    }
}

impl Cut {
    /// What a note at a frame of the film is about.
    pub fn pin(&self, p: &Project, frame: u32) -> Option<Pin> {
        let s = self.main_at(p, frame)?;
        Cut::pin_in(p, s, frame - s.start)
    }

    /// The same for the `n`th frame of a strip.
    fn pin_in(p: &Project, s: &Strip, n: u32) -> Option<Pin> {
        let n = n as i64;
        let own = |v: f64, all: Option<f64>| v.min(all.map_or(f64::MAX, |a| a - 1.0)).max(0.0) as u32;
        let (scene, shot, frame) = match &s.source {
            Source::Shot(id) => {
                let shot = p.shot_by_id(*id)?;
                let which = Which { key: shot.key, nth: 0, name: shot.name.clone() };
                (None, which, own(s.source_frame(n) as f64, Some(shot.len() as f64)))
            }
            Source::Linked(l) => {
                let e = l.extent();
                let at = seen(s.position(n as f64) * e.rate(p.fps), s.speed);
                let at = at.clamp(e.range.start as f64, e.range.end as f64 - 1.0);
                let piece = e.pieces.iter().rfind(|o| o.at as f64 <= at)?;
                (Some(l), piece.which.clone(), own(seen(piece.own(at), piece.speed), piece.all))
            }
            Source::Part(o) => {
                let at = seen(s.position(n as f64) * o.scene.extent().rate(p.fps), s.speed);
                (Some(&o.scene), o.which.clone(), own(at, o.available()))
            }
            _ => return None,
        };
        // A title or a picture is no shot, and nobody would find the note there.
        let none = |l: &Arc<Linked>| l.loaded().is_some_and(|l| l.project.shot_by_key(shot.key).is_none());
        if scene.is_some_and(none) {
            return None;
        }
        Some(Pin { strip: s.id, scene: scene.cloned(), shot, frame })
    }

    /// Where the film shows what a note is about: in which strips, and at which
    /// frames of the film.
    pub fn places_of(&self, p: &Project, note: &Note) -> Vec<(u64, u32)> {
        // From where to where a frame is seen. The first and the last one stay
        // for as long as somebody looks.
        let ends = |frame: f64, first: f64, last: f64| {
            let end = if frame >= last { MAX_FRAME as f64 } else { frame + 1.0 };
            [if frame <= first { -(MAX_FRAME as f64) } else { frame }, end]
        };
        let edge = |ends: [f64; 2], speed: f64| ends[(speed < 0.0) as usize];
        let whole = |v: f64| (v - 1e-3).ceil();
        let of_shot = |all: Option<f64>| ends(note.frame as f64, 0.0, all.map_or(f64::MAX, |a| a - 1.0));
        let place = |s: &Strip| {
            let extent;
            // The frame of the source, and how many there are per frame of the film.
            let (at, rate, shot) = match (&s.source, &note.scene) {
                (Source::Shot(id), None) => {
                    let shot = p.shot_by_id(*id).filter(|o| o.key == note.shot.key)?;
                    (of_shot(Some(shot.len() as f64)), 1.0, &note.shot)
                }
                (Source::Linked(l), Some(o)) if l.id == o.id => {
                    extent = l.extent();
                    let seen = |piece: &Piece| {
                        // The scene may show it for more than one frame.
                        let own = of_shot(piece.all);
                        let start = whole(piece.place(edge(own, piece.speed))).max(piece.at as f64);
                        let end = whole(piece.place(edge(own, -piece.speed))).min(piece.end() as f64);
                        (start < end).then_some(if s.speed < 0.0 { end - 1.0 } else { start })
                    };
                    // Its shot may have been cut in pieces since.
                    let pieces = extent.pieces.iter().filter(|o| o.which.key == note.shot.key);
                    let mut pieces: Vec<&Piece> = pieces.collect();
                    if pieces.is_empty() {
                        pieces.extend(Piece::find(&extent.pieces, &note.shot));
                    }
                    let (piece, at) = pieces.into_iter().find_map(|p| Some((p, seen(p)?)))?;
                    let range = &extent.range;
                    (ends(at, range.start as f64, range.end as f64 - 1.0), extent.rate(p.fps), &piece.which)
                }
                (Source::Part(l), Some(o)) if l.scene.id == o.id && l.which.key == note.shot.key => {
                    (of_shot(l.available()), l.scene.extent().rate(p.fps), &l.which)
                }
                _ => return None,
            };
            let n = if s.speed == 0.0 { -1.0 } else { whole((edge(at, s.speed) / rate - s.from) / s.speed) };
            // It may have begun before the strip does.
            let n = if n < 0.0 {
                let first = Cut::pin_in(p, s, 0).is_some_and(|o| o.shot == *shot && o.frame == note.frame);
                first.then_some(0)?
            } else {
                (n < s.len as f64).then_some(n as u32)?
            };
            Some((s.id, s.start + n))
        };
        self.video.iter().flat_map(|t| &t.strips).filter_map(|s| place(s)).collect()
    }
}

/// The frame that is seen at a position.
fn seen(at: f64, speed: f64) -> f64 {
    if speed < 0.0 {
        (at - 1e-4).ceil() - 1.0
    } else {
        (at + 1e-4).floor()
    }
}
