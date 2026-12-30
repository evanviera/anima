//! Settings that survive a restart.

use crate::keys::KeyPrefs;
use crate::presets::Presets;
use anima_core::Mark;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Folder for preferences, brushes and recovery files.
pub fn dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ANIMA_HOME") {
        return dir.into();
    }
    if cfg!(test) {
        return std::env::temp_dir().join(format!("anima-test-home-{}", std::process::id()));
    }
    let var = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = || var("HOME").unwrap_or_else(std::env::temp_dir);
    if cfg!(target_os = "windows") {
        var("APPDATA").unwrap_or_else(std::env::temp_dir).join("Anima")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Anima")
    } else {
        var("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config")).join("anima")
    }
}

/// Writes through a temporary file, so a crash never leaves half a file.
pub fn write_safely(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// Which drawings the light table and flipping go by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Which {
    #[default]
    All,
    Breakdowns,
    Keys,
}

impl Which {
    pub const ALL: [Which; 3] = [Which::All, Which::Breakdowns, Which::Keys];

    pub fn label(self) -> &'static str {
        match self {
            Which::All => "All drawings",
            Which::Breakdowns => "Keys and breakdowns",
            Which::Keys => "Keys only",
        }
    }

    pub fn includes(self, m: Mark) -> bool {
        match self {
            Which::All => true,
            Which::Breakdowns => matches!(m, Mark::Key | Mark::Breakdown),
            Which::Keys => m == Mark::Key,
        }
    }
}

/// How many neighbours on each side the light table can show.
pub const LEVELS: usize = 8;

/// What the light table shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Table {
    /// Opacity of the neighbours, nearest first; 0 is off.
    pub before: [f32; LEVELS],
    pub after: [f32; LEVELS],
    pub which: Which,
    /// Colour the neighbours instead of showing them as drawn.
    pub tint: bool,
    /// On top of everything instead of under the drawing.
    pub in_front: bool,
}

impl Default for Table {
    fn default() -> Self {
        Table::fading(1, 1, 0.35)
    }
}

impl Table {
    /// The nearest drawing at full strength, the others weaker and weaker.
    fn fading(before: usize, after: usize, strength: f32) -> Table {
        let side =
            |n: usize| std::array::from_fn(|i| if i < n { strength * (1.0 - i as f32 / n as f32 * 0.8) } else { 0.0 });
        Table { before: side(before), after: side(after), which: Which::All, tint: true, in_front: false }
    }

    pub fn presets() -> Vec<(&'static str, Table)> {
        vec![
            ("One before, one after", Table::fading(1, 1, 0.35)),
            ("Three before", Table::fading(3, 0, 0.45)),
            ("Two before, two after", Table::fading(2, 2, 0.4)),
            ("Nearest keys", Table { which: Which::Keys, ..Table::fading(1, 1, 0.45) }),
            ("Keys and breakdowns", Table { which: Which::Breakdowns, ..Table::fading(2, 2, 0.4) }),
            ("As drawn", Table { tint: false, ..Table::fading(1, 1, 0.5) }),
        ]
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Onion {
    pub on: bool,
    pub table: Table,
    /// Goes on in the shots before and after this one.
    pub across: bool,
    pub prev_color: [u8; 3],
    pub next_color: [u8; 3],
    /// Set-ups saved by the user.
    pub saved: Vec<(String, Table)>,
}

impl Default for Onion {
    fn default() -> Self {
        Onion {
            on: false,
            table: Table::default(),
            across: true,
            prev_color: [224, 60, 50],
            next_color: [40, 150, 90],
            saved: Vec::new(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Flip {
    pub which: Which,
    /// Return to the drawing one started from.
    pub back: bool,
    /// Drawings on each side for the quick preview.
    pub around: u32,
}

impl Default for Flip {
    fn default() -> Self {
        Flip { which: Which::All, back: true, around: 2 }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Fill {
    pub tolerance: f32,
    pub expand: u32,
    pub close_gaps: u32,
    pub contiguous: bool,
    /// Look at every visible layer, not only the one being painted.
    pub all_layers: bool,
    /// Put the colour under existing paint.
    pub behind: bool,
}

impl Default for Fill {
    fn default() -> Self {
        Fill { tolerance: 0.25, expand: 1, close_gaps: 0, contiguous: true, all_layers: true, behind: false }
    }
}

/// How the wand finds what to select.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Wand {
    pub tolerance: f32,
    pub contiguous: bool,
    pub all_layers: bool,
    pub smooth: bool,
}

impl Default for Wand {
    fn default() -> Self {
        Wand { tolerance: 0.15, contiguous: true, all_layers: false, smooth: true }
    }
}

/// Tools that can leave out soft edges, as the pencil always does.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hard {
    pub eraser: bool,
    /// Lines and shapes.
    pub shapes: bool,
}

/// Which lines are rough ones.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Rough {
    /// Only `color`. Otherwise everything that is not dark.
    pub one: bool,
    pub color: [u8; 3],
    pub tolerance: f32,
    /// The eraser leaves everything else alone.
    pub erase: bool,
}

impl Default for Rough {
    fn default() -> Self {
        Rough { one: false, color: [90, 130, 220], tolerance: 0.15, erase: false }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NewProject {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub background: Option<[u8; 3]>,
}

impl Default for NewProject {
    fn default() -> Self {
        NewProject { width: 1920, height: 1080, fps: 24.0, background: Some([255; 3]) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Structure {
    Follow,
    Lock,
    Free,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub film: crate::film::FilmPrefs,
    pub recent: Vec<PathBuf>,
    pub palette: Vec<[u8; 3]>,
    pub fg: [f32; 3],
    pub bg: [f32; 3],
    pub picker: crate::picker::PickerPrefs,
    /// The keys in use, and other sets that people have made.
    pub keys: KeyPrefs,
    pub key_sets: Vec<KeyPrefs>,
    /// Where this was before it became a part of the keys.
    #[serde(skip_serializing)]
    pub wheel_resizes: bool,
    pub onion: Onion,
    pub flip: Flip,
    pub fill: Fill,
    pub wand: Wand,
    pub gradient: crate::gradients::GradientPrefs,
    pub lasso: crate::lasso_fill::LassoPrefs,
    pub hard: Hard,
    /// Blending takes its colours from all that can be seen, not only from the
    /// layer it paints on.
    pub blend_all: bool,
    pub rough: Rough,
    pub layers: Presets,
    pub new: NewProject,
    /// Drawing where there is no drawing makes one.
    pub auto_create: bool,
    /// Drawing in the middle of a hold splits it first.
    pub auto_break: bool,
    /// New drawings start with this exposure.
    pub exposure: u32,
    /// Pasting and dropping drawings replaces what is there.
    pub overwrite: bool,
    /// Who decides about the timing of a duplicated structure.
    pub structure: Structure,
    pub loop_playback: bool,
    pub play_project: bool,
    /// Playing a shot leaves out what the edit does not use of it.
    pub play_edit: bool,
    /// How dark it is outside of the frame of the camera, up to black.
    pub passepartout: f32,
    /// The colour around the canvas.
    pub around: crate::around::Surround,
    /// Hear the sound while dragging the playhead.
    pub scrub_sound: bool,
    pub show_shots: bool,
    /// Minutes between recovery saves.
    pub autosave: f32,
    /// Turned off by people whose tablet driver misreports pressure.
    pub pen_pressure: bool,
    /// AI apps on this computer may work with the project.
    pub ai: bool,
    pub updates: crate::update::UpdatePrefs,
    pub guides: crate::guides::GuidePrefs,
    pub hold: crate::held::HoldPrefs,
    pub record: crate::record::RecordPrefs,
    pub dock: crate::dock::DockPrefs,
}

/// How dark it is outside of the frame until somebody changes that.
pub const PASSEPARTOUT: f32 = 0.5;

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            film: Default::default(),
            recent: Vec::new(),
            palette: Vec::new(),
            fg: [0.1, 0.1, 0.11],
            bg: [1.0; 3],
            picker: Default::default(),
            keys: KeyPrefs::default(),
            key_sets: Vec::new(),
            wheel_resizes: false,
            onion: Onion::default(),
            flip: Flip::default(),
            fill: Fill::default(),
            wand: Default::default(),
            gradient: Default::default(),
            lasso: Default::default(),
            hard: Hard::default(),
            blend_all: true,
            rough: Rough::default(),
            layers: Presets::default(),
            new: NewProject::default(),
            auto_create: true,
            auto_break: false,
            exposure: 1,
            overwrite: false,
            structure: Structure::Follow,
            loop_playback: true,
            play_project: false,
            play_edit: true,
            passepartout: PASSEPARTOUT,
            around: Default::default(),
            scrub_sound: true,
            show_shots: true,
            autosave: 3.0,
            pen_pressure: true,
            ai: false,
            updates: Default::default(),
            guides: Default::default(),
            hold: Default::default(),
            record: Default::default(),
            dock: Default::default(),
        }
    }
}

impl Prefs {
    fn path() -> PathBuf {
        dir().join("preferences.json")
    }

    pub fn load() -> Prefs {
        let text = std::fs::read(Self::path()).unwrap_or_default();
        let mut p: Prefs = serde_json::from_slice(&text).unwrap_or_default();
        p.keys.hand.wheel_resizes |= std::mem::take(&mut p.wheel_resizes);
        p.update_keys();
        p
    }

    pub fn save(&self) {
        let json = serde_json::to_vec_pretty(self).unwrap_or_default();
        if let Err(e) = write_safely(&Self::path(), &json) {
            log::warn!("could not save preferences: {e}");
        }
    }

    pub fn add_recent(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(10);
        self.save();
    }

    pub fn add_color(&mut self, c: [u8; 3]) {
        if let Some(i) = self.palette.iter().position(|p| *p == c) {
            if i < 8 {
                return;
            }
            self.palette.remove(i);
        }
        self.palette.insert(0, c);
        self.palette.truncate(24);
    }
}
