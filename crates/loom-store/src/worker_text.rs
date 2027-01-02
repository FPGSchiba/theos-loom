//! The one way a text that a worker may have written goes into the database.
//!
//! A worker's text reaches the records in many places: what its log holds, what a tool printed, what
//! an error quotes. It may hold a NUL, which PostgreSQL takes neither in a `text` nor in a `jsonb`
//! column: the write fails, and would fail for ever. So every `jsonb` value is bound as a [`Jsonb`],
//! and every free text as [`text`]; both store the replacement character instead.
//! `sqlx::types::Json` is for reading only.

use std::borrow::Cow;

use serde::Serialize;
use serde_json::Value;
use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::postgres::{PgArgumentBuffer, PgTypeInfo};
use sqlx::types::Json;
use sqlx::{Encode, Postgres, Type};

const NUL: char = '\0';
/// What stands for a NUL.
const REPLACED: &str = "\u{fffd}";

/// A value bound to a `jsonb` column.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Jsonb<T>(pub(crate) T);

impl<T> Type<Postgres> for Jsonb<T> {
    fn type_info() -> PgTypeInfo {
        <Json<Value> as Type<Postgres>>::type_info()
    }

    fn compatible(ty: &PgTypeInfo) -> bool {
        <Json<Value> as Type<Postgres>>::compatible(ty)
    }
}

impl<'q, T: Serialize> Encode<'q, Postgres> for Jsonb<T> {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        let value = clean(serde_json::to_value(&self.0)?);
        <Json<Value> as Encode<'q, Postgres>>::encode(Json(value), buf)
    }
}

/// `text` as a `text` column takes it.
pub(crate) fn text(text: &str) -> Cow<'_, str> {
    if text.contains(NUL) {
        Cow::Owned(text.replace(NUL, REPLACED))
    } else {
        Cow::Borrowed(text)
    }
}

/// `value` with every text in it, the names included, as [`text`] gives it.
fn clean(value: Value) -> Value {
    match value {
        Value::String(s) => Value::String(text(&s).into_owned()),
        Value::Array(items) => Value::Array(items.into_iter().map(clean).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(name, value)| (text(&name).into_owned(), clean(value)))
                .collect(),
        ),
        other @ (Value::Null | Value::Bool(_) | Value::Number(_)) => other,
    }
}
