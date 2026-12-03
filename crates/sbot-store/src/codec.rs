//! Internal encoding, decoding and query helpers.

use std::str::FromStr;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, Row};
use sbot_domain::{DomainError, epoch_millis, from_epoch_millis};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::StoreError;

/// Serialize a value into a JSON text column.
pub(crate) fn to_json<T>(value: &T, field: &'static str) -> Result<String, StoreError>
where
    T: Serialize + ?Sized,
{
    serde_json::to_string(value)
        .map_err(|err| StoreError::Corrupt(format!("failed to encode {field}: {err}")))
}

/// Decode a JSON text column into a typed value.
pub(crate) fn from_json<T>(text: &str, field: &'static str) -> Result<T, StoreError>
where
    T: DeserializeOwned,
{
    serde_json::from_str(text)
        .map_err(|err| StoreError::Corrupt(format!("failed to decode {field}: {err}")))
}

/// Serialize a value into an event payload.
pub(crate) fn to_value<T>(value: &T, field: &'static str) -> Result<Value, StoreError>
where
    T: Serialize + ?Sized,
{
    serde_json::to_value(value)
        .map_err(|err| StoreError::Corrupt(format!("failed to encode {field}: {err}")))
}

/// Encode an enum as its wire string (snake_case or domain label).
pub(crate) fn wire<T>(value: &T) -> Result<String, StoreError>
where
    T: Serialize + ?Sized,
{
    match serde_json::to_value(value)
        .map_err(|err| StoreError::Corrupt(format!("failed to encode enum: {err}")))?
    {
        Value::String(text) => Ok(text),
        other => Err(StoreError::Corrupt(format!(
            "expected enum to encode as a string, got {other}"
        ))),
    }
}

/// Decode a wire string back into an enum.
pub(crate) fn decode_wire<T>(raw: &str, field: &'static str) -> Result<T, StoreError>
where
    T: DeserializeOwned,
{
    serde_json::from_value(Value::String(raw.to_owned()))
        .map_err(|err| StoreError::Corrupt(format!("invalid {field} value `{raw}`: {err}")))
}

/// Parse a prefixed or bare ULID stored as TEXT.
pub(crate) fn parse_id<T>(raw: &str, kind: &'static str) -> Result<T, StoreError>
where
    T: FromStr<Err = DomainError>,
{
    raw.parse()
        .map_err(|err| StoreError::Corrupt(format!("invalid {kind} id `{raw}`: {err}")))
}

/// Parse an optional identifier stored as nullable TEXT.
pub(crate) fn parse_opt_id<T>(
    raw: Option<String>,
    kind: &'static str,
) -> Result<Option<T>, StoreError>
where
    T: FromStr<Err = DomainError>,
{
    raw.map(|value| parse_id(&value, kind)).transpose()
}

pub(crate) fn millis(ts: DateTime<Utc>) -> i64 {
    epoch_millis(ts)
}

pub(crate) fn opt_millis(ts: Option<DateTime<Utc>>) -> Option<i64> {
    ts.map(epoch_millis)
}

pub(crate) fn time(ms: i64) -> DateTime<Utc> {
    from_epoch_millis(ms)
}

pub(crate) fn opt_time(ms: Option<i64>) -> Option<DateTime<Utc>> {
    ms.map(from_epoch_millis)
}

/// Truncate a timestamp to the millisecond precision used by SQLite.
pub(crate) fn truncate(ts: DateTime<Utc>) -> DateTime<Utc> {
    from_epoch_millis(epoch_millis(ts))
}

pub(crate) fn opt_truncate(ts: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    ts.map(truncate)
}

/// Current UTC time at millisecond precision, matching stored values.
pub(crate) fn now_millis() -> DateTime<Utc> {
    truncate(sbot_domain::now())
}

pub(crate) fn to_i64(value: u64, field: &'static str) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::Validation(format!("{field} is out of range")))
}

pub(crate) fn to_u64(value: i64, field: &'static str) -> Result<u64, StoreError> {
    u64::try_from(value)
        .map_err(|_| StoreError::Corrupt(format!("negative {field} in database: {value}")))
}

pub(crate) fn to_u32(value: i64, field: &'static str) -> Result<u32, StoreError> {
    u32::try_from(value)
        .map_err(|_| StoreError::Corrupt(format!("{field} out of range in database: {value}")))
}

pub(crate) fn to_u16(value: i64, field: &'static str) -> Result<u16, StoreError> {
    u16::try_from(value)
        .map_err(|_| StoreError::Corrupt(format!("{field} out of range in database: {value}")))
}

/// Clamp a Rust `usize` limit to a SQLite-safe integer.
pub(crate) fn sql_limit(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

/// Map a uniqueness violation to a domain conflict.
pub(crate) fn conflict(err: rusqlite::Error, what: String) -> StoreError {
    match &err {
        rusqlite::Error::SqliteFailure(code, _)
            if code.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            StoreError::Conflict(what)
        }
        _ => StoreError::Sqlite(err),
    }
}

/// Lowercase hex SHA-256 digest.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Run a query returning zero or more rows through a typed mapper.
pub(crate) fn query_vec<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    map: F,
) -> Result<Vec<T>, StoreError>
where
    P: rusqlite::Params,
    F: Fn(&Row<'_>) -> Result<T, StoreError>,
{
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query(params)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(map(row)?);
    }
    Ok(out)
}

/// Run a query returning at most one row through a typed mapper.
pub(crate) fn query_opt<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    map: F,
) -> Result<Option<T>, StoreError>
where
    P: rusqlite::Params,
    F: Fn(&Row<'_>) -> Result<T, StoreError>,
{
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query(params)?;
    match rows.next()? {
        Some(row) => Ok(Some(map(row)?)),
        None => Ok(None),
    }
}
