//! The sensitive-name rules, shared by flags, assignments, query keys, header
//! names and JSON keys.

/// Strong stems: matched as substrings of the name with separators removed.
const STRONG_STEMS: [&str; 7] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "credential",
];

/// Weak names: matched only as a whole segment.
const WEAK_SEGMENTS: [&str; 11] = [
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
];

/// Is `name` (a flag with its dashes, an assignment or query key, a header
/// name or a JSON key) one whose value must be hidden?
///
/// The name is lowercased and split into segments on `_`, `-`, `.` and
/// camelCase boundaries. A name that starts with `-` is a flag, and for flags
/// only, a name that ends in `pass`, or is `passin` or `passout`, also counts.
pub fn is_sensitive_name(name: &str) -> bool {
    let is_flag = name.starts_with('-');
    let bare = name.trim_start_matches('-');
    if bare.is_empty() {
        return false;
    }
    let squashed: String = bare
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | '.'))
        .flat_map(char::to_lowercase)
        .collect();
    if STRONG_STEMS.iter().any(|stem| squashed.contains(stem)) {
        return true;
    }
    if is_flag && (squashed.ends_with("pass") || squashed == "passin" || squashed == "passout") {
        return true;
    }
    segments(bare)
        .iter()
        .any(|seg| WEAK_SEGMENTS.contains(&seg.as_str()))
}

/// Lowercase segments of a name: split on `_ - .` and on camelCase
/// boundaries (`awsSecretKey` and `APIKey` give `aws secret key`, `api key`).
fn segments(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if matches!(c, '_' | '-' | '.') {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let boundary = c.is_uppercase()
            && match prev {
                Some(p) if p.is_lowercase() || p.is_ascii_digit() => true,
                Some(p) if p.is_uppercase() => next.is_some_and(char::is_lowercase),
                _ => false,
            };
        if boundary && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        cur.extend(c.to_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}
