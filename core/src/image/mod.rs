// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures that programs show in the terminal, with the Kitty graphics
//! protocol or Sixel.
//!
//! A picture is stored once, in [`Images`], and shown by cells: each cell that
//! covers part of it holds a [`PictureTile`], which names the picture and the
//! rectangle of it that the cell shows. So a picture scrolls, is overwritten
//! and is erased like text, and the window draws it cell by cell.

pub mod inflate;
pub mod png;
pub mod sixel;

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Most pixels in one picture: 4096 × 4096, which takes 64 MB.
pub const MAX_PIXELS: usize = 4096 * 4096;

/// How much memory the pictures of one terminal may take together. Older ones
/// are dropped first. Kitty allows 320 MB.
pub const MAX_BYTES: usize = 256 << 20;

/// A decoded picture, as 8-bit RGBA that is not premultiplied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Four bytes per pixel, row by row.
    pub rgba: Vec<u8>,
}

impl Picture {
    /// Builds a picture from rows of 3-byte RGB or 4-byte RGBA pixels.
    /// Returns `None` if `data` is too short.
    pub fn from_raw(data: &[u8], width: u32, height: u32, alpha: bool) -> Option<Self> {
        let pixels = width as usize * height as usize;
        if width == 0 || height == 0 || pixels > MAX_PIXELS {
            return None;
        }
        let rgba = if alpha {
            data.get(..pixels * 4)?.to_vec()
        } else {
            let rgb = data.get(..pixels * 3)?;
            rgb.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect()
        };
        Some(Self { width, height, rgba })
    }

    /// The pixel at `x`, `y`, or transparent outside the picture.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.width || y >= self.height {
            return [0; 4];
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.rgba[at..at + 4].try_into().expect("4 bytes")
    }

    fn bytes(&self) -> usize {
        self.rgba.len()
    }
}

/// The part of a picture that one cell shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PictureTile {
    /// The picture in [`Images`]. Keys are never used twice, so a cell can
    /// never show another picture than it was given.
    pub key: u64,
    /// The rectangle, in pixels of the picture: x, y, width and height. It can
    /// reach past the picture, where the cell is transparent.
    pub source: [u32; 4],
    /// The numbers that a Kitty program gave the picture and the placement,
    /// so that it can delete them again. Both are 0 for Sixel.
    pub image_id: u32,
    /// See `image_id`.
    pub placement_id: u32,
}

/// The pictures of one terminal.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Images {
    /// By key, so the oldest come first.
    pictures: BTreeMap<u64, Arc<Picture>>,
    /// Kitty's image numbers, and the key of the picture each names now.
    ids: BTreeMap<u32, u64>,
    next_key: u64,
    bytes: usize,
}

impl Images {
    /// Stores a picture and returns its key. If `id` is not 0, it names the
    /// picture from now on, instead of a picture it may have named before.
    pub fn add(&mut self, picture: Picture, id: u32) -> u64 {
        self.next_key += 1;
        let key = self.next_key;
        self.bytes += picture.bytes();
        self.pictures.insert(key, Arc::new(picture));
        if id != 0 {
            self.ids.insert(id, key);
        }
        while self.bytes > MAX_BYTES && self.pictures.len() > 1 {
            self.drop_oldest();
        }
        key
    }

    /// Stores a picture that came from another copy of the terminal, under
    /// the key it has there.
    pub fn insert(&mut self, key: u64, picture: Arc<Picture>) {
        self.bytes += picture.bytes();
        if let Some(old) = self.pictures.insert(key, picture) {
            self.bytes -= old.bytes();
        }
        while self.bytes > MAX_BYTES && self.pictures.len() > 1 {
            self.drop_oldest();
        }
    }

    fn drop_oldest(&mut self) {
        if let Some((key, picture)) = self.pictures.pop_first() {
            self.bytes -= picture.bytes();
            self.ids.retain(|_, named| *named != key);
        }
    }

    /// The picture with this key, if it is still kept.
    pub fn get(&self, key: u64) -> Option<&Arc<Picture>> {
        self.pictures.get(&key)
    }

    /// The key of the picture that a Kitty program calls `id`.
    pub fn key_of(&self, id: u32) -> Option<u64> {
        self.ids.get(&id).copied()
    }

    /// Forgets a picture that a Kitty program calls `id`.
    pub fn remove_id(&mut self, id: u32) {
        if let Some(key) = self.ids.remove(&id)
            && let Some(picture) = self.pictures.remove(&key)
        {
            self.bytes -= picture.bytes();
        }
    }

    /// Forgets the pictures that no cell shows any more. `shown` lists the
    /// keys that cells still hold.
    pub fn keep_only(&mut self, shown: &std::collections::BTreeSet<u64>) {
        let named: std::collections::BTreeSet<u64> = self.ids.values().copied().collect();
        let gone: Vec<u64> = self
            .pictures
            .keys()
            .copied()
            .filter(|key| !shown.contains(key) && !named.contains(key))
            .collect();
        for key in gone {
            if let Some(picture) = self.pictures.remove(&key) {
                self.bytes -= picture.bytes();
            }
        }
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        self.pictures.clear();
        self.ids.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Picture {
        Picture { width, height, rgba: vec![0; width as usize * height as usize * 4] }
    }

    #[test]
    fn an_id_names_the_newest_picture() {
        let mut images = Images::default();
        let first = images.add(picture(1, 1), 7);
        let second = images.add(picture(2, 1), 7);
        assert_ne!(first, second);
        assert_eq!(images.key_of(7), Some(second));
        // The old picture stays for the cells that still show it.
        assert!(images.get(first).is_some());
        images.remove_id(7);
        assert_eq!(images.key_of(7), None);
        assert!(images.get(second).is_none());
    }

    #[test]
    fn old_pictures_make_room() {
        let mut images = Images::default();
        let side = 4096;
        let keys: Vec<u64> = (0..5).map(|_| images.add(picture(side, side), 0)).collect();
        // 64 MB each: only four fit.
        assert!(images.get(keys[0]).is_none());
        assert!(keys[1..].iter().all(|key| images.get(*key).is_some()));
    }

    #[test]
    fn rgb_gets_full_alpha() {
        let picture = Picture::from_raw(&[1, 2, 3, 4, 5, 6], 2, 1, false).expect("enough data");
        assert_eq!(picture.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(Picture::from_raw(&[1, 2], 1, 1, false).is_none());
        assert_eq!(picture.pixel(5, 0), [0; 4]);
    }
}
