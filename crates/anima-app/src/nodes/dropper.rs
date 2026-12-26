//! Taking a colour from the drawing for a value of a node: a click on the
//! button at the value, then one on the canvas.

use egui::{Context, Id};

#[derive(Clone, Copy, PartialEq)]
enum Dropper {
    /// The value that waits for a colour.
    Waiting(Id),
    Got(Id, [u8; 3]),
}

fn place() -> Id {
    Id::unique("dropper")
}

fn now(ctx: &Context) -> Option<Dropper> {
    ctx.data(|d| d.get_temp(place()))
}

/// Begins to wait for a colour, or stops if it was this one that waited.
pub fn toggle(ctx: &Context, id: Id) {
    if waits(ctx, id) {
        stop(ctx);
    } else {
        ctx.data_mut(|d| d.insert_temp(place(), Dropper::Waiting(id)));
    }
}

pub fn stop(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Dropper>(place()));
}

pub fn waits(ctx: &Context, id: Id) -> bool {
    now(ctx) == Some(Dropper::Waiting(id))
}

/// Whether the next click on the canvas is for a value.
pub fn waiting(ctx: &Context) -> bool {
    matches!(now(ctx), Some(Dropper::Waiting(_)))
}

/// Hands over what was clicked on. Nothing if there was no paint.
pub fn give(ctx: &Context, color: Option<[u8; 3]>) {
    if let (Some(Dropper::Waiting(id)), Some(c)) = (now(ctx), color) {
        ctx.data_mut(|d| d.insert_temp(place(), Dropper::Got(id, c)));
        ctx.request_repaint();
    }
}

/// The colour for this value, once.
pub fn take(ctx: &Context, id: Id) -> Option<[u8; 3]> {
    match now(ctx) {
        Some(Dropper::Got(of, c)) if of == id => {
            stop(ctx);
            Some(c)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_goes_to_the_value_that_asked() {
        let ctx = Context::default();
        let (a, b) = (Id::unique("a"), Id::unique("b"));
        give(&ctx, Some([1, 2, 3]));
        assert!(!waiting(&ctx) && take(&ctx, a).is_none(), "nobody asked");
        toggle(&ctx, a);
        toggle(&ctx, b);
        assert!(waiting(&ctx) && waits(&ctx, b) && !waits(&ctx, a));
        give(&ctx, None);
        assert!(waiting(&ctx), "there was no paint");
        give(&ctx, Some([1, 2, 3]));
        assert!(!waiting(&ctx) && take(&ctx, a).is_none());
        assert_eq!((take(&ctx, b), take(&ctx, b)), (Some([1, 2, 3]), None));
        toggle(&ctx, a);
        toggle(&ctx, a);
        assert!(!waiting(&ctx));
    }
}
