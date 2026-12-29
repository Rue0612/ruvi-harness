# Questions

Yes or no, and other short choices. The harness sends the title, the text and the answers; Ruvi draws the dialog (`ui/confirm`). The questions inside a chat are on [the chat's page](chat.md#4-answering).

Pictures: Ruvi at `1175f11`, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To ask before something that can't be taken back, or that only you may allow.

## The dialogs

| Question | Answers | Selected at first |
| --- | --- | --- |
| `Agent <id>: allow <tool>?`, when the agent has no chat to ask in | `Deny`, `Allow once` | `Deny` |
| `Delete chat <id>?`, `Stop and delete chat <id>?` | `Cancel`, then `Delete` or `Stop and delete` | `Cancel` |
| `Restart the harness now?` | `Cancel`, `Restart now` | `Cancel` |
| `Use <teams> in <project>?` | `Not yet`, `Use them` | `Not yet` |
| About a plan or a task of a team | depends, with `Not now` | `Not now` |

Ruvi puts `Plugin ruvi-harness:` before every title, so you know who asks. A dialog waits for Normal mode and for you to stop typing, and answers only after all of it was on the screen.

![Deleting a chat whose agent is running](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/question-delete.png)

![Restarting the harness](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/question-restart.png)

## Actions

| Action | Default key |
| --- | --- |
| Move | `j`, `k` |
| Choose | `<CR>` |
| Cancel | `<Esc>` |
| Say yes, where the dialog has one | `y` (`dialog.approve` in Ruvi) |
| An answer's own letter | such as `c` or `d` |

No key says yes to a question that deletes.

## Colors

| On screen | Theme key |
| --- | --- |
| Box: border, background, text | `float_border_fg`, `float_bg`, `float_fg` |
| Selected answer; letters and `❯` | `dialog_selected_bg`; `dialog_key_fg` |

## Kinds of box

A dialog here, and a card when the question is in a chat.

## Idea or terminal

**Keep in any front end:** the safe answer is the one selected, who asks is always shown, and nothing is answered by a key you were typing.

**Only because of the terminal:** the key hints written inside the box.

## Choices

| Decided | Record |
| --- | --- |
| A question carries the whole call | [0019](../decisions/0019-questions-carry-the-whole-call.md) |
| A tool's question goes in the chat | [0026](../decisions/0026-tool-questions-in-the-chat.md) |

## Not built yet

- Nothing known.
