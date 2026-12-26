// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads PNG files, which Kitty's `f=100` sends as they are.
//!
//! A PNG file is a list of chunks. The picture is in the IDAT chunks, packed
//! with zlib. Each row starts with a byte that names a filter, which turned
//! the pixels into differences from their neighbours and has to be undone.

use super::inflate;
use super::{MAX_PIXELS, Picture};

/// Why a file could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It is not a PNG file, or it is broken.
    Corrupt,
    /// It is larger than a terminal accepts.
    TooLarge,
    /// It is a kind of PNG that is not supported: interlaced.
    Unsupported,
}

impl From<inflate::Error> for Error {
    fn from(error: inflate::Error) -> Self {
        match error {
            inflate::Error::Corrupt => Self::Corrupt,
            inflate::Error::TooLarge => Self::TooLarge,
        }
    }
}

const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// The header, from the IHDR chunk.
struct Header {
    width: u32,
    height: u32,
    depth: u8,
    color: u8,
}

impl Header {
    /// Values per pixel: gray, gray and alpha, palette index, RGB or RGBA.
    fn channels(&self) -> Result<usize, Error> {
        let ok = match self.color {
            0 => matches!(self.depth, 1 | 2 | 4 | 8 | 16),
            3 => matches!(self.depth, 1 | 2 | 4 | 8),
            2 | 4 | 6 => matches!(self.depth, 8 | 16),
            _ => false,
        };
        if !ok {
            return Err(Error::Corrupt);
        }
        Ok(match self.color {
            0 | 3 => 1,
            4 => 2,
            2 => 3,
            _ => 4,
        })
    }
}

/// Reads a PNG file into RGBA.
pub fn decode(data: &[u8]) -> Result<Picture, Error> {
    let rest = data.strip_prefix(SIGNATURE).ok_or(Error::Corrupt)?;
    let mut header = None;
    let (mut palette, mut alpha, mut packed) = (Vec::new(), Vec::new(), Vec::new());
    let mut chunks = rest;
    while chunks.len() >= 12 {
        let length = u32::from_be_bytes(chunks[..4].try_into().expect("4 bytes")) as usize;
        let kind = &chunks[4..8];
        let body = chunks.get(8..8 + length).ok_or(Error::Corrupt)?;
        // The CRC after the body is not checked, for the same reason as zlib's
        // checksum: a broken picture can only look broken.
        chunks = chunks.get(12 + length..).ok_or(Error::Corrupt)?;
        match kind {
            b"IHDR" if body.len() == 13 => {
                let number =
                    |at: usize| u32::from_be_bytes(body[at..at + 4].try_into().expect("4"));
                if body[12] != 0 {
                    return Err(Error::Unsupported);
                }
                header = Some(Header {
                    width: number(0),
                    height: number(4),
                    depth: body[8],
                    color: body[9],
                });
            }
            b"PLTE" => palette = body.as_chunks::<3>().0.to_vec(),
            b"tRNS" => alpha = body.to_vec(),
            b"IDAT" => packed.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
    }
    let header = header.ok_or(Error::Corrupt)?;
    let (width, height) = (header.width as usize, header.height as usize);
    if width == 0 || height == 0 {
        return Err(Error::Corrupt);
    }
    if width.saturating_mul(height) > MAX_PIXELS {
        return Err(Error::TooLarge);
    }
    let channels = header.channels()?;
    let bits = channels * usize::from(header.depth);
    let stride = (width * bits).div_ceil(8);
    let mut rows = inflate::zlib(&packed, (stride + 1) * height)?;
    if rows.len() < (stride + 1) * height {
        return Err(Error::Corrupt);
    }
    unfilter(&mut rows, stride, height, bits.div_ceil(8))?;

    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in rows.chunks_exact(stride + 1).take(height) {
        let row = &row[1..];
        for x in 0..width {
            rgba.extend_from_slice(&pixel(&header, row, x, &palette, &alpha));
        }
    }
    Ok(Picture { width: header.width, height: header.height, rgba })
}

/// Undoes the filters in place. Each row starts with its filter's number.
fn unfilter(rows: &mut [u8], stride: usize, height: usize, bpp: usize) -> Result<(), Error> {
    for y in 0..height {
        let (done, rest) = rows.split_at_mut(y * (stride + 1));
        let above = y.checked_sub(1).map(|_| &done[done.len() - stride..]);
        let (filter, row) = rest[..stride + 1].split_first_mut().expect("a filter byte");
        for x in 0..stride {
            let left = if x >= bpp { row[x - bpp] } else { 0 };
            let up = above.map_or(0, |above| above[x]);
            let corner = if x >= bpp { above.map_or(0, |above| above[x - bpp]) } else { 0 };
            let predicted = match *filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => return Err(Error::Corrupt),
            };
            row[x] = row[x].wrapping_add(predicted);
        }
    }
    Ok(())
}

/// The neighbour closest to `left + up - corner`.
fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let guess = i16::from(left) + i16::from(up) - i16::from(corner);
    let distance = |value: u8| (guess - i16::from(value)).abs();
    if distance(left) <= distance(up) && distance(left) <= distance(corner) {
        left
    } else if distance(up) <= distance(corner) {
        up
    } else {
        corner
    }
}

/// Reads pixel `x` of a row as RGBA, with 16-bit values cut to 8 bits.
fn pixel(header: &Header, row: &[u8], x: usize, palette: &[[u8; 3]], alpha: &[u8]) -> [u8; 4] {
    let depth = usize::from(header.depth);
    // The `n`-th value of the pixel, scaled to 0..=255.
    let value = |n: usize| -> u8 {
        let channels = header.channels().unwrap_or(1);
        let index = x * channels + n;
        match depth {
            16 => row[index * 2],
            8 => row[index],
            _ => {
                let bit = index * depth;
                let raw = row[bit / 8] >> (8 - depth - bit % 8) & ((1 << depth) - 1) as u8;
                if header.color == 3 { raw } else { raw * (255 / ((1 << depth) - 1) as u8) }
            }
        }
    };
    let raw16 = |n: usize| -> u16 {
        let index = x * header.channels().unwrap_or(1) + n;
        if depth == 16 {
            u16::from_be_bytes([row[index * 2], row[index * 2 + 1]])
        } else {
            u16::from(value(n))
        }
    };
    match header.color {
        0 => {
            let gray = value(0);
            // tRNS names the one gray that is fully transparent.
            let clear = alpha.len() >= 2 && u16::from_be_bytes([alpha[0], alpha[1]]) == raw16(0);
            [gray, gray, gray, if clear { 0 } else { 255 }]
        }
        2 => {
            let clear = alpha.len() >= 6
                && (0..3).all(|n| u16::from_be_bytes([alpha[n * 2], alpha[n * 2 + 1]]) == raw16(n));
            [value(0), value(1), value(2), if clear { 0 } else { 255 }]
        }
        3 => {
            let index = usize::from(value(0));
            let [r, g, b] = palette.get(index).copied().unwrap_or_default();
            [r, g, b, alpha.get(index).copied().unwrap_or(255)]
        }
        4 => [value(0), value(0), value(0), value(1)],
        _ => [value(0), value(1), value(2), value(3)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_common_kinds() {
        // Made with Python's zlib: 2x2 pictures with every filter type.
        for (file, expected) in [
            (&include_bytes!("testdata/rgba.png")[..], [[255, 0, 0, 255], [0, 255, 0, 128]]),
            (&include_bytes!("testdata/rgb.png")[..], [[255, 0, 0, 255], [0, 255, 0, 255]]),
            (&include_bytes!("testdata/gray.png")[..], [[0, 0, 0, 255], [255, 255, 255, 255]]),
            (&include_bytes!("testdata/palette.png")[..], [[255, 0, 0, 255], [0, 0, 255, 0]]),
        ] {
            let picture = decode(file).expect("valid");
            assert_eq!((picture.width, picture.height), (2, 2));
            assert_eq!(picture.rgba[..4], expected[0]);
            assert_eq!(picture.rgba[4..8], expected[1]);
            // The second row repeats the first, which only the filters keep.
            assert_eq!(picture.rgba[8..], picture.rgba[..8]);
        }
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        assert_eq!(decode(b"not a png").err(), Some(Error::Corrupt));
        assert_eq!(decode(SIGNATURE).err(), Some(Error::Corrupt));
    }
}
