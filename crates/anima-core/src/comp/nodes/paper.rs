//! Paper is part of what a shot looks like, but nobody painted it. Nodes that
//! go by what is painted, such as an outline, or by what gives light get the two
//! apart, with the paper as nothing but a colour that lies under everything. All
//! others get them put together. Only what is needed apart is taken apart: a
//! look without such nodes never hears of it.

use super::color::luma;
use super::{Ctx, Inputs};
use crate::blend::BlendMode;
use crate::comp::{Kind, Value};
use crate::geom::IRect;
use crate::pic::{Pic, Rgba};
use std::sync::Arc;

/// What a node wants of one of its pictures, and what becomes of the paper.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way {
    /// Paper and paint in one.
    Together,
    /// Only what is painted. The paper has no part in the result.
    Painted,
    /// Only what is painted. The paper lies under the result again.
    Apart,
    /// As the picture comes: it does not matter.
    Either,
    /// Every pixel by itself, so that the paper can go the same way.
    Alike,
}

/// Whether a socket is for something that shows and hides.
pub fn is_mask(c: &Ctx, input: usize) -> bool {
    let spec = c.node.kind.spec();
    match c.node.kind {
        Kind::Mix => input == 2,
        Kind::Mask => input == 1 && c.choice("by") == 0,
        Kind::Tone => input > 0,
        _ => spec.fades && input + 1 == spec.inputs.len(),
    }
}

/// `linked` says into which sockets something goes.
pub fn way(c: &Ctx, input: usize, linked: &dyn Fn(usize) -> bool) -> Way {
    if is_mask(c, input) {
        return Way::Painted;
    }
    if input > 0 {
        return Way::Together;
    }
    let only = || c.choice("show") == 1;
    match c.node.kind {
        Kind::Outline if c.choice("follow") == 2 => Way::Together,
        Kind::Outline | Kind::Shadow if only() => Way::Painted,
        Kind::LightWrap if c.is_on("together") && linked(1) => Way::Painted,
        Kind::Outline | Kind::Shadow | Kind::LightWrap | Kind::Rim | Kind::Tone => Way::Apart,
        Kind::Grow | Kind::Flat | Kind::Echo => Way::Apart,
        // White as it is, paper is no light. It would drown every line.
        Kind::Lamps | Kind::Glow | Kind::Glare | Kind::Rays | Kind::LensBlur | Kind::Focus => Way::Apart,
        Kind::Mix if c.blend("mode") == BlendMode::Normal && !c.is_on("inside") => Way::Either,
        Kind::MotionBlur | Kind::Hold | Kind::Reroute | Kind::Output => Way::Either,
        // Under a mask the paper would no longer be of one colour.
        k if alike(k) && !linked(k.spec().inputs.len() - 1) => Way::Alike,
        _ => Way::Together,
    }
}

fn alike(kind: Kind) -> bool {
    use Kind::*;
    matches!(kind, Adjust | Levels | Curves | Balance | GradientMap | ReplaceColour | Lut)
}

impl Way {
    /// Whether the picture has to come with its paper apart. `apart` is
    /// whether that is asked of the result.
    pub fn asks(self, apart: bool) -> bool {
        match self {
            Way::Together => false,
            Way::Painted | Way::Apart => true,
            Way::Either | Way::Alike => apart,
        }
    }
}

/// Puts the paper back under a picture.
pub fn together(pic: Arc<Pic>) -> Arc<Pic> {
    let Some(paper) = pic.paper else { return pic };
    let mut out = Arc::try_unwrap(pic).unwrap_or_else(|p| (*p).clone()).map(|p| on(p, paper));
    out.paper = None;
    Arc::new(out)
}

fn on(p: Rgba, paper: [f32; 3]) -> Rgba {
    let k = 1.0 - p[3];
    [p[0] + paper[0] * k, p[1] + paper[1] * k, p[2] + paper[2] * k, 1.0]
}

/// The other way round: what lies on the paper, if `painted` has how much of it
/// is covered. Put together again it is exactly what it was, whatever happened
/// where paint is thin.
pub fn apart(whole: Pic, painted: &Pic, paper: [f32; 3]) -> Pic {
    let mut out = whole.with(painted, |p, a| {
        let k = 1.0 - a[3];
        [p[0] - paper[0] * k, p[1] - paper[1] * k, p[2] - paper[2] * k, a[3]]
    });
    out.paper = Some(paper);
    out
}

/// A picture with nothing see-through in it, such as a photo or a gradient,
/// shows by how bright it is. Anything else by how much is painted.
pub fn as_mask(pic: Arc<Pic>) -> Arc<Pic> {
    if !pic.solid {
        return pic;
    }
    Arc::new(pic.limited().into_owned().map(|p| [luma([p[0], p[1], p[2]]).clamp(0.0, 1.0); 4]))
}

/// Whether the result is a picture with nothing see-through in it by nature.
pub fn is_solid(c: &Ctx, inputs: Inputs) -> bool {
    match c.node.kind {
        Kind::Picture => super::source::file_at(c).is_some_and(|f| f.is_solid()),
        Kind::Colour => c.part("a_opacity") >= 1.0 && (c.choice("type") == 0 || c.part("b_opacity") >= 1.0),
        Kind::Noise => c.is_on("solid"),
        Kind::Mask | Kind::SelectColour => false,
        Kind::Outline | Kind::Shadow if c.choice("show") == 1 => false,
        _ => inputs.first().is_some_and(|p| p.as_ref().is_some_and(|p| p.solid)),
    }
}

/// The layers of a shot, on their paper if it is there and wanted.
pub fn layers(c: &Ctx) -> Pic {
    let Some(Value::Source(s)) = c.node.value("source") else { return Pic::new(c.rect) };
    let view = |paper: bool| c.scene.layers(s, paper, c.is_on("camera"), c.rect, c.seen);
    let paper = c.scene.paper_rgba();
    if !c.apart || !c.is_on("paper") || paper[3] < 1.0 {
        return view(c.is_on("paper"));
    }
    // Paint can blend with the paper, so that it takes both.
    apart(view(true), &view(false), [paper[0], paper[1], paper[2]])
}

/// Runs a node with `f`, which gets its pictures the way it wants them, and
/// puts the paper where it belongs.
pub fn around(c: &Ctx, mut inputs: Vec<Option<Arc<Pic>>>, f: impl Fn(&Ctx, Inputs) -> Pic) -> Pic {
    let linked: Vec<bool> = inputs.iter().map(Option::is_some).collect();
    let ways: Vec<Way> =
        (0..c.node.kind.spec().inputs.len()).map(|i| way(c, i, &|i| linked.get(i).copied().unwrap_or(false))).collect();
    for (i, way) in ways.iter().enumerate() {
        let Some(p) = inputs[i].take() else { continue };
        let p = if *way == Way::Together || (*way == Way::Alike && !c.apart) { together(p) } else { p };
        inputs[i] = Some(if is_mask(c, i) { as_mask(p) } else { p });
    }
    let solid = is_solid(c, &inputs);
    let first = ways.first().copied().unwrap_or(Way::Together);
    let paper = inputs.first().and_then(|p| p.as_ref()?.paper);
    let mut out = match (first, paper) {
        (Way::Alike, Some(paper)) => {
            let bare = inputs[0].take().expect("it has paper");
            inputs[0] = Some(together(bare.clone()));
            let whole = f(c, &inputs);
            // A single pixel tells what becomes of all of it.
            let one = IRect::new(0, 0, 1, 1);
            let sheet = Pic::filled(one, [paper[0], paper[1], paper[2], 1.0]);
            let p = f(&Ctx { rect: one, seen: one, ..*c }, &[Some(Arc::new(sheet)), None]).px[0];
            apart(whole, &bare, [p[0], p[1], p[2]])
        }
        (Way::Apart | Way::Either, _) => {
            let mut out = f(c, &inputs);
            out.paper = paper;
            out
        }
        (Way::Painted, _) => {
            let mut out = f(c, &inputs);
            out.paper = None;
            out
        }
        // Layers know by themselves.
        _ => f(c, &inputs),
    };
    out.solid = solid;
    if c.apart {
        return out;
    }
    Arc::try_unwrap(together(Arc::new(out))).unwrap_or_else(|p| (*p).clone())
}
