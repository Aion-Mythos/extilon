// SPDX-License-Identifier: GPL-3.0-or-later
//! Unpacks zlib data (RFC 1950), which is DEFLATE (RFC 1951) with a small
//! header and a checksum. PNG files and Kitty's `o=z` use it.
//!
//! DEFLATE stores blocks of three kinds: copied as they are, or compressed with
//! one of two sets of Huffman codes. A compressed block is a list of literal
//! bytes and back references ("repeat 20 bytes from 300 bytes ago").

/// Why the data could not be unpacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// It ended too early, or breaks the format.
    Corrupt,
    /// It would unpack to more than the allowed size.
    TooLarge,
}

/// Unpacks zlib data, but stops with [`Error::TooLarge`] once more than `limit`
/// bytes come out, so that a small file cannot fill the memory.
pub fn zlib(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let [cmf, flg, ..] = *data else { return Err(Error::Corrupt) };
    // Method 8 is DEFLATE. The two bytes together are a multiple of 31, and a
    // preset dictionary (bit 5) is not used by PNG or Kitty.
    if cmf & 0x0f != 8 || (u16::from(cmf) << 8 | u16::from(flg)) % 31 != 0 || flg & 0x20 != 0 {
        return Err(Error::Corrupt);
    }
    let out = deflate(&data[2..], limit)?;
    // The Adler-32 checksum after the data is not checked: a broken picture
    // shows as broken, and that is all that could happen.
    Ok(out)
}

/// Unpacks raw DEFLATE data.
pub fn deflate(data: &[u8], limit: usize) -> Result<Vec<u8>, Error> {
    let mut bits = Bits { data, at: 0, buffer: 0, count: 0 };
    let mut out = Vec::new();
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => stored(&mut bits, &mut out)?,
            1 => compressed(&mut bits, &mut out, &fixed_codes(), limit)?,
            2 => {
                let codes = dynamic_codes(&mut bits)?;
                compressed(&mut bits, &mut out, &codes, limit)?;
            }
            _ => return Err(Error::Corrupt),
        }
        if out.len() > limit {
            return Err(Error::TooLarge);
        }
        if last {
            return Ok(out);
        }
    }
}

/// Reads bits from the lowest one up, as DEFLATE packs them.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    buffer: u64,
    count: u32,
}

impl Bits<'_> {
    fn take(&mut self, count: u32) -> Result<u32, Error> {
        while self.count < count {
            let byte = *self.data.get(self.at).ok_or(Error::Corrupt)?;
            self.buffer |= u64::from(byte) << self.count;
            self.at += 1;
            self.count += 8;
        }
        let value = (self.buffer & ((1 << count) - 1)) as u32;
        self.buffer >>= count;
        self.count -= count;
        Ok(value)
    }

    /// Drops the rest of the current byte.
    fn align(&mut self) {
        let rest = self.count % 8;
        self.buffer >>= rest;
        self.count -= rest;
    }
}

/// A block that is not compressed: its length, the length inverted, and bytes.
fn stored(bits: &mut Bits, out: &mut Vec<u8>) -> Result<(), Error> {
    bits.align();
    let length = bits.take(16)?;
    if length != !bits.take(16)? & 0xffff {
        return Err(Error::Corrupt);
    }
    for _ in 0..length {
        out.push(bits.take(8)? as u8);
    }
    Ok(())
}

/// A Huffman code, as the number of codes of each length and the symbols
/// sorted by code. Canonical codes are fully described by these.
struct Code {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Self, Error> {
        let mut counts = [0_u16; 16];
        lengths.iter().for_each(|&length| counts[usize::from(length)] += 1);
        counts[0] = 0;
        // A code may not have more codes of a length than there is room for.
        let mut left = 1_i32;
        for &count in &counts[1..] {
            left = left * 2 - i32::from(count);
            if left < 0 {
                return Err(Error::Corrupt);
            }
        }
        let mut offsets = [0_u16; 16];
        for length in 1..15 {
            offsets[length + 1] = offsets[length] + counts[length];
        }
        let mut symbols = vec![0; lengths.len()];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                let slot = &mut offsets[usize::from(length)];
                symbols[usize::from(*slot)] = symbol as u16;
                *slot += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    /// Reads one symbol, a bit at a time. Codes are read from the first bit
    /// on, and the first code of each length follows from the counts.
    fn read(&self, bits: &mut Bits) -> Result<u16, Error> {
        let (mut code, mut first, mut index) = (0_i32, 0_i32, 0_i32);
        for &count in &self.counts[1..] {
            code |= bits.take(1)? as i32;
            let count = i32::from(count);
            if code - first < count {
                return Ok(self.symbols[(index + code - first) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Error::Corrupt)
    }
}

/// Codes for literals and lengths, and for distances.
struct Codes {
    literal: Code,
    distance: Code,
}

fn fixed_codes() -> Codes {
    let mut lengths = [0_u8; 288];
    lengths[..144].fill(8);
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    lengths[280..].fill(8);
    let literal = Code::new(&lengths).expect("the fixed code is valid");
    let distance = Code::new(&[5; 30]).expect("the fixed code is valid");
    Codes { literal, distance }
}

/// Order in which the lengths of the code-length code are stored.
const LENGTH_ORDER: [usize; 19] =
    [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// Codes stored in the block itself, themselves stored with a Huffman code.
fn dynamic_codes(bits: &mut Bits) -> Result<Codes, Error> {
    let literals = bits.take(5)? as usize + 257;
    let distances = bits.take(5)? as usize + 1;
    let length_codes = bits.take(4)? as usize + 4;
    let mut lengths = [0_u8; 19];
    for &slot in &LENGTH_ORDER[..length_codes] {
        lengths[slot] = bits.take(3)? as u8;
    }
    let lengths_code = Code::new(&lengths)?;

    let mut lengths = Vec::with_capacity(literals + distances);
    while lengths.len() < literals + distances {
        let (value, repeat) = match lengths_code.read(bits)? {
            symbol @ 0..=15 => (symbol as u8, 1),
            16 => (*lengths.last().ok_or(Error::Corrupt)?, 3 + bits.take(2)?),
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            _ => return Err(Error::Corrupt),
        };
        lengths.extend(std::iter::repeat_n(value, repeat as usize));
    }
    if lengths.len() != literals + distances || lengths[256] == 0 {
        return Err(Error::Corrupt);
    }
    let literal = Code::new(&lengths[..literals])?;
    let distance = Code::new(&lengths[literals..])?;
    Ok(Codes { literal, distance })
}

/// Lengths 3 to 258 as symbol 257 onwards: the base and its extra bits.
const LENGTHS: [(u16, u8); 29] = [
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 1),
    (13, 1),
    (15, 1),
    (17, 1),
    (19, 2),
    (23, 2),
    (27, 2),
    (31, 2),
    (35, 3),
    (43, 3),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 4),
    (115, 4),
    (131, 5),
    (163, 5),
    (195, 5),
    (227, 5),
    (258, 0),
];

/// Distances 1 to 32768: the base and its extra bits.
const DISTANCES: [(u16, u8); 30] = [
    (1, 0),
    (2, 0),
    (3, 0),
    (4, 0),
    (5, 1),
    (7, 1),
    (9, 2),
    (13, 2),
    (17, 3),
    (25, 3),
    (33, 4),
    (49, 4),
    (65, 5),
    (97, 5),
    (129, 6),
    (193, 6),
    (257, 7),
    (385, 7),
    (513, 8),
    (769, 8),
    (1025, 9),
    (1537, 9),
    (2049, 10),
    (3073, 10),
    (4097, 11),
    (6145, 11),
    (8193, 12),
    (12289, 12),
    (16385, 13),
    (24577, 13),
];

fn compressed(
    bits: &mut Bits,
    out: &mut Vec<u8>,
    codes: &Codes,
    limit: usize,
) -> Result<(), Error> {
    loop {
        let symbol = codes.literal.read(bits)?;
        match symbol {
            0..=255 => out.push(symbol as u8),
            256 => return Ok(()),
            _ => {
                let &(base, extra) =
                    LENGTHS.get(usize::from(symbol - 257)).ok_or(Error::Corrupt)?;
                let length = usize::from(base) + bits.take(u32::from(extra))? as usize;
                let symbol = codes.distance.read(bits)?;
                let &(base, extra) = DISTANCES.get(usize::from(symbol)).ok_or(Error::Corrupt)?;
                let distance = usize::from(base) + bits.take(u32::from(extra))? as usize;
                if distance > out.len() {
                    return Err(Error::Corrupt);
                }
                // The copy may overlap itself, as in "repeat this byte", so it
                // has to go one byte at a time.
                let from = out.len() - distance;
                for index in 0..length {
                    out.push(out[from + index]);
                }
            }
        }
        if out.len() > limit {
            return Err(Error::TooLarge);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_fixed_and_dynamic_blocks() {
        // Made with Python's zlib.compress at levels 0 and 9.
        let stored = [
            0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x06, 0x2c,
            0x02, 0x15,
        ];
        assert_eq!(zlib(&stored, 100), Ok(b"hello".to_vec()));
        let fixed = [0x78, 0xda, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x07, 0x00, 0x06, 0x2c, 0x02, 0x15];
        assert_eq!(zlib(&fixed, 100), Ok(b"hello".to_vec()));
        // "abc" 100 times: three literals and back references that overlap.
        let repeated = [
            0x78, 0xda, 0x4b, 0x4c, 0x4a, 0x4e, 0x1c, 0x45, 0xc4, 0x21, 0x00, 0x88, 0x4d, 0x72,
            0xd9,
        ];
        assert_eq!(zlib(&repeated, 1000), Ok(b"abc".repeat(100)));
        assert_eq!(zlib(&repeated, 100), Err(Error::TooLarge));
        // Random letters, which get a code of their own in the block.
        let text = include_bytes!("testdata/text.z");
        assert_eq!(zlib(text, 10_000).as_deref(), Ok(&include_bytes!("testdata/text.txt")[..]));
    }

    #[test]
    fn broken_data_is_refused() {
        assert_eq!(zlib(&[0x78], 10), Err(Error::Corrupt));
        assert_eq!(zlib(&[0x78, 0x9d, 0x03, 0x00], 10), Err(Error::Corrupt));
        assert_eq!(zlib(&[0x78, 0x9c, 0xcb, 0x48], 10), Err(Error::Corrupt));
    }
}
