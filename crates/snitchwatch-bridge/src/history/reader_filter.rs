//! The history filter (H03): its shape, bounds, digest and SQL.
//!
//! A [`Filter`] is **OR within a field, AND across fields**, with no boolean
//! trees. A [`Scope`] is a filter and a time range that passed every bound and
//! was normalised (values sorted); it is the only thing the digest and the SQL
//! builder accept, so neither can see an unchecked or unordered value.
//!
//! **Values only ever travel as bound parameters.** SQL text is assembled from
//! fixed fragments chosen by which fields are present; no value byte is ever
//! formatted into it. Nothing here reads the clock (`now_ms` is an argument),
//! writes, or logs a value: an error names the field, never the value.

use rusqlite::types::ToSqlOutput;
use rusqlite::ToSql;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::caps;
use super::record::{ACTIONS, ANSWERED_BY};

/// Values of one substring field (`apps`, `hosts`): each costs a `LIKE` per row.
pub(super) const SUBSTRING_VALUES_MAX: usize = 4;
/// Values of any other field.
pub(super) const EXACT_VALUES_MAX: usize = 8;
/// Values in the whole filter: with the seek's three parameters, at most 27 bound
/// parameters in a statement.
pub(super) const VALUES_MAX: usize = 24;
/// Characters of one `apps` or `hosts` value.
pub(super) const SUBSTRING_CHARS_MAX: usize = 128;
/// A range may end this far past the clock (skew between machines).
const AHEAD_MS: i64 = 86_400_000;

/// What a request may filter on (OD8: these seven fields only). The names are
/// the wire's; unknown ones are refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Filter {
    /// Case-insensitive (ASCII) substring of the process path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apps: Option<Vec<String>>,
    /// Case-insensitive (ASCII) substring of the host **or** the IP.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hosts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ports: Option<Vec<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocols: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<String>>,
}

/// `from_ms` inclusive, `to_ms` exclusive (OD5). The names follow the analysis
/// export's `TimeWindow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Range {
    pub from_ms: i64,
    pub to_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Apps,
    Hosts,
    Ports,
    Actions,
    AnsweredBy,
    Protocols,
    Rules,
}

impl Field {
    fn name(self) -> &'static str {
        match self {
            Self::Apps => "apps",
            Self::Hosts => "hosts",
            Self::Ports => "ports",
            Self::Actions => "actions",
            Self::AnsweredBy => "answeredBy",
            Self::Protocols => "protocols",
            Self::Rules => "rules",
        }
    }
}

/// Why a filter or range was refused. It names the field, never the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FilterError {
    /// A present field with no values.
    Empty(Field),
    TooMany(Field),
    TooManyTotal,
    /// A value shorter or longer than the field allows.
    Length(Field),
    Duplicate(Field),
    /// Not one of the values the store holds for this field.
    Unknown(Field),
    Port,
    /// `from_ms` is not below `to_ms`.
    RangeOrder,
    /// An end is negative or more than a day past the clock.
    RangeBounds,
}

impl std::fmt::Display for FilterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty(x) => write!(f, "{} is empty", x.name()),
            Self::TooMany(x) => write!(f, "{} has too many values", x.name()),
            Self::TooManyTotal => write!(f, "the filter has too many values"),
            Self::Length(x) => write!(f, "a value of {} has the wrong length", x.name()),
            Self::Duplicate(x) => write!(f, "{} repeats a value", x.name()),
            Self::Unknown(x) => write!(f, "a value of {} is not known", x.name()),
            Self::Port => write!(f, "a port is out of range"),
            Self::RangeOrder => write!(f, "the range must start before it ends"),
            Self::RangeBounds => write!(f, "the range is out of bounds"),
        }
    }
}

/// How one text field is checked.
enum Check {
    /// 1 to this many characters.
    Chars(usize),
    /// Only these stored values.
    OneOf(&'static [&'static str]),
}

fn check_text(
    field: Field,
    values: &mut Option<Vec<String>>,
    max_values: usize,
    check: &Check,
) -> Result<usize, FilterError> {
    let Some(values) = values else { return Ok(0) };
    if values.is_empty() {
        return Err(FilterError::Empty(field));
    }
    if values.len() > max_values {
        return Err(FilterError::TooMany(field));
    }
    for v in values.iter() {
        match check {
            Check::Chars(max) if !(1..=*max).contains(&v.chars().count()) => {
                return Err(FilterError::Length(field))
            }
            Check::OneOf(known) if !known.contains(&v.as_str()) => {
                return Err(FilterError::Unknown(field))
            }
            _ => {}
        }
    }
    values.sort();
    if values.windows(2).any(|w| w[0] == w[1]) {
        return Err(FilterError::Duplicate(field));
    }
    Ok(values.len())
}

fn check_ports(values: &mut Option<Vec<i64>>) -> Result<usize, FilterError> {
    let Some(values) = values else { return Ok(0) };
    if values.is_empty() {
        return Err(FilterError::Empty(Field::Ports));
    }
    if values.len() > EXACT_VALUES_MAX {
        return Err(FilterError::TooMany(Field::Ports));
    }
    if values.iter().any(|p| !(0..=65_535).contains(p)) {
        return Err(FilterError::Port);
    }
    values.sort_unstable();
    if values.windows(2).any(|w| w[0] == w[1]) {
        return Err(FilterError::Duplicate(Field::Ports));
    }
    Ok(values.len())
}

/// A statement's value as it is bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Param {
    Int(i64),
    Text(String),
}

impl ToSql for Param {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Self::Int(n) => ToSqlOutput::from(*n),
            Self::Text(t) => ToSqlOutput::from(t.as_str()),
        })
    }
}

/// Statement text and the parameters it binds, `?1` first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Statement {
    pub sql: String,
    pub params: Vec<Param>,
}

/// A checked, normalised filter and range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Scope {
    filter: Filter,
    range: Option<Range>,
}

impl Scope {
    /// Checks every bound and sorts the values, so the order a client sent
    /// them in reaches neither the digest nor the SQL.
    pub fn new(mut filter: Filter, range: Option<Range>, now_ms: i64) -> Result<Self, FilterError> {
        let substring = Check::Chars(SUBSTRING_CHARS_MAX);
        let total = check_text(
            Field::Apps,
            &mut filter.apps,
            SUBSTRING_VALUES_MAX,
            &substring,
        )? + check_text(
            Field::Hosts,
            &mut filter.hosts,
            SUBSTRING_VALUES_MAX,
            &substring,
        )? + check_ports(&mut filter.ports)?
            + check_text(
                Field::Actions,
                &mut filter.actions,
                EXACT_VALUES_MAX,
                &Check::OneOf(&ACTIONS),
            )?
            + check_text(
                Field::AnsweredBy,
                &mut filter.answered_by,
                EXACT_VALUES_MAX,
                &Check::OneOf(&ANSWERED_BY),
            )?
            + check_text(
                Field::Protocols,
                &mut filter.protocols,
                EXACT_VALUES_MAX,
                &Check::Chars(caps::PROTOCOL),
            )?
            + check_text(
                Field::Rules,
                &mut filter.rules,
                EXACT_VALUES_MAX,
                &Check::Chars(caps::RULE_NAME),
            )?;
        if total > VALUES_MAX {
            return Err(FilterError::TooManyTotal);
        }
        if let Some(r) = range {
            if r.from_ms >= r.to_ms {
                return Err(FilterError::RangeOrder);
            }
            let latest = now_ms.saturating_add(AHEAD_MS);
            if r.from_ms < 0 || r.to_ms > latest {
                return Err(FilterError::RangeBounds);
            }
        }
        Ok(Self { filter, range })
    }

    pub fn range(&self) -> Option<Range> {
        self.range
    }

    /// The normalised filter, for the page to echo; `None` when no field is
    /// present.
    pub fn echo(&self) -> Option<Filter> {
        (self.filter != Filter::default()).then(|| self.filter.clone())
    }

    /// No field and no range: the request is the unfiltered one.
    pub fn is_unfiltered(&self) -> bool {
        self.range.is_none() && self.filter == Filter::default()
    }

    /// Whether `ts_ms` lies inside the range (`from <= ts < to`); with no
    /// range, always.
    pub fn contains(&self, ts_ms: i64) -> bool {
        self.range
            .is_none_or(|r| r.from_ms <= ts_ms && ts_ms < r.to_ms)
    }

    /// The cursor's binding to its filter: the first 8 bytes of SHA-256 over
    /// the canonical encoding below, as 16 lowercase hex digits. Not a secret.
    ///
    /// Encoding: `snitchwatch/history-filter/v1\0`, then for each present
    /// field in the order apps(1), hosts(2), ports(3), actions(4),
    /// answeredBy(5), protocols(6), rules(7): its tag byte, the value count as
    /// u32 big-endian, then each value (text: byte length as u32 big-endian
    /// and the bytes; a port: u16 big-endian), values sorted; then the range
    /// if present: tag 8, `from_ms` and `to_ms` as i64 big-endian.
    pub fn digest(&self) -> String {
        let f = &self.filter;
        let mut h = Sha256::new();
        h.update(b"snitchwatch/history-filter/v1\0");
        let text = |h: &mut Sha256, tag: u8, values: &Option<Vec<String>>| {
            if let Some(values) = values {
                h.update([tag]);
                h.update(len32(values.len()));
                for v in values {
                    h.update(len32(v.len()));
                    h.update(v.as_bytes());
                }
            }
        };
        text(&mut h, 1, &f.apps);
        text(&mut h, 2, &f.hosts);
        if let Some(ports) = &f.ports {
            h.update([3]);
            h.update(len32(ports.len()));
            for p in ports {
                h.update(u16::try_from(*p).unwrap_or(u16::MAX).to_be_bytes());
            }
        }
        text(&mut h, 4, &f.actions);
        text(&mut h, 5, &f.answered_by);
        text(&mut h, 6, &f.protocols);
        text(&mut h, 7, &f.rules);
        if let Some(r) = self.range {
            h.update([8]);
            h.update(r.from_ms.to_be_bytes());
            h.update(r.to_ms.to_be_bytes());
        }
        h.finalize()[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The filter as one SQL boolean expression over `events` columns, with
    /// its parameters numbered from `first` (the seek's own come before), or
    /// `None` when no field is present. One fixed fragment per present field,
    /// joined by `AND`. A NULL column is "not a match": the expression is then
    /// NULL, not 0, so a caller reads it as true only when it is 1.
    pub fn predicate(&self, first: usize) -> Option<Statement> {
        let f = &self.filter;
        let mut next = first;
        let mut params = Vec::new();
        let mut parts = Vec::new();
        let mut add = |columns: &[&str], like: bool, values: Vec<Param>| {
            let mut terms = Vec::new();
            for value in values {
                for column in columns {
                    terms.push(if like {
                        format!("{column} LIKE ?{next} ESCAPE '\\'")
                    } else {
                        format!("{column} = ?{next}")
                    });
                }
                params.push(value);
                next += 1;
            }
            parts.push(format!("({})", terms.join(" OR ")));
        };
        let texts = |v: &[String]| v.iter().map(|s| Param::Text(s.clone())).collect();
        let patterns = |v: &[String]| v.iter().map(|s| Param::Text(like_pattern(s))).collect();
        if let Some(v) = &f.apps {
            add(&["process_path"], true, patterns(v));
        }
        if let Some(v) = &f.hosts {
            add(&["dst_host", "dst_ip"], true, patterns(v));
        }
        if let Some(v) = &f.ports {
            add(
                &["dst_port"],
                false,
                v.iter().map(|p| Param::Int(*p)).collect(),
            );
        }
        if let Some(v) = &f.actions {
            add(&["action"], false, texts(v));
        }
        if let Some(v) = &f.answered_by {
            add(&["answered_by"], false, texts(v));
        }
        if let Some(v) = &f.protocols {
            add(&["protocol"], false, texts(v));
        }
        if let Some(v) = &f.rules {
            add(&["rule_name"], false, texts(v));
        }
        (!parts.is_empty()).then(|| Statement {
            sql: parts.join(" AND "),
            params,
        })
    }
}

fn len32(n: usize) -> [u8; 4] {
    u32::try_from(n).unwrap_or(u32::MAX).to_be_bytes()
}

/// `value` as a `LIKE` pattern for `ESCAPE '\'`: `\`, `%` and `_` match
/// themselves, and the value may sit anywhere in the column. SQLite folds
/// ASCII case only.
fn like_pattern(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('%');
    for c in value.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}
