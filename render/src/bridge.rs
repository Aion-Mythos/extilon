// SPDX-License-Identifier: GPL-3.0-or-later
//! The border between Rust and the C++ in `cpp/grid_item.cpp`.

use crate::painter::Painter;

#[cxx::bridge]
#[allow(missing_docs, reason = "cxx does not pass doc comments on to everything it generates")]
mod ffi {
    /// One corner of a rectangle. The layout is repeated in grid_item.cpp.
    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Vertex {
        /// Position in the item, in logical pixels.
        x: f32,
        y: f32,
        /// Position in the atlas, from 0 to 1.
        u: f32,
        v: f32,
        /// Colour as red, green, blue and alpha.
        color: [u8; 4],
        /// 1 for pictures that have colours of their own, else 0.
        colored: f32,
    }

    /// What `Painter::paint` did.
    struct Frame {
        changed: bool,
        /// The whole atlas has to be uploaded again.
        atlas_changed: bool,
        atlas_size: u32,
        /// Else only this rectangle of it, if `dirty_width` is not 0.
        dirty_x: u32,
        dirty_y: u32,
        dirty_width: u32,
        dirty_height: u32,
    }

    /// Where the cursor is, in logical pixels.
    struct CursorArea {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    }

    extern "Rust" {
        type Painter;
        fn new_painter() -> Box<Painter>;
        fn paint(
            self: &mut Painter,
            width: f32,
            height: f32,
            scale: f32,
            origin_x: f32,
            origin_y: f32,
            force: bool,
        ) -> Frame;
        fn vertices(self: &Painter) -> &[Vertex];
        fn atlas_bytes(self: &Painter) -> &[u8];
        fn cursor_area(self: &Painter) -> CursorArea;
    }

    unsafe extern "C++" {
        include!("grid_item.h");

        /// The Qt Quick item. The app derives its own item from it.
        type GridItem;
        /// The Rust half of the item.
        fn painter(self: Pin<&mut GridItem>) -> &mut Painter;

        /// Asks Qt to draw a new frame.
        fn request_frame(self: Pin<&mut GridItem>);

        /// Asks Qt to call `fit` before the next frame.
        fn request_fit(self: Pin<&mut GridItem>);

        fn load_image(path: &str, width: u32, height: u32, pixels: &mut [u8]) -> bool;
    }
}

pub use ffi::GridItem;
pub(crate) use ffi::{CursorArea, Frame, Vertex, load_image};

fn new_painter() -> Box<Painter> {
    Box::default()
}
