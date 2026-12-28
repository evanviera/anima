//! The brush library: built-in brushes, imported Photoshop sets, own presets.

use crate::files::{extension, Files};
use crate::prefs;
use anima_core::{abr, brush, Brush, IRect};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

pub const PREVIEW: (u32, u32) = (200, 44);
pub const OWN: &str = "My brushes";

pub struct Group {
    pub name: String,
    pub brushes: Vec<Arc<Brush>>,
    /// Imported sets can be removed.
    pub imported: bool,
    /// What is different from the app that the set is from.
    pub notes: Vec<String>,
}

enum Preview {
    Pending,
    Ready(egui::TextureHandle),
}

pub struct Library {
    pub groups: Vec<Group>,
    pub open_group: Option<String>,
    pub search: String,
    /// The preset the current brush started from.
    pub current: Option<Arc<Brush>>,
    /// The same for the pencil.
    pub pencil: Option<Arc<Brush>>,
    previews: HashMap<usize, (Arc<Brush>, Preview)>,
    tx: Sender<(usize, egui::ColorImage)>,
    rx: Receiver<(usize, egui::ColorImage)>,
    ctx: egui::Context,
    own_changed: bool,
}

fn key(b: &Arc<Brush>) -> usize {
    Arc::as_ptr(b) as usize
}

fn own_path() -> PathBuf {
    prefs::dir().join("brushes").join("presets.json")
}

impl Library {
    pub fn new(files: &Files) -> Library {
        let mut groups: Vec<Group> = Vec::new();
        for b in brush::builtin() {
            match groups.iter_mut().find(|g| g.name == b.group) {
                Some(g) => g.brushes.push(Arc::new(b)),
                None => groups.push(Group {
                    name: b.group.clone(),
                    brushes: vec![Arc::new(b)],
                    imported: false,
                    notes: Vec::new(),
                }),
            }
        }
        let own: Vec<Brush> =
            std::fs::read(own_path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        if !own.is_empty() {
            let brushes = own.into_iter().map(Arc::new).collect();
            groups.insert(0, Group { name: OWN.into(), brushes, imported: false, notes: Vec::new() });
        }
        // Imported sets can be large; they appear when they are ready.
        files.background(|| {
            let mut sets = Vec::new();
            let mut paths: Vec<PathBuf> = std::fs::read_dir(prefs::dir().join("brushes"))
                .map(|d| d.flatten().map(|e| e.path()).filter(|p| extension(p) == "abr").collect())
                .unwrap_or_default();
            paths.sort();
            for p in paths {
                let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let set = std::fs::read(&p).map_err(|e| e.to_string());
                match set.and_then(|d| abr::import(&d, &name).map_err(|e| e.to_string())) {
                    Ok(i) => sets.push((name, i)),
                    Err(e) => log::warn!("{}: {e}", p.display()),
                }
            }
            Box::new(move |app| sets.into_iter().for_each(|(n, i)| app.library.add_group(&n, i)))
        });
        let (tx, rx) = channel();
        let mut lib = Library {
            groups,
            open_group: None,
            search: String::new(),
            current: None,
            pencil: None,
            previews: HashMap::new(),
            tx,
            rx,
            ctx: files.ctx.clone(),
            own_changed: false,
        };
        lib.pencil = lib.find("Pixel Pen");
        lib.current = lib.find("Ink Pen").or_else(|| lib.groups.last().and_then(|g| g.brushes.first().cloned()));
        lib
    }

    /// Every paper that a brush here has, by name.
    pub fn patterns(&self) -> Vec<Arc<brush::Pattern>> {
        let mut out: Vec<Arc<brush::Pattern>> = Vec::new();
        for t in self.groups.iter().flat_map(|g| &g.brushes).filter_map(|b| b.texture.as_ref()) {
            if !out.iter().any(|p| Arc::ptr_eq(p, &t.pattern) || (!p.id.is_empty() && p.id == t.pattern.id)) {
                out.push(t.pattern.clone());
            }
        }
        out.sort_by_key(|p| p.name.to_lowercase());
        out
    }

    fn find(&self, name: &str) -> Option<Arc<Brush>> {
        self.groups.iter().flat_map(|g| &g.brushes).find(|b| b.name == name).cloned()
    }

    pub fn starting_brush(&self) -> &Brush {
        self.current.as_ref().expect("there are built-in brushes")
    }

    pub fn starting_pencil(&self) -> Brush {
        self.pencil.as_deref().unwrap_or(self.starting_brush()).clone()
    }

    pub fn starting_eraser(&self) -> Brush {
        let mut b = Brush::new("Eraser", "", brush::Shape::round(24.0, 0.9, 0.08));
        b.buildup = brush::Buildup::Max;
        b.dynamics.size = brush::Dynamic::pressure(0.25);
        b
    }

    pub fn add_group(&mut self, name: &str, set: abr::Import) {
        self.groups.retain(|g| !(g.imported && g.name == name));
        let brushes = set.brushes.into_iter().map(Arc::new).collect();
        let notes = set.skipped.into_iter().chain(set.differs).collect();
        self.groups.push(Group { name: name.into(), brushes, imported: true, notes });
    }

    pub fn remove_group(&mut self, name: &str) {
        self.groups.retain(|g| !(g.imported && g.name == name));
        let _ = std::fs::remove_file(prefs::dir().join("brushes").join(format!("{name}.abr")));
    }

    /// Returns it as it is in the list now: its name may have been taken.
    pub fn save_preset(&mut self, brush: &Brush) -> Arc<Brush> {
        let mut b = brush.clone();
        b.group = OWN.into();
        let own = match self.groups.iter().position(|g| g.name == OWN && !g.imported) {
            Some(i) => i,
            None => {
                self.groups
                    .insert(0, Group { name: OWN.into(), brushes: Vec::new(), imported: false, notes: Vec::new() });
                0
            }
        };
        let names: Vec<String> = self.groups[own].brushes.iter().map(|b| b.name.clone()).collect();
        let base = b.name.clone();
        let mut n = 2;
        while names.contains(&b.name) {
            b.name = format!("{base} {n}");
            n += 1;
        }
        let b = Arc::new(b);
        self.groups[own].brushes.push(b.clone());
        self.open_group = Some(OWN.into());
        self.own_changed = true;
        self.save();
        b
    }

    pub fn remove_preset(&mut self, brush: &Arc<Brush>) {
        for g in self.groups.iter_mut().filter(|g| g.name == OWN) {
            g.brushes.retain(|b| !Arc::ptr_eq(b, brush));
        }
        self.groups.retain(|g| !g.brushes.is_empty());
        self.own_changed = true;
        self.save();
    }

    pub fn save(&mut self) {
        if !std::mem::take(&mut self.own_changed) {
            return;
        }
        let own: Vec<&Brush> =
            self.groups.iter().filter(|g| g.name == OWN).flat_map(|g| &g.brushes).map(|b| &**b).collect();
        let json = serde_json::to_vec(&own).unwrap_or_default();
        if let Err(e) = prefs::write_safely(&own_path(), &json) {
            log::warn!("could not save presets: {e}");
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((k, image)) = self.rx.try_recv() {
            if let Some((_, p)) = self.previews.get_mut(&k) {
                *p = Preview::Ready(ctx.load_texture("brush", image, egui::TextureOptions::LINEAR));
            }
        }
    }

    /// Sample stroke of a brush; rendered in the background on first use.
    pub fn preview(&mut self, b: &Arc<Brush>) -> Option<egui::TextureId> {
        let k = key(b);
        if let Some((_, p)) = self.previews.get(&k) {
            return match p {
                Preview::Ready(t) => Some(t.id()),
                Preview::Pending => None,
            };
        }
        self.previews.insert(k, (b.clone(), Preview::Pending));
        let (b, tx, ctx) = (b.clone(), self.tx.clone(), self.ctx.clone());
        crate::files::workers().spawn(move || {
            let (w, h) = PREVIEW;
            // Rendered in black and shown in white, unless it has colours.
            let colorful = b.is_colorful();
            let px = b.preview(w * 2, h * 2).read_rect(IRect::from_size(w * 2, h * 2));
            let shown = |p: &[u8; 4]| match colorful {
                true => egui::Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]),
                false => egui::Color32::from_white_alpha(p[3]),
            };
            let pixels = px.iter().map(shown).collect();
            let _ = tx.send((k, egui::ColorImage::new([w as usize * 2, h as usize * 2], pixels)));
            ctx.request_repaint();
        });
        None
    }
}
