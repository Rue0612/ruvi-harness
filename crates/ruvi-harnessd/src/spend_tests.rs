//! Unit tests for per-agent spend caps.

use super::{AgentSpend, Metered, SpendCap, TurnUsage};
use crate::backend::permission::{PermissionDecision, PermissionRequest};
use crate::backend::{AgentEvent, TurnHooks};
use crate::day_spend::Amount;
use crate::limits::Figure;

fn usage(input: Option<u64>, output: Option<u64>, cost: Option<u64>) -> AgentEvent {
    AgentEvent::Usage {
        input_tokens: input,
        cached_input_tokens: None,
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
        SpendCap {
            tokens,
            cost_micros,
        },
    )
}

/// The turn that reaches a cap says so, and the agent takes no more prompts.
/// The message uses plain language, formatted tokens/USD, and recovery steps.
#[test]
fn the_first_cap_reached_refuses_with_what_to_change() {
    let spent = turn(&[usage(Some(60), Some(40), Some(50_000))]);

    let mut by_tokens = agent(Some(150), Some(1_000_000));
    assert_eq!(by_tokens.record(&spent, true), None);
    assert_eq!(by_tokens.refusal(), None);
    let message = by_tokens.record(&spent, true).expect("cap reached");
    assert!(
        message.contains("agent `claude-1` reached its token limit (200 of 150 tokens)"),
        "{message}"
    );
    assert!(message.contains("start a new one"), "{message}");
    assert!(message.contains("spending limits"), "{message}");
    assert!(!message.contains("config.toml"), "{message}");
    assert_eq!(by_tokens.refusal(), Some(message));

    let mut by_cost = agent(None, Some(50_000));
    let message = by_cost.record(&spent, true).expect("cap reached");
    assert!(
        message.contains("agent `claude-1` reached its cost limit ($0.05 of $0.05)"),
        "{message}"
    );
    assert!(!message.contains("micro-USD"), "{message}");
    assert!(
        !message.contains("agents.claude.max_session_cost_micros"),
        "{message}"
    );
    assert!(message.contains("spending limits"), "{message}");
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
    let mut metered = Metered::new(Deny(0), |amount| charged.push(amount));
    metered.event(&usage(Some(3), Some(4), None));
    metered.event(&AgentEvent::TextDelta { text: "hi".into() });
    metered.event(&usage(None, None, Some(9)));
    assert_eq!(
        metered.usage(),
        TurnUsage {
            amount: Amount::new(7, 9),
            has_tokens: true,
            has_cost: true
        }
    );
    assert_eq!(metered.hooks.0, 3);
    assert_eq!(charged, [Amount::new(7, 0), Amount::new(0, 9)]);
}

#[test]
fn per_agent_soft_warnings_emit_once_at_eighty_percent() {
    let mut capped = agent(Some(10_000), Some(5_000_000)); // 10k tokens, $5.00

    // 70% of both caps: no warnings.
    let first = turn(&[usage(Some(4_000), Some(3_000), Some(3_500_000))]);
    assert_eq!(capped.record(&first, true), None);
    assert_eq!(capped.take_soft_warnings(), Vec::<String>::new());

    // Crosses 80% of both caps (8.5k / 10k tokens, $4.25 / $5.00).
    let second = turn(&[usage(Some(1_000), Some(500), Some(750_000))]);
    assert_eq!(capped.record(&second, true), None);
    let warnings = capped.take_soft_warnings();
    assert_eq!(warnings.len(), 2);
    assert!(
        warnings[0].contains("8.5k of 10k tokens used"),
        "{}",
        warnings[0]
    );
    assert!(
        warnings[1].contains("$4.25 of $5.00 used"),
        "{}",
        warnings[1]
    );
    assert!(!warnings[1].contains("micro-USD"), "{}", warnings[1]);

    // Later turn still under 100% does not repeat either warning.
    let third = turn(&[usage(Some(200), Some(200), Some(100_000))]);
    assert_eq!(capped.record(&third, true), None);
    assert_eq!(capped.take_soft_warnings(), Vec::<String>::new());
}

#[test]
fn turn_usage_summary_omits_unreported_figures() {
    let empty = TurnUsage::default().summary();
    assert_eq!(empty.tokens, None);
    assert_eq!(empty.cost_micros, None);

    let full = turn(&[usage(Some(2_000), Some(2_200), Some(80_000))]).summary();
    assert_eq!(full.tokens, Some(4_200));
    assert_eq!(full.cost_micros, Some(80_000));

    let tokens_only = turn(&[usage(Some(1_000), Some(500), None)]).summary();
    assert_eq!(tokens_only.tokens, Some(1_500));
    assert_eq!(tokens_only.cost_micros, None);
}

/// A raised limit counts at once, and its warning is given again.
#[test]
fn a_new_limit_lets_the_agent_go_on() {
    let mut spent = agent(None, Some(50_000));
    let message = spent.record(&turn(&[usage(Some(1), Some(1), Some(50_000))]), true);
    assert!(message.is_some());
    spent.set_cap(Figure::Cost, Some(60_000));
    assert_eq!(spent.refusal(), None);
    assert_eq!(spent.take_soft_warnings().len(), 1);
    spent.set_cap(Figure::Cost, None);
    assert_eq!(spent.take_soft_warnings(), Vec::<String>::new());

    // A figure the agent never reports stops refusing without its limit.
    let mut silent = agent(None, Some(50_000));
    silent.record(&turn(&[usage(Some(1), Some(1), None)]), true);
    assert!(silent.refusal().is_some());
    silent.set_cap(Figure::Cost, None);
    assert_eq!(silent.refusal(), None);
}

fn cached(input: Option<u64>, cached: u64, output: u64) -> AgentEvent {
    AgentEvent::Usage {
        input_tokens: input,
        cached_input_tokens: Some(cached),
        output_tokens: Some(output),
        cost_micros: None,
    }
}

/// A driver that tells what came from a cache gets it counted apart. One that
/// doesn't tell gets every token counted, as before.
#[test]
fn cached_tokens_do_not_count_towards_the_limit() {
    let told = turn(&[cached(Some(1_000), 900, 50)]);
    assert_eq!((told.amount.tokens, told.amount.cached_tokens), (150, 900));
    assert_eq!(told.summary().cached_tokens, Some(900));
    let mut capped = agent(Some(1_000), None);
    assert_eq!(capped.record(&told, true), None);
    assert_eq!(capped.spent().cached_tokens, 900);

    let not_told = turn(&[usage(Some(1_000), Some(50), None)]);
    assert_eq!(not_told.amount, Amount::new(1_050, 0));
    assert_eq!(not_told.summary().cached_tokens, None);
    assert!(agent(Some(1_000), None).record(&not_told, true).is_some());
}

/// The cached tokens are a part of the input: a driver that tells more than
/// it read can't take anything off the output.
#[test]
fn more_cached_than_input_takes_nothing_off_the_rest() {
    let odd = turn(&[cached(Some(10), 500, 50), cached(None, 500, 50)]);
    assert_eq!((odd.amount.tokens, odd.amount.cached_tokens), (100, 10));
}
