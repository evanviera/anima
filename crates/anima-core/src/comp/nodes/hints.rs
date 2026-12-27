//! Why a node does nothing where it stands. Most of the time it is because of
//! what goes into it, which cannot be seen on the node itself, so it says so.

use super::paper::{as_mask, is_mask};
use super::{Ctx, Kind};
use crate::comp::eval::{result, source_of, Memo, Scene};
use crate::comp::{group, Look, Node};
use crate::doc::{Project, Shot};
use crate::geom::IRect;
use crate::pic::Pic;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// Width of the pictures that are looked at. Details do not matter here.
const WIDTH: f32 = 240.0;

/// What to say on which nodes, by their ids in the look as a whole: see
/// [`group::whole`].
pub fn hints(project: &Project, shot: &Shot, frame: u32, cancel: Option<&AtomicBool>) -> Vec<(u64, &'static str)> {
    let Some(look) = group::whole(project, shot) else { return Vec::new() };
    let memo = Mutex::new(Memo::new(64 << 20));
    let scale = (WIDTH / project.width.max(1) as f32).min(1.0);
    let scene = Scene { scale, cancel, memo: Some(&memo), ..Scene::new(project, shot, frame) };
    let trunk = trunk(&look);
    let nodes = look.nodes.iter().enumerate().filter(|(_, n)| !n.muted && !n.kind.spec().inputs.is_empty());
    nodes
        .filter_map(|(at, n)| {
            let hint = Asked { scene: &scene, look: &look, at, trunk: trunk.contains(&at) }.hint();
            hint.filter(|_| !scene.cancelled()).map(|h| (n.id, h))
        })
        .collect()
}

/// The nodes that all of the picture goes through on its way to the output.
fn trunk(look: &Look) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = look.nodes.iter().position(|n| n.kind == Kind::Output);
    while let Some(i) = at.filter(|i| !out.contains(i)) {
        out.push(i);
        at = look.input(look.nodes[i].id, 0).and_then(|l| source_of(look, l.from));
    }
    out
}

struct Asked<'a> {
    scene: &'a Scene<'a>,
    look: &'a Look,
    at: usize,
    trunk: bool,
}

impl Asked<'_> {
    fn node(&self) -> &Node {
        &self.look.nodes[self.at]
    }
    fn from(&self, input: usize) -> Option<usize> {
        source_of(self.look, self.look.input(self.node().id, input)?.from)
    }
    /// What goes into a socket, with the paper apart.
    fn input(&self, input: usize) -> Option<Arc<Pic>> {
        result(self.scene, self.look, self.from(input)?, true)
    }
    /// Whether what comes out is what went in.
    fn changes_nothing(&self) -> bool {
        let of = |at| result(self.scene, self.look, at, true);
        let (Some(before), Some(after)) = (self.from(0).and_then(of), of(self.at)) else { return false };
        let same = |(a, b): (&[f32; 4], &[f32; 4])| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.004);
        before.px.iter().zip(&after.px).all(same)
    }

    fn hint(&self) -> Option<&'static str> {
        let nothing = IRect::new(0, 0, 0, 0);
        let c = &Ctx { node: self.node(), scene: self.scene, rect: nothing, seen: nothing, apart: false };
        let kind = c.node.kind;
        let linked = |i: usize| self.from(i).is_some();
        if !linked(0) {
            // That much can be seen.
            return None;
        }
        self.missing(c, &linked).or_else(|| self.mask(c)).or_else(|| match kind {
            Kind::Flat => self.is_covered(0).then_some(
                "The whole frame is painted here, so all of it gets one colour. Put this node right after the Layers node of a character",
            ),
            Kind::Outline | Kind::Rim | Kind::Shadow | Kind::Grow | Kind::LightWrap | Kind::Echo => self.edges(c),
            Kind::Glow | Kind::Glare | Kind::Rays | Kind::Lamps => self.lights(c),
            _ => self.paper(c),
        })
    }

    /// A second picture without which nothing happens.
    fn missing(&self, c: &Ctx, linked: &dyn Fn(usize) -> bool) -> Option<&'static str> {
        let depth = matches!(c.node.kind, Kind::Focus | Kind::Haze);
        Some(match c.node.kind {
            Kind::Mask if !linked(1) && !c.is_on("invert") => {
                "Nothing is left of the picture: connect something to Shape that says which part stays"
            }
            Kind::Displace if !linked(1) => "Connect a picture to Map, such as Noise. It says how far things move",
            Kind::LightWrap if !linked(1) => "Connect what is behind the character to Background",
            Kind::Tone if !linked(1) && !linked(2) => {
                "Connect a layer with roughly painted shadows to Tone shape, or one with lit places to Highlight shape"
            }
            _ if depth && linked(1) && c.choice("type") != 2 => {
                "What goes into Depth is not used. Choose “By a depth picture” to go by it"
            }
            _ if depth && !linked(1) && c.choice("type") == 2 => {
                "Connect a picture to Depth. White is near, black is far"
            }
            _ => return None,
        })
    }

    fn is_covered(&self, input: usize) -> bool {
        self.input(input).is_some_and(|p| covered(&p))
    }

    /// Masks that are all or nothing.
    fn mask(&self, c: &Ctx) -> Option<&'static str> {
        let i = (1..c.node.kind.spec().inputs.len()).find(|i| is_mask(c, *i) && self.from(*i).is_some())?;
        if c.node.kind == Kind::Tone {
            return None;
        }
        let m = as_mask(self.input(i)?);
        if m.px.iter().all(|p| p[3] < 0.02) {
            return Some(match c.node.kind {
                Kind::Mask => "The picture at Shape is empty in this frame",
                Kind::Mix => "The mask is empty in this frame, so nothing of Above shows",
                _ => "The mask is empty in this frame, so there is nothing of the effect",
            });
        }
        (covered(&m) && !m.solid).then_some(match c.node.kind {
            Kind::Mask => "The picture at Shape covers the whole frame, so it cuts nothing out",
            _ => "The mask covers the whole frame, so it makes no difference",
        })
    }

    /// For nodes that go by the edge of what is painted.
    fn edges(&self, c: &Ctx) -> Option<&'static str> {
        if (c.node.kind == Kind::Outline && c.choice("follow") == 2) || !self.is_covered(0) || !self.changes_nothing() {
            return None;
        }
        Some(match c.node.kind {
            Kind::Outline => "The whole frame is painted here, so there is nothing to go around. Put this node right after the Layers node of a character, or let it follow “Shapes in the picture”",
            Kind::Echo => "The whole frame is painted here and hides the copies. Put this node right after the Layers node of a character, or the copies in front",
            _ => "The whole frame is painted here, so there is no edge to go by. Put this node right after the Layers node of a character",
        })
    }

    fn lights(&self, c: &Ctx) -> Option<&'static str> {
        let everything = c.node.kind == Kind::Glow && c.choice("type") == 1;
        if everything || c.part("strength") <= 0.0 || c.number("from") <= 0.0 || !self.changes_nothing() {
            return None;
        }
        Some("Nothing painted here is as bright as “From brightness” says. Lower it, or put this node after a picture with lights in it")
    }

    /// Nodes for the picture as a whole that only get what is painted.
    fn paper(&self, c: &Ctx) -> Option<&'static str> {
        use Kind::*;
        let whole = matches!(
            c.node.kind,
            Vignette | Grain | FilmGrain | OldFilm | OldScreen | Halftone | Haze | GradientMap | Lut | Fringes | Lens
        );
        if !whole || !self.trunk || c.scene.paper_rgba()[3] < 1.0 {
            return None;
        }
        let pic = self.input(0)?;
        (pic.paper.is_none() && !covered(&pic)).then_some(
            "The paper is not in this picture, so this only reaches what is painted. Switch on Paper in the lowest Layers node",
        )
    }
}

/// Whether next to nothing is see-through.
fn covered(p: &Pic) -> bool {
    let open = p.px.iter().filter(|p| p[3] < 0.98).count();
    !p.px.is_empty() && open * 200 <= p.px.len()
}
