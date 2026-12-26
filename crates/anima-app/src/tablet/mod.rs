//! Pen pressure, tilt and eraser.
//!
//! The windowing layer reports where the pen is but not how it is held, so a
//! small native listener per platform records that part:
//!
//! * Windows: Windows Ink pointer messages (`windows.rs`)
//! * macOS: a local `NSEvent` monitor (`macos.rs`)
//! * Linux: XInput2 raw events, also under XWayland (`x11.rs`)
//!
//! The canvas pairs these samples with the pointer positions of the same
//! display frame.

use std::sync::Mutex;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod native;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod native;
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "x11.rs"]
mod native;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pen {
    /// 0..=1
    pub pressure: f32,
    /// -1..=1 each, positive towards the right / the user.
    pub tilt: (f32, f32),
    /// Barrel rotation in radians.
    pub rotation: f32,
    pub eraser: bool,
}

#[derive(Default)]
struct Shared {
    samples: Vec<Pen>,
    /// The pen, if it was the last device to move the pointer.
    current: Option<Pen>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { samples: Vec::new(), current: None });

/// Called by the listeners for every pen report.
#[allow(dead_code)]
fn pen_moved(pen: Pen) {
    let mut s = SHARED.lock().unwrap();
    s.current = Some(pen);
    // Nobody reads samples while the canvas is hidden; keep the newest.
    if s.samples.len() >= 4096 {
        s.samples.drain(..2048);
    }
    s.samples.push(pen);
}

/// Called by the listeners when an ordinary mouse moves the pointer.
#[allow(dead_code)]
fn mouse_moved() {
    let mut s = SHARED.lock().unwrap();
    s.current = None;
    s.samples.clear();
}

/// Reports since the last call, oldest first, and the pen's current state
/// (`None` while a mouse is in use).
pub fn take() -> (Vec<Pen>, Option<Pen>) {
    let mut s = SHARED.lock().unwrap();
    (std::mem::take(&mut s.samples), s.current)
}

/// Starts listening. Failure only means there is no pressure.
pub fn init(window: &impl raw_window_handle::HasWindowHandle) {
    if let Err(e) = native::init(window) {
        log::warn!("pen pressure is not available: {e}");
    }
}
