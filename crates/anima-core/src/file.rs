//! The `.anima` project file.
//!
//! ```text
//! magic(8) | manifest offset u64 | manifest length u64 | tile blobs... | manifest JSON
//! ```
//!
//! Tiles are stored once each (duplicated drawings cost nothing on disk) and
//! LZ4-compressed, so saving a feature-sized shot takes well under a second.
//! Saving goes to a temporary file that is renamed into place: a crash never
//! damages the previous version.

use crate::blend::BlendMode;
use crate::doc::{Behavior, Instance, Layer, Project, Shot, MAX_FRAME};
use crate::image::{Image, Px, Tile, TILE_LEN};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

pub const EXTENSION: &str = "anima";
const MAGIC: &[u8; 8] = b"ANIMA\x01\r\n";
const HEADER: u64 = 24;
const VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("this is not an Anima project")]
    NotAProject,
    #[error("this project was made with a newer version of Anima (format {0})")]
    TooNew(u32),
    #[error("the project file is damaged: {0}")]
    Damaged(String),
}

fn damaged(what: impl std::fmt::Display) -> FileError {
    FileError::Damaged(what.to_string())
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    name: String,
    width: u32,
    height: u32,
    fps: f32,
    background: Option<[u8; 3]>,
    shots: Vec<ShotDto>,
    /// Per image: (tile x, tile y, blob index).
    images: Vec<Vec<(i32, i32, u32)>>,
    /// (offset, compressed length)
    blobs: Vec<(u64, u32)>,
}

#[derive(Serialize, Deserialize)]
struct ShotDto {
    name: String,
    #[serde(default)]
    marks: Option<(u32, u32)>,
    layers: Vec<LayerDto>,
}

#[derive(Serialize, Deserialize)]
struct LayerDto {
    name: String,
    start: u32,
    /// (image index, exposure)
    instances: Vec<(u32, u32)>,
    #[serde(default)]
    pre: Behavior,
    #[serde(default)]
    post: Behavior,
    opacity: f32,
    #[serde(default)]
    blend: BlendMode,
    visible: bool,
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    alpha_lock: bool,
    #[serde(default)]
    light_table: bool,
    #[serde(default)]
    tag: u8,
    #[serde(default)]
    clip: bool,
    #[serde(default)]
    depth: u8,
    /// Absent for paint layers, otherwise whether the folder is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<bool>,
}

pub fn save(project: &Project, path: &Path) -> Result<(), FileError> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let result = write(project, &tmp).and_then(|_| Ok(std::fs::rename(&tmp, path)?));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn write(project: &Project, path: &Path) -> Result<(), FileError> {
    let mut images: Vec<Vec<(i32, i32, u32)>> = Vec::new();
    let mut image_index: HashMap<u64, u32> = HashMap::new();
    let mut tile_index: HashMap<u64, u32> = HashMap::new();
    let mut tiles: Vec<Arc<Tile>> = Vec::new();
    let mut add_image = |img: &Image| -> u32 {
        *image_index.entry(img.rev()).or_insert_with(|| {
            let list = img.tiles().map(|((x, y), t)| {
                let blob = *tile_index.entry(t.id()).or_insert_with(|| {
                    tiles.push(t.clone());
                    tiles.len() as u32 - 1
                });
                (x, y, blob)
            });
            images.push(list.collect());
            images.len() as u32 - 1
        })
    };
    let shots = project
        .shots
        .iter()
        .map(|s| ShotDto {
            name: s.name.clone(),
            marks: s.marks,
            layers: s
                .layers
                .iter()
                .map(|l| LayerDto {
                    name: l.name.clone(),
                    start: l.start,
                    instances: l.instances.iter().map(|i| (add_image(&i.image), i.len)).collect(),
                    pre: l.pre,
                    post: l.post,
                    opacity: l.opacity,
                    blend: l.blend,
                    visible: l.visible,
                    locked: l.locked,
                    alpha_lock: l.alpha_lock,
                    light_table: l.light_table,
                    tag: l.tag,
                    clip: l.clip,
                    depth: l.depth,
                    folder: l.folder.then_some(l.open),
                })
                .collect(),
        })
        .collect();

    let mut f = BufWriter::with_capacity(1 << 20, std::fs::File::create(path)?);
    f.write_all(&[0; HEADER as usize])?;
    let mut at = HEADER;
    let mut blobs = Vec::with_capacity(tiles.len());
    for chunk in tiles.chunks(512) {
        let packed: Vec<Vec<u8>> = chunk.par_iter().map(|t| lz4_flex::block::compress(t.px().as_flattened())).collect();
        for p in packed {
            f.write_all(&p)?;
            blobs.push((at, p.len() as u32));
            at += p.len() as u64;
        }
    }
    let manifest = Manifest {
        version: VERSION,
        name: project.name.clone(),
        width: project.width,
        height: project.height,
        fps: project.fps,
        background: project.background,
        shots,
        images,
        blobs,
    };
    let json = serde_json::to_vec(&manifest).map_err(std::io::Error::other)?;
    f.write_all(&json)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(MAGIC)?;
    f.write_all(&at.to_le_bytes())?;
    f.write_all(&(json.len() as u64).to_le_bytes())?;
    f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(())
}

pub fn load(path: &Path) -> Result<Project, FileError> {
    parse(&std::fs::read(path)?)
}

fn parse(data: &[u8]) -> Result<Project, FileError> {
    if data.len() < HEADER as usize || &data[..8] != MAGIC {
        return Err(FileError::NotAProject);
    }
    let int = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    let slice = |at: u64, len: u64| -> Result<&[u8], FileError> {
        let end = at.checked_add(len).filter(|e| *e <= data.len() as u64);
        end.map(|e| &data[at as usize..e as usize]).ok_or_else(|| damaged("it is cut short"))
    };
    let json = slice(int(8), int(16))?;
    #[derive(Deserialize)]
    struct Probe {
        version: u32,
    }
    let probe: Probe = serde_json::from_slice(json).map_err(damaged)?;
    if probe.version > VERSION {
        return Err(FileError::TooNew(probe.version));
    }
    let m: Manifest = serde_json::from_slice(json).map_err(damaged)?;
    if !(1..=Project::MAX_SIZE).contains(&m.width) || !(1..=Project::MAX_SIZE).contains(&m.height) {
        return Err(damaged("bad canvas size"));
    }

    let tiles = m
        .blobs
        .par_iter()
        .map(|(at, len)| {
            let raw = lz4_flex::block::decompress(slice(*at, *len as u64)?, TILE_LEN * 4).map_err(damaged)?;
            if raw.len() != TILE_LEN * 4 {
                return Err(damaged("incomplete tile"));
            }
            let (px, _): (&[Px], _) = raw.as_chunks::<4>();
            Ok(Arc::new(Tile::new(px.to_vec())))
        })
        .collect::<Result<Vec<_>, FileError>>()?;
    let mut images = Vec::with_capacity(m.images.len());
    for list in &m.images {
        let mut img = Image::new();
        for (x, y, blob) in list {
            let t = tiles.get(*blob as usize).ok_or_else(|| damaged("missing tile"))?;
            img.set_tile((*x, *y), Some(t.clone()));
        }
        images.push(Arc::new(img));
    }

    let mut project = Project::new(m.name, m.width, m.height, m.fps);
    project.background = m.background;
    let mut shots = Vec::new();
    for s in m.shots {
        let mut shot = Shot::new(s.name);
        shot.marks = s.marks.filter(|(a, b)| a <= b && *b <= MAX_FRAME);
        let mut layers = Vec::new();
        for l in s.layers {
            let mut instances = Vec::new();
            let mut total = l.start.min(MAX_FRAME) as u64;
            for (img, len) in l.instances {
                let img = images.get(img as usize).ok_or_else(|| damaged("missing drawing"))?;
                total += len as u64;
                if total > 2 * MAX_FRAME as u64 {
                    return Err(damaged("a layer is impossibly long"));
                }
                instances.push(Instance::new(img.clone(), len));
            }
            if instances.is_empty() {
                instances.push(Instance::blank(1));
            }
            layers.push(Arc::new(Layer {
                pre: l.pre,
                post: l.post,
                opacity: if l.opacity.is_finite() { l.opacity.clamp(0.0, 1.0) } else { 1.0 },
                blend: l.blend,
                visible: l.visible,
                locked: l.locked,
                alpha_lock: l.alpha_lock,
                light_table: l.light_table,
                tag: l.tag,
                clip: l.clip,
                depth: l.depth,
                folder: l.folder.is_some(),
                open: l.folder.unwrap_or(true),
                ..Layer::with_instances(l.name, l.start.min(MAX_FRAME), instances)
            }));
        }
        shot.set_layers(layers);
        shots.push(Arc::new(shot));
    }
    if !shots.is_empty() {
        project.shots = shots;
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::IRect;

    fn project() -> Project {
        let mut p = Project::new("Test ✏", 300, 200, 12.0);
        p.background = Some([1, 2, 3]);
        let r = IRect::new(-20, 0, 280, 190);
        let px: Vec<Px> = (0..r.area()).map(|i| [(i * 7 % 200) as u8, 9, 40, 200]).collect();
        let img = Arc::new(Image::from_pixels(r, &px));
        let shot = p.shot_mut(0);
        shot.marks = Some((1, 4));
        let l = shot.layer_mut(0);
        l.instances = vec![Instance::new(img.clone(), 2), Instance::blank(1), Instance::new(img, 3)];
        l.start = 2;
        l.blend = BlendMode::Multiply;
        l.post = Behavior::PingPong;
        l.opacity = 0.5;
        l.tag = 3;
        l.clip = true;
        shot.group(0, "Group");
        shot.layer_mut(1).open = false;
        p.shots.push(Arc::new(Shot::new("Two")));
        p
    }

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("anima-test-{}-{name}.anima", std::process::id()))
    }

    #[test]
    fn round_trip() {
        let (p, path) = (project(), temp("rt"));
        save(&p, &path).unwrap();
        let q = load(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!((q.name.as_str(), q.width, q.height, q.fps, q.background), ("Test ✏", 300, 200, 12.0, p.background));
        assert_eq!((q.shots.len(), q.shots[0].marks, q.shots[1].name.as_str()), (2, Some((1, 4)), "Two"));
        let (a, b) = (&p.shots[0].layers[0], &q.shots[0].layers[0]);
        assert_eq!((b.start, b.blend, b.post, b.opacity, b.tag), (2, a.blend, a.post, 0.5, 3));
        let g = &q.shots[0].layers[1];
        assert_eq!((b.clip, b.depth, b.folder), (true, 1, false));
        assert_eq!((g.folder, g.open, g.depth, g.name.as_str()), (true, false, 0, "Group"));
        let r = IRect::new(-50, -50, 400, 300);
        for (x, y) in a.instances.iter().zip(&b.instances) {
            assert_eq!(x.len, y.len);
            assert!(x.image.read_rect(r) == y.image.read_rect(r));
        }
        assert!(Arc::ptr_eq(&b.instances[0].image, &b.instances[2].image), "sharing survives");
    }

    #[test]
    fn damaged_files_are_rejected_not_crashed_on() {
        let path = temp("bad");
        save(&project(), &path).unwrap();
        let good = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(parse(b"hello"), Err(FileError::NotAProject)));
        for cut in [0, 7, 23, 24, good.len() / 2, good.len() - 1] {
            assert!(parse(&good[..cut]).is_err());
        }
        // Flip bytes all over the file; any outcome but a panic is fine.
        for i in (0..good.len()).step_by((good.len() / 400).max(1)) {
            let mut bad = good.clone();
            bad[i] ^= 0x5A;
            let _ = parse(&bad);
        }
    }
}
