//! Secret redaction for text that comes from outside (C06, shared with O04).
//! STUB: pass-through while the tests are written first.

pub mod bounds;
pub mod depth;
pub(crate) mod hazards;
pub(crate) mod names;
pub(crate) mod split;

#[cfg(test)]
mod depth_tests;
#[cfg(test)]
mod redact_tests;
#[cfg(test)]
mod unit_tests;

pub use bounds::*;
pub use depth::{CapHit, DepthBudget, Scope};

/// Rule set name reported with every result.
pub const RULES_VERSION: &str = "redact-v1";
/// What `redact_text` returns when a stage fails.
pub const FAILED_MARKER: &str = "[redacted: redaction failed]";

/// Why redaction could not finish.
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
    pub redactions: usize,
    pub steps: usize,
}

/// Redacted argv (filled by `redact_argv` in C06-1b).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redacted {
    pub args: Vec<String>,
    pub args_truncated: bool,
    pub args_omitted: usize,
    pub redactions: usize,
    pub rules_version: &'static str,
    pub withheld: Vec<&'static str>,
}

pub fn try_redact_text(
    line: &str,
    _owner_home: Option<&str>,
) -> Result<RedactedText, RedactError> {
    Ok(RedactedText { text: line.to_string(), redactions: 0, steps: 0 })
}

pub fn redact_text(line: &str, owner_home: Option<&str>) -> String {
    try_redact_text(line, owner_home).map(|r| r.text).unwrap_or_else(|_| FAILED_MARKER.to_string())
}
