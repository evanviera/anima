//! Anima core: everything that is not a window.
//!
//! * [`image`]   sparse copy-on-write tiled bitmaps
//! * [`doc`]     project / shot / layer / instance model and timeline edits
//! * [`preset`]  set-ups for new layers
//! * [`next_shot`] new shots that go on from another one
//! * [`timing`]  repeating, stretching and following the timing of others
//! * [`brush`]   brush presets and the stroke engine
//! * [`abr`]     Photoshop brushes (`.abr`)
//! * [`psd`]     Photoshop documents (`.psd`, `.psb`)
//! * [`varied`]  areas whose colour is not quite the same everywhere
//! * [`tvpaint`] TVPaint projects (`.tvpp`)
//! * [`storyboard`] Storyboard Pro projects (`.sbpz`, `.sboard`)
//! * [`render`]  CPU compositor used for export, fills and thumbnails
//! * [`camera`]  the 2D camera of a shot, and [`keyed`] values in general
//! * [`clean`]   clean shapes from rough strokes
//! * [`guide`]   perspective and other grids to draw along
//! * [`motion`]  layers that move: curves with keys, and making drawings of it
//! * [`sketch`]  moves acted out by hand, as curves with few keys
//! * [`push`]    pushing paint into place
//! * [`palette`] colours that belong together, and files with them
//! * [`pic`]     floating point pictures: resampling and blurs
//! * [`comp`]    the node compositor
//! * [`regions`] colouring in between lines from rough strokes
//! * [`sound`]   sound files and mixing
//! * [`film`]    the edit: shots, sounds and more cut together on tracks
//! * [`file`]    the `.anima` project format
//!
//! The whole document is structurally shared through `Arc`s, so cloning a
//! project is effectively free. Undo, autosave and background export all rely
//! on that: they simply hold on to a clone.

pub mod abr;
mod adobe;
pub mod api;
mod bake;
pub mod between;
mod big;
mod bits;
pub mod blend;
pub mod brush;
pub mod camera;
pub mod clean;
pub mod color;
pub mod comp;
pub mod doc;
pub mod export;
pub mod file;
pub mod fill;
pub mod film;
pub mod geom;
pub mod gradient;
pub mod guide;
pub mod history;
pub mod image;
pub mod keyed;
pub mod mask;
pub mod motion;
mod mp4;
pub mod next_shot;
pub mod paint;
pub mod palette;
pub mod pic;
pub mod preset;
pub mod psd;
pub mod push;
pub mod recolor;
pub mod regions;
pub mod render;
pub mod resize;
pub mod sketch;
pub mod sound;
pub mod stack;
pub mod storyboard;
pub mod timing;
pub mod transform;
pub mod tvpaint;
pub mod varied;

pub use bake::Baking;
pub use blend::BlendMode;
pub use brush::{Brush, InputSample, Stroke, StrokeMode, StrokeParams};
pub use doc::{Behavior, Coloring, Group, Instance, Layer, Mark, Project, Shot};
pub use geom::IRect;
pub use history::History;
pub use image::{Image, Px, Tile, TILE};
pub use mask::Mask;
pub use timing::Timing;
