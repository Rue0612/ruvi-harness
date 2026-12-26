//! What each running agent has spent, and the cap the user set for it
//! (harness ADR `0008`).
//!
//! The figures are what the agent itself reports, so this guards against
//! runaway spend; it is not a security boundary.

use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{AgentEvent, TurnHooks};

/// The cap on one running agent, from its
/// `[plugin.ruvi-harness.config.agents.<id>]` table. Unset figures are not
/// capped per agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpendCap {
    /// `max_session_tokens`.
    pub tokens: Option<u64>,
    /// `max_session_cost_micros`, in USD microdollars.
    pub cost_micros: Option<u64>,
}

/// What one turn has reported spending.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TurnUsage {
    /// Tokens counted so far.
    pub tokens: u64,
    /// Cost counted so far, in USD microdollars.
    pub cost_micros: u64,
    /// Whether a `usage` event gave both token figures.
    pub has_tokens: bool,
    /// Whether a `usage` event gave the cost.
    pub has_cost: bool,
}

impl TurnUsage {
    /// Adds a `usage` event and returns the `(tokens, cost)` it added; other
    /// events add nothing.
    pub fn add(&mut self, event: &AgentEvent) -> Option<(u64, u64)> {
        let AgentEvent::Usage {
            input_tokens,
            output_tokens,
            cost_micros,
        } = event
        else {
            return None;
        };
        let tokens = input_tokens
            .unwrap_or(0)
            .saturating_add(output_tokens.unwrap_or(0));
        let cost = cost_micros.unwrap_or(0);
        self.tokens = self.tokens.saturating_add(tokens);
        self.cost_micros = self.cost_micros.saturating_add(cost);
        self.has_tokens |= input_tokens.is_some() && output_tokens.is_some();
        self.has_cost |= cost_micros.is_some();
        Some((tokens, cost))
    }
}

/// [`TurnHooks`] that charges each `usage` event as it arrives, so a turn
/// that later fails is still counted.
pub struct Metered<H, F> {
    hooks: H,
    charge: F,
    turn: TurnUsage,
}

impl<H: TurnHooks, F: FnMut(u64, u64)> Metered<H, F> {
    /// Passes everything on to `hooks` and every `(tokens, cost)` to `charge`.
    pub fn new(hooks: H, charge: F) -> Self {
        Self {
            hooks,
            charge,
            turn: TurnUsage::default(),
        }
    }

    /// What the turn has reported so far.
    pub fn usage(&self) -> TurnUsage {
        self.turn
    }
}

impl<H: TurnHooks, F: FnMut(u64, u64)> TurnHooks for Metered<H, F> {
    fn permission(&mut self, request: &PermissionRequest) -> PermissionDecision {
        self.hooks.permission(request)
    }

    fn event(&mut self, event: &AgentEvent) {
        if let Some((tokens, cost)) = self.turn.add(event) {
            (self.charge)(tokens, cost);
        }
        self.hooks.event(event);
    }
}

/// A capped figure the agent did not report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unreported {
    Tokens,
    Cost,
}

/// The counters of one running agent.
#[derive(Clone, Debug)]
pub struct AgentSpend {
    agent: String,
    table: String,
    cap: SpendCap,
    tokens: u64,
    cost_micros: u64,
    unreported: Option<Unreported>,
}

impl AgentSpend {
    /// Counters at zero for the running agent `agent`, started from the
    /// config table `agents.<table>`.
    #[must_use]
    pub fn new(agent: &str, table: &str, cap: SpendCap) -> Self {
        Self {
            agent: agent.to_owned(),
            table: table.to_owned(),
            cap,
            tokens: 0,
            cost_micros: 0,
            unreported: None,
        }
    }

    /// Tokens counted so far.
    #[must_use]
    pub const fn tokens(&self) -> u64 {
        self.tokens
    }

    /// Short reason for the map when this agent takes no more prompts.
    #[must_use]
    pub fn blocked_reason(&self) -> Option<&'static str> {
        if self.unreported.is_some() {
            return Some("Usage unreported; spend cap active");
        }
        let tokens_hit = self.cap.tokens.is_some_and(|cap| self.tokens >= cap);
        let cost_hit = self
            .cap
            .cost_micros
            .is_some_and(|cap| self.cost_micros >= cap);
        (tokens_hit || cost_hit).then_some("Spend cap reached")
    }

    /// Why the agent takes no more prompts, when it takes none.
    #[must_use]
    pub fn refusal(&self) -> Option<String> {
        let Self { agent, table, .. } = self;
        if let Some(figure) = self.unreported {
            let (what, key) = match figure {
                Unreported::Tokens => ("token count", "max_session_tokens"),
                Unreported::Cost => ("cost", "max_session_cost_micros"),
            };
            return Some(format!(
                "agent `{agent}` reported no {what}, so `agents.{table}.{key}` cannot be \
                 enforced and it takes no more prompts; remove the cap and restart the daemon \
                 to use this agent"
            ));
        }
        let reached = |used: u64, cap: Option<u64>| cap.filter(|cap| used >= *cap);
        let (what, used, cap, unit, key) = if let Some(cap) = reached(self.tokens, self.cap.tokens)
        {
            ("token", self.tokens, cap, "tokens", "max_session_tokens")
        } else {
            let cap = reached(self.cost_micros, self.cap.cost_micros)?;
            let used = self.cost_micros;
            ("cost", used, cap, "micro-USD", "max_session_cost_micros")
        };
        Some(format!(
            "agent `{agent}` reached its {what} cap ({used}/{cap} {unit}, \
             `agents.{table}.{key}`); stop it and start a new one, or raise the cap and \
             restart the daemon"
        ))
    }

    /// Counts a turn and returns what the user should be told about it.
    /// `ended_normally` is false for a failed, cancelled or rate-limited turn,
    /// which may rightly report nothing.
    pub fn record(&mut self, turn: &TurnUsage, ended_normally: bool) -> Option<String> {
        self.tokens = self.tokens.saturating_add(turn.tokens);
        self.cost_micros = self.cost_micros.saturating_add(turn.cost_micros);
        if ended_normally {
            if self.cap.tokens.is_some() && !turn.has_tokens {
                self.unreported = Some(Unreported::Tokens);
            } else if self.cap.cost_micros.is_some() && !turn.has_cost {
                self.unreported = Some(Unreported::Cost);
            }
        }
        self.refusal().or_else(|| {
            let uncounted = self.cap == SpendCap::default() && !turn.has_tokens && !turn.has_cost;
            uncounted.then(|| {
                format!(
                    "agent `{}` reported no usage, so the global spend cap does not count \
                     this turn",
                    self.agent
                )
            })
        })
    }
}

#[cfg(test)]
#[path = "spend_tests.rs"]
mod tests;
