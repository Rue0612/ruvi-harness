# Spending limits

A window with what the agents spent and may spend ([0057](../decisions/0057-spending-limits-are-changed-in-the-harness.md)).

Pictures: Ruvi at `1175f11`, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To see and change the limits, in money and tokens, without editing a file. Only you can; an agent can't. It opens with `l` in the start screen's menu, `<C-l>` in a chat and `L` on a card of the map.

## States

### 1. The limits

All agents together (today), each new agent, and, from a chat or a card, this agent. A figure near or at its limit says `near limit` or `limit reached`.

![The spending limits](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/limits.png)

### 2. The values to pick

`<CR>` on a line opens a second level with money and tokens to pick from; `now` marks the one in use.

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Choose | `<CR>` | fixed |
| Back from the values | `<BS>` | `back` |
| Close | `q`, `<Esc>` | Ruvi |

`j` and `k` stop only on lines that can be chosen, and a click chooses one.

## Colors

| On screen | Theme key |
| --- | --- |
| Window: border, title, background, text | `float_border_fg`, `float_title_fg`, `float_bg`, `float_fg` |
| Selected line; `❯` and the keys at the bottom | `dialog_selected_bg`; `dialog_key_fg` |
| Near or at a limit | `plugin_warn_fg` |
| `now` | `plugin_ok_fg` |
| Explanations | `plugin_muted_fg` |

## Kinds of box

A popup window with a list, in two levels.

## Idea or terminal

**Keep in any front end:** money and tokens side by side, and a limit changes at once.

**Only because of the terminal:** picking from steps (1, 2, 5, 10, …) instead of typing a number.

## Choices

| Decided | Record |
| --- | --- |
| Limits are changed in the harness | [0057](../decisions/0057-spending-limits-are-changed-in-the-harness.md) |

## Not built yet

- A limit of your own number.
