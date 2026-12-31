# Stuck task

What you decide about a task that its agents gave up on ([0098](../decisions/0098-what-you-decide-about-a-stuck-task.md)).

Pictures: Ruvi 0.3.3, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To go on with a goal when one of its tasks does not work. It opens with `<CR>` or `Decide what to do` on the task's card, and from the pending list. Only with `teams` on.

## States

### 1. The card

It says how many agents gave up, and that it needs you.

![A stuck task on the map](https://raw.githubusercontent.com/Rue0612/ruvi-media/eea97d70196264c8d7641d317e7210465f955f1c/ruvi-harness/stuck-task/card.png)

### 2. The question

Each agent that closed, why, and what it spent. Then the name of the test that fails.

![What to do with a stuck task](https://raw.githubusercontent.com/Rue0612/ruvi-media/eea97d70196264c8d7641d317e7210465f955f1c/ruvi-harness/stuck-task/question.png)

When the project's chat planned the goal, it may have another text for the task ([0139](../decisions/0139-the-projects-chat-plans-teams.md)). The question says so, and whether you read it. `Read the new text` opens the pages of the plan as it would be, on that task. `Use the new text, with a new agent` puts it in the plan and starts one.

![Another text for the task waits for your yes](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8be9d4499d88e6139d5a266f879f52e76df8958/ruvi-harness/plans-in-project-chat/3-question.png)

![The page of the task, with its new test](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8be9d4499d88e6139d5a266f879f52e76df8958/ruvi-harness/plans-in-project-chat/4-new-text.png)

### 3. Leaving it out takes others

Only when other tasks need it. "Not now" is selected at first.

![Which tasks go with it](https://raw.githubusercontent.com/Rue0612/ruvi-media/eea97d70196264c8d7641d317e7210465f955f1c/ruvi-harness/stuck-task/leave-out.png)

After that, their cards say `left out`, and the goal counts only the others.

![Tasks that were left out](https://raw.githubusercontent.com/Rue0612/ruvi-media/eea97d70196264c8d7641d317e7210465f955f1c/ruvi-harness/stuck-task/left-out.png)

### 4. The text of the plan

A normal editor tab, on the line of the task. A change of anything else shows a problem under its line.

![The plan as text, with a problem](https://raw.githubusercontent.com/Rue0612/ruvi-media/eea97d70196264c8d7641d317e7210465f955f1c/ruvi-harness/stuck-task/text.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Try with a new agent | `t` | `retry_task` |
| Change the task in the plan | `e` | `edit_plan` |
| Send the text | `:w` | Ruvi |

Reading what the last agent did, the new text of the project's chat, and leaving the task out are only in the question.

## Colors

| On screen | Theme key |
| --- | --- |
| `stuck` | `plugin_error_fg` |
| `Needs you: decide` | `plugin_warn_fg` |
| `left out` and other quiet text | `plugin_muted_fg` |

## Kinds of box

A card, a dialog with a list of choices, and an editor tab.

## Idea or terminal

**Keep in any front end:** the choice that changes nothing is selected first. Say which other tasks go before they go. Sending a text starts no agent.

**Only because of the terminal:** the choices are lines with a number.
