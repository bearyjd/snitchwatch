//! STUB (red phase).
use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Filter {
    pub apps: Option<Vec<String>>,
    pub hosts: Option<Vec<String>>,
    pub ports: Option<Vec<i64>>,
    pub actions: Option<Vec<String>>,
    pub answered_by: Option<Vec<String>>,
    pub protocols: Option<Vec<String>>,
    pub rules: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Range {
    pub from_ms: i64,
    pub to_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Apps,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FilterError {
    Empty(Field),
    TooMany(Field),
    TooManyTotal,
    Length(Field),
    Duplicate(Field),
    Unknown(Field),
    Port,
    RangeOrder,
    RangeBounds,
}

impl std::fmt::Display for FilterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "stub")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Param {
    Int(i64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Statement {
    pub sql: String,
    pub params: Vec<Param>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Scope {
    filter: Filter,
    range: Option<Range>,
}

impl Scope {
    pub fn new(_: Filter, _: Option<Range>, _: i64) -> Result<Self, FilterError> {
        todo!()
    }
    pub fn digest(&self) -> String {
        todo!()
    }
    pub fn contains(&self, _: i64) -> bool {
        todo!()
    }
}

impl rusqlite::ToSql for Param {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        todo!()
    }
}
