//! Colours, spacing and the vector icon set.

use egui::epaint::{CubicBezierShape, PathStroke};
use egui::{pos2, vec2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2};

pub const CANVAS: Color32 = Color32::from_rgb(38, 39, 42);
pub const PANEL: Color32 = Color32::from_rgb(28, 29, 32);
pub const SUNKEN: Color32 = Color32::from_rgb(20, 21, 23);
pub const RAISED: Color32 = Color32::from_rgb(47, 49, 54);
pub const HOVER: Color32 = Color32::from_rgb(60, 63, 69);
pub const LINE: Color32 = Color32::from_rgb(14, 15, 16);
pub const TEXT: Color32 = Color32::from_rgb(214, 216, 220);
pub const DIM: Color32 = Color32::from_rgb(137, 141, 149);
pub const ACCENT: Color32 = Color32::from_rgb(245, 166, 60);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(98, 73, 39);
pub const DANGER: Color32 = Color32::from_rgb(232, 98, 84);
/// What the film uses of a shot.
pub const USED: Color32 = Color32::from_rgb(120, 170, 255);

/// Layer label colours; index 0 is "none".
pub const TAGS: [Color32; 9] = [
    Color32::from_rgb(92, 104, 122),
    Color32::from_rgb(196, 84, 78),
    Color32::from_rgb(204, 128, 62),
    Color32::from_rgb(186, 164, 62),
    Color32::from_rgb(104, 160, 82),
    Color32::from_rgb(64, 156, 146),
    Color32::from_rgb(76, 128, 200),
    Color32::from_rgb(134, 104, 196),
    Color32::from_rgb(190, 96, 152),
];
pub use anima_core::doc::TAG_NAMES;

/// A font that comes with macOS for the signs on its keys. Those of egui have
/// none of them. In these they are as tall and as bold as the letters.
#[cfg(target_os = "macos")]
fn key_signs(ctx: &egui::Context) {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    let files = ["Keyboard.ttf", "LucidaGrande.ttc"];
    let Some(data) = files.iter().find_map(|f| std::fs::read(format!("/System/Library/Fonts/{f}")).ok()) else {
        return log::warn!("There is no font for the signs on the keys");
    };
    let last = |family| InsertFontFamily { family, priority: FontPriority::Lowest };
    let families = vec![last(egui::FontFamily::Proportional), last(egui::FontFamily::Monospace)];
    ctx.add_font(FontInsert::new("Key signs", egui::FontData::from_owned(data), families));
}

/// Around the pointer: the colour that would be picked, and below it the one
/// from before.
pub fn color_ring(p: &egui::Painter, at: egui::Pos2, new: [u8; 3], old: [f32; 3]) {
    let half = |from: f32| -> Vec<egui::Pos2> {
        let turn = |i: usize| egui::Vec2::angled(from + i as f32 / 40.0 * std::f32::consts::PI);
        (0..=40).map(|i| at + turn(i) * 34.0).collect()
    };
    let old = old.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    p.circle_stroke(at, 34.0, egui::Stroke::new(17.0, Color32::from_gray(128)));
    for (from, c) in [(std::f32::consts::PI, new), (0.0, old)] {
        p.add(egui::Shape::line(half(from), egui::Stroke::new(12.0, Color32::from_rgb(c[0], c[1], c[2]))));
    }
}

/// A point on the canvas that can be moved: seen on anything.
pub fn handle(p: &egui::Painter, at: egui::Pos2) {
    p.circle(at, 5.0, Color32::from_black_alpha(90), egui::Stroke::new(3.0, Color32::from_black_alpha(150)));
    p.circle_stroke(at, 5.0, egui::Stroke::new(1.5, Color32::WHITE));
}

pub fn apply(ctx: &egui::Context) {
    #[cfg(target_os = "macos")]
    key_signs(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.options_mut(|o| {
        o.zoom_with_keyboard = false;
        o.fallback_theme = egui::Theme::Dark;
    });
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(6.0, 5.0);
        s.spacing.button_padding = vec2(8.0, 3.0);
        s.spacing.interact_size = vec2(28.0, 22.0);
        s.spacing.slider_width = 110.0;
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.spacing.menu_width = 260.0;
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.45;
        for (style, size) in [
            (egui::TextStyle::Small, 10.5),
            (egui::TextStyle::Body, 12.5),
            (egui::TextStyle::Button, 12.5),
            (egui::TextStyle::Heading, 16.0),
        ] {
            s.text_styles.insert(style, egui::FontId::proportional(size));
        }
        s.visuals = visuals();
    });
}

fn visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = Color32::from_rgb(34, 35, 39);
    v.window_stroke = Stroke::new(1.0, Color32::from_rgb(58, 60, 66));
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.extreme_bg_color = SUNKEN;
    v.faint_bg_color = Color32::from_rgb(33, 34, 38);
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;
    v.weak_text_color = Some(DIM);
    v.indent_has_left_vline = false;
    let r = CornerRadius::same(4);
    let w = &mut v.widgets;
    for (w, fill, text) in [
        (&mut w.noninteractive, PANEL, TEXT),
        (&mut w.inactive, RAISED, TEXT),
        (&mut w.hovered, HOVER, Color32::WHITE),
        (&mut w.active, Color32::from_rgb(74, 77, 84), Color32::WHITE),
        (&mut w.open, HOVER, Color32::WHITE),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0, text);
        w.corner_radius = r;
        w.expansion = 0.0;
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(48, 50, 55));
    v
}

/// Icons are drawn as strokes on a 24 x 24 grid: `M` move, `L` line, `C`
/// curve, `Z` close, `O` circle (centre, radius), `F` fill the shape after it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Brush,
    Pencil,
    Eraser,
    Smudge,
    Line,
    Shape,
    Fill,
    Gradient,
    Picker,
    Rect,
    Lasso,
    LassoFill,
    Wand,
    Move,
    Pegs,
    Hand,
    Eye,
    EyeOff,
    Lock,
    Unlock,
    Light,
    Play,
    Pause,
    Prev,
    Next,
    First,
    Last,
    Loop,
    Plus,
    Trash,
    Copy,
    Cut,
    Folder,
    FolderOpen,
    Clip,
    Alpha,
    Sound,
    Mute,
    Camera,
    Final,
    Key,
    Nodes,
    Clock,
    Link,
    Arrow,
    After,
    Ripple,
    Roll,
    Stretch,
    Razor,
    Slip,
    Slide,
    Punch,
    Magnifier,
    MarkIn,
    MarkOut,
    Insert,
    Overwrite,
    Magnet,
    Dissolve,
    Marker,
    Text,
    Mic,
    Fit,
    Minus,
    Motion,
    Graph,
    Triangle,
    Push,
    Guide,
    Palette,
    Layers,
    Picture,
    Mixer,
    /// Out of the way, and back again.
    Away,
    Back,
}

impl Icon {
    fn path(self) -> &'static str {
        match self {
            Icon::Brush => "M 20 3 C 16 5 11 10 9.5 13 L 12 15.5 C 15 14 19 8.5 20 3 M 9 14 C 6.5 14 5.5 16 5.5 18 C 5.5 19.5 4.5 20.5 3 20.5 C 7 22 12 20.5 11.5 16.3",
            Icon::Pencil => "M 4 20 L 5.2 15.2 L 16 4.4 L 19.6 8 L 8.8 18.8 Z M 13.6 6.8 L 17.2 10.4 M 5.2 15.2 L 8.8 18.8",
            Icon::Eraser => "M 13 4 L 20 11 L 11 20 L 7.5 20 L 3.5 16 L 3.5 13.5 Z M 8.5 8.5 L 15.5 15.5 M 11 20 L 20 20",
            Icon::Smudge => "M 9.5 15 L 9.5 5 C 9.5 3 12.5 3 12.5 5 L 12.5 10.5 L 17 11.6 C 18.5 12 19 13 18.8 14.4 L 18.2 18 M 9.5 11.5 L 7.4 13 C 6.4 13.8 6.6 15 7.2 16 L 8.5 18 M 3 21 C 6 18.5 8 23 11 21 C 14 19 16 23 21 20.5",
            Icon::Shape => "M 4 4 L 15 4 L 15 11 M 4 4 L 4 15 L 9 15 O 15 15.5 5.5",
            Icon::Pegs => "M 3 19.5 L 21 19.5 M 8 19.5 L 8 16.5 L 5 16.5 L 5 19.5 M 19 19.5 L 19 16.5 L 16 16.5 L 16 19.5 O 12 18 1.4 M 5 13.5 L 8 3.5 L 20 6.5 L 18 13.5",
            Icon::Sound => "F M 3.5 9.5 L 7 9.5 L 12 5 L 12 19 L 7 14.5 L 3.5 14.5 Z M 15 9 C 17 11 17 13 15 15 M 17.5 6.5 C 21 10 21 14 17.5 17.5",
            Icon::Mute => "F M 3.5 9.5 L 7 9.5 L 12 5 L 12 19 L 7 14.5 L 3.5 14.5 Z M 15.5 9.5 L 20.5 14.5 M 20.5 9.5 L 15.5 14.5",
            Icon::Camera => "M 3 8 L 15 8 L 15 18 L 3 18 Z M 15 11.5 L 21 8.5 L 21 17.5 L 15 14.5 M 5.5 5.2 L 8.5 5.2",
            Icon::Final => "M 3 6 L 21 6 L 21 18 L 3 18 Z M 6.5 6 L 6.5 18 M 17.5 6 L 17.5 18 M 3 10 L 6.5 10 M 3 14 L 6.5 14 M 17.5 10 L 21 10 M 17.5 14 L 21 14",
            Icon::Key => "M 12 4.5 L 19.5 12 L 12 19.5 L 4.5 12 Z",
            Icon::Nodes => "M 3 4 L 10 4 L 10 10 L 3 10 Z M 14 14 L 21 14 L 21 20 L 14 20 Z M 10 7 C 16 7 8 17 14 17",
            Icon::Clock => "O 12 12 8.5 M 12 7 L 12 12 L 15.5 14",
            Icon::Link => "M 11 7.5 L 13.6 4.9 C 17.5 1 23 6.5 19.1 10.4 L 16.5 13 M 13 16.5 L 10.4 19.1 C 6.5 23 1 17.5 4.9 13.6 L 7.5 11 M 9 15 L 15 9",
            Icon::Arrow => "F M 6 3 L 6 18.5 L 9.8 15 L 17.5 14.2 Z M 10.5 14.5 L 13.5 21",
            Icon::After => "M 4 6.5 L 16 6.5 M 13 3.5 L 16 6.5 L 13 9.5 M 4 17.5 L 16 17.5 M 13 14.5 L 16 17.5 L 13 20.5 M 20.5 4 L 20.5 20",
            Icon::Ripple => "M 14 4 L 18 4 L 18 20 L 14 20 M 13 12 L 4 12 M 7.5 8.5 L 4 12 L 7.5 15.5",
            Icon::Roll => "M 12 4 L 12 20 M 9 12 L 2.5 12 M 5.5 9 L 2.5 12 L 5.5 15 M 15 12 L 21.5 12 M 18.5 9 L 21.5 12 L 18.5 15",
            Icon::Stretch => "M 3.5 4 L 3.5 20 M 20.5 4 L 20.5 20 M 6 12 L 18 12 M 9 9 L 6 12 L 9 15 M 15 9 L 18 12 L 15 15",
            Icon::Razor => "M 5 13 L 15 3.5 L 20 8.5 L 10 18 Z M 8.5 14.5 L 16.5 7 M 3 21 L 21 21",
            Icon::Slip => "M 8 5 L 5 5 L 5 19 L 8 19 M 16 5 L 19 5 L 19 19 L 16 19 M 8 12 L 16 12 M 10 9.5 L 7.5 12 L 10 14.5 M 14 9.5 L 16.5 12 L 14 14.5",
            Icon::Slide => "M 8.5 6 L 15.5 6 L 15.5 18 L 8.5 18 Z M 5.5 9 L 2.5 12 L 5.5 15 M 18.5 9 L 21.5 12 L 18.5 15",
            Icon::Punch => "M 3 5 L 21 5 L 21 19 L 3 19 Z M 10.5 9.5 L 17.5 9.5 L 17.5 15 L 10.5 15 Z",
            Icon::Magnifier => "O 10.5 10.5 6 M 15 15 L 20.5 20.5",
            Icon::MarkIn => "M 14.5 4 C 10 4 11.5 11 8 12 C 11.5 13 10 20 14.5 20",
            Icon::MarkOut => "M 9.5 4 C 14 4 12.5 11 16 12 C 12.5 13 14 20 9.5 20",
            Icon::Insert => "M 4 15 L 9 15 L 9 20 L 4 20 Z M 15 15 L 20 15 L 20 20 L 15 20 Z M 12 3 L 12 17 M 8.5 13.5 L 12 17 L 15.5 13.5",
            Icon::Overwrite => "M 3.5 15.5 L 20.5 15.5 L 20.5 20.5 L 3.5 20.5 Z M 12 3 L 12 12.5 M 8.5 9 L 12 12.5 L 15.5 9",
            Icon::Magnet => "M 5 4 L 9 4 L 9 12.5 C 9 16.8 15 16.8 15 12.5 L 15 4 L 19 4 L 19 12.5 C 19 22.5 5 22.5 5 12.5 Z M 5 8 L 9 8 M 15 8 L 19 8",
            Icon::Dissolve => "M 3 6 L 21 6 L 21 18 L 3 18 Z M 3 18 L 21 6 M 3 6 L 21 18",
            Icon::Marker => "F M 7 4 L 17 4 L 17 13 L 12 20 L 7 13 Z",
            Icon::Text => "M 5 7.5 L 5 5 L 19 5 L 19 7.5 M 12 5 L 12 19.5 M 9 19.5 L 15 19.5",
            Icon::Mic => "M 9 6 C 9 2.3 15 2.3 15 6 L 15 11.5 C 15 15.2 9 15.2 9 11.5 Z M 5.5 11 C 5.5 19.5 18.5 19.5 18.5 11 M 12 17.5 L 12 21 M 8.5 21 L 15.5 21",
            Icon::Fit => "M 3.5 5 L 3.5 19 M 20.5 5 L 20.5 19 M 7 12 L 17 12 M 9.5 9.5 L 7 12 L 9.5 14.5 M 14.5 9.5 L 17 12 L 14.5 14.5",
            Icon::Minus => "M 5 12 L 19 12",
            Icon::Motion => "M 12.5 3.5 L 20.5 3.5 L 20.5 11.5 L 12.5 11.5 Z M 5.5 14 L 9.5 18 L 5.5 22 L 1.5 18 Z M 5.8 14 C 6 10 8.5 7.5 12.5 7.5",
            Icon::Graph => "M 4.5 18.5 C 13 18.5 11 5.5 19.5 5.5 O 3.5 18.5 1.6 O 20.5 5.5 1.6",
            Icon::Triangle => "O 12 12 9.5 M 12 5.5 L 17.6 15.3 L 6.4 15.3 Z",
            Icon::Push => "M 3 17 C 7 17 7.5 9 12 9 C 16.5 9 17 17 21 17 M 12 21 L 12 14 M 9.3 16.4 L 12 13.6 L 14.7 16.4 M 3 21 L 6 21 M 18 21 L 21 21 M 12 5.5 L 12 3.5",
            Icon::Palette => "M 12 3.5 C 6.5 3.5 3 7.5 3 12 C 3 16.5 7 20.5 11.5 20.5 C 14 20.5 13.6 18.6 13 17.4 C 12.2 15.8 13.2 14.5 15 14.5 L 17.5 14.5 C 20 14.5 21 13 21 11 C 21 6.5 17 3.5 12 3.5 O 7.5 11 1.1 O 11 7.5 1.1 O 15.8 8.6 1.1",
            Icon::Layers => "M 12 4 L 21 9 L 12 14 L 3 9 Z M 4.5 13 L 12 17.2 L 19.5 13 M 4.5 16.6 L 12 20.8 L 19.5 16.6",
            Icon::Picture => "M 3 5 L 21 5 L 21 19 L 3 19 Z M 3 16.5 L 9 10.5 L 14 15.5 L 16.5 13 L 21 17 O 16 9 1.4",
            Icon::Mixer => "M 6 3.5 L 6 13 M 6 17.5 L 6 20.5 M 12 3.5 L 12 5.5 M 12 10 L 12 20.5 M 18 3.5 L 18 11 M 18 15.5 L 18 20.5 F M 3.5 13 L 8.5 13 L 8.5 17 L 3.5 17 Z F M 9.5 5.8 L 14.5 5.8 L 14.5 9.8 L 9.5 9.8 Z F M 15.5 11.3 L 20.5 11.3 L 20.5 15.3 L 15.5 15.3 Z",
            Icon::Away => "M 6 6 L 12 12 L 6 18 M 12.5 6 L 18.5 12 L 12.5 18",
            Icon::Back => "M 18 6 L 12 12 L 18 18 M 11.5 6 L 5.5 12 L 11.5 18",
            Icon::Guide => "M 2.5 7 L 21.5 7 M 12 11 L 12 20.5 M 2.5 7 L 12 11 L 21.5 7 M 2.5 7 L 12 20.5 L 21.5 7",
            Icon::Line => "M 5 19 L 19 5 O 5 19 1.6 O 19 5 1.6",
            Icon::Fill => "M 10 3 L 19 12 L 11 20 C 10.5 20.5 9.5 20.5 9 20 L 3.5 14.5 C 3 14 3 13 3.5 12.5 L 11.5 4.5 M 4 13 L 18 13 M 20.5 15.5 C 22 18 22.2 20.5 20.5 20.5 C 18.8 20.5 19 18 20.5 15.5",
            Icon::Gradient => "M 3 5 L 21 5 L 21 19 L 3 19 Z F M 3 5 L 8 5 L 8 19 L 3 19 Z F M 9.4 5 L 12 5 L 12 19 L 9.4 19 Z F M 14 5 L 15.4 5 L 15.4 19 L 14 19 Z M 18 5 L 18 19",
            Icon::Picker => "M 14 6 L 18 10 M 12 6.5 L 17.5 12 M 15 7 L 17 5 C 18.5 3.5 20.5 5.5 19 7 L 17 9 M 13.5 8 L 5.5 16 L 4.5 19.5 L 8 18.5 L 16 10.5",
            Icon::Rect => "M 4 8 L 4 4 L 8 4 M 11 4 L 13 4 M 16 4 L 20 4 L 20 8 M 20 11 L 20 13 M 20 16 L 20 20 L 16 20 M 13 20 L 11 20 M 8 20 L 4 20 L 4 16 M 4 13 L 4 11",
            Icon::LassoFill => "F M 8 14.5 C 1 12.5 3 4 12 4 C 21 4 23 12.5 15 14.5 Z M 8 14.5 C 1 12.5 3 4 12 4 C 21 4 23 12.5 15 14.5 Z M 8 14.5 C 11 16.5 9 19 5.5 20.5",
            Icon::Lasso => "M 8 16 C 0 13 3 5 12 5 C 21 5 23 13 15 15.5 C 12 16.5 9 16 7.5 15 C 5.5 13.5 9 12 9.5 14.5 C 10 17 8 19 5.5 20.5",
            Icon::Wand => "M 4 20 L 13 11 M 16 3 L 16 6 M 16 11 L 16 14 M 10.5 8.5 L 13.5 8.5 M 18.5 8.5 L 21.5 8.5 M 12 4.5 L 14 6.5 M 20 4.5 L 18 6.5 M 20 12.5 L 18 10.5",
            Icon::Move => "M 12 3 L 12 21 M 3 12 L 21 12 M 9.5 5.5 L 12 3 L 14.5 5.5 M 9.5 18.5 L 12 21 L 14.5 18.5 M 5.5 9.5 L 3 12 L 5.5 14.5 M 18.5 9.5 L 21 12 L 18.5 14.5",
            Icon::Hand => "M 8 12 L 8 5.5 C 8 4 10 4 10 5.5 L 10 11 M 10 5 C 10 3 12 3 12 4.5 L 12 11 M 12 5.5 C 12 4 14 4 14 5.5 L 14 11.5 M 14 7.5 C 14 6 16 6 16 7.5 L 16 15 C 16 19 14 21 11.5 21 C 8.5 21 7.5 19.5 4.5 14.5 C 3.8 13 5.5 12 6.5 13.2 L 8 15",
            Icon::Eye => "M 2.5 12 C 6 5.5 18 5.5 21.5 12 C 18 18.5 6 18.5 2.5 12 O 12 12 3",
            Icon::EyeOff => "M 4 10.5 C 8 15.5 16 15.5 20 10.5 M 7 13.5 L 5.5 16 M 12 14.3 L 12 17 M 17 13.5 L 18.5 16",
            Icon::Lock => "M 6 11 L 18 11 L 18 20 L 6 20 Z M 8.5 11 L 8.5 8 C 8.5 3 15.5 3 15.5 8 L 15.5 11",
            Icon::Unlock => "M 6 11 L 18 11 L 18 20 L 6 20 Z M 8.5 11 L 8.5 7 C 8.5 2.5 14.5 2.5 15.3 6",
            Icon::Light => "M 9 17 C 9 14.5 6 13.5 6 9.5 C 6 1.5 18 1.5 18 9.5 C 18 13.5 15 14.5 15 17 Z M 9.5 20.5 L 14.5 20.5",
            Icon::Play => "F M 7 4.5 L 19.5 12 L 7 19.5 Z",
            Icon::Pause => "F M 6.5 5 L 10 5 L 10 19 L 6.5 19 Z F M 14 5 L 17.5 5 L 17.5 19 L 14 19 Z",
            Icon::Prev => "F M 16 5.5 L 7 12 L 16 18.5 Z",
            Icon::Next => "F M 8 5.5 L 17 12 L 8 18.5 Z",
            Icon::First => "F M 18 5.5 L 9 12 L 18 18.5 Z M 6.5 5.5 L 6.5 18.5",
            Icon::Last => "F M 6 5.5 L 15 12 L 6 18.5 Z M 17.5 5.5 L 17.5 18.5",
            Icon::Loop => "M 6 15 C 3 13 3 7.5 8 7.5 L 18 7.5 M 15.5 4.5 L 18.5 7.5 L 15.5 10.5 M 18 9.5 C 21 11.5 21 17 16 17 L 6 17 M 8.5 14 L 5.5 17 L 8.5 20",
            Icon::Plus => "M 12 5 L 12 19 M 5 12 L 19 12",
            Icon::Trash => "M 4.5 7 L 19.5 7 M 9 7 L 9 4.5 L 15 4.5 L 15 7 M 6.5 7 L 7.5 20 L 16.5 20 L 17.5 7 M 10 10.5 L 10 16.5 M 14 10.5 L 14 16.5",
            Icon::Copy => "M 8 8 L 20 8 L 20 20 L 8 20 Z M 16 8 L 16 4 L 4 4 L 4 16 L 8 16",
            Icon::Cut => "O 6.5 17.5 2.5 O 17.5 17.5 2.5 M 8 15.5 L 17 4 M 16 15.5 L 7 4",
            Icon::Folder => "M 3 18.5 L 3 6 L 9.5 6 L 11.5 8.5 L 21 8.5 L 21 18.5 Z",
            Icon::FolderOpen => "M 3 18.5 L 3 6 L 9.5 6 L 11.5 8.5 L 18.5 8.5 L 18.5 11 M 3 18.5 L 6 11 L 22 11 L 19 18.5 Z",
            Icon::Clip => "M 16 4 L 16 9 C 16 12 14 13 11 13 L 7 13 M 10.5 9 L 6.5 13 L 10.5 17 M 4 20 L 20 20",
            Icon::Alpha => "M 4 4 L 20 4 L 20 20 L 4 20 Z F M 4 4 L 12 4 L 12 12 L 4 12 Z F M 12 12 L 20 12 L 20 20 L 12 20 Z",
        }
    }

    pub fn paint(self, painter: &egui::Painter, rect: Rect, color: Color32) {
        let k = rect.width().min(rect.height()) / 24.0;
        let origin = rect.center() - Vec2::splat(12.0 * k);
        let at = |x: f32, y: f32| origin + vec2(x, y) * k;
        let stroke = Stroke::new((1.7 * k).max(1.1), color);
        let mut words = self.path().split_ascii_whitespace();
        let mut points: Vec<Pos2> = Vec::new();
        let mut fill = false;
        let flush = |points: &mut Vec<Pos2>, closed: bool, fill: bool| {
            let pts = std::mem::take(points);
            if pts.len() < 2 {
                return;
            }
            painter.add(match (fill, closed) {
                (true, _) => Shape::convex_polygon(pts, color, Stroke::NONE),
                (_, true) => Shape::closed_line(pts, PathStroke::from(stroke)),
                _ => Shape::line(pts, PathStroke::from(stroke)),
            });
        };
        while let Some(w) = words.next() {
            let mut n = || words.next().and_then(|w| w.parse::<f32>().ok()).unwrap_or(0.0);
            match w {
                "F" => {
                    flush(&mut points, false, false);
                    fill = true;
                }
                "M" => {
                    flush(&mut points, false, false);
                    points.push(at(n(), n()));
                }
                "L" => points.push(at(n(), n())),
                "C" => {
                    let from = points.last().copied().unwrap_or(origin);
                    let p = [from, at(n(), n()), at(n(), n()), at(n(), n())];
                    let c = CubicBezierShape::from_points_stroke(p, false, Color32::TRANSPARENT, stroke);
                    points.extend((1..=10).map(|i| c.sample(i as f32 / 10.0)));
                }
                "O" => {
                    flush(&mut points, false, false);
                    painter.circle_stroke(at(n(), n()), n() * k, stroke);
                }
                _ => {
                    flush(&mut points, true, fill);
                    fill = false;
                }
            }
        }
        flush(&mut points, false, false);
    }
}

/// Selects the text of a field that was just opened, so that typing replaces
/// it.
pub fn select_all(ctx: &egui::Context, field: egui::Id, len: usize) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::TextEdit::load_state(ctx, field).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(len))));
    state.store(ctx, field);
}

/// Flat square icon button. `on` marks an active toggle or tool.
pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, on: bool, tip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    paint_icon_button(ui, icon, rect, &response, on);
    if tip.is_empty() {
        response
    } else {
        response.on_hover_text(tip)
    }
}

pub fn paint_icon_button(ui: &Ui, icon: Icon, rect: Rect, response: &Response, on: bool) {
    let p = ui.painter();
    if on {
        p.rect_filled(rect, 4.0, ACCENT_DIM);
    } else if response.is_pointer_button_down_on() {
        p.rect_filled(rect, 4.0, RAISED);
    } else if response.hovered() && ui.is_enabled() {
        p.rect_filled(rect, 4.0, HOVER);
    }
    let color = match (ui.is_enabled(), on) {
        (false, _) => DIM.gamma_multiply(0.45),
        (_, true) => ACCENT,
        _ if response.hovered() => Color32::WHITE,
        _ => TEXT.gamma_multiply(0.85),
    };
    icon.paint(p, rect.shrink(rect.width() * 0.16), color);
}

/// Small caps-like panel title.
pub fn title(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(11.0).color(DIM).strong());
}

pub fn uv() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}
