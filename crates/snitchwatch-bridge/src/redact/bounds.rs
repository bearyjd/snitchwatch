//! Bounds that apply to redaction (spec "Bounds" table). Constants, not settings.

/// Arguments kept; the rest are counted in `args_omitted`.
pub const MAX_ARGS: usize = 64;
/// Characters per argument after redaction.
pub const MAX_ARG_CHARS: usize = 1024;
/// Total characters of all arguments, and of one `redact_text` result.
pub const MAX_TOTAL_CHARS: usize = 8192;
/// Input bytes examined per argument (and per `redact_text` line).
pub const MAX_INPUT_BYTES_PER_ARG: usize = 16 * 1024;
/// Process tree entries kept.
pub const MAX_TREE_ENTRIES: usize = 32;
/// Characters of one tree path. The same value as the process-path cap of the
/// connection store, but not imported from it: a source guard keeps every file
/// outside that module from naming it.
pub const MAX_PATH_CHARS: usize = 4096;
/// Characters of the working directory.
pub const MAX_CWD_CHARS: usize = 4096;
/// Work allowed per input byte, as counted by the scanners (not wall time).
pub const STEP_LIMIT_PER_BYTE: usize = 64;
/// Fixed work allowance added to the per-byte one.
pub const STEP_LIMIT_BASE: usize = 4096;

/// What stage 1 kept of one input.
///
/// No `Debug` derive: `examined` is raw, unredacted input, so a stray `{:?}`
/// or tracing field must not print it.
#[derive(PartialEq, Eq)]
pub(crate) struct Bounded<'a> {
    /// The examined prefix (a char boundary at or below the byte cap).
    pub examined: &'a str,
    /// True when input was left unexamined.
    pub omitted: bool,
    /// True when a token runs across the cut: its head may start a secret
    /// whose tail was never examined, so the caller hides the whole token.
    pub touches_cut: bool,
}

impl std::fmt::Debug for Bounded<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bounded")
            .field("examined_len", &self.examined.len())
            .field("omitted", &self.omitted)
            .field("touches_cut", &self.touches_cut)
            .finish()
    }
}

/// Stage 1: apply the input byte cap.
///
/// A token (a maximal run of characters that are neither whitespace nor
/// quotes) that touches the cut is flagged: its visible head can be the start
/// of a secret whose tail was never examined.
pub(crate) fn bound_input(text: &str) -> Bounded<'_> {
    if text.len() <= MAX_INPUT_BYTES_PER_ARG {
        return Bounded {
            examined: text,
            omitted: false,
            touches_cut: false,
        };
    }
    let mut cut = MAX_INPUT_BYTES_PER_ARG;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let examined = &text[..cut];
    let is_token_char =
        |c: char| !(c.is_ascii_whitespace() || c == '\u{b}' || c == '\'' || c == '"');
    let touches_cut = match (examined.chars().next_back(), text[cut..].chars().next()) {
        (Some(last), Some(next)) => is_token_char(last) && is_token_char(next),
        _ => false,
    };
    Bounded {
        examined,
        omitted: true,
        touches_cut,
    }
}
