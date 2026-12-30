//! Quitting on macOS. `Cmd+Q`, the Dock and logging out do not close the
//! window like its button does, they end the app right away. With this they
//! ask about unsaved work first.

use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{class, ffi, msg_send, sel};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::OnceLock;

static UNSAVED: AtomicBool = AtomicBool::new(false);
static ASKED: AtomicBool = AtomicBool::new(false);
static WINDOW: OnceLock<egui::Context> = OnceLock::new();

/// Tells the system whether there is something to ask about. Only the app with
/// the window has a say in this: tests run others beside each other.
pub fn unsaved(is: bool) {
    if WINDOW.get().is_some() {
        UNSAVED.store(is, Relaxed);
    }
}

/// Whether the system wanted to quit and was told to wait.
pub fn asked() -> bool {
    WINDOW.get().is_some() && ASKED.swap(false, Relaxed)
}

type Method = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;

/// What `NSApplicationDelegate` calls `applicationShouldTerminate:`.
extern "C-unwind" fn may_quit(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    const CANCEL: usize = 0;
    const NOW: usize = 1;
    if !UNSAVED.load(Relaxed) {
        return NOW;
    }
    ASKED.store(true, Relaxed);
    if let Some(window) = WINDOW.get() {
        window.request_repaint();
    }
    CANCEL
}

fn teach(delegate: &AnyClass) -> bool {
    // SAFETY: this is what the method takes and returns, and an `Imp` stands
    // for a function of any kind.
    unsafe {
        let method = std::mem::transmute::<Method, Imp>(may_quit);
        let class = std::ptr::from_ref(delegate).cast_mut();
        ffi::class_addMethod(class, sel!(applicationShouldTerminate:), method, c"Q@:@".as_ptr()).as_bool()
    }
}

/// Call this once the window is there.
pub fn init(window: &egui::Context) {
    _ = WINDOW.set(window.clone());
    // SAFETY: windows are made on the main thread, by an app that has a
    // delegate, which stays for as long as it runs.
    let delegate = unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        delegate.as_ref()
    };
    if !delegate.is_some_and(|d| teach(d.class())) {
        log::warn!("Cmd+Q will not ask about unsaved work");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::runtime::{ClassBuilder, NSObject};
    use objc2::ClassType;

    #[test]
    fn unsaved_work_stops_the_system() {
        let class = ClassBuilder::new(c"AnimaTestDelegate", NSObject::class()).expect("a new class").register();
        assert!(teach(class));
        // SAFETY: a plain object that is never freed, and the method from above.
        let ask = || unsafe {
            let delegate: *mut AnyObject = msg_send![class, new];
            let nobody: *mut AnyObject = std::ptr::null_mut();
            let answer: usize = msg_send![delegate, applicationShouldTerminate: nobody];
            answer
        };
        let asked_once = || ASKED.swap(false, Relaxed);
        assert_eq!((ask(), asked_once()), (1, false));
        UNSAVED.store(true, Relaxed);
        assert_eq!((ask(), asked_once(), asked_once()), (0, true, false));
        // There is no window here, so apps in other tests change nothing.
        unsaved(false);
        assert_eq!((ask(), asked(), asked_once()), (0, false, true));
        UNSAVED.store(false, Relaxed);
        assert_eq!((ask(), asked_once()), (1, false));
    }
}
