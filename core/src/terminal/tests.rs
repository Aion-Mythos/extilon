// SPDX-License-Identifier: GPL-3.0-or-later
//! One test per group of escape sequences, in the order of `dispatch.rs`.

use super::*;
use crate::cell::Underline;
use crate::color::Rgb;

fn term(rows: usize, cols: usize) -> Terminal {
    Terminal::new(rows, cols, 100)
}

/// A 4x8 terminal after `input`.
fn after(input: &str) -> Terminal {
    let mut term = term(4, 8);
    term.feed(input.as_bytes());
    term
}

fn text(row: &Row) -> String {
    let mut out = String::new();
    row.cells.iter().for_each(|cell| cell.push_text(&mut out));
    out.trim_end().to_owned()
}

fn screen(term: &Terminal) -> Vec<String> {
    (0..term.rows()).map(|row| text(term.grid().row(row))).collect()
}

/// Everything on the screen as one string, with rows separated by `|`.
fn shown(input: &str) -> String {
    screen(&after(input)).join("|")
}

fn at(input: &str) -> (usize, usize) {
    let cursor = after(input).cursor();
    (cursor.row, cursor.col)
}

fn reply(input: &str) -> String {
    String::from_utf8(after(input).take_replies()).expect("UTF-8")
}

/// The style of the first cell after `sgr` and one letter.
fn styled(sgr: &str) -> Cell {
    after(&format!("\x1b[{sgr}mx")).grid().row(0).cell(0).clone()
}

const ABCD: &str = "a\r\nb\r\nc\r\nd";

// --- Printing ---------------------------------------------------------------

#[test]
fn text_wraps_only_when_more_follows() {
    assert_eq!(at("12345678"), (0, 7));
    assert_eq!(at("123456789"), (1, 1));
    let term = after("123456789");
    assert!(term.grid().row(0).wrapped);
    assert!(!term.grid().row(1).wrapped);
}

#[test]
fn cursor_movement_cancels_the_pending_wrap() {
    assert_eq!(shown("12345678\rx"), "x2345678|||");
    assert_eq!(shown("12345678\x08x"), "123456x8|||");
}

#[test]
fn wide_characters_take_two_cells() {
    let term = after("漢a");
    assert!(term.grid().row(0).cell(0).flags.contains(Flags::WIDE));
    assert!(term.grid().row(0).cell(1).flags.contains(Flags::WIDE_SPACER));
    assert_eq!(term.grid().row(0).cell(2).ch, 'a');
    assert_eq!(shown("1234567漢"), "1234567|漢||");
}

#[test]
fn overwriting_half_a_wide_character_clears_the_rest() {
    assert_eq!(shown("漢\rx"), "x|||");
    assert_eq!(shown("漢\x1b[2Gx"), " x|||");
    assert_eq!(shown("a漢b\x1b[2G\x1b[P"), "a b|||");
    assert_eq!(shown("a漢b\x1b[3G\x1b[@"), "a   b|||");
    assert_eq!(shown("a漢b\x1b[3G\x1b[K"), "a|||");
}

#[test]
fn combining_marks_join_the_previous_character() {
    assert_eq!(shown("e\u{301}x"), "e\u{301}x|||");
    assert_eq!(shown("1234567e\u{301}"), "1234567e\u{301}|||");
    assert_eq!(shown("\u{301}a"), "a|||");
}

// --- Control characters and ESC ----------------------------------------------

#[test]
fn control_characters() {
    assert_eq!(at("abc\r"), (0, 0));
    assert_eq!(at("abc\x08\x08"), (0, 1));
    assert_eq!(at("\x08"), (0, 0));
    assert_eq!(at("abc\n"), (1, 3));
    assert_eq!(at("abc\x0b\x0c"), (2, 3));
    let mut term = term(2, 40);
    term.feed(b"a\tb");
    assert_eq!(term.cursor().col, 9);
    assert_eq!(after("\x07").take_events(), [Event::Bell]);
}

#[test]
fn line_feed_scrolls_into_the_scrollback() {
    let term = after(&format!("{ABCD}\r\ne"));
    assert_eq!(screen(&term), ["b", "c", "d", "e"]);
    assert_eq!(term.grid().scrollback(), 1);
}

#[test]
fn esc_line_movement() {
    assert_eq!(at("ab\x1bD"), (1, 2));
    assert_eq!(at("ab\x1bE"), (1, 0));
    assert_eq!(at("\n\nab\x1bM"), (1, 2));
    assert_eq!(shown(&format!("{ABCD}\x1b[H\x1bM")), "|a|b|c");
}

#[test]
fn esc_save_and_restore() {
    let input = "\x1b[2;3H\x1b[31m\x1b7\x1b[H\x1b[0m\x1b8x";
    let term = after(input);
    let cell = term.grid().row(1).cell(2);
    assert_eq!((cell.ch, cell.fg), ('x', Color::Indexed(1)));
    assert_eq!(at("\x1b[2;3H\x1b[s\x1b[H\x1b[u"), (1, 2));
}

#[test]
fn tab_stops() {
    // Set one at column 4, use it, then clear it and all others.
    assert_eq!(at("\x1b[4G\x1bH\r\t"), (0, 3));
    assert_eq!(at("\x1b[4G\x1bH\x1b[g\r\t"), (0, 7));
    assert_eq!(at("\x1b[4G\x1bH\x1b[3g\r\t"), (0, 7));
    assert_eq!(at("\x1b[3G\x1bH\x1b[5G\x1bH\r\x1b[2I"), (0, 4));
    assert_eq!(at("\x1b[3G\x1bH\x1b[5G\x1bH\x1b[7G\x1b[Z"), (0, 4));
    assert_eq!(at("\x1b[3G\x1bH\x1b[5G\x1bH\x1b[7G\x1b[2Z"), (0, 2));
}

#[test]
fn character_sets() {
    assert_eq!(shown("\x1b(0lqk\x1b(Bq"), "┌─┐q|||");
    assert_eq!(shown("\x1b)0a\x0eq\x0fq"), "a─q|||");
    assert_eq!(shown("\x1b(A#\x1b(B#"), "£#|||");
    assert_eq!(shown("\x1b*0\x1b+A\x1bNqq\x1bO##"), "─q£#|||");
    assert_eq!(shown("\x1b*0\x1b+A\x1bnq\x1bo#"), "─£|||");
}

#[test]
fn alignment_test_fills_the_screen() {
    assert_eq!(shown("\x1b[2;3r\x1b#8"), ["EEEEEEEE"; 4].join("|"));
    assert_eq!(at("abc\x1b#8"), (0, 0));
}

#[test]
fn full_reset() {
    let term = after("\x1b[31;4h\x1b[?6h\x1b[2;3r\x1b[?1049habc\x1bc");
    assert_eq!(screen(&term), ["", "", "", ""]);
    assert_eq!(*term.modes(), Modes::default());
    assert!(!term.is_alternate());
    assert_eq!(term.primary.bottom, 3);
}

// --- CSI: cursor --------------------------------------------------------------

#[test]
fn csi_relative_movement() {
    assert_eq!(at("\x1b[4;4H\x1b[A\x1b[2D"), (2, 1));
    assert_eq!(at("\x1b[B\x1b[2C"), (1, 2));
    assert_eq!(at("\x1b[e\x1b[2a"), (1, 2));
    assert_eq!(at("abc\x1b[2E"), (2, 0));
    assert_eq!(at("\x1b[4;4H\x1b[2F"), (1, 0));
    assert_eq!(at("\x1b[99B\x1b[99C"), (3, 7));
    assert_eq!(at("\x1b[99A\x1b[99D"), (0, 0));
}

#[test]
fn csi_absolute_movement() {
    assert_eq!(at("\x1b[3;5H"), (2, 4));
    assert_eq!(at("\x1b[3;5f"), (2, 4));
    assert_eq!(at("\x1b[3;5H\x1b[H"), (0, 0));
    assert_eq!(at("\x1b[99;99H"), (3, 7));
    assert_eq!(at("\n\x1b[5G"), (1, 4));
    assert_eq!(at("\n\x1b[5`"), (1, 4));
    assert_eq!(at("abc\x1b[3d"), (2, 3));
}

#[test]
fn margins_stop_vertical_movement() {
    assert_eq!(at("\x1b[2;3r\x1b[3;1H\x1b[9A"), (1, 0));
    assert_eq!(at("\x1b[2;3r\x1b[2;1H\x1b[9B"), (2, 0));
    // Outside the region, the edge of the screen counts.
    assert_eq!(at("\x1b[2;3r\x1b[1;1H\x1b[9A"), (0, 0));
    assert_eq!(at("\x1b[2;3r\x1b[4;1H\x1b[9B"), (3, 0));
}

// --- CSI: erasing and editing --------------------------------------------------

#[test]
fn erase_display() {
    let filled = "11111111\r\n22222222\r\n33333333\x1b[2;3H";
    assert_eq!(shown(&format!("{filled}\x1b[J")), "11111111|22||");
    assert_eq!(shown(&format!("{filled}\x1b[1J")), "|   22222|33333333|");
    assert_eq!(shown(&format!("{filled}\x1b[2J")), "|||");
}

#[test]
fn clearing_the_screen_keeps_the_text_in_the_scrollback() {
    let mut term = after("a\r\nb\x1b[H\x1b[2J");
    assert_eq!(term.grid().scrollback(), 2);
    assert_eq!(term.cursor(), Position::default());
    term.feed(b"\x1b[3J");
    assert_eq!(term.grid().scrollback(), 0);
}

#[test]
fn erase_line_and_chars() {
    assert_eq!(shown("abcdef\x1b[3G\x1b[K"), "ab|||");
    assert_eq!(shown("abcdef\x1b[3G\x1b[1K"), "   def|||");
    assert_eq!(shown("abcdef\x1b[3G\x1b[2K"), "|||");
    assert_eq!(shown("abcdef\x1b[3G\x1b[2X"), "ab  ef|||");
    assert_eq!(shown("abcdef\x1b[3G\x1b[99X"), "ab|||");
}

#[test]
fn erasing_uses_the_background_colour() {
    let term = after("\x1b[44m\x1b[K");
    assert_eq!(term.grid().row(0).cell(7).bg, Color::Indexed(4));
}

#[test]
fn insert_and_delete_chars() {
    assert_eq!(shown("abcdef\x1b[3G\x1b[2@"), "ab  cdef|||");
    assert_eq!(shown("abcdefgh\x1b[3G\x1b[2@"), "ab  cdef|||");
    assert_eq!(shown("abcdef\x1b[3G\x1b[2P"), "abef|||");
    assert_eq!(shown("abcdef\x1b[3G\x1b[99P"), "ab|||");
}

#[test]
fn insert_and_delete_lines() {
    assert_eq!(shown(&format!("{ABCD}\x1b[2;2H\x1b[L")), "a||b|c");
    assert_eq!(shown(&format!("{ABCD}\x1b[2;2H\x1b[M")), "a|c|d|");
    assert_eq!(shown(&format!("{ABCD}\x1b[2;3r\x1b[2H\x1b[M")), "a|c||d");
    assert_eq!(shown(&format!("{ABCD}\x1b[2;3r\x1b[4H\x1b[M")), "a|b|c|d");
    assert_eq!(at(&format!("{ABCD}\x1b[2;2H\x1b[L")), (1, 0));
}

#[test]
fn scroll_regions() {
    assert_eq!(shown(&format!("{ABCD}\x1b[S")), "b|c|d|");
    assert_eq!(shown(&format!("{ABCD}\x1b[2T")), "||a|b");
    assert_eq!(shown(&format!("{ABCD}\x1b[2;3r\x1b[S")), "a|c||d");
    assert_eq!(shown(&format!("{ABCD}\x1b[2;3r\x1b[3H\nx")), "a|c|x|d");
    assert_eq!(shown(&format!("{ABCD}\x1b[2;3r\x1b[2H\x1bMx")), "a|x|b|d");
    // An impossible region is ignored, and no parameters reset it.
    assert_eq!(after("\x1b[3;2r").primary.bottom, 3);
    assert_eq!(after("\x1b[2;3r\x1b[r").primary.top, 0);
}

#[test]
fn repeat_last_character() {
    assert_eq!(shown("ab\x1b[3b"), "abbbb|||");
    assert_eq!(shown("\x1b[3b"), "|||");
}

// --- CSI: attributes -----------------------------------------------------------

#[test]
fn sgr_attributes_on_and_off() {
    let cases = [
        ("1", "22", Flags::BOLD),
        ("2", "22", Flags::DIM),
        ("3", "23", Flags::ITALIC),
        ("5", "25", Flags::BLINK),
        ("6", "25", Flags::BLINK),
        ("7", "27", Flags::INVERSE),
        ("8", "28", Flags::HIDDEN),
        ("9", "29", Flags::STRIKE),
        ("53", "55", Flags::OVERLINE),
    ];
    for (on, off, flag) in cases {
        assert_eq!(styled(on).flags, flag, "{on}");
        assert_eq!(styled(&format!("{on};{off}")).flags, Flags::default(), "{off}");
        assert_eq!(styled(&format!("{on};0")).flags, Flags::default());
        assert_eq!(styled(&format!("{on}m\x1b[")).flags, Flags::default());
    }
}

#[test]
fn sgr_underlines() {
    let cases = [
        ("4", Underline::Single),
        ("4:0", Underline::None),
        ("4:1", Underline::Single),
        ("4:2", Underline::Double),
        ("21", Underline::Double),
        ("4:3", Underline::Curly),
        ("4:4", Underline::Dotted),
        ("4:5", Underline::Dashed),
        ("4;24", Underline::None),
    ];
    for (sgr, underline) in cases {
        assert_eq!(styled(sgr).flags.underline(), underline, "{sgr}");
    }
}

#[test]
fn sgr_colours() {
    let rgb = Color::Rgb(Rgb::new(1, 2, 3));
    let cases = [
        ("31", Color::Indexed(1)),
        ("97", Color::Indexed(15)),
        ("38;5;200", Color::Indexed(200)),
        ("38:5:200", Color::Indexed(200)),
        ("38;2;1;2;3", rgb),
        ("38:2:1:2:3", rgb),
        ("38:2::1:2:3", rgb),
        ("31;39", Color::Default),
        ("38;2;1;2;300", Color::Default),
        ("38;9", Color::Default),
    ];
    for (sgr, color) in cases {
        assert_eq!(styled(sgr).fg, color, "{sgr}");
    }
    assert_eq!(styled("44").bg, Color::Indexed(4));
    assert_eq!(styled("104").bg, Color::Indexed(12));
    assert_eq!(styled("48;5;9").bg, Color::Indexed(9));
    assert_eq!(styled("48;5;9;49").bg, Color::Default);
    // What follows an extended colour still counts.
    assert_eq!(styled("38;5;1;1").flags, Flags::BOLD);
    let underline = |sgr| styled(sgr).extra.map(|extra| extra.underline_color);
    assert_eq!(underline("58:2::1:2:3"), Some(rgb));
    assert_eq!(underline("58;5;7;59"), None);
}

// --- CSI: modes ------------------------------------------------------------------

#[test]
fn insert_and_newline_modes() {
    assert_eq!(shown("abc\r\x1b[4hx\x1b[4ly"), "xybc|||");
    assert_eq!(at("abc\x1b[20h\n"), (1, 0));
    assert_eq!(at("\x1b[20h\x1b[20labc\n"), (1, 3));
}

#[test]
fn origin_mode() {
    assert_eq!(at("\x1b[2;3r\x1b[?6h"), (1, 0));
    assert_eq!(at("\x1b[2;3r\x1b[?6h\x1b[2;2H"), (2, 1));
    assert_eq!(at("\x1b[2;3r\x1b[?6h\x1b[9;1H"), (2, 0));
    assert_eq!(reply("\x1b[2;3r\x1b[?6h\x1b[6n"), "\x1b[1;1R");
    assert_eq!(at("\x1b[2;3r\x1b[?6h\x1b[?6l"), (0, 0));
}

#[test]
fn autowrap_mode() {
    assert_eq!(shown("\x1b[?7l123456789"), "12345679|||");
    assert_eq!(shown("\x1b[?7l\x1b[?7h123456789"), "12345678|9||");
}

#[test]
fn private_modes_can_be_set_queried_and_reset() {
    for mode in
        [1, 5, 6, 7, 9, 12, 25, 40, 47, 1000, 1002, 1003, 1004, 1006, 1007, 1047, 1049, 2004, 2026]
    {
        let query = format!("\x1b[?{mode}$p");
        assert_eq!(reply(&format!("\x1b[?{mode}h{query}")), format!("\x1b[?{mode};1$y"));
        assert_eq!(
            reply(&format!("\x1b[?{mode}h\x1b[?{mode}l{query}")),
            format!("\x1b[?{mode};2$y")
        );
    }
    assert_eq!(reply("\x1b[?7777$p"), "\x1b[?7777;0$y");
    assert_eq!(reply("\x1b[4h\x1b[4$p\x1b[20$p\x1b[9$p"), "\x1b[4;1$y\x1b[20;2$y\x1b[9;0$y");
}

#[test]
fn alternate_screen_keeps_the_primary_one() {
    let mut term = after("abc\x1b[?1049hxyz");
    assert_eq!(screen(&term)[0], "   xyz");
    term.feed(b"\x1b[?1049l");
    assert_eq!(screen(&term)[0], "abc");
    assert_eq!(term.cursor().col, 3);
    assert_eq!(shown("a\x1b[?1049hb\x1b[?1049l\x1b[?1049h"), "|||");
    assert_eq!(shown("ab\x1b[?47hc\x1b[?47l"), "ab|||");
}

#[test]
fn mode_1048_saves_the_cursor() {
    assert_eq!(at("\x1b[2;3H\x1b[?1048h\x1b[H\x1b[?1048l"), (1, 2));
}

#[test]
fn column_mode_clears_only_when_allowed() {
    assert_eq!(shown("abc\x1b[?3h"), "abc|||");
    assert_eq!(shown("abc\x1b[?40h\x1b[?3h"), "|||");
}

#[test]
fn synchronized_output_times_out() {
    let mut term = after("\x1b[?2026h");
    assert!(term.is_synchronizing());
    term.modes.sync_since = Some(std::time::Instant::now() - SYNC_TIMEOUT);
    assert!(!term.is_synchronizing());
}

#[test]
fn cursor_styles() {
    let style = |n| after(&format!("\x1b[{n} q")).cursor_style();
    assert_eq!(style(2), CursorStyle { shape: CursorShape::Block, blink: false });
    assert_eq!(style(3), CursorStyle { shape: CursorShape::Underline, blink: true });
    assert_eq!(style(6), CursorStyle { shape: CursorShape::Bar, blink: false });
    let mut term = after("\x1b[2 q");
    let bar = CursorStyle { shape: CursorShape::Bar, blink: true };
    term.set_default_cursor_style(bar);
    assert_eq!(term.cursor_style().shape, CursorShape::Block);
    term.feed(b"\x1b[0 q");
    assert_eq!(term.cursor_style(), bar);
}

#[test]
fn soft_reset_keeps_the_text() {
    let term = after("abc\x1b[1m\x1b[?6h\x1b[2;3r\x1b[!p");
    assert_eq!(screen(&term)[0], "abc");
    assert!(!term.modes().origin);
    assert_eq!(term.primary.cursor.pen, Cell::default());
    assert_eq!((term.primary.top, term.primary.bottom), (0, 3));
}

// --- Queries ----------------------------------------------------------------------

#[test]
fn device_queries() {
    assert_eq!(reply("\x1b[c"), "\x1b[?62;4;22c");
    assert_eq!(reply("\x1bZ"), "\x1b[?62;4;22c");
    assert_eq!(reply("\x1b[>c"), "\x1b[>1;1;0c");
    assert_eq!(reply("\x1b[5n"), "\x1b[0n");
    assert_eq!(reply("\x1b[2;3H\x1b[6n"), "\x1b[2;3R");
    assert_eq!(reply("\x1b[2;3H\x1b[?6n"), "\x1b[?2;3R");
    assert!(reply("\x1b[>q").starts_with("\x1bP>|extilon "));
}

#[test]
fn window_queries() {
    let mut term = term(4, 8);
    term.resize(4, 8, (10, 20));
    term.feed(b"\x1b[14t\x1b[16t\x1b[18t");
    assert_eq!(term.take_replies(), b"\x1b[4;80;80t\x1b[6;20;10t\x1b[8;4;8t");
}

#[test]
fn setting_queries() {
    assert_eq!(reply("\x1bP$qm\x1b\\"), "\x1bP1$r0m\x1b\\");
    assert_eq!(
        reply("\x1b[1;4:3;38;2;1;2;3;44m\x1bP$qm\x1b\\"),
        "\x1bP1$r0;1;4:3;38:2::1:2:3;48:5:4m\x1b\\"
    );
    assert_eq!(reply("\x1b[2;3r\x1bP$qr\x1b\\"), "\x1bP1$r2;3r\x1b\\");
    assert_eq!(reply("\x1b[4 q\x1bP$q q\x1b\\"), "\x1bP1$r4 q\x1b\\");
    assert_eq!(reply("\x1bP$qz\x1b\\"), "\x1bP0$r\x1b\\");
}

#[test]
fn capability_queries() {
    // "Co" and "zz" in hex.
    assert_eq!(reply("\x1bP+q436f;7a7a\x1b\\"), "\x1bP1+r436f=323536\x1b\\\x1bP0+r\x1b\\");
}

#[test]
fn kitty_keyboard_flags() {
    assert_eq!(reply("\x1b[?u"), "\x1b[?0u");
    assert_eq!(reply("\x1b[>1u\x1b[>5u\x1b[?u"), "\x1b[?5u");
    assert_eq!(reply("\x1b[>1u\x1b[>5u\x1b[<u\x1b[?u"), "\x1b[?1u");
    assert_eq!(reply("\x1b[>1u\x1b[<9u\x1b[?u"), "\x1b[?0u");
    assert_eq!(reply("\x1b[=3u\x1b[=4;2u\x1b[=1;3u\x1b[?u"), "\x1b[?6u");
    // Each screen has flags of its own.
    assert_eq!(reply("\x1b[>1u\x1b[?1049h\x1b[?u\x1b[?1049l\x1b[?u"), "\x1b[?0u\x1b[?1u");
}

// --- OSC ---------------------------------------------------------------------------

#[test]
fn titles() {
    let mut term = after("\x1b]2;one\x07\x1b[22t\x1b]0;two\x1b\\\x1b[23t");
    let title = |text: &str| Event::Title(text.to_owned());
    assert_eq!(term.take_events(), [title("one"), title("two"), title("one")]);
    assert_eq!(term.title(), "one");
}

#[test]
fn palette_colours() {
    assert_eq!(reply("\x1b]4;1;#010203\x07\x1b]4;1;?\x07"), "\x1b]4;1;rgb:0101/0202/0303\x07");
    let one = |input: &str| after(input).palette().colors[1];
    let original = one("");
    assert_eq!(one("\x1b]4;1;#010203\x07"), Rgb::new(1, 2, 3));
    assert_eq!(one("\x1b]4;1;#010203\x07\x1b]104;1\x07"), original);
    assert_eq!(one("\x1b]4;1;#010203\x07\x1b]104\x07"), original);
}

#[test]
fn dynamic_colours() {
    for (code, reset) in [(10, 110), (11, 111), (12, 112)] {
        let set = format!("\x1b]{code};#010203\x07");
        let query = format!("\x1b]{code};?\x1b\\");
        let changed = format!("\x1b]{code};rgb:0101/0202/0303\x1b\\");
        assert_eq!(reply(&format!("{set}{query}")), changed);
        assert_ne!(reply(&format!("{set}\x1b]{reset}\x07{query}")), changed);
    }
}

#[test]
fn clipboard_can_be_written_but_not_read() {
    let mut term = after("\x1b]52;c;aGVsbG8=\x07");
    assert_eq!(term.take_events(), [Event::Copy("hello".into())]);
    let mut term = after("\x1b]52;c;?\x07\x1b]52;c;!!\x07\x1b]52;c;\x07");
    assert_eq!(term.take_events(), []);
    assert_eq!(term.take_replies(), b"");
}

#[test]
fn only_visible_blinking_text_needs_the_timer() {
    assert!(!after("plain").view_blinks());
    assert!(after("a\x1b[5mb").view_blinks());
    // Blinking spaces and hidden text look the same in both phases.
    assert!(!after("\x1b[5m   \x1b[8mx").view_blinks());
    assert!(after("\x1b[5;4m ").view_blinks());
    // Scrolled out of the view, it does not count.
    let mut term = after(&format!("\x1b[5mx\x1b[m\r\n{ABCD}"));
    assert!(!term.view_blinks());
    term.scroll_view(2);
    assert!(term.view_blinks());
}

#[test]
fn osc_8_makes_the_text_in_between_a_link() {
    use crate::cell::Action;
    let link = |term: &Terminal, col: usize| {
        let cell = term.grid().row(0).cell(col);
        cell.extra.as_ref().and_then(|extra| extra.action.as_deref().cloned())
    };
    let site = Some(Action::Link("https://example.org".into()));
    let term = after("a\x1b]8;;https://example.org\x1b\\bc\x1b]8;;\x1b\\d");
    assert_eq!(
        [link(&term, 0), link(&term, 1), link(&term, 2), link(&term, 3)],
        [None, site.clone(), site.clone(), None]
    );
    assert!(term.grid().row(0).cell(3).extra.is_none());

    // A style reset keeps the link, and an id changes nothing.
    let term = after("\x1b]8;id=7;https://example.org\x07\x1b[1ma\x1b[0mb\x1b[m");
    assert_eq!([link(&term, 0), link(&term, 1)], [site.clone(), site]);

    // Too long, or with bytes that must be escaped: no link.
    let long = format!("\x1b]8;;https://{}\x07a", "x".repeat(3000));
    assert_eq!(link(&after(&long), 0), None);
    assert_eq!(link(&after("\x1b]8;;https://a b\u{e9}\x07a"), 0), None);
    // Erased cells are no link.
    assert_eq!(link(&after("\x1b]8;;https://example.org\x07a\x1b[1K"), 0), None);
}

// --- Pictures ---------------------------------------------------------------

/// The picture tile of a cell, if it has one.
fn tile(term: &Terminal, row: usize, col: usize) -> Option<crate::image::PictureTile> {
    term.grid().row(row).cell(col).extra.as_ref().and_then(|extra| extra.picture)
}

/// A 4x8 terminal whose cells are 2x2 pixels, after `input`.
fn with_cells(input: &str) -> Terminal {
    let mut term = term(4, 8);
    term.resize(4, 8, (2, 2));
    term.feed(input.as_bytes());
    term
}

// 4x2 RGBA pixels, red, as base64.
const RED_4X2: &str = "/wAA//8AAP//AAD//wAA//8AAP//AAD//wAA//8AAP8=";

#[test]
fn kitty_pictures_cover_cells_and_move_the_cursor() {
    let mut term = with_cells(&format!("ab\x1b_Ga=T,f=32,s=4,v=2,i=5;{RED_4X2}\x1b\\"));
    // 4x2 pixels are 2x1 cells, after the text.
    let first = tile(&term, 0, 2).expect("a tile");
    assert_eq!((first.source, first.image_id), ([0, 0, 2, 2], 5));
    assert_eq!(tile(&term, 0, 3).expect("a tile").source, [2, 0, 2, 2]);
    assert_eq!(tile(&term, 0, 4), None);
    assert_eq!((term.cursor().row, term.cursor().col), (0, 4));
    assert_eq!(term.take_replies(), b"\x1b_Gi=5;OK\x1b\\");
    let picture = term.images().get(first.key).expect("kept");
    assert_eq!(picture.pixel(3, 1), [255, 0, 0, 255]);
}

#[test]
fn kitty_pictures_arrive_in_pieces_and_can_be_placed_again() {
    let (one, two) = RED_4X2.split_at(20);
    let input = format!(
        "\x1b_Ga=t,q=1,f=32,s=4,v=2,i=9,m=1;{one}\x1b\\\x1b_Gm=0;{two}\x1b\\\x1b_Ga=p,i=9,c=4,r=2,C=1\x1b\\"
    );
    let mut term = with_cells(&input);
    // q=1 hid the OK for the picture, so only the placement answers.
    assert_eq!(term.take_replies(), b"\x1b_Gi=9;OK\x1b\\");
    // Scaled to 4x2 cells: each shows a share of the picture.
    assert_eq!(tile(&term, 1, 3).expect("a tile").source, [3, 1, 1, 1]);
    assert_eq!((term.cursor().row, term.cursor().col), (0, 0), "C=1 keeps the cursor");
}

#[test]
fn kitty_queries_and_errors_are_answered() {
    let mut term = with_cells("\x1b_Ga=q,i=31,s=1,v=1,f=24;AAAA\x1b\\");
    assert_eq!(term.take_replies(), b"\x1b_Gi=31;OK\x1b\\");
    assert!(term.images().key_of(31).is_none(), "a query keeps nothing");
    let mut term = with_cells("\x1b_Ga=p,i=4\x1b\\\x1b_Ga=t,t=f,i=6;AAAA\x1b\\");
    let replies = String::from_utf8(term.take_replies()).expect("UTF-8");
    assert!(replies.starts_with("\x1b_Gi=4;ENOENT"), "{replies:?}");
    assert!(replies.contains("i=6;EINVAL"), "{replies:?}");
    // Without an id there is no answer at all.
    let mut term = with_cells("\x1b_Ga=p\x1b\\");
    assert_eq!(term.take_replies(), b"");
}

#[test]
fn kitty_deletes_by_id_and_placement() {
    let place = |p: u32| format!("\x1b_Ga=p,i=5,p={p},c=1,r=1,q=2\x1b\\");
    let input = format!("\x1b_Ga=t,f=32,s=4,v=2,i=5,q=2;{RED_4X2}\x1b\\{}{}", place(1), place(2));
    let mut term = with_cells(&input);
    assert!(tile(&term, 0, 0).is_some() && tile(&term, 0, 1).is_some());
    term.feed(b"\x1b_Ga=d,d=i,i=5,p=1\x1b\\");
    assert!(tile(&term, 0, 0).is_none() && tile(&term, 0, 1).is_some());
    term.feed(b"\x1b_Ga=d,d=I,i=5\x1b\\");
    assert!(tile(&term, 0, 1).is_none());
    assert!(term.images().key_of(5).is_none());
}

#[test]
fn compressed_kitty_pictures_are_unpacked() {
    // zlib.compress(bytes([0, 0, 255] * 2)): a 2x1 blue picture.
    let input = "\x1b_Ga=T,f=24,o=z,s=2,v=1,i=3,q=2;eJxjYPjPwPAfAAUBAf8=\x1b\\";
    let term = with_cells(input);
    let key = tile(&term, 0, 0).expect("a tile").key;
    assert_eq!(term.images().get(key).expect("kept").pixel(1, 0), [0, 0, 255, 255]);
}

#[test]
fn sixel_pictures_go_where_the_cursor_is() {
    // Red, 3 pixels wide and 6 high: 2x3 cells of 2x2 pixels.
    let term = with_cells("x\x1bPq#1;2;100;0;0#1!3~\x1b\\");
    assert!(tile(&term, 0, 0).is_none());
    assert_eq!(tile(&term, 2, 2).expect("a tile").source, [2, 4, 2, 2]);
    assert_eq!((term.cursor().row, term.cursor().col), (3, 1), "below, where it started");
    assert_eq!(reply("\x1b[c"), "\x1b[?62;4;22c", "says it can do Sixel");
}

#[test]
fn text_over_a_picture_replaces_it() {
    let mut term = with_cells(&format!("\x1b_Ga=T,f=32,s=4,v=2,i=5,q=2;{RED_4X2}\x1b\\"));
    term.feed(b"\rA");
    assert!(tile(&term, 0, 0).is_none());
    assert!(tile(&term, 0, 1).is_some());
}

// --- The window's side --------------------------------------------------------------

#[test]
fn the_view_stays_put_while_output_arrives() {
    let mut term = after(&format!("{ABCD}\r\ne\r\nf"));
    term.scroll_view(1);
    let top = term.view_top();
    term.feed(b"\r\ng\r\nh");
    assert_eq!(term.view_top(), top);
    assert_eq!(term.view_offset(), 3);
    term.scroll_view(-99);
    assert_eq!(term.view_offset(), 0);
    term.scroll_view(99);
    assert_eq!(term.view_offset(), term.grid().scrollback());
}

fn row(text: &str) -> Row {
    let cells = text.chars().map(|ch| Cell { ch, ..Cell::default() }).collect();
    Row { cells, wrapped: false }
}

#[test]
fn rows_go_above_the_prompt() {
    let mut term = after("$ ls");
    assert!(term.insert_above_prompt(vec![row("info"), row("")]));
    assert_eq!(screen(&term), ["info", "", "$ ls", ""]);
    assert_eq!((term.cursor().row, term.cursor().col), (2, 4));
    term.feed(b"x");
    assert_eq!(screen(&term)[2], "$ lsx");
}

#[test]
fn rows_go_above_a_marked_two_line_prompt() {
    let mut term = after("old\r\n\x1b]133;A\x07~/dir\r\n$ ");
    term.insert_above_prompt(vec![row("info")]);
    assert_eq!(screen(&term), ["old", "info", "~/dir", "$"]);
    term.insert_above_prompt(vec![row("more")]);
    assert_eq!(screen(&term), ["info", "more", "~/dir", "$"]);
}

#[test]
fn rows_are_not_inserted_into_full_screen_programs() {
    assert!(!after("\x1b[?1049h").insert_above_prompt(vec![row("info")]));
}

#[test]
fn theme_changes_recolour_and_reset_overrides() {
    let mut term = after("\x1b]11;#010203\x07");
    term.set_palette(Palette::default());
    assert_eq!(*term.palette(), Palette::default());
}

#[test]
fn random_input_never_panics() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let pieces = [
        "\x1b[", "\x1b", "\x1b]", "\x1bP", "?", ";", ":", "$", "漢", "e\u{301}", "\n", "\r", "\t",
        "\x08", "\x07",
    ];
    let mut term = term(5, 9);
    for step in 0..300_000 {
        match random() % 4 {
            0 => term.feed(pieces[random() as usize % pieces.len()].as_bytes()),
            1 => term.feed((random() % 40).to_string().as_bytes()),
            _ => term.feed(&[0x20 + (random() % 0x5f) as u8]),
        }
        if step % 500 == 0 {
            term.resize(1 + random() as usize % 9, 1 + random() as usize % 20, (8, 16));
            term.scroll_view(random() as isize % 5);
            term.start_selection(random() as usize % 9, random() as usize % 9, Granularity::Word);
            term.extend_selection(random() as usize % 9, random() as usize % 9);
            let _ = term.selected_text();
            term.insert_above_prompt(vec![row("info"), row("more")]);
        }
        let cursor = term.cursor();
        assert!(cursor.row < term.rows() && cursor.col < term.cols());
    }
}
