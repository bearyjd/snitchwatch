//! Fail-closed triggers (PR #498, review round 11).
//!
//! The shell parser models a fixed set of shapes. Anything else it meets, it
//! must not guess at: it records the offset (`Scan::flag_uncertain`) and, once
//! the walk is over, everything from the first such offset to the end of the
//! argv is read as free text with every row of stage 6 (`command::gate`). A
//! known credential pattern may then over-redact (a port after `-p` is hidden).
//! A recognized shell string with unsupported expansion or redirection syntax
//! is hidden as a whole because it can contain unlabelled credentials. Each
//! predicate is pure and has its own unit test.

use super::programs::is_table_program;
use super::shell::{basename, is_shell};
use super::split::quote_split;
use super::wrappers::is_wrapper;

/// Text the splitter does not expand or does not read as the shell does:
/// command and process substitution, backticks, parameter expansion, here-docs.
pub(super) fn text_uncertain(text: &str) -> bool {
    ["$(", "`", "<(", ">(", "<<", "${"]
        .iter()
        .any(|p| text.contains(p))
}

/// An element with a quote that is never closed.
pub(super) fn quotes_uncertain(element: &str) -> bool {
    element.contains(['\'', '"']) && !quote_split(element).balanced
}

/// A word the parser cannot place: `eval`, a variable used as a word
/// (`$m -pS3cret`), a program glued to a short option (`-esshpass`, `-xcurl`),
/// or a shell or wrapper that starts the value of an option
/// (`--command=bash -c ...`; a table program there has its own rule).
pub(super) fn word_uncertain(name: &str) -> bool {
    if basename(name) == "eval" {
        return true;
    }
    if name
        .strip_prefix('$')
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
    {
        return true;
    }
    if let Some(rest) = name.strip_prefix('-').filter(|r| !r.starts_with('-')) {
        // The option letter, then the program: `-esshpass`. A shell is not
        // looked for here (`-bash` is a login shell).
        if rest
            .char_indices()
            .nth(1)
            .is_some_and(|(i, _)| is_table_or_wrapper(&rest[i..]))
        {
            return true;
        }
    }
    name.split_once('=')
        .is_some_and(|(_, value)| is_shell_or_wrapper(value))
}

fn first_name(text: &str) -> &str {
    basename(text.split(char::is_whitespace).next().unwrap_or(""))
}

fn is_table_or_wrapper(text: &str) -> bool {
    let name = first_name(text);
    is_table_program(name) || is_wrapper(name)
}

fn is_shell_or_wrapper(text: &str) -> bool {
    let name = first_name(text);
    is_shell(name) || is_wrapper(name)
}

/// An element that holds several words (`-uroot -pS3cret db`, `login -u me -p
/// pw`): words a program row would read one by one.
pub(super) fn words_in_one_element(name: &str) -> bool {
    name.contains(char::is_whitespace)
}
