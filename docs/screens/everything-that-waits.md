# Everything that waits

What waits for you in a project or in one team, in one window that covers the map ([0137](../decisions/0137-one-window-for-everything-that-waits.md)). The harness sends the lines and says which of them are one card. Ruvi draws them, goes from card to card and holds `y` until you could read the card.

Pictures: Ruvi at `d3a91807`, 100×28 cells, in the theme of the project's owner, with a stand-in for the harness's service.

## What it is for

To answer several agents in one place, without opening each chat. It opens with `p` on the map, on the card of this Ruvi's project or of a team.

## Layout

| Part | What it shows |
| --- | --- |
| Title | The project or team, and how many things need you |
| `Answer here` | How many requests have an answer that is not sent yet |
| Card of a request | What it asks, and at the right its team, agent and task; the agent's reason as a quote, or `gave no reason`; the whole request in a box; your answer |
| `Open one after the other` | A line for each thing that is answered somewhere else: `Access`, `Command` (one you allowed that changed), `Review`, `Plan`, `Stuck`, `Limit` and `Chat` |
| Last line | The keys. `S` is there only when an answer is marked |

## States

### 1. Nothing is answered

![Three requests with no answer](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8ce53cd58989838078b631aaf33e897a49caff2/ruvi-harness/all-that-waits-window/open.png)

### 2. Two answers are marked, and nothing left

![One allowed and one denied, not sent](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8ce53cd58989838078b631aaf33e897a49caff2/ruvi-harness/all-that-waits-window/marked.png)

### 3. An answer did not arrive

The others left the window. This one waits again.

![A request with the reason of the failure](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8ce53cd58989838078b631aaf33e897a49caff2/ruvi-harness/all-that-waits-window/failed.png)

### 4. Too long to show

It can only be denied.

![A request that can't be allowed](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8ce53cd58989838078b631aaf33e897a49caff2/ruvi-harness/all-that-waits-window/too-long.png)

### 5. One team

![What waits in one team](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8ce53cd58989838078b631aaf33e897a49caff2/ruvi-harness/all-that-waits-window/team.png)

With nothing left it says `Nothing waits for you here.`

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Open the window | `p` on the map | `all_waits` |
| Next card, the one before | `j`, `k` | Ruvi |
| Mark to allow once, mark to deny. Again: take the mark off | `y`, `d` | `allow_call`, `deny_call` |
| Send the marked answers | `S` | `send_answers` |
| Open its chat, review or plan. The marks are forgotten | `<CR>` | Ruvi |
| Close, and forget the marks | `q` | Ruvi |

## Colors

| On screen | Theme key |
| --- | --- |
| Bar of a card that waits, `Your answer:`, `gave no reason` | `plugin_warn_fg`, or `map_waiting_bg` for the bar in a theme of blocks |
| `✓ Allow once`, `✗ Deny` and what failed | `plugin_ok_fg`, `plugin_error_fg` |
| Names of who asks, `Input:` | `plugin_muted_fg` |
| The box of a request | `bg` |

## Kinds of box

A window with cards, a box in each card and a key line.

## Idea or terminal

**Keep in any front end:** the whole request before a yes counts, the reason as a quote and never as part of the request, nothing chosen beforehand, and one key that sends only what you marked.

**Only because of the terminal:** cells, and long lines cut in rows of the same width.

## Not built yet

- Writing the command of a request for access here.
- The questions of a chat that you opened, with the minutes left before they become a no.
