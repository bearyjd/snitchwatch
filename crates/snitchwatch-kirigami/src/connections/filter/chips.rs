//! Filter chips: a view of the search query's `verdict:`, `app:`, `host:`,
//! `port:` and `country:` terms, so each can be shown and removed on its own.
//!
//! The text query stays the single source of truth. A chip is one token of it
//! (same tokenizer as [`super::parse_terms`], so the two cannot disagree about
//! what a term is), adding a chip appends a token, removing one cuts that
//! token's span out of the original string. Nothing else in the query is
//! rewritten, and matching is still decided by [`super::ConnectionFilter`].
//! Qt-free; QML only renders what [`chips_json`] says.
use super::{parse_verdict, tokenize, Token, NO_GEO_DB_NOTE};
use serde::Serialize;

/// Which field a chip filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChipKind {
    Verdict,
    App,
    Host,
    Port,
    Country,
}

impl ChipKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verdict => "verdict",
            Self::App => "app",
            Self::Host => "host",
            Self::Port => "port",
            Self::Country => "country",
        }
    }

    fn parse(prefix: &str) -> Option<Self> {
        match prefix.to_lowercase().as_str() {
            "verdict" => Some(Self::Verdict),
            "app" => Some(Self::App),
            "host" => Some(Self::Host),
            "port" => Some(Self::Port),
            "country" => Some(Self::Country),
            _ => None,
        }
    }
}

/// One typed term, as the chip bar shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Chip {
    pub kind: ChipKind,
    /// The value as typed (quotes removed, case kept).
    pub value: String,
    /// Why the term does not do what it looks like it does, when it does not:
    /// shown on the chip instead of leaving the term to be dropped quietly.
    pub problem: Option<String>,
}

/// Whether `code` can be a country the resolver knows: exactly two ASCII
/// letters (an ISO-A2 code). Anything else matches no row.
fn is_country_code(code: &str) -> bool {
    code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic())
}

/// The chip tokens of `query` with their chips, in query order.
/// `geo_database` is whether `country:` terms can match at all.
fn chip_tokens(query: &str, geo_database: bool) -> Vec<(Token, Chip)> {
    tokenize(query)
        .into_iter()
        .filter_map(|token| {
            if token.phrase {
                return None;
            }
            let (prefix, value) = token.text.split_once(':')?;
            let kind = ChipKind::parse(prefix)?;
            let mut problem = match kind {
                _ if value.is_empty() => Some(format!(
                    "{}: has no value, so it is ignored and does not filter.",
                    kind.as_str()
                )),
                ChipKind::Port if value.parse::<u16>().is_err() => {
                    Some(format!("{value} is not a port number, so no rows match."))
                }
                ChipKind::Verdict if parse_verdict(value).is_none() => Some(format!(
                    "{value} is not a verdict (pending, allow, deny or blocklist), \
                     so no rows match."
                )),
                ChipKind::Country if !is_country_code(value) => Some(format!(
                    "{value} is not a two-letter country code, so no rows match."
                )),
                ChipKind::Country if !geo_database => Some(NO_GEO_DB_NOTE.to_string()),
                _ => None,
            };
            if token.unterminated && problem.is_none() {
                problem =
                    Some("The quote is not closed, so this took the rest of the text.".into());
            }
            let chip = Chip {
                kind,
                value: value.to_string(),
                problem,
            };
            Some((token, chip))
        })
        .collect()
}

/// The chips for `query`, for a build that has a GeoIP database (so a
/// well-formed `country:` chip is clean). The model, which can ask the
/// filter, uses [`chips_with`].
pub fn chips(query: &str) -> Vec<Chip> {
    chips_with(query, true)
}

/// The chips for `query`; `geo_database` is whether the filter has a GeoIP
/// database (`ConnectionFilter::geo_database_installed`), so a `country:` term
/// that matches nothing is flagged with the same note `summary()` gives.
pub fn chips_with(query: &str, geo_database: bool) -> Vec<Chip> {
    chip_tokens(query, geo_database)
        .into_iter()
        .map(|(_, chip)| chip)
        .collect()
}

/// [`chips_with`] as a JSON array of `{kind, value, problem}` for QML.
pub fn chips_json(query: &str, geo_database: bool) -> String {
    serde_json::to_string(&chips_with(query, geo_database)).unwrap_or_else(|_| "[]".to_string())
}

/// `query` without its `index`th chip. The rest of the text is kept as typed;
/// only the whitespace around the cut is normalised to one space. `None` when
/// there is no such chip.
pub fn remove_chip(query: &str, index: usize) -> Option<String> {
    let (token, _) = chip_tokens(query, true).into_iter().nth(index)?;
    let left = query[..token.start].trim_end();
    let right = query[token.end..].trim_start();
    Some(match (left.is_empty(), right.is_empty()) {
        (true, _) => right.to_string(),
        (_, true) => left.to_string(),
        _ => format!("{left} {right}"),
    })
}

/// Whether two values of one chip kind filter the same rows: ports compare as
/// numbers (`80` and `080`), verdicts by what they name (`allow` and
/// `allowed`), everything else ignoring case.
fn same_value(kind: ChipKind, a: &str, b: &str) -> bool {
    match kind {
        ChipKind::Port => a
            .parse::<u16>()
            .ok()
            .zip(b.parse::<u16>().ok())
            .is_some_and(|(x, y)| x == y),
        ChipKind::Verdict => parse_verdict(a)
            .zip(parse_verdict(b))
            .is_some_and(|(x, y)| x == y),
        _ => a.to_lowercase() == b.to_lowercase(),
    }
}

/// `query` with a `kind:value` term appended, or why it cannot be written.
/// A value with whitespace is quoted (`app:"my app"`); colons need no quoting.
/// A value holding a double quote has no representation in the query syntax,
/// so it is refused rather than altered. Adding a chip that is already there
/// (same kind, same meaning: see `same_value`) leaves the query unchanged.
pub fn add_chip(query: &str, kind: &str, value: &str) -> Result<String, String> {
    let kind = ChipKind::parse(kind.trim()).ok_or_else(|| {
        format!("Unknown filter \"{kind}\"; use verdict, app, host, port or country.")
    })?;
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("Give {} a value.", kind.as_str()));
    }
    if value.contains('"') {
        return Err(
            "A value cannot contain a double quote: the search syntax has no \
                    way to write one."
                .to_string(),
        );
    }
    match kind {
        ChipKind::Port if value.parse::<u16>().is_err() => {
            return Err(format!("{value} is not a port number (0 to 65535)."));
        }
        ChipKind::Verdict if parse_verdict(value).is_none() => {
            return Err(format!(
                "{value} is not a verdict; use pending, allow, deny or blocklist."
            ));
        }
        _ => {}
    }
    if chips(query)
        .iter()
        .any(|c| c.kind == kind && c.problem.is_none() && same_value(kind, &c.value, value))
    {
        return Ok(query.to_string());
    }
    let term = if value.chars().any(char::is_whitespace) {
        format!("{}:\"{value}\"", kind.as_str())
    } else {
        format!("{}:{value}", kind.as_str())
    };
    // An open quote would swallow the new term as its own continuation.
    let unterminated = tokenize(query).last().is_some_and(|t| t.unterminated);
    let mut out = query.to_string();
    if unterminated {
        out.push('"');
    }
    if !out.trim().is_empty() {
        if !out.ends_with(char::is_whitespace) {
            out.push(' ');
        }
    } else {
        out.clear();
    }
    out.push_str(&term);
    Ok(out)
}

#[cfg(test)]
mod tests;
