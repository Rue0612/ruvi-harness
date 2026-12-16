# 0001. Opt-in `write_policy` for post-turn application and parallel `direct` promotion

- Status: accepted
- Decided by: Rue, 2026-12-15

## Context
By default, agents work inside isolated Git worktrees (`ruvi/agent/<id>`) and never alter the user's active project checkout until changes are accepted through Ruvi's `review/propose` flow or merged locally via `git merge` (Ruvi ADRs `0008`, `0013`, `0015`). Some users prefer agents to apply edits directly without an interactive review step (for example, workflows that open PRs immediately after runs finish).

At the same time, multiple concurrent AIs modifying the same working tree simultaneously would collide, corrupt builds, and lose work. Any relaxation of the review step must remain strictly opt-in from trusted user policy and never weaken OS sandboxing.

## Decision
Add an explicit `write_policy` setting in `ruvi-harness`'s `[plugins.ruvi-harness.config]` table inside `~/.config/ruvi/config.toml` (read directly by `ruvi-harnessd` as Trusted Computing Base; never overridable by repository-local configs):

- **`"review"` *(default)*:** Each agent operates in its own isolated Git worktree (`ruvi/agent/<id>`). The user's main checkout is updated only after explicit `review/propose` acceptance or manual `git merge`.
- **`"auto_apply"` *(recommended review-free flow)*:** Each agent still operates in its own isolated Git worktree while running, and once a turn completes, `ruvi-harnessd` records a backup checkpoint commit and automatically applies a conflict-free diff into the main checkout without triggering `review/propose`.
- **`"direct"`:** When **at most one** agent works on a repository, edits may target the repository's main checkout directly. As soon as **two or more** agents run concurrently on the same repository, `ruvi-harnessd` automatically promotes concurrent agents into isolated Git worktrees (`WritePolicy::requires_worktree(active_agents)`) so parallel workspaces remain safe.

Across **all** `write_policy` modes:
- Top-level `bwrap --unshare-all` + `Landlock` (Zones A and C), Egress Allowlist Proxy, canary `.env`, and read-only `.git` guards stay unconditionally enabled.
- Read-only Plan mode still omits write/mutation tools from the active tool schema.
- The thin `ruvi-harness` plugin inside Ruvi keeps narrowed grants (`ui`, `review`, `editor-read`, `project-read`, `listen-local`).

## Rationale
Supporting `"review"`, `"auto_apply"`, and `"direct"` satisfies review-free developer workflows in trusted user configuration while preserving crash rollback, multi-agent parallelism, zero-trust OS boundaries, and automatic worktree safety whenever multiple AIs share a repository.

## Alternatives rejected
- **Always forcing interactive `review/propose`:** Frustrates users whose workflow relies on immediate working-tree changes or PR-based review.
- **Unrestricted multi-agent `"direct"` without worktree promotion:** Causes concurrent edits to overwrite one another and leaves broken half-applied changes.
- **Allowing repository-local overrides of `write_policy`:** Violates zero-trust TCB boundaries (ADR 0013 / ADR 0015).
