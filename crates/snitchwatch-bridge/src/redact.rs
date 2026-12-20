//! Secret redaction for text that comes from outside (C06; O04 reuses it).
//!
//! Spec: `docs/superpowers/specs/2026-12-19-c06-process-tree-and-args.md`,
//! plan `docs/superpowers/plans/2026-12-19-c06-1a-redactor-core.md`.
//! Pure: no I/O, no regex, no environment. Best effort, not a secrets scanner.
//!
//! Two entry points: [`redact_text`] (free text, C06-1a) and [`redact_argv`]
//! (an argument vector, C06-1b: stage 3 wrappers, shell strings and command
//! splitting, the stage 6 per-program table), both over the same leaf rules and
//! [`DepthBudget`].
//!
//! Every rule reports spans of one canonical string and the spans are merged
//! and rendered once, so the quote-aware split and the plain split (issue #485,
//! M2) can both report and the union is hidden.

mod argv;
pub mod bounds;
mod brackets;
mod command;
pub mod depth;
mod hazards;
mod headers;
mod home;
mod names;
mod programs;
mod shell;
mod spans;
mod split;
mod stages;
mod tokens;
mod uncertain;
mod wrappers;

#[cfg(test)]
mod argv_robust_tests;
#[cfg(test)]
mod argv_tests;
#[cfg(test)]
mod argv_unit_tests;
#[cfg(test)]
mod depth_tests;
#[cfg(test)]
mod failclosed_tests;
#[cfg(test)]
mod redact_tests;
#[cfg(test)]
mod review10_tests;
#[cfg(test)]
mod review2_tests;
#[cfg(test)]
mod review3_tests;
#[cfg(test)]
mod review4_tests;
#[cfg(test)]
mod review5_tests;
#[cfg(test)]
mod review6_tests;
#[cfg(test)]
mod review7_tests;
#[cfg(test)]
mod review8_tests;
#[cfg(test)]
mod review9_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod uncertain_tests;
#[cfg(test)]
mod unit_tests;

pub use bounds::*;
pub(crate) use home::usable_owner_home;
pub use depth::{CapHit, DepthBudget, Scope};

use spans::{Kind, Scan};

/// Rule set name reported with every result.
pub const RULES_VERSION: &str = "redact-v1";
/// What [`redact_text`] returns when a stage fails: the whole line is hidden.
pub const FAILED_MARKER: &str = "[redacted: redaction failed]";

/// Why redaction could not finish. Callers fail closed (omit the field).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RedactError {
    #[error("redaction exceeded its work budget")]
    StepBudget,
    #[error("redaction hit an internal inconsistency")]
    Internal,
}

/// Result of [`try_redact_text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedactedText {
    pub text: String,
    /// Values hidden (home-path rewrites are not counted).
    pub redactions: usize,
    /// Work done, as counted by the scanners (what the linear-time tests assert).
    pub steps: usize,
}

/// Redacted argv: the output of [`redact_argv`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redacted {
    pub args: Vec<String>,
    pub args_truncated: bool,
    pub args_omitted: usize,
    pub redactions: usize,
    pub rules_version: &'static str,
    /// Fields left out and why (for example `args:redactionFailed`).
    pub withheld: Vec<&'static str>,
}

/// Redact an argument vector: stages 1 to 10 (see the spec). Keeps at most
/// [`MAX_ARGS`] arguments, each at most [`MAX_ARG_CHARS`] characters, and
/// [`MAX_TOTAL_CHARS`] in all. Never panics; a stage error returns no arguments
/// and `withheld: ["args:redactionFailed"]`.
pub fn redact_argv(argv: &[String], owner_home: Option<&str>) -> Redacted {
    argv::redact_argv(argv, owner_home)
}

/// [`redact_argv`] with the error and the step counter visible.
pub fn try_redact_argv(
    argv: &[String],
    owner_home: Option<&str>,
) -> Result<(Redacted, usize), RedactError> {
    argv::try_redact_argv(argv, owner_home)
}

/// Redact free text (a log line, a message): stage 1 caps, the header and
/// `"name": value` rules over the whole line, then stages 4, 5, 7, 8 (form
/// bodies), 9 and 10 over the quote-aware words and over a plain split. Stages
/// 3 and 6 are not run: a log line is not a command. Hosts, IP addresses and
/// non-home paths survive. Never panics; a stage error hides the whole line.
pub fn redact_text(line: &str, owner_home: Option<&str>) -> String {
    fail_closed(try_redact_text(line, owner_home))
}

/// The text of a result, or the fixed marker when a stage failed.
fn fail_closed(result: Result<RedactedText, RedactError>) -> String {
    result
        .map(|r| r.text)
        .unwrap_or_else(|_| FAILED_MARKER.to_string())
}

/// [`redact_text`] with the error and the counters visible.
pub fn try_redact_text(line: &str, owner_home: Option<&str>) -> Result<RedactedText, RedactError> {
    redact_with_limit(line, owner_home, None)
}

/// `limit` replaces the work budget (tests use it to force the error path).
fn redact_with_limit(
    line: &str,
    owner_home: Option<&str>,
    limit: Option<usize>,
) -> Result<RedactedText, RedactError> {
    let bounded = bound_input(line);
    let canonical = hazards::strip_hazards_keep_whitespace(bounded.examined);
    let mut scan = match limit {
        Some(limit) => Scan::with_limit(&canonical, limit),
        None => Scan::new(&canonical),
    };
    scan.tick(canonical.len())?;

    if bounded.touches_cut {
        let start = canonical
            .bytes()
            .rposition(|b| hazards::is_ws(b) || matches!(b, b'\'' | b'"'))
            .map_or(0, |p| p + 1);
        scan.mark(start, canonical.len(), Kind::Cut);
    }

    headers::header_rule(&mut scan)?;
    headers::json_rule(&mut scan)?;
    headers::spaced_assignment_rule(&mut scan)?;

    let quoted = split::quote_split(&canonical);
    stages::scan_words(&mut scan, &quoted.words)?;
    // A stray quote can pair up across words (`couldn't ... don't`) and hide
    // the middle of the line, so any text with a quote or backslash is also
    // scanned as plain words; the union of both is hidden.
    if canonical.bytes().any(|b| matches!(b, b'\'' | b'"' | b'\\')) {
        let plain = split::plain_split(&canonical);
        stages::scan_words(&mut scan, &plain)?;
    }
    let whole = 0..canonical.len();
    stages::scan_listed_flags(&mut scan, std::slice::from_ref(&whole))?;
    tokens::scan(&mut scan)?;
    home::scan(&mut scan, owner_home)?;

    let steps = scan.steps();
    let (rendered, redactions) = scan.render()?;
    let text = cap_output(&rendered, bounded.omitted);
    Ok(RedactedText {
        text,
        redactions,
        steps,
    })
}

/// Cap to [`MAX_TOTAL_CHARS`] characters, ellipsis included, and run the final
/// display-hazard strip (by now there is no whitespace left to glue).
fn cap_output(rendered: &str, omitted: bool) -> String {
    let mut text = crate::translator::display::strip_display_hazards(rendered);
    if omitted {
        text.push('…');
    }
    if text.chars().count() > MAX_TOTAL_CHARS {
        text = text.chars().take(MAX_TOTAL_CHARS - 1).collect();
        text.push('…');
    }
    text
}
