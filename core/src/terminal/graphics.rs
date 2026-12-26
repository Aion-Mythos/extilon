// SPDX-License-Identifier: GPL-3.0-or-later
//! Pictures from programs: the Kitty graphics protocol (`APC G`) and Sixel
//! (`DCS q`).
//!
//! Both end up the same way: the picture goes into [`Images`] and the cells it
//! covers get a [`PictureTile`] each. See the `image` module for why.
//!
//! Of Kitty's protocol, the parts that programs such as yazi, timg and
//! `kitty +kitten icat` need are here: sending a picture directly, in pieces,
//! as RGB, RGBA or PNG, with or without zlib; showing it, also a part of it
//! and scaled to a number of cells; deleting it; and the query that programs
//! send to find out whether the protocol works. Animation, files, shared
//! memory and Unicode placeholders are not.
//!
//! [`Images`]: crate::image::Images

use super::{Terminal, osc::decode_base64};
use crate::cell::Cell;
use crate::image::{MAX_PIXELS, Picture, PictureTile, inflate, png, sixel};

/// Most base64 text that the pieces of one picture may add up to.
const MAX_PAYLOAD: usize = 96 << 20;

/// Cell size to assume when the window has not said, as before the first
/// resize.
const FALLBACK_CELL: (u32, u32) = (10, 20);

/// The keys of a Kitty command, `a=T,f=100,...`, with the protocol's defaults.
#[derive(Debug, Clone, Default)]
pub(super) struct Command {
    action: u8,
    quiet: u32,
    format: u32,
    medium: u8,
    compressed: bool,
    width: u32,
    height: u32,
    id: u32,
    number: u32,
    placement: u32,
    more: bool,
    source: [u32; 4],
    cols: u32,
    rows: u32,
    keep_cursor: bool,
    delete: u8,
    /// Cell position for deleting by place, 1-based as in the protocol.
    at: (u32, u32),
}

impl Command {
    fn parse(control: &[u8]) -> Self {
        let mut command =
            Self { action: b't', format: 32, medium: b'd', delete: b'a', ..Self::default() };
        for pair in control.split(|&byte| byte == b',') {
            let Some((&key, value)) = pair.split_first() else { continue };
            let Some(value) = value.strip_prefix(b"=") else { continue };
            let number = || std::str::from_utf8(value).ok().and_then(|v| v.parse::<u32>().ok());
            let letter = value.first().copied().unwrap_or(0);
            match key {
                b'a' => command.action = letter,
                b'q' => command.quiet = number().unwrap_or(0),
                b'f' => command.format = number().unwrap_or(32),
                b't' => command.medium = letter,
                b'o' => command.compressed = letter == b'z',
                b's' => command.width = number().unwrap_or(0),
                b'v' => command.height = number().unwrap_or(0),
                b'i' => command.id = number().unwrap_or(0),
                b'I' => command.number = number().unwrap_or(0),
                b'p' => command.placement = number().unwrap_or(0),
                b'm' => command.more = letter == b'1',
                b'x' => command.source[0] = number().unwrap_or(0),
                b'y' => command.source[1] = number().unwrap_or(0),
                b'w' => command.source[2] = number().unwrap_or(0),
                b'h' => command.source[3] = number().unwrap_or(0),
                b'c' => command.cols = number().unwrap_or(0),
                b'r' => command.rows = number().unwrap_or(0),
                b'C' => command.keep_cursor = letter == b'1',
                b'd' => command.delete = letter,
                // `x` and `y` also name the cell for `d=p`.
                _ => {}
            }
        }
        if matches!(command.delete.to_ascii_lowercase(), b'p' | b'x' | b'y') {
            command.at = (command.source[0], command.source[1]);
        }
        command
    }
}

/// A picture whose pieces are still arriving.
#[derive(Debug, Default)]
pub(super) struct Pending {
    command: Command,
    payload: Vec<u8>,
}

impl Terminal {
    /// `APC G control ; payload`.
    pub(super) fn kitty_graphics(&mut self, data: &[u8]) {
        let (control, payload) = match data.iter().position(|&byte| byte == b';') {
            Some(at) => (&data[..at], &data[at + 1..]),
            None => (data, &b""[..]),
        };
        let mut command = Command::parse(control);
        // Later pieces only carry `m` (and perhaps `q`); the rest comes from
        // the first.
        if let Some(mut pending) = self.graphics_pending.take() {
            if pending.payload.len() + payload.len() > MAX_PAYLOAD {
                let first = pending.command;
                self.graphics_reply(&first, Err("EFBIG:too much data"));
                return;
            }
            pending.payload.extend_from_slice(payload);
            if command.more {
                self.graphics_pending = Some(pending);
                return;
            }
            command = pending.command;
            let result = self.graphics_run(&command, &pending.payload);
            self.graphics_reply(&command, result);
            return;
        }
        if command.more && matches!(command.action, b't' | b'T' | b'q') {
            self.graphics_pending = Some(Pending { command, payload: payload.to_vec() });
            return;
        }
        let result = self.graphics_run(&command, payload);
        self.graphics_reply(&command, result);
    }

    fn graphics_run(&mut self, command: &Command, payload: &[u8]) -> Result<(), &'static str> {
        match command.action {
            b't' | b'T' | b'q' => {
                let picture = self.graphics_decode(command, payload)?;
                if command.action == b'q' {
                    return Ok(());
                }
                let id =
                    if command.id != 0 { command.id } else { self.free_image_id(command.number) };
                if id == 0 {
                    // Kitty keeps such pictures, but nothing could name them.
                    return Err("EINVAL:no image id");
                }
                let key = self.images.add(picture, id);
                if command.action == b'T' {
                    self.place_picture(key, id, command);
                }
                Ok(())
            }
            b'p' => {
                let id =
                    if command.id != 0 { command.id } else { self.id_of_number(command.number) };
                let key = self.images.key_of(id).ok_or("ENOENT:no such image")?;
                self.place_picture(key, id, command);
                Ok(())
            }
            b'd' => {
                self.delete_pictures(command);
                Ok(())
            }
            _ => Err("EINVAL:unsupported action"),
        }
    }

    /// Turns the payload into pixels.
    fn graphics_decode(&self, command: &Command, payload: &[u8]) -> Result<Picture, &'static str> {
        if command.medium != b'd' {
            // Files and shared memory are on the computer of the program, which
            // over ssh is not this one. Programs then send the data itself.
            return Err("EINVAL:only direct transmission is supported");
        }
        let data = decode_base64(payload).ok_or("EINVAL:bad base64")?;
        let limit = MAX_PIXELS * 4;
        let data = if command.compressed {
            inflate::zlib(&data, limit).map_err(|_| "EINVAL:bad zlib data")?
        } else {
            data
        };
        match command.format {
            24 | 32 => {
                Picture::from_raw(&data, command.width, command.height, command.format == 32)
                    .ok_or("EINVAL:size and data do not match")
            }
            100 => png::decode(&data).map_err(|error| match error {
                png::Error::TooLarge => "EFBIG:picture too large",
                png::Error::Unsupported => "EINVAL:interlaced PNG",
                png::Error::Corrupt => "EBADPNG:broken PNG",
            }),
            _ => Err("EINVAL:unknown format"),
        }
    }

    /// `I=n` asks for a new id, which the reply then names.
    fn free_image_id(&mut self, number: u32) -> u32 {
        if number == 0 {
            return 0;
        }
        self.next_image_id = self.next_image_id.wrapping_add(1).max(1 << 24);
        let id = self.next_image_id;
        self.image_numbers.insert(number, id);
        id
    }

    fn id_of_number(&self, number: u32) -> u32 {
        self.image_numbers.get(&number).copied().unwrap_or(0)
    }

    /// Puts a picture into the cells from the cursor on.
    fn place_picture(&mut self, key: u64, image_id: u32, command: &Command) {
        let Some(picture) = self.images.get(key).cloned() else { return };
        let (pw, ph) = (picture.width, picture.height);
        let [x, y, w, h] = command.source;
        let (x, y) = (x.min(pw - 1), y.min(ph - 1));
        let (w, h) = (
            if w == 0 { pw - x } else { w.min(pw - x) },
            if h == 0 { ph - y } else { h.min(ph - y) },
        );
        let (cw, ch) = self.cell_pixels();

        // Without a size in cells, the picture keeps its own size, and the
        // last row and column of cells are only partly covered.
        let (cols, rows, scaled) = match (command.cols, command.rows) {
            (0, 0) => (w.div_ceil(cw), h.div_ceil(ch), false),
            (0, rows) => (
                (u64::from(w) * u64::from(rows * ch)).div_ceil(u64::from(h) * u64::from(cw)) as u32,
                rows,
                true,
            ),
            (cols, 0) => (
                cols,
                (u64::from(h) * u64::from(cols * cw)).div_ceil(u64::from(w) * u64::from(ch)) as u32,
                true,
            ),
            (cols, rows) => (cols, rows, true),
        };
        let (cols, rows) = (cols.clamp(1, 1000), rows.clamp(1, 1000));
        let tile = |col: u32, row: u32| {
            let source = if scaled {
                // Like the cells of a scaled picture: each gets an even share.
                let (left, top) = (w * col / cols, h * row / rows);
                let (right, bottom) = (w * (col + 1) / cols, h * (row + 1) / rows);
                [x + left, y + top, (right - left).max(1), (bottom - top).max(1)]
            } else {
                [x + col * cw, y + row * ch, cw, ch]
            };
            PictureTile { key, source, image_id, placement_id: command.placement }
        };
        self.put_tiles(cols, rows, !command.keep_cursor, tile);
        if !command.keep_cursor {
            // Kitty leaves the cursor after the last column, on the last row.
            let at = self.cursor();
            self.move_to_col(at.col + cols as usize);
        }
    }

    /// Writes `rows` × `cols` tiles from the cursor. With `scroll`, the screen
    /// scrolls to make room below, and the cursor ends on the last row; else
    /// rows past the bottom are cut off.
    fn put_tiles(
        &mut self,
        cols: u32,
        rows: u32,
        scroll: bool,
        tile: impl Fn(u32, u32) -> PictureTile,
    ) {
        let start = self.cursor();
        let screen_cols = self.cols();
        for row in 0..rows {
            if row > 0 {
                if scroll {
                    self.line_feed();
                } else if start.row + row as usize >= self.rows() {
                    break;
                }
            }
            let target = if scroll { self.cursor().row } else { start.row + row as usize };
            let grid = &mut self.screen_mut().grid;
            let cells = &mut grid.row_mut(target).cells;
            for col in 0..cols {
                let at = start.col + col as usize;
                if at >= screen_cols {
                    break;
                }
                let mut cell = Cell::default();
                cell.extra_mut().picture = Some(tile(col, row));
                cells[at] = cell;
            }
        }
        let row = if scroll { self.cursor().row } else { start.row };
        self.move_to(row, start.col);
    }

    fn cell_pixels(&self) -> (u32, u32) {
        match self.cell_size {
            (0, _) | (_, 0) => FALLBACK_CELL,
            (w, h) => (u32::from(w), u32::from(h)),
        }
    }

    /// `a=d`. Lower-case targets keep the picture, upper-case ones also forget
    /// it, so it cannot be shown again.
    fn delete_pictures(&mut self, command: &Command) {
        let free = command.delete.is_ascii_uppercase();
        let cursor = self.cursor();
        let id = if command.id != 0 { command.id } else { self.id_of_number(command.number) };
        let matches = |tile: &PictureTile, row: usize, col: usize| match command
            .delete
            .to_ascii_lowercase()
        {
            b'a' => true,
            b'i' | b'n' => {
                id != 0
                    && tile.image_id == id
                    && (command.placement == 0 || tile.placement_id == command.placement)
            }
            b'c' => (row, col) == (cursor.row, cursor.col),
            b'p' => (row + 1, col + 1) == (command.at.1 as usize, command.at.0 as usize),
            b'x' => col + 1 == command.at.0 as usize,
            b'y' => row + 1 == command.at.1 as usize,
            _ => false,
        };
        let rows = self.rows();
        let grid = &mut self.screen_mut().grid;
        for row in 0..rows {
            for (col, cell) in grid.row_mut(row).cells.iter_mut().enumerate() {
                let hit = cell
                    .extra
                    .as_ref()
                    .and_then(|extra| extra.picture)
                    .is_some_and(|tile| matches(&tile, row, col));
                if hit {
                    *cell = Cell::default();
                }
            }
        }
        if free {
            match command.delete {
                b'A' => self.images.clear(),
                b'I' | b'N' => self.images.remove_id(id),
                _ => {}
            }
        }
    }

    /// Answers like Kitty: only if the picture has an id, and not at all with
    /// `q=2`, or for success with `q=1`.
    fn graphics_reply(&mut self, command: &Command, result: Result<(), &str>) {
        if command.id == 0 && command.number == 0 {
            return;
        }
        let message = match result {
            Ok(()) if command.quiet >= 1 => return,
            Err(_) if command.quiet >= 2 => return,
            Ok(()) => "OK",
            Err(error) => error,
        };
        let mut keys = format!(
            "i={}",
            if command.id != 0 { command.id } else { self.id_of_number(command.number) }
        );
        if command.number != 0 {
            keys.push_str(&format!(",I={}", command.number));
        }
        if command.placement != 0 {
            keys.push_str(&format!(",p={}", command.placement));
        }
        self.reply(&format!("\x1b_G{keys};{message}\x1b\\"));
    }

    /// `DCS q`: a Sixel picture at the cursor. The cursor ends below the
    /// picture, in the column where it started, as on the VT340.
    pub(super) fn sixel(&mut self, data: &[u8]) {
        let Some(picture) = sixel::decode(data) else { return };
        let (cw, ch) = self.cell_pixels();
        let (cols, rows) = (picture.width.div_ceil(cw), picture.height.div_ceil(ch));
        let key = self.images.add(picture, 0);
        let tile = |col: u32, row: u32| PictureTile {
            key,
            source: [col * cw, row * ch, cw, ch],
            image_id: 0,
            placement_id: 0,
        };
        self.put_tiles(cols, rows, true, tile);
        self.line_feed();
    }

    /// The pictures that this terminal keeps.
    pub fn images(&self) -> &crate::image::Images {
        &self.images
    }
}
