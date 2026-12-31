# Notifications

A window with what you are told of, and the message itself ([0097](../decisions/0097-you-choose-what-you-are-told-of.md)).

Pictures: Ruvi 0.3.3, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To hear what the teams of the project do while you work on something else. The window opens with `o` in the start screen's menu (which has the line only with `teams` on), or from any tab with `:Harness notifications`.

## States

### 1. The menu's line

It says how many are on.

![The start screen's menu with Notifications](https://raw.githubusercontent.com/Rue0612/ruvi-media/522ccb41d523bad5d93240ee72ab7b01d7391d9c/ruvi-harness/notifications/menu.png)

### 2. The window

![What you are told of](https://raw.githubusercontent.com/Rue0612/ruvi-media/ca62c63929a1da6e3cef564f469e08ec0803e1c7/ruvi-harness/stitch-20261230/window-depois.png)

A narrow window leaves out what each line is about.

### 3. A message

One line at the bottom, once, when it happens. Several of a kind are one message: the first, and how many more.

![A plan waits for a yes](https://raw.githubusercontent.com/Rue0612/ruvi-media/522ccb41d523bad5d93240ee72ab7b01d7391d9c/ruvi-harness/notifications/plan.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Open the window | `o`, `:Harness notifications` | `notifications` |
| Change the line: on or off, or the next number of tries | `<CR>`, `<Space>` | fixed |
| Close | `q`, `<Esc>` | Ruvi |

The numbers of tries are `notify_after_tries` in `config.toml`.

`j` and `k` stop only on lines that can be changed, and a click selects one.

## Colors

| On screen | Theme key |
| --- | --- |
| Window: border, title, background, text | `float_border_fg`, `float_title_fg`, `float_bg`, `float_fg` |
| Selected line; `❯` and the keys at the bottom | `dialog_selected_bg`; `dialog_key_fg` |
| `on` | `plugin_ok_fg` |
| `after 3 tries` | `plugin_warn_fg` |
| `off`, explanations | `plugin_muted_fg` |

## Kinds of box

A popup window with a list, and a notice.

## Idea or terminal

**Keep in any front end:** off only takes away the message; what needs you stays in the pending list. Each thing is told once.

**Only because of the terminal:** one message line, so several things of a kind become one text.

## Choices

| Decided | Record |
| --- | --- |
| Chosen inside the harness; tries from a list in `config.toml` | [0097](../decisions/0097-you-choose-what-you-are-told-of.md) |

## Not built yet

- "Two agents change the same code", with the form that settles it.
