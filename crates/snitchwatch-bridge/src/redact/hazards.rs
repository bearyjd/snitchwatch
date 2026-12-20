//! Stage 2, step 1: strip display hazards but keep control whitespace.
//!
//! `translator::display::strip_display_hazards` deletes newline and tab, so on
//! a whole line it would glue the two sides of a newline together
//! (`cd /tmp\ncurl ...` becomes `cd /tmpcurl ...`). This variant keeps the five
//! control whitespace characters, so words stay apart.

use crate::translator::display::is_display_hazard;

/// Whitespace as the splitters see it: space and the control whitespace set.
pub(crate) fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\n' | b'\r' | b'\t' | 0x0b | 0x0c)
}

/// Make the line safe to display without ever joining two words.
///
/// - A complete ANSI CSI sequence (`ESC [`, parameter and intermediate bytes,
///   one final byte) is removed as one unit, so a coloured `name=value` field
///   keeps its shape.
/// - `\n \r \t \v \f` stay.
/// - U+2028, U+2029 and U+0085 are line breaks: they become `\n`.
/// - Any other control character, and any non-ASCII whitespace, becomes one
///   space: it may be the only separator between two words (`a\0key=...`).
/// - A format or bidi hazard (zero-width space, bidi override, soft hyphen) is
///   deleted: it sits inside a word (`--pass\u{200b}word` reads `--password`).
pub fn strip_hazards_keep_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' if chars.peek() == Some(&'[') => {
                chars.next();
                while chars
                    .next_if(|p| matches!(p, '\u{20}'..='\u{3f}'))
                    .is_some()
                {}
                chars.next_if(|p| matches!(p, '\u{40}'..='\u{7e}'));
            }
            '\n' | '\r' | '\t' | '\u{b}' | '\u{c}' => out.push(c),
            '\u{2028}' | '\u{2029}' | '\u{85}' => out.push('\n'),
            c if c.is_control() || (!c.is_ascii() && c.is_whitespace()) => out.push(' '),
            c if is_display_hazard(c) => {}
            c => out.push(c),
        }
    }
    out
}
