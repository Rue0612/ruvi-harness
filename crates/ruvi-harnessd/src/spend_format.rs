//! Human-readable formatting for token counts, disk space, USD spend, and soft budget
//! warning thresholds shared across `ruvi-harnessd` and `ruvi-harness`.

use serde::{Deserialize, Serialize};

/// Percentage of a configured cap at which a one-time soft warning is emitted.
pub const SOFT_WARNING_PERCENT: u64 = 80;

/// Microdollars per one US cent (`$0.01`).
const MICROS_PER_CENT: u128 = 10_000;
/// Bytes of a GiB.
const GIB: u128 = 1 << 30;
/// Half a US cent in microdollars, for nearest-cent rounding.
const HALF_CENT_MICROS: u128 = 5_000;

/// Per-turn spend summary included in `agent/prompt` JSON-RPC responses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSpendSummary {
    /// Tokens reported during this turn, if the agent reported token counts,
    /// without those read again from a cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// Those read again from a cache, when there were any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<u64>,
    /// Cost reported during this turn in USD microdollars, if reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
}

/// Remaining global session budget included in `agent/prompt` JSON-RPC
/// responses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetRemaining {
    /// Remaining session tokens before the global token cap trips.
    pub tokens: u64,
    /// Remaining session cost in USD microdollars before the global cost cap
    /// trips.
    pub cost_micros: u64,
}

/// Formats USD microdollars (`$1.00 = 1_000_000`) into plain-language USD.
///
/// Zero formats as `$0.00`, non-zero amounts under one cent format as `<$0.01`,
/// and larger amounts round to the nearest cent (for example, `$0.08` or
/// `$25.00`).
#[must_use]
pub fn format_usd(micros: u64) -> String {
    if micros == 0 {
        return "$0.00".to_owned();
    }
    let micros = u128::from(micros);
    if micros < MICROS_PER_CENT {
        return "<$0.01".to_owned();
    }
    let cents = (micros + HALF_CENT_MICROS) / MICROS_PER_CENT;
    format!("${}.{:02}", cents / 100, cents % 100)
}

/// Formats bytes in GiB with one decimal (`11.9 GiB`), rounded down.
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    let tenths = u128::from(bytes) * 10 / GIB;
    format!("{}.{} GiB", tenths / 10, tenths % 10)
}

/// Formats a token count in compact readable units (`420`, `4.2k`, `2M`).
#[must_use]
pub fn format_tokens(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    let value = u128::from(tokens);
    let k_tenths = (value + 50) / 100;
    if k_tenths < 10_000 {
        return format_tenths(k_tenths, 'k');
    }
    let m_tenths = (value + 50_000) / 100_000;
    if m_tenths < 10_000 {
        return format_tenths(m_tenths, 'M');
    }
    let b_tenths = (value + 50_000_000) / 100_000_000;
    format_tenths(b_tenths, 'B')
}

/// Formats a compact turn spend segment (for example, `4.2k tok · 90k cached ·
/// $0.08`) with what was reported, or `None` when nothing was.
#[must_use]
pub fn format_turn_spend(spent: &TurnSpendSummary) -> Option<String> {
    let parts = [
        spent.tokens.map(|n| format!("{} tok", format_tokens(n))),
        spent
            .cached_tokens
            .map(|n| format!("{} cached", format_tokens(n))),
        spent.cost_micros.map(format_usd),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Returns `true` when `used` has reached at least [`SOFT_WARNING_PERCENT`]% of
/// `limit` while still strictly below the hard cap (`used < limit`).
#[must_use]
pub const fn reached_soft_warning(used: u64, limit: u64) -> bool {
    limit > 0
        && used < limit
        && (used as u128) * 100 >= (limit as u128) * (SOFT_WARNING_PERCENT as u128)
}

fn format_tenths(tenths: u128, suffix: char) -> String {
    let whole = tenths / 10;
    let frac = tenths % 10;
    if frac == 0 {
        format!("{whole}{suffix}")
    } else {
        format!("{whole}.{frac}{suffix}")
    }
}
