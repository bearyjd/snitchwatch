//! `redact_text`: the leaf-rule corpus, the M2 cases, the cut and the limits.

use super::bounds::{
    MAX_INPUT_BYTES_PER_ARG, MAX_TOTAL_CHARS, STEP_LIMIT_BASE, STEP_LIMIT_PER_BYTE,
};
use super::{redact_text, try_redact_text, RedactError, FAILED_MARKER};
use proptest::prelude::*;

const HOME: Option<&str> = Some("/home/me");
const GHP: &str = "ghp_aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789";

fn rt(line: &str) -> String {
    redact_text(line, HOME)
}

/// Run a table of (input, expected output) rows with the owner home `/home/me`.
fn check(table: &[(&str, &str)]) {
    let bad: Vec<String> = table
        .iter()
        .filter_map(|(input, want)| {
            let got = rt(input);
            (got != *want).then(|| format!("{input:?}\n   want {want:?}\n   got  {got:?}"))
        })
        .collect();
    assert!(
        bad.is_empty(),
        "{} row(s) wrong:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn url_userinfo_and_query_values() {
    check(&[
        (
            "curl https://me:S3cretURL@host/x",
            "curl https://[redacted]@host/x",
        ),
        ("curl https://me@host/x", "curl https://[redacted]@host/x"),
        (
            "curl 'https://me:pw@host/x'",
            "curl 'https://[redacted]@host/x'",
        ),
        ("ftp://u:p%40ss@h:21/", "ftp://[redacted]@h:21/"),
        (
            "GET https://h/p?token=abc&q=1",
            "GET https://h/p?token=[redacted]&q=1",
        ),
        (
            "https://h/cb#access_token=abc&state=y",
            "https://h/cb#access_token=[redacted]&state=y",
        ),
        (
            "https://h/?a=1&api_key=zzz;b=2",
            "https://h/?a=1&api_key=[redacted];b=2",
        ),
        ("https://h/?q=1&x=2", "https://h/?q=1&x=2"),
        ("https://example.org/a@b", "https://example.org/a@b"),
    ]);
}

#[test]
fn flag_values_attached_and_separated() {
    check(&[
        ("--token=S3cret", "--token=[redacted]"),
        ("-token=S3cret", "-token=[redacted]"),
        ("--clientSecret=abc", "--clientSecret=[redacted]"),
        ("--access-tokens=abc", "--access-tokens=[redacted]"),
        ("run --password S3cret x", "run --password [redacted] x"),
        // `pass:` is also a header-like name, whose value runs to the line end.
        (
            "openssl x -passin pass:S3cret",
            "openssl x -passin [redacted]",
        ),
        (
            "openssl -passin pass:S3cret y",
            "openssl -passin [redacted]",
        ),
        ("keytool -storepass S3cret", "keytool -storepass [redacted]"),
        ("keytool -keypass=S3cret", "keytool -keypass=[redacted]"),
        ("cmd --key abc", "cmd --key [redacted]"),
        ("cmd --token 'a b' x", "cmd --token [redacted] x"),
    ]);
}

#[test]
fn flag_negatives_survive() {
    for s in [
        "ssh -p 22 host",
        "--keyboard x --passive y --author z",
        "--keyboard=x --passive=y --author=z",
        "cmd --user me --host h --port 22",
        "storepass x",
    ] {
        assert_eq!(rt(s), s);
    }
}

#[test]
fn assignments_option_lists_and_pairs() {
    check(&[
        (
            "env DB_PASSWORD=S3cret cmd",
            "env DB_PASSWORD=[redacted] cmd",
        ),
        (
            "awsSecretAccessKey=abc X-Auth-Token=def",
            "awsSecretAccessKey=[redacted] X-Auth-Token=[redacted]",
        ),
        ("Pwd=S3cret;Server=h", "Pwd=[redacted];Server=h"),
        (
            "host=h password=S3cret dbname=d",
            "host=h password=[redacted] dbname=d",
        ),
        (
            "\"host=h password=S3cret dbname=d\"",
            "\"host=h password=[redacted] dbname=d\"",
        ),
        (
            "connect password='a b' host=h",
            "connect password=[redacted] host=h",
        ),
        (
            "connect password=\"a b\" host=h",
            "connect password=[redacted] host=h",
        ),
        (
            "mount -o username=a,password=S3cret,ro",
            "mount -o username=a,password=[redacted],ro",
        ),
        (
            "-d 'user=a&password=S3cret&x=1'",
            "-d 'user=a&password=[redacted]&x=1'",
        ),
        (
            "user=a&password=S3cret&x=1",
            "user=a&password=[redacted]&x=1",
        ),
        ("name=value other=thing", "name=value other=thing"),
    ]);
}

#[test]
fn header_values_run_to_the_end_of_the_line() {
    check(&[
        (
            "Authorization: Basic dXNlcjpTM2NyZXQ=",
            "Authorization: [redacted]",
        ),
        ("authorization:Bearer abc", "authorization:[redacted]"),
        ("Cookie: a=b; c=d", "Cookie: [redacted]"),
        ("Set-Cookie: sid=1; Path=/", "Set-Cookie: [redacted]"),
        ("X-Api-Key: k1 and more", "X-Api-Key: [redacted]"),
        // The value runs to the end of the line, closing quote and all.
        (
            "-H 'Authorization: Bearer abc.def' --next",
            "-H 'Authorization: [redacted]",
        ),
        (
            "send \"Cookie: a=\"b\"; sid=S3cret\" tail",
            "send \"Cookie: [redacted]",
        ),
        (
            "x\nProxy-Authorization: Digest z\ny",
            "x Proxy-Authorization: [redacted] y",
        ),
        (
            "echo Authorization: Bearer tok",
            "echo Authorization: [redacted]",
        ),
        ("Accept: text/html", "Accept: text/html"),
    ]);
}

#[test]
fn a_hazard_inside_a_header_name_does_not_hide_it() {
    assert_eq!(
        rt("Author\u{200b}ization: Basic dXNlcjpTM2NyZXQ="),
        "Authorization: [redacted]"
    );
    assert_eq!(rt("--pass\u{200b}word S3cret"), "--password [redacted]");
}

#[test]
fn json_pairs_are_found_with_a_literal_scanner() {
    check(&[
        (
            "-d '{\"user\": \"a\", \"password\": \"x y\"}'",
            "-d '{\"user\": \"a\", \"password\": [redacted]}'",
        ),
        (
            "{\"token\": 99, \"a\": 1}",
            "{\"token\": [redacted], \"a\": 1}",
        ),
        ("{\"secret\": abc}", "{\"secret\": [redacted]}"),
        (
            "{\"client_secret\":\"a\\\"b\",\"n\":1}",
            "{\"client_secret\":[redacted],\"n\":1}",
        ),
        (
            "{\\\"password\\\":\\\"x\\\"}",
            "{\\\"password\\\":[redacted]}",
        ),
        ("{\"name\": \"bob\"}", "{\"name\": \"bob\"}"),
    ]);
}

#[test]
fn token_shapes() {
    check(&[
        (&format!("tok {GHP} end"), "tok [redacted] end"),
        ("t glpat-abcdefghij1234567890", "t [redacted]"),
        ("t xoxb-1234-abcd-efghijkl", "t [redacted]"),
        ("t gho_abcdefghijklmnop", "t [redacted]"),
        ("t github_pat_11ABCDEFG0abcdefgh", "t [redacted]"),
        ("key sk-abcdefghijklmnop", "key [redacted]"),
        ("id AKIAIOSFODNN7EXAMPLE x", "id [redacted] x"),
        // The entropy run takes in `tok=`, so the whole word goes.
        ("tok=ghp_aBcDeFgHiJkLmN0123", "[redacted]"),
        (
            "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl end",
            "jwt [redacted] end",
        ),
        // Too short or not at a token start: left alone.
        (
            "task-abcdefghijklmnop sk-short",
            "task-abcdefghijklmnop sk-short",
        ),
        ("AKIAshort", "AKIAshort"),
    ]);
}

#[test]
fn hex_runs_of_32_or_more_are_hidden_and_31_are_not() {
    check(&[
        (
            "sum 0123456789abcdef0123456789abcdef ok",
            "sum [redacted: looks like a secret] ok",
        ),
        (
            "sum 0123456789abcdef0123456789abcdef0123 ok",
            "sum [redacted: looks like a secret] ok",
        ),
        (
            "sum 0123456789abcdef0123456789abcde ok",
            "sum 0123456789abcdef0123456789abcde ok",
        ),
        // Low entropy, so only the fixed hex rule can hide these.
        (
            &format!("sum {} ok", "a".repeat(32)),
            "sum [redacted: looks like a secret] ok",
        ),
        (
            &format!("sum {} ok", "deadbeef".repeat(4)),
            "sum [redacted: looks like a secret] ok",
        ),
        (
            &format!("sum {} ok", "a".repeat(31)),
            &format!("sum {} ok", "a".repeat(31)),
        ),
    ]);
}

#[test]
fn entropy_rule_needs_24_chars_at_4_bits() {
    check(&[
        (
            "blob Zk9xQ2LmP7vRt4WnY8bHc3Ds end",
            "blob [redacted: looks like a secret] end",
        ),
        (
            "blob Zk9xQ2LmP7vRt4WnY8bHc3D end",
            "blob Zk9xQ2LmP7vRt4WnY8bHc3D end",
        ),
        (
            "blob zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz end",
            "blob zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz end",
        ),
        (
            "aws wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "aws [redacted: looks like a secret]",
        ),
    ]);
}

#[test]
fn long_paths_can_trip_the_entropy_rule_and_that_is_accepted() {
    // OD4: over-redaction rather than a miss. Measured with Shannon entropy:
    // this socket path is 38 chars at 4.06 bits/char, so it is hidden; the
    // other realistic paths stay under 4.0.
    assert_eq!(
        rt("sock /run/user/1000/snitchwatch-grpc/bridge"),
        "sock [redacted: looks like a secret]"
    );
    for p in [
        "/usr/lib/systemd/system",
        "/usr/share/icons/hicolor/48x48/apps",
        "/var/lib/flatpak/exports/share",
        "/usr/lib/x86_64-linux-gnu/libfoo",
    ] {
        assert_eq!(rt(p), p);
    }
}

#[test]
fn home_paths() {
    check(&[
        ("cd /home/me/src", "cd ~/src"),
        ("cd /home/me", "cd ~"),
        ("cd /var/home/me/x", "cd ~/x"),
        ("/home/mean/x", "/home/[user]/x"),
        ("/home/other/x", "/home/[user]/x"),
        ("/var/home/other/x", "/home/[user]/x"),
        ("/root/x", "/home/[user]/x"),
        ("/root", "/home/[user]"),
        ("/home/other", "/home/[user]"),
        ("file:///home/other/x", "file:///home/[user]/x"),
        (
            "PATH=/usr/bin:/home/other/bin",
            "PATH=/usr/bin:/home/[user]/bin",
        ),
        ("-I/home/other/inc", "-I/home/[user]/inc"),
        ("'/home/other/a b'", "'/home/[user]/a b'"),
        ("--prefix=/home/me/.local", "--prefix=~/.local"),
        ("/rootfs/x", "/rootfs/x"),
        ("/mnt/home/bob", "/mnt/home/bob"),
        (
            "/usr/home/x /homework/x /home",
            "/usr/home/x /homework/x /home",
        ),
        ("see ./home/other/x", "see ./home/other/x"),
    ]);
}

#[test]
fn owner_home_forms_and_a_missing_owner_home() {
    assert_eq!(redact_text("/home/me/x", Some("/var/home/me")), "~/x");
    assert_eq!(redact_text("/var/home/me/x", Some("/var/home/me")), "~/x");
    assert_eq!(redact_text("/home/me/x", Some("/home/me/")), "~/x");
    assert_eq!(redact_text("/data/u/me/x", Some("/data/u/me")), "~/x");
    // Cache miss: the shape rule applies to the owner's path too.
    assert_eq!(redact_text("/home/me/x", None), "/home/[user]/x");
    // A root or one-component owner home is treated as unknown inside the
    // module, so it can never turn everyone's paths into `~/...`.
    for bad in [
        "/",
        "//",
        "/home",
        "/var/home",
        "/root",
        "",
        "home/me",
        "/home//me",
        "/home/../x",
        "/a\tb/c",
    ] {
        assert_eq!(
            redact_text("/home/other/x /home/me/y", Some(bad)),
            "/home/[user]/x /home/[user]/y",
            "owner_home {bad:?}"
        );
    }
}

#[test]
fn a_secret_beats_a_home_rewrite_where_they_overlap() {
    assert_eq!(rt("--token=/home/other/x"), "--token=[redacted]");
}

#[test]
fn what_the_spec_says_survives() {
    for s in [
        "connect to 192.0.2.7 via example.org on /usr/bin/curl",
        "dial tcp [2001:db8::1]:443: i/o timeout",
        "GET /index.html HTTP/1.1",
        "plain words only",
        "",
    ] {
        assert_eq!(rt(s), s);
    }
}

#[test]
fn the_spec_redact_text_line() {
    let line = format!(
        "https://user:S3cretURL@host/x token=S3cretTOK {} 0123456789abcdef0123456789abcdef /home/other/x",
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl"
    );
    let out = rt(&line);
    for canary in [
        "S3cretURL",
        "S3cretTOK",
        "eyJhbGci",
        "0123456789abcdef",
        "other",
    ] {
        assert!(!out.contains(canary), "{canary} leaked: {out}");
    }
    assert!(out.contains("/home/[user]/x"), "{out}");
}

#[test]
fn newline_and_tab_separate_words_and_never_glue() {
    assert_eq!(rt("a\nb\tc\rd\u{b}e\u{c}f"), "a b c d e f");
    assert_eq!(rt("cd /tmp\ntoken=S3cret"), "cd /tmp token=[redacted]");
    assert_eq!(
        rt("cd /tmp\n--password\nS3cret"),
        "cd /tmp --password [redacted]"
    );
    assert_eq!(rt("x\t--token\tS3cret"), "x --token [redacted]");
}

// ---- M2 (issue #485): unbalanced and stray quotes -------------------------

#[test]
fn one_stray_apostrophe_cannot_swallow_the_rest_of_the_line() {
    check(&[
        (
            &format!("couldn't auth {GHP} for me"),
            "couldn't auth [redacted] for me",
        ),
        (
            "couldn't auth token=S3cret now",
            "couldn't auth token=[redacted] now",
        ),
        (
            "couldn't auth --password S3cret now",
            "couldn't auth --password [redacted] now",
        ),
        ("\"https://me:S3cretURL@h/x", "\"https://[redacted]@h/x"),
        ("it's 'password=a", "it's 'password=[redacted]"),
        ("'password=S3cret", "'password=[redacted]"),
        (
            "couldn't parse Authorization: Basic abc",
            "couldn't parse Authorization: [redacted]",
        ),
        ("don't ghp_aBcDeFgHiJkLmN0123 ok", "don't [redacted] ok"),
    ]);
}

#[test]
fn two_stray_apostrophes_pair_up_without_hiding_the_middle() {
    check(&[
        (
            "don't use --password hunter2 it's",
            "don't use --password [redacted] it's",
        ),
        ("don't token=S3cret it's", "don't token=[redacted] it's"),
        ("a 'b c' --token 'x y' d", "a 'b c' --token [redacted] d"),
    ]);
}

#[test]
fn a_secret_after_an_unclosed_quote_in_the_last_word_is_still_seen() {
    assert_eq!(
        rt("echo \"unclosed --token=S3cret"),
        "echo \"unclosed --token=[redacted]"
    );
}

// ---- Stage 1: the cut ------------------------------------------------------

#[test]
fn a_token_touching_the_cut_is_hidden_whole() {
    let line = format!("cmd {}", "T".repeat(MAX_INPUT_BYTES_PER_ARG + 100));
    assert_eq!(rt(&line), "cmd [redacted: cut]…");
}

#[test]
fn a_secret_straddling_the_cut_is_not_shown_by_its_head() {
    let line = format!(
        "--tokenhead_SECRETHEAD1234{}",
        "Z".repeat(MAX_INPUT_BYTES_PER_ARG)
    );
    assert_eq!(rt(&line), "[redacted: cut]…");
    let line = format!(
        "run --tokenhead_SECRETHEAD1234{}",
        "Z".repeat(MAX_INPUT_BYTES_PER_ARG)
    );
    assert_eq!(rt(&line), "run [redacted: cut]…");
}

#[test]
fn a_cut_on_whitespace_hides_nothing_extra() {
    let line = format!("{}SECRETTAIL", "w ".repeat(MAX_INPUT_BYTES_PER_ARG / 2));
    let out = rt(&line);
    assert!(!out.contains("[redacted: cut]"));
    assert!(!out.contains("SECRETTAIL"));
    assert!(out.ends_with('…'));
    let line = format!(
        "{}ww tail SECRETTAIL",
        "w ".repeat(MAX_INPUT_BYTES_PER_ARG / 2 - 1)
    );
    assert!(!rt(&line).contains("[redacted: cut]"));
}

#[test]
fn a_multibyte_char_across_the_cut_does_not_panic() {
    let line = format!("{}é tail", "a".repeat(MAX_INPUT_BYTES_PER_ARG - 1));
    assert_eq!(rt(&line), "[redacted: cut]…");
    let line = "é".repeat(MAX_INPUT_BYTES_PER_ARG);
    assert!(rt(&line).ends_with('…'));
}

#[test]
fn output_never_exceeds_the_total_cap() {
    let line = "word ".repeat(MAX_INPUT_BYTES_PER_ARG);
    let out = rt(&line);
    assert_eq!(out.chars().count(), MAX_TOTAL_CHARS);
    assert!(out.ends_with('…'));
    let line = "x".repeat(MAX_TOTAL_CHARS + 1);
    assert_eq!(rt(&line).chars().count(), MAX_TOTAL_CHARS);
    let line = "x".repeat(MAX_TOTAL_CHARS);
    assert_eq!(rt(&line), line);
}

#[test]
fn display_hazards_never_reach_the_output() {
    let out = rt("a\u{202e}b\u{1b}[31mc\u{0}d");
    // The ANSI sequence is removed whole; the NUL is a word break.
    assert_eq!(out, "abc d");
}

// ---- Known misses ----------------------------------------------------------

/// (input, text that survives today). Each is a realistic shape the rules do
/// not cover. The test below fails if one starts being redacted: move it to
/// a must-redact table in the same change, so this list cannot go stale.
const KNOWN_MISSES: &[(&str, &str)] = &[
    ("my password is hunter2", "hunter2"),
    ("--pw=hunter2", "hunter2"),
    ("echo dXNlcjpwYXNz", "dXNlcjpwYXNz"),
    ("git clone me:S3cretKM@host.example:repo.git", "S3cretKM"),
    // A value on the line after its name (headers, YAML, XML): the line rules
    // never look past the end of the line.
    (
        "Authorization: \nBasic dXNlcjpTM2NyZXQ=",
        "dXNlcjpTM2NyZXQ=",
    ),
    ("password:\n  S3cretYML", "S3cretYML"),
    ("<password>S3cretXML</password>", "S3cretXML"),
    // A home path written as JSON escapes (`\/`) is not recognised.
    ("{\"p\":\"\\/home\\/bob\\/x\"}", "bob"),
    // `..` after the owner home is not resolved: it names another account.
    ("/home/me/../bob/x", "bob"),
    // A `;` ends a query value, so a value that holds one shows its tail.
    ("https://h/?token=alpha;S3cretQS", "S3cretQS"),
    // `host:port` is told from `user:pass` by digits only, so a numeric
    // password with an unescaped `/` reads as a port.
    ("https://u:123/x@h", "123"),
    ("couldn't parse 'password=S3cret b2cretKM'", "b2cretKM"),
    ("login me hunter2KM", "hunter2KM"),
    // A zero-width character is deleted so `--pass\u200bword` reads as the
    // flag; the price is that it also joins `a` and `key`.
    ("a\u{200b}key=S3cretZW", "S3cretZW"),
    // Review round 3, kept as known misses (listed in the PR comment).
    ("password=alpha;S3cretSC", "S3cretSC"),
    ("PWD={blue S3cretOD};Server=db", "S3cretOD"),
    ("X-Token&Check: S3cretHD", "S3cretHD"),
    ("{\"password\":[\"a\",\n\"S3cretML\"]}", "S3cretML"),
    ("{\"password\\\"hint\":\"S3cretEK\"}", "S3cretEK"),
    ("{\"x\\ud83d\\udd11key\":\"S3cretSP\"}", "S3cretSP"),
    ("/home/+private/docs", "private"),
    // Review round 5, kept as known misses (listed in the PR comment).
    // A password that holds `://` reads as a second URL.
    ("https://u:pa://ss@h/x", "pa:"),
    // Escaped-JSON keys: an even run of backslashes before the quote, and a
    // `\u` escape inside the escaped form.
    ("{\"password\\\\\":\"violet\"}", "violet"),
    ("{\\\"pass\\u0077ord\\\":\\\"violet\\\"}", "violet"),
    // Words that are not a name followed by `=`/`:`/a flag.
    ("Authorization header was Bearer SECRETBR", "SECRETBR"),
    ("invalid token \"SECRETIT\"", "SECRETIT"),
    ("password    SECRETWS", "SECRETWS"),
    ("--password'SECRETPQ'", "SECRETPQ"),
    ("curl -u me:SECRETCU https://x", "SECRETCU"),
    ("mysql -pSECRETMY", "SECRETMY"),
];

#[test]
fn known_misses_still_miss_so_the_list_cannot_go_stale() {
    let fixed: Vec<&str> = KNOWN_MISSES
        .iter()
        .filter(|(input, canary)| !rt(input).contains(canary))
        .map(|(input, _)| *input)
        .collect();
    assert!(
        fixed.is_empty(),
        "now redacted, move to a must-redact table: {fixed:?}"
    );
    eprintln!(
        "redact_text corpus: {} known misses listed",
        KNOWN_MISSES.len()
    );
}

// ---- Robustness ------------------------------------------------------------

fn step_limit(len: usize) -> usize {
    STEP_LIMIT_BASE + STEP_LIMIT_PER_BYTE * len.min(MAX_INPUT_BYTES_PER_ARG)
}

fn assert_bounded(input: &str) -> f64 {
    let r = try_redact_text(input, HOME).unwrap_or_else(|e| {
        panic!(
            "{e} for {} bytes starting {:?}",
            input.len(),
            input.chars().take(24).collect::<String>()
        )
    });
    assert!(
        r.steps <= step_limit(input.len()),
        "{} steps for {} bytes",
        r.steps,
        input.len()
    );
    assert!(r.text.chars().count() <= MAX_TOTAL_CHARS);
    r.steps as f64 / input.len().clamp(1, MAX_INPUT_BYTES_PER_ARG) as f64
}

#[test]
fn adversarial_shapes_stay_linear_by_step_count() {
    let big = 2 * 1024 * 1024;
    let mut worst = (0.0f64, "");
    for unit in [
        "://",
        "eyJ.",
        "eyJ-",
        "a:",
        "\"a\": ",
        "{\"token\":a",
        "/home/",
        "sk-",
        "a=",
        "\\\"",
        "'",
        "\"",
        "AKIA",
        "ghp_",
        ":",
        "=",
        "&",
        "?",
        "token=",
        "--token ",
        "\u{1F600}",
        "0",
        "A1",
        " ",
        "\n",
        "Authorization: ",
        "{\"password\":\"",
        "@",
        "http://u@",
        "-o a=b,",
        "a[",
        "-a[",
        "a[]",
        "x=a[",
        "a[b",
        // Review round 5.
        "a[b][c]",
        "a[b][c][d][e]",
        "a[b] = ",
        "https:\\/\\/",
        "//a:",
        "https://h,",
        "https://u:p@h,",
        "Authorization=Bearer ",
        "--auth [Bearer ",
        "\"=/",
        "PWD={a}}",
        "\u{9b}0",
        "FILE://LOCALHOST/home/a ",
    ] {
        // A leading quote makes both word passes run: measure that too.
        for prefix in ["", "\""] {
            let input = format!("{prefix}{}", unit.repeat(big / unit.len()));
            let ratio = assert_bounded(&input);
            // And below the cut, where every byte is examined.
            let input = format!(
                "{prefix}{}",
                unit.repeat(MAX_INPUT_BYTES_PER_ARG / unit.len())
            );
            let ratio = ratio.max(assert_bounded(&input));
            if ratio > worst.0 {
                worst = (ratio, unit);
            }
        }
    }
    eprintln!(
        "worst steps per byte {:.1} (limit {STEP_LIMIT_PER_BYTE}) for {:?}",
        worst.0, worst.1
    );
    // Linear: well under the limit, so a quadratic slip cannot hide behind it.
    assert!(worst.0 < (STEP_LIMIT_PER_BYTE / 2) as f64, "{worst:?}");
}

#[test]
fn two_mib_argument_and_many_words_past_the_cut() {
    // Only the first 16 KiB is examined, so this checks the cut and the output
    // cap. The many-words case that is fully examined is the last two lines;
    // the 64-argument argv entry point is C06-1b.
    assert_bounded(&"a".repeat(2 * 1024 * 1024));
    assert_bounded(&"a=b ".repeat(100_000));
    assert_bounded(&"x ".repeat(100_000));
    assert_bounded(&"a=b ".repeat(MAX_INPUT_BYTES_PER_ARG / 4));
    assert_bounded(&"x ".repeat(MAX_INPUT_BYTES_PER_ARG / 2));
}

#[test]
fn an_exceeded_step_budget_fails_closed() {
    let line = "token=S3cret ".repeat(20);
    let r = super::redact_with_limit(&line, HOME, Some(10));
    assert_eq!(r, Err(RedactError::StepBudget));
    // `redact_text` turns any error into the fixed marker: nothing leaks.
    assert_eq!(super::fail_closed(r), FAILED_MARKER);
    assert_eq!(FAILED_MARKER, "[redacted: redaction failed]");
    // The same line with the real budget succeeds.
    assert!(super::redact_with_limit(&line, HOME, None).is_ok());
}

#[test]
fn the_redaction_count_ignores_home_rewrites() {
    let r = try_redact_text("cd /home/other/x /home/me/y", HOME).unwrap();
    assert_eq!(
        (r.redactions, r.text.as_str()),
        (0, "cd /home/[user]/x ~/y")
    );
    let r = try_redact_text("--token=a --password b host=h /home/other", HOME).unwrap();
    assert_eq!(r.redactions, 2);
    let r = try_redact_text("Authorization: x\nCookie: y", HOME).unwrap();
    assert_eq!(r.redactions, 2);
}

const SOUP: &[&str] = &[
    "token=",
    "--password ",
    "\u{200b}",
    "\u{202e}",
    "\u{feff}",
    "\0",
    "é",
    "😀",
    "Authorization: ",
    "{\"password\":",
    "'",
    "\"",
    "https://u:p@h/",
    "/home/x/",
    "ghp_abcdefgh1234",
    "eyJ.eyJ.x",
    " ",
    "\n",
    "\t",
    "\\",
    "&",
    "=",
    ":",
    "?",
    "a1B2c3D4e5F6g7H8i9J0k1L2m3N4",
    "-o ",
    "pass:",
    "\u{1b}[0m",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn arbitrary_bytes_never_fail_or_exceed_a_cap(bytes in prop::collection::vec(any::<u8>(), 0..4096)) {
        assert_bounded(&String::from_utf8_lossy(&bytes));
    }

    #[test]
    fn secret_shapes_mixed_with_hazards_never_fail(parts in prop::collection::vec(prop::sample::select(SOUP), 0..80)) {
        let line: String = parts.concat();
        assert_bounded(&line);
        let out = redact_text(&line, HOME);
        prop_assert!(!out.chars().any(|c| c.is_control()), "control character in {out:?}");
    }

    #[test]
    fn never_panics_and_respects_every_cap(s in "\\PC{0,400}") {
        assert_bounded(&s);
        let _ = redact_text(&s, None);
    }

    #[test]
    fn never_panics_on_secret_shaped_soup(s in "[ a-zA-Z0-9=:/@?&;,'\"{}\\\\._\\-\\n\\t]{0,600}") {
        assert_bounded(&s);
    }

    #[test]
    fn a_canary_after_a_sensitive_name_never_survives(
        name in prop::sample::select(vec!["password", "--token", "api_key", "X-Auth-Token", "DB_PASSWORD"]),
        pre in "[a-z ]{0,20}",
        post in "[a-z ]{0,20}",
    ) {
        let canary = "CANARYvalue7Q";
        let attached = format!("{pre} {name}={canary} {post}");
        prop_assert!(!redact_text(&attached, HOME).contains(canary), "{attached}");
        let header = format!("{pre}\n{name}: {canary}");
        prop_assert!(!redact_text(&header, HOME).contains(canary), "{header}");
    }
}
