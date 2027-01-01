//! Pure types for the `:harnessstats` token flight recorder
//! (`docs/memory-design.md` §8). No I/O: persistence lives elsewhere.

use serde::{Deserialize, Serialize};

#[path = "stats_log.rs"]
pub mod log;

/// Where a turn's token counts came from. Counts are never guessed.
///
/// `Unknown` means the harness does not intermediate the traffic (for example
/// subscriptions), so no trustworthy numbers exist for that turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenSource {
    /// Read from the API response by the egress proxy on credential hosts.
    Proxy,
    /// Reported by the agent driver (for example Claude Code's stream JSON).
    Driver,
    /// Not intermediated by the harness; the counts are not meaningful.
    Unknown,
}

/// Token counts for one turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnUsage {
    /// Uncached input tokens.
    pub input: u64,
    /// Input tokens served from the provider's prompt cache.
    pub cache_read: u64,
    /// Input tokens written to the provider's prompt cache.
    pub cache_write: u64,
    /// Output tokens.
    pub output: u64,
    /// Where these counts came from.
    pub source: TokenSource,
}

/// Provider cache price multipliers, relative to the base input price.
///
/// This is per-provider data, not a general fact.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CacheMultipliers {
    /// Multiplier for cache-read tokens.
    pub read: f64,
    /// Multiplier for cache-write tokens.
    pub write: f64,
}

/// Anthropic's prompt-caching pricing with the 5-minute TTL.
pub const ANTHROPIC_5M: CacheMultipliers = CacheMultipliers {
    read: 0.1,
    write: 1.25,
};

/// Cost-weighted input tokens: `input + read * cache_read + write * cache_write`.
///
/// `input` is the uncached input token count, so cached tokens are not
/// counted twice.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "token counts stay far below 2^53; the metric is approximate by nature"
)]
pub fn cost_weighted_input(u: &TurnUsage, m: CacheMultipliers) -> f64 {
    u.input as f64 + m.read * u.cache_read as f64 + m.write * u.cache_write as f64
}

/// Why a tool call counts as wasted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WastedReason {
    /// The call was denied by policy.
    Denied,
    /// The call failed.
    Failed,
    /// The call repeated earlier arguments and got the same result.
    Repeated,
}

/// A tool call that produced no value, with the tokens it cost.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WastedCall {
    /// Tool name.
    pub tool: String,
    /// Why the call was wasted.
    pub reason: WastedReason,
    /// Tokens the call cost.
    pub tokens: u64,
}

/// Aggregated statistics for one task. All additions saturate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskStats {
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    turns: u64,
    unknown_turns: u64,
    denied_calls: u64,
    failed_calls: u64,
    repeated_calls: u64,
    wasted_tokens: u64,
    failed_tests: u64,
    failed_test_tokens: u64,
}

impl TaskStats {
    /// Adds one turn. Turns with an `Unknown` source are counted separately
    /// and contribute no tokens, so they stay visible via [`Self::has_unknown`].
    pub fn record_turn(&mut self, u: TurnUsage) {
        self.turns = self.turns.saturating_add(1);
        if u.source == TokenSource::Unknown {
            self.unknown_turns = self.unknown_turns.saturating_add(1);
            return;
        }
        self.input = self.input.saturating_add(u.input);
        self.cache_read = self.cache_read.saturating_add(u.cache_read);
        self.cache_write = self.cache_write.saturating_add(u.cache_write);
        self.output = self.output.saturating_add(u.output);
    }

    /// Adds one wasted call.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the recorder takes ownership of the event, as `record_turn` does"
    )]
    pub fn record_wasted(&mut self, w: WastedCall) {
        let calls = match w.reason {
            WastedReason::Denied => &mut self.denied_calls,
            WastedReason::Failed => &mut self.failed_calls,
            WastedReason::Repeated => &mut self.repeated_calls,
        };
        *calls = calls.saturating_add(1);
        self.wasted_tokens = self.wasted_tokens.saturating_add(w.tokens);
    }

    /// Adds one test or check run that finished and reported failures: its
    /// own category, because a failure can be useful or wasted.
    pub fn record_failed_test(&mut self, tokens: u64) {
        self.failed_tests = self.failed_tests.saturating_add(1);
        self.failed_test_tokens = self.failed_test_tokens.saturating_add(tokens);
    }

    /// Total cost-weighted input over the known-source turns.
    #[must_use]
    pub fn cost_weighted_input(&self, m: CacheMultipliers) -> f64 {
        cost_weighted_input(
            &TurnUsage {
                input: self.input,
                cache_read: self.cache_read,
                cache_write: self.cache_write,
                output: self.output,
                source: TokenSource::Driver,
            },
            m,
        )
    }

    /// Total uncached input tokens.
    #[must_use]
    pub fn input(&self) -> u64 {
        self.input
    }

    /// Total cache-read tokens.
    #[must_use]
    pub fn cache_read(&self) -> u64 {
        self.cache_read
    }

    /// Total cache-write tokens.
    #[must_use]
    pub fn cache_write(&self) -> u64 {
        self.cache_write
    }

    /// Total output tokens.
    #[must_use]
    pub fn output(&self) -> u64 {
        self.output
    }

    /// Number of wasted calls.
    #[must_use]
    pub fn wasted_calls(&self) -> u64 {
        self.denied_calls
            .saturating_add(self.failed_calls)
            .saturating_add(self.repeated_calls)
    }

    /// Number of calls wasted for this `reason`.
    #[must_use]
    pub fn wasted_by(&self, reason: WastedReason) -> u64 {
        match reason {
            WastedReason::Denied => self.denied_calls,
            WastedReason::Failed => self.failed_calls,
            WastedReason::Repeated => self.repeated_calls,
        }
    }

    /// Tokens spent on wasted calls. The flight recorder fills this with an
    /// estimate derived from bytes (see [`log::estimate_tokens`]).
    #[must_use]
    pub fn wasted_tokens(&self) -> u64 {
        self.wasted_tokens
    }

    /// Number of turns, those with an `Unknown` source included.
    #[must_use]
    pub fn turns(&self) -> u64 {
        self.turns
    }

    /// Number of turns whose source was `Unknown`.
    #[must_use]
    pub fn unknown_turns(&self) -> u64 {
        self.unknown_turns
    }

    /// Whether any turn had an `Unknown` source, so totals are incomplete.
    #[must_use]
    pub fn has_unknown(&self) -> bool {
        self.unknown_turns > 0
    }

    /// Test or check runs that finished with failures.
    #[must_use]
    pub fn failed_tests(&self) -> u64 {
        self.failed_tests
    }

    /// Estimated tokens of those runs.
    #[must_use]
    pub fn failed_test_tokens(&self) -> u64 {
        self.failed_test_tokens
    }
}

#[cfg(test)]
#[path = "stats_tests.rs"]
mod tests;
