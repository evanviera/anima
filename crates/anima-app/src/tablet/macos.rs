//! macOS puts pen data on ordinary mouse events; a local monitor reads it
//! before the event continues to the window.

use super::{mouse_moved, pen_moved, Pen};
use block2::RcBlock;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventSubtype, NSEventType, NSPointingDeviceType};
use raw_window_handle::HasWindowHandle;
use std::cell::Cell;
use std::ptr::NonNull;

pub fn init(_window: &impl HasWindowHandle) -> Result<(), String> {
    // Deliver every tablet report instead of one per screen refresh.
    NSEvent::setMouseCoalescingEnabled(false);

    let eraser = Cell::new(false);
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit passes a live event.
        let e = unsafe { event.as_ref() };
        let kind = e.r#type();
        if kind == NSEventType::TabletProximity {
            eraser.set(e.pointingDeviceType() == NSPointingDeviceType::Eraser);
        } else if kind == NSEventType::TabletPoint || e.subtype() == NSEventSubtype::TabletPoint {
            let tilt = e.tilt();
            pen_moved(Pen {
                pressure: e.pressure(),
                // AppKit's y axis points up.
                tilt: (tilt.x as f32, -tilt.y as f32),
                rotation: e.rotation().to_radians(),
                eraser: eraser.get(),
            });
        } else if e.subtype() == NSEventSubtype::TabletProximity {
            eraser.set(e.pointingDeviceType() == NSPointingDeviceType::Eraser);
        } else {
            mouse_moved();
        }
        event.as_ptr()
    });
    let mask = NSEventMask::LeftMouseDown
        | NSEventMask::LeftMouseUp
        | NSEventMask::LeftMouseDragged
        | NSEventMask::MouseMoved
        | NSEventMask::TabletPoint
        | NSEventMask::TabletProximity;
    // SAFETY: the block returns the event it was given, as required.
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) };
    // Listens for as long as the app runs.
    std::mem::forget(monitor.ok_or("could not install the event monitor")?);
    Ok(())
}
