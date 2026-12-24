// SPDX-License-Identifier: GPL-3.0-or-later
//! Measures how fast the parser and grid take in output.
//! Run with `cargo run --release -p extilon-core --example throughput`.

use std::time::Instant;

use extilon_core::terminal::Terminal;

fn main() {
    let plain = "the quick brown fox jumps over the lazy dog\r\n".repeat(1000);
    let colour = "\x1b[1;38;2;200;100;50mhello\x1b[0m \x1b[32m漢字 é\x1b[m\r\n".repeat(1000);
    for (name, block) in [("plain", plain), ("colour", colour)] {
        let mut term = Terminal::new(50, 180, 10_000);
        let start = Instant::now();
        let mut bytes = 0;
        while start.elapsed().as_secs_f64() < 1.0 {
            term.feed(block.as_bytes());
            bytes += block.len();
        }
        let rate = bytes as f64 / start.elapsed().as_secs_f64() / 1e6;
        println!("{name}: {rate:.0} MB/s");
    }
}
