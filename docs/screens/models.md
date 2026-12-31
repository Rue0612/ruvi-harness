# AI models

A window where you choose the AI and model of each role ([0042](../decisions/0042-choosing-the-ai-model.md)).

Pictures: Ruvi at `1175f11` (the newest at `2d420bb`), default theme, 100×28 cells, with a scripted test agent.

## What it is for

To say which model the agents use, without editing `config.toml`. It opens with `a` in the start screen's menu, `<C-a>` in a chat and `M` on a card of the map.

## States

### 1. The roles

`Default`, `Chats`, `Orchestrator` and `Team agents`, what each is for, and its choice or `default`.

![The roles and their models](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/models.png)

### 2. The models of one role

The agents of the config, each with the models it listed, and `now` on the one in use. `Chats`, `Orchestrator` and `Team agents` also offer `Use the default`.

![The models to choose for the default role](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/models-ai.png)

![The cursor on another model](https://raw.githubusercontent.com/Rue0612/ruvi-media/f07a2502af28189bc0618d4f6ad19809467e4311/ruvi-harness/stitch-harness-fixes/models-cursor-stays.png)

From a chat, the roles are tabs on top of the models and `This chat` comes first. From a card, the window is for that agent. A choice for a role counts for agents that start later. From the project's chat, the window opens on the models of `Orchestrator`, which answers there, and the choice counts from your next message.

### 3. Asking the agents

The window opens at once with what is known, and says `Checking agents for available models...` while an agent is still asked for its models. The answer goes in without moving the cursor, unless the choices moved to other lines. An agent that can't be asked is told as a warning.

![Asking the agents for their models](https://raw.githubusercontent.com/Rue0612/ruvi-media/f07a2502af28189bc0618d4f6ad19809467e4311/ruvi-harness/stitch-harness-fixes/models-checking.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Choose | `<CR>` | fixed |
| On the roles: use the default. On the models: back | `<BS>` | `back` |
| Next role, from a chat | `<Tab>` | `next_role` |
| Close | `q`, `<Esc>` | Ruvi |

`j` and `k` stop only on lines that can be chosen, and a click chooses one.

## Colors

| On screen | Theme key |
| --- | --- |
| Window: border, title, background, text | `float_border_fg`, `float_title_fg`, `float_bg`, `float_fg` |
| Selected line; `❯` and the keys at the bottom | `dialog_selected_bg`; `dialog_key_fg` |
| The role's name over the models | `plugin_accent_fg` |
| A choice made, `now` | `plugin_ok_fg` |
| What a role is for, notes | `plugin_muted_fg` |

## Kinds of box

A popup window with a list, in two levels.

## Idea or terminal

**Keep in any front end:** choosing is done inside the harness, every role says what it is for, and the window says what a change costs.

**Only because of the terminal:** the fixed size in percent of the screen.

## Choices

| Decided | Record |
| --- | --- |
| Chosen in the harness, one default and one for each role that differs | [0042](../decisions/0042-choosing-the-ai-model.md) |

## Not built yet

- Nothing known.
