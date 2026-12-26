# 0013. The Collective: teams of agents on one map

Accepted, 2026-12-24. Not built yet. Design: [`collective-design.md`](../collective-design.md). Item 2 is superseded by [0032](./0032-permanent-teams-and-stuck-agents.md).

It replaces the versioning item of [Ruvi decision 0017](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0017-bio-temporal-ast-memory-and-collective-crate.md) and the orchestrator agent of [Ruvi decision 0008](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0008-ai-harness-plugin.md).

**Decision:** you approve a plan, the harness runs its pieces with agents on one shared map, and each review reaches you joined and tested with the others.

1. **The orchestrator plans, sleeps, and wakes only if something goes wrong.** With several teams, each has its own.
2. **Teams are formed for each goal.** Superseded by 0032.
3. **Agents don't pick their pieces.** The harness, in code with no model, opens a fresh agent for each ready piece, up to the agent limit.
4. **An agent closes when its piece is done** (one exception in 11). If it gets stuck, the harness closes it and opens another on the same piece.
5. **Two agents that disagree get two rounds, then a fixed rule.** If the rule can't solve it, for example when both tests can't pass, you decide.
6. **If one agent is enough, the harness says so and you choose,** on a card whose buttons only call a function: no model, no tokens.
7. **Builders and the project map (`repo_map`) come first.** An explorer joins only if it beats the map alone in the benchmark. The tester comes after; until then the planner writes the test that judges each piece, you approve it with the plan, and the builder sees only whether it passes.
8. **Accepted code reaches running agents as soon as you accept it,** between their steps. The map is live for all. Unaccepted code never crosses. A spike stays on the version it started from, and nothing leaves it until it becomes normal work.
9. **The benchmark has two goals, reported apart, and reaching either counts.** Speed: at least as many goals solved, in 25% less time until accepted, with at most twice the tokens. Quality: more goals solved, even if slower.
10. **Time-Travel, A/B Duel and `:HarnessTeach` go to a "later" list.**
11. **A team can span two projects, right after several teams work in one.** Each piece belongs to one of them: work that touches both is split in two, and the same agent may do one after the other. The provider merges first, and each side works with the other's old version.

**Why:**
- Splitting a goal takes judgment. Handing out, checking and joining don't, so code does them for no tokens and can't be talked into anything.
- A fresh agent for each piece has a short history.
- Only accepted code crosses, so one fooled agent doesn't fool the rest.
- Two repositories never merge at the same instant, so between the two merges one side always meets the other's old version.
- The map costs no model, so an explorer has to prove it adds something.

**Rejected:**
- An orchestrator always awake: it costs more, and work waits for it.
- No orchestrator: you would have to ask for every new plan.
- Fixed teams by crate or specialty: in a replay of 127 merged Ruvi PRs, only 28% would have stayed inside one team.
- Agents that claim pieces or take them from a queue: they need claims and expiry, and pick what to do. The benchmark still measures the queue.
- A plan that names each agent: one slow agent holds its piece.
- An agent that takes the next piece: it rereads its whole history every turn.
- Always asking you after two rounds: too many interruptions.
- Always starting the team you asked for: it spends for nothing.
- Explorer or tester from the start: more agents before we know they pay.
- Sharing accepted work only when you commit: agents drift more.
- One piece that changes both projects: each has its own review and merge, so it wouldn't be clear what you accept.
- Two projects from the start: joining and testing several teams in one is already the hardest part.
- One team per project, with nothing shared: no one would test the two new versions together.
- A builder that writes its own judging test: whoever writes the code shouldn't write its proof.

**Evidence:** none of these compares our options on a large Rust project.
- [Cursor](https://cursor.com/blog/self-driving-codebases): agents that coordinated through shared state and locks failed.
- [OpenAI's Symphony](https://openai.com/index/open-source-codex-orchestration-symphony/): an agent for each open task, blocked tasks wait, stalled agents restart.
- [arXiv:2606.10662](https://arxiv.org/abs/2606.10662): agents claiming tasks from a queue did well, but with about 10 tasks per benchmark.
- [arXiv:2606.14066](https://arxiv.org/abs/2606.14066): a separate explorer cut a coding agent's tokens and solved a little more. It did not compare with a map built by code.
- [arXiv:2312.13010](https://arxiv.org/abs/2312.13010): a separate test designer, on small exercises.
