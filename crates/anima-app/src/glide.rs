//! Moving around with the pen. With a key held, a drag pans or zooms the
//! timelines, the graph and the compositor, no matter what lies below the
//! pointer. The middle button does the same. All of that is taken out of the
//! input before any panel gets to see it.

use crate::commands::Cmd;
use crate::keys::{Go, Hand, Keymap};
use crate::theme;
use egui::{
    pos2, vec2, Context, CursorIcon, Event, Id, Modifiers, Order, PointerButton, Pos2, RawInput, Rect, Sense, Ui, Vec2,
};
use std::ops::Range;

/// What one can move around in this way. The canvas does it by itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Timeline,
    Graph,
    Nodes,
    Film,
}

/// How far it went since the last frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Pan(Vec2),
    /// Around a point, by this many points to the right and up.
    Zoom(Pos2, Vec2),
}

/// How much closer a drag over so many points gets.
pub fn closer(points: f32) -> f32 {
    (points * 0.008).exp()
}

struct Drag {
    view: View,
    button: PointerButton,
    zoom: bool,
    /// The press, if it may turn out to be a click for what lies below.
    tap: Option<Event>,
    from: Pos2,
    at: Pos2,
    /// Up to here it was passed on.
    told: Pos2,
    moved: bool,
    done: bool,
}

impl Drag {
    fn go(&mut self, to: Pos2) {
        self.at = to;
        // A hand with a pen is never quite still.
        self.moved |= to.distance(self.from) > 3.0;
    }
}

#[derive(Default)]
pub struct Glide {
    /// Where everything is on screen in this frame, and was in the last one.
    views: Vec<(View, Rect)>,
    before: Vec<(View, Rect)>,
    /// The bars and lists that belong to a view, for whoever asks what the
    /// pointer is over.
    around: Vec<(View, Rect)>,
    around_before: Vec<(View, Rect)>,
    drag: Option<Drag>,
    /// Something goes with the pointer until the next click, wherever that is.
    holds: bool,
    /// How that ended: with a click, or with the other button.
    ended: Option<bool>,
    /// The button whose release belongs to that click.
    eaten: Option<PointerButton>,
    /// The other half of a click that was held back.
    late: Option<Event>,
}

/// The view at a point, unless a window or a menu is in front of it.
fn view_at(ctx: &Context, views: &[(View, Rect)], p: Pos2) -> Option<View> {
    let free = ctx.layer_id_at(p).is_none_or(|l| l.order == Order::Background);
    views.iter().find(|(_, r)| free && r.contains(p)).map(|v| v.0)
}

/// Whether a press now would zoom or only pan. The second one says whether it
/// may still be a click.
fn meaning(ctx: &Context, button: PointerButton, m: Modifiers, hand: &Hand) -> Option<(bool, bool)> {
    match button {
        PointerButton::Middle => return Some((m.command || m.ctrl, false)),
        PointerButton::Primary => {}
        _ => return None,
    }
    if !ctx.egui_wants_keyboard_input() {
        let map = Keymap::get(ctx);
        let held = |c| ctx.input(|i| map.held(i, c));
        if held(Cmd::Zoom) || held(Cmd::Pan) {
            return Some((held(Cmd::Zoom), false));
        }
    }
    match hand.in_lines(m) {
        Go::Pan => Some((false, true)),
        Go::Zoom => Some((true, true)),
        _ => None,
    }
}

impl Glide {
    /// Takes out of the input what is about moving around. `free` is false
    /// while something else has to be answered first.
    pub fn filter(&mut self, ctx: &Context, raw: &mut RawInput, hand: &Hand, free: bool) {
        self.before = std::mem::take(&mut self.views);
        self.around_before = std::mem::take(&mut self.around);
        let holds = std::mem::take(&mut self.holds);
        self.drag.take_if(|d| d.done);
        let mut rest: Vec<Event> = self.late.take().into_iter().collect();
        for e in std::mem::take(&mut raw.events) {
            if let Event::PointerButton { pos, button, pressed, .. } = e {
                if pressed && holds && self.ended.is_none() && button != PointerButton::Middle {
                    self.ended = Some(button == PointerButton::Primary);
                    self.eaten = Some(button);
                    rest.push(Event::PointerMoved(pos));
                    continue;
                }
                if !pressed && self.eaten == Some(button) {
                    self.eaten = None;
                    continue;
                }
            }
            let Some(d) = self.drag.as_mut().filter(|d| !d.done) else {
                if let Event::PointerButton { pos, button, pressed: true, modifiers } = e {
                    let view = view_at(ctx, &self.before, pos).filter(|_| free);
                    if let Some((view, (zoom, tap))) = view.zip(meaning(ctx, button, modifiers, hand)) {
                        let tap = tap.then_some(e);
                        let (from, at, told) = (pos, pos, pos);
                        self.drag = Some(Drag { view, button, zoom, tap, from, at, told, moved: false, done: false });
                        continue;
                    }
                }
                rest.push(e);
                continue;
            };
            match e {
                Event::PointerMoved(p) => d.go(p),
                Event::PointerGone => {}
                Event::PointerButton { pos, button, pressed, .. } => {
                    if button != d.button || pressed {
                        continue;
                    }
                    d.go(pos);
                    d.done = true;
                    rest.push(Event::PointerMoved(pos));
                    if let Some(press) = d.tap.take().filter(|_| !d.moved) {
                        // It was a click after all.
                        rest.push(press);
                        self.late = Some(e);
                        ctx.request_repaint();
                    }
                }
                Event::WindowFocused(false) => {
                    d.done = true;
                    rest.push(e);
                }
                _ => rest.push(e),
            }
        }
        raw.events = rest;
    }

    /// Says where a view is, and what was done to it since the last frame.
    pub fn step(&mut self, view: View, rect: Rect) -> Option<Step> {
        self.views.push((view, rect));
        let d = self.drag.as_mut().filter(|d| d.view == view && d.moved)?;
        let mut by = d.at - std::mem::replace(&mut d.told, d.at);
        if view == View::Graph {
            // Time and values are two things there, so a drag along one of them
            // leaves the other alone.
            let all = d.at - d.from;
            by.x *= (all.x.abs() > 8.0) as u8 as f32;
            by.y *= (all.y.abs() > 8.0) as u8 as f32;
        }
        Some(if d.zoom { Step::Zoom(d.from, vec2(by.x, -by.y)) } else { Step::Pan(by) })
    }

    /// Also belongs to a view when it is about what lies under the pointer.
    pub fn around(&mut self, view: View, rect: Rect) {
        self.around.push((view, rect));
    }

    /// What the pointer was over in the last frame.
    pub fn under(&self, ctx: &Context) -> Option<View> {
        let p = ctx.input(|i| i.pointer.latest_pos())?;
        view_at(ctx, &self.before, p).or_else(|| view_at(ctx, &self.around_before, p))
    }

    /// To be called in every frame in which something goes with the pointer
    /// without a button held down. The next click is for that only, and this
    /// says when it has come: true to keep it, false to put it back.
    pub fn hold(&mut self) -> Option<bool> {
        self.holds = true;
        self.ended.take()
    }

    /// To be called when everything else has been shown.
    pub fn cursor(&self, ctx: &Context, hand: &Hand, free: bool) {
        let icon = |zoom: bool, still: CursorIcon| if zoom { CursorIcon::ZoomIn } else { still };
        if let Some(d) = self.drag.as_ref().filter(|d| !d.done) {
            return ctx.set_cursor_icon(icon(d.zoom, CursorIcon::Grabbing));
        }
        let (at, m, down) = ctx.input(|i| (i.pointer.latest_pos(), i.modifiers, i.pointer.any_down()));
        if down || !free || at.and_then(|p| view_at(ctx, &self.views, p)).is_none() {
            return;
        }
        if let Some((zoom, _)) = meaning(ctx, PointerButton::Primary, m, hand) {
            ctx.set_cursor_icon(icon(zoom, CursorIcon::Grab));
        }
    }
}

/// What is seen of something long, after its bar was dragged.
pub struct Seen {
    pub from: f32,
    pub to: f32,
    /// The left end was dragged, so the right one has to stay.
    pub left: bool,
}

#[derive(Clone)]
struct Held {
    /// -1 for the left end, 1 for the right one, 0 for all of it.
    end: i32,
    seen: Range<f32>,
    /// Points for each unit.
    k: f32,
    x: f32,
}

/// The bar below a timeline: drag it to go along, or one of its ends to see
/// more or less.
pub fn bar(ui: &mut Ui, id: Id, below: Rect, seen: Range<f32>, total: f32) -> Option<Seen> {
    let track = below.with_min_y(below.bottom() - 13.0);
    let k = track.width() / total.max(seen.end).max(1.0);
    let r = ui.interact(track, id, Sense::click_and_drag());
    let lit = r.hovered() || r.dragged();
    let width = ((seen.end - seen.start) * k).max(44.0);
    let left = (track.left() + seen.start * k).min(track.right() - width);
    let (top, high) = if lit { (track.bottom() - 11.0, 9.0) } else { (track.bottom() - 7.0, 5.0) };
    let thumb = Rect::from_min_size(pos2(left, top), vec2(width, high));
    let p = ui.painter();
    p.rect_filled(thumb, high / 2.0, if lit { theme::DIM.gamma_multiply(0.6) } else { theme::HOVER });
    let ends = [thumb.left() + high / 2.0, thumb.right() - high / 2.0];
    let end = |x: f32| if (x - ends[0]).abs() < 10.0 { -1 } else { ((x - ends[1]).abs() < 10.0) as i32 };
    let mut held: Option<Held> = ui.data(|d| d.get_temp(id));
    if r.drag_started() {
        let x = ui.input(|i| i.pointer.press_origin()).map_or(left, |o| o.x);
        held = Some(Held { end: end(x), seen, k, x });
        ui.data_mut(|d| d.insert_temp(id, held.clone().expect("just made")));
    }
    let pointer = ui.input(|i| i.pointer.latest_pos());
    if lit {
        let on = if r.dragged() { held.as_ref().map_or(0, |h| h.end) } else { pointer.map_or(0, |p| end(p.x)) };
        for (x, which) in ends.into_iter().zip([-1, 1]) {
            p.circle_filled(pos2(x, thumb.center().y), 4.0, if on == which { theme::ACCENT } else { theme::TEXT });
        }
        if on != 0 {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
    }
    let (h, x) = held.filter(|_| r.dragged()).zip(pointer.map(|p| p.x))?;
    let by = (x - h.x) / h.k;
    let (from, to) = (h.seen.start, h.seen.end);
    Some(match h.end {
        0 => Seen { from: (from + by).max(0.0), to: (to + by).max(to - from), left: false },
        -1 => Seen { from: (from + by).clamp(0.0, to - 1.0), to, left: true },
        _ => Seen { from, to: (to + by).max(from + 1.0), left: false },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALT: Modifiers = Modifiers::ALT;

    fn press(x: f32, pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton { pos: pos2(x, 50.0), button: PointerButton::Primary, pressed, modifiers }
    }

    /// One frame. Returns what the panels get to see and what they are told.
    fn frame(g: &mut Glide, events: Vec<Event>) -> (Vec<Event>, Option<Step>) {
        let mut raw = RawInput { events, ..Default::default() };
        g.filter(&Context::default(), &mut raw, &Hand::default(), true);
        (raw.events, g.step(View::Timeline, Rect::from_min_size(Pos2::ZERO, vec2(400.0, 100.0))))
    }

    fn to(x: f32) -> Event {
        Event::PointerMoved(pos2(x, 50.0))
    }

    #[test]
    fn alt_and_a_drag_pan_without_touching_anything() {
        let mut g = Glide::default();
        frame(&mut g, vec![]);
        assert_eq!(frame(&mut g, vec![press(100.0, true, ALT)]), (vec![], None));
        assert_eq!(frame(&mut g, vec![to(110.0), to(120.0)]), (vec![], Some(Step::Pan(vec2(20.0, 0.0)))));
        // Letting go of the key first changes nothing. The way to the last
        // point still counts.
        let (seen, step) = frame(&mut g, vec![press(150.0, false, Modifiers::NONE)]);
        assert_eq!((seen, step), (vec![to(150.0)], Some(Step::Pan(vec2(30.0, 0.0)))));
        assert_eq!(frame(&mut g, vec![to(170.0)]), (vec![to(170.0)], None));
    }

    #[test]
    fn a_click_is_passed_on() {
        let mut g = Glide::default();
        frame(&mut g, vec![]);
        frame(&mut g, vec![press(100.0, true, ALT), to(101.0)]);
        let up = press(101.0, false, ALT);
        assert_eq!(frame(&mut g, vec![up.clone()]), (vec![to(101.0), press(100.0, true, ALT)], None));
        assert_eq!(frame(&mut g, vec![]), (vec![up], None));
    }

    #[test]
    fn a_click_that_ends_a_move_is_for_nobody_else() {
        let mut g = Glide::default();
        frame(&mut g, vec![]);
        assert_eq!(g.hold(), None, "nothing has been clicked yet");
        let none = Modifiers::NONE;
        assert_eq!(frame(&mut g, vec![press(500.0, true, none)]).0, [to(500.0)]);
        assert_eq!(g.hold(), Some(true));
        assert_eq!(frame(&mut g, vec![press(500.0, false, none)]).0, []);
        g.holds = false;
        assert_eq!(frame(&mut g, vec![press(500.0, true, none)]).0, [press(500.0, true, none)]);
    }

    #[test]
    fn only_with_the_right_keys_and_in_the_right_place() {
        let mut g = Glide::default();
        frame(&mut g, vec![]);
        for e in [press(100.0, true, Modifiers::NONE), press(100.0, true, Modifiers::SHIFT), press(500.0, true, ALT)] {
            assert_eq!(frame(&mut g, vec![e.clone()]), (vec![e], None));
        }
        frame(&mut g, vec![press(100.0, true, ALT.plus(Modifiers::SHIFT))]);
        let (_, step) = frame(&mut g, vec![to(140.0)]);
        assert_eq!(step, Some(Step::Zoom(pos2(100.0, 50.0), vec2(40.0, 0.0))));
    }
}
