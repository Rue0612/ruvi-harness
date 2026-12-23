# 0001. `write_policy`: what happens after a turn

Accepted, 2026-12-15. Only `review` does something today.

**Decision:** `write_policy` in the user's config, never in a repository's:
- `"review"` (default): the agent works in its own worktree. Your files change only when you accept a review or run `git merge`.
- `"auto_apply"`: same worktree. After a turn, the daemon saves a backup checkpoint and applies the diff if it has no conflicts.
- `"direct"`: a single agent may edit your checkout. With two or more on the same repository, each gets a worktree.

Every mode keeps the sandbox, proxy, canaries, read-only `.git`, Plan mode and the plugin's small set of permissions.

**Why:** some people don't want a review step, and this gives them one without weakening the sandbox or letting agents overwrite each other.

**Rejected:**
- Always review: gets in the way of people who review in a PR.
- `direct` with many agents: they overwrite each other.
- Repository overrides: the repository isn't trusted.
