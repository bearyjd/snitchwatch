//! STUB (tests first): returns the arguments unchanged.
use super::{RedactError, Redacted, RULES_VERSION};

pub(super) fn redact_argv(argv: &[String], owner_home: Option<&str>) -> Redacted {
    try_redact_argv(argv, owner_home).map(|r| r.0).unwrap()
}

pub(super) fn try_redact_argv(
    argv: &[String],
    _owner_home: Option<&str>,
) -> Result<(Redacted, usize), RedactError> {
    Ok((
        Redacted {
            args: argv.to_vec(),
            args_truncated: false,
            args_omitted: 0,
            redactions: 0,
            rules_version: RULES_VERSION,
            withheld: vec![],
        },
        0,
    ))
}
