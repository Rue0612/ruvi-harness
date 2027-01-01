# What the agents used

A window with the tokens that the agents of this project used, and what was wasted ([flight recorder design](../flight-recorder-design.md)).

Pictures: Ruvi with a list that shows details, default theme, 100×28 cells, with numbers written for the picture.

## What it is for

To see where the tokens go: which chat is expensive, how much comes from the provider's cache, and what the harness itself adds. It opens with `:HarnessStats` or `:Harness stats`. It only shows: nothing in it changes a limit ([limits.md](limits.md)).

## States

### 1. The list

The first line is all chats together, then each chat, the one used last first. A line has the title, the new input, the input read from the cache, and the output. Under the list is more about the selected line: its turns, how much of the input came from the cache, the wasted calls and why (refused, failed or repeated), the test runs that failed, and about how much the harness added.

Providers give tokens for a turn, not for a call. So what wasted calls took and what the harness added come from their size, 4 bytes a token, and the text says "about".

![What the agents used](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ee20ccd99c3d7e3e488c5bcbc417f6ec6659797/ruvi-harness/what-agents-used/all-chats.png)

### 2. A chat with waste

![A chat with wasted calls](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ee20ccd99c3d7e3e488c5bcbc417f6ec6659797/ruvi-harness/what-agents-used/wasted-calls.png)

### 3. Without numbers

An agent whose driver reports no tokens has `?` in the place of each number, never a zero. With no chat that answered yet, one line says when numbers come.

![A chat without numbers](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ee20ccd99c3d7e3e488c5bcbc417f6ec6659797/ruvi-harness/what-agents-used/no-numbers.png)

### 4. What is left of the plan

Above the table is each plan that the agents use, with a line for each limit: a bar of what is left, the percentage, and when it renews. The names come from the driver. The window opens without them and asks the driver, so they come a moment later, and the cursor goes to all chats. `as of` says from when the numbers are. With several plans, each says which agent uses it.

It shows percentages only, because providers don't say how many tokens a plan has. They count everything that uses the same account, also outside the harness. When the provider doesn't answer, a line says that what is left is not known. A login with no plan shows nothing here.

In a small window the plans scroll away with the list. `g` goes back to the top.

![What is left of the plan](https://raw.githubusercontent.com/Rue0612/ruvi-media/d6e47a152ac376cd5c86ef7216037e17805afbdb/ruvi-harness/plan-left/plan-left.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Move; close | `j` `k`; `q`, `<Esc>` | Ruvi |

## Colors

By style: `Muted` for the names of the columns, `Title` for all chats together, `Warn` when a record is full and for a limit with 20% or less left. A bar is `Normal` for what is left and `Muted` for what is used.

## Kinds of box

A popup window with a list and a text below it, as in [notes.md](notes.md).

## Idea or terminal

**Keep in any front end:** all chats first, tokens that were reported apart from those that are estimated, and a missing number that is not a zero.

**Only because of the terminal:** the text is under the list, because a window has no room beside it.

## Choices

| Decided | Record |
| --- | --- |
| Never a guess for a turn without numbers; estimates say so | [Flight recorder design, 1](../flight-recorder-design.md) |
| What is left of a plan is asked when the window opens, at no cost | [0158](../decisions/0158-what-is-left-of-a-plan-is-asked-apart.md) |
| The numbers go with their chat | [Flight recorder design, 2](../flight-recorder-design.md) |
