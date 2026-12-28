# 0070. Finished worktrees are cleaned

Accepted, 2026-12-27. Builds what Ruvi's decision 0008 planned.

**Decision:** when an agent starts, the harness removes the finished worktrees used longest ago, until `max_finished_worktrees` (8) are left in that project. It does so in the background, and also removes the builds of their tests.

A worktree is finished only when all of this is true. What the harness can't find out counts as not finished.
- Its agent does not run, and is not about to.
- No goal that is not over has its agent.
- You did not lock it with `git worktree lock`, in that worktree.
- Every file is in a commit, except those Git ignores.
- You reviewed all its commits, accepted or not, or your project already has them.
- If it has no chat, as after `:harness new`, there are no ignored files in it either.

**What stays:** the chat, and the branch when it has commits your project lacks. The next message to that chat makes the worktree again, from the branch if it is there, and tells the agent.

**Why:** the limit was in the settings and did nothing, so every agent left its files on the disk for good.

**Rejected:**
- Only remove worktrees whose commits are in the project: accepting a review writes to your files and does not merge the agent's branch, so almost none would go.
- Also remove the branch: work you rejected, or a file left to merge by hand, is nowhere else.
- Clean when an agent ends: you may still look at what it did.

**Limits:**
- Files Git ignores go with the worktree of an agent.
- Work you never reviewed stays, whatever the limit, until you review or discard it.
- Once the chat is deleted, nothing says that its commits were reviewed, so the worktree stays if your project lacks them.
- A branch that stays is still in the list of worktrees, as gone.
