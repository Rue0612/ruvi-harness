# 0037. Goals that need the same code take turns

Accepted, 2026-12-26. Details section 5, item 2, of [the Collective's design](../collective-design.md).

**Decision:**
- **Tasks of two goals that own the same code never run at once.** The plan check already refuses this inside one goal.
- **The older goal goes first,** unless the other one has already started.
- **A task keeps its turn until you accept its work,** also while it waits for your review. Until then nobody else can see that work.
- **It gives its turn away** when it is stuck, or when its goal is stopped. A goal that is paused before its task starts gives it away too. A task whose agent already has work keeps it.
- **What counts is what each task owns in its plan.** Two functions of `main.rs` don't wait for each other, and the whole file waits for both.
- **The one that waits shows as `next`,** like a task that waits for a free agent.

**Why:** both agents would start from the same version, and the second review would have to be joined by hand when they touch the same lines.

**Cost:** a review you leave for later also holds back the other goal. A plan that owns single functions of a busy file, not all of it, waits less.

**Limits:**
- A new agent starts from your last commit, so accepted code that you did not commit is not in it yet (PR 12 of the design). The join puts both together.
- The map doesn't say whom a task waits for.
- An agent can change code outside its task. That shows in the review.

**Rejected:**
- Give the turn back when the test passes: the next agent would start without that work.
- Refuse the second goal: you would have to start it again later.
