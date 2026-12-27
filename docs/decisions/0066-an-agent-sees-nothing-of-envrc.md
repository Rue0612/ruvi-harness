# 0066. An agent sees nothing of a `.envrc`

Accepted, 2026-12-27.

**Decision:** a `.envrc`, the script of direnv, is protected like `.env` (decisions 0062 to 0064), at the top of the worktree and in any folder, and so is one with a suffix, such as `.envrc.local`. In the agent's sandbox it looks empty. Only `.envrc.example`, `.envrc.sample` and `.envrc.template` show as they are. For the one at the top:
- **What stops the agent,** in a request that the proxy can read ([`ARCHITECTURE.md`](../../ARCHITECTURE.md) §3): the value of a sensitive name, wherever the script sets it, and any word that looks like a credential. Comments count too. A value that comes whole from a variable or a command, such as `$(gh auth token)`, has no text to look for, and a `sha256-` checksum is public.
- **What stops the launch:** a password, key or token with under 6 characters, or more than `max_env_secrets` values.

**Why:** it is a shell script. Showing names with fake values, as in `.env`, needs certainty about where each value ends, and quotes, nested commands and here-documents make that unsafe to guess. An empty file can't show anything by mistake.

**Limits:** the agent doesn't learn which variables the project sets there. A secret that the script builds from parts, or passes to a command without a name, is hidden but may not stop the agent.

**Rejected:**
- Names with fake values: one wrong guess about a quote would show part of a secret as a name.
- Refusing the lines that can't be read, as in `.env`: most `.envrc` files have commands, so most projects couldn't start an agent.
- Running the script to learn its values: it is the repository's code.
