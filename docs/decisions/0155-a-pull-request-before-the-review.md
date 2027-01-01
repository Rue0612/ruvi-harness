# 0155. A pull request before the review

Accepted, 2026-12-28 (Rue). Adds to [0147](./0147-a-chat-goes-on-the-same-pull-request.md). Ruvi's half is its [decision 0155](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0155-a-pull-request-before-you-read-it.md).

**Decision:** you can ask an agent for the pull request itself ("fix it and make the pull request"). The harness tests the work and looks for secrets in it, and only then tells Ruvi that it may ask you. Your yes sends it, and you read it on GitHub before you merge.
- **Off until you turn it on,** with `direct_pull_requests = ["ruvi-harness"]` in Ruvi's `config.toml`. Without it you get the normal review.
- **The agent only says that you asked,** with its tool `propose_pull_request`. The tool sends nothing and gets no way to GitHub. An agent that calls it without being told only makes the question appear. Plan mode refuses it, and it counts for the review of that turn alone.
- **The check for secrets** looks at all that would leave: the added lines, the names of the files, the title and the description. It knows the values in the `.env` and the `.envrc` of your project and of the agent's worktree, the false ones the agent saw in their place, and the known shapes of keys. The chat names the file, and never shows the value.
- **What was checked is what goes.** If your files or the text change after the check, the tests and the check run again before Ruvi may ask.
- **You read it first, as always,** and the chat says why: a secret was found or nothing could be checked, a check did not pass or could not run, the map was closed before the tests ended, or a part of the work is not in the review. Ruvi adds its own reasons, such as a file that can run by itself.
- **Never for a team's work,** nor for a review that is opened again after Ruvi or the harness was closed.
- **The chat says** that the code went out unread, and not that you accepted it.

**Why:** nothing looked for secrets in a push. The harness watches what agents send, but the push is Ruvi's, and with no review nobody would have seen the code. Ruvi has no such check, so the harness makes it before it asks.

**Rejected:**
- Take the wish from your message: words such as "pull request" are also in questions about one.
- Ask although a check failed, and say so in the question: a pull request that nobody read and that is known to fail only moves the work to GitHub.
- Look at whole files: an old test key in a file would stop every change to it.

**Cost:** about 100 tokens for the tool in each conversation.

**Limits:**
- The check finds no other password written in the code, and no secret that was split or disguised. It reads a text as you see it.
- An old line between two changes of a file counts as added. A secret there only means that you read the review.
- A check that failed before the change too also leads to the review.
- A project that the harness can't test goes out untested. The description lists only what ran.
