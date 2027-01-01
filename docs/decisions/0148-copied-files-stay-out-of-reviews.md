# 0148. Copied files stay out of reviews

Accepted by Rue, 2026-12-31. Extends Ruvi's decision 0008 and [0110](./0110-one-chat-for-each-project.md).

**Decision:**
- A file that `.worktreeinclude` names and Git ignores in the project never gets into an agent's commits, so no review shows it. That holds for the copied files and for new ones in the same places.
- Both kinds of rules are read in the project, which the agent can't write. The ignore rules in its worktree no longer decide this.
- After Git takes the files and before the commit, the harness looks at them again. A private one stops the commit with an error.
- The project's chat gets these files again before each answer, as you have them then. One you deleted goes there too.

**Security:** only stricter. Nothing that was kept out before gets in now.

**Why:** Git kept these files out only by ignore rules, and an agent can change the ones in its worktree. The project's chat copied them once, when its worktree was made, so it answered from old notes.

**Limits:**
- An agent can still copy such text into another file, or say it in the chat. Your review is the guard there.
- When you take a file out of either list in the project, an agent's copy of it can get into its work.
- The files of an agent that isn't the project's chat stay as they were when it started.

**Rejected:**
- Keep out all that the project ignores: an agent that takes a line out of `.gitignore` and adds that file would lose its work without a word.
- Ask people to put a `.gitignore` in the folder: the agent can change that one too.
- Refresh the files of a working agent: it can have changed them.
