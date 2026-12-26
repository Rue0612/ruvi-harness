# 0046. You edit a plan as text

Accepted, 2026-12-26. Follows [0045](./0045-reading-and-answering-a-plan.md).

**Decision:**
- **`e` on a draft opens its TOML in a tab,** on the line of the card's task. The file is in the plugin's data directory, and only your user can read it.
- **Each `:w` sends the whole text.** The daemon checks it like an agent's plan. A plan with a mistake changes nothing: each problem shows under its line (Ruvi's decision 0053), with the cursor on the first. A Ruvi that can't mark lines shows the first in a message.
- **A text goes only over the plan it was opened from.** If the agent changed the plan meanwhile, yours stays in its file and nothing is replaced. Another version of the plan has another file.
- **The files go when Ruvi closes.** A text the daemon did not take stays for `saved_chats_days`.
- **An agent reads its own draft** with `propose_team` and only `draft`, so that what it changes includes your edits.

**Why:**
- The editor is already there, with undo, search and colors, and the format is the one the agent wrote.

**Rejected:**
- A form with a field for each part: a second way to write the same plan, with less than the editor has.
- Merging your text with the agent's: a merged plan is one that nobody read.
