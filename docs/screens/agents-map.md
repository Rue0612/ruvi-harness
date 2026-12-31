# Map of the agents

Every running agent, around its project. The harness sends projects, cards and links, and Ruvi draws the map and moves in it ([0023](../decisions/0023-map-of-agents.md)).

Pictures: Ruvi at `37258946`, default theme, 100×28 cells, with a scripted test agent. The menu is of Ruvi at `1175f11`.

## What it is for

To see at a glance what each agent was asked, what it does now and which one needs you, and to get to it. It opens with `:Harness map`, `<leader>hm`, `m` in the start screen's menu or `m` in a chat.

## Layout

| Part | What it shows |
| --- | --- |
| First line | How many agents, and how many are working and idle. Ruvi adds `▲ N need you` |
| Project card | Label `PROJECT`, double border: its name, how many agents and how many wait |
| Agent card | Label `AGENT`, no border, a bar in the color of its state: its name and state, `Task:` the first message, and `Needs you:`, `Now:` (its last action, or `in line:` and the command that waits for its turn), `Turn started` or `Turn ended` |
| Lines | From each project to its agents |
| Last line | The keys |

At most 64 cards; the rest are counted as `N not shown`. Projects of another Ruvi are on the map too, and `<CR>` on them says in which Ruvi to answer ([0085](../decisions/0085-open-ruvis-tell-each-other.md)).

## States

### 1. Idle, waiting and working

![The map with four agents](https://raw.githubusercontent.com/Rue0612/ruvi-media/077048f60f40bdf508e5e16ab51b2ac3cfef2ede/ruvi-harness/needs-you-colors/agents-map.png)

### 2. The menu of a card

`a` lists everything the card can do, each line with its key.

![The menu of an agent card](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/map-menu.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Move | `h` `j` `k` `l` | Ruvi |
| Next agent that needs you | `Ctrl-n` | Ruvi |
| Open the card (the agent's chat) | `<CR>` | Ruvi |
| The card's menu | `a` | Ruvi |
| New agent | `n` | `new_agent` |
| Change its model, change its limit | `M`, `L` | `map_model`, `map_limit` |
| Tidy the map, put it back | `T`, `U` | `tidy_map`, `untidy_map` |
| Back to the chat you were in | `m` | Ruvi |
| Back or close | `-`, `q` | Ruvi |

The other keys of the map are in Ruvi's `:help map-cards`.

## Colors

| On screen | Theme key |
| --- | --- |
| Card, selected card, its line and title | `map_node_bg`, `map_selected_bg`, `map_selected_fg` |
| Lines, group names | `map_link_fg`, `map_group_fg` |
| Idle, working, waiting | `plugin_ok_fg`, `plugin_info_fg`, `plugin_warn_fg` |
| An agent that waits, as a whole card (with `map_blocks`) | `map_waiting_bg` |
| `Task:` and other quiet text | `plugin_muted_fg` |

## Kinds of box

Cards (project and agents), a menu (the card's actions) and a key line.

## Idea or terminal

**Keep in any front end:** the project in the middle, one card for each agent, the state said in words and in color, and the one that needs you easy to find.

**Only because of the terminal:** cells, cards cut with `…`, moving with `hjkl`.

## Choices

| Decided | Record |
| --- | --- |
| Ruvi draws the map; only the daemon's memory keeps what agents do | [0023](../decisions/0023-map-of-agents.md), [Ruvi 0042](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0042-one-map-two-layouts.md) |
| An agent that waits is a card of its own color | [0126](../decisions/0126-what-needs-you-is-one-card.md) |
| A new card picks its place; a key tidies the map | [0050](../decisions/0050-a-new-card-picks-its-place.md), [0056](../decisions/0056-a-key-tidies-the-map.md) |

## Not built yet

- A page for the map of teams and the pages of a plan.
