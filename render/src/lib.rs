// SPDX-License-Identifier: GPL-3.0-or-later
//! Draws a terminal through the Qt scene graph.
//!
//! From the outside in:
//!
//! - [`GridItem`] is the Qt Quick item (C++, `cpp/grid_item.cpp`).
//! - [`Painter`] turns the terminal into textured rectangles.
//! - `atlas` keeps every glyph picture in one texture.
//! - `fonts` makes those pictures, and `boxdraw` the ones that must join up
//!   exactly. `fontconfig` finds the font files.
//! - `pixels` is the picture type that they all share.

mod atlas;
mod boxdraw;
mod bridge;
mod fontconfig;
mod fonts;
mod painter;
mod pixels;

pub use bridge::GridItem;
pub use fonts::Metrics;
pub use painter::{Logo, Painter, SharedTerminal, View};

/// Reads the font configuration, which takes a while, on another thread.
///
/// Everything also works without this call, but starts later. Call it first in
/// `main`.
pub fn warm_up_fonts() {
    std::thread::spawn(fontconfig::warm_up);
}
