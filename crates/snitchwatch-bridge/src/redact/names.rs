//! The sensitive-name rules, shared by flags, assignments, query keys, header
//! names and JSON keys.

/// Strong stems: matched as substrings of the name with separators removed.
const STRONG_STEMS: [&str; 14] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "credential",
    // Compounds of weak words that are one word when written in lowercase
    // (`--authkey`, `TS_AUTHKEY`, `--privatekey`); as separate segments they
    // are weak names already.
    "authkey",
    "accesskey",
    "privatekey",
    "privkey",
    "masterkey",
    "sessionkey",
    "signingkey",
];

/// Weak names: matched only as a whole segment.
const WEAK_SEGMENTS: [&str; 15] = [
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
    "sid",
    "sessionid",
    "jsessionid",
    "phpsessid",
];

/// Is `name` (a flag with its dashes, an assignment or query key, a header
/// name or a JSON key) one whose value must be hidden?
///
/// The name is lowercased and split into segments on non-alphanumeric characters and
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
        .filter(|c| c.is_alphanumeric())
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

/// Lowercase segments of a name: split on every non-alphanumeric character and on camelCase
/// boundaries (`awsSecretKey` and `APIKey` give `aws secret key`, `api key`).
fn segments(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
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

/// [`is_sensitive_name`] for a name taken from a URL or form body: `%74oken`
/// is `token`. Invalid escapes stay as they are.
pub(super) fn is_sensitive_encoded(name: &str) -> bool {
    if !name.contains('%') {
        return is_sensitive_name(name);
    }
    let b = name.as_bytes();
    let hex = |c: u8| char::from(c).to_digit(16);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    is_sensitive_name(&String::from_utf8_lossy(&out))
}

/// [`is_sensitive_name`] for a JSON key as written: `pass\u0077ord` is
/// `password`. A backslash before any other character is dropped.
pub(super) fn is_sensitive_json_key(key: &str) -> bool {
    if !key.contains('\\') {
        return is_sensitive_name(key);
    }
    let mut out = String::with_capacity(key.len());
    let mut chars = key.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if let Some(d) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(d);
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    is_sensitive_name(&out)
}
