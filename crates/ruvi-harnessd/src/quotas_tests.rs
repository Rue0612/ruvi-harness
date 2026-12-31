//! Unit tests for cross-project global quotas and circuit breakers.

use std::path::Path;

use serde_json::json;

use super::*;

/// The service of the project that keeps its files in `data`, and the folder
/// it shares with the others.
fn service(quotas: GlobalQuotas, shared: &Path, data: &str) -> QuotaEnforcer {
    let shared = SharedDir::new(shared);
    let disk = DiskUse::new(&shared, Path::new(data));
    QuotaEnforcer::new(quotas, &shared, disk)
}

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
    let tmp = tempfile::tempdir().unwrap();
    let quotas = GlobalQuotas {
        max_global_agents: 2,
        max_global_commands: 1,
        ..GlobalQuotas::default()
    };
    let enforcer = service(quotas, tmp.path(), "/one");

    let a1 = enforcer.acquire_agent("task-a").unwrap();
    let a2 = enforcer.acquire_agent("task-b").unwrap();
    assert_eq!(
        enforcer.acquire_agent("task-c"),
        Err(QuotaError::AgentsExhausted {
            active: 2,
            limit: 2,
        })
    );

    let c1 = enforcer
        .acquire_command(LeaseKind::Command, "task-a")
        .unwrap();
    assert_eq!(
        enforcer.acquire_command(LeaseKind::Command, "task-b"),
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
    let tmp = tempfile::tempdir().unwrap();
    let quotas = GlobalQuotas {
        max_disk_bytes: 1_000,
        max_session_tokens: 500,
        max_session_cost_micros: 1_000,
        ..GlobalQuotas::default()
    };
    let enforcer = service(quotas, tmp.path(), "/one");

    assert!(enforcer.check_disk(999).is_ok());
    assert!(matches!(
        enforcer.check_disk(1_000),
        Err(QuotaError::DiskBudgetExceeded { .. })
    ));
    assert_eq!(enforcer.snapshot().usage.disk_bytes_used, 1_000);

    // Agents that already run finish their work.
    let slot = enforcer
        .acquire_command(LeaseKind::Command, "task-1")
        .unwrap();
    enforcer.release(slot).unwrap();

    assert!(enforcer.record_usage(Amount::new(499, 500)).is_ok());
    let agent_slot = enforcer.acquire_agent("task-1").unwrap();
    enforcer.release(agent_slot).unwrap();

    assert_eq!(
        enforcer.record_usage(Amount::new(1, 0)),
        Err(QuotaError::TokenBudgetExceeded {
            used: 500,
            limit: 500,
            day_ahead: None,
        })
    );
    assert!(matches!(
        enforcer.acquire_agent("task-1"),
        Err(QuotaError::TokenBudgetExceeded { .. })
    ));

    // Commands are offline/non-LLM and stay gated only by the command cap.
    let cmd_slot = enforcer
        .acquire_command(LeaseKind::Command, "task-1")
        .unwrap();
    enforcer.release(cmd_slot).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let quotas = GlobalQuotas {
        max_session_cost_micros: 2_000,
        ..GlobalQuotas::default()
    };
    let cost_enforcer = service(quotas, tmp.path(), "/one");
    assert_eq!(
        cost_enforcer.record_usage(Amount::new(100, 2_500)),
        Err(QuotaError::CostBudgetExceeded {
            used_micros: 2_500,
            limit_micros: 2_000,
            day_ahead: None,
        })
    );
    assert!(matches!(
        cost_enforcer.acquire_agent("task-2"),
        Err(QuotaError::CostBudgetExceeded { .. })
    ));
}

#[test]
fn formats_usd_and_tokens_readably() {
    use crate::spend_format::{TurnSpendSummary, format_tokens, format_turn_spend, format_usd};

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

    let turn = |tokens, cached_tokens, cost_micros| {
        format_turn_spend(&TurnSpendSummary {
            tokens,
            cached_tokens,
            cost_micros,
        })
    };
    let all = turn(Some(4_200), Some(90_000), Some(80_000));
    assert_eq!(all.as_deref(), Some("4.2k tok · 90k cached · $0.08"));
    let uncached = turn(Some(4_200), None, Some(80_000));
    assert_eq!(uncached.as_deref(), Some("4.2k tok · $0.08"));
    assert_eq!(turn(Some(4_200), None, None).as_deref(), Some("4.2k tok"));
    assert_eq!(turn(None, None, Some(80_000)).as_deref(), Some("$0.08"));
    assert_eq!(turn(None, None, None), None);
}

#[test]
fn lockout_errors_use_plain_language_usd_and_recovery_steps() {
    let cost_err = QuotaError::CostBudgetExceeded {
        used_micros: 25_000_000,
        limit_micros: 25_000_000,
        day_ahead: None,
    }
    .to_string();
    assert!(cost_err.contains("$25.00 of $25.00"), "{cost_err}");
    assert!(!cost_err.contains("micro-USD"), "{cost_err}");
    assert!(cost_err.contains("spending limits"), "{cost_err}");

    let token_err = QuotaError::TokenBudgetExceeded {
        used: 2_000_000,
        limit: 2_000_000,
        day_ahead: None,
    }
    .to_string();
    assert!(token_err.contains("2M of 2M tokens"), "{token_err}");
    assert!(token_err.contains("spending limits"), "{token_err}");
}

#[test]
fn soft_warnings_fire_once_at_eighty_percent_without_repeats() {
    let tmp = tempfile::tempdir().unwrap();
    let quotas = GlobalQuotas {
        max_session_tokens: 10_000,
        max_session_cost_micros: 10_000_000, // $10.00
        ..GlobalQuotas::default()
    };
    let enforcer = service(quotas, tmp.path(), "/one");

    // Below 80%: no warnings.
    enforcer
        .record_usage(Amount::new(7_999, 7_990_000))
        .unwrap();
    assert_eq!(enforcer.take_soft_warnings(), Vec::<String>::new());

    // Crosses 80% for tokens only.
    enforcer.record_usage(Amount::new(1, 0)).unwrap();
    let warnings = enforcer.take_soft_warnings();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("8k of 10k tokens used"),
        "{}",
        warnings[0]
    );
    assert!(!warnings[0].contains("config.toml"), "{}", warnings[0]);

    // Subsequent turns above 80% do not repeat the token warning.
    enforcer.record_usage(Amount::new(500, 0)).unwrap();
    assert_eq!(enforcer.take_soft_warnings(), Vec::<String>::new());

    // Crosses 80% for cost ($8.50 of $10.00).
    enforcer.record_usage(Amount::new(0, 510_000)).unwrap();
    let warnings = enforcer.take_soft_warnings();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].contains("$8.50 of $10.00 used"),
        "{}",
        warnings[0]
    );
    assert!(!warnings[0].contains("micro-USD"), "{}", warnings[0]);

    // Cost warning does not repeat either.
    enforcer.record_usage(Amount::new(0, 100_000)).unwrap();
    assert_eq!(enforcer.take_soft_warnings(), Vec::<String>::new());
}

#[test]
fn services_of_several_projects_share_every_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let quotas = GlobalQuotas {
        max_global_agents: 2,
        max_global_commands: 1,
        max_disk_bytes: 100,
        max_session_tokens: 10,
        ..GlobalQuotas::default()
    };
    let one = service(quotas, tmp.path(), "/one");
    let two = service(quotas, tmp.path(), "/two");

    let agent = one.acquire_agent("a").unwrap();
    two.acquire_agent("a").unwrap();
    let full = QuotaError::AgentsExhausted {
        active: 2,
        limit: 2,
    };
    assert_eq!(one.acquire_agent("b"), Err(full.clone()));
    assert_eq!(two.acquire_agent("b"), Err(full));
    assert_eq!(one.snapshot().usage.active_agents, 2);
    one.release(agent).unwrap();
    two.acquire_agent("b").unwrap();
    two.acquire_command(LeaseKind::Command, "a").unwrap();
    assert!(one.acquire_command(LeaseKind::Command, "a").is_err());

    one.check_disk(40).unwrap();
    two.check_disk(50).unwrap();
    let err = one.check_disk(60).unwrap_err();
    assert!(err.to_string().contains("other projects"), "{err}");
    // Files went, and there is still too much: the others hear it anyway.
    assert!(one.check_disk(55).is_err());
    two.check_disk(44).unwrap();
    one.check_disk(1).unwrap();

    one.record_usage(Amount::new(6, 0)).unwrap();
    assert!(two.record_usage(Amount::new(5, 0)).is_err());
    assert!(one.check_session_budgets().is_err());
    // Raised in one window.
    Limits::of(&SharedDir::new(tmp.path()))
        .change(|saved| saved.all.tokens = Some(12))
        .unwrap();
    one.check_session_budgets().unwrap();
    two.check_session_budgets().unwrap();
}

#[test]
fn nothing_starts_when_a_count_or_a_limit_is_not_known() {
    let tmp = tempfile::tempdir().unwrap();
    let new = || service(GlobalQuotas::default(), tmp.path(), "/one");
    new().acquire_agent("a").unwrap();
    for file in ["limits.json", "day-spend.json"] {
        let file = tmp.path().join(file);
        std::fs::write(&file, "").unwrap();
        let refused = new().acquire_agent("a").unwrap_err();
        assert!(matches!(refused, QuotaError::Unknown(_)), "{refused}");
        assert!(new().check_session_budgets().is_err());
        std::fs::remove_file(&file).unwrap();
        new().acquire_agent("a").unwrap();
    }
}

/// The clock was wrong once. Only the user can go on: a count that dated
/// itself back would clear a limit whenever the clock jumps.
#[test]
fn a_count_of_a_day_to_come_says_why_it_stays() {
    let tmp = tempfile::tempdir().unwrap();
    let quotas = GlobalQuotas {
        max_session_tokens: 10,
        ..GlobalQuotas::default()
    };
    let one = service(quotas, tmp.path(), "/one");
    one.start_day("9999-12-31");
    one.record_usage(Amount::new(10, 0)).unwrap_err();
    one.start_day(&crate::day_spend::today());
    let why = one.acquire_agent("a").unwrap_err().to_string();
    assert!(
        why.contains("9999-12-31") && why.contains("raise the limit"),
        "{why}"
    );
    let raise = |saved: &mut crate::limits::Saved| saved.all.tokens = Some(11);
    Limits::of(&SharedDir::new(tmp.path()))
        .change(raise)
        .unwrap();
    one.acquire_agent("a").unwrap();

    // A day that is not ahead says nothing of it.
    let tmp = tempfile::tempdir().unwrap();
    let one = service(quotas, tmp.path(), "/one");
    one.start_day(&crate::day_spend::today());
    let why = one
        .record_usage(Amount::new(10, 0))
        .unwrap_err()
        .to_string();
    assert!(!why.contains("clock"), "{why}");
}

/// What the provider reads again from its cache is shown and costs money, but
/// is not what the token limit is about (decision `0094`).
#[test]
fn cached_tokens_reach_only_the_cost_limit() {
    let dir = tempfile::tempdir().unwrap();
    let quotas = GlobalQuotas {
        max_session_tokens: 1_000,
        max_session_cost_micros: 1_000,
        ..GlobalQuotas::default()
    };
    let enforcer = service(quotas, dir.path(), "/one");
    let turn = Amount {
        tokens: 10,
        cached_tokens: 5_000,
        cost_micros: 400,
    };
    enforcer.record_usage(turn).unwrap();
    enforcer.record_usage(turn).unwrap();
    let usage = enforcer.snapshot().usage;
    assert_eq!((usage.tokens_used, usage.cached_tokens_used), (20, 10_000));
    assert!(matches!(
        enforcer.record_usage(turn),
        Err(QuotaError::CostBudgetExceeded { .. })
    ));
}
