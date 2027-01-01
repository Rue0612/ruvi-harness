//! The images of an agent's turn: what goes in and what comes out.

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::agent_images;
use crate::agents::AgentSlot;
use crate::backend::BackendKind;
use crate::supervisor::{AGENT_ERROR, RpcError, err_code};
use crate::worktrees::WorktreeStore;

/// Metadata snapshot of changed plain files in `slot`'s worktree before a
/// turn. Empty when git cannot say: a missing card costs less than a failed
/// turn.
pub(crate) fn image_snapshot(
    store: &WorktreeStore,
    slot: &AgentSlot,
) -> BTreeSet<agent_images::Seen> {
    let worktree = &slot.info.worktree;
    let changed = store.changed_paths_at(worktree).unwrap_or_default();
    agent_images::snapshot(worktree, &changed)
}

/// Image files in `slot`'s worktree that are new or modified compared to
/// `before`. Empty when git cannot say: a missing card costs less than a
/// failed turn.
pub(crate) fn new_images(
    store: &WorktreeStore,
    slot: &AgentSlot,
    before: &BTreeSet<agent_images::Seen>,
) -> Vec<PathBuf> {
    let worktree = &slot.info.worktree;
    let changed = store.changed_paths_at(worktree).unwrap_or_default();
    agent_images::made_among(worktree, before, &changed)
}

/// Copies `sources` where the agent of `slot` can read them.
pub(crate) fn copies_of(slot: &AgentSlot, sources: &[PathBuf]) -> Result<Vec<PathBuf>, RpcError> {
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let dir = slot.images_dir.as_deref().ok_or_else(|| {
        let message = match slot.kind {
            BackendKind::Acp => "this ACP agent does not take images",
            BackendKind::Driver => "this agent's driver takes no images: update it",
        };
        (AGENT_ERROR, message.to_owned())
    })?;
    agent_images::copy_in(dir, sources).map_err(err_code(AGENT_ERROR))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use ruvi_harness_sandbox::ExecutionMode;
    use serde_json::json;

    use super::*;
    use crate::agent_images::open_trace;
    use crate::agents::AgentTable;
    use crate::backend::{
        AgentBackend, BackendCapabilities, BackendError, CancelHandle, PromptRequest,
        SessionHandle, SessionOpenRequest, TurnHooks, TurnReport,
    };
    use crate::git::trace;
    use crate::supervisor_agent::AgentPromptParams;
    use crate::test_agent::{ID, fixture};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    struct WriteOnTurn(Option<(PathBuf, Vec<u8>)>);

    impl AgentBackend for WriteOnTurn {
        fn provider_id(&self) -> &'static str {
            "fake"
        }

        fn initialize(&mut self) -> Result<BackendCapabilities, BackendError> {
            Err(BackendError::TransportClosed)
        }

        fn open_session(&mut self, _: &SessionOpenRequest) -> Result<SessionHandle, BackendError> {
            Err(BackendError::TransportClosed)
        }

        fn cancel_handle(&mut self, _: &str) -> Result<CancelHandle, BackendError> {
            Err(BackendError::TransportClosed)
        }

        fn shutdown(&mut self) -> Result<(), BackendError> {
            Ok(())
        }

        fn send_prompt_hooked(
            &mut self,
            _: &PromptRequest,
            _: &mut dyn TurnHooks,
        ) -> Result<TurnReport, BackendError> {
            if let Some((path, bytes)) = self.0.take() {
                fs::write(path, bytes).unwrap();
            }
            Ok(TurnReport {
                stop_reason: Some("end_turn".to_owned()),
                ..TurnReport::default()
            })
        }
    }

    fn is_git_safety_guard(args: &[String]) -> bool {
        args == ["config", "--list", "--show-scope", "--no-includes", "-z"]
    }

    fn count_git_cmd(calls: &[Vec<String>], subcommand: &str) -> usize {
        calls
            .iter()
            .filter(|args| !is_git_safety_guard(args))
            .filter(|args| args.first().map(String::as_str) == Some(subcommand))
            .count()
    }

    fn prompt_params(repo: &std::path::Path, mode: ExecutionMode) -> AgentPromptParams {
        AgentPromptParams {
            repo_path: repo.to_path_buf(),
            id: ID.to_owned(),
            prompt: "hello".to_owned(),
            mode: Some(mode),
            confirm: false,
            keep: false,
            cancelled: None,
            message: None,
            diagnostics: None,
            marked: Vec::new(),
            goal: None,
            images: Vec::new(),
        }
    }

    #[test]
    fn acp_slots_report_acp_specific_error_and_supports_images_flag() {
        let fx = fixture();
        let slot = fx.attach_running_agent();

        // Driver slot without images_dir reports driver-update copy and supportsImages: false.
        let err = copies_of(&slot, &[PathBuf::from("/tmp/a.png")]).unwrap_err();
        assert_eq!(err.0, AGENT_ERROR);
        assert!(err.1.contains("update it"), "{}", err.1);
        let list = fx.call("agent/list", &json!({})).unwrap();
        assert_eq!(list["agents"][0]["supportsImages"], json!(false));

        // ACP slot without images_dir reports ACP-specific copy without telling user to update.
        let id = slot.info.id.clone();
        drop(slot);
        let mut acp_slot = std::sync::Arc::try_unwrap(fx.sup.agents.remove(&fx.repo, &id).unwrap())
            .ok()
            .expect("unique slot");
        acp_slot.kind = BackendKind::Acp;
        let acp_err = copies_of(&acp_slot, &[PathBuf::from("/tmp/a.png")]).unwrap_err();
        assert_eq!(acp_err.0, AGENT_ERROR);
        assert!(acp_err.1.contains("ACP"), "{}", acp_err.1);
        assert!(!acp_err.1.contains("update"), "{}", acp_err.1);

        // A slot with images_dir reports supportsImages: true in AgentTable::list.
        acp_slot.images_dir = Some(fx.tmp.path().join("images"));
        let table = AgentTable::default();
        table.insert(acp_slot);
        let listed = serde_json::to_value(table.list()).unwrap();
        assert_eq!(listed[0]["supportsImages"], json!(true));
    }

    #[test]
    fn plan_and_background_turns_skip_image_git_scans_and_file_opens() {
        let fx = fixture();
        let slot = fx.attach_working_agent(Box::new(WriteOnTurn(None)));
        fs::write(slot.info.worktree.join("dirty.rs"), "fn main() {}\n").unwrap();

        // Plan-mode interactive prompt spawns 0 `status` calls and 0 file opens for image scanning.
        let ((plan_res, plan_opens), plan_calls) = trace::capture(|| {
            open_trace::capture(|| {
                fx.sup
                    .prompt(&slot, prompt_params(&fx.repo, ExecutionMode::Plan), None)
                    .unwrap()
            })
        });
        assert_eq!(plan_res["images"], json!([]));
        assert_eq!(plan_opens, 0);
        assert_eq!(count_git_cmd(&plan_calls, "status"), 0, "{plan_calls:?}");

        // Background team turn (`collect_images = false`) in Build mode also skips image scans.
        let ((team_out, team_opens), team_calls) = trace::capture(|| {
            open_trace::capture(|| {
                fx.sup
                    .run_turn(
                        &slot,
                        prompt_params(&fx.repo, ExecutionMode::Build),
                        None,
                        false,
                    )
                    .unwrap()
            })
        });
        assert_eq!(team_out.images, [] as [PathBuf; 0]);
        assert_eq!(team_opens, 0);
        assert_eq!(count_git_cmd(&team_calls, "status"), 0, "{team_calls:?}");
    }

    #[test]
    fn build_turn_reuses_store_skips_dirty_files_and_detects_extensionless_png() {
        let fx = fixture();
        let store = WorktreeStore::open(&fx.repo, fx.sup.collective.data_dir()).unwrap();
        let (wt, _) = store.get_or_remake(ID, || store.head()).unwrap();
        let created = wt.path.join("chart_without_ext");
        let slot =
            fx.attach_working_agent(Box::new(WriteOnTurn(Some((created.clone(), PNG.to_vec())))));
        for i in 0..10 {
            fs::write(
                slot.info.worktree.join(format!("dirty_{i}.rs")),
                format!("fn d{i}() {{}}\n"),
            )
            .unwrap();
        }

        // Direct image_snapshot + new_images spawn only `status` (0 rev-parse/config/worktree/for-each-ref).
        let (before, snap_calls) = trace::capture(|| image_snapshot(&store, &slot));
        assert_eq!(count_git_cmd(&snap_calls, "status"), 1, "{snap_calls:?}");
        assert_eq!(count_git_cmd(&snap_calls, "rev-parse"), 0, "{snap_calls:?}");
        assert_eq!(count_git_cmd(&snap_calls, "config"), 0, "{snap_calls:?}");
        assert_eq!(count_git_cmd(&snap_calls, "worktree"), 0, "{snap_calls:?}");
        assert_eq!(
            count_git_cmd(&snap_calls, "for-each-ref"),
            0,
            "{snap_calls:?}"
        );
        let ((none, none_opens), diff_calls) =
            trace::capture(|| open_trace::capture(|| new_images(&store, &slot, &before)));
        assert_eq!(none, [] as [PathBuf; 0]);
        assert_eq!(none_opens, 0);
        assert_eq!(count_git_cmd(&diff_calls, "status"), 1, "{diff_calls:?}");
        assert_eq!(count_git_cmd(&diff_calls, "rev-parse"), 0, "{diff_calls:?}");
        assert_eq!(count_git_cmd(&diff_calls, "config"), 0, "{diff_calls:?}");
        assert_eq!(count_git_cmd(&diff_calls, "worktree"), 0, "{diff_calls:?}");
        assert_eq!(
            count_git_cmd(&diff_calls, "for-each-ref"),
            0,
            "{diff_calls:?}"
        );

        // Full interactive Build turn spawns at most 2 `status`, opens only the
        // newly created extensionless PNG (1 open), and returns it.
        let ((res, opens), calls) = trace::capture(|| {
            open_trace::capture(|| {
                fx.sup
                    .prompt(&slot, prompt_params(&fx.repo, ExecutionMode::Build), None)
                    .unwrap()
            })
        });
        assert_eq!(res["images"], json!([created]));
        assert_eq!(opens, 1);
        assert_eq!(count_git_cmd(&calls, "status"), 2, "{calls:?}");

        // A second Build turn with no new files opens 0 files and still spawns at most 2 `status`.
        let ((res2, opens2), calls2) = trace::capture(|| {
            open_trace::capture(|| {
                fx.sup
                    .prompt(&slot, prompt_params(&fx.repo, ExecutionMode::Build), None)
                    .unwrap()
            })
        });
        assert_eq!(res2["images"], json!([]));
        assert_eq!(opens2, 0);
        assert_eq!(count_git_cmd(&calls2, "status"), 2, "{calls2:?}");
    }
}
