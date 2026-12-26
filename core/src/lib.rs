// SPDX-License-Identifier: GPL-3.0-or-later
//! The terminal itself, without any user interface.
//!
//! Bytes from the shell go in through [`terminal::Terminal::feed`]. The
//! [`parser`] splits them into text and escape sequences, and the [`terminal`]
//! module applies those to a [`grid`] of cells, which the renderer then draws.
//! Keys, mouse events and pastes go the other way: the [`input`] module turns
//! them into the bytes that programs expect.

pub mod cell;
pub mod color;
pub mod grid;
pub mod image;
pub mod input;
pub mod parser;
pub mod selection;
pub mod terminal;
