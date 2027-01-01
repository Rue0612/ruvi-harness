# The plan of a team

What an agent proposes for a team, before anybody starts: a map of its tasks, its pages to read, and your answer ([0038](../decisions/0038-a-plan-waits-as-a-draft.md), [0045](../decisions/0045-reading-and-answering-a-plan.md)). It needs `teams` on.

Pictures: Ruvi 0.6, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To see all that the agents will be told, change it, and say yes or no. The plan is a goal on the project's map ([project.md](project.md)). It is also in Ruvi's pending list and on the screen of everything that waits ([everything-that-waits.md](everything-that-waits.md)).

## States

### 1. On the project's map

A goal with `plan needs you`. `<CR>` opens its pages, and `a` has the rest. Its card on the board says how many pages you did not read.

![A plan that waits, with its menu](https://raw.githubusercontent.com/Rue0612/ruvi-media/d21408cb1df767808afca3b4badeec1bd3b296a6/ruvi-harness/plan-page-read/menu.png)

### 2. Its tasks

`T` lists them: what each one changes, and `draft`, `✓ read`, or `changed` after a new text. A task that the last change took away is `gone`, with the task that has its work now.

![The tasks of a plan, one of them read](https://raw.githubusercontent.com/Rue0612/ruvi-media/d21408cb1df767808afca3b4badeec1bd3b296a6/ruvi-harness/plan-page-read/end-tasks.png)

### 3. The page of the whole plan

The first one: what every agent is told, the contracts between them with who writes and who uses each, and a bar for when each task runs. Blue bars start at once.

![The page of the whole plan](https://raw.githubusercontent.com/Rue0612/ruvi-media/10a843f5f6d1a116cac819b113e30a551a286d8a/ruvi-harness/team-plan-page/page1.png)

### 4. The page of a task

The next pages. Each has the task's goal, the files that it may change, and the test that judges it, which its agent never sees. A page counts as read after all of it was on the screen: one that is longer than the window only after you scrolled to its end ([0152](../decisions/0152-a-page-is-read-after-all-of-it-was-on-the-screen.md)). When its text changes, you have to read it again.

![The page of a task](https://raw.githubusercontent.com/Rue0612/ruvi-media/10a843f5f6d1a116cac819b113e30a551a286d8a/ruvi-harness/team-plan-page/page2.png)

The plan of a goal that runs has the same pages.

### 5. Starting

A question with "Not yet" selected: how many agents work at once, the limit and the pages you did not read. "One agent does it all" drops the plan, and the agent that wrote it does the work ([0045](../decisions/0045-reading-and-answering-a-plan.md)).

![The question before a goal starts](https://raw.githubusercontent.com/Rue0612/ruvi-media/10a843f5f6d1a116cac819b113e30a551a286d8a/ruvi-harness/team-plan-page/start.png)

### 6. Asking for changes

What you write goes to the agent that wrote the plan, as your message in its chat. The new text comes here.

![Writing what to change](https://raw.githubusercontent.com/Rue0612/ruvi-media/10a843f5f6d1a116cac819b113e30a551a286d8a/ruvi-harness/team-plan-page/ask.png)

### 7. Changing it yourself

The plan opens as text in a tab, on the line of the card's task, and each `:w` sends it ([0046](../decisions/0046-editing-a-plan-as-text.md)). A text with a mistake changes nothing, and each problem is under its line.

![A mistake in the text of a plan](https://raw.githubusercontent.com/Rue0612/ruvi-media/10a843f5f6d1a116cac819b113e30a551a286d8a/ruvi-harness/team-plan-page/mistake.png)

### 8. Refusing

The plan leaves the map and nothing starts. The chat of its agent stays.

![The question before a plan is refused](https://raw.githubusercontent.com/Rue0612/ruvi-media/10a843f5f6d1a116cac819b113e30a551a286d8a/ruvi-harness/team-plan-page/refuse.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Read the plan | `<CR>` | Ruvi |
| See its tasks, and which you read | `T` | `goal_tasks` |
| Next page, previous page | `n`, `p` | `next_page`, `previous_page` |
| Start the goal, after a question | `y` | `start_plan` |
| Ask its agent for changes | `i` | `ask_plan` |
| Edit the plan as text | `e` | `edit_plan` |
| Undo the last change, once | `u` | `undo_plan` |
| Refuse it, after a question | `d` | `refuse_plan` |
| The goal's menu, with all of these | `a` | Ruvi |
| Close a page | `q`, `<Esc>` | Ruvi |

## Colors

| On screen | Theme key |
| --- | --- |
| The goal that needs you | `map_waiting_bg` |
| Read, and the contracts | `plugin_ok_fg` |
| Not read, `changed`, and "its agent never sees it" | `plugin_warn_fg` |
| The name of a page's task | `plugin_accent_fg` |
| A task that starts at once | `plugin_info_fg` |
| Headings, names before a value, and a task that waits | `plugin_muted_fg` |

## Kinds of box

Cards, a menu, a window as large as the screen (the pages), two dialogs, a field, and a tab with text.

## Idea or terminal

**Keep in any front end:** all of the text shows, also hidden characters; the test that the agent doesn't see; which pages you did not read; and a question before anything starts.

**Only because of the terminal:** one page at a time, lines that break at 76 columns, and bars made of half blocks.

## Choices

| Decided | Record |
| --- | --- |
| A plan waits as a draft, and your yes names its text | [0038](../decisions/0038-a-plan-waits-as-a-draft.md) |
| You read and answer it on the map. Starting isn't blocked by pages you did not read | [0045](../decisions/0045-reading-and-answering-a-plan.md) |
| A page counts as read after all of it was on the screen | [0152](../decisions/0152-a-page-is-read-after-all-of-it-was-on-the-screen.md) |
| You edit it as text, not in a form | [0046](../decisions/0046-editing-a-plan-as-text.md) |
| The project's chat plans too | [0139](../decisions/0139-the-projects-chat-plans-teams.md) |
