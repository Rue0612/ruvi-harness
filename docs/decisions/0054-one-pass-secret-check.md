# 0054. One pass for the secret check

Accepted, 2026-12-26.

**Decision:** the scanner searches for every canary, secret and credential prefix at once with `aho-corasick`, always as a contiguous NFA. The raw body of every request the proxy can read is still scanned, also for credential hosts. What is inside an encrypted tunnel isn't ([`ARCHITECTURE.md`](../../ARCHITECTURE.md) §3).

**Why:** the time of the check no longer grows with the number of patterns. For a 1 MB request to the model's host it went from about 19 ms to 11 ms with 3 canaries, and from 78 ms to 11 ms with 50 (scan of the body plus the check of its JSON strings). The crate's own choice for few patterns, a DFA, would take about 1 GB for one 1 MB secret. `memchr`, its only dependency, has the same maintainer and was already there.

**Limit:** an agent is not started when its worktree's `.env` has more than `max_env_secrets` sensitive values (1000), counting each line of a value with several, because the check's memory grows with each one. It never starts with some keys left out.

**Rejected:**
- One `memchr::memmem` finder per pattern: no new crate, but still grows with the number of patterns.
- Scanning credential-host bodies only as decoded JSON strings: faster, but a secret that spans JSON tokens would pass.
