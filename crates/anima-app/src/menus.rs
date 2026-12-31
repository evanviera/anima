//! What is in which menu. The commands themselves are in `commands::TABLE`.
//! Its sections have the same names while animating and painting, so that a
//! command is under the same heading in the menus and in the list of keys.

use crate::adjust::Effect;
use crate::app::{App, Mode, Tool};
use crate::around::Surround;
use crate::commands::Cmd::*;
use crate::commands::{self, Cmd};
use crate::dock::Panel as P;
use crate::film::{self, Do};
use crate::select::Edge;
use crate::{picker, presets};
use anima_core::Mark;
use egui::Ui;

pub enum Item {
    Do(Cmd),
    /// A line between groups.
    Line,
    Sub(&'static str, &'static [Item]),
    /// Projects that were open lately.
    Recent,
    /// New layers from presets, and the presets themselves.
    Presets,
    /// How colours are picked.
    Picker,
    PenPressure,
}
use Item::*;

pub type Menu = (&'static str, &'static [Item]);

const WINDOW: Menu = (
    "Window",
    &[
        Do(Go(Mode::Animate)),
        Do(Go(Mode::Paint)),
        Do(Go(Mode::Edit)),
        Do(EditMode),
        Line,
        Do(NodeEditor),
        Do(MotionGraph),
        Line,
        Do(HidePanels),
        Do(FullScreen),
    ],
);
const PAINT_WINDOW: Menu = (
    "Window",
    &[
        Do(Go(Mode::Animate)),
        Do(Go(Mode::Paint)),
        Do(Go(Mode::Edit)),
        Do(EditMode),
        Line,
        Do(Panel(P::Colour)),
        Do(Panel(P::Reference)),
        Do(Panel(P::Brushes)),
        Do(Panel(P::Layers)),
        Do(Dock),
        Line,
        Do(HidePanels),
        Do(FullScreen),
    ],
);
const EDIT_WINDOW: Menu = (
    "Window",
    &[
        Do(Go(Mode::Animate)),
        Do(Go(Mode::Paint)),
        Do(Go(Mode::Edit)),
        Do(EditMode),
        Line,
        Do(HidePanels),
        Do(FullScreen),
    ],
);
const HELP: Menu = ("Help", &[Do(Shortcuts), Line, Do(ConnectAi), Line, Do(Update)]);

/// While animating.
pub const ANIMATE: &[Menu] = &[
    (
        "File",
        &[
            Do(New),
            Do(Open),
            Recent,
            Line,
            Do(Save),
            Do(SaveAs),
            Line,
            Sub(
                "Import",
                &[
                    Do(ImportPictures),
                    Do(ImportPhotoshop),
                    Do(ImportSound),
                    Line,
                    Do(ImportTvpaint),
                    Do(ImportStoryboard),
                    Line,
                    Do(ImportBrushes),
                ],
            ),
            Do(Export),
            Do(Letters),
            Line,
            Do(ProjectSettings),
            Do(ResizeProject),
            Line,
            Do(Quit),
        ],
    ),
    (
        "Edit",
        &[
            Do(Undo),
            Do(Redo),
            Do(Repeat),
            Line,
            Do(Cut),
            Do(Copy),
            Do(Paste),
            Do(PasteOver),
            Do(CutToLayer),
            Do(CopyToLayer),
            Line,
            Do(Clear),
            Do(ClearRough),
            Do(ReplaceColors),
            Line,
            Do(CopyToSpare),
            Do(SwapSpare),
            Line,
            Do(Distort),
            Do(Warp),
            Do(Confirm),
            Do(Cancel),
        ],
    ),
    (
        "Select",
        &[
            Do(SelectAll),
            Do(Deselect),
            Do(InvertSelection),
            Line,
            Do(SelectDrawings),
            Do(SelectBack),
            Do(SelectForward),
            Line,
            Do(SelectLayers),
            Do(AddLayerUp),
            Do(AddLayerDown),
        ],
    ),
    (
        "Tools",
        &[
            Do(Use(Tool::Brush)),
            Do(Use(Tool::Pencil)),
            Do(Use(Tool::Eraser)),
            Do(Use(Tool::Smudge)),
            Line,
            Do(Use(Tool::Line)),
            Do(Use(Tool::Shape)),
            Do(Use(Tool::Fill)),
            Do(Use(Tool::LassoFill)),
            Do(Use(Tool::Gradient)),
            Do(Use(Tool::Picker)),
            Line,
            Do(Use(Tool::Rect)),
            Do(Use(Tool::Lasso)),
            Do(Use(Tool::Transform)),
            Do(Use(Tool::Push)),
            Line,
            Do(Use(Tool::Motion)),
            Do(Use(Tool::Pegs)),
            Do(Use(Tool::Camera)),
            Do(Use(Tool::Guide)),
            Line,
            Do(Use(Tool::Hand)),
        ],
    ),
    (
        "Brush",
        &[
            Do(Bigger),
            Do(Smaller),
            PenPressure,
            Line,
            Do(SwapColors),
            Picker,
            Line,
            Do(RoughEraser),
            Do(BrushFromDrawing),
        ],
    ),
    (
        "Animation",
        &[
            Do(NewDrawing),
            Do(InsertDrawing),
            Do(DuplicateDrawing),
            Do(SplitDrawing),
            Line,
            Do(DeleteDrawing),
            Do(RemoveDrawing),
            Line,
            Do(Longer),
            Do(Shorter),
            Do(SetExposure),
            Line,
            Do(RepeatDrawings),
            Do(Stretch),
            Do(JoinSame),
            Do(ReverseDrawings),
            Line,
            Sub(
                "Mark drawing",
                &[
                    Do(MarkAs(Mark::Key)),
                    Do(MarkAs(Mark::Breakdown)),
                    Do(MarkAs(Mark::Inbetween)),
                    Do(MarkAs(Mark::Fix)),
                ],
            ),
            Line,
            Do(OnionSkin),
            Do(MovePegs),
        ],
    ),
    (
        "Playback",
        &[
            Do(Play),
            Do(PreviewAround),
            Line,
            Do(PrevDrawing),
            Do(NextDrawing),
            Do(PrevKey),
            Do(NextKey),
            Line,
            Do(PrevFrame),
            Do(NextFrame),
            Do(FirstFrame),
            Do(LastFrame),
            Line,
            Do(MarkIn),
            Do(MarkOut),
            Do(ClearMarks),
        ],
    ),
    (
        "Layer",
        &[
            Do(NewLayer),
            Presets,
            Do(NewColorLayer),
            Do(NewFolder),
            Line,
            Do(DuplicateLayer),
            Do(DuplicateStructure),
            Do(DuplicateStructureBelow),
            Line,
            Do(RenameLayer),
            Do(GroupLayer),
            Do(DeleteLayer),
            Line,
            Do(SplitLayer),
            Do(MergeDown),
            Do(ClipLayer),
            Line,
            Sub("Timing", &[Do(MatchBelow), Do(LockTiming), Do(CarryColors)]),
            Sub("Show and hide", &[Do(ToggleLayer), Do(SoloLayer), Do(ShowAllLayers), Line, Do(LayerLight)]),
            Sub("Order", &[Do(MoveLayerUp), Do(MoveLayerDown)]),
            Sub("Go to", &[Do(LayerUp), Do(LayerDown), Do(PickLayer)]),
            Line,
            Do(Groups),
        ],
    ),
    (
        "Motion",
        &[
            Do(Record),
            Line,
            Do(MotionKey),
            Do(PrevMotionKey),
            Do(NextMotionKey),
            Do(ClearMotionKeys),
            Line,
            Do(CopyMotion),
            Do(PasteMotion),
            Line,
            Do(ResetMotion),
            Do(ClearMotion),
            Do(BakeMotion),
            Line,
            Do(StillLayers),
        ],
    ),
    (
        "Shot",
        &[
            Do(NewShot),
            Do(DuplicateShot),
            Do(SplitShot),
            Do(DeleteShot),
            Line,
            Do(PrevShot),
            Do(NextShot),
            Line,
            Do(CameraKey),
            Do(PrevCameraKey),
            Do(NextCameraKey),
            Do(ResetCamera),
        ],
    ),
    (
        "View",
        &[
            Do(ZoomIn),
            Do(ZoomOut),
            Do(FitView),
            Do(ActualSize),
            Line,
            Do(FrameAll),
            Do(FrameSelected),
            Line,
            Do(FlipView),
            Do(RotateLeft),
            Do(RotateRight),
            Do(ResetRotation),
            Line,
            Do(LookThrough),
            Sub(
                "Colour around the canvas",
                &[
                    Do(NextAround),
                    Do(PrevAround),
                    Line,
                    Do(Around(Surround::Black)),
                    Do(Around(Surround::Dark)),
                    Do(Around(Surround::Grey)),
                    Do(Around(Surround::Middle)),
                    Do(Around(Surround::Light)),
                    Do(Around(Surround::White)),
                    Do(Around(Surround::Blue)),
                ],
            ),
            Sub("Perspective guide", &[Do(ShowGuide), Do(SnapGuide), Line, Do(MatchGuide), Do(RemoveGuide)]),
            Do(Notes),
        ],
    ),
    WINDOW,
    HELP,
];

/// While painting: nothing about time.
pub const PAINTING: &[Menu] = &[
    (
        "File",
        &[
            Do(New),
            Do(Open),
            Recent,
            Line,
            Do(Save),
            Do(SaveAs),
            Line,
            Sub(
                "Import",
                &[
                    Do(ImportPictures),
                    Do(ImportPhotoshop),
                    Line,
                    Do(ImportTvpaint),
                    Do(ImportStoryboard),
                    Line,
                    Do(ImportBrushes),
                ],
            ),
            Do(Export),
            Do(Letters),
            Line,
            Do(ProjectSettings),
            Do(ResizeProject),
            Line,
            Do(Quit),
        ],
    ),
    (
        "Edit",
        &[
            Do(Undo),
            Do(Redo),
            Do(Repeat),
            Line,
            Do(Cut),
            Do(Copy),
            Do(Paste),
            Do(CutToLayer),
            Do(CopyToLayer),
            Line,
            Do(Clear),
            Do(ClearRough),
            Do(FillFront),
            Do(FillBack),
            Line,
            Do(CopyToSpare),
            Do(SwapSpare),
            Line,
            Do(Distort),
            Do(Warp),
            Do(Confirm),
            Do(Cancel),
        ],
    ),
    (
        "Image",
        &[
            Do(Retouch(Effect::Hue)),
            Do(Retouch(Effect::Brightness)),
            Do(Retouch(Effect::Levels)),
            Do(Retouch(Effect::Curves)),
            Do(Retouch(Effect::Balance)),
            Line,
            Do(Retouch(Effect::GradientMap)),
            Do(ReplaceColors),
            Line,
            Do(Retouch(Effect::Invert)),
            Do(Retouch(Effect::Desaturate)),
        ],
    ),
    (
        "Select",
        &[
            Do(SelectAll),
            Do(Deselect),
            Do(Reselect),
            Do(InvertSelection),
            Do(SelectPaint),
            Line,
            Do(Selected(Edge::Feather)),
            Do(Selected(Edge::Grow)),
            Do(Selected(Edge::Shrink)),
            Line,
            Do(SelectLayers),
            Do(AddLayerUp),
            Do(AddLayerDown),
        ],
    ),
    (
        "Tools",
        &[
            Do(Use(Tool::Brush)),
            Do(Use(Tool::Pencil)),
            Do(Use(Tool::Eraser)),
            Do(Use(Tool::Smudge)),
            Line,
            Do(Use(Tool::Line)),
            Do(Use(Tool::Shape)),
            Do(Use(Tool::Fill)),
            Do(Use(Tool::LassoFill)),
            Do(Use(Tool::Gradient)),
            Do(Use(Tool::Picker)),
            Line,
            Do(Use(Tool::Rect)),
            Do(Use(Tool::Lasso)),
            Do(Use(Tool::Wand)),
            Do(Use(Tool::Transform)),
            Do(Use(Tool::Push)),
            Line,
            Do(Use(Tool::Guide)),
            Do(Use(Tool::Hand)),
        ],
    ),
    (
        "Brush",
        &[
            Do(Bigger),
            Do(Smaller),
            PenPressure,
            Line,
            Do(SwapColors),
            Do(DefaultColors),
            Picker,
            Line,
            Do(RoughEraser),
            Do(BrushFromDrawing),
        ],
    ),
    (
        "Layer",
        &[
            Do(NewLayer),
            Do(NewFolder),
            Line,
            Do(DuplicateLayer),
            Do(RenameLayer),
            Do(GroupLayer),
            Do(DeleteLayer),
            Line,
            Do(MergeDown),
            Do(ClipLayer),
            Line,
            Sub("Show and hide", &[Do(ToggleLayer), Do(SoloLayer), Do(ShowAllLayers)]),
            Sub("Order", &[Do(MoveLayerUp), Do(MoveLayerDown)]),
            Sub("Go to", &[Do(LayerUp), Do(LayerDown), Do(PickLayer)]),
        ],
    ),
    (
        "Filter",
        &[
            Do(LastFilter),
            Line,
            Do(Retouch(Effect::SoftBlur)),
            Do(Retouch(Effect::DirectionalBlur)),
            Do(Retouch(Effect::ZoomBlur)),
            Do(Retouch(Effect::LensBlur)),
            Line,
            Do(Retouch(Effect::Sharpen)),
            Do(Retouch(Effect::Noise)),
        ],
    ),
    ("Shot", &[Do(PrevShot), Do(NextShot)]),
    (
        "View",
        &[
            Do(ZoomIn),
            Do(ZoomOut),
            Do(FitView),
            Do(ActualSize),
            Line,
            Do(FrameAll),
            Do(FrameSelected),
            Line,
            Do(FlipView),
            Do(RotateLeft),
            Do(RotateRight),
            Do(ResetRotation),
            Line,
            Sub(
                "Colour around the canvas",
                &[
                    Do(NextAround),
                    Do(PrevAround),
                    Line,
                    Do(Around(Surround::Black)),
                    Do(Around(Surround::Dark)),
                    Do(Around(Surround::Grey)),
                    Do(Around(Surround::Middle)),
                    Do(Around(Surround::Light)),
                    Do(Around(Surround::White)),
                    Do(Around(Surround::Blue)),
                ],
            ),
            Sub("Perspective guide", &[Do(ShowGuide), Do(SnapGuide), Line, Do(MatchGuide), Do(RemoveGuide)]),
            Do(Notes),
        ],
    ),
    PAINT_WINDOW,
    HELP,
];

/// While editing the film.
pub const EDIT: &[Menu] = &[
    (
        "File",
        &[
            Do(New),
            Do(Open),
            Recent,
            Line,
            Do(Save),
            Do(SaveAs),
            Line,
            Sub("Import", &[Do(Film(Do::Import)), Line, Do(ImportTvpaint), Do(ImportStoryboard)]),
            Do(Export),
            Do(Film(Do::Send)),
            Line,
            Do(Film(Do::Tell)),
            Do(Letters),
            Line,
            Do(ProjectSettings),
            Do(ResizeProject),
            Line,
            Do(Quit),
        ],
    ),
    (
        "Edit",
        &[
            Do(Undo),
            Do(Redo),
            Line,
            Do(Cut),
            Do(Copy),
            Do(Paste),
            Do(Film(Do::PasteInsert)),
            Line,
            Do(Film(Do::Delete)),
            Do(Film(Do::RippleDelete)),
            Line,
            Do(Film(Do::Version)),
            Line,
            Do(Cancel),
        ],
    ),
    ("Select", &[Do(SelectAll), Do(Deselect), Line, Do(Film(Do::Here)), Line, Do(Film(Do::Linked))]),
    (
        "Tools",
        &[
            Do(Film(Do::Use(film::Tool::Select))),
            Do(Film(Do::Use(film::Tool::After))),
            Line,
            Do(Film(Do::Use(film::Tool::Ripple))),
            Do(Film(Do::Use(film::Tool::Roll))),
            Do(Film(Do::Use(film::Tool::Stretch))),
            Do(Film(Do::Use(film::Tool::Razor))),
            Do(Film(Do::Use(film::Tool::Slip))),
            Do(Film(Do::Use(film::Tool::Slide))),
            Line,
            Do(Film(Do::Use(film::Tool::Punch))),
            Line,
            Do(Film(Do::Use(film::Tool::Hand))),
            Do(Film(Do::Use(film::Tool::Zoom))),
        ],
    ),
    (
        "Clip",
        &[
            Do(Film(Do::Draw)),
            Do(Film(Do::Match)),
            Do(Film(Do::Note)),
            Line,
            Do(Film(Do::Split)),
            Do(Film(Do::SplitAll)),
            Line,
            Sub(
                "Trim",
                &[
                    Do(Film(Do::TrimStart)),
                    Do(Film(Do::TrimEnd)),
                    Do(Film(Do::Extend)),
                    Line,
                    Do(Film(Do::EdgeBack)),
                    Do(Film(Do::EdgeForward)),
                ],
            ),
            Sub(
                "Move",
                &[
                    Do(Film(Do::Left)),
                    Do(Film(Do::Right)),
                    Do(Film(Do::FarLeft)),
                    Do(Film(Do::FarRight)),
                    Line,
                    Do(Film(Do::Up)),
                    Do(Film(Do::Down)),
                ],
            ),
            Line,
            Do(Film(Do::Speed)),
            Do(Film(Do::Reverse)),
            Do(Film(Do::Freeze)),
            Do(Film(Do::Whole)),
            Line,
            Do(Film(Do::BreakUp)),
            Do(Film(Do::Together)),
            Line,
            Do(Film(Do::Dissolve)),
            Do(Film(Do::ResetZoom)),
            Line,
            Sub("Sound", &[Do(Film(Do::Louder)), Do(Film(Do::Quieter)), Line, Do(Film(Do::Detach))]),
            Do(Film(Do::Link)),
            Do(Film(Do::Enable)),
        ],
    ),
    (
        "Film",
        &[
            Do(Film(Do::Insert)),
            Do(Film(Do::Overwrite)),
            Do(Film(Do::Append)),
            Line,
            Do(Film(Do::Lift)),
            Do(Film(Do::Extract)),
            Line,
            Do(Film(Do::NewShot)),
            Do(Film(Do::AddMissing)),
            Do(Film(Do::AddNew)),
            Do(Film(Do::Title)),
            Do(Film(Do::Record)),
            Line,
            Do(Film(Do::AddVideo)),
            Do(Film(Do::AddAudio)),
            Line,
            Do(Film(Do::Marker)),
            Do(Film(Do::PrevMarker)),
            Do(Film(Do::NextMarker)),
        ],
    ),
    (
        "Playback",
        &[
            Do(Film(Do::Play)),
            Do(Film(Do::Back)),
            Do(Film(Do::Halt)),
            Do(Film(Do::Forward)),
            Do(Film(Do::Loop)),
            Line,
            Sub(
                "Go to",
                &[
                    Do(Film(Do::PrevFrame)),
                    Do(Film(Do::NextFrame)),
                    Do(Film(Do::Back5)),
                    Do(Film(Do::Forward5)),
                    Line,
                    Do(Film(Do::PrevCut)),
                    Do(Film(Do::NextCut)),
                    Line,
                    Do(Film(Do::Start)),
                    Do(Film(Do::End)),
                ],
            ),
            Line,
            Do(Film(Do::MarkIn)),
            Do(Film(Do::MarkOut)),
            Do(Film(Do::MarkClip)),
            Do(Film(Do::ClearMarks)),
            Do(Film(Do::GoToIn)),
            Do(Film(Do::GoToOut)),
        ],
    ),
    (
        "View",
        &[
            Do(Film(Do::ZoomIn)),
            Do(Film(Do::ZoomOut)),
            Do(Film(Do::ZoomFit)),
            Line,
            Do(FrameAll),
            Do(FrameSelected),
            Line,
            Do(Film(Do::Mixer)),
            Do(Film(Do::Looks)),
            Do(Film(Do::Snap)),
        ],
    ),
    EDIT_WINDOW,
    HELP,
];

/// What is in the menu that macOS has at the top of the screen, below “About
/// Anima”. It is also under Help, for the other systems and for full screen.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const SYSTEM: [Cmd; 3] = [Update, Shortcuts, ConnectAi];

pub fn bar(app: &mut App, ui: &mut Ui) {
    let menus = match app.now() {
        Mode::Animate => ANIMATE,
        Mode::Paint => PAINTING,
        Mode::Edit => EDIT,
    };
    for (name, items) in menus {
        ui.menu_button(*name, |ui| show(app, ui, items));
    }
}

fn show(app: &mut App, ui: &mut Ui, items: &[Item]) {
    for item in items {
        match item {
            Do(cmd) => commands::item(app, ui, *cmd),
            Line => _ = ui.separator(),
            Sub(name, items) => _ = ui.menu_button(*name, |ui| show(app, ui, items)),
            Recent => crate::panels::recent_menu(app, ui),
            Presets => _ = ui.menu_button("New layer from a preset", |ui| presets::menu(app, ui)),
            Picker => _ = ui.menu_button("Colour picker", |ui| picker::menu(&mut app.prefs.picker, ui)),
            PenPressure => {
                if ui.checkbox(&mut app.prefs.pen_pressure, "Use pen pressure").changed() {
                    ui.close();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{Place, GRAPH, HELD, NODES, PAINT, TABLE};

    fn all(items: &[Item]) -> Vec<Cmd> {
        let of = |i: &Item| match i {
            Do(c) => vec![*c],
            Sub(_, items) => all(items),
            Presets => vec![SavePreset, LayerPresets],
            _ => vec![],
        };
        items.iter().flat_map(of).collect()
    }

    /// Nothing gets lost when a command is added, and it is where the list of
    /// keys says it is.
    #[test]
    fn every_command_is_in_one_menu() {
        let (animate, paint) = ([Place::Draw, Place::Animate, Place::Both], [Place::Draw, Place::Paint, Place::Both]);
        for (menus, now) in [(ANIMATE, &animate[..]), (PAINTING, &paint), (EDIT, &[Place::Edit, Place::Both])] {
            let places: Vec<(Cmd, &str)> = menus.iter().flat_map(|m| all(m.1).into_iter().map(|c| (c, m.0))).collect();
            for (section, list) in TABLE.iter().filter(|s| ![GRAPH, NODES, HELD, PAINT].contains(&s.0)) {
                for (cmd, ..) in list.iter().filter(|c| now.contains(&c.0.place())) {
                    let found: Vec<_> = places.iter().filter(|p| p.0 == *cmd).map(|p| p.1).collect();
                    assert_eq!(found.len(), 1, "{cmd:?} is in {found:?}");
                    // What only the film has is together in the list of keys.
                    // While painting there is a menu for changing colours.
                    let there = matches!(cmd, Film(_)) || *cmd == ReplaceColors && found == ["Image"];
                    assert!(there || found == [*section], "{cmd:?} is in {found:?}");
                }
            }
            // And nothing that does not work here.
            for (cmd, menu) in places {
                assert!(now.contains(&cmd.place()), "{cmd:?} in {menu}");
            }
        }
    }

    #[test]
    fn menus_are_short_and_tidy() {
        fn tidy(name: &str, items: &[Item]) {
            assert!(items.iter().filter(|i| !matches!(i, Line)).count() <= 19, "{name} is too long");
            let line = |i: Option<&Item>| i.is_none_or(|i| matches!(i, Line));
            assert!(!line(items.first()) && !line(items.last()), "{name}");
            assert!(!items.windows(2).any(|w| line(Some(&w[0])) && line(Some(&w[1]))), "{name}");
            for i in items {
                if let Sub(name, items) = i {
                    tidy(name, items);
                }
            }
        }
        ANIMATE.iter().chain(PAINTING).chain(EDIT).for_each(|m| tidy(m.0, m.1));
        assert!(SYSTEM.iter().all(|c| all(HELP.1).contains(c)));
    }
}
