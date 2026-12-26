//! What nodes there are, with their sockets and values. The editor, the file
//! format and the nodes themselves all go by this list.

use crate::blend::BlendMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Layers,
    Picture,
    Colour,
    Noise,
    Output,
    Mix,
    Mask,
    Adjust,
    Curves,
    Balance,
    GradientMap,
    Flat,
    SelectColour,
    ReplaceColour,
    Tone,
    Rim,
    Shadow,
    Glow,
    LightWrap,
    Blur,
    LensBlur,
    Lens,
    Transform,
    Grow,
    Distort,
    Grain,
    /// A bend in a link. Not a node of its own to the person using it.
    Reroute,
}

/// Where the menu lists a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    InOut,
    Combine,
    Colour,
    Light,
    Lens,
    Finish,
    Layout,
}

impl Family {
    /// Those in the menu.
    pub const ALL: [Family; 7] =
        [Family::InOut, Family::Combine, Family::Colour, Family::Light, Family::Lens, Family::Finish, Family::Layout];
    pub fn label(self) -> &'static str {
        match self {
            Family::InOut => "In and out",
            Family::Combine => "Combine",
            Family::Colour => "Colour",
            Family::Light => "Light",
            Family::Lens => "Blur and lens",
            Family::Finish => "Shape and finish",
            Family::Layout => "Layout",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    None,
    Pixels,
    Percent,
    Degrees,
    Frames,
}

impl Unit {
    pub fn suffix(self) -> &'static str {
        match self {
            Unit::None => "",
            Unit::Pixels => " px",
            Unit::Percent => " %",
            Unit::Degrees => "°",
            Unit::Frames => " f",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Number {
        default: f32,
        min: f32,
        max: f32,
        unit: Unit,
    },
    Choice {
        default: u32,
        names: &'static [&'static str],
    },
    Switch(bool),
    /// A layer blend mode, stored as its place in [`BlendMode::ALL`].
    Blend(BlendMode),
    Colour([f32; 3]),
    Source,
    Pictures,
    Curves,
    Gradient,
    Palette,
}

#[derive(Debug)]
pub struct Param {
    /// Name in files.
    pub key: &'static str,
    pub label: &'static str,
    pub what: What,
    pub tip: &'static str,
}

#[derive(Debug)]
pub struct Spec {
    pub kind: Kind,
    /// Name in files.
    pub id: &'static str,
    pub name: &'static str,
    pub family: Family,
    pub tip: &'static str,
    pub inputs: &'static [&'static str],
    pub params: &'static [Param],
    /// Its result is faded with "strength" and the last input, a mask.
    pub fades: bool,
}

const fn num(
    key: &'static str,
    label: &'static str,
    (default, min, max): (f32, f32, f32),
    unit: Unit,
    tip: &'static str,
) -> Param {
    Param { key, label, what: What::Number { default, min, max, unit }, tip }
}
const fn choice(key: &'static str, label: &'static str, names: &'static [&'static str], tip: &'static str) -> Param {
    Param { key, label, what: What::Choice { default: 0, names }, tip }
}
const fn switch(key: &'static str, label: &'static str, on: bool, tip: &'static str) -> Param {
    Param { key, label, what: What::Switch(on), tip }
}
const fn colour(key: &'static str, label: &'static str, c: [f32; 3], tip: &'static str) -> Param {
    Param { key, label, what: What::Colour(c), tip }
}
const fn strength(default: f32) -> Param {
    num("strength", "Strength", (default, 0.0, 100.0), PCT, "How much of the effect there is")
}

use Unit::{Degrees as DEG, Frames as FRM, None as PLAIN, Percent as PCT, Pixels as PX};

const WHITE: [f32; 3] = [1.0; 3];

/// All kinds, in the order of the menu.
pub static SPECS: [Spec; 27] = [
    Spec {
        kind: Kind::Layers,
        id: "layers",
        name: "Layers",
        family: Family::InOut,
        tip: "Drawings of the shot: a group, a single layer or everything",
        inputs: &[],
        params: &[
            Param { key: "source", label: "Show", what: What::Source, tip: "Which drawings" },
            switch("paper", "Paper", false, "With the paper colour behind them"),
            switch("camera", "Through the camera", true, "Off: stays where it is however the camera moves"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Picture,
        id: "picture",
        name: "Picture",
        family: Family::InOut,
        tip: "A picture or a sequence from files, such as a paper texture. It is kept in the project",
        inputs: &[],
        params: &[
            Param { key: "files", label: "Files", what: What::Pictures, tip: "Several make a sequence" },
            choice("fit", "Fit", &["Fill the frame", "Fit inside", "Own size", "Tiles"], "How it is laid out"),
            num("size", "Size", (100.0, 1.0, 1000.0), PCT, ""),
            num("x", "X", (0.0, -8192.0, 8192.0), PX, "To the right"),
            num("y", "Y", (0.0, -8192.0, 8192.0), PX, "Down"),
            num("hold", "Each for", (1.0, 1.0, 100.0), FRM, "How long each picture of a sequence is shown"),
            choice("after", "After the end", &["Start again", "Hold the last", "Nothing"], "For sequences"),
            switch("camera", "Moves with the camera", false, "On: lies on the paper. Off: stays in the frame"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Colour,
        id: "colour",
        name: "Colour",
        family: Family::InOut,
        tip: "An even colour or a gradient",
        inputs: &[],
        params: &[
            choice("type", "Type", &["Even", "Gradient", "Round gradient"], ""),
            colour("a", "Colour", [0.16, 0.2, 0.36], ""),
            num("a_opacity", "Opacity", (100.0, 0.0, 100.0), PCT, ""),
            colour("b", "Second", [0.95, 0.62, 0.4], "The other end of the gradient"),
            num("b_opacity", "Opacity", (100.0, 0.0, 100.0), PCT, "Of the second colour"),
            num("angle", "Direction", (90.0, -360.0, 360.0), DEG, "90 goes from the top to the bottom"),
            num("x", "Centre X", (50.0, -100.0, 200.0), PCT, "Across the frame"),
            num("y", "Centre Y", (50.0, -100.0, 200.0), PCT, "Down the frame"),
            num("length", "Length", (100.0, 1.0, 400.0), PCT, "How far the change from one colour to the other goes"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Noise,
        id: "noise",
        name: "Noise",
        family: Family::InOut,
        tip: "Clouds, still or moving, for fog and texture",
        inputs: &[],
        params: &[
            colour("colour", "Colour", WHITE, "The noise is the opacity of this colour"),
            num("size", "Size", (300.0, 2.0, 4000.0), PX, "Of the largest shapes"),
            num("detail", "Detail", (5.0, 1.0, 8.0), PLAIN, "How many finer and finer layers are added"),
            num("stretch", "Stretch", (100.0, 10.0, 1000.0), PCT, "Makes it wider than high"),
            num("amount", "Amount", (50.0, 0.0, 100.0), PCT, "How much is covered"),
            num("contrast", "Contrast", (40.0, 0.0, 100.0), PCT, "From soft fog to hard patches"),
            num("change", "Change", (0.0, 0.0, 400.0), PCT, "How fast the shapes themselves change"),
            num("drift_x", "Drift X", (0.0, -4000.0, 4000.0), PX, "Pixels a second to the right"),
            num("drift_y", "Drift Y", (0.0, -4000.0, 4000.0), PX, "Pixels a second down"),
            num("seed", "Variation", (0.0, 0.0, 9999.0), PLAIN, "Another number, another noise"),
            switch("solid", "On black", false, "An opaque picture, black where there is no noise"),
            switch("camera", "Moves with the camera", false, "On: lies on the paper. Off: stays in the frame"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Output,
        id: "output",
        name: "Output",
        family: Family::InOut,
        tip: "What goes in here is the finished picture, on the paper colour",
        inputs: &["Picture"],
        params: &[],
        fades: false,
    },
    Spec {
        kind: Kind::Mix,
        id: "mix",
        name: "Mix",
        family: Family::Combine,
        tip: "Puts one picture over another",
        inputs: &["Below", "Above", "Mask"],
        params: &[
            Param {
                key: "mode",
                label: "Blend",
                what: What::Blend(BlendMode::Normal),
                tip: "The same modes that layers have",
            },
            strength(100.0),
            switch("inside", "Only on what is below", false, "Shows the upper picture only where the lower one is"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Mask,
        id: "mask",
        name: "Mask",
        family: Family::Combine,
        tip: "Shows or hides a picture through the shape of another",
        inputs: &["Picture", "Shape"],
        params: &[
            choice("by", "Shape from", &["What is painted", "Brightness"], ""),
            switch("invert", "The other way round", false, "Hides where the shape is"),
            num("soft", "Soft edge", (0.0, 0.0, 500.0), PX, ""),
            strength(100.0),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Adjust,
        id: "adjust",
        name: "Adjust",
        family: Family::Colour,
        tip: "Exposure, contrast, saturation, hue and warmth",
        inputs: &["Picture", "Mask"],
        params: &[
            num("exposure", "Exposure", (0.0, -5.0, 5.0), PLAIN, "One step up is twice the light"),
            num("contrast", "Contrast", (0.0, -100.0, 100.0), PCT, ""),
            num("saturation", "Saturation", (0.0, -100.0, 100.0), PCT, "-100 is grey"),
            num("hue", "Hue", (0.0, -180.0, 180.0), DEG, "Turns all colours around the colour circle"),
            num("warmth", "Warmth", (0.0, -100.0, 100.0), PCT, "Cooler or warmer light"),
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::Curves,
        id: "curves",
        name: "Curves",
        family: Family::Colour,
        tip: "Bends brightness, for all colours or for red, green and blue alone",
        inputs: &["Picture", "Mask"],
        params: &[
            Param {
                key: "curves",
                label: "Curves",
                what: What::Curves,
                tip: "Click to add a point, drag it out to remove it",
            },
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::Balance,
        id: "balance",
        name: "Colour balance",
        family: Family::Colour,
        tip: "Tints shadows, midtones and highlights",
        inputs: &["Picture", "Mask"],
        params: &[
            colour("shadows", "Shadows", [0.5; 3], "Mid grey changes nothing"),
            colour("middle", "Midtones", [0.5; 3], "Mid grey changes nothing"),
            colour("lights", "Highlights", [0.5; 3], "Mid grey changes nothing"),
            switch("keep", "Keep brightness", true, "Changes only the colour"),
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::GradientMap,
        id: "gradient_map",
        name: "Gradient map",
        family: Family::Colour,
        tip: "Gives dark parts one colour and light parts another, with any steps between",
        inputs: &["Picture", "Mask"],
        params: &[
            Param {
                key: "gradient",
                label: "Gradient",
                what: What::Gradient,
                tip: "From the darkest to the lightest. Click to add a colour, drag it out to remove it",
            },
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::Flat,
        id: "flat",
        name: "Flat colour",
        family: Family::Colour,
        tip: "Turns everything painted into one colour",
        inputs: &["Picture", "Mask"],
        params: &[colour("colour", "Colour", [0.1, 0.1, 0.16], ""), strength(100.0)],
        fades: true,
    },
    Spec {
        kind: Kind::SelectColour,
        id: "select_colour",
        name: "Select colour",
        family: Family::Colour,
        tip: "Keeps only what is painted in one colour",
        inputs: &["Picture"],
        params: &[
            colour("colour", "Colour", [1.0, 0.0, 0.0], "Pick it from the drawing"),
            num("reach", "Tolerance", (10.0, 0.0, 100.0), PCT, "How different a colour may be"),
            num("soft", "Softness", (10.0, 0.0, 100.0), PCT, "Lets go of similar colours gradually"),
            switch("invert", "Everything else", false, "Keeps all but this colour"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::ReplaceColour,
        id: "replace_colour",
        name: "Replace colour",
        family: Family::Colour,
        tip: "Swaps paint colours for others, such as those for a night scene",
        inputs: &["Picture", "Mask"],
        params: &[
            Param {
                key: "palette",
                label: "Colours",
                what: What::Palette,
                tip: "On the left as painted, on the right as shown",
            },
            num("reach", "Tolerance", (6.0, 0.0, 100.0), PCT, "How different a painted colour may be"),
            num("soft", "Softness", (6.0, 0.0, 100.0), PCT, "Changes similar colours in part"),
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::Tone,
        id: "tone",
        name: "Tone and highlight",
        family: Family::Light,
        tip: "Shades a character with roughly drawn shapes, which never show outside of it",
        inputs: &["Picture", "Tone shape", "Highlight shape"],
        params: &[
            colour("tone", "Tone", [0.45, 0.42, 0.65], "Darkens what is below"),
            num("tone_strength", "Strength", (70.0, 0.0, 100.0), PCT, "Of the tone"),
            num("tone_soft", "Softness", (8.0, 0.0, 500.0), PX, "Of the edge of the tone"),
            switch("invert", "Shape is the lit side", false, "Tones everything but the drawn shape"),
            colour("light", "Highlight", [1.0, 0.93, 0.78], "Brightens what is below"),
            num("light_strength", "Strength", (60.0, 0.0, 100.0), PCT, "Of the highlight"),
            num("light_soft", "Softness", (4.0, 0.0, 500.0), PX, "Of the edge of the highlight"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Rim,
        id: "rim",
        name: "Rim light",
        family: Family::Light,
        tip: "Light along the edges, from one side",
        inputs: &["Picture", "Mask"],
        params: &[
            colour("colour", "Colour", [1.0, 0.95, 0.82], ""),
            num("angle", "Light from", (-60.0, -360.0, 360.0), DEG, "0 is the right, -90 the top"),
            num("width", "Width", (10.0, 0.0, 300.0), PX, ""),
            num("soft", "Softness", (4.0, 0.0, 300.0), PX, ""),
            switch("round", "All around", false, "Along every edge, whatever the direction"),
            Param { key: "mode", label: "Blend", what: What::Blend(BlendMode::Screen), tip: "" },
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::Shadow,
        id: "shadow",
        name: "Cast shadow",
        family: Family::Light,
        tip: "The shadow a character throws on the ground or a wall",
        inputs: &["Picture"],
        params: &[
            colour("colour", "Colour", [0.05, 0.06, 0.14], ""),
            strength(50.0),
            num("x", "X", (0.0, -4000.0, 4000.0), PX, "To the right"),
            num("y", "Y", (0.0, -4000.0, 4000.0), PX, "Down"),
            num("lean", "Lean", (35.0, -80.0, 80.0), DEG, "To which side it falls"),
            num(
                "height",
                "Height",
                (35.0, -300.0, 300.0),
                PCT,
                "100 is as high as the picture. Below 0 it falls to the front",
            ),
            num("soft", "Softness", (10.0, 0.0, 500.0), PX, ""),
            num("fade", "Fades away", (0.0, 0.0, 100.0), PCT, "Lighter towards its end"),
            switch("feet", "From the lowest point", true, "Off: from a fixed line, for characters that jump"),
            num("ground", "Ground line", (90.0, -100.0, 200.0), PCT, "Of the frame, from the top, when it is fixed"),
            choice("show", "Show", &["Picture and shadow", "Shadow only"], ""),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Glow,
        id: "glow",
        name: "Glow",
        family: Family::Light,
        tip: "Light that spreads from bright parts, or a soft haze over everything",
        inputs: &["Picture", "Mask"],
        params: &[
            choice("type", "Type", &["Glow of bright parts", "Soft diffusion"], ""),
            num("from", "From brightness", (70.0, 0.0, 100.0), PCT, "Darker parts do not glow"),
            num("size", "Size", (60.0, 0.0, 1000.0), PX, ""),
            colour("colour", "Tint", WHITE, ""),
            strength(60.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::LightWrap,
        id: "light_wrap",
        name: "Light wrap",
        family: Family::Light,
        tip: "Lets the light of the background spill over the edges of a character",
        inputs: &["Picture", "Background"],
        params: &[
            num("size", "Size", (25.0, 0.0, 500.0), PX, "How far the light reaches in"),
            switch("together", "On the background", true, "Off: the character alone"),
            strength(60.0),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Blur,
        id: "blur",
        name: "Blur",
        family: Family::Lens,
        tip: "Soft, in one direction, or away from a point",
        inputs: &["Picture", "Mask"],
        params: &[
            choice("type", "Type", &["Soft", "Directional", "Zoom"], ""),
            num("size", "Size", (20.0, 0.0, 1000.0), PX, "For zoom: at the edge of the frame"),
            num("angle", "Direction", (0.0, -360.0, 360.0), DEG, "For the directional one"),
            num("x", "Centre X", (50.0, -100.0, 200.0), PCT, "For the zoom"),
            num("y", "Centre Y", (50.0, -100.0, 200.0), PCT, "For the zoom"),
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::LensBlur,
        id: "lens_blur",
        name: "Lens blur",
        family: Family::Lens,
        tip: "Out of focus, the way a lens does it: bright spots become discs",
        inputs: &["Picture", "Mask"],
        params: &[
            num("size", "Size", (24.0, 0.0, 400.0), PX, "Of the discs"),
            choice("shape", "Shape", &["Round", "Six blades", "Five blades"], ""),
            num("turn", "Turn", (0.0, -360.0, 360.0), DEG, "Of the blades"),
            num("lights", "Bright spots", (30.0, 0.0, 100.0), PCT, "How much bright parts stand out"),
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::Lens,
        id: "lens",
        name: "Lens",
        family: Family::Lens,
        tip: "Bent lines, colour fringes and darker corners",
        inputs: &["Picture"],
        params: &[
            num("bend", "Distortion", (0.0, -100.0, 100.0), PCT, "Above 0 bulges out, below 0 pulls in"),
            num("fringe", "Colour fringes", (0.0, 0.0, 100.0), PX, "In the corners"),
            num("dark", "Dark corners", (0.0, 0.0, 100.0), PCT, ""),
            num("open", "Open", (60.0, 0.0, 150.0), PCT, "How much of the middle stays bright"),
            num("soft", "Softness", (60.0, 1.0, 100.0), PCT, "Of the dark corners"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Transform,
        id: "transform",
        name: "Transform",
        family: Family::Finish,
        tip: "Moves, scales and turns",
        inputs: &["Picture"],
        params: &[
            num("x", "X", (0.0, -8192.0, 8192.0), PX, "To the right"),
            num("y", "Y", (0.0, -8192.0, 8192.0), PX, "Down"),
            num("size", "Size", (100.0, 0.0, 2000.0), PCT, ""),
            num("turn", "Turn", (0.0, -36000.0, 36000.0), DEG, "Clockwise"),
            num("stretch", "Stretch", (100.0, 1.0, 1000.0), PCT, "Makes it wider than high"),
            num("cx", "Centre X", (50.0, -100.0, 200.0), PCT, "Stays in place when scaling and turning"),
            num("cy", "Centre Y", (50.0, -100.0, 200.0), PCT, "Stays in place when scaling and turning"),
            switch("flip", "Mirror", false, "Left becomes right"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Grow,
        id: "grow",
        name: "Grow / shrink",
        family: Family::Finish,
        tip: "Makes everything painted thicker or thinner",
        inputs: &["Picture"],
        params: &[
            num("size", "Size", (3.0, -300.0, 300.0), PX, "Below 0 takes away from the edges"),
            num("soft", "Softness", (0.0, 0.0, 300.0), PX, "Of the new edge"),
        ],
        fades: false,
    },
    Spec {
        kind: Kind::Distort,
        id: "distort",
        name: "Distort",
        family: Family::Finish,
        tip: "Water, hot air, or the wobble of lines drawn again and again",
        inputs: &["Picture", "Mask"],
        params: &[
            choice("type", "Type", &["Hot air", "Water", "Wobble"], ""),
            num("amount", "Amount", (8.0, 0.0, 500.0), PX, "How far things move"),
            num("size", "Size", (80.0, 2.0, 4000.0), PX, "Of the waves"),
            num("speed", "Speed", (100.0, 0.0, 1000.0), PCT, "For hot air and water"),
            num("hold", "Changes every", (2.0, 1.0, 100.0), FRM, "For the wobble"),
            num("seed", "Variation", (0.0, 0.0, 9999.0), PLAIN, "Another number, other waves"),
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::Grain,
        id: "grain",
        name: "Grain",
        family: Family::Finish,
        tip: "Film grain over everything that is painted",
        inputs: &["Picture", "Mask"],
        params: &[
            num("amount", "Amount", (20.0, 0.0, 100.0), PCT, ""),
            num("size", "Size", (1.5, 1.0, 50.0), PX, ""),
            num("colour", "In colour", (0.0, 0.0, 100.0), PCT, "0 is grey grain"),
            num("hold", "Changes every", (1.0, 1.0, 100.0), FRM, ""),
            num("seed", "Variation", (0.0, 0.0, 9999.0), PLAIN, "Another number, other grain"),
            strength(100.0),
        ],
        fades: true,
    },
    Spec {
        kind: Kind::Reroute,
        id: "reroute",
        name: "Reroute",
        family: Family::Layout,
        tip: "A bend in a link, to lead it around things",
        inputs: &[""],
        params: &[],
        fades: false,
    },
];

impl Kind {
    pub fn spec(self) -> &'static Spec {
        &SPECS[self as usize]
    }
    pub fn from_id(id: &str) -> Option<Kind> {
        SPECS.iter().find(|s| s.id == id).map(|s| s.kind)
    }
}
