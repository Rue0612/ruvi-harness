# 0096. A sign-in takes a pasted code when the browser's answer can't arrive

Accepted, 2026-12-29.

**Decision:** a driver that can sign in with a code says `paste_code = true` in `[driver.sign_in]`. `sign_in/start` with `paste` runs its step `sign-in start-code` in place of `sign-in start`, in the same sandbox. The window sends what the user pastes with `sign_in/code`, and the daemon writes it as one line to the driver's input. A sign-in takes one code, of at most 4096 printable ASCII bytes, and nothing keeps it. Every other step has no input.

**Why:** signing in through the browser needs the answer to reach this computer, and it can fail. The provider's own program knows what to do with the code, so the harness doesn't have to.

**Rejected:**
- The harness exchanging the code itself: it would see the login, and would have to know each provider.
- Every driver reading its input in `sign-in start`: a program may have to start in another way to ask for a code.
