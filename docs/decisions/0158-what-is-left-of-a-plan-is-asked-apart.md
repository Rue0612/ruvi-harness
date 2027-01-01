# 0158. What is left of a plan is asked apart

Accepted, 2027-01-01 (Rue). Extends [0075](./0075-a-plan-that-ran-out-asks-once.md).

**Decision:** `:HarnessStats` shows what is left of the user's plans above what the agents used: a bar for each limit, with the percentage left and when it renews.
- The names and the numbers come from the driver, with the new request `driver/plan_usage`. A driver says in `driver/initialize` that it has it (`supportsPlanUsage`). The harness names no AI and knows no limit by name.
- The driver is asked only when the window opens, and at most once a minute. The window says from when the numbers are. It opens at once, and the bars come when the answer does.
- It runs in an empty sandbox of its own, as the AI that looks for problems in a review does ([0135](./0135-keys-that-look-for-problems.md)): no project, no tools of the harness, only the agent's own sites, and the agents' login to read ([0058](./0058-a-login-only-for-the-agents.md)). No turn runs, so it costs no tokens. The provider's own program uses the login; the harness never reads or sends it.
- A number nobody knows is never a zero. Without an answer the window says that what is left is not known. A login with no plan, and a driver that can't tell, show nothing.
- Nothing is saved.

**Why:** the tokens used don't say how much more can be done. Only the provider knows that, since other programs and computers use the same plan.

**Rejected:**
- Counting tokens against a limit in the harness: providers don't say how many tokens a plan has, and what was used elsewhere would be missing.
- Only the numbers that come with an answer: there are none before the first one, and they get old.
- Asking again on a timer while the window is open: more requests with the login for a window that is open for a moment.
