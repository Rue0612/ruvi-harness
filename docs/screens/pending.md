# Pending list

Everything that waits for you, from all chats. It is Ruvi's own picker; the harness says what waits ([Ruvi 0052](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0052-the-pending-list-leads-to-the-chat.md)).

Pictures: Ruvi at `1175f11`, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To get to what needs you without looking through tabs: permissions, questions, open reviews, teams that another project shares ([0153](../decisions/0153-a-team-of-two-projects.md)), work to review from before Ruvi closed ([0125](../decisions/0125-reviews-wait-after-ruvi-closes.md)), reject reasons not sent and failed turns. It opens with `p` in a chat or in the start screen's menu, `<leader>hp` anywhere, or a click on `N pending`.

## States

### 1. The list

Each line has the kind, what is asked and where it is. Writing filters it.

![The pending list with a permission](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/pending.png)

Right after Ruvi opens, it has the work that you have not reviewed. This picture is of Ruvi at `069273d`.

![Two reviews from before Ruvi closed](https://raw.githubusercontent.com/Rue0612/ruvi-media/90751af3af65b4a1f368b2cbfe7ef492a10b5c67/ruvi-harness/reviews-wait/pending-list.png)

## Actions

| Action | Default key |
| --- | --- |
| Go to the message and open it | `<CR>` |
| Show its card on the map | `<C-t>` |
| Move | `<C-n>`, `<C-p>` |
| Clear what you wrote | `<C-u>`, `<C-w>` |
| Close | `<Esc>` |

These are the picker's keys, set in Ruvi.

## Colors

The colors of Ruvi's file picker.

## Kinds of box

A popup window with a search line and a list.

## Idea or terminal

**Keep in any front end:** one list for all chats, each line leading to the place where it is answered. Nothing is answered from the list.

**Only because of the terminal:** filtering by typing as the only way to narrow it.

## Choices

| Decided | Record |
| --- | --- |
| The list leads to the chat | [Ruvi 0052](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0052-the-pending-list-leads-to-the-chat.md) |

## Not built yet

- Nothing known.
