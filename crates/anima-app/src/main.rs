#![allow(dead_code)]
mod gpu;
mod tablet;
fn main() {}
pub fn x(cc: &eframe::CreationContext) {
    tablet::init(cc)
}
