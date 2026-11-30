use super::{PROVIDERS, Value, fields, id, named_rows, notices, nullable, one_of};
use crate::registry::usage::data::{clock, pace, valid_label};
use std::collections::HashSet;

pub(super) fn local_data(data: &Value) -> bool {
    let mut ids = HashSet::new();
    fields(data, &["requested_mode", "generated_at", "profiles"])
        && data["requested_mode"] == "local"
        && timestamp(&data["generated_at"]).is_some()
        && named_rows(&data["profiles"], |row| {
            profile(row) && ids.insert(row["profile_id"].as_str())
        })
}

fn timestamp(value: &Value) -> Option<i64> {
    value
        .as_str()
        .filter(|text| text.len() == 20)
        .and_then(clock::parse)
}

fn version(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let mut parts = text.split('.');
    [4, 4, 6].into_iter().all(|limit| {
        parts.next().is_some_and(|part| {
            (1..=limit).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit())
        })
    }) && parts.next().is_none()
}

fn profile(row: &Value) -> bool {
    let provider = &row["provider"];
    let source = &row["source"];
    let credits = &row["reset_credits"];
    fields(
        row,
        &[
            "profile_id",
            "name",
            "provider",
            "mode",
            "source",
            "captured_at",
            "client_version",
            "plan",
            "windows",
            "reset_credits",
            "diagnostics",
        ],
    ) && id(&row["profile_id"])
        && super::name(&row["name"])
        && one_of(provider, PROVIDERS)
        && row["mode"] == "local"
        && (source.is_null()
            || (source == "codex_session_log" && provider == "codex")
            || (source == "claude_statusline" && provider == "claude"))
        && nullable(&row["captured_at"], |value| timestamp(value).is_some())
        && nullable(&row["client_version"], version)
        && nullable(&row["plan"], |plan| {
            fields(plan, &["label", "source"])
                && plan["label"].as_str().is_some_and(valid_label)
                && (plan["source"] == "user"
                    || (plan["source"] == "client_local" && provider == "codex"))
        })
        && windows(&row["windows"], provider == "codex")
        && fields(credits, &["state", "count", "expires_state", "expires_at"])
        && credits["state"] == "unsupported"
        && credits["expires_state"] == "unsupported"
        && credits["count"].is_null()
        && credits["expires_at"].is_null()
        && notices(&row["diagnostics"])
}

fn windows(value: &Value, codex: bool) -> bool {
    fields(value, &["five_hour", "weekly", "extra"])
        && window(&value["five_hour"], false)
        && window(&value["weekly"], false)
        && if codex {
            value["extra"].as_array().is_some_and(|entries| {
                entries.len() <= 8
                    && entries.iter().all(|entry| {
                        window(entry, true) && entry["label"].as_str().is_some_and(extra_label)
                    })
                    && entries
                        .windows(2)
                        .all(|pair| pair[0]["label"].as_str() < pair[1]["label"].as_str())
            })
        } else {
            value["extra"].is_null()
        }
}

fn extra_label(label: &str) -> bool {
    let duration = |value: &str| {
        matches!(
            value,
            "" | "5h" | "daily" | "weekly" | "monthly" | "annual" | "secondary"
        ) || value
            .strip_suffix('m')
            .and_then(super::decimal)
            .is_some_and(|length| (1..=1_000_000).contains(&length))
    };
    if let Some(rest) = label.strip_prefix("Other limit ") {
        let (index, suffix) = rest.split_once(' ').unwrap_or((rest, ""));
        return super::decimal(index).is_some_and(|index| (1..=999).contains(&index))
            && duration(suffix);
    }
    label == "Codex" || label.strip_prefix("Codex ").is_some_and(duration)
}

fn window(value: &Value, extra: bool) -> bool {
    let keys = [
        "used_percent",
        "resets_at",
        "captured_at",
        "window_seconds",
        "reason",
        "pace",
        "label",
    ];
    if !fields(value, &keys[..if extra { 7 } else { 6 }]) {
        return false;
    }
    let used = value["used_percent"].as_f64().filter(|used| {
        (0.0..=100.0).contains(used) && ((used * 10.0).round() - used * 10.0).abs() < 1e-9
    });
    let captured = timestamp(&value["captured_at"]);
    let resets = timestamp(&value["resets_at"]);
    let length = value["window_seconds"]
        .as_i64()
        .filter(|n| (1..=31_622_400).contains(n));
    if (used.is_none() && !value["used_percent"].is_null())
        || (resets.is_none() && !value["resets_at"].is_null())
        || (captured.is_none() && !value["captured_at"].is_null())
        || (length.is_none() && !(extra && value["window_seconds"].is_null()))
        || (used.is_some() != captured.is_some())
    {
        return false;
    }
    let reason = &value["reason"];
    match (used, resets) {
        (Some(_), Some(_)) if !reason.is_null() => return false,
        (Some(_), None) if reason != "reset_time_unknown" => return false,
        (None, _)
            if !one_of(
                reason,
                &[
                    "not_captured",
                    "not_reported",
                    "unsupported",
                    "unverified_version",
                    "reset_since_capture",
                    "capture_not_installed",
                    "invalid_record",
                ],
            ) =>
        {
            return false;
        }
        _ => (),
    }
    let expected = used.zip(resets).zip(captured).zip(length).and_then(
        |(((used, resets), captured), length)| {
            pace((used * 10.0).round() as i64, resets, captured, length)
        },
    );
    value["pace"] == serde_json::json!(expected)
}
