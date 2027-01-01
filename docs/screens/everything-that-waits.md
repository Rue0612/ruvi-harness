# Everything that waits

What waits for you in a project or in one team, in one window that covers the map ([0137](../decisions/0137-one-window-for-everything-that-waits.md)). The harness sends the lines and says which of them are one card. Ruvi draws them, goes from card to card and holds `y` until you could read the card.

Pictures: Ruvi at `d3a91807`, and at `e90ae193` for a question of an open chat, 100×28 cells, in the theme of the project's owner, with a stand-in for the harness's service.

## What it is for

To answer several agents in one place, without opening each chat. It opens with `p` on the map, on the card of this Ruvi's project or of a team.

## Layout

| Part | What it shows |
| --- | --- |
| Title | The project or team, and how many things need you |
| `Answer here` | How many requests have an answer that is not sent yet, and how many answers arrived since the window opened |
| Card of a request | What it asks, and at the right its team, agent and task; the agent's reason as a quote, or `gave no reason`; the whole request in a box; your answer |
| Card of a question in a chat that you opened | The same, with only the agent at the right, and the minutes left before it becomes a no. These cards come first, because they don't wait for ever |
| Card of an agent that asks for access | Its reason as a quote; the command you wrote for it, in a box; your answer |
| Card of a command you allowed that has changed | The command in a box; your answer |
| `Open one after the other` | A line for each thing that is answered somewhere else: `Review`, `Plan`, `Stuck`, `Limit`, `Chat` and `Team`. `Chat` is also for what an open chat asks that is not a yes to one call, such as a sign-in that ended. `Team` is one that another project shares ([0153](../decisions/0153-a-team-of-two-projects.md)) |
| Last line | The keys. `S` is there only when an answer is marked |

## States

### 1. Nothing is answered

![Four requests with no answer](https://raw.githubusercontent.com/Rue0612/ruvi-media/57d8732a09eee932740deaf2b9cd985bba22b8c6/ruvi-harness/all-that-waits-command/open.png)

### 2. Write the command

`w` opens the same two windows as a request for access in a chat ([access.md](access.md)): you write the command, then you see it alone and say how long it is allowed. The answer is marked, not sent.

![The field for the command, over the window](https://raw.githubusercontent.com/Rue0612/ruvi-media/57d8732a09eee932740deaf2b9cd985bba22b8c6/ruvi-harness/all-that-waits-command/write.png)

![The command alone, and what to do with it](https://raw.githubusercontent.com/Rue0612/ruvi-media/57d8732a09eee932740deaf2b9cd985bba22b8c6/ruvi-harness/all-that-waits-command/allow.png)

### 3. Two answers are marked, and nothing left

![A command that you wrote and a call, both allowed and not sent](https://raw.githubusercontent.com/Rue0612/ruvi-media/57d8732a09eee932740deaf2b9cd985bba22b8c6/ruvi-harness/all-that-waits-command/marked.png)

### 4. An answer did not arrive

The others left the window. This one waits again.

![A request with the reason of the failure](https://raw.githubusercontent.com/Rue0612/ruvi-media/57d8732a09eee932740deaf2b9cd985bba22b8c6/ruvi-harness/all-that-waits-command/failed.png)

### 5. Too long to show

It can only be denied.

![A request that can't be allowed](https://raw.githubusercontent.com/Rue0612/ruvi-media/57d8732a09eee932740deaf2b9cd985bba22b8c6/ruvi-harness/all-that-waits-command/too-long.png)

### 6. One team

![What waits in one team](https://raw.githubusercontent.com/Rue0612/ruvi-media/57d8732a09eee932740deaf2b9cd985bba22b8c6/ruvi-harness/all-that-waits-command/team.png)

With nothing left it says `Nothing waits for you here.`

### 7. A chat that you opened asks

![The question of an open chat, first in the window](https://raw.githubusercontent.com/Rue0612/ruvi-media/e50a280846985f8737d5f3ce9a34f604034bbba7/ruvi-harness/all-that-waits-chats/open.png)

Marked to allow, the line says that the mark alone is not an answer. The minutes go on.

![The same question, allowed and not sent](https://raw.githubusercontent.com/Rue0612/ruvi-media/e50a280846985f8737d5f3ce9a34f604034bbba7/ruvi-harness/all-that-waits-chats/marked.png)

Sent, it leaves the window, and the chat goes on as if you had answered there. An answer in the chat takes the card out of the window in the same way.

![The chat after the answer: allowed once](https://raw.githubusercontent.com/Rue0612/ruvi-media/e50a280846985f8737d5f3ce9a34f604034bbba7/ruvi-harness/all-that-waits-chats/chat.png)

### 8. A narrow window

A line under `Open one after the other` has its place on a row of its own when the text would have fewer than 12 cells beside it.

![The window in 40 columns](https://raw.githubusercontent.com/Rue0612/ruvi-media/2da8e10542d8120b752d3090b7c4bb1f9c4ca367/ruvi-harness/stitch-january/narrow.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Open the window | `p` on the map | `all_waits` |
| Next card, the one before | `j`, `k` | Ruvi |
| Mark to allow once, mark to deny. Again: take the mark off | `y`, `d` | `allow_call`, `deny_call` |
| Write the command for an agent that asks for access | `w` | `write_command` |
| See what changed in a command you allowed | `s` | `show_change` |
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

## Known gaps

- A question of a chat is listed only by the Ruvi where that chat is open. Another Ruvi on the same project doesn't show it.
