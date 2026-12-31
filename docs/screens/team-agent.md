# An agent of a team

What you do with one agent of a goal, and what you write to all of them ([0099](../decisions/0099-what-you-do-with-one-agent-of-a-team.md)).

Pictures: Ruvi 0.5.0, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To steer a goal without stopping it. It is the menu (`a`) of an agent's card on the map of a goal. Only with `teams` on.

## States

### 1. The menu of an agent at work

What concerns the agent comes first, then its goal in a section with the goal's name.

![The menu of an agent at work](https://raw.githubusercontent.com/Rue0612/ruvi-media/28b96f497b34b0b5d81fdb072d39678631f7a62b/ruvi-harness/team-agent-caution/menu.png)

### 2. Paused

While its turn runs, the card says `Pauses when its turn ends`. After that the word is `paused`. The menu says `Go on` in the place of `Pause`.

![A paused agent](https://raw.githubusercontent.com/Rue0612/ruvi-media/28b96f497b34b0b5d81fdb072d39678631f7a62b/ruvi-harness/team-agent-caution/paused.png)

### 3. The question before an agent ends

For `Stop` and for `Give the task to a new agent`. "Not now" is selected at first.

![A new agent in its place](https://raw.githubusercontent.com/Rue0612/ruvi-media/28b96f497b34b0b5d81fdb072d39678631f7a62b/ruvi-harness/team-agent-caution/replace.png)

### 4. Writing to all

A box beside the card. `<CR>` sends it, `<Esc>` closes it.

![Writing to every agent](https://raw.githubusercontent.com/Rue0612/ruvi-media/28b96f497b34b0b5d81fdb072d39678631f7a62b/ruvi-harness/team-agent-caution/write.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Pause, or go on | `p` | `pause_agent` |
| Stop | `x` | `stop_agent` |
| Give the task to a new agent | `t` | `retry_task` |
| Write to all its agents | `w` | `write_all` |

The capitals `P` and `X` do the same to the whole goal.

## Colors

| On screen | Theme key |
| --- | --- |
| `working` | `plugin_info_fg` |
| `paused` and other quiet text | `plugin_muted_fg` |

## Kinds of box

A card, a menu, a dialog with a list of choices, and a box for text.

## Idea or terminal

**Keep in any front end:** what ends an agent asks first, and pausing doesn't. What concerns one agent stays apart from what concerns the goal.

**Only because of the terminal:** a letter for each action.
