//! Parsing the CLI's `stream-json` output: one stdout line becomes one [`RunEvent`].

use loom_core::run::{RunEvent, Usage};
use serde_json::Value;

/// Phrases of a result's text that mean the CLI is not signed in (lower case).
const AUTH_PHRASES: [&str; 4] = [
    "invalid api key",
    "/login",
    "authentication",
    "authenticate",
];

/// The API errors that are about Jann's account or Loom's configuration, whatever their status
/// (spec P05 §11.6).
const ACCOUNT_ERRORS: [&str; 4] = [
    "billing_error",
    "account_on_hold",
    "oauth_org_not_allowed",
    "model_not_found",
];

/// Whether an API error is Loom's (a `claude` fault), not the worker's (spec P05 §11.6): an
/// outage (status 408, 5xx, or none at all: no response), or an error of the account or of
/// Loom's configuration. This is the one list of those kinds and statuses. Any other error, such
/// as `invalid_request`, is the worker's.
#[must_use]
pub fn outage(status: Option<i64>, error: &str) -> bool {
    match status {
        None | Some(408 | 500..=599) => true,
        Some(_) => ACCOUNT_ERRORS.contains(&error),
    }
}

/// Parse one line of the CLI's stdout into a typed event. Never fails: a line that is not a
/// known JSON event is kept as [`RunEvent::Unknown`] (spec R-e).
///
/// A `rate_limit_event` whose status is missing, empty or starts with `allowed` (`allowed`,
/// `allowed_warning`) is only [`RunEvent::RateLimitStatus`] and never stops a run; any other
/// status is [`RunEvent::RateLimited`]. A `system` event of subtype `api_retry` after a 429,
/// 401 or 403 stops a run too (R-o). A retry after an [`outage`] is [`RunEvent::ApiFailed`].
#[must_use]
pub fn parse_line(line: &[u8]) -> RunEvent {
    let parsed = serde_json::from_slice::<Value>(line).ok().and_then(typed);
    parsed.unwrap_or_else(|| {
        let raw = String::from_utf8_lossy(line).into_owned();
        tracing::debug!(%raw, "stream line is no known event");
        RunEvent::Unknown { raw }
    })
}

/// The typed event of a parsed line, or `None` when its type is not known.
fn typed(raw: Value) -> Option<RunEvent> {
    let kind = raw.get("type")?.as_str()?;
    match kind {
        "system" => Some(system(raw)),
        "assistant" => Some(assistant(&raw)),
        "user" => Some(RunEvent::User { raw }),
        "rate_limit_event" => Some(rate_limit(&raw)),
        "result" => Some(result(raw)),
        _ => None,
    }
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn system(raw: Value) -> RunEvent {
    let subtype = text(&raw, "subtype");
    if subtype == "init" {
        RunEvent::Init {
            session_id: text(&raw, "session_id"),
            model: text(&raw, "model"),
            cli_version: raw
                .get("claude_code_version")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    } else if subtype == "api_retry" {
        api_retry(raw)
    } else {
        RunEvent::System { subtype, raw }
    }
}

/// A retry the CLI is about to make (R-o). One after a 429 is [`RunEvent::RateLimited`] and one
/// after a 401, a 403 or an `authentication_failed` error is [`RunEvent::AuthFailed`], so the
/// run stops at once instead of letting the CLI wait and retry. One after an [`outage`] is
/// [`RunEvent::ApiFailed`]: the CLI keeps retrying, and the run goes on until it ends. Any other
/// retry stays [`RunEvent::System`].
fn api_retry(raw: Value) -> RunEvent {
    let status = raw.get("error_status").and_then(Value::as_i64);
    let error = text(&raw, "error");
    match status {
        Some(429) => RunEvent::RateLimited {
            kind: None,
            resets_at: None,
        },
        _ if error == "authentication_failed" => RunEvent::AuthFailed {
            message: retry_message(status, &error),
        },
        _ if outage(status, &error) => RunEvent::ApiFailed {
            status,
            error,
            last: false,
        },
        Some(401 | 403) => RunEvent::AuthFailed {
            message: retry_message(status, &error),
        },
        _ => RunEvent::System {
            subtype: "api_retry".to_owned(),
            raw,
        },
    }
}

/// The message of an [`RunEvent::AuthFailed`] made from an `api_retry` event.
fn retry_message(status: Option<i64>, error: &str) -> String {
    match status {
        Some(status) => format!("API retry after {status}: {error}"),
        None => format!("API retry: {error}"),
    }
}

fn assistant(raw: &Value) -> RunEvent {
    let message = raw.get("message").unwrap_or(&Value::Null);
    RunEvent::Assistant {
        message_id: text(message, "id"),
        model: text(message, "model"),
        usage: message.get("usage").map(usage),
        raw: raw.clone(),
    }
}

fn count(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

/// Token counts of a `usage` object. The cache-write split is used when the CLI reports it,
/// else all cache writes count as 5-minute ones.
fn usage(value: &Value) -> Usage {
    let split = value.get("cache_creation").filter(|c| c.is_object());
    let (short_lived, long_lived) = match split {
        Some(c) => (
            count(c, "ephemeral_5m_input_tokens").unwrap_or(0),
            count(c, "ephemeral_1h_input_tokens").unwrap_or(0),
        ),
        None => (count(value, "cache_creation_input_tokens").unwrap_or(0), 0),
    };
    Usage {
        input: count(value, "input_tokens").unwrap_or(0),
        output: count(value, "output_tokens").unwrap_or(0),
        cache_write_5m: short_lived,
        cache_write_1h: long_lived,
        cache_read: count(value, "cache_read_input_tokens").unwrap_or(0),
    }
}

fn rate_limit(raw: &Value) -> RunEvent {
    let info = raw.get("rate_limit_info").unwrap_or(&Value::Null);
    let status = text(info, "status");
    let resets_at = info.get("resetsAt").and_then(Value::as_i64);
    if status.is_empty() || status.starts_with("allowed") {
        RunEvent::RateLimitStatus {
            kind: status,
            resets_at,
        }
    } else {
        RunEvent::RateLimited {
            kind: info
                .get("rateLimitType")
                .and_then(Value::as_str)
                .map(str::to_owned),
            resets_at,
        }
    }
}

fn result(raw: Value) -> RunEvent {
    let is_error = raw
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let message = text(&raw, "result");
    let lower = message.to_lowercase();
    let status = raw.get("api_error_status").and_then(Value::as_i64);
    if status == Some(429) {
        return RunEvent::RateLimited {
            kind: None,
            resets_at: None,
        };
    }
    let signed_out = AUTH_PHRASES.iter().any(|p| lower.contains(p));
    // The CLI's own end after an API error: an outage or an account error is the last failure.
    if is_error && raw.get("terminal_reason").and_then(Value::as_str) == Some("api_error") {
        let error = text(&raw, "error");
        if outage(status, &error) && !signed_out {
            return RunEvent::ApiFailed {
                status,
                error,
                last: true,
            };
        }
    }
    if matches!(status, Some(401 | 403)) {
        return RunEvent::AuthFailed { message };
    }
    if is_error && signed_out {
        return RunEvent::AuthFailed { message };
    }
    RunEvent::Result {
        subtype: text(&raw, "subtype"),
        is_error,
        total_cost_usd: raw.get("total_cost_usd").and_then(Value::as_f64),
        raw,
    }
}

#[cfg(test)]
mod tests {
    use loom_core::run::Usage;

    use super::*;

    const NORMAL: &[u8] = include_bytes!("../tests/fixtures/streams/normal_run.jsonl");
    const AUTH: &[u8] = include_bytes!("../tests/fixtures/streams/auth_failure.jsonl");
    const REJECTED: &[u8] = include_bytes!("../tests/fixtures/streams/rate_limit_rejected.jsonl");
    const R429: &[u8] = include_bytes!("../tests/fixtures/streams/result_429.jsonl");
    const OUTAGE_529: &[u8] = include_bytes!("../tests/fixtures/streams/outage_529.jsonl");
    const OUTAGE_NO_RESPONSE: &[u8] =
        include_bytes!("../tests/fixtures/streams/outage_no_response.jsonl");
    const INVALID_REQUEST: &[u8] =
        include_bytes!("../tests/fixtures/streams/invalid_request.jsonl");

    fn lines(data: &[u8]) -> Vec<&[u8]> {
        data.split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .collect()
    }

    // AC: TU-03.2
    #[test]
    fn every_line_of_a_real_run_becomes_a_typed_event() {
        let events: Vec<RunEvent> = lines(NORMAL).into_iter().map(parse_line).collect();
        assert_eq!(events.len(), 4);
        assert!(
            events
                .iter()
                .all(|e| !matches!(e, RunEvent::Unknown { .. }))
        );
        assert!(matches!(
            &events[0],
            RunEvent::Init { session_id, model, cli_version }
                if session_id == "00000000-0000-4000-8000-000000000001"
                    && model == "claude-haiku-5-5"
                    && cli_version.as_deref() == Some("2.1.322")
        ));
        let RunEvent::Assistant {
            message_id,
            model,
            usage,
            ..
        } = &events[1]
        else {
            panic!("second line is not an assistant event: {:?}", events[1]);
        };
        assert_eq!(message_id, "msg_FAKE000000000000000001");
        assert_eq!(model, "claude-haiku-5-5");
        assert_eq!(
            *usage,
            Some(Usage {
                input: 2,
                output: 1,
                cache_write_5m: 0,
                cache_write_1h: 21522,
                cache_read: 17316,
            })
        );
        assert!(matches!(
            &events[2],
            RunEvent::RateLimitStatus { kind, resets_at: Some(1_795_891_800) } if kind == "allowed"
        ));
        assert!(matches!(
            &events[3],
            RunEvent::Result { subtype, is_error: false, total_cost_usd: Some(_), .. }
                if subtype == "success"
        ));
    }

    // AC: TU-03.2
    #[test]
    fn a_line_that_is_not_json_is_kept_as_unknown() {
        assert_eq!(
            parse_line(b"Warning: x"),
            RunEvent::Unknown {
                raw: "Warning: x".into()
            }
        );
    }

    #[test]
    fn an_unknown_event_type_is_kept_as_unknown() {
        let line = br#"{"type":"brand_new"}"#;
        assert_eq!(
            parse_line(line),
            RunEvent::Unknown {
                raw: r#"{"type":"brand_new"}"#.into()
            }
        );
    }

    #[test]
    fn other_system_and_user_events_are_typed() {
        let sys = parse_line(
            br#"{"type":"system","subtype":"api_retry","attempt":1,"error_status":400}"#,
        );
        assert!(matches!(&sys, RunEvent::System { subtype, .. } if subtype == "api_retry"));
        let compacted = parse_line(br#"{"type":"system","subtype":"compact_boundary"}"#);
        assert!(matches!(compacted, RunEvent::System { .. }));
        let user = parse_line(br#"{"type":"user","message":{"role":"user"}}"#);
        assert!(matches!(user, RunEvent::User { .. }));
    }

    // AC: TU-03.6
    #[test]
    fn a_rejected_rate_limit_is_rate_limited() {
        let event = parse_line(lines(REJECTED)[0]);
        assert_eq!(
            event,
            RunEvent::RateLimited {
                kind: Some("five_hour".into()),
                resets_at: Some(1_795_891_800),
            }
        );
    }

    // AC: TU-03.6
    #[test]
    fn an_allowed_rate_limit_is_only_status() {
        let event = parse_line(lines(NORMAL)[2]);
        assert!(matches!(event, RunEvent::RateLimitStatus { .. }));
    }

    // AC: TU-03.6
    #[test]
    fn an_allowed_warning_is_only_status() {
        let line = br#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":5,"rateLimitType":"five_hour"}}"#;
        assert_eq!(
            parse_line(line),
            RunEvent::RateLimitStatus {
                kind: "allowed_warning".into(),
                resets_at: Some(5)
            }
        );
    }

    // AC: TU-03.6
    #[test]
    fn a_rate_limit_event_without_a_status_is_only_status() {
        for line in [
            br#"{"type":"rate_limit_event","rate_limit_info":{"resetsAt":5}}"#.as_slice(),
            br#"{"type":"rate_limit_event","rate_limit_info":{"status":"","resetsAt":5}}"#,
            br#"{"type":"rate_limit_event"}"#,
        ] {
            let event = parse_line(line);
            assert!(
                matches!(event, RunEvent::RateLimitStatus { .. }),
                "{event:?}"
            );
        }
    }

    // AC: TU-03.6
    #[test]
    fn a_429_result_is_rate_limited() {
        let event = parse_line(lines(R429)[0]);
        assert!(matches!(event, RunEvent::RateLimited { .. }), "{event:?}");
    }

    // AC: TU-03.6
    #[test]
    fn an_auth_failure_is_auth_failed_not_rate_limited() {
        let events: Vec<RunEvent> = lines(AUTH).into_iter().map(parse_line).collect();
        assert!(
            events
                .iter()
                .all(|e| !matches!(e, RunEvent::RateLimited { .. }))
        );
        // The CLI's retries (lines 2 and 3) and its final result each mean the sign-in failed;
        // the first of them already ends the run.
        let failed: Vec<usize> = events
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, RunEvent::AuthFailed { .. }))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(failed, vec![1, 2, 4], "{events:?}");
        for i in failed {
            assert!(
                matches!(&events[i], RunEvent::AuthFailed { message } if message.contains("401")),
                "{:?}",
                events[i]
            );
        }
    }

    // AC: TU-03.6
    #[test]
    fn a_retry_after_a_401_or_403_is_auth_failed() {
        let recorded = parse_line(lines(AUTH)[1]);
        assert!(
            matches!(&recorded, RunEvent::AuthFailed { message } if message.contains("401")),
            "{recorded:?}"
        );
        let forbidden =
            br#"{"type":"system","subtype":"api_retry","attempt":1,"error_status":403}"#;
        assert!(matches!(parse_line(forbidden), RunEvent::AuthFailed { .. }));
        let by_name = br#"{"type":"system","subtype":"api_retry","attempt":1,"error":"authentication_failed"}"#;
        assert!(matches!(parse_line(by_name), RunEvent::AuthFailed { .. }));
    }

    // AC: TU-03.6
    #[test]
    fn a_retry_after_a_429_is_rate_limited() {
        let line = br#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":605,"error_status":429,"error":"rate_limit"}"#;
        assert_eq!(
            parse_line(line),
            RunEvent::RateLimited {
                kind: None,
                resets_at: None
            }
        );
    }

    fn retry_line(status: &str, error: &str) -> String {
        format!(
            r#"{{"type":"system","subtype":"api_retry","attempt":1,"error_status":{status},"error":"{error}"}}"#
        )
    }

    fn api_failed(status: Option<i64>, error: &str, last: bool) -> RunEvent {
        RunEvent::ApiFailed {
            status,
            error: error.to_owned(),
            last,
        }
    }

    // AC: TU-05.4
    #[test]
    fn a_retry_after_an_outage_is_an_api_failure() {
        for (status, want) in [
            ("529", Some(529)),
            ("500", Some(500)),
            ("503", Some(503)),
            ("408", Some(408)),
            ("null", None),
        ] {
            let event = parse_line(retry_line(status, "overloaded").as_bytes());
            assert_eq!(event, api_failed(want, "overloaded", false), "{status}");
        }
        let without_status = br#"{"type":"system","subtype":"api_retry","attempt":1}"#;
        assert_eq!(parse_line(without_status), api_failed(None, "", false));
    }

    // AC: TU-05.4
    #[test]
    fn a_retry_after_an_error_of_the_worker_stays_a_system_event() {
        for status in ["400", "404", "413", "422"] {
            let event = parse_line(retry_line(status, "invalid_request").as_bytes());
            assert!(
                matches!(&event, RunEvent::System { subtype, .. } if subtype == "api_retry"),
                "{status}: {event:?}"
            );
        }
    }

    // AC: TU-05.4
    #[test]
    fn a_429_and_a_failed_sign_in_keep_their_own_events() {
        let limited = parse_line(retry_line("429", "rate_limit").as_bytes());
        assert!(
            matches!(limited, RunEvent::RateLimited { .. }),
            "{limited:?}"
        );
        for status in ["401", "403"] {
            let event = parse_line(retry_line(status, "authentication_failed").as_bytes());
            assert!(
                matches!(event, RunEvent::AuthFailed { .. }),
                "{status}: {event:?}"
            );
            let plain = parse_line(retry_line(status, "forbidden").as_bytes());
            assert!(
                matches!(plain, RunEvent::AuthFailed { .. }),
                "{status}: {plain:?}"
            );
        }
        // No status and the sign-in's own error: still the sign-in, not an outage.
        let by_name = parse_line(retry_line("null", "authentication_failed").as_bytes());
        assert!(
            matches!(by_name, RunEvent::AuthFailed { .. }),
            "{by_name:?}"
        );
    }

    // AC: TU-05.4
    #[test]
    fn an_account_or_configuration_error_is_an_api_failure_whatever_its_status() {
        for (status, error) in [
            ("403", "billing_error"),
            ("400", "billing_error"),
            ("403", "account_on_hold"),
            ("403", "oauth_org_not_allowed"),
            ("404", "model_not_found"),
            ("400", "model_not_found"),
        ] {
            let event = parse_line(retry_line(status, error).as_bytes());
            assert_eq!(
                event,
                api_failed(status.parse().ok(), error, false),
                "{status} {error}"
            );
        }
    }

    // AC: TU-05.4
    #[test]
    fn the_result_of_an_outage_is_the_last_api_failure() {
        let outage = lines(OUTAGE_529);
        let events: Vec<RunEvent> = outage.iter().map(|l| parse_line(l)).collect();
        assert_eq!(events[1], api_failed(Some(529), "server_error", false));
        assert_eq!(events[2], api_failed(Some(529), "server_error", false));
        assert_eq!(events[4], api_failed(Some(529), "", true), "{events:?}");
        let silent: Vec<RunEvent> = lines(OUTAGE_NO_RESPONSE)
            .iter()
            .map(|l| parse_line(l))
            .collect();
        assert_eq!(silent[2], api_failed(None, "unknown", false));
        assert_eq!(silent[5], api_failed(None, "", true), "{silent:?}");
    }

    // AC: TU-05.4
    #[test]
    fn an_invalid_request_is_the_worker_s_and_stays_a_result() {
        let events: Vec<RunEvent> = lines(INVALID_REQUEST)
            .iter()
            .map(|l| parse_line(l))
            .collect();
        assert!(
            events
                .iter()
                .all(|e| !matches!(e, RunEvent::ApiFailed { .. })),
            "{events:?}"
        );
        assert!(matches!(
            events.last(),
            Some(RunEvent::Result { is_error: true, .. })
        ));
    }

    // AC: TU-05.4
    #[test]
    fn the_cli_s_own_message_is_not_a_real_one() {
        let recorded: Vec<RunEvent> = lines(OUTAGE_NO_RESPONSE)
            .iter()
            .map(|l| parse_line(l))
            .collect();
        let real: Vec<bool> = recorded.iter().map(RunEvent::is_real).collect();
        // The recorded real message is the second line, the `<synthetic>` one the fifth.
        assert_eq!(real, [false, true, false, false, false, false]);
    }

    // AC: TU-03.6
    #[test]
    fn a_not_signed_in_result_is_auth_failed() {
        for text in [
            "Invalid API key · Please run /login",
            "Authentication required",
        ] {
            let line = format!(
                r#"{{"type":"result","subtype":"success","is_error":true,"result":"{text}"}}"#
            );
            assert!(
                matches!(parse_line(line.as_bytes()), RunEvent::AuthFailed { .. }),
                "{text}"
            );
        }
        let ok = br#"{"type":"result","subtype":"success","is_error":true,"result":"boom"}"#;
        assert!(matches!(
            parse_line(ok),
            RunEvent::Result { is_error: true, .. }
        ));
    }

    #[test]
    fn cache_writes_split_into_5m_and_1h() {
        let split = br#"{"type":"assistant","message":{"id":"m","model":"x","usage":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":30,"cache_creation":{"ephemeral_5m_input_tokens":10,"ephemeral_1h_input_tokens":20}}}}"#;
        let total = br#"{"type":"assistant","message":{"id":"m","model":"x","usage":{"input_tokens":1,"output_tokens":2,"cache_read_input_tokens":3,"cache_creation_input_tokens":30}}}"#;
        let usage = |line: &[u8]| match parse_line(line) {
            RunEvent::Assistant { usage, .. } => usage,
            other => panic!("not an assistant event: {other:?}"),
        };
        assert_eq!(
            usage(split),
            Some(Usage {
                input: 1,
                output: 2,
                cache_write_5m: 10,
                cache_write_1h: 20,
                cache_read: 3
            })
        );
        assert_eq!(
            usage(total),
            Some(Usage {
                input: 1,
                output: 2,
                cache_write_5m: 30,
                cache_write_1h: 0,
                cache_read: 3
            })
        );
    }
}
