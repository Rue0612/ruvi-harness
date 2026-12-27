//! Batched delivery of contiguous distinct-path runs for `agent/accepted`.

use std::collections::HashSet;

use super::{AgentFiles, Changed, Done, JoinRequest, JoinWork, Miss, Text, miss};
use crate::agent_accepted::AcceptedFile;
use crate::cartography::MAX_BATCH_BYTES;
use crate::join::SideObjectIds;
use crate::worktrees::WorktreeError;
use crate::worktrees::tree_draft::{TreeDraft, TreeEntry};

/// Splits `files` into contiguous runs of distinct paths so independent files
/// can batch symbol checks while repeated paths still apply sequentially.
pub(super) fn distinct_path_runs(files: &[AcceptedFile]) -> Vec<&[AcceptedFile]> {
    let mut runs = Vec::new();
    let mut start = 0;
    while start < files.len() {
        let mut seen = HashSet::new();
        let mut end = start;
        while end < files.len() && seen.insert(files[end].path.as_str()) {
            end += 1;
        }
        runs.push(&files[start..end]);
        start = end;
    }
    runs
}

/// Pre-read state of one file in a distinct-path run.
enum Prepared {
    Held,
    Ready {
        entry: Option<TreeEntry>,
        committed: Text,
        old: Text,
    },
}

/// How one side of a prepared file resolves (fast path or batched join index).
enum SidePlan {
    Fixed(Text),
    SameAsNew,
    Joined(usize),
}

/// Delivers one contiguous run of distinct file paths in chunks bounded by
/// [`MAX_BATCH_BYTES`], batching non-fast-path joins in each chunk without
/// holding all file contents in memory at once.
pub(super) fn put_run(
    draft: &TreeDraft<'_>,
    agent: &impl AgentFiles,
    work: &mut impl JoinWork,
    run: &[AcceptedFile],
    done: &mut Done,
    count: &mut usize,
) -> Option<String> {
    put_run_with_limit(draft, agent, work, run, done, count, MAX_BATCH_BYTES)
}

pub(super) fn put_run_with_limit(
    draft: &TreeDraft<'_>,
    agent: &impl AgentFiles,
    work: &mut impl JoinWork,
    run: &[AcceptedFile],
    done: &mut Done,
    count: &mut usize,
    max_chunk_bytes: usize,
) -> Option<String> {
    let mut chunk_start = 0;
    while chunk_start < run.len() {
        let (prepared, prep_later) =
            prepare_chunk(draft, agent, work, &run[chunk_start..], max_chunk_bytes);
        let chunk_len = prepared.len();
        let chunk_run = &run[chunk_start..chunk_start + chunk_len];
        let (requests, plans, first_join_file) = build_requests(chunk_run, &prepared);
        let (joined, apply_limit, join_later) = if requests.is_empty() {
            (Vec::new(), prepared.len(), None)
        } else {
            match work.join_batch(&requests) {
                Ok(results) => (results, prepared.len(), None),
                Err(Miss::Later(why)) => (Vec::new(), first_join_file.unwrap_or(0), Some(why)),
                Err(Miss::Held) => (
                    (0..requests.len()).map(|_| Err(Miss::Held)).collect(),
                    prepared.len(),
                    None,
                ),
            }
        };
        if let Some(why) = apply_run(
            &ApplyContext {
                draft,
                agent,
                run: chunk_run,
                joined: &joined,
                apply_limit,
            },
            prepared,
            plans,
            done,
            count,
        ) {
            return Some(why);
        }
        if let Some(why) = join_later.or(prep_later) {
            return Some(why);
        }
        chunk_start += chunk_len;
    }
    None
}

/// Shared read-only inputs for applying a prepared distinct-path run.
struct ApplyContext<'a, A: AgentFiles> {
    draft: &'a TreeDraft<'a>,
    agent: &'a A,
    run: &'a [AcceptedFile],
    joined: &'a [Result<Text, Miss>],
    apply_limit: usize,
}

fn prepare_chunk(
    draft: &TreeDraft<'_>,
    agent: &impl AgentFiles,
    work: &mut impl JoinWork,
    run: &[AcceptedFile],
    max_chunk_bytes: usize,
) -> (Vec<Prepared>, Option<String>) {
    let git = |err: WorktreeError| Miss::Later(err.to_string());
    let mut prepared = Vec::new();
    let mut chunk_bytes = 0usize;
    for file in run {
        let entry = match draft.entry(&file.path).map_err(git) {
            Ok(entry) => entry,
            Err(Miss::Held) => {
                prepared.push(Prepared::Held);
                continue;
            }
            Err(Miss::Later(why)) => return (prepared, Some(why)),
        };
        if entry.as_ref().is_some_and(|e| !e.is_plain()) {
            prepared.push(Prepared::Held);
            continue;
        }
        let committed = match entry.as_ref().map(|e| work.blob(e.blob)).transpose() {
            Ok(text) => text,
            Err(Miss::Held) => {
                prepared.push(Prepared::Held);
                continue;
            }
            Err(Miss::Later(why)) => return (prepared, Some(why)),
        };
        let old = match agent.read(&file.path).map_err(miss) {
            Ok(text) => text,
            Err(Miss::Held) => {
                prepared.push(Prepared::Held);
                continue;
            }
            Err(Miss::Later(why)) => return (prepared, Some(why)),
        };
        let entry_bytes = file
            .before
            .as_deref()
            .map_or(0, str::len)
            .saturating_add(file.after.as_deref().map_or(0, str::len))
            .saturating_add(committed.as_deref().map_or(0, str::len))
            .saturating_add(old.as_deref().map_or(0, str::len));
        chunk_bytes = chunk_bytes.saturating_add(entry_bytes);
        prepared.push(Prepared::Ready {
            entry,
            committed,
            old,
        });
        if chunk_bytes >= max_chunk_bytes {
            break;
        }
    }
    (prepared, None)
}

type PlanList = Vec<Option<(SidePlan, SidePlan)>>;

fn build_requests<'a>(
    run: &'a [AcceptedFile],
    prepared: &'a [Prepared],
) -> (Vec<JoinRequest<'a>>, PlanList, Option<usize>) {
    let mut requests = Vec::new();
    let mut plans = Vec::with_capacity(prepared.len());
    let mut first_join_file = None;
    for (idx, (file, item)) in run.iter().zip(prepared).enumerate() {
        let Prepared::Ready {
            entry,
            committed,
            old,
        } = item
        else {
            plans.push(None);
            continue;
        };
        let (before, after) = (file.before.as_deref(), file.after.as_deref());
        let new_plan = if old.as_deref() == before || old.as_deref() == after {
            SidePlan::Fixed(file.after.clone())
        } else {
            let req_idx = requests.len();
            first_join_file.get_or_insert(idx);
            requests.push(JoinRequest {
                path: &file.path,
                sides: [before, old.as_deref(), after],
                oids: SideObjectIds::default(),
            });
            SidePlan::Joined(req_idx)
        };
        let branch_plan = if committed == old {
            SidePlan::SameAsNew
        } else if committed.as_deref() == before || committed.as_deref() == after {
            SidePlan::Fixed(file.after.clone())
        } else {
            let req_idx = requests.len();
            first_join_file.get_or_insert(idx);
            requests.push(JoinRequest {
                path: &file.path,
                sides: [before, committed.as_deref(), after],
                oids: SideObjectIds {
                    current: entry.as_ref().map(|e| e.blob),
                    ..SideObjectIds::default()
                },
            });
            SidePlan::Joined(req_idx)
        };
        plans.push(Some((new_plan, branch_plan)));
    }
    (requests, plans, first_join_file)
}

fn apply_run<A: AgentFiles>(
    ctx: &ApplyContext<'_, A>,
    prepared: Vec<Prepared>,
    plans: PlanList,
    done: &mut Done,
    count: &mut usize,
) -> Option<String> {
    for ((file, item), plan) in ctx
        .run
        .iter()
        .zip(prepared)
        .zip(plans)
        .take(ctx.apply_limit)
    {
        let (
            Prepared::Ready {
                entry,
                committed,
                old,
            },
            Some((new_plan, branch_plan)),
        ) = (item, plan)
        else {
            done.held.push(file.path.clone());
            *count += 1;
            continue;
        };
        let new = match resolve_plan(new_plan, ctx.joined, None) {
            Ok(text) => text,
            Err(Miss::Held) => {
                done.held.push(file.path.clone());
                *count += 1;
                continue;
            }
            Err(Miss::Later(why)) => return Some(why),
        };
        let on_branch = match resolve_plan(branch_plan, ctx.joined, Some(&new)) {
            Ok(text) => text,
            Err(Miss::Held) => {
                done.held.push(file.path.clone());
                *count += 1;
                continue;
            }
            Err(Miss::Later(why)) => return Some(why),
        };
        if new != old {
            match ctx
                .agent
                .put(&file.path, old.as_deref(), new.as_deref())
                .map_err(miss)
            {
                Ok(()) => {}
                Err(Miss::Held) => {
                    done.held.push(file.path.clone());
                    *count += 1;
                    continue;
                }
                Err(Miss::Later(why)) => return Some(why),
            }
        }
        if on_branch != committed {
            let mode = entry.as_ref().map(|e| e.mode.as_str());
            let written = match &on_branch {
                Some(text) => ctx.draft.put(&file.path, mode, text),
                None => ctx.draft.remove(&file.path),
            };
            if let Err(err) = written {
                return Some(err.to_string());
            }
        }
        if new != old {
            done.changed.push(Changed {
                path: file.path.clone(),
                old,
                new,
            });
        }
        *count += 1;
    }
    None
}

fn resolve_plan(
    plan: SidePlan,
    joined: &[Result<Text, Miss>],
    new_text: Option<&Text>,
) -> Result<Text, Miss> {
    match plan {
        SidePlan::Fixed(text) => Ok(text),
        SidePlan::SameAsNew => Ok(new_text.cloned().unwrap_or_default()),
        SidePlan::Joined(idx) => match &joined[idx] {
            Ok(text) => Ok(text.clone()),
            Err(Miss::Held) => Err(Miss::Held),
            Err(Miss::Later(why)) => Err(Miss::Later(why.clone())),
        },
    }
}
