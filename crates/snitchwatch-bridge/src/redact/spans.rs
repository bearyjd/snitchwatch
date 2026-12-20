//! The span set every rule writes into, and the single render at the end.
//!
//! Rules do not rewrite text. They report byte ranges of one canonical string
//! (the hazard-stripped input), each with a kind. Two splits of the same line
//! (issue #485, M2) can then both report, and the union is what is hidden.

use super::bounds::{STEP_LIMIT_BASE, STEP_LIMIT_PER_BYTE};
use super::RedactError;

pub(super) const SECRET: &str = "[redacted]";
pub(super) const CUT: &str = "[redacted: cut]";
pub(super) const LOOKS: &str = "[redacted: looks like a secret]";

/// What a span becomes. Lower discriminant wins when spans overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Cut,
    Secret,
    Looks,
    /// A home-path rewrite, with its replacement. Never counted as a redaction.
    Home(&'static str),
}

impl Kind {
    fn text(self) -> &'static str {
        match self {
            Kind::Cut => CUT,
            Kind::Secret => SECRET,
            Kind::Looks => LOOKS,
            Kind::Home(t) => t,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Span {
    start: usize,
    end: usize,
    kind: Kind,
}

/// The text being scanned, the spans found so far and the work counter.
pub(super) struct Scan<'a> {
    pub text: &'a str,
    pub bytes: &'a [u8],
    spans: Vec<Span>,
    steps: usize,
    limit: usize,
    /// Where the `\n` that joins argv elements sit (empty for free text).
    joins: Vec<usize>,
    /// The text is an argv (`set_elements` was called).
    elements: bool,
    /// The first offset the parser met something it cannot model with
    /// certainty (see `uncertain.rs`): everything from there on is read as
    /// free text with every row.
    uncertain: Option<usize>,
}

impl<'a> Scan<'a> {
    pub fn new(text: &'a str) -> Self {
        Self::with_limit(text, STEP_LIMIT_BASE + STEP_LIMIT_PER_BYTE * text.len())
    }

    pub fn with_limit(text: &'a str, limit: usize) -> Self {
        Self {
            text,
            bytes: text.as_bytes(),
            spans: Vec::new(),
            steps: 0,
            limit,
            joins: Vec::new(),
            elements: false,
            uncertain: None,
        }
    }

    /// Record that the parser is not certain from `at` on.
    pub fn flag_uncertain(&mut self, at: usize) {
        self.uncertain = Some(self.uncertain.map_or(at, |u| u.min(at)));
    }

    pub fn uncertain_from(&self) -> Option<usize> {
        self.uncertain
    }

    /// The text is argv elements joined with `\n`: `segs` are their ranges.
    pub fn set_elements(&mut self, segs: &[std::ops::Range<usize>]) {
        self.joins = segs.iter().skip(1).map(|r| r.start - 1).collect();
        self.elements = true;
    }

    /// A line break inside an argv element (not the `\n` that joins two).
    /// A rule that stops at the end of a line must not stop here: spec stage 2
    /// reads control whitespace in a plain element as a space.
    pub fn is_soft_break(&self, at: usize) -> bool {
        self.elements
            && matches!(self.bytes.get(at), Some(b'\n' | b'\r'))
            && self.joins.binary_search(&at).is_err()
    }

    /// End of the argv element that holds `at` (the position of a join gives
    /// that join), or `None` for free text.
    pub fn element_end(&self, at: usize) -> Option<usize> {
        self.elements.then(|| {
            let i = self.joins.partition_point(|&j| j < at);
            self.joins.get(i).copied().unwrap_or(self.text.len())
        })
    }

    /// The argv element after the join at `at`, when `at` is one.
    pub fn next_element(&self, at: usize) -> Option<std::ops::Range<usize>> {
        let i = self.joins.binary_search(&at).ok()?;
        let end = self.joins.get(i + 1).copied().unwrap_or(self.text.len());
        Some(at + 1..end)
    }

    /// Count `n` units of work; fail closed past the budget.
    pub fn tick(&mut self, n: usize) -> Result<(), RedactError> {
        self.steps = self.steps.saturating_add(n);
        if self.steps > self.limit {
            return Err(RedactError::StepBudget);
        }
        Ok(())
    }

    pub fn steps(&self) -> usize {
        self.steps
    }

    /// Hide `start..end` (a no-op when empty). The ends are snapped outward to
    /// char boundaries, so a bug can over-hide but never panic.
    pub fn mark(&mut self, start: usize, end: usize, kind: Kind) {
        let end = end.min(self.text.len());
        if start >= end {
            return;
        }
        let (mut s, mut e) = (start, end);
        while !self.text.is_char_boundary(s) {
            s -= 1;
        }
        while !self.text.is_char_boundary(e) {
            e += 1;
        }
        self.spans.push(Span {
            start: s,
            end: e,
            kind,
        });
    }

    pub fn secret(&mut self, start: usize, end: usize) {
        self.mark(start, end, Kind::Secret);
    }

    /// The spans sorted and merged (touching spans join, the strongest kind wins).
    fn merged(&mut self) -> Vec<Span> {
        self.spans.sort_by_key(|s| (s.start, s.kind));
        let mut merged: Vec<Span> = Vec::with_capacity(self.spans.len());
        for s in std::mem::take(&mut self.spans) {
            match merged.last_mut() {
                Some(last) if s.start <= last.end => {
                    last.end = last.end.max(s.end);
                    last.kind = last.kind.min(s.kind);
                }
                _ => merged.push(s),
            }
        }
        merged
    }

    /// Render each `segs` range alone (an argv element), clipping the spans to
    /// it, so the output always lines up with the input. Control whitespace is
    /// left as it is: the caller maps it. Each piece comes with the number of
    /// values hidden in it (home rewrites do not count).
    pub fn render_segments(
        mut self,
        segs: &[std::ops::Range<usize>],
    ) -> Result<Vec<(String, usize)>, RedactError> {
        let merged = self.merged();
        let mut first = 0;
        let mut pieces = Vec::with_capacity(segs.len());
        for seg in segs {
            while first < merged.len() && merged[first].end <= seg.start {
                first += 1;
            }
            let (mut out, mut count, mut pos) = (String::new(), 0, seg.start);
            for s in merged[first..].iter().take_while(|s| s.start < seg.end) {
                let (a, b) = (s.start.max(seg.start), s.end.min(seg.end));
                if a >= b {
                    // The span only touches this element (an empty one).
                    continue;
                }
                out.push_str(self.text.get(pos..a).ok_or(RedactError::Internal)?);
                out.push_str(s.kind.text());
                count += usize::from(!matches!(s.kind, Kind::Home(_)));
                pos = b;
            }
            out.push_str(self.text.get(pos..seg.end).ok_or(RedactError::Internal)?);
            pieces.push((out, count));
        }
        Ok(pieces)
    }

    /// Merge overlapping or touching spans (the strongest kind wins) and render.
    /// Control whitespace becomes one space each. Returns the text and the
    /// number of hidden values (home rewrites do not count).
    pub fn render(mut self) -> Result<(String, usize), RedactError> {
        let merged = self.merged();
        let mut out = String::with_capacity(self.text.len());
        let mut pos = 0;
        let mut count = 0;
        for s in &merged {
            out.push_str(self.text.get(pos..s.start).ok_or(RedactError::Internal)?);
            out.push_str(s.kind.text());
            if !matches!(s.kind, Kind::Home(_)) {
                count += 1;
            }
            pos = s.end;
        }
        out.push_str(self.text.get(pos..).ok_or(RedactError::Internal)?);
        let out = out
            .chars()
            .map(|c| {
                if matches!(c, '\n' | '\r' | '\t' | '\u{b}' | '\u{c}') {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        Ok((out, count))
    }
}
