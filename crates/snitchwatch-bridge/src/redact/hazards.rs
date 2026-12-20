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

/// Delete control and bidi-hazard characters, except `\n \r \t \v \f`. A hazard
/// inside a word is removed (`--pass\u{200b}word` reads `--password`).
pub fn strip_hazards_keep_whitespace(input: &str) -> String {
    input
        .chars()
        .filter(|&c| {
            matches!(c, '\n' | '\r' | '\t' | '\u{b}' | '\u{c}')
                || (!c.is_control() && !is_display_hazard(c))
        })
        .collect()
}
