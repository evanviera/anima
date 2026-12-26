//! XInput2 raw events on a connection of our own. This works on X11 and, via
//! XWayland, on Wayland desktops too.

use super::{mouse_moved, pen_moved, Pen};
use raw_window_handle::HasWindowHandle;
use std::collections::HashMap;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _, DeviceClassData, Fp3232, XIEventMask};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

type Error = Box<dyn std::error::Error>;
const ALL_DEVICES: u16 = 0;
const ALL_MASTER_DEVICES: u16 = 1;

#[derive(Clone, Copy)]
struct Axis {
    number: u16,
    min: f32,
    max: f32,
}

impl Axis {
    /// Position in the axis' range, 0..=1.
    fn unit(&self, v: f32) -> f32 {
        ((v - self.min) / (self.max - self.min).max(1e-6)).clamp(0.0, 1.0)
    }
}

struct Device {
    pressure: Axis,
    tilt: [Option<Axis>; 2],
    state: Pen,
}

pub fn init(_window: &impl HasWindowHandle) -> Result<(), String> {
    let (conn, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("tablet".into())
        .spawn(move || {
            if let Err(e) = listen(&conn, screen) {
                log::warn!("tablet listener stopped: {e}");
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn fixed(v: Fp3232) -> f32 {
    v.integral as f32 + v.frac as f32 / 4_294_967_296.0
}

fn listen(conn: &RustConnection, screen: usize) -> Result<(), Error> {
    conn.xinput_xi_query_version(2, 2)?.reply()?;
    let root = conn.setup().roots[screen].root;
    let select = |device, mask: XIEventMask| {
        conn.xinput_xi_select_events(root, &[xinput::EventMask { deviceid: device, mask: vec![mask] }])
    };
    select(ALL_MASTER_DEVICES, XIEventMask::RAW_MOTION | XIEventMask::RAW_BUTTON_PRESS)?.check()?;
    select(ALL_DEVICES, XIEventMask::HIERARCHY)?.check()?;
    let mut devices = scan(conn)?;
    loop {
        match conn.wait_for_event()? {
            Event::XinputHierarchy(_) => devices = scan(conn)?,
            Event::XinputRawMotion(e) => report(&mut devices, e.sourceid, &e.valuator_mask, &e.axisvalues),
            Event::XinputRawButtonPress(e) => report(&mut devices, e.sourceid, &e.valuator_mask, &e.axisvalues),
            _ => {}
        }
    }
}

fn report(devices: &mut HashMap<u16, Device>, source: u16, mask: &[u32], values: &[Fp3232]) {
    let Some(d) = devices.get_mut(&source) else {
        return mouse_moved();
    };
    // Only axes that changed are sent, packed in order of their number.
    let numbers = (0..mask.len() * 32).filter(|i| mask[i / 32] >> (i % 32) & 1 == 1);
    for (n, v) in numbers.zip(values) {
        let (n, v) = (n as u16, fixed(*v));
        if n == d.pressure.number {
            d.state.pressure = d.pressure.unit(v);
        }
        if let Some(a) = d.tilt[0].filter(|a| a.number == n) {
            d.state.tilt.0 = a.unit(v) * 2.0 - 1.0;
        }
        if let Some(a) = d.tilt[1].filter(|a| a.number == n) {
            d.state.tilt.1 = a.unit(v) * 2.0 - 1.0;
        }
    }
    pen_moved(d.state);
}

/// Finds every device with a pressure axis.
fn scan(conn: &RustConnection) -> Result<HashMap<u16, Device>, Error> {
    let atom = |name: &str| -> Result<u32, Error> { Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom) };
    let (pressure, tilt_x, tilt_y) = (atom("Abs Pressure")?, atom("Abs Tilt X")?, atom("Abs Tilt Y")?);
    let mut out = HashMap::new();
    for info in conn.xinput_xi_query_device(ALL_DEVICES)?.reply()?.infos {
        let axis = |label: u32| {
            info.classes.iter().find_map(|c| match &c.data {
                DeviceClassData::Valuator(v) if v.label == label => {
                    Some(Axis { number: v.number, min: fixed(v.min), max: fixed(v.max) })
                }
                _ => None,
            })
        };
        if let Some(p) = axis(pressure).filter(|p| p.max > p.min) {
            let name = String::from_utf8_lossy(&info.name).to_lowercase();
            log::info!("tablet device: {name}");
            let state = Pen { eraser: name.contains("eraser"), ..Pen::default() };
            out.insert(info.deviceid, Device { pressure: p, tilt: [axis(tilt_x), axis(tilt_y)], state });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_axes_are_decoded() {
        let axis = |number, max| Axis { number, min: 0.0, max };
        let tilt = |number| Some(Axis { number, min: -64.0, max: 64.0 });
        let device = Device { pressure: axis(2, 8192.0), tilt: [tilt(3), tilt(4)], state: Pen::default() };
        let mut devices = HashMap::from([(9, device)]);
        let v = |integral| Fp3232 { integral, frac: 0 };
        // Axes 0, 2 and 4 are present; 1 and 3 did not change.
        report(&mut devices, 9, &[0b10101], &[v(100), v(4096), v(32)]);
        let pen = super::super::take().1.unwrap();
        assert_eq!((pen.pressure, pen.tilt), (0.5, (0.0, 0.5)));
        report(&mut devices, 2, &[0b11], &[v(1), v(1)]);
        assert_eq!(super::super::take(), (vec![], None));
    }
}
