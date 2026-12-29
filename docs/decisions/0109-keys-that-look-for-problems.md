# 0109. Looking for problems is a key of the review's map

Accepted, 2026-12-29 (Rue). Changes how [0010](./0010-reviewer-proves-findings.md) looks. What the reviewer may do stays the same.

**Decision:** what checks a change is an action of the whole map ([Ruvi decision 0111](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0111-a-plugin-can-act-on-a-whole-map.md)), never a node of it.
- **`t`, test the tests:** built. No AI and no tokens. The bar says that it runs.
- **`f`, find problems:** built. An AI you pick reads the change, and the harness runs the test it writes for each finding ([design](../reviewer-design.md#5-proof)). A question first says about how many tokens and which sites, with "Not now" selected. The agent that wrote the change can be picked too, and the question says that it did.
- **The result goes on the box it is about,** on the second line: `~ changed · no test notices`. What is about none of them goes on the first box.
- **Neither accepts or rejects** anything, and finding nothing never shows as a pass.
- `r`, `e` and `x` stay free for asking, requesting a change and explaining.

**Why:** a node reads as part of the change. "Test the tests" was one, its key did nothing on the map, only on the step card in another tab, and after a run it still said `t to run`.

**Rejected:**
- A node "Ask a reviewer": Rue found it odd, and mixed it up with asking the agent to explain.
- A `Findings` group: a finding is about a function that already has a box. The filter shows them all, so none has to be opened to be found.
- Keeping the node for a Ruvi without map actions: two ways to do the same.
