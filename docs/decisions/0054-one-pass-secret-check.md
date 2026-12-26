# 0054. One pass for the secret check

Accepted, 2026-12-26.

**Decision:** the scanner searches for every canary, secret and credential prefix at once with `aho-corasick` (default features). The raw body of every request is still scanned, also for credential hosts.

**Why:** the time of the check no longer grows with the number of patterns. Measured on a 1 MB request to the model's host: 69 ms before and about 10 ms after with 31 patterns; 330 ms and 12 ms with 267. It adds about 256 KB to the daemon. `memchr`, its only dependency, has the same maintainer and was already there.

**Rejected:**
- One `memchr::memmem` finder per pattern: no new crate, but still grows with the number of patterns (87 ms at 267).
- Scanning credential-host bodies only as decoded JSON strings: faster, but a secret that spans JSON tokens would pass.
