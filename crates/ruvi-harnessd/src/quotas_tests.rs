//! Unit tests for cross-project global quotas and circuit breakers.

use serde_json::json;

use super::*;

#[test]
fn partial_json_deserializes_with_safe_defaults() {
    let quotas: GlobalQuotas = serde_json::from_value(json!({
        "max_global_agents": 2
    }))
    .unwrap();
    assert_eq!(quotas.max_global_agents, 2);
    assert_eq!(quotas.max_global_commands, DEFAULT_MAX_GLOBAL_COMMANDS);
    assert_eq!(quotas.max_disk_bytes, DEFAULT_MAX_DISK_BYTES);
    assert_eq!(quotas.max_session_tokens, DEFAULT_MAX_SESSION_TOKENS);
    assert_eq!(
        quotas.max_session_cost_micros,
        DEFAULT_MAX_SESSION_COST_MICROS
    );
}

#[test]
fn agent_and_command_concurrency_caps_hold_across_tasks() {
    let mut enforcer = QuotaEnforcer::new(GlobalQuotas {
        max_global_agents: 2,
        max_global_commands: 1,
        ..GlobalQuotas::default()
    });

    let a1 = enforcer.acquire_agent("task-a").unwrap();
    let a2 = enforcer.acquire_agent("task-b").unwrap();
    assert_eq!(
        enforcer.acquire_agent("task-c"),
        Err(QuotaError::AgentsExhausted {
            active: 2,
            limit: 2,
        })
    );

    let c1 = enforcer.acquire_command("task-a").unwrap();
    assert_eq!(
        enforcer.acquire_command("task-b"),
        Err(QuotaError::CommandsExhausted {
            active: 1,
            limit: 1,
        })
    );

    assert_eq!(enforcer.release(a1), Ok(LeaseKind::Agent));
    assert_eq!(enforcer.release(a1), Err(QuotaError::UnknownLease(a1)));
    assert_eq!(enforcer.release(c1), Ok(LeaseKind::Command));

    let a3 = enforcer.acquire_agent("task-c").unwrap();
    let released = enforcer.release_for_task("task-b");
    assert_eq!(released, 1);
    assert_eq!(enforcer.release(a2), Err(QuotaError::UnknownLease(a2)));
    assert_eq!(enforcer.release(a3), Ok(LeaseKind::Agent));

    let snap = enforcer.snapshot();
    assert_eq!(snap.usage.active_agents, 0);
    assert_eq!(snap.usage.active_commands, 0);
}

#[test]
fn disk_token_and_cost_circuit_breakers_fail_closed() {
    let mut enforcer = QuotaEnforcer::new(GlobalQuotas {
        max_disk_bytes: 1_000,
        max_session_tokens: 500,
        max_session_cost_micros: 1_000,
        ..GlobalQuotas::default()
    });

    enforcer.set_disk_usage(600);
    assert!(enforcer.check_disk_allocation(400).is_ok());
    assert!(matches!(
        enforcer.check_disk_allocation(401),
        Err(QuotaError::DiskBudgetExceeded { .. })
    ));

    enforcer.set_disk_usage(1_000);
    assert!(matches!(
        enforcer.acquire_agent("task-1"),
        Err(QuotaError::DiskBudgetExceeded { .. })
    ));
    assert!(matches!(
        enforcer.acquire_command("task-1"),
        Err(QuotaError::DiskBudgetExceeded { .. })
    ));

    enforcer.set_disk_usage(100);
    assert!(enforcer.record_usage(499, 500).is_ok());
    let agent_slot = enforcer.acquire_agent("task-1").unwrap();
    enforcer.release(agent_slot).unwrap();

    assert_eq!(
        enforcer.record_usage(1, 0),
        Err(QuotaError::TokenBudgetExceeded {
            used: 500,
            limit: 500,
        })
    );
    assert!(matches!(
        enforcer.acquire_agent("task-1"),
        Err(QuotaError::TokenBudgetExceeded { .. })
    ));

    // Commands are offline/non-LLM and stay gated only by command & disk caps.
    let cmd_slot = enforcer.acquire_command("task-1").unwrap();
    enforcer.release(cmd_slot).unwrap();

    let mut cost_enforcer = QuotaEnforcer::new(GlobalQuotas {
        max_session_cost_micros: 2_000,
        ..GlobalQuotas::default()
    });
    assert_eq!(
        cost_enforcer.record_usage(100, 2_500),
        Err(QuotaError::CostBudgetExceeded {
            used_micros: 2_500,
            limit_micros: 2_000,
        })
    );
    assert!(matches!(
        cost_enforcer.acquire_agent("task-2"),
        Err(QuotaError::CostBudgetExceeded { .. })
    ));
}

#[test]
fn formats_usd_and_tokens_readably() {
    use crate::spend_format::{format_tokens, format_turn_spend, format_usd};

    assert_eq!(format_usd(0), "$0.00");
    assert_eq!(format_usd(5), "<$0.01");
    assert_eq!(format_usd(9_999), "<$0.01");
    assert_eq!(format_usd(10_000), "$0.01");
    assert_eq!(format_usd(80_000), "$0.08");
    assert_eq!(format_usd(25_000_000), "$25.00");
    assert_eq!(format_usd(1_235_000), "$1.24");

    assert_eq!(format_tokens(0), "0");
    assert_eq!(format_tokens(420), "420");
    assert_eq!(format_tokens(1_000), "1k");
    assert_eq!(format_tokens(4_200), "4.2k");
    assert_eq!(format_tokens(2_000_000), "2M");
    assert_eq!(format_tokens(2_500_000), "2.5M");

    assert_eq!(
        format_turn_spend(Some(4_200), Some(80_000)).as_deref(),
        Some("4.2k tok · $0.08")
    );
    assert_eq!(
        format_turn_spend(Some(4_200), None).as_deref(),
        Some("4.2k tok")
    );
    assert_eq!(
        format_turn_spend(None, Some(80_000)).as_deref(),
        Some("$0.08")
    );
    assert_eq!(format_turn_spend(None, None), None);
}

#[test]
fn lockout_errors_use_plain_language_usd_and_recovery_steps() {
    let cost_err = QuotaError::CostBudgetExceeded {
        used_micros: 25_000_000,
        limit_micros: 25_000_000,
    }
    .to_string();
    assert!(cost_err.contains("$25.00 of $25.00"), "{cost_err}");
    assert!(!cost_err.contains("micro-USD"), "{cost_err}");
    assert!(cost_err.contains("stop idle agents"), "{cost_err}");
    assert!(cost_err.contains("config.toml"), "{cost_err}");
    assert!(cost_err.contains("restart the daemon"), "{cost_err}");

    let token_err = QuotaError::TokenBudgetExceeded {
        used: 2_000_000,
        limit: 2_000_000,
    }
    .to_string();
    assert!(token_err.contains("2M of 2M tokens"), "{token_err}");
    assert!(token_err.contains("stop idle agents"), "{token_err}");
    assert!(token_err.contains("config.toml"), "{token_err}");
    assert!(token_err.contains("restart the daemon"), "{token_err}");
}

#[test]
fn soft_warnings_fire_once_at_eighty_percent_without_repeats() {
    let mut enforcer = QuotaEnforcer::new(GlobalQuotas {
        max_session_tokens: 10_000,
        max_session_cost_micros: 10_000_000, // $10.00
        ..GlobalQuotas::default()
    });

    // Below 80%: no warnings.
    enforcer.record_usage(7_999, 7_990_000).unwrap();
    assert_eq!(enforcer.take_soft_warnings(), Vec::<String>::new());

    // Crosses 80% for tokens only.
    enforcer.record_usage(1, 0).unwrap();
    let warnings = enforcer.take_soft_warnings();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("8k of 10k tokens used"),
        "{}",
        warnings[0]
    );
    assert!(warnings[0].contains("2k remaining"), "{}", warnings[0]);
    assert!(warnings[0].contains("config.toml"), "{}", warnings[0]);

    // Subsequent turns above 80% do not repeat the token warning.
    enforcer.record_usage(500, 0).unwrap();
    assert_eq!(enforcer.take_soft_warnings(), Vec::<String>::new());

    // Crosses 80% for cost ($8.50 of $10.00).
    enforcer.record_usage(0, 510_000).unwrap();
    let warnings = enforcer.take_soft_warnings();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("$8.50 of $10.00 used"),
        "{}",
        warnings[0]
    );
    assert!(warnings[0].contains("$1.50 remaining"), "{}", warnings[0]);
    assert!(!warnings[0].contains("micro-USD"), "{}", warnings[0]);

    // Cost warning does not repeat either.
    enforcer.record_usage(0, 100_000).unwrap();
    assert_eq!(enforcer.take_soft_warnings(), Vec::<String>::new());
}
