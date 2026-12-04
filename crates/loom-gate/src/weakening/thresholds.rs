//! Thresholds (`[[threshold]]` of `.loom/weakening/loom.toml`): a number in a TOML, JSON or YAML
//! file, at an RFC 6901 JSON Pointer, that may not move the weaker way.

use std::path::Path;

use serde_json::Value;

use crate::config::{Threshold, Weaker};
use crate::text::as_text;

/// Whether the threshold `t` moved the weaker way between `base` and `head`, the contents of its
/// file at the merge base and at the head (`None`: no file there).
///
/// `Ok(Some(reason))` when the value moved the weaker way, or resolved at the merge base and
/// doesn't resolve to a number at the head (the file is gone too); `Ok(None)` otherwise, also when
/// the pointer doesn't resolve at the merge base (the audit reports that).
///
/// # Errors
/// A reason when the threshold can't be judged: the file's extension is not TOML, JSON or YAML,
/// a side is not UTF-8 or doesn't parse, or the value at the merge base is not a number.
pub fn threshold_moved(
    base: Option<&[u8]>,
    head: Option<&[u8]>,
    t: &Threshold,
) -> Result<Option<String>, String> {
    let (file, pointer) = (t.file.as_str(), t.pointer.as_str());
    let Some(base) = base else {
        return Ok(None);
    };
    let base_doc = parse(file, base)?;
    let Some(base_value) = base_doc.pointer(pointer) else {
        return Ok(None);
    };
    let Some(before) = base_value.as_f64() else {
        return Err(format!(
            "{file}: `{pointer}` is `{base_value}` at the merge base, not a number"
        ));
    };
    let Some(head) = head else {
        return Ok(Some(format!(
            "{file}: the file is gone; its threshold `{pointer}` was {base_value}"
        )));
    };
    let head_doc = parse(file, head)?;
    let Some(head_value) = head_doc.pointer(pointer).filter(|v| v.is_number()) else {
        return Ok(Some(format!(
            "{file}: `{pointer}` no longer resolves to a number; it was {base_value}"
        )));
    };
    let after = head_value.as_f64().unwrap_or(before);
    let (weaker, way) = match t.weaker {
        Weaker::Lower => (after < before, "lower"),
        Weaker::Higher => (after > before, "higher"),
    };
    Ok(weaker.then(|| {
        format!("{file}: `{pointer}` moved from {base_value} to {head_value}; {way} is weaker")
    }))
}

/// The number at the JSON Pointer `pointer` of `file`, whose content is `bytes`: what the audit
/// checks of every threshold.
///
/// # Errors
/// A reason: the file isn't TOML, JSON or YAML text that parses, the pointer doesn't resolve, or
/// what it resolves to is not a number.
pub fn threshold_number(file: &str, bytes: &[u8], pointer: &str) -> Result<f64, String> {
    let document = parse(file, bytes)?;
    let value = document
        .pointer(pointer)
        .ok_or_else(|| format!("{file}: the pointer `{pointer}` does not resolve"))?;
    value
        .as_f64()
        .ok_or_else(|| format!("{file}: `{pointer}` is `{value}`, not a number"))
}

/// `bytes`, the content of `file`, parsed by the file's extension.
fn parse(file: &str, bytes: &[u8]) -> Result<Value, String> {
    let text = as_text(bytes).ok_or_else(|| format!("{file}: the file is not UTF-8 text"))?;
    let extension = Path::new(file)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let parsed = match extension {
        "toml" => toml::from_str::<Value>(text).map_err(|e| e.to_string()),
        "json" => serde_json::from_str::<Value>(text).map_err(|e| e.to_string()),
        "yaml" | "yml" => serde_saphyr::from_str::<Value>(text).map_err(|e| e.to_string()),
        _ => {
            return Err(format!(
                "{file}: a threshold file is TOML, JSON or YAML, by its extension"
            ));
        }
    };
    parsed.map_err(|message| format!("{file}: {message}"))
}
