//! Unit tests for the small pieces: names, hazards, splitters, bounds.

use super::bounds::{bound_input, MAX_INPUT_BYTES_PER_ARG};
use super::hazards::strip_hazards_keep_whitespace;
use super::names::is_sensitive_name;
use super::split::{inner_range, plain_split, quote_split};

fn words<'a>(text: &'a str, ranges: &[std::ops::Range<usize>]) -> Vec<&'a str> {
    ranges.iter().map(|r| &text[r.clone()]).collect()
}

#[test]
fn sensitive_names_strong_stems_match_as_substrings() {
    for n in [
        "password",
        "DB_PASSWORD",
        "passwd",
        "passphrase",
        "clientsecret",
        "--clientSecret",
        "awsSecretAccessKey",
        "X-Auth-Token",
        "--access-tokens",
        "tokenizer",
        "apikey",
        "api_key",
        "APIKey",
        "X-Api-Key",
        "credentials",
        "--no-password",
    ] {
        assert!(is_sensitive_name(n), "{n} should be sensitive");
    }
}

#[test]
fn sensitive_names_weak_names_match_as_whole_segments() {
    for n in [
        "key",
        "pass",
        "pwd",
        "sig",
        "signature",
        "auth",
        "authorization",
        "session",
        "cookie",
        "bearer",
        "private",
        "ssh_key",
        "Pwd",
        "--key",
        "Set-Cookie",
        "sessionId",
        "privateKey",
    ] {
        assert!(is_sensitive_name(n), "{n} should be sensitive");
    }
}

#[test]
fn weak_names_do_not_match_inside_a_longer_segment() {
    for n in [
        "keyboard",
        "--passive",
        "--author",
        "monkey",
        "passenger",
        "design",
        "sigma",
        "user",
        "host",
        "p",
        "-p",
        "port",
        "dbname",
        "x",
        "",
    ] {
        assert!(!is_sensitive_name(n), "{n} should not be sensitive");
    }
}

#[test]
fn flag_only_extras_need_a_leading_dash() {
    for n in [
        "-storepass",
        "-keypass",
        "-passin",
        "-passout",
        "--bypass",
        "-pass",
    ] {
        assert!(is_sensitive_name(n), "{n} should be sensitive");
    }
    // The same words as plain names (an assignment or query key) do not hit.
    for n in ["storepass", "keypass", "passin", "passout", "bypass"] {
        assert!(!is_sensitive_name(n), "{n} should not be sensitive");
    }
}

#[test]
fn hazard_strip_keeps_control_whitespace_and_never_joins_words() {
    let s = strip_hazards_keep_whitespace(
        "a\u{200b}b\nc\td\re\u{b}f\u{c}g\u{1b}[0m\u{0}h\u{202e}i\u{2028}j",
    );
    // The ANSI sequence goes whole, a NUL becomes a space, U+2028 a newline,
    // and the zero-width and bidi characters are deleted.
    assert_eq!(s, "ab\nc\td\re\u{b}f\u{c}g hi\nj");
}

#[test]
fn hazard_strip_removes_a_hazard_inside_a_word() {
    assert_eq!(
        strip_hazards_keep_whitespace("--pass\u{200b}word"),
        "--password"
    );
}

#[test]
fn quote_split_groups_quotes_and_keeps_them_in_the_word() {
    let t = "a 'b c' \"d e\"  f\tg\nh";
    let s = quote_split(t);
    assert!(s.balanced);
    assert_eq!(
        words(t, &s.words),
        vec!["a", "'b c'", "\"d e\"", "f", "g", "h"]
    );
}

#[test]
fn quote_split_joins_a_quote_in_the_middle_of_a_word() {
    let t = "password='a b' host=h";
    let s = quote_split(t);
    assert_eq!(words(t, &s.words), vec!["password='a b'", "host=h"]);
}

#[test]
fn quote_split_never_fails_on_an_unclosed_quote() {
    let t = "couldn't auth x";
    let s = quote_split(t);
    assert!(!s.balanced);
    assert_eq!(words(t, &s.words), vec!["couldn't auth x"]);
}

#[test]
fn quote_split_honours_backslash_outside_single_quotes() {
    let t = r#"a\ b "c\" d" e"#;
    let s = quote_split(t);
    assert!(s.balanced);
    assert_eq!(words(t, &s.words), vec![r"a\ b", r#""c\" d""#, "e"]);
}

#[test]
fn plain_split_ignores_quotes() {
    let t = "couldn't 'a b'\tc";
    assert_eq!(words(t, &plain_split(t)), vec!["couldn't", "'a", "b'", "c"]);
}

#[test]
fn inner_range_drops_one_matching_outer_quote_pair() {
    let t = "'abc' \"d\" 'e";
    let s = quote_split(t);
    let inner: Vec<&str> = s
        .words
        .iter()
        .map(|w| &t[inner_range(t, w.clone())])
        .collect();
    assert_eq!(inner, vec!["abc", "d", "e"]);
}

#[test]
fn splitters_survive_multibyte_text() {
    let t = "é 'ü ö' \u{1F600}\\";
    let s = quote_split(t);
    assert_eq!(s.words.len(), 3);
    for w in s.words.iter().chain(plain_split(t).iter()) {
        assert!(t.is_char_boundary(w.start) && t.is_char_boundary(w.end));
    }
}

#[test]
fn bound_leaves_short_input_alone() {
    let b = bound_input("short");
    assert_eq!(
        (b.examined, b.omitted, b.touches_cut),
        ("short", false, false)
    );
    let exact = "a".repeat(MAX_INPUT_BYTES_PER_ARG);
    let b = bound_input(&exact);
    assert_eq!(
        (b.examined.len(), b.omitted),
        (MAX_INPUT_BYTES_PER_ARG, false)
    );
}

#[test]
fn bound_flags_a_token_that_runs_across_the_cut() {
    let t = format!("cmd {}", "T".repeat(MAX_INPUT_BYTES_PER_ARG));
    let b = bound_input(&t);
    assert_eq!(b.examined.len(), MAX_INPUT_BYTES_PER_ARG);
    assert!(b.omitted && b.touches_cut);
}

#[test]
fn bound_does_not_flag_a_cut_that_lands_on_whitespace() {
    // The examined text ends with a space.
    let t = format!("{}TAIL", "w ".repeat(MAX_INPUT_BYTES_PER_ARG / 2));
    let b = bound_input(&t);
    assert!(b.omitted && !b.touches_cut);
    // The token ends exactly at the cut and the next byte is a space.
    let t = format!("{}ww tail", "w ".repeat(MAX_INPUT_BYTES_PER_ARG / 2 - 1));
    let b = bound_input(&t);
    assert_eq!(b.examined.len(), MAX_INPUT_BYTES_PER_ARG);
    assert!(b.omitted && !b.touches_cut);
}

#[test]
fn bound_snaps_to_a_char_boundary() {
    // `é` is two bytes and straddles the cap.
    let t = format!("{}é tail", "a".repeat(MAX_INPUT_BYTES_PER_ARG - 1));
    let b = bound_input(&t);
    assert_eq!(b.examined.len(), MAX_INPUT_BYTES_PER_ARG - 1);
    assert!(b.omitted && b.touches_cut);
}
