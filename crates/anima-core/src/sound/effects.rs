//! What effects there are for the sound, with their knobs. The mixer, the file
//! format and the effects themselves all go by this list.

use crate::doc::new_id;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Eq,
    Compressor,
    Limiter,
    Reverb,
    Delay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Db,
    Hertz,
    Milliseconds,
    Seconds,
    Percent,
    /// How many dB go in for one that comes out.
    Ratio,
    Octaves,
    /// Off or on.
    Switch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knob {
    /// Its name in files.
    pub key: &'static str,
    pub label: &'static str,
    pub tip: &'static str,
    pub unit: Unit,
    pub range: (f32, f32),
    pub usual: f32,
}

impl Knob {
    /// Equal steps of it multiply the value, as with pitch.
    pub fn is_log(&self) -> bool {
        matches!(self.unit, Unit::Hertz | Unit::Milliseconds | Unit::Seconds | Unit::Ratio) && self.range.0 > 0.0
    }

    /// The end of its range where it does nothing.
    pub fn is_off(&self, v: f32) -> bool {
        match self.key {
            "low_cut" => v <= self.range.0,
            "high_cut" => v >= self.range.1,
            _ => false,
        }
    }

    /// A value for people to read.
    pub fn text(&self, v: f32) -> String {
        match self.unit {
            _ if self.is_off(v) => "Off".into(),
            Unit::Db => format!("{v:+.1} dB").replace("+0.0", "0.0").replace("-0.0", "0.0"),
            Unit::Hertz if v >= 1000.0 => format!("{:.1} kHz", v / 1000.0),
            Unit::Hertz => format!("{v:.0} Hz"),
            Unit::Milliseconds if v < 10.0 => format!("{v:.1} ms"),
            Unit::Milliseconds => format!("{v:.0} ms"),
            Unit::Seconds => format!("{v:.1} s"),
            Unit::Percent => format!("{v:.0} %"),
            Unit::Ratio => format!("{v:.1} : 1"),
            Unit::Octaves => format!("{v:.1} oct"),
            Unit::Switch => if v >= 0.5 { "On" } else { "Off" }.into(),
        }
    }
}

/// Settings to start from. Knobs that are not in it are as usual.
#[derive(Debug)]
pub struct Preset {
    pub name: &'static str,
    pub values: &'static [(&'static str, f32)],
}

/// The most knobs an effect can have.
pub const MOST: usize = 9;

const fn knob(
    key: &'static str,
    label: &'static str,
    unit: Unit,
    range: (f32, f32),
    usual: f32,
    tip: &'static str,
) -> Knob {
    Knob { key, label, tip, unit, range, usual }
}
const fn preset(name: &'static str, values: &'static [(&'static str, f32)]) -> Preset {
    Preset { name, values }
}

use Unit::*;

const EQ: [Knob; 9] = [
    knob(
        "low_cut",
        "Low cut",
        Hertz,
        (20.0, 2000.0),
        20.0,
        "Takes away everything below: rumble, wind, handling noise",
    ),
    knob("low", "Lows", Db, (-18.0, 18.0), 0.0, "Warmth and weight"),
    knob("low_at", "Lows at", Hertz, (40.0, 600.0), 120.0, "Up to where that reaches"),
    knob("mid", "Mids", Db, (-18.0, 18.0), 0.0, "More or less of what is around one pitch"),
    knob("mid_at", "Mids at", Hertz, (150.0, 9000.0), 1500.0, "Which pitch that is"),
    knob("mid_width", "Width", Octaves, (0.2, 4.0), 1.5, "How much around it is changed as well"),
    knob("high", "Highs", Db, (-18.0, 18.0), 0.0, "Air and sharpness"),
    knob("high_at", "Highs at", Hertz, (1500.0, 16000.0), 6000.0, "From where on that counts"),
    knob(
        "high_cut",
        "High cut",
        Hertz,
        (500.0, 20000.0),
        20000.0,
        "Takes away everything above: hiss, or a voice through a wall",
    ),
];

const COMPRESSOR: [Knob; 6] = [
    knob(
        "threshold",
        "Louder than",
        Db,
        (-60.0, 0.0),
        -20.0,
        "It does something as soon as the sound is louder than this",
    ),
    knob("ratio", "Ratio", Ratio, (1.0, 20.0), 3.0, "How much of what is louder is held back"),
    knob("amount", "Turn down by", Db, (0.0, 40.0), 10.0, "How much quieter it gets while the other one is heard"),
    knob("attack", "Goes down in", Milliseconds, (0.5, 500.0), 10.0, "How fast it reacts"),
    knob("release", "Comes back in", Milliseconds, (20.0, 3000.0), 150.0, "How fast it lets go again"),
    knob("gain", "Louder after", Db, (0.0, 24.0), 0.0, "Makes up for what was held back"),
];

const LIMITER: [Knob; 3] = [
    knob("gain", "Louder before", Db, (0.0, 24.0), 0.0, "Pushes the sound against the limit: louder, but flatter"),
    knob(
        "ceiling",
        "Never above",
        Db,
        (-12.0, 0.0),
        -1.0,
        "No peak gets louder than this. -1 dB is right for nearly everything",
    ),
    knob("release", "Comes back in", Milliseconds, (20.0, 1000.0), 120.0, "How fast it lets go after a peak"),
];

const REVERB: [Knob; 7] = [
    knob(
        "mix",
        "Amount",
        Percent,
        (0.0, 100.0),
        25.0,
        "100 % is only the reverb. That is right for a group others are sent to",
    ),
    knob("time", "Length", Seconds, (0.2, 12.0), 1.6, "How long it takes until nothing is heard any more"),
    knob("size", "Room size", Percent, (5.0, 100.0), 45.0, "How far apart the walls are"),
    knob("before", "Pause before", Milliseconds, (0.0, 200.0), 12.0, "Keeps words clear in large rooms"),
    knob("tone", "Brightness", Percent, (0.0, 100.0), 50.0, "Curtains and carpets, or stone and glass"),
    knob("low_cut", "Low cut", Hertz, (20.0, 600.0), 140.0, "Keeps the reverb from getting muddy"),
    knob("width", "Width", Percent, (0.0, 100.0), 100.0, "From the middle only, or from all around"),
];

const DELAY: [Knob; 5] = [
    knob("mix", "Amount", Percent, (0.0, 100.0), 25.0, "100 % is only the echo"),
    knob("time", "Time", Milliseconds, (20.0, 2000.0), 350.0, "Until the echo comes"),
    knob("again", "Again", Percent, (0.0, 90.0), 35.0, "How much of it is repeated"),
    knob("high_cut", "High cut", Hertz, (500.0, 20000.0), 5000.0, "Every echo gets duller"),
    knob("sides", "Side to side", Switch, (0.0, 1.0), 0.0, "The echoes jump between left and right"),
];

const EQ_PRESETS: [Preset; 8] = [
    preset(
        "Clear voice",
        &[
            ("low_cut", 80.0),
            ("low", -2.0),
            ("low_at", 250.0),
            ("mid", 3.0),
            ("mid_at", 3200.0),
            ("high", 2.0),
            ("high_at", 9000.0),
        ],
    ),
    preset(
        "Warm voice",
        &[("low_cut", 60.0), ("low", 3.0), ("low_at", 180.0), ("mid", -2.0), ("mid_at", 2800.0), ("high", -1.0)],
    ),
    preset("No rumble", &[("low_cut", 100.0)]),
    preset("Room for speech", &[("mid", -4.0), ("mid_at", 2200.0), ("mid_width", 2.4)]),
    preset(
        "Telephone",
        &[("low_cut", 400.0), ("high_cut", 3200.0), ("mid", 6.0), ("mid_at", 1700.0), ("mid_width", 1.2)],
    ),
    preset(
        "Old radio",
        &[("low_cut", 250.0), ("high_cut", 4500.0), ("mid", 5.0), ("mid_at", 1100.0), ("low", -4.0), ("low_at", 300.0)],
    ),
    preset("Behind a wall", &[("high_cut", 550.0), ("low", 3.0)]),
    preset("Under water", &[("high_cut", 500.0), ("low", 6.0), ("mid", -10.0), ("mid_at", 700.0), ("mid_width", 2.0)]),
];

const COMPRESSOR_PRESETS: [Preset; 5] = [
    preset("Even voice", &[("threshold", -24.0), ("ratio", 3.0), ("attack", 8.0), ("release", 160.0), ("gain", 5.0)]),
    preset(
        "Close and firm voice",
        &[("threshold", -30.0), ("ratio", 5.0), ("attack", 3.0), ("release", 120.0), ("gain", 10.0)],
    ),
    preset(
        "Holds a group together",
        &[("threshold", -18.0), ("ratio", 2.0), ("attack", 30.0), ("release", 250.0), ("gain", 2.0)],
    ),
    preset(
        "Punchy effects",
        &[("threshold", -20.0), ("ratio", 4.0), ("attack", 25.0), ("release", 90.0), ("gain", 4.0)],
    ),
    preset(DUCK, &[("threshold", -42.0), ("amount", 10.0), ("attack", 200.0), ("release", 900.0)]),
];
/// The preset that listens to something else.
pub const DUCK: &str = "Music under speech";

const LIMITER_PRESETS: [Preset; 3] = [
    preset("Only against peaks", &[]),
    preset("Louder", &[("gain", 4.0)]),
    preset("As loud as it gets", &[("gain", 9.0), ("release", 60.0)]),
];

const REVERB_PRESETS: [Preset; 9] = [
    preset("Living room", &[("mix", 15.0), ("time", 0.4), ("size", 15.0), ("before", 2.0), ("tone", 30.0)]),
    preset(
        "Bathroom",
        &[("mix", 28.0), ("time", 0.9), ("size", 10.0), ("before", 1.0), ("tone", 90.0), ("low_cut", 200.0)],
    ),
    preset("Stairs", &[("mix", 30.0), ("time", 2.2), ("size", 30.0), ("before", 8.0), ("tone", 75.0)]),
    preset("Hall", &[("mix", 25.0), ("time", 2.0), ("size", 65.0), ("before", 22.0), ("tone", 50.0)]),
    preset("Church", &[("mix", 32.0), ("time", 5.0), ("size", 90.0), ("before", 35.0), ("tone", 40.0)]),
    preset(
        "Cave",
        &[("mix", 38.0), ("time", 3.5), ("size", 100.0), ("before", 55.0), ("tone", 20.0), ("low_cut", 60.0)],
    ),
    preset(
        "Forest",
        &[("mix", 14.0), ("time", 1.1), ("size", 100.0), ("before", 40.0), ("tone", 15.0), ("low_cut", 250.0)],
    ),
    preset(
        "Dream",
        &[("mix", 50.0), ("time", 9.0), ("size", 80.0), ("before", 0.0), ("tone", 65.0), ("low_cut", 250.0)],
    ),
    preset("To send to", &[("mix", 100.0)]),
];

const DELAY_PRESETS: [Preset; 5] = [
    preset("Once, short", &[("mix", 25.0), ("time", 110.0), ("again", 0.0), ("high_cut", 8000.0)]),
    preset("Canyon", &[("mix", 30.0), ("time", 650.0), ("again", 45.0), ("high_cut", 2200.0)]),
    preset("Stadium", &[("mix", 30.0), ("time", 280.0), ("again", 40.0), ("high_cut", 3500.0), ("sides", 1.0)]),
    preset("Thoughts", &[("mix", 28.0), ("time", 420.0), ("again", 55.0), ("high_cut", 4000.0), ("sides", 1.0)]),
    preset("To send to", &[("mix", 100.0)]),
];

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Eq, Kind::Compressor, Kind::Limiter, Kind::Reverb, Kind::Delay];

    /// Its name in files.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Eq => "eq",
            Kind::Compressor => "compressor",
            Kind::Limiter => "limiter",
            Kind::Reverb => "reverb",
            Kind::Delay => "delay",
        }
    }
    pub fn from_key(key: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Eq => "EQ",
            Kind::Compressor => "Compressor",
            Kind::Limiter => "Limiter",
            Kind::Reverb => "Reverb",
            Kind::Delay => "Delay",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Kind::Eq => "More or less of the lows, the mids and the highs",
            Kind::Compressor => "Evens out what is loud and what is quiet, or turns music down while somebody speaks",
            Kind::Limiter => "Nothing gets louder than you allow",
            Kind::Reverb => "The sound of a room",
            Kind::Delay => "Echoes",
        }
    }

    pub fn knobs(self) -> &'static [Knob] {
        match self {
            Kind::Eq => &EQ,
            Kind::Compressor => &COMPRESSOR,
            Kind::Limiter => &LIMITER,
            Kind::Reverb => &REVERB,
            Kind::Delay => &DELAY,
        }
    }

    pub fn presets(self) -> &'static [Preset] {
        match self {
            Kind::Eq => &EQ_PRESETS,
            Kind::Compressor => &COMPRESSOR_PRESETS,
            Kind::Limiter => &LIMITER_PRESETS,
            Kind::Reverb => &REVERB_PRESETS,
            Kind::Delay => &DELAY_PRESETS,
        }
    }
}

/// An effect in a channel of the mixer.
#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    pub id: u64,
    pub kind: Kind,
    pub on: bool,
    /// In the order of [`Kind::knobs`].
    pub(crate) values: [f32; MOST],
    /// Of a compressor: the channel that turns it down, if not its own sound.
    pub listens: Option<u64>,
}

impl Effect {
    pub fn new(kind: Kind) -> Effect {
        let mut e = Effect { id: new_id(), kind, on: true, values: [0.0; MOST], listens: None };
        e.reset();
        e
    }

    /// The same with an id of its own.
    pub fn copy(&self) -> Effect {
        Effect { id: new_id(), ..self.clone() }
    }

    fn reset(&mut self) {
        self.kind.knobs().iter().zip(&mut self.values).for_each(|(k, v)| *v = k.usual);
    }

    pub fn value(&self, key: &str) -> f32 {
        self.kind.knobs().iter().position(|k| k.key == key).map_or(0.0, |i| self.values[i])
    }

    /// Sets a knob, as far as it goes. What it does not have is left out.
    pub fn set(&mut self, key: &str, v: f32) {
        let Some(i) = self.kind.knobs().iter().position(|k| k.key == key) else { return };
        let k = &self.kind.knobs()[i];
        if v.is_finite() {
            self.values[i] = v.clamp(k.range.0, k.range.1);
        }
    }

    pub(super) fn values(&self) -> &[f32; MOST] {
        &self.values
    }

    /// Which of its knobs do anything, going by the others.
    pub fn shown(&self) -> impl Iterator<Item = (&'static Knob, f32)> + '_ {
        let other = self.listens.is_some();
        let matters = move |k: &Knob| match (self.kind, k.key) {
            (Kind::Compressor, "amount") => other,
            (Kind::Compressor, "ratio" | "gain") => !other,
            _ => true,
        };
        self.kind.knobs().iter().zip(self.values).filter(move |(k, _)| matters(k))
    }

    pub fn use_preset(&mut self, p: &Preset) {
        self.reset();
        p.values.iter().for_each(|(k, v)| self.set(k, *v));
    }

    /// The preset that it is set to.
    pub fn preset(&self) -> Option<&'static Preset> {
        let is = |p: &&Preset| {
            let mut e = self.clone();
            e.use_preset(p);
            e.values == self.values && (p.name == DUCK) == self.listens.is_some()
        };
        self.kind.presets().iter().find(is)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_within_reach_of_the_knobs() {
        for kind in Kind::ALL {
            let knobs = kind.knobs();
            assert!(knobs.len() <= MOST && Kind::from_key(kind.key()) == Some(kind));
            for k in knobs {
                assert!(k.range.0 < k.range.1 && (k.range.0..=k.range.1).contains(&k.usual), "{kind:?} {}", k.key);
                assert_eq!(knobs.iter().filter(|o| o.key == k.key).count(), 1);
            }
            for p in kind.presets() {
                for (key, v) in p.values {
                    let k = knobs.iter().find(|k| k.key == *key).unwrap_or_else(|| panic!("{} has no {key}", p.name));
                    assert!((k.range.0..=k.range.1).contains(v), "{}: {key}", p.name);
                }
                let mut e = Effect { listens: (p.name == DUCK).then_some(1), ..Effect::new(kind) };
                e.use_preset(p);
                assert_eq!(e.preset().map(|p| p.name), Some(p.name));
            }
        }
    }

    #[test]
    fn values_are_kept_within_reason() {
        let mut e = Effect::new(Kind::Limiter);
        e.set("ceiling", 40.0);
        e.set("gain", f32::NAN);
        e.set("nonsense", 1.0);
        assert_eq!((e.value("ceiling"), e.value("gain"), e.value("nonsense")), (0.0, 0.0, 0.0));
        let k = &Kind::Eq.knobs()[8];
        assert_eq!((k.text(20_000.0), k.text(3200.0)), ("Off".into(), "3.2 kHz".into()));
        assert_eq!(Kind::Eq.knobs()[1].text(-0.01), "0.0 dB");
        assert_eq!(Kind::Eq.knobs()[1].text(3.0), "+3.0 dB");
    }
}
