//! Checks for a GUI-sourced `regexp` operator's pattern.
//!
//! opensnitchd compiles the pattern with Go's RE2 `regexp`, after
//! lowercasing it when `sensitive` is false (`operator.go` `Compile`), and
//! matches it unanchored. Rust's `regex` is close to RE2 but not the same
//! dialect, so a pattern is walked as a `regex_syntax` AST (never scanned as
//! text: `\\D` is a backslash and a `D`, not `\D`) and refused when:
//!
//! - it is empty: an empty pattern matches every connection, and a GUI
//!   rule's missing `data` arrives as `""`;
//! - it is case-insensitive and lowercasing changes what it means. `\D`,
//!   `\S`, `\W` and `\B` become `\d`, `\s`, `\w` and `\b`, so `^\D*$` turns
//!   into `^\d*$` and matches the empty `dest.host` of every bare-IP
//!   connection; `\A` becomes the bell character. `\p`/`\P` classes are
//!   refused too: Go's class names are case-sensitive and capitalized, so a
//!   lowercased one never compiles there, while Rust matches names loosely;
//! - it is case-insensitive and has a U+0130 (`İ`): Go lowercases it to `i`,
//!   Rust to two characters, so the pattern checked here would not be the one
//!   the daemon runs;
//! - it uses syntax Go doesn't share: a repetition count over 1000 (nested
//!   counts multiply) or written with a space or a leading zero (literal text
//!   in Go), a group name beyond letters, digits and `_`, a repetition of a
//!   repetition (`a{2}{3}`), class set operations (`&&`, `--`, `~~`), a longer class starting `[--` or `[]-` (a range
//!   in Go), nested classes, flags other than
//!   `i`, `m`, `s` and `U`, the `\<`/`\>`/`\b{…}` assertions, `\u`/`\U`
//!   escapes, or `\p{name=value}` properties;
//! - it matches every host: the daemon searches unanchored, so a pattern
//!   with no `^`/`$`/`\b` that can match the empty string (`a*`, `x?`,
//!   `.*`) matches everywhere, and so does an anchored one such as `^` or
//!   `^a*`, caught by probing a few hosts. `^$` (the daemon's documented
//!   match for an empty `dest.host`) is kept;
//! - its compiled program is over 1 MiB ("too complex").
//!
//! Errors are fixed text: `regex_syntax` and `regex` errors quote the
//! pattern, which is client-supplied.

use std::borrow::Cow;

use regex_syntax::ast::{
    self, parse::ParserBuilder, AssertionKind, Ast, ClassSet, ClassSetBinaryOp, ClassSetItem,
    ClassUnicodeKind, Flag, Flags, FlagsItemKind, GroupKind, HexLiteralKind, Literal, LiteralKind,
    RepetitionKind, RepetitionRange,
};
use regex_syntax::hir::translate::Translator;

/// Go's `regexp/syntax` refuses a larger `{n,m}` count.
const MAX_REPEAT: u32 = 1000;
/// Cap on the compiled program, well under `regex`'s 10 MiB default.
const SIZE_LIMIT: usize = 1 << 20;

const INVALID: &str = "operator data is not a valid regular expression";
const TOO_COMPLEX: &str = "operator data is a regular expression too complex to check";
const UNANCHORED_EMPTY: &str = "this regular expression matches every connection: it can match \
     an empty string and has no ^, $ or \\b anchor";
const MATCHES_EVERY_HOST: &str = "this regular expression matches every connection, even with its \
     anchors";
/// Hosts a pattern that matches everything matches; `^$` fails on "a",
/// `^(|a|\.)$` on "example.com".
const MATCH_ALL_PROBES: [&str; 4] = ["", "a", ".", "example.com"];
const CASE_CHANGES_MEANING: &str = "a case-insensitive regular expression can't use \\D, \\S, \
     \\W, \\B or \\A: the firewall service lowercases the pattern, which changes their meaning";
const CASE_BREAKS_CLASS: &str = "a case-insensitive regular expression can't use \\p or \\P \
     classes: the firewall service lowercases the pattern, which breaks the class name";

const CASE_DIFFERS: &str = "a case-insensitive regular expression can't use the letter \u{130}: \
     the firewall service lowercases it to a plain i";

pub(super) fn validate_regexp(data: &str, sensitive: bool) -> Result<(), String> {
    if data.is_empty() {
        return Err("an empty regular expression matches every connection".to_string());
    }
    if !sensitive {
        if data.contains('\u{130}') {
            return Err(CASE_DIFFERS.to_string());
        }
        // The pattern as written: once lowercased, `\D` already reads `\d`.
        ast::visit(&parse(data)?, CaseFoldCheck).map_err(str::to_string)?;
    }
    let effective = if sensitive {
        Cow::Borrowed(data)
    } else {
        Cow::Owned(go_lowercase(data))
    };
    let ast = parse(&effective)?;
    ast::visit(
        &ast,
        DialectCheck {
            pattern: &effective,
        },
    )
    .map_err(str::to_string)?;
    if !repeats_fit(&ast, MAX_REPEAT) {
        return Err(REPEAT_TOO_LARGE.to_string());
    }
    let hir = Translator::new()
        .translate(&effective, &ast)
        .map_err(|_| INVALID.to_string())?;
    let can_match_empty = hir.properties().minimum_len() == Some(0);
    if can_match_empty && hir.properties().look_set().is_empty() {
        return Err(UNANCHORED_EMPTY.to_string());
    }
    let compiled = regex::RegexBuilder::new(&effective)
        .size_limit(SIZE_LIMIT)
        .build()
        .map_err(|e| match e {
            regex::Error::CompiledTooBig(_) => TOO_COMPLEX.to_string(),
            _ => INVALID.to_string(),
        })?;
    // Anchored, but still everywhere: `^`, `$`, `^a*`, `(?:^|a)`.
    if can_match_empty && MATCH_ALL_PROBES.iter().all(|host| compiled.is_match(host)) {
        return Err(MATCHES_EVERY_HOST.to_string());
    }
    Ok(())
}

/// Go's `strings.ToLower`: letter by letter, so a final `Σ` is `σ`.
pub(super) fn go_lowercase(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn parse(pattern: &str) -> Result<Ast, String> {
    ParserBuilder::new()
        .build()
        .parse(pattern)
        .map_err(|_| INVALID.to_string())
}

/// Escapes whose meaning changes when the daemon lowercases the pattern.
struct CaseFoldCheck;

impl ast::Visitor for CaseFoldCheck {
    type Output = ();
    type Err = &'static str;

    fn finish(self) -> Result<(), &'static str> {
        Ok(())
    }

    fn visit_pre(&mut self, ast: &Ast) -> Result<(), &'static str> {
        match ast {
            Ast::ClassPerl(class) if class.negated => Err(CASE_CHANGES_MEANING),
            Ast::Assertion(assertion)
                if matches!(
                    assertion.kind,
                    AssertionKind::NotWordBoundary | AssertionKind::StartText
                ) =>
            {
                Err(CASE_CHANGES_MEANING)
            }
            Ast::ClassUnicode(_) => Err(CASE_BREAKS_CLASS),
            _ => Ok(()),
        }
    }

    fn visit_class_set_item_pre(&mut self, item: &ClassSetItem) -> Result<(), &'static str> {
        match item {
            ClassSetItem::Perl(class) if class.negated => Err(CASE_CHANGES_MEANING),
            ClassSetItem::Unicode(_) => Err(CASE_BREAKS_CLASS),
            _ => Ok(()),
        }
    }
}

/// Syntax Rust's `regex` accepts but Go's RE2 refuses or reads differently.
struct DialectCheck<'a> {
    pattern: &'a str,
}

impl ast::Visitor for DialectCheck<'_> {
    type Output = ();
    type Err = &'static str;

    fn finish(self) -> Result<(), &'static str> {
        Ok(())
    }

    fn visit_pre(&mut self, ast: &Ast) -> Result<(), &'static str> {
        match ast {
            Ast::Flags(set) => check_flags(&set.flags),
            Ast::Group(group) => match &group.kind {
                GroupKind::NonCapturing(flags) => check_flags(flags),
                GroupKind::CaptureName { name, .. }
                    if !name
                        .name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
                {
                    Err("a regular expression's group names can only use a-z, 0-9 and _")
                }
                _ => Ok(()),
            },
            Ast::Repetition(repetition) if matches!(*repetition.ast, Ast::Repetition(_)) => {
                Err("a regular expression can't repeat a repetition; put the first in (?:...)")
            }
            Ast::Repetition(repetition)
                if !counts_as_go(
                    &self.pattern[repetition.op.span.start.offset..repetition.op.span.end.offset],
                ) =>
            {
                Err("a regular expression's counts can't have spaces or leading zeros")
            }
            Ast::Repetition(repetition) => match &repetition.op.kind {
                RepetitionKind::Range(
                    RepetitionRange::Exactly(n) | RepetitionRange::AtLeast(n),
                ) if *n > MAX_REPEAT => Err(REPEAT_TOO_LARGE),
                RepetitionKind::Range(RepetitionRange::Bounded(min, max))
                    if *min > MAX_REPEAT || *max > MAX_REPEAT =>
                {
                    Err(REPEAT_TOO_LARGE)
                }
                _ => Ok(()),
            },
            Ast::Assertion(assertion) => match assertion.kind {
                AssertionKind::StartLine
                | AssertionKind::EndLine
                | AssertionKind::StartText
                | AssertionKind::EndText
                | AssertionKind::WordBoundary
                | AssertionKind::NotWordBoundary => Ok(()),
                _ => Err("a regular expression can't use \\<, \\> or \\b{...}"),
            },
            Ast::Literal(literal) => check_literal(literal),
            Ast::ClassUnicode(class) => check_unicode_class(&class.kind),
            Ast::ClassBracketed(class) => check_class_start(&class.kind),
            _ => Ok(()),
        }
    }

    fn visit_class_set_item_pre(&mut self, item: &ClassSetItem) -> Result<(), &'static str> {
        match item {
            ClassSetItem::Bracketed(_) => Err("a regular expression can't nest [...] classes"),
            ClassSetItem::Literal(literal) => check_literal(literal),
            ClassSetItem::Range(range) => {
                check_literal(&range.start).and_then(|()| check_literal(&range.end))
            }
            ClassSetItem::Unicode(class) => check_unicode_class(&class.kind),
            _ => Ok(()),
        }
    }

    fn visit_class_set_binary_op_pre(
        &mut self,
        _op: &ClassSetBinaryOp,
    ) -> Result<(), &'static str> {
        Err("a regular expression can't use class set operations (&&, --, ~~)")
    }
}

const REPEAT_TOO_LARGE: &str = "a regular expression repetition count is over 1000";

/// Whether nested counts multiply to at most `budget`, as Go's
/// `repeatIsValid`: an unbounded count weighs its minimum, `*` and `+`
/// nothing. A `{0}` hides its contents from the counts around it, but Go
/// already checked them on their own. The parser bounds the depth.
fn repeats_fit(ast: &Ast, budget: u32) -> bool {
    match ast {
        Ast::Group(group) => repeats_fit(&group.ast, budget),
        Ast::Concat(concat) => concat.asts.iter().all(|a| repeats_fit(a, budget)),
        Ast::Alternation(alternation) => alternation.asts.iter().all(|a| repeats_fit(a, budget)),
        Ast::Repetition(repetition) => {
            let count = match &repetition.op.kind {
                RepetitionKind::Range(RepetitionRange::Exactly(0))
                | RepetitionKind::Range(RepetitionRange::Bounded(_, 0)) => {
                    return repeats_fit(&repetition.ast, MAX_REPEAT);
                }
                RepetitionKind::Range(
                    RepetitionRange::Exactly(n)
                    | RepetitionRange::AtLeast(n)
                    | RepetitionRange::Bounded(_, n),
                ) => *n,
                _ => 1,
            };
            count <= budget && repeats_fit(&repetition.ast, budget / count.max(1))
        }
        _ => true,
    }
}

/// Whether Go reads this repetition operator as one: a `{…}` with a space or
/// a leading zero is literal text there.
fn counts_as_go(operator: &str) -> bool {
    let Some(counts) = operator.strip_prefix('{') else {
        return true;
    };
    let counts = counts.trim_end_matches('?').trim_end_matches('}');
    counts.split(',').all(|count| {
        count.bytes().all(|b| b.is_ascii_digit()) && (count.len() < 2 || !count.starts_with('0'))
    })
}

/// A class starting `[--` or `[]-` with more after it: Go reads a range from
/// that first character, Rust two single characters.
fn check_class_start(set: &ClassSet) -> Result<(), &'static str> {
    let written = |item: Option<&ClassSetItem>, any: &[char]| {
        matches!(item, Some(ClassSetItem::Literal(l))
            if l.kind == LiteralKind::Verbatim && any.contains(&l.c))
    };
    match set {
        ClassSet::Item(ClassSetItem::Union(union))
            if written(union.items.first(), &['-', ']'])
                && written(union.items.get(1), &['-'])
                && union.items.len() > 2 =>
        {
            Err("a regular expression can't start a class with [-- or []-; escape the -")
        }
        _ => Ok(()),
    }
}

fn check_flags(flags: &Flags) -> Result<(), &'static str> {
    let all_shared = flags.items.iter().all(|item| {
        matches!(
            item.kind,
            FlagsItemKind::Negation
                | FlagsItemKind::Flag(
                    Flag::CaseInsensitive
                        | Flag::MultiLine
                        | Flag::DotMatchesNewLine
                        | Flag::SwapGreed
                )
        )
    });
    if all_shared {
        Ok(())
    } else {
        Err("a regular expression can only use the i, m, s and U flags")
    }
}

fn check_literal(literal: &Literal) -> Result<(), &'static str> {
    match literal.kind {
        LiteralKind::HexFixed(HexLiteralKind::UnicodeShort | HexLiteralKind::UnicodeLong)
        | LiteralKind::HexBrace(HexLiteralKind::UnicodeShort | HexLiteralKind::UnicodeLong) => {
            Err("a regular expression can't use \\u or \\U escapes; use \\x{...}")
        }
        _ => Ok(()),
    }
}

fn check_unicode_class(kind: &ClassUnicodeKind) -> Result<(), &'static str> {
    match kind {
        ClassUnicodeKind::NamedValue { .. } => {
            Err("a regular expression can't use \\p{name=value} classes")
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::validate_regexp;

    fn insensitive(pattern: &str) -> Result<(), String> {
        validate_regexp(pattern, false)
    }

    fn sensitive(pattern: &str) -> Result<(), String> {
        validate_regexp(pattern, true)
    }

    /// Go lowercases U+0130 to a plain `i`, Rust to two characters, so the
    /// two would read different patterns.
    #[test]
    fn a_letter_go_lowercases_differently_is_refused_unless_sensitive() {
        for pattern in [
            "\u{130}?",
            "\u{130}*",
            "^\u{130}stanbul\\.example$",
            "[\u{130}]",
        ] {
            assert!(insensitive(pattern).is_err(), "{pattern}");
        }
        assert_eq!(sensitive("^\u{130}stanbul$"), Ok(()));
        assert_eq!(insensitive("^istanbul$"), Ok(()));
    }

    /// Go lowercases letter by letter; Rust's `str::to_lowercase` turns a
    /// final `Σ` into `ς`, which would make this range look valid.
    #[test]
    fn a_pattern_is_lowercased_letter_by_letter_as_go_does() {
        assert!(insensitive("^[\u{391}\u{3a3}-\u{3c2}]$").is_err());
    }

    /// Go reads `[--z]` as the range from `-` to `z`, nearly every
    /// character; Rust as the two characters `-` and `z`.
    #[test]
    fn a_class_go_reads_as_a_range_is_refused() {
        for pattern in ["^[--z]+$", "^[^--z]+$", "^[]-z]+$", "^a(?:b|[--z])$"] {
            assert!(sensitive(pattern).is_err(), "{pattern}");
            assert!(insensitive(pattern).is_err(), "{pattern}");
        }
        for pattern in [
            "^[-a]+$",
            "^[a-]+$",
            "^[]a]+$",
            r"^[\--z]+$",
            r"^[a\-z]+$",
            "^[a-z-]+$",
            "^a[--]b$",
            "^a[]-]b$",
        ] {
            assert_eq!(sensitive(pattern), Ok(()), "{pattern}");
        }
    }

    /// Go reads `a{01}` and `a{ 2 }` as literal text, Rust as a count.
    #[test]
    fn counts_go_reads_as_text_are_refused() {
        for pattern in [
            "^a{01}$",
            "^a{1,02}$",
            "^a{ 2 }$",
            "^a{2, 3}$",
            "^(?:ab{00})$",
            "^a{,3}$",
        ] {
            assert!(sensitive(pattern).is_err(), "{pattern}");
        }
        for pattern in ["^a{0}b$", "^a{0,1}b$", "^a{10}$", "^a{2,}?$"] {
            assert_eq!(sensitive(pattern), Ok(()), "{pattern}");
        }
    }

    #[test]
    fn group_names_go_refuses_are_refused() {
        for pattern in ["^(?P<a.b>x)$", "^(?P<\u{e9}>x)$", "^(?P<a[0]>x)$"] {
            assert!(sensitive(pattern).is_err(), "{pattern}");
        }
        assert_eq!(sensitive("^(?P<name_1>x)$"), Ok(()));
    }

    /// Go refuses a repetition of a repetition, and counts that multiply to
    /// more than 1000. A group makes the first one legal.
    #[test]
    fn repetitions_go_refuses_are_refused() {
        for pattern in [
            "^a{2}{3}$",
            "^a**$",
            "^a+*$",
            "^(?:a{100}){11}$",
            "^(?:(?:a{10}){10}b){11}$",
            "^(?:(?:a{100})*){11}$",
            "^(?:(?:a{100}){11}){0}b$",
        ] {
            assert!(sensitive(pattern).is_err(), "{pattern}");
        }
        for pattern in [
            "^(?:a{2}){3}$",
            "^(?:a{100}){10}$",
            "^a{1000}$",
            "^a+?$",
            "^a{2,3}?$",
            "^a{100}b{100}$",
        ] {
            assert_eq!(sensitive(pattern), Ok(()), "{pattern}");
        }
    }

    #[test]
    fn an_empty_pattern_is_refused_but_an_anchored_empty_match_is_not() {
        assert!(insensitive("").is_err());
        assert!(sensitive("").is_err());
        assert_eq!(insensitive("^$"), Ok(()));
    }

    #[test]
    fn escapes_that_lowercasing_changes_are_refused_when_insensitive() {
        for pattern in [
            r"^\D+$",
            r"\S+",
            r"a\Wb",
            r"a\B",
            r"\Aexample",
            r"[\D]",
            r"[^\W]",
            r"[a\S]",
        ] {
            assert!(insensitive(pattern).is_err(), "{pattern}");
            assert_eq!(sensitive(pattern), Ok(()), "{pattern} keeps its meaning");
        }
    }

    #[test]
    fn unicode_classes_are_refused_when_insensitive() {
        for pattern in [r"\pL", r"\p{Greek}", r"\P{Greek}", r"[\pN]"] {
            assert!(insensitive(pattern).is_err(), "{pattern}");
            assert_eq!(sensitive(pattern), Ok(()), "{pattern}");
        }
    }

    #[test]
    fn the_walk_reads_escapes_not_text() {
        // A literal backslash followed by `D` is not `\D`.
        assert_eq!(insensitive(r"\\D"), Ok(()));
        assert_eq!(insensitive(r"[\\D]"), Ok(()));
        assert_eq!(insensitive(r"^\d\s\w\b\z$"), Ok(()));
        assert_eq!(
            insensitive(r"^(?:[^.]+\.)*example\.com$"),
            Ok(()),
            "the verdict builder's pattern"
        );
    }

    #[test]
    fn repetition_counts_over_1000_are_refused() {
        for pattern in ["a{1001}", "a{1001,}", "a{2,1001}", "a{1001,1002}"] {
            assert!(sensitive(pattern).is_err(), "{pattern}");
        }
        assert_eq!(sensitive("a{1000}"), Ok(()));
        assert_eq!(sensitive("ba{0,1000}"), Ok(()));
    }

    #[test]
    fn class_set_operations_and_nested_classes_are_refused() {
        for pattern in ["[a-z&&b]", "[a-z--b]", "[a-z~~b]", "[a[bc]]", "[^[a]]"] {
            assert!(sensitive(pattern).is_err(), "{pattern}");
        }
        assert_eq!(
            sensitive("[[:alpha:]]"),
            Ok(()),
            "an ASCII class isn't nesting"
        );
        assert_eq!(sensitive("[^a-z0-9.]"), Ok(()));
    }

    #[test]
    fn only_go_flags_are_accepted() {
        for pattern in ["(?x)a", "(?u)a", "(?R)a", "(?ix:a)", "(?-u)a"] {
            assert!(sensitive(pattern).is_err(), "{pattern}");
        }
        for pattern in ["(?i)a", "(?ims)a", "(?U)a+", "(?i-s:a.)", "(?sU)a"] {
            assert_eq!(sensitive(pattern), Ok(()), "{pattern}");
        }
        // Lowercased, `(?U)` reads `(?u)`, which Go doesn't have.
        assert!(insensitive("(?U)a+").is_err());
    }

    #[test]
    fn rust_only_escapes_are_refused() {
        for pattern in [
            r"\<a",
            r"a\>",
            r"\b{start}a",
            r"\b{end}",
            r"\u0041",
            r"\U00000041",
            r"\u{41}",
            r"[\u0041]",
            r"\p{sc=Greek}",
            r"[\p{sc=Greek}]",
        ] {
            assert!(sensitive(pattern).is_err(), "{pattern}");
        }
        assert_eq!(sensitive(r"\x41\x{41}[\x41-\x{5A}]"), Ok(()));
    }

    #[test]
    fn a_pattern_over_the_size_limit_is_refused() {
        let pattern = &"[a-z]{1000}".repeat(20);
        assert!(regex::Regex::new(pattern).is_ok(), "fits regex's default");
        let err = sensitive(pattern).unwrap_err();
        assert!(err.contains("too complex"), "{err}");
    }

    #[test]
    fn an_unanchored_pattern_that_can_match_empty_is_refused() {
        // The daemon matches unanchored: an empty match fits every host.
        for pattern in [
            "a*", "x?", "(|a)", ".*", "(?:)", "a{0,5}", "(?:a|b)*", "[a-z]*",
        ] {
            for result in [sensitive(pattern), insensitive(pattern)] {
                let err = result.unwrap_err();
                assert!(err.contains("no ^, $ or"), "{pattern}: {err}");
            }
        }
    }

    #[test]
    fn an_anchored_pattern_that_still_matches_every_host_is_refused() {
        for pattern in ["^", "$", "^a*", "a*$", "(?m)^", "^.*", "^.*$", "(?:^|a)"] {
            let err = sensitive(pattern).unwrap_err();
            assert!(err.contains("even with its anchors"), "{pattern}: {err}");
        }
    }

    #[test]
    fn anchored_or_non_empty_patterns_are_kept() {
        // `^$` is the daemon's documented match for an empty dest.host.
        for pattern in [
            "^$",
            "^a*$",
            r"\b",
            "^a",
            "a+",
            "^(|a|\\.)$",
            r"^(?:[^.]+\.)*example\.com$",
        ] {
            assert_eq!(sensitive(pattern), Ok(()), "{pattern}");
            assert_eq!(insensitive(pattern), Ok(()), "{pattern}");
        }
    }

    #[test]
    fn errors_never_quote_the_pattern() {
        for pattern in [
            r"(MARKER",
            r"\DMARKER",
            "MARKER{1001}",
            r"\pMARKER",
            "[MARKER&&a]",
        ] {
            let err = insensitive(pattern).unwrap_err();
            assert!(!err.contains("MARKER") && !err.contains("marker"), "{err}");
        }
    }
}
