//! The flight recorder's daemon side (flight recorder design §3, step 2):
//! each agent's turns and the tool calls its user refused go to the task's
//! stats log, `stats/<id>.jsonl` in the directory of its chat.
//!
//! A turn's counts are the driver's own `usage` events. They are recorded as
//! `driver` only when every event of the turn gave both token figures;
//! otherwise the turn is `unknown` with no counts, never a guess. A refused
//! permission ask is a `wasted` call with reason `denied`; its bytes are the
//! tool input the model wrote, which the turn paid for and lost.
//!
//! The recorder never stops an agent: a log that cannot be opened or written
//! is reported once on the daemon's stderr, then left alone.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use collective::stats::log::{InjectedKind, StatsLog, StatsRecord};
use collective::stats::{TokenSource, WastedReason};

use serde_json::Value;

use crate::agent_output_read::TOOL_OUTPUT_READ;
use crate::agent_stats_calls::{SeenCalls, call_record, text_of};
use crate::agent_turn_facts::TurnFacts;
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{AgentEvent, TurnHooks};

/// One agent's stats log, or nothing when it could not be opened, with the
/// turn in progress and the calls seen, for the calls its MCP tools serve.
#[derive(Debug)]
pub struct AgentStats {
    log: Mutex<Option<StatsLog>>,
    agent: String,
    turn: AtomicU64,
    seen: Mutex<SeenCalls>,
    /// What the turn in progress did so far.
    facts: Mutex<TurnFacts>,
}

impl AgentStats {
    /// Opens the log of `task_id` under `home` and marks a new session
    /// with a `start` line.
    #[must_use]
    pub fn open(home: &Path, task_id: &str) -> Self {
        let log = match StatsLog::open(home, task_id) {
            Ok(log) => Some(log),
            Err(err) => {
                eprintln!("ruvi-harnessd: no stats log for task {task_id}: {err}");
                None
            }
        };
        let stats = Self {
            log: Mutex::new(log),
            agent: task_id.to_owned(),
            turn: AtomicU64::new(0),
            seen: Mutex::default(),
            facts: Mutex::default(),
        };
        stats.record(vec![StatsRecord::Start { at_ms: now_ms() }]);
        stats
    }

    /// A recorder that keeps nothing.
    #[must_use]
    pub fn disabled() -> Self {
        Self {
            log: Mutex::new(None),
            agent: String::new(),
            turn: AtomicU64::new(0),
            seen: Mutex::default(),
            facts: Mutex::default(),
        }
    }

    /// Marks `turn` as the turn in progress, for the calls served during it.
    pub fn set_turn(&self, turn: u64) {
        self.turn.store(turn, Ordering::Relaxed);
        self.take_facts();
    }

    /// What the turn did so far. Told once.
    pub fn take_facts(&self) -> TurnFacts {
        let mut facts = self.facts.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *facts)
    }

    /// Records what one call an MCP tool of this agent answered put into its
    /// context, and the call itself when it was refused, gave no result,
    /// failed its tests or repeated an earlier one.
    /// Notes its facts for [`Self::take_facts`], also without a log.
    pub fn record_call(&self, tool: &str, arguments: &Value, result: &Value) {
        let mut facts = self.facts.lock().unwrap_or_else(PoisonError::into_inner);
        facts.note(tool, arguments, result);
        drop(facts);
        let turn = self.turn.load(Ordering::Relaxed);
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let wasted = call_record(&self.agent, turn, tool, arguments, result, &mut seen);
        drop(seen);
        let what = if tool == TOOL_OUTPUT_READ {
            InjectedKind::OutputRead
        } else {
            InjectedKind::ToolResult
        };
        let injected = self.injected(text_of(result).len(), what);
        self.record(injected.into_iter().chain(wasted).collect());
    }

    /// Records what the harness put before the message of the turn in
    /// progress: `sent` bytes went to the agent, of which `message` were the
    /// message.
    pub fn record_sent(&self, sent: usize, message: usize) {
        let added = self.injected(sent.saturating_sub(message), InjectedKind::PushBlock);
        self.record(added.into_iter().collect());
    }

    fn injected(&self, bytes: usize, what: InjectedKind) -> Option<StatsRecord> {
        (bytes > 0).then(|| StatsRecord::Injected {
            agent: self.agent.clone(),
            turn: self.turn.load(Ordering::Relaxed),
            bytes: bytes as u64,
            what,
        })
    }

    /// Appends `records` in order. After a write fails the log is dropped,
    /// so one broken disk does not repeat its error every turn.
    pub fn record(&self, records: Vec<StatsRecord>) {
        let mut guard = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(log) = guard.as_mut() else {
            return;
        };
        for record in records {
            if let Err(err) = log.append(record) {
                eprintln!("ruvi-harnessd: stats log write failed, recording stops: {err}");
                *guard = None;
                return;
            }
        }
    }
}

/// [`TurnHooks`] that pass everything on to `hooks` and note what the turn
/// costs: its usage and the calls refused.
pub struct Recorded<H> {
    hooks: H,
    agent: String,
    turn: u64,
    input: u64,
    cached: u64,
    output: u64,
    usage_events: u64,
    partial: bool,
    wasted: Vec<StatsRecord>,
}

impl<H: TurnHooks> Recorded<H> {
    /// Records turn `turn` of `agent` around `hooks`.
    pub fn new(hooks: H, agent: &str, turn: u64) -> Self {
        Self {
            hooks,
            agent: agent.to_owned(),
            turn,
            input: 0,
            cached: 0,
            output: 0,
            usage_events: 0,
            partial: false,
            wasted: Vec::new(),
        }
    }

    /// The hooks inside.
    pub fn hooks(&self) -> &H {
        &self.hooks
    }

    /// The refused calls in order, then the turn's counts.
    #[must_use]
    pub fn records(&self) -> Vec<StatsRecord> {
        let measured = self.usage_events > 0 && !self.partial;
        let (input, cache_read, output, source) = if measured {
            (self.input, self.cached, self.output, TokenSource::Driver)
        } else {
            (0, 0, 0, TokenSource::Unknown)
        };
        let mut records = self.wasted.clone();
        records.push(StatsRecord::Turn {
            agent: self.agent.clone(),
            turn: self.turn,
            input,
            cache_read,
            cache_write: 0,
            output,
            source,
        });
        records
    }
}

impl<H: TurnHooks> TurnHooks for Recorded<H> {
    fn permission(&mut self, request: &PermissionRequest) -> PermissionDecision {
        let decision = self.hooks.permission(request);
        if matches!(
            decision,
            PermissionDecision::Deny | PermissionDecision::TooLong
        ) {
            self.wasted.push(StatsRecord::Wasted {
                agent: self.agent.clone(),
                turn: self.turn,
                tool: request.tool.clone(),
                reason: WastedReason::Denied,
                bytes: request.input.to_string().len() as u64,
                args_sha256: None,
                result_sha256: None,
            });
        }
        decision
    }

    fn event(&mut self, event: &AgentEvent) {
        if let AgentEvent::Usage {
            input_tokens,
            cached_input_tokens,
            output_tokens,
            ..
        } = event
        {
            self.usage_events += 1;
            match (input_tokens, output_tokens) {
                (Some(input), Some(output)) => {
                    let cached = cached_input_tokens.unwrap_or(0).min(*input);
                    self.input = self.input.saturating_add(input - cached);
                    self.cached = self.cached.saturating_add(cached);
                    self.output = self.output.saturating_add(*output);
                }
                _ => self.partial = true,
            }
        }
        self.hooks.event(event);
    }
}

/// Unix time in milliseconds; 0 if the clock is before 1970.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
#[path = "agent_stats_tests.rs"]
mod tests;
