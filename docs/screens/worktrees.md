# Worktrees

A window with the agents' worktrees of this project.

Pictures: Ruvi at `1175f11`, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To open the folder an agent works in. It opens with `w` in the start screen's menu or `:Harness list`.

## States

### 1. The list

Each line has the agent's name, its branch and, when an agent runs there, `running on <AI>`. With no worktree there is no window, only the notice `no agent worktrees`.

![The worktrees of three agents](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/worktrees.png)

## Actions

| Action | Default key |
| --- | --- |
| Open the worktree in a tab | `<CR>` |
| Close | `q`, `<Esc>` |

## Colors

| On screen | Theme key |
| --- | --- |
| Window: border, title, background, text | `float_border_fg`, `float_title_fg`, `float_bg`, `float_fg` |
| Selected line; `❯` and the keys at the bottom | `dialog_selected_bg`; `dialog_key_fg` |
| Branch | `plugin_muted_fg` |
| `running on` | `plugin_info_fg` |

## Kinds of box

A popup window with a list, and a notice when it is empty.

## Idea or terminal

**Keep in any front end:** the folder, its branch and whether an agent is in it.

**Only because of the terminal:** the fixed size of the window.

## Choices

| Decided | Record |
| --- | --- |
| Not the first screen: it says what exists, not what to do next | [0022](../decisions/0022-start-screen.md) |

## Not built yet

- Nothing known.
