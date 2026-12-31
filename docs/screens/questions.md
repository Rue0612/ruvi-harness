# Questions

Yes or no, and other short choices. The harness sends the title, the text and the answers; Ruvi draws the dialog (`ui/confirm`). The questions inside a chat are on [the chat's page](chat.md#4-answering).

Pictures: Ruvi 0.3.3 with its new boxes (ruvi 499), default theme, 100×28 cells, with a scripted test agent.

## What it is for

To ask before something that can't be taken back, or that only you may allow.

## The dialogs

| Question | Answers | Selected at first | Kind |
| --- | --- | --- | --- |
| `Agent <id>: allow <tool>?`, when the agent has no chat to ask in | `Deny`, `Allow once` | `Deny` | caution |
| `Delete chat <id>?`, `Stop and delete chat <id>?` | `Cancel`, then `Delete` or `Stop and delete` | `Cancel` | danger |
| `Restart the harness now?` | `Cancel`, `Restart now` | `Cancel` | caution |
| `Use <teams> in <project>?` | `Not yet`, `Use them` | `Not yet` | plain |
| `Which AI looks for problems?`, on a review's map | `Not now`, then one for each agent and model | `Not now` | caution: the changed code goes to that AI's company |
| About a plan or a task of a team | depends, with `Not now` | `Not now` | plain; stopping a goal or an agent, or replacing one, is caution |

The kind (`kind` in `ui/confirm`) says what a yes risks: caution for a permission or work that stops, in the warning color, and danger for what is gone for good, in the error color with `Can't be undone`. It changes only the look, and Ruvi 0.3.3 and older ignore it. Ruvi writes `Plugin ruvi-harness` beside every title, so you know who asks. A dialog waits for Normal mode and for you to stop typing, and answers only after all of it was on the screen.

![Deleting a chat whose agent is running](https://raw.githubusercontent.com/Rue0612/ruvi-media/0c918070bcc0a2e3f62669190d65343f44cb8124/ruvi-harness/question-kinds/delete.png)

![Restarting the harness](https://raw.githubusercontent.com/Rue0612/ruvi-media/0c918070bcc0a2e3f62669190d65343f44cb8124/ruvi-harness/question-kinds/restart.png)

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
| Box and text | `float_bg` mixed with `fg`, `float_fg` |
| Bar and title: plain, caution, danger | `gutter_fg`, `plugin_warn_fg`, `plugin_error_fg` |
| Selected answer; letters and keys | `dialog_selected_bg`; `dialog_key_fg` |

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
