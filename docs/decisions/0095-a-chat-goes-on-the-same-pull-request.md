# 0095. A chat goes on the same pull request

Accepted, 2026-12-28. Changes [0041](./0041-accepted-code-reaches-running-agents.md) for code that went to a pull request, and adds to [0029](./0029-proofs-on-your-files.md) and [0068](./0068-the-agent-explains-its-review.md).

**Decision:** when Ruvi sends an accepted review to GitHub ([Ruvi decision 0086](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0086-an-accepted-review-becomes-a-pull-request.md)), the accepted code is on a branch there and not in your files. The harness knows that, and the chat's next review adds to the same pull request.
- **Kept for each chat:** the branch, its last commit, the ticket that proves to Ruvi who made it, and each accepted file as you had it and as you accepted it. It is in the chat's directory, only you can read it, and no agent's sandbox has it. It goes with the chat. A chat never gets the branch of another.
- **The next review of the chat** starts from that text for those files, so it shows only what is new. Its proofs run on your files with that code joined in.
- **The other agents don't get that code.** They would build on what may never be merged. After the merge and your `git pull` it is in your files, where a new agent starts.
- **The daemon forgets a file** once your copy on disk has its change, also when you changed more in it.
- **The pull request says** what the agent wrote, then one line for each change and test. Ruvi leaves out the lines about changes you rejected. The agent writes its title and text in the turn where it explains the review, in the language of the project's commits.
- **In the agent's text,** what could tell someone, close an issue or be a link is shown as code.
- **The work of a team is never offered as a pull request:** its next task starts from your files.
- **The chat says** that the code is on the branch and that your files did not change.

**Why:** without this the harness took your unchanged files for the accepted ones. The next review of the same lines was a conflict, its proofs missed the first half, and the other agents were told of code that was not there.

**Rejected:**
- Keep only the branch and read the texts from GitHub: the harness has no access to it.
- Give the code to the other agents: then one pull request needs another.
- Work out what was accepted from the agent's branch: it also has what you rejected.

**Cost:**
- Two more items for the agent to write in each review, some dozens of tokens, also in a project that isn't on GitHub.
- A copy of the accepted files on disk, until you have them or the chat is deleted.

**Limits:**
- A pull request that was closed without a merge still counts for its chat. Start a new chat to begin again from your files.
- If your own edits don't fit what the pull request changed, nothing is tested, and the map names the file.
- The agent's text is about the whole change, also when you rejected a part. You can edit it on GitHub's page.
- If Ruvi refuses to go on that pull request, for example because `review_pull_request` is off by now, the review starts from your files.
