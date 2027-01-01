//! What each running agent has spent, and the cap the user set for it
//! (harness ADR `0008`).
//!
//! The figures are what the agent itself reports, so this guards against
//! runaway spend; it is not a security boundary.

use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{AgentEvent, TurnHooks};
use crate::day_spend::Amount;
use crate::limits::Figure;
use crate::spend_format::{TurnSpendSummary, format_tokens, format_usd, reached_soft_warning};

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
    /// What was counted so far.
    pub amount: Amount,
    /// Whether a `usage` event gave both token figures.
    pub has_tokens: bool,
    /// Whether a `usage` event gave the cost.
    pub has_cost: bool,
}

impl TurnUsage {
    /// Adds a `usage` event and returns what it added; other events
    /// add nothing.
    pub fn add(&mut self, event: &AgentEvent) -> Option<Amount> {
        let AgentEvent::Usage {
            input_tokens,
            cached_input_tokens,
            output_tokens,
            cost_micros,
        } = event
        else {
            return None;
        };
        let input = input_tokens.unwrap_or(0);
        // Never more than the input they are a part of.
        let cached_tokens = cached_input_tokens.unwrap_or(0).min(input);
        let amount = Amount {
            tokens: (input - cached_tokens).saturating_add(output_tokens.unwrap_or(0)),
            cached_tokens,
            cost_micros: cost_micros.unwrap_or(0),
        };
        self.amount.add(amount);
        self.has_tokens |= input_tokens.is_some() && output_tokens.is_some();
        self.has_cost |= cost_micros.is_some();
        Some(amount)
    }

    /// Adds what another turn spent.
    pub fn add_turn(&mut self, other: &Self) {
        self.amount.add(other.amount);
        self.has_tokens |= other.has_tokens;
        self.has_cost |= other.has_cost;
    }

    /// Summary of reported turn usage for JSON-RPC responses, omitting
    /// unreported figures.
    #[must_use]
    pub const fn summary(&self) -> TurnSpendSummary {
        TurnSpendSummary {
            tokens: if self.has_tokens {
                Some(self.amount.tokens)
            } else {
                None
            },
            cached_tokens: if self.amount.cached_tokens > 0 {
                Some(self.amount.cached_tokens)
            } else {
                None
            },
            cost_micros: if self.has_cost {
                Some(self.amount.cost_micros)
            } else {
                None
            },
        }
    }
}

/// [`TurnHooks`] that charges each `usage` event as it arrives, so a turn
/// that later fails is still counted.
pub struct Metered<H, F> {
    hooks: H,
    charge: F,
    turn: TurnUsage,
}

impl<H: TurnHooks, F: FnMut(Amount)> Metered<H, F> {
    /// Passes everything on to `hooks` and every amount spent to `charge`.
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

impl<H: TurnHooks, F: FnMut(Amount)> TurnHooks for Metered<H, F> {
    fn permission(&mut self, request: &PermissionRequest) -> PermissionDecision {
        self.hooks.permission(request)
    }

    fn event(&mut self, event: &AgentEvent) {
        if let Some(amount) = self.turn.add(event) {
            (self.charge)(amount);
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
    cap: SpendCap,
    spent: Amount,
    unreported: Option<Unreported>,
    token_warning_emitted: bool,
    cost_warning_emitted: bool,
}

impl AgentSpend {
    /// Counters at zero for the running agent `agent`.
    #[must_use]
    pub fn new(agent: &str, cap: SpendCap) -> Self {
        Self {
            agent: agent.to_owned(),
            cap,
            spent: Amount::default(),
            unreported: None,
            token_warning_emitted: false,
            cost_warning_emitted: false,
        }
    }

    /// What was counted so far.
    #[must_use]
    pub const fn spent(&self) -> Amount {
        self.spent
    }

    #[must_use]
    pub const fn cap(&self) -> SpendCap {
        self.cap
    }

    /// Changes one cap; `None` is no limit. It counts at once, and the
    /// warning about it is given again.
    pub fn set_cap(&mut self, figure: Figure, cap: Option<u64>) {
        match figure {
            Figure::Cost => {
                self.cap.cost_micros = cap;
                self.cost_warning_emitted = false;
                if cap.is_none() {
                    self.unreported.take_if(|u| *u == Unreported::Cost);
                }
            }
            Figure::Tokens => {
                self.cap.tokens = cap;
                self.token_warning_emitted = false;
                if cap.is_none() {
                    self.unreported.take_if(|u| *u == Unreported::Tokens);
                }
            }
        }
    }

    /// Why the agent takes no more prompts, when it takes none.
    #[must_use]
    pub fn refusal(&self) -> Option<String> {
        let agent = &self.agent;
        if let Some(figure) = self.unreported {
            let (what, cap_kind) = match figure {
                Unreported::Tokens => ("token count", "token"),
                Unreported::Cost => ("cost", "cost"),
            };
            return Some(format!(
                "agent `{agent}` reported no {what}, so its {cap_kind} limit cannot be enforced \
                 and it takes no more prompts; set it to no limit in the spending limits to use it"
            ));
        }
        let reached = |used: u64, cap: Option<u64>| cap.filter(|cap| used >= *cap);
        if let Some(cap) = reached(self.spent.tokens, self.cap.tokens) {
            return Some(format!(
                "agent `{agent}` reached its token limit ({} of {} tokens); raise it in the \
                 spending limits, or stop it and start a new one",
                format_tokens(self.spent.tokens),
                format_tokens(cap),
            ));
        }
        let cap = reached(self.spent.cost_micros, self.cap.cost_micros)?;
        Some(format!(
            "agent `{agent}` reached its cost limit ({} of {}); raise it in the spending limits, \
             or stop it and start a new one",
            format_usd(self.spent.cost_micros),
            format_usd(cap),
        ))
    }

    /// Emits one-time soft warnings when this agent's token or cost spend
    /// reaches 80% of its configured cap without hitting a hard refusal.
    pub fn take_soft_warnings(&mut self) -> Vec<String> {
        if self.refusal().is_some() {
            return Vec::new();
        }
        let mut warnings = Vec::new();
        if let Some(cap) = self.cap.tokens
            && !self.token_warning_emitted
            && reached_soft_warning(self.spent.tokens, cap)
        {
            self.token_warning_emitted = true;
            warnings.push(format!(
                "{}: {} of {} tokens used. At {} it takes no more prompts.",
                self.agent,
                format_tokens(self.spent.tokens),
                format_tokens(cap),
                format_tokens(cap),
            ));
        }
        if let Some(cap) = self.cap.cost_micros
            && !self.cost_warning_emitted
            && reached_soft_warning(self.spent.cost_micros, cap)
        {
            self.cost_warning_emitted = true;
            warnings.push(format!(
                "{}: {} of {} used. At {} it takes no more prompts.",
                self.agent,
                format_usd(self.spent.cost_micros),
                format_usd(cap),
                format_usd(cap),
            ));
        }
        warnings
    }

    /// Counts a turn and returns what the user should be told about it.
    /// `ended_normally` is false for a failed, cancelled or rate-limited turn,
    /// which may rightly report nothing.
    pub fn record(&mut self, turn: &TurnUsage, ended_normally: bool) -> Option<String> {
        self.spent.add(turn.amount);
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
