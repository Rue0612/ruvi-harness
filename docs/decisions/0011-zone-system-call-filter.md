# 0011. The zones refuse the system calls they do not need

Accepted, 2026-12-23. Since decision 0083 Ruvi makes the sandboxes, and adds this filter.

**Decision:** the trampoline adds a short seccomp deny list to every zone, right after Landlock. If it can't, the program doesn't start.

| Refused | Answer |
| --- | --- |
| `io_uring`, kernel keyrings, `perf_event_open`, `userfaultfd`, `bpf`, `clone3` | not implemented |
| New user namespaces, `setns`, mounts, kernel TLS | not permitted |
| Socket families other than Unix, IPv4, IPv6 and netlink | not supported |

- The filter is built with `seccompiler` 0.5 (rust-vmm, `Apache-2.0 OR BSD-3-Clause`), whose only dependency is `libc`.
- It supports `x86_64`, `aarch64` and `riscv64`. No zone runs on another processor.
- `perf`, 32-bit programs and programs that insist on `io_uring` don't run in a zone. `ptrace` stays, because debuggers need it.

**Why:** namespaces and Landlock decide what a zone reaches, but its programs, which we treat as hostile, still talk to the whole kernel, and a bug in a rarely used part would undo both. The errors are those of a kernel without the feature, so programs fall back. `clone3` hides its flags from a filter; the C library then uses `clone`.

It doesn't replace kernel updates, and a deny list lets new calls through: check it when Linux gains a risky one.

**Rejected:**
- An allow list: stricter, but agents run any tool, and it breaks when a C library starts to use a new call.
- Our own bytecode, through `bwrap --seccomp`: no new crate, but nobody can review raw instructions per processor.
- No filter: leaves open parts of the kernel that no zone needs.
