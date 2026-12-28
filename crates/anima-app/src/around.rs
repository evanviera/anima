//! The colour around the canvas. One hand is enough to change it, as in
//! Photoshop: hold Space and tap F until it is right. Colours look different on
//! white than they do on black, and so do drawings.

use crate::app::App;
use crate::commands::Cmd;
use crate::keys::{self, Keymap};
use crate::theme;
use egui::{Color32, Event, InputState, Key, KeyboardShortcut, Modifiers};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub enum Surround {
    Black,
    /// As dark as the rest of the window.
    #[default]
    Dark,
    Grey,
    Middle,
    Light,
    White,
    Blue,
}

impl Surround {
    pub const ALL: [Surround; 7] = [
        Surround::Black,
        Surround::Dark,
        Surround::Grey,
        Surround::Middle,
        Surround::Light,
        Surround::White,
        Surround::Blue,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Surround::Black => "black",
            Surround::Dark => "dark grey",
            Surround::Grey => "grey",
            Surround::Middle => "medium grey",
            Surround::Light => "light grey",
            Surround::White => "white",
            Surround::Blue => "blue",
        }
    }

    pub fn color(self) -> Color32 {
        match self {
            Surround::Black => Color32::BLACK,
            Surround::Dark => theme::CANVAS,
            Surround::Grey => Color32::from_gray(83),
            Surround::Middle => Color32::from_gray(128),
            Surround::Light => Color32::from_gray(190),
            Surround::White => Color32::WHITE,
            Surround::Blue => Color32::from_rgb(62, 98, 156),
        }
    }

    /// So many further, and from the last on to the first.
    pub fn step(self, by: isize) -> Surround {
        let n = Surround::ALL.len() as isize;
        Surround::ALL[(self as isize + by).rem_euclid(n) as usize]
    }
}

impl App {
    /// What lies over the paper outside of the frame of the camera. As long as
    /// nobody chose a colour it is black.
    pub fn outside(&self) -> Color32 {
        match self.prefs.around {
            Surround::Dark => Color32::BLACK,
            a => a.color(),
        }
    }

    pub fn set_around(&mut self, to: Surround) {
        self.prefs.around = to;
        self.toast(format!("Around the canvas: {}", to.label()));
    }
}

/// Whether Space is free for this. In some layouts it plays the film.
fn is_free(map: &Keymap) -> bool {
    map.find(Key::Space, Modifiers::NONE).is_none_or(Cmd::is_held)
}

/// The keys of a command that needs Space held down, as text.
pub fn shown(cmd: Cmd, map: &Keymap, ctx: &egui::Context) -> Option<String> {
    let modifiers = match cmd {
        Cmd::NextAround => Modifiers::NONE,
        Cmd::PrevAround => Modifiers::SHIFT,
        _ => return None,
    };
    is_free(map).then(|| format!("Space+{}", keys::shown(&KeyboardShortcut::new(modifiers, Key::F), ctx)))
}

/// What it means that a key is pressed, if Space was down at that moment. `n`
/// is its place among the events of the frame.
pub fn pressed(i: &InputState, map: &Keymap, n: usize) -> Option<Cmd> {
    let Event::Key { key: Key::F, pressed: true, repeat: false, modifiers, .. } = &i.events[n] else { return None };
    let cmd = match (modifiers.shift, modifiers.any()) {
        (true, _) if *modifiers == Modifiers::SHIFT => Cmd::PrevAround,
        (false, false) => Cmd::NextAround,
        _ => return None,
    };
    let space = |e: &Event| match e {
        Event::Key { key: Key::Space, pressed, .. } => Some(*pressed),
        _ => None,
    };
    // In a slow frame it can have been let go again since.
    let (before, after) = i.events.split_at(n);
    let down = before.iter().rev().find_map(space).or_else(|| after.iter().find_map(space).map(|p| !p));
    (down.unwrap_or_else(|| i.key_down(Key::Space)) && is_free(map)).then_some(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Mode;
    use crate::commands;
    use crate::keys::KeyPrefs;

    #[test]
    fn it_goes_around() {
        let mut seen = vec![Surround::default()];
        for _ in 1..Surround::ALL.len() {
            seen.push(seen.last().unwrap().step(1));
        }
        assert!(Surround::ALL.iter().all(|a| seen.contains(a)), "{seen:?}");
        assert_eq!(seen.last().unwrap().step(1), Surround::default());
        assert!(Surround::ALL.iter().all(|a| a.step(1).step(-1) == *a));
    }

    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
    }

    /// What the commands of each frame are.
    fn run(mode: Mode, frames: &[&[Event]]) -> Vec<Vec<Cmd>> {
        let ctx = egui::Context::default();
        Keymap::new(&KeyPrefs::default()).install(&ctx);
        Keymap::get(&ctx).set_mode(mode);
        let one = |events: &&[Event]| {
            let mut out = Vec::new();
            let input = egui::RawInput { events: events.to_vec(), ..Default::default() };
            let mut full = ctx.run_ui(input, |ui| out = commands::pressed(ui.ctx()));
            full.textures_delta.clear();
            out
        };
        frames.iter().map(one).collect()
    }

    #[test]
    fn space_and_f_change_the_colour_and_f_alone_flips() {
        const N: Modifiers = Modifiers::NONE;
        const S: Modifiers = Modifiers::SHIFT;
        let (space, up) = (key(Key::Space, true, N), key(Key::Space, false, N));
        let f = |m| key(Key::F, true, m);
        let let_go = key(Key::F, false, N);
        for mode in [Mode::Animate, Mode::Paint] {
            let got = run(
                mode,
                &[
                    &[f(N), let_go.clone()],
                    std::slice::from_ref(&space),
                    &[f(N), let_go.clone()],
                    &[f(S), let_go.clone()],
                    std::slice::from_ref(&up),
                    &[f(N), let_go.clone()],
                    // All of it in one frame.
                    &[space.clone(), f(N), let_go.clone(), up.clone(), f(N)],
                ],
            );
            let (flip, next, prev) = (vec![Cmd::FlipView], vec![Cmd::NextAround], vec![Cmd::PrevAround]);
            assert_eq!(got, [flip.clone(), vec![], next, prev, vec![], flip, vec![Cmd::NextAround, Cmd::FlipView],]);
        }
        // Space plays the film there.
        let got = run(Mode::Edit, &[&[space], &[f(N)]]);
        assert!(!got.concat().contains(&Cmd::NextAround), "{got:?}");
    }
}
