//! Unit tests for per-agent spend caps.

use super::{AgentSpend, Metered, SpendCap, TurnUsage};
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{AgentEvent, TurnHooks};

fn usage(input: Option<u64>, output: Option<u64>, cost: Option<u64>) -> AgentEvent {
    AgentEvent::Usage {
        input_tokens: input,
        output_tokens: output,
        cost_micros: cost,
    }
}

fn turn(events: &[AgentEvent]) -> TurnUsage {
    let mut turn = TurnUsage::default();
    for event in events {
        turn.add(event);
    }
    turn
}

fn agent(tokens: Option<u64>, cost_micros: Option<u64>) -> AgentSpend {
    AgentSpend::new(
        "claude-1",
        "claude",
        SpendCap {
            tokens,
            cost_micros,
        },
    )
}

/// The turn that reaches a cap says so, and the agent takes no more prompts.
/// The message names the agent, the figure, the cap and the key to change.
#[test]
fn the_first_cap_reached_refuses_with_what_to_change() {
    let spent = turn(&[usage(Some(60), Some(40), Some(5))]);

    let mut by_tokens = agent(Some(150), Some(1_000));
    assert_eq!(by_tokens.record(&spent, true), None);
    assert_eq!(by_tokens.refusal(), None);
    let message = by_tokens.record(&spent, true).expect("cap reached");
    assert!(message.contains("agent `claude-1` reached its token cap (200/150 tokens"));
    assert!(
        message.contains("`agents.claude.max_session_tokens`"),
        "{message}"
    );
    assert_eq!(by_tokens.refusal(), Some(message));

    let mut by_cost = agent(None, Some(5));
    let message = by_cost.record(&spent, true).expect("cap reached");
    assert!(message.contains("cost cap (5/5 micro-USD"), "{message}");
    assert!(message.contains("`agents.claude.max_session_cost_micros`"));
}

/// A cap the user wrote is never silently unenforced: a normal turn without
/// the capped figure stops the agent, even if later turns report it.
#[test]
fn a_capped_agent_that_reports_no_figure_is_refused() {
    let cost_only = turn(&[usage(None, None, Some(1))]);
    let mut capped = agent(Some(100), None);
    let message = capped.record(&cost_only, true).expect("unenforceable");
    assert!(message.contains("reported no token count"), "{message}");
    capped.record(&turn(&[usage(Some(1), Some(1), Some(1))]), true);
    assert_eq!(capped.refusal(), Some(message));

    let half = turn(&[usage(Some(1), None, None)]);
    assert!(agent(Some(100), None).record(&half, true).is_some(), "half");
    let none = TurnUsage::default();
    let message = agent(None, Some(100)).record(&none, true).expect("no cost");
    assert!(message.contains("reported no cost"), "{message}");
}

/// A turn that was cancelled, failed or rate limited may report nothing
/// without the agent being at fault.
#[test]
fn an_interrupted_turn_without_figures_does_not_refuse_the_agent() {
    let mut capped = agent(Some(100), Some(100));
    assert_eq!(capped.record(&TurnUsage::default(), false), None);
    assert_eq!(capped.refusal(), None);
}

/// Without a per-agent cap nothing is refused, but the user learns that the
/// global cap is not seeing the spend.
#[test]
fn an_uncapped_agent_without_usage_only_warns() {
    let mut free = agent(None, None);
    let warning = free.record(&TurnUsage::default(), true).expect("warning");
    assert!(
        warning.contains("global spend cap does not count"),
        "{warning}"
    );
    assert_eq!(free.refusal(), None);
    let cost_only = turn(&[usage(None, None, Some(1))]);
    assert_eq!(free.record(&cost_only, true), None, "partly reported");
}

struct Deny(usize);

impl TurnHooks for Deny {
    fn permission(&mut self, _request: &PermissionRequest) -> PermissionDecision {
        PermissionDecision::Deny
    }

    fn event(&mut self, _event: &AgentEvent) {
        self.0 += 1;
    }
}

/// Usage is charged when it arrives, not when the turn ends, and every event
/// still reaches the wrapped hooks.
#[test]
fn usage_is_charged_as_it_arrives() {
    let mut charged = Vec::new();
    let mut metered = Metered::new(Deny(0), |tokens, cost| charged.push((tokens, cost)));
    metered.event(&usage(Some(3), Some(4), None));
    metered.event(&AgentEvent::TextDelta { text: "hi".into() });
    metered.event(&usage(None, None, Some(9)));
    assert_eq!(
        metered.usage(),
        TurnUsage {
            tokens: 7,
            cost_micros: 9,
            has_tokens: true,
            has_cost: true
        }
    );
    assert_eq!(metered.hooks.0, 3);
    assert_eq!(charged, [(7, 0), (0, 9)]);
}

#[test]
fn blocked_reason_reports_cap_and_unreported_usage() {
    let mut capped = AgentSpend::new(
        "c-1",
        "claude",
        SpendCap {
            tokens: Some(100),
            cost_micros: None,
        },
    );
    assert_eq!(capped.blocked_reason(), None);
    capped.record(
        &TurnUsage {
            tokens: 100,
            cost_micros: 0,
            has_tokens: true,
            has_cost: false,
        },
        true,
    );
    assert_eq!(capped.blocked_reason(), Some("Spend cap reached"));

    let mut unreported = AgentSpend::new(
        "c-2",
        "claude",
        SpendCap {
            tokens: None,
            cost_micros: Some(50),
        },
    );
    unreported.record(&TurnUsage::default(), true);
    assert_eq!(
        unreported.blocked_reason(),
        Some("Usage unreported; spend cap active")
    );
}
