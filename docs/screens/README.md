# Screens

One page per screen of the harness, written so that the same screen can be built again in another front end, such as a graphical one. Today Ruvi's terminal is the only one.

Ruvi draws every screen. The harness sends what goes on it. A page says both, so it can be read alone. The screens of Ruvi itself are in [Ruvi's `docs/screens/`](https://github.com/Rue0612/ruvi/tree/main/docs/screens).

A page doesn't repeat what [`docs/decisions/`](../decisions/README.md) and the [README](../../README.md) say in full. It links to them and keeps what a front end needs.

| Screen | Page |
| --- | --- |
| Start screen | [start.md](start.md) |
| Chat with an agent, and the saved chats | [chat.md](chat.md) |
| The project: teams, board and timeline | [project.md](project.md) |
| The teams of a project | [teams.md](teams.md) |
| Everything that waits | [everything-that-waits.md](everything-that-waits.md) |
| Code map | [code-map.md](code-map.md) |
| The plan of a team | [team-plan.md](team-plan.md) |
| AI models | [models.md](models.md) |
| Sign-in of the agents | [sign-in.md](sign-in.md) |
| Spending limits | [limits.md](limits.md) |
| Notifications | [notifications.md](notifications.md) |
| A stuck task | [stuck-task.md](stuck-task.md) |
| An agent of a team | [team-agent.md](team-agent.md) |
| Worktrees | [worktrees.md](worktrees.md) |
| Questions | [questions.md](questions.md) |
| Pending list | [pending.md](pending.md) |
| An agent asks for a command | [access.md](access.md) |
| Commands that agents may run | [commands.md](commands.md) |
| Notes of the project | [notes.md](notes.md) |
| What the agents used | [stats.md](stats.md) |

## Differences between screens

The same thing does not always look or behave the same. A new look starts from this list.

| Thing | How it differs |
| --- | --- |
| Key hints | `Enter open   q close` in windows, `Enter open · … · Esc close` in the pending list, `j/k move · Enter choose · Esc cancel` in dialogs |
| Moving | Written `j k`, `jk`, `j/k`, `hjkl`, or not at all |
| Closing | `q close`, `Esc close`, `Esc cancel`, `q back` |
| Selected line | `❯` in windows, dialogs and cards; a bar on the left in the start screen's menu |
| Shortcut letters | On the left in the start menu, on the right in the card menu and in dialogs, none in the pending list |
| Titles | Dialogs start with `Plugin ruvi-harness:`, which says who asks; windows have only a name |
| Window size | Fixed for each window, with much empty space when there are few lines |
| State of an agent | `idle`, `waiting`, `working` on the map; only `running` in chats and worktrees |
| Capitals | `open` and `new agent` beside `Change its model` on the map |
| `<BS>` | In the AI models window, goes back on one level and drops a choice on the other |

## What a page holds

1. **What it is for.**
2. **States,** each with a picture of the real screen.
3. **Actions,** by the name used in `config.toml`, with the default key.
4. **Colors,** by theme key. A front end never picks a color of its own.
5. **Idea or terminal.** What any front end must keep, and what only the terminal forces.
6. **Choices:** what was decided, and what was rejected, with links.
7. **Not built yet,** and known gaps.

It also names its **kinds of box** (card, dialog, popup, menu, list, notice), before "Idea or terminal".

## Keeping a page current

A pull request that changes a screen updates its page and replaces the pictures that changed. The pictures are in [`ruvi-media`](https://github.com/Rue0612/ruvi-media), like the ones of pull requests, linked by commit, so this repository doesn't grow with them.
