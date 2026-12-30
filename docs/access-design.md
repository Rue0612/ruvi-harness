# Access design

How agents run more than the fixed set of commands. Rue approved the screens and how a request works on 2026-12-27.

| Part | State |
|---|---|
| 1. No tool runs any command line ([0089](./decisions/0089-no-shell-tool.md)) | Built |
| 2. The commands you allow ([0101](./decisions/0101-commands-you-allow-are-exact.md)) | Built |
| 3. An agent asks for access ([0102](./decisions/0102-an-agent-asks-for-a-command.md)) | Built |
| 4. The list of a project, and the question about a changed file ([0112](./decisions/0112-you-see-and-remove-what-you-allowed.md)) | Built |

## 1. What an agent can run

- **Always:** `cargo check`, `test`, `clippy` and `fmt --check`, read-only `git`, and the file tools.
- **What you allowed in the project,** through the `allowed_command` tool: without arguments it lists them, with the exact text of one it runs it.
- **Nothing else.** Any other call is refused, with no question to you.

## 2. The commands you allow

In `crates/ruvi-harnessd/src/allowed/`:

- `command.rs` reads what you wrote, and finds the paths it could name.
- `files.rs` looks at such a path in the agent's worktree. The agent can swap a directory for a link at any moment, so each part is opened from the one before and no link is followed.
- `store.rs` keeps `<data dir>/allowed/<project>.json`: each command, since when, and the text of its files. What is read from disk goes through the same checks as what you write.
- `change.rs` finds what is different in a file, for you to read.
- `tool.rs` compares the files, then runs the command in Zone C with your copy of them mounted read-only over the worktree's.

A program with a `/` is a file of the project. A name alone is looked up in the full directories of `PATH`, by the daemon: in the sandbox, a `.` in `PATH` would find the agent's own file.

## 3. Asking for access

- The agent writes one text: why. It never runs, and is never put in the command for you.
- You write the command in a window, see it alone with a note on each file that isn't as in your project, and choose only this time (selected at first) or always in this project.
- The answer to the agent is always the same, that the request was noted. It isn't told of a no.
- One request can wait for each agent (`access_waiting`), and three for each task or message (`access_each_task`). More than that get the same answer and don't reach you.
- In a team, a request waits as in [0049](./decisions/0049-a-team-waits-for-your-yes.md).

| Where | What |
|---|---|
| `allowed/request_tool.rs` | The tool. Checks the text and always gives the same answer |
| `allowed/requests.rs` | The requests of chats, and the commands allowed once |
| `collective`, `team/asks.rs` | The requests of a team, in the team itself |
| `supervisor_access.rs` | `access/check` reads a command and allows nothing. `access/answer` takes your answer. No agent reaches any `access/*` method |
| `ruvi-harness`: `chat_access.rs`, `access_view.rs` | The card in the chat, and the window |

## 4. The project's list

- You see the commands and since when, and add or remove them. Only you can: `access/list`, `access/add` and `access/remove`, in the window of `commands_view.rs`.
- When a named file changed, the command stops and the question shows the change, from `access/changed`. You allow it once, always with the new file, or not. It waits as a request of section 3, with the command in the place of the reason.
