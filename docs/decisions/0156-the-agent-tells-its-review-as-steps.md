# 0156. The agent tells its review as steps

Accepted, 2027-01-01. Changes [0068](./0068-the-agent-explains-its-review.md).

**Decision:** in the same answer where the agent explains each part of its review, it also tells the work as steps: "When" something happens, "Then" what follows. Ruvi shows the review's map that way first, as it shows an explained pull request, and `s` goes to the map in groups ([Ruvi 0160](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0160-a-plugin-tells-the-steps-of-its-review.md)).

**Why:** a person understands a change more easily in the order it happens than by kind of code. The agent knows that order, and asking in the same turn costs only a few more lines.

**How it works:**
- A step has a short sentence and the numbers of the parts that do it. It never stands for a part: each keeps its text, its facts, its warnings and its own answer.
- A title passes the same checks as any explanation. One that is refused is left out, with its step.
- The parts that no step has are under `Not explained`, which Ruvi makes itself. So is the test that judged the work, since the agent is never asked about it.
- What the harness checked is in a group of its own, `What was checked`. The agent can't use that name, nor those of Ruvi's groups.
- Without steps in the answer, or with one change only, the map stays in groups. There is no second turn for the steps.
- The steps are kept with the texts, so a review that opens again shows them and spends nothing.

**What stays the same:** what a yes needs, and the question before anything is written.

**Limits:** 15 starts and groups, 60 steps. An agent can put a part under a step that it has nothing to do with: the text and the facts of the part show there, as in the other look.

**Rejected:**
- Find the steps from the code: the links say who calls whom, not what the user does, and only for Rust.
- Ask in a turn of its own: it would send the whole conversation once more.
