//! Windows Ink. winit already turns pen contact into pointer events; this
//! subclass looks at the same messages first and records pressure and tilt.

use super::{mouse_moved, pen_moved, Pen};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::Pointer::{
    GetPointerPenInfoHistory, GetPointerType, POINTER_FLAG_INCONTACT, POINTER_PEN_INFO,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PT_PEN, WM_MOUSEMOVE, WM_POINTERDOWN, WM_POINTERUP, WM_POINTERUPDATE,
};

const PEN_FLAG_INVERTED: u32 = 2;
const PEN_FLAG_ERASER: u32 = 4;
const MAX_HISTORY: usize = 64;

pub fn init(window: &impl HasWindowHandle) -> Result<(), String> {
    let handle = window.window_handle().map_err(|e| e.to_string())?;
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return Err("unexpected window type".into());
    };
    // SAFETY: the handle belongs to our live window and we are on its thread.
    let ok = unsafe { SetWindowSubclass(h.hwnd.get() as HWND, Some(listen), 0x414E_494D, 0) };
    if ok == 0 {
        Err("SetWindowSubclass failed".into())
    } else {
        Ok(())
    }
}

unsafe extern "system" fn listen(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match msg {
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
            // SAFETY: plain queries about the message being processed.
            unsafe { record((wparam & 0xFFFF) as u32) }
        }
        WM_MOUSEMOVE => mouse_moved(),
        _ => {}
    }
    // SAFETY: passes the message on unchanged.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

unsafe fn record(pointer: u32) {
    let mut kind = 0;
    // SAFETY: `kind` is a valid out pointer.
    if unsafe { GetPointerType(pointer, &mut kind) } == 0 || kind != PT_PEN {
        return;
    }
    // SAFETY: an all-zero POINTER_PEN_INFO is a valid value.
    let mut info: [POINTER_PEN_INFO; MAX_HISTORY] = unsafe { std::mem::zeroed() };
    let mut n = MAX_HISTORY as u32;
    // SAFETY: the array has room for `n` entries.
    if unsafe { GetPointerPenInfoHistory(pointer, &mut n, info.as_mut_ptr()) } == 0 {
        return;
    }
    // Newest first in the API, oldest first for us.
    for p in info[..(n as usize).min(MAX_HISTORY)].iter().rev() {
        let contact = p.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT != 0;
        pen_moved(Pen {
            pressure: if contact { p.pressure as f32 / 1024.0 } else { 0.0 },
            tilt: (p.tiltX as f32 / 90.0, p.tiltY as f32 / 90.0),
            rotation: (p.rotation as f32).to_radians(),
            eraser: p.penFlags & (PEN_FLAG_INVERTED | PEN_FLAG_ERASER) != 0,
        });
    }
}
