# 0140. Builds step back

Accepted by Rue, 2026-12-31. Uses what Ruvi's [decision 0137](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0137-a-sandbox-can-step-back.md) offers.

**Decision:** what holds one of the `max_global_commands` places ([0123](./0123-commands-wait-for-their-turn.md)) runs at low priority:

| Who runs it | `nice` |
| --- | --- |
| An agent's builds, tests and allowed commands | 19, the lowest |
| The tests of a review or of a team's task | 10 |
| Small commands, added tools, and the agents themselves | none |

When nothing else wants the processor, a build is as fast as before. There is no option: nobody gains from builds that go first.

**Why:** a build takes the whole processor for minutes. A read or a search needs it for a moment, and an agent, or you, waits for it meanwhile. A review comes before the agents' builds because you wait for it.

Measured on 4 cores, while 4 agents ran tests that use all of them (the median of two runs, with a stand-in for bubblewrap):

| | Nothing else runs | Before | Now |
| --- | --- | --- | --- |
| `git status` of 4 other agents | 350 ms | 870 ms | 570 ms |
| A search by a program outside the harness | 55 ms | 180 ms | 128 ms |

**Rejected:**
- Fewer builds at once: they would take longer also when the processor is free.
- The same priority for reviews and agents: with many agents that build, a review would get only its share.

**Limits:**
- It shares out the processor, not the disk or the memory.
- The time limits stay the same. While other programs take the whole processor, a build is slower and may reach its limit.
- If the kernel refuses the priority, the build runs at the normal one.
