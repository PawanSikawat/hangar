//! Column helpers for values SQLite has no type for.

use std::str::FromStr;

use rusqlite::Row;
use rusqlite::types::{FromSql, FromSqlError, ValueRef};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Read a closed-vocabulary column (stored as its spelling).
pub(crate) fn vocab<E>(row: &Row<'_>, col: &str) -> rusqlite::Result<E>
where
    E: FromStr<Err = hangar_core::UnknownVariant>,
{
    let s: String = row.get(col)?;
    s.parse()
        .map_err(|e: hangar_core::UnknownVariant| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

/// Read a nullable vocabulary column.
pub(crate) fn vocab_opt<E>(row: &Row<'_>, col: &str) -> rusqlite::Result<Option<E>>
where
    E: FromStr<Err = hangar_core::UnknownVariant>,
{
    let Some(s) = row.get::<_, Option<String>>(col)? else { return Ok(None) };
    s.parse()
        .map(Some)
        .map_err(|e: hangar_core::UnknownVariant| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

/// Read a JSON column into `T`.
pub(crate) fn json<T: DeserializeOwned>(row: &Row<'_>, col: &str) -> rusqlite::Result<T> {
    let s: String = row.get(col)?;
    serde_json::from_str(&s).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

/// Read a nullable JSON column.
pub(crate) fn json_opt<T: DeserializeOwned>(row: &Row<'_>, col: &str) -> rusqlite::Result<Option<T>> {
    let s: Option<String> = row.get(col)?;
    s.map(|s| serde_json::from_str(&s).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))))
        .transpose()
}

/// Serialize a value for a JSON column.
pub(crate) fn to_json<T: Serialize>(v: &T) -> String {
    // Serializing our own plain data types cannot fail.
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

/// A `NaiveDate` stored as `YYYY-MM-DD`.
pub(crate) struct Day(pub chrono::NaiveDate);

impl FromSql for Day {
    fn column_result(value: ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        let s = value.as_str()?;
        chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map(Day).map_err(|e| FromSqlError::Other(Box::new(e)))
    }
}

/// `?` placeholders for an `IN (…)` list of `n` values.
pub(crate) fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}
