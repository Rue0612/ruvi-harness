# 0062. How a worktree's `.env` is read

Accepted, 2026-12-27.

**Decision:** the harness reads `.env` with its own small parser. Values in double quotes, single quotes or backticks may span lines and be followed by a comment. A sensitive value is recognized as written and with its backslash escapes decoded, line by line when it has several. Where loaders disagree, as on `#` or quotes in an unquoted value, every reading counts. A file with a line that can't be read with certainty is refused whole: the agent is not started, and the message names the line, never its text.

**Why:** programs read `.env` in different ways, and the harness can't know which one the project uses. Guessing would give a wrong value without anyone noticing; a refusal is fixed by editing one line.

**Limits:** a value built from other variables, such as `${HOST}`, or by shell code is taken as written. Each line of a value counts towards `max_env_secrets`.

**Rejected:**
- A loader crate: it follows one program's rules, and drops the comments and layout the agent's copy keeps.
- Reading unclear lines on a best guess: friendlier, but it fails open.
