//! `redact_argv`: stages 1 to 10 on an argument vector.
//!
//! One [`Scan`] runs over the kept elements joined with `\n` (which ends the
//! header and JSON rules at an element boundary), and each element keeps its
//! own range. The quote-aware split never runs over the joined text: a stray
//! quote in one element must not swallow the others. Top-level words are the
//! element ranges; quote-aware splitting is used only on command strings and
//! leftover elements (`command.rs`).

use super::bounds::{bound_input, MAX_ARGS, MAX_ARG_CHARS, MAX_TOTAL_CHARS};
use super::command::{gate, process_argv, Ctx, Mode};
use super::depth::DepthBudget;
use super::spans::{Kind, Scan};
use super::{
    hazards, headers, home, stages, tokens, uncertain, RedactError, Redacted, RULES_VERSION,
};
use crate::translator::display::strip_display_hazards;

pub(super) fn redact_argv(argv: &[String], owner_home: Option<&str>) -> Redacted {
    fail_closed(argv, try_redact_argv(argv, owner_home))
}

/// The result, or no arguments at all and `args:redactionFailed`.
pub(super) fn fail_closed(
    argv: &[String],
    result: Result<(Redacted, usize), RedactError>,
) -> Redacted {
    result
        .map(|(redacted, _)| redacted)
        .unwrap_or_else(|_| Redacted {
            args: Vec::new(),
            args_truncated: false,
            args_omitted: argv.len(),
            redactions: 0,
            rules_version: RULES_VERSION,
            withheld: vec!["args:redactionFailed"],
        })
}

pub(super) fn try_redact_argv(
    argv: &[String],
    owner_home: Option<&str>,
) -> Result<(Redacted, usize), RedactError> {
    try_redact_argv_with(argv, owner_home, DepthBudget::new(), None)
}

/// `budget` replaces the nesting budget and `limit` the work budget (tests
/// spend counters to reach a cap, and force the error path).
pub(super) fn try_redact_argv_with(
    argv: &[String],
    owner_home: Option<&str>,
    budget: DepthBudget,
    limit: Option<usize>,
) -> Result<(Redacted, usize), RedactError> {
    // Stage 1 and stage 2, step 1, per element, before any other work.
    let kept = &argv[..argv.len().min(MAX_ARGS)];
    let mut text = String::new();
    let mut segs = Vec::with_capacity(kept.len());
    let mut input = Vec::with_capacity(kept.len());
    for (i, arg) in kept.iter().enumerate() {
        let bounded = bound_input(arg);
        if i > 0 {
            text.push('\n');
        }
        let start = text.len();
        text.push_str(&hazards::strip_hazards_keep_whitespace(bounded.examined));
        segs.push(start..text.len());
        input.push((bounded.omitted, bounded.touches_cut));
    }

    let mut scan = match limit {
        Some(limit) => Scan::with_limit(&text, limit),
        None => Scan::new(&text),
    };
    scan.set_elements(&segs);
    scan.tick(text.len())?;
    // Fail closed: text the parser does not model puts everything after
    // `argv[0]` through the every-row free-text scan (`command::gate`).
    if let Some(rest) = segs.get(1) {
        let after = &text[rest.start..];
        if uncertain::text_uncertain(after)
            || segs[1..]
                .iter()
                .any(|seg| uncertain::quotes_uncertain(&text[seg.clone()]))
        {
            scan.flag_uncertain(rest.start);
        }
    }
    for (seg, &(_, touches_cut)) in segs.iter().zip(&input) {
        if touches_cut {
            let at = text[seg.clone()]
                .bytes()
                .rposition(|b| hazards::is_ws(b) || matches!(b, b'\'' | b'"'))
                .map_or(seg.start, |p| seg.start + p + 1);
            scan.mark(at, seg.end, Kind::Cut);
        }
    }
    headers::header_rule(&mut scan)?;
    headers::json_rule(&mut scan)?;
    headers::spaced_assignment_rule(&mut scan)?;

    let mut ctx = Ctx {
        s: &mut scan,
        segs: &segs,
        cmd_elem: vec![false; segs.len()],
    };
    process_argv(&mut ctx, &segs, budget, Mode::Top)?;
    gate(&mut ctx)?;
    let cmd_elem = ctx.cmd_elem;

    stages::scan_listed_flags(&mut scan, &segs)?;
    tokens::scan(&mut scan)?;
    home::scan(&mut scan, owner_home)?;
    let steps = scan.steps();
    let pieces = scan.render_segments(&segs)?;

    // Output: stage 2 step 3, the per-argument and total caps, the final strip.
    let mut out = Redacted {
        args: Vec::new(),
        args_truncated: false,
        args_omitted: argv.len() - kept.len(),
        redactions: 0,
        rules_version: RULES_VERSION,
        withheld: Vec::new(),
    };
    let mut total = 0;
    for (i, (piece, count)) in pieces.iter().enumerate() {
        let mut arg = strip_display_hazards(&normalise_whitespace(piece, cmd_elem[i]));
        if input[i].0 {
            arg.push('…');
            out.args_truncated = true;
        }
        if arg.chars().count() > MAX_ARG_CHARS {
            arg = arg.chars().take(MAX_ARG_CHARS - 1).collect();
            arg.push('…');
            out.args_truncated = true;
        }
        let chars = arg.chars().count();
        if total + chars > MAX_TOTAL_CHARS {
            out.args_omitted += pieces.len() - i;
            break;
        }
        total += chars;
        out.redactions += count;
        out.args.push(arg);
    }
    Ok((out, steps))
}

/// Stage 2, step 3. A command string keeps one space per control whitespace
/// character; any other element turns each run of them into one space.
fn normalise_whitespace(piece: &str, command_string: bool) -> String {
    let mut out = String::with_capacity(piece.len());
    let mut in_run = false;
    for c in piece.chars() {
        if matches!(c, '\n' | '\r' | '\t' | '\u{b}' | '\u{c}') {
            if command_string || !in_run {
                out.push(' ');
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}
