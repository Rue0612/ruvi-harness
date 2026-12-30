# Plan of the project

The tasks of the project, as a map and as a board. The harness sends the cards once, and Ruvi draws both and goes between them ([0113](../decisions/0113-the-plan-as-map-and-board.md)).

Pictures: Ruvi at `9ed85a94`, default theme, 100×28 cells, with the tasks of Ruvi's own `TASKS.md` and invented owners.

## What it is for

To see what is left, what can start now, what each task waits for and what needs you. It opens with `:Harness plan`.

## Layout

| Part | What it shows |
| --- | --- |
| First line | How many tasks are open, free, in progress and need you |
| Plan card | Label `PLAN`, double border: the project, how many tasks are done and how many need you |
| Stage card | A folder labelled `STAGE`: its name, how many tasks it has, how many are free and how many need you |
| Task card | A bar in the color of its status: its number, name and status, who has it, and `Needs:` or `Then:` |
| Lines | From the plan to its stages, and from each task to those that need it |
| Last line | The keys |

A task goes to the right of the ones it needs in its stage. One of another stage is only named. At most 512 cards; the rest are counted as `N not shown`.

## States

### 1. The stages

![The plan's map, with a card for each stage](https://raw.githubusercontent.com/Rue0612/ruvi-media/2f00baf7ee0a3427eceb61cfc9697f1d58abff41/ruvi-harness/project-plan/map.png)

### 2. The tasks of a stage

![The map of one stage](https://raw.githubusercontent.com/Rue0612/ruvi-media/2f00baf7ee0a3427eceb61cfc9697f1d58abff41/ruvi-harness/project-plan/stage.png)

### 3. The board

A column for each status: `Waits`, `Free`, `Doing`, `Needs you` and `Done`. A narrow window has the last ones at the side, counted on the first line.

![The board](https://raw.githubusercontent.com/Rue0612/ruvi-media/2f00baf7ee0a3427eceb61cfc9697f1d58abff41/ruvi-harness/project-plan/board.png)

### 4. Copying the tasks of `TASKS.md`

An empty plan says `No tasks yet`. `<CR>` on the plan card offers the tasks of the project's `TASKS.md` that the plan doesn't have ([0111](../decisions/0111-tasks-from-a-markdown-list.md)). Nothing is added without a yes.

![The question before the copy](https://raw.githubusercontent.com/Rue0612/ruvi-media/2f00baf7ee0a3427eceb61cfc9697f1d58abff41/ruvi-harness/project-plan/question.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Move | `h` `j` `k` `l` | Ruvi |
| Map, board | `m`, `b` | Ruvi |
| Enter a stage | `<CR>` | Ruvi |
| Show all the text of a task in the message line | `<CR>` | Ruvi |
| Copy the tasks of `TASKS.md`, on the plan card | `<CR>` | Ruvi |
| Back or close | `-`, `q` | Ruvi |

## Colors

| On screen | Theme key |
| --- | --- |
| Card, selected card, its line and title | `map_node_bg`, `map_selected_bg`, `map_selected_fg` |
| Waits, doing, needs you, done | `plugin_muted_fg`, `plugin_info_fg`, `plugin_warn_fg`, `plugin_ok_fg` |
| Free, and a stage where someone works | `plugin_accent_fg` |

## Kinds of box

Cards (plan, stages and tasks), a menu (the card's actions), a dialog (before the copy) and a key line.

## Idea or terminal

**Keep in any front end:** one plan seen in two ways, the status said in words and in color, and a task after the ones it needs.

**Only because of the terminal:** cells, names cut with `…`, moving with `hjkl`.

## Choices

| Decided | Record |
| --- | --- |
| The plan is on your computer, and no agent reads it | [0107](../decisions/0107-the-plan-of-a-project.md) |
| A map and a board of the same cards | [0113](../decisions/0113-the-plan-as-map-and-board.md), [Ruvi 0107](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0107-a-map-can-be-a-board.md) |

## Not built yet

- Changing a task from here. Until then, the plan changes only with the copy.
- The agent that works on a task, live.
- A plan that another Ruvi changed shows when you open `:Harness plan` again.
