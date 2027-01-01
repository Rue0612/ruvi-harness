//! What the agents of a project's chats used, as `stats/list` answers it
//! (flight recorder design, step 4).

use collective::stats::WastedReason;
use collective::stats::log::{StatsReplay, estimate_tokens};
use serde::{Deserialize, Serialize};

use crate::chats::Chat;

/// The numbers of one chat. What a name calls `estimated` comes from bytes;
/// the other tokens are what the driver reported.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatStats {
    /// The chat's id, which is also its agent's.
    pub id: String,
    /// Its first message, on one line.
    pub title: String,
    /// When it was used last, in seconds of Unix time.
    pub last_used: u64,
    /// The turns that ended.
    pub turns: u64,
    /// How many of them no driver gave tokens for.
    pub unknown_turns: u64,
    /// Tokens sent that the provider had not cached.
    pub input: u64,
    /// Tokens the provider read from its cache.
    pub cache_read: u64,
    /// Tokens the provider wrote to its cache.
    pub cache_write: u64,
    /// Tokens the model wrote.
    pub output: u64,
    /// Calls that were refused.
    pub denied_calls: u64,
    /// Calls that gave no result.
    pub failed_calls: u64,
    /// Calls that asked the same again and got the same.
    pub repeated_calls: u64,
    /// What those three took.
    pub estimated_wasted: u64,
    /// Test runs that failed: no waste.
    pub failed_tests: u64,
    /// What the harness added: before messages, and as its tools' answers.
    pub estimated_added: u64,
    /// How often an agent read the rest of a long output.
    pub output_reads: u64,
    /// The log got too long, so the last numbers are missing.
    pub truncated: bool,
}

impl ChatStats {
    /// The numbers of `chat` in its log, `None` when it has none yet.
    #[must_use]
    pub fn of(chat: Chat, log: &StatsReplay) -> Option<Self> {
        let stats = &log.stats;
        if stats.turns() == 0 {
            return None;
        }
        Some(Self {
            id: chat.id,
            title: chat.title.unwrap_or_default(),
            last_used: chat.last_used,
            turns: stats.turns(),
            unknown_turns: stats.unknown_turns(),
            input: stats.input(),
            cache_read: stats.cache_read(),
            cache_write: stats.cache_write(),
            output: stats.output(),
            denied_calls: stats.wasted_by(WastedReason::Denied),
            failed_calls: stats.wasted_by(WastedReason::Failed),
            repeated_calls: stats.wasted_by(WastedReason::Repeated),
            estimated_wasted: stats.wasted_tokens(),
            failed_tests: stats.failed_tests(),
            estimated_added: estimate_tokens(log.injected_bytes),
            output_reads: log.output_reads,
            truncated: log.truncated,
        })
    }

    /// The numbers of all `chats` together, with the time of the last one.
    #[must_use]
    pub fn sum(chats: &[Self]) -> Self {
        let mut all = Self::default();
        for chat in chats {
            all.last_used = all.last_used.max(chat.last_used);
            all.truncated |= chat.truncated;
            for (sum, more) in [
                (&mut all.turns, chat.turns),
                (&mut all.unknown_turns, chat.unknown_turns),
                (&mut all.input, chat.input),
                (&mut all.cache_read, chat.cache_read),
                (&mut all.cache_write, chat.cache_write),
                (&mut all.output, chat.output),
                (&mut all.denied_calls, chat.denied_calls),
                (&mut all.failed_calls, chat.failed_calls),
                (&mut all.repeated_calls, chat.repeated_calls),
                (&mut all.estimated_wasted, chat.estimated_wasted),
                (&mut all.failed_tests, chat.failed_tests),
                (&mut all.estimated_added, chat.estimated_added),
                (&mut all.output_reads, chat.output_reads),
            ] {
                *sum = sum.saturating_add(more);
            }
        }
        all
    }
}
