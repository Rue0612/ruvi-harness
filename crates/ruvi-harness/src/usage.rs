//! Formatting for `:Harness usage` and `:Harness running` daemon status output.

use ruvi_harnessd::quotas::QuotaSnapshot;
use ruvi_harnessd::spend_format::{format_tokens, format_usd};
use serde_json::Value;

/// Formats a `daemon/status` response's `quotaSnapshot` into a concise
/// one-line budget readout showing session tokens, USD spend, and active
/// agents against their configured caps.
pub fn format_status(res: &Value) -> Result<String, String> {
    let snapshot_val = res
        .get("quotaSnapshot")
        .filter(|v| !v.is_null())
        .ok_or_else(|| "daemon status did not include quotaSnapshot".to_owned())?;
    let snapshot: QuotaSnapshot =
        serde_json::from_value(snapshot_val.clone()).map_err(|err| err.to_string())?;
    Ok(format_snapshot(&snapshot))
}

/// Formats a [`QuotaSnapshot`] into a concise session budget readout.
#[must_use]
pub fn format_snapshot(snapshot: &QuotaSnapshot) -> String {
    let usage = &snapshot.usage;
    let limits = &snapshot.limits;
    let remaining_tokens = limits.max_session_tokens.saturating_sub(usage.tokens_used);
    let remaining_cost = limits
        .max_session_cost_micros
        .saturating_sub(usage.cost_micros_used);
    let cached = match usage.cached_tokens_used {
        0 => String::new(),
        cached => format!(" · {} cached", format_tokens(cached)),
    };
    format!(
        "session usage: {} / {} tok ({} left){cached} · {} / {} ({} left) · agents {}/{}",
        format_tokens(usage.tokens_used),
        format_tokens(limits.max_session_tokens),
        format_tokens(remaining_tokens),
        format_usd(usage.cost_micros_used),
        format_usd(limits.max_session_cost_micros),
        format_usd(remaining_cost),
        usage.active_agents,
        limits.max_global_agents,
    )
}

/// One-line summary of `agent/list`.
#[cfg(unix)]
#[must_use]
pub fn running_text(res: &Value) -> String {
    let items: Vec<String> = res["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|a| {
            format!(
                "{} ({})",
                a["id"].as_str().unwrap_or_default(),
                a["backend"].as_str().unwrap_or_default()
            )
        })
        .collect();
    if items.is_empty() {
        "no running agents".to_owned()
    } else {
        items.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use ruvi_harnessd::quotas::{GlobalQuotas, QuotaUsage};
    use serde_json::json;

    use super::*;

    #[test]
    fn formats_daemon_status_quota_snapshot_in_readable_usd_and_tokens() {
        let status = json!({
            "quotaSnapshot": {
                "limits": {
                    "max_global_agents": 4,
                    "max_global_commands": 4,
                    "max_global_small_commands": 16,
                    "max_disk_bytes": 10_737_418_240_u64,
                    "max_session_tokens": 2_000_000_u64,
                    "max_session_cost_micros": 25_000_000_u64
                },
                "usage": {
                    "active_agents": 2,
                    "active_commands": 1,
                    "disk_bytes_used": 0,
                    "tokens_used": 42_500_u64,
                    "cached_tokens_used": 900_000_u64,
                    "cost_micros_used": 1_250_000_u64
                }
            }
        });
        let text = format_status(&status).unwrap();
        assert_eq!(
            text,
            "session usage: 42.5k / 2M tok (2M left) · 900k cached · $1.25 / $25.00 ($23.75 left) · agents 2/4"
        );
        assert!(!text.contains("micro-USD"));
    }

    #[test]
    fn formats_snapshot_at_cap_without_underflow() {
        let snap = QuotaSnapshot {
            limits: GlobalQuotas {
                max_global_agents: 4,
                max_session_tokens: 100_000,
                max_session_cost_micros: 5_000_000,
                ..GlobalQuotas::default()
            },
            usage: QuotaUsage {
                active_agents: 4,
                tokens_used: 120_000,
                cost_micros_used: 5_500_000,
                ..QuotaUsage::default()
            },
        };
        let text = format_snapshot(&snap);
        assert_eq!(
            text,
            "session usage: 120k / 100k tok (0 left) · $5.50 / $5.00 ($0.00 left) · agents 4/4"
        );
    }

    #[test]
    fn missing_quota_snapshot_returns_error() {
        assert!(format_status(&json!({})).is_err());
    }
}
