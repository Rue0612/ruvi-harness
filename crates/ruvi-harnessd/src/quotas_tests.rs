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
