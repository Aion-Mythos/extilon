// SPDX-License-Identifier: GPL-3.0-or-later
//! The glyph atlas: one large texture that holds every picture in use.
//!
//! With everything in one texture, the graphics card can draw the whole window
//! in a single call. Pictures are packed in rows ("shelves"), left to right,
//! which wastes little space because glyphs have similar heights.

use crate::pixels::Pixels;

const FIRST_SIZE: u32 = 512;
const MAX_SIZE: u32 = 4096;
/// Empty border around each picture, so that neighbours never bleed in.
const GAP: u32 = 1;

/// A place in the atlas, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Slot {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) colored: bool,
}

/// The texture as it is kept in memory. It is always square.
pub(crate) struct Atlas {
    image: Pixels,
    /// Where the next picture goes, and the height of the current shelf.
    next: (u32, u32),
    shelf: u32,
    /// Set when the image differs from what was last uploaded.
    changed: bool,
}

impl Atlas {
    /// Creates an atlas that starts with a white block, which is what solid
    /// rectangles are drawn from.
    pub(crate) fn new() -> Self {
        let mut atlas = Self {
            image: Pixels::new(FIRST_SIZE, FIRST_SIZE, true),
            next: (GAP, GAP),
            shelf: 0,
            changed: true,
        };
        let white = atlas.insert(&Pixels::from_fn(3, 3, |_, _| 1.0));
        debug_assert_eq!(white.map(|slot| (slot.x, slot.y)), Some((GAP, GAP)));
        atlas
    }

    /// The middle of the white block, in pixels.
    pub(crate) const WHITE: (f32, f32) = (GAP as f32 + 1.5, GAP as f32 + 1.5);

    pub(crate) fn size(&self) -> u32 {
        self.image.width
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.image.data
    }

    /// Whether the image changed since the last call.
    pub(crate) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Stores a picture. Returns `None` when the atlas is full.
    pub(crate) fn insert(&mut self, pixels: &Pixels) -> Option<Slot> {
        let (width, height) = (pixels.width, pixels.height);
        if width + 2 * GAP > MAX_SIZE || height + 2 * GAP > MAX_SIZE {
            return None;
        }
        loop {
            if self.next.0 + width + GAP > self.size() {
                self.next = (GAP, self.next.1 + self.shelf + GAP);
                self.shelf = 0;
            }
            if self.next.0 + width + GAP <= self.size() && self.next.1 + height + GAP <= self.size()
            {
                break;
            }
            if self.size() == MAX_SIZE {
                return None;
            }
            self.grow();
        }
        let (x, y) = self.next;
        self.image.blend(pixels, x, y);
        self.next.0 += width + GAP;
        self.shelf = self.shelf.max(height);
        self.changed = true;
        Some(Slot { x, y, width, height, colored: pixels.colored })
    }

    /// Doubles the size. Pictures keep their place, so slots stay valid.
    fn grow(&mut self) {
        let size = self.size() * 2;
        self.image = self.image.crop(0, 0, size, size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlap(a: Slot, b: Slot) -> bool {
        a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
    }

    #[test]
    fn pictures_never_overlap_and_survive_growth() {
        let mut atlas = Atlas::new();
        let mut slots = Vec::new();
        for i in 0..1500_u32 {
            let level = (i % 200 + 55) as f32 / 255.0;
            let picture = Pixels::from_fn(5 + i % 20, 10 + i % 15, |_, _| level);
            slots.push((atlas.insert(&picture).expect("room"), picture));
        }
        assert!(atlas.size() > FIRST_SIZE);
        for (i, (slot, picture)) in slots.iter().enumerate() {
            assert!(slots[i + 1..].iter().all(|(other, _)| !overlap(*slot, *other)));
            assert_eq!(
                atlas.image.crop(slot.x, slot.y, slot.width, slot.height).data,
                picture.data
            );
        }
    }

    #[test]
    fn a_full_atlas_says_so() {
        let mut atlas = Atlas::new();
        let big = Pixels::new(2000, 2000, false);
        assert_eq!((0..9).map_while(|_| atlas.insert(&big)).count(), 3);
        assert_eq!(atlas.insert(&Pixels::new(MAX_SIZE, 1, false)), None);
    }
}
