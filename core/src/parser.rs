// SPDX-License-Identifier: GPL-3.0-or-later
//! Splits the byte stream from the shell into text and escape sequences.
//!
//! This is Paul Williams' state machine for DEC terminals, described at
//! <https://vt100.net/emu/dec_ansi_parser>. State names match his diagram, so
//! the two can be read side by side. There are three deliberate differences:
//!
//! - Text is UTF-8. Bytes 0x80 and up therefore never act as 8-bit control
//!   codes, because they are parts of characters.
//! - BEL also ends an OSC string, because xterm allows it and shells use it.
//! - DCS strings are collected and delivered whole instead of byte by byte.
//!
//! The parser knows the *shape* of sequences and nothing about their meaning.
//! Meaning lives in the [`Handler`].

/// Most parameters a sequence can have. Later ones are dropped.
const MAX_PARAMS: usize = 32;
/// Real sequences use at most two intermediate bytes. A longer one is ignored.
const MAX_INTERMEDIATES: usize = 3;
/// Cap for OSC and DCS strings, so that a stray opener in binary output cannot
/// eat all memory. It is large enough for a clipboard write (OSC 52).
const MAX_STRING: usize = 1 << 20;

const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const DEL: u8 = 0x7f;

/// Receives what the parser recognises.
pub trait Handler {
    /// Printable text, with no control characters in it.
    fn print(&mut self, text: &str);
    /// A C0 control character such as newline or backspace.
    fn execute(&mut self, control: u8);
    /// `ESC intermediates final`, for example `ESC ( 0`.
    fn esc(&mut self, intermediates: &[u8], last: u8);
    /// `CSI params intermediates final`. A private marker such as `?` comes
    /// first in `intermediates`, so `CSI ? 25 h` arrives as `(b"?", b'h')`.
    fn csi(&mut self, params: &Params, intermediates: &[u8], last: u8);
    /// `OSC data`, together with the terminator the program used, because
    /// replies should end the same way.
    fn osc(&mut self, data: &[u8], terminator: &'static str);
    /// `DCS params intermediates final data`.
    fn dcs(&mut self, params: &Params, intermediates: &[u8], last: u8, data: &[u8]);
}

/// The numbers in a CSI or DCS sequence.
///
/// Semicolons separate parameters. Colons separate *sub*-parameters, as in
/// `4:3` for a curly underline.
#[derive(Debug, Clone, Default)]
pub struct Params {
    values: [u16; MAX_PARAMS],
    len: usize,
    /// Bit `i` is set when value `i` was joined to the previous one by a colon.
    joined: u32,
}

impl Params {
    /// Number of values, counting sub-parameters.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the sequence had no parameters at all.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Value `index`, or 0 when it is missing. Zero and "not given" mean the
    /// same thing in nearly every sequence.
    pub fn get(&self, index: usize) -> u16 {
        self.values[..self.len].get(index).copied().unwrap_or(0)
    }

    /// Value `index`, with a missing or zero value replaced by 1. Movement
    /// commands count this way.
    pub fn count(&self, index: usize) -> usize {
        usize::from(self.get(index).max(1))
    }

    /// The parameters, each as a slice of itself and its sub-parameters.
    pub fn groups(&self) -> impl Iterator<Item = &[u16]> {
        let mut start = 0;
        std::iter::from_fn(move || {
            if start >= self.len {
                return None;
            }
            let end = (start + 1..self.len)
                .find(|i| self.joined & (1 << i) == 0)
                .unwrap_or(self.len);
            let group = &self.values[start..end];
            start = end;
            Some(group)
        })
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn push_digit(&mut self, digit: u8) {
        if self.len == 0 {
            self.len = 1;
        }
        let value = &mut self.values[self.len - 1];
        *value = value
            .saturating_mul(10)
            .saturating_add(u16::from(digit - b'0'));
    }

    /// Starts the next value. Returns false when there is no room left.
    fn next(&mut self, joined: bool) -> bool {
        // A separator with nothing before it means the first value was empty.
        self.len = self.len.max(1);
        if self.len == MAX_PARAMS {
            return false;
        }
        if joined {
            self.joined |= 1 << self.len;
        }
        self.len += 1;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    DcsIgnore,
    OscString,
    SosPmApcString,
}

/// The state machine. Input can be split at any byte.
#[derive(Debug, Default)]
pub struct Parser {
    state: State,
    params: Params,
    /// Set once the parameters overflowed, so that later digits are dropped.
    params_full: bool,
    intermediates: Vec<u8>,
    /// Data of the OSC or DCS string being read.
    string: Vec<u8>,
    /// Final byte of the DCS header, kept until its string ends.
    dcs_final: u8,
    /// Start of a UTF-8 character that was cut off by the end of the input.
    partial: Vec<u8>,
}

impl Parser {
    /// Parses `bytes`, calling `handler` for everything that is complete.
    pub fn advance(&mut self, handler: &mut impl Handler, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some(&byte) = rest.first() {
            if self.state == State::Ground && !is_control(byte) {
                let end = rest
                    .iter()
                    .position(|b| is_control(*b))
                    .unwrap_or(rest.len());
                self.print(handler, &rest[..end]);
                rest = &rest[end..];
            } else {
                self.flush_partial(handler);
                self.step(handler, byte);
                rest = &rest[1..];
            }
        }
    }

    /// Decodes a run of text and prints it, one U+FFFD per invalid sequence.
    fn print(&mut self, handler: &mut impl Handler, run: &[u8]) {
        let joined;
        let mut run = run;
        if !self.partial.is_empty() {
            // Rare: a read ended in the middle of a character.
            joined = [std::mem::take(&mut self.partial), run.to_vec()].concat();
            run = &joined;
        }
        for chunk in run.utf8_chunks() {
            if !chunk.valid().is_empty() {
                handler.print(chunk.valid());
            }
            let invalid = chunk.invalid();
            if invalid.is_empty() {
                continue;
            }
            let at_end = std::ptr::eq(invalid.as_ptr_range().end, run.as_ptr_range().end);
            if at_end && is_cut_off(invalid) {
                self.partial = invalid.to_vec();
            } else {
                handler.print("\u{fffd}");
            }
        }
    }

    /// A control character arrived in the middle of a UTF-8 character.
    fn flush_partial(&mut self, handler: &mut impl Handler) {
        if !self.partial.is_empty() {
            self.partial.clear();
            handler.print("\u{fffd}");
        }
    }

    fn step(&mut self, handler: &mut impl Handler, byte: u8) {
        // The "anywhere" transitions of the diagram.
        match byte {
            CAN | SUB => {
                // These cancel a sequence, so the string is dropped unread.
                self.state = State::Ground;
                handler.execute(byte);
                return;
            }
            ESC => {
                self.end_string(handler, "\x1b\\");
                self.clear();
                self.state = State::Escape;
                return;
            }
            _ => {}
        }
        match self.state {
            State::Ground => self.ground(handler, byte),
            State::Escape => self.escape(handler, byte),
            State::EscapeIntermediate => self.escape_intermediate(handler, byte),
            State::CsiEntry | State::CsiParam => self.csi_param(handler, byte),
            State::CsiIntermediate => self.csi_intermediate(handler, byte),
            State::CsiIgnore => self.csi_ignore(handler, byte),
            State::DcsEntry | State::DcsParam => self.dcs_param(byte),
            State::DcsIntermediate => self.dcs_intermediate(byte),
            State::DcsPassthrough => self.collect_string(byte),
            State::OscString => self.osc_string(handler, byte),
            // Only the "anywhere" transitions lead out of these.
            State::DcsIgnore | State::SosPmApcString => {}
        }
    }

    fn clear(&mut self) {
        self.params.clear();
        self.params_full = false;
        self.intermediates.clear();
        self.string.clear();
    }

    /// Delivers the string that ESC or BEL has just ended, if we are in one.
    fn end_string(&mut self, handler: &mut impl Handler, terminator: &'static str) {
        match self.state {
            State::OscString => handler.osc(&self.string, terminator),
            State::DcsPassthrough => {
                handler.dcs(
                    &self.params,
                    &self.intermediates,
                    self.dcs_final,
                    &self.string,
                );
            }
            _ => {}
        }
        self.state = State::Ground;
    }

    fn ground(&mut self, handler: &mut impl Handler, byte: u8) {
        if byte != DEL {
            handler.execute(byte);
        }
    }

    fn escape(&mut self, handler: &mut impl Handler, byte: u8) {
        self.state = match byte {
            0x00..=0x1f => {
                handler.execute(byte);
                return;
            }
            DEL.. => return,
            0x20..=0x2f => {
                self.intermediates.push(byte);
                State::EscapeIntermediate
            }
            b'[' => State::CsiEntry,
            b']' => State::OscString,
            b'P' => State::DcsEntry,
            b'X' | b'^' | b'_' => State::SosPmApcString,
            _ => {
                handler.esc(&[], byte);
                State::Ground
            }
        };
    }

    fn escape_intermediate(&mut self, handler: &mut impl Handler, byte: u8) {
        match byte {
            0x00..=0x1f => handler.execute(byte),
            0x20..=0x2f => self.collect(byte),
            0x30..=0x7e => {
                if self.intermediates.len() <= MAX_INTERMEDIATES {
                    handler.esc(&self.intermediates, byte);
                }
                self.state = State::Ground;
            }
            _ => {}
        }
    }

    fn csi_param(&mut self, handler: &mut impl Handler, byte: u8) {
        match byte {
            0x00..=0x1f => handler.execute(byte),
            b'0'..=b';' => {
                self.param(byte);
                self.state = State::CsiParam;
            }
            // A private marker is only valid as the very first byte.
            b'<'..=b'?' if self.state == State::CsiEntry => {
                self.collect(byte);
                self.state = State::CsiParam;
            }
            b'<'..=b'?' => self.state = State::CsiIgnore,
            _ => self.csi_intermediate(handler, byte),
        }
    }

    fn csi_intermediate(&mut self, handler: &mut impl Handler, byte: u8) {
        match byte {
            0x00..=0x1f => handler.execute(byte),
            0x20..=0x2f => {
                self.collect(byte);
                self.state = State::CsiIntermediate;
            }
            0x30..=0x3f => self.state = State::CsiIgnore,
            0x40..=0x7e => {
                if self.intermediates.len() <= MAX_INTERMEDIATES {
                    handler.csi(&self.params, &self.intermediates, byte);
                }
                self.state = State::Ground;
            }
            _ => {}
        }
    }

    fn csi_ignore(&mut self, handler: &mut impl Handler, byte: u8) {
        match byte {
            0x00..=0x1f => handler.execute(byte),
            0x40..=0x7e => self.state = State::Ground,
            _ => {}
        }
    }

    fn dcs_param(&mut self, byte: u8) {
        match byte {
            b'0'..=b';' => {
                self.param(byte);
                self.state = State::DcsParam;
            }
            b'<'..=b'?' if self.state == State::DcsEntry => {
                self.collect(byte);
                self.state = State::DcsParam;
            }
            b'<'..=b'?' => self.state = State::DcsIgnore,
            _ => self.dcs_intermediate(byte),
        }
    }

    fn dcs_intermediate(&mut self, byte: u8) {
        match byte {
            0x20..=0x2f => {
                self.collect(byte);
                self.state = State::DcsIntermediate;
            }
            0x30..=0x3f => self.state = State::DcsIgnore,
            0x40..=0x7e => {
                self.dcs_final = byte;
                self.state = State::DcsPassthrough;
            }
            _ => {}
        }
    }

    fn osc_string(&mut self, handler: &mut impl Handler, byte: u8) {
        match byte {
            BEL => self.end_string(handler, "\x07"),
            0x00..=0x1f => {}
            _ => self.collect_string(byte),
        }
    }

    fn collect_string(&mut self, byte: u8) {
        if self.string.len() < MAX_STRING {
            self.string.push(byte);
        }
    }

    fn collect(&mut self, byte: u8) {
        // One more than allowed is stored, which marks the sequence as too long.
        if self.intermediates.len() <= MAX_INTERMEDIATES {
            self.intermediates.push(byte);
        }
    }

    fn param(&mut self, byte: u8) {
        if self.params_full {
            return;
        }
        match byte {
            b':' | b';' => self.params_full = !self.params.next(byte == b':'),
            _ => self.params.push_digit(byte),
        }
    }
}

fn is_control(byte: u8) -> bool {
    byte < 0x20 || byte == DEL
}

/// Whether `bytes` is the start of a valid character that needs more bytes.
fn is_cut_off(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_err_and(|e| e.error_len().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes every call down as one readable line.
    #[derive(Default)]
    struct Log(Vec<String>);

    fn show(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).into_owned()
    }

    fn show_params(params: &Params) -> String {
        let join = |group: &[u16]| {
            group
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(":")
        };
        params.groups().map(join).collect::<Vec<_>>().join(";")
    }

    impl Handler for Log {
        fn print(&mut self, text: &str) {
            // Runs may be split anywhere, so neighbours are merged.
            match self.0.last_mut().filter(|last| last.starts_with("print ")) {
                Some(last) => last.push_str(text),
                None => self.0.push(format!("print {text}")),
            }
        }
        fn execute(&mut self, control: u8) {
            self.0.push(format!("execute {control:02x}"));
        }
        fn esc(&mut self, intermediates: &[u8], last: u8) {
            self.0
                .push(format!("esc {}{}", show(intermediates), last as char));
        }
        fn csi(&mut self, params: &Params, intermediates: &[u8], last: u8) {
            let (params, inter) = (show_params(params), show(intermediates));
            self.0
                .push(format!("csi [{params}] {inter}{}", last as char));
        }
        fn osc(&mut self, data: &[u8], terminator: &'static str) {
            self.0.push(format!("osc {} {terminator:?}", show(data)));
        }
        fn dcs(&mut self, params: &Params, intermediates: &[u8], last: u8, data: &[u8]) {
            let (params, inter) = (show_params(params), show(intermediates));
            self.0.push(format!(
                "dcs [{params}] {inter}{} {}",
                last as char,
                show(data)
            ));
        }
    }

    /// Parses `input` whole and also byte by byte, which must agree.
    fn parse(input: &[u8]) -> Vec<String> {
        let mut whole = Log::default();
        Parser::default().advance(&mut whole, input);

        let mut split = Log::default();
        let mut parser = Parser::default();
        for byte in input {
            parser.advance(&mut split, std::slice::from_ref(byte));
        }
        assert_eq!(whole.0, split.0, "splitting the input changed the result");
        whole.0
    }

    #[test]
    fn text_and_controls() {
        assert_eq!(
            parse(b"hi\r\nyou"),
            ["print hi", "execute 0d", "execute 0a", "print you"]
        );
    }

    #[test]
    fn del_is_ignored_in_text() {
        assert_eq!(parse(b"a\x7fb"), ["print ab"]);
    }

    #[test]
    fn utf8_survives_being_split() {
        assert_eq!(parse("é漢🦀".as_bytes()), ["print é漢🦀"]);
    }

    #[test]
    fn invalid_utf8_becomes_replacement_characters() {
        assert_eq!(parse(b"a\xffb"), ["print a\u{fffd}b"]);
        assert_eq!(parse(b"\xe6\xbc\r"), ["print \u{fffd}", "execute 0d"]);
        assert_eq!(parse(b"\xe6\xbcx"), ["print \u{fffd}x"]);
    }

    #[test]
    fn escape_sequences() {
        assert_eq!(parse(b"\x1b7\x1b(0\x1b#8"), ["esc 7", "esc (0", "esc #8"]);
    }

    #[test]
    fn csi_parameters() {
        assert_eq!(parse(b"\x1b[m"), ["csi [] m"]);
        assert_eq!(parse(b"\x1b[1;31m"), ["csi [1;31] m"]);
        assert_eq!(parse(b"\x1b[;5H"), ["csi [0;5] H"]);
        assert_eq!(
            parse(b"\x1b[4:3;58:2::1:2:3m"),
            ["csi [4:3;58:2:0:1:2:3] m"]
        );
        assert_eq!(parse(b"\x1b[99999999m"), ["csi [65535] m"]);
    }

    #[test]
    fn csi_markers_and_intermediates() {
        assert_eq!(parse(b"\x1b[?25h"), ["csi [25] ?h"]);
        assert_eq!(parse(b"\x1b[?2026$p"), ["csi [2026] ?$p"]);
        assert_eq!(parse(b"\x1b[4 q"), ["csi [4]  q"]);
        assert_eq!(parse(b"\x1b[>1u"), ["csi [1] >u"]);
    }

    #[test]
    fn controls_inside_a_csi_run_immediately() {
        assert_eq!(parse(b"\x1b[2\x08C"), ["execute 08", "csi [2] C"]);
    }

    #[test]
    fn malformed_csi_is_swallowed() {
        assert_eq!(parse(b"\x1b[1?5hx"), ["print x"]);
        assert_eq!(parse(b"\x1b[ 1hx"), ["print x"]);
        assert_eq!(parse(b"\x1b[!!!!!px"), ["print x"]);
    }

    #[test]
    fn too_many_parameters_keep_the_first_ones() {
        let input = format!("\x1b[{}m", "1;".repeat(40));
        let expected = format!("csi [{}] m", ["1"; MAX_PARAMS].join(";"));
        assert_eq!(parse(input.as_bytes()), [expected]);
    }

    #[test]
    fn cancel_and_escape_abort_a_sequence() {
        assert_eq!(parse(b"\x1b[12\x18m"), ["execute 18", "print m"]);
        assert_eq!(parse(b"\x1b[12\x1b[3m"), ["csi [3] m"]);
        assert_eq!(parse(b"\x1b]0;x\x1ay"), ["execute 1a", "print y"]);
    }

    #[test]
    fn osc_ends_with_bel_or_st() {
        assert_eq!(parse(b"\x1b]0;hi\x07"), [r#"osc 0;hi "\u{7}""#]);
        assert_eq!(
            parse(b"\x1b]0;h\xc3\xa9\x1b\\"),
            [r#"osc 0;hé "\u{1b}\\""#, "esc \\"]
        );
    }

    #[test]
    fn dcs_is_delivered_whole() {
        assert_eq!(parse(b"\x1bP1$qm\x1b\\"), ["dcs [1] $q m", "esc \\"]);
        assert_eq!(parse(b"\x1bP+q544e\x1b\\"), ["dcs [] +q 544e", "esc \\"]);
        assert_eq!(parse(b"\x1bP1?q\x1b\\"), ["esc \\"]);
    }

    #[test]
    fn sos_pm_and_apc_strings_are_ignored() {
        for opener in ["\x1bX", "\x1b^", "\x1b_"] {
            assert_eq!(
                parse(format!("{opener}junk\x1b\\ok").as_bytes()),
                ["esc \\", "print ok"]
            );
        }
    }

    #[test]
    fn endless_strings_are_capped() {
        let mut parser = Parser::default();
        let mut log = Log::default();
        parser.advance(&mut log, b"\x1b]52;c;");
        parser.advance(&mut log, &vec![b'A'; MAX_STRING + 100]);
        assert_eq!(parser.string.len(), MAX_STRING);
    }

    #[test]
    fn random_bytes_never_panic() {
        // A small xorshift generator keeps the test free of dependencies.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut parser = Parser::default();
        let mut log = Log::default();
        for _ in 0..200_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            // Mostly ASCII, so that sequences actually form.
            let byte = if seed & 0x700 == 0 {
                seed as u8
            } else {
                (seed as u8) & 0x7f
            };
            parser.advance(&mut log, &[if seed & 0x3800 == 0 { ESC } else { byte }]);
        }
        assert!(!log.0.is_empty());
    }
}
