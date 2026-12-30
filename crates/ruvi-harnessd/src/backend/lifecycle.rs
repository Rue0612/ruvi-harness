//! Deterministic [`TaskCapsule`] turn persistence and `QuotaExhausted`
//! freeze/wait/fallback handoff coordinator (Ruvi ADR 0016).

use collective::capsule::{TaskCapsule, TurnUpdate};
use collective::store::{CollectiveStore, StoreError};
use serde::{Deserialize, Serialize};

use crate::config::OnQuotaExhausted;

use super::QuotaExhaustedEvent;

/// Fallback delay in seconds used when `on_quota_exhausted = "wait"` and the
/// backend did not report an explicit `retry_after_secs`.
pub const DEFAULT_RETRY_AFTER_SECS: u64 = 60;

/// Next action selected by `ruvi-harnessd` after freezing task state on a
/// `QuotaExhausted` signal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum QuotaDecision {
    /// Ask the user in Ruvi or remote app before continuing (default).
    PromptUser {
        /// Task identifier paused on disk.
        task_id: String,
        /// Structured quota event from the backend.
        event: QuotaExhaustedEvent,
        /// Available fallback providers excluding the exhausted one.
        fallback_candidates: Vec<String>,
    },
    /// Advise waiting for the provider reset timer on the same session.
    WaitAndRetry {
        /// Task identifier paused on disk.
        task_id: String,
        /// Provider whose session handle stays warm for KV-cache resume.
        provider_id: String,
        /// Seconds to wait before retrying.
        retry_after_secs: u64,
    },
    /// Route continuation to an explicitly configured fallback backend via
    /// portable `TaskCapsule` handoff.
    Fallback {
        /// Task identifier paused on disk.
        task_id: String,
        /// Exhausted provider identifier.
        from_provider: String,
        /// Selected fallback provider identifier.
        to_provider: String,
    },
}

/// Deterministically applies `update` to `task_id`'s persisted [`TaskCapsule`].
pub fn record_turn(
    store: &CollectiveStore,
    task_id: &str,
    update: &TurnUpdate,
) -> Result<TaskCapsule, StoreError> {
    let mut capsule = store.load_capsule(task_id)?;
    capsule.apply_turn_update(update);
    store.save_capsule(&capsule)?;
    Ok(capsule)
}

/// Freezes `task_id`'s [`TaskCapsule`] on disk and resolves the configured
/// [`OnQuotaExhausted`] action without ever silently spending tokens elsewhere.
pub fn handle_quota_exhausted(
    store: &CollectiveStore,
    task_id: &str,
    event: &QuotaExhaustedEvent,
    policy: OnQuotaExhausted,
    fallback_agents: &[String],
    now_epoch_secs: u64,
) -> Result<(TaskCapsule, QuotaDecision), StoreError> {
    let mut capsule = store.load_capsule(task_id)?;
    capsule.freeze_for_quota(&event.reason, now_epoch_secs);
    store.save_capsule(&capsule)?;

    let fallback_candidates: Vec<String> = fallback_agents
        .iter()
        .filter(|candidate| candidate.as_str() != event.provider_id)
        .cloned()
        .collect();

    let decision = match policy {
        OnQuotaExhausted::Ask => QuotaDecision::PromptUser {
            task_id: task_id.to_owned(),
            event: event.clone(),
            fallback_candidates,
        },
        OnQuotaExhausted::Wait => QuotaDecision::WaitAndRetry {
            task_id: task_id.to_owned(),
            provider_id: event.provider_id.clone(),
            retry_after_secs: event.retry_after_secs.unwrap_or(DEFAULT_RETRY_AFTER_SECS),
        },
        OnQuotaExhausted::Fallback => {
            if let Some(to_provider) = fallback_candidates.first().cloned() {
                QuotaDecision::Fallback {
                    task_id: task_id.to_owned(),
                    from_provider: event.provider_id.clone(),
                    to_provider,
                }
            } else {
                QuotaDecision::PromptUser {
                    task_id: task_id.to_owned(),
                    event: event.clone(),
                    fallback_candidates,
                }
            }
        }
    };

    Ok((capsule, decision))
}

/// Resumes `task_id` on `provider_id`, persisting updated state and returning
/// the saved provider session handle when resuming on the same provider.
pub fn resume_task(
    store: &CollectiveStore,
    task_id: &str,
    provider_id: &str,
) -> Result<(TaskCapsule, Option<String>), StoreError> {
    let mut capsule = store.load_capsule(task_id)?;
    let session = capsule.resume_handoff(Some(provider_id)).map(str::to_owned);
    store.save_capsule(&capsule)?;
    Ok((capsule, session))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn setup_store() -> (tempfile::TempDir, CollectiveStore) {
        let tmp = tempfile::tempdir().unwrap();
        let store = CollectiveStore::new(tmp.path());
        let capsule = TaskCapsule::new("task-1", "Implement Wave 0.4").unwrap();
        store.save_capsule(&capsule).unwrap();
        let update = TurnUpdate {
            provider_id: Some("claude".to_owned()),
            provider_session_id: Some("sess-1".to_owned()),
            repo_trees: BTreeMap::new(),
            touched_symbols: vec!["backend::acp".to_owned()],
            verification_notes: vec!["cargo check ok".to_owned()],
            completed_items: Vec::new(),
            updated_at_epoch_secs: 100,
            ..TurnUpdate::default()
        };
        record_turn(&store, "task-1", &update).unwrap();
        (tmp, store)
    }

    fn quota_event() -> QuotaExhaustedEvent {
        QuotaExhaustedEvent {
            provider_id: "claude".to_owned(),
            reason: "rate limit reached".to_owned(),
            retry_after_secs: Some(45),
            http_status: Some(429),
            recoverable: true,
            extra_usage: false,
        }
    }

    #[test]
    fn quota_policies_freeze_capsule_and_enforce_ask_wait_and_fallback() {
        let (_tmp, store) = setup_store();
        let event = quota_event();
        let fallbacks = vec!["claude".to_owned(), "opencode".to_owned()];

        let (frozen, ask) = handle_quota_exhausted(
            &store,
            "task-1",
            &event,
            OnQuotaExhausted::Ask,
            &fallbacks,
            200,
        )
        .unwrap();
        assert_eq!(frozen.paused_reason.as_deref(), Some("rate limit reached"));
        assert_eq!(
            ask,
            QuotaDecision::PromptUser {
                task_id: "task-1".to_owned(),
                event: event.clone(),
                fallback_candidates: vec!["opencode".to_owned()],
            }
        );

        let (_, wait) = handle_quota_exhausted(
            &store,
            "task-1",
            &event,
            OnQuotaExhausted::Wait,
            &fallbacks,
            201,
        )
        .unwrap();
        assert_eq!(
            wait,
            QuotaDecision::WaitAndRetry {
                task_id: "task-1".to_owned(),
                provider_id: "claude".to_owned(),
                retry_after_secs: 45,
            }
        );

        let (_, fb) = handle_quota_exhausted(
            &store,
            "task-1",
            &event,
            OnQuotaExhausted::Fallback,
            &fallbacks,
            202,
        )
        .unwrap();
        assert_eq!(
            fb,
            QuotaDecision::Fallback {
                task_id: "task-1".to_owned(),
                from_provider: "claude".to_owned(),
                to_provider: "opencode".to_owned(),
            }
        );

        // Fallback with empty/same-only list degrades safely to PromptUser.
        let (_, no_fb) = handle_quota_exhausted(
            &store,
            "task-1",
            &event,
            OnQuotaExhausted::Fallback,
            &["claude".to_owned()],
            203,
        )
        .unwrap();
        assert!(matches!(no_fb, QuotaDecision::PromptUser { .. }));

        // Same-provider resume preserves KV-cache session handle; cross-provider returns None.
        let (resumed_same, handle_same) = resume_task(&store, "task-1", "claude").unwrap();
        assert_eq!(handle_same.as_deref(), Some("sess-1"));
        assert_eq!(resumed_same.paused_reason, None);

        let (resumed_other, handle_other) = resume_task(&store, "task-1", "opencode").unwrap();
        assert_eq!(handle_other, None);
        assert_eq!(resumed_other.active_provider.as_deref(), Some("opencode"));
    }
}
