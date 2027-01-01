# 0147. A chat goes on the same pull request

Accepted, 2026-12-28. Changes [0041](./0041-accepted-code-reaches-running-agents.md) for code that went to a pull request, and adds to [0029](./0029-proofs-on-your-files.md) and [0068](./0068-the-agent-explains-its-review.md).

**Decision:** when Ruvi sends an accepted review to GitHub ([Ruvi decision 0122](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0122-an-accepted-review-becomes-a-pull-request.md)), the accepted code is on a branch there and not in your files. The harness knows that, and the chat's next review adds to the same pull request.
- **Kept for each chat:** the branch, its last commit, the ticket that proves to Ruvi who made it, and each accepted file as you had it and as you accepted it. It is in the chat's directory, only you can read it, and no agent's sandbox has it. It goes with the chat. A chat never gets the branch of another.
- **The next review of the chat** starts from that text for those files, so it shows only what is new. Its proofs run on your files with that code joined in.
- **The other agents don't get that code.** They would build on what may never be merged. After the merge and your `git pull` it is in your files, where a new agent starts.
- **The daemon forgets a file** once your copy on disk has its change, also when you changed more in it.
- **When your newest code clashes with the pull request,** GitHub can't merge it. After your `git pull`, the chat's next message solves it: the agent gets those files as you have them, is told what its pull request had changed in them, and puts that back on top. Its review shows all that the pull request changes in your newest code, says which files it solves, and goes to the same pull request, where Ruvi joins the newest code in. Only files whose text is the one of your last commit count, and only while you have reviewed all of the agent's work: nothing of yours or of the agent gets lost.
- **The pull request says** what the agent wrote, then each change, which is what the agent explained of it in the review and under that where it is, and each test. Nobody asks an AI again for that. Ruvi leaves out the changes you rejected, with their explanations. The agent writes its title and text in the turn where it explains the review, in the language of the project's commits.
- **In the agent's text,** what could tell someone, close an issue, be a link or be a formula is shown as code. So is a start that would make the text a heading, a list or a quote: each text stays one paragraph over the place of its change. Characters that nobody would see are left out.
- **The work of a team is never offered as a pull request:** its next task starts from your files.
- **The chat says** that the code is on the branch and that your files did not change. Once a plugin opened the pull request ([Ruvi decision 0161](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0161-a-plugin-opens-the-pull-request.md)), it also says its number and address.

**Why:** without this the harness took your unchanged files for the accepted ones. The next review of the same lines was a conflict, its proofs missed the first half, and the other agents were told of code that was not there.

**Rejected:**
- Keep only the branch and read the texts from GitHub: the harness has no access to it.
- Give the code to the other agents: then one pull request needs another.
- Work out what was accepted from the agent's branch: it also has what you rejected.

- Let the agent run `git merge`: it has no way to GitHub or to your repository, and markers of a conflict would go through a review as text.

**Cost:**
- Two more items for the agent to write in each review, some dozens of tokens, also in a project that isn't on GitHub.
- A copy of the accepted files on disk, until you have them or the chat is deleted.

**Limits:**
- GitHub takes 65,536 characters, which is about 150 explained changes. The page that Ruvi opens in your browser, when no plugin opens the pull request, takes much less, about 10 to 15 of them. Ruvi cuts what is longer and says so.
- The explanations are in the language of your messages, while the title and the first text are in the language of the project's commits.
- A pull request that was closed without a merge still counts for its chat. Start a new chat to begin again from your files.
- A clash is solved in a turn that can change files: Plan mode only plans. A file that is no text, or too large, is solved on GitHub.
- If your own edits, in no commit yet, don't fit what the pull request changed, nothing is tested, and the map names the file.
- The agent's text is about the whole change, also when you rejected a part, and so is the explanation of a function that you accepted only in part. You can edit both in Ruvi before they are sent, or on GitHub's page.
- If Ruvi refuses to go on that pull request, for example because `review_pull_request` is off by now, the review starts from your files.
