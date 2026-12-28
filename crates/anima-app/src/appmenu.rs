//! Entries in the menu that macOS shows at the top of the screen under the
//! name of the app. People look there for updates and settings. Everything
//! else is in the window, as on other systems.

use crate::commands::Cmd;
use crate::menus::SYSTEM;
use objc2::rc::Retained;
use objc2::{define_class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::{ns_string, NSObject, NSString};
use std::sync::{Mutex, OnceLock};

static CHOSEN: Mutex<Vec<Cmd>> = Mutex::new(Vec::new());
static WINDOW: OnceLock<egui::Context> = OnceLock::new();

/// What was chosen since the last time.
pub fn chosen() -> Vec<Cmd> {
    std::mem::take(&mut *CHOSEN.lock().unwrap())
}

define_class!(
    // SAFETY: a plain object without anything that needs care when it goes.
    #[unsafe(super(NSObject))]
    #[name = "AnimaMenu"]
    struct Target;

    impl Target {
        #[unsafe(method(animaChose:))]
        fn chose(&self, item: &NSMenuItem) {
            let Some(cmd) = usize::try_from(item.tag()).ok().and_then(|i| SYSTEM.get(i)) else { return };
            CHOSEN.lock().unwrap().push(*cmd);
            if let Some(window) = WINDOW.get() {
                window.request_repaint();
            }
        }
    }
);

/// Puts them below “About Anima”.
fn fill(menu: &NSMenu, target: &Target, main: MainThreadMarker) {
    let first = menu.numberOfItems().min(1);
    menu.insertItem_atIndex(&NSMenuItem::separatorItem(main), first);
    for (i, cmd) in SYSTEM.iter().enumerate() {
        let title = NSString::from_str(cmd.label());
        // SAFETY: the target has the method, and it lives for ever.
        let item = unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(main),
                &title,
                Some(sel!(animaChose:)),
                ns_string!(""),
            );
            item.setTarget(Some(target));
            item
        };
        item.setTag(i as isize);
        menu.insertItem_atIndex(&item, first + 1 + i as isize);
    }
}

/// Call this once the window is there.
pub fn init(window: &egui::Context) {
    let Some(main) = MainThreadMarker::new() else { return };
    _ = WINDOW.set(window.clone());
    let menu = NSApplication::sharedApplication(main).mainMenu();
    let Some(menu) = menu.and_then(|m| m.itemAtIndex(0)).and_then(|i| i.submenu()) else {
        return log::warn!("there is no app menu to add to");
    };
    // SAFETY: this is how every NSObject is made.
    let target: Retained<Target> = unsafe { msg_send![Target::alloc(), init] };
    fill(&menu, &target, main);
    // Menus do not keep their targets.
    std::mem::forget(target);
}
