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

/// Read a stored link: one that no longer validates as `http(s)` (written by
/// an older version) is dropped, never a failed read (#8).
pub(crate) fn url(row: &Row<'_>, col: &str) -> rusqlite::Result<Option<hangar_core::outside::WebUrl>> {
    let raw: Option<String> = row.get(col)?;
    let parsed = hangar_core::outside::stored_url(raw.clone());
    if raw.is_some() && parsed.is_none() {
        eprintln!("hangar: ignoring a stored {col} that is not an http(s) link");
    }
    Ok(parsed)
}

/// Read a nullable column of outside text (#8).
pub(crate) fn outside(row: &Row<'_>, col: &str) -> rusqlite::Result<Option<hangar_core::outside::Outside<String>>> {
    Ok(row.get::<_, Option<String>>(col)?.map(hangar_core::outside::Outside::new))
}

/// Outside text as stored: the database holds it as data, unchanged.
#[allow(clippy::disallowed_methods)]
pub(crate) fn outside_raw(v: Option<&hangar_core::outside::Outside<String>>) -> Option<&str> {
    v.map(|s| s.inspect_unchecked().as_str())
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_stored_link_that_no_longer_validates_reads_as_none() {
        let c = rusqlite::Connection::open_in_memory().expect("db");
        c.execute_batch("CREATE TABLE t (u TEXT); INSERT INTO t VALUES ('javascript:x'), ('https://x.org'), (NULL);").expect("rows");
        let mut st = c.prepare("SELECT u FROM t").expect("prepare");
        let got: Vec<Option<String>> = st
            .query_map([], |r| Ok(super::url(r, "u")?.map(|u| u.as_str().to_string())))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("rows");
        assert_eq!(got, [None, Some("https://x.org".to_string()), None]);
    }
}
