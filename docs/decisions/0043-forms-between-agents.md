# 0043. Forms between agents

Accepted, 2026-12-26. Details section 6 of [the Collective's design](../collective-design.md), and changes the contracts of [0035](./0035-contracts-and-their-stubs.md) while a team runs.

**Decision:**
- **One tool, `team_form`,** which only the agent of a task sees. It has fields and no message. The harness writes every sentence that another agent reads.
- **The harness answers what it knows:** whether a contract is written, who owns a place, and whether a test failed the last time. Nobody is interrupted for it.
- **Only its owner can ask to change a contract.** Each agent that uses it accepts, refuses with the test that would fail, or proposes another signature, once. All have to accept.
- **Without a yes from all, the contract stays as you approved it.** That includes an agent that closes, or never answers. Not answering counts as a try. No rule picks a winner here.
- **A signature carries only names that exist:** in Rust, in the plan's contracts, or declared in your own code. It has a small set of characters, one line, and short numbers. The code of agents doesn't count.
- **A new version** goes into the files of those that use it, between two turns. It is no part of their review, and their tests run after it.
- **Whoever waits closes,** so it takes no agent's place, and opens again with its memory.
- **A contract used by work you accepted can't change.** Each contract gets two requests, and each agent 12 requests or counter-proposals.
- **Help** closes the agent, and another starts on the task, as when it is stuck. The harness adds the test itself.
- **Hand over** is written by the harness: a new agent hears which accepted tasks it builds on, with the versions and tests. If it can't build on one, the task waits for you, since only you can change accepted code.

**Why:**
- Free text would let an order planted in one agent reach the others.
- The approved contract is the one state that you have read, so it is what stays.

**Rejected:**
- A message field that the harness cleans: no filter knows every order.
- Names from the agents' own code: an agent would first write the name, and then use it.
- An owner that wins after two rounds: the ways to settle a conflict are still to be measured.
- Interrupt a turn to deliver: a turn cut short is paid twice.

**Limits:**
- A new name was refused. It now asks you ([0051](./0051-a-new-name-asks-you.md)).
- A judging test doesn't change with its contract. If they no longer fit, the task gets stuck and you decide.
- An agent can still choose which existing names it puts together, and which test it names.
- What an agent hears from others comes with a harness tool or its next turn.
