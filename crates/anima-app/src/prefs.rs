//! Settings that survive a restart.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Folder for preferences, brushes and recovery files.
pub fn dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ANIMA_HOME") {
        return dir.into();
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

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Onion {
    pub on: bool,
    pub prev: u32,
    pub next: u32,
    pub opacity: f32,
    /// Colour the neighbours instead of showing them as drawn.
    pub tint: bool,
    pub prev_color: [u8; 3],
    pub next_color: [u8; 3],
}

impl Default for Onion {
    fn default() -> Self {
        Onion {
            on: false,
            prev: 1,
            next: 1,
            opacity: 0.35,
            tint: true,
            prev_color: [224, 60, 50],
            next_color: [40, 150, 90],
        }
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

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub recent: Vec<PathBuf>,
    pub palette: Vec<[u8; 3]>,
    pub fg: [f32; 3],
    pub bg: [f32; 3],
    pub onion: Onion,
    pub fill: Fill,
    pub new: NewProject,
    /// Drawing where there is no drawing makes one.
    pub auto_create: bool,
    /// Drawing in the middle of a hold splits it first.
    pub auto_break: bool,
    /// New drawings start with this exposure.
    pub exposure: u32,
    pub loop_playback: bool,
    pub play_project: bool,
    pub show_shots: bool,
    /// Minutes between recovery saves.
    pub autosave: f32,
    /// Turned off by people whose tablet driver misreports pressure.
    pub pen_pressure: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            recent: Vec::new(),
            palette: Vec::new(),
            fg: [0.1, 0.1, 0.11],
            bg: [1.0; 3],
            onion: Onion::default(),
            fill: Fill::default(),
            new: NewProject::default(),
            auto_create: true,
            auto_break: false,
            exposure: 1,
            loop_playback: true,
            play_project: false,
            show_shots: true,
            autosave: 3.0,
            pen_pressure: true,
        }
    }
}

impl Prefs {
    fn path() -> PathBuf {
        dir().join("preferences.json")
    }

    pub fn load() -> Prefs {
        let text = std::fs::read(Self::path()).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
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
