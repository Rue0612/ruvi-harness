# The teams of a project

All the teams of the project, to name, join, split and confirm them ([0044](../decisions/0044-the-screen-that-confirms-teams.md)). The harness sends the cards and the windows, and Ruvi draws them.

Pictures: Ruvi at `f95a9af1`, 100×28 cells, in the theme of the project's owner, with two small projects open in two Ruvis.

## What it is for

A goal goes to teams, and only you say which there are. It opens with `:harness teams`, or with `t` on the project's folder on the map. With no team yet, it starts with the ones the code suggests. Nothing counts until `y` and your yes.

## States

### 1. The teams

The project in the middle and a card for each team, with its files and goals. A team that you changed says `draft`, and until your yes the cards name a folder instead of the goals.

![The project and its two teams](https://raw.githubusercontent.com/Rue0612/ruvi-media/1c5cb94637f8ee43f67160864cab9f023417be43/ruvi-harness/team-of-two-projects/teams.png)

### 2. Which other project a team works on

`w` on a team lists the projects that are open in other Ruvis ([0153](../decisions/0153-a-team-of-two-projects.md)). `as now` marks the one it has. Without another open project there is only a message.

![The open projects to choose from](https://raw.githubusercontent.com/Rue0612/ruvi-media/1c5cb94637f8ee43f67160864cab9f023417be43/ruvi-harness/team-of-two-projects/which.png)

The card then says `with` and the project.

![A team that works with another project](https://raw.githubusercontent.com/Rue0612/ruvi-media/1c5cb94637f8ee43f67160864cab9f023417be43/ruvi-harness/team-of-two-projects/with.png)

### 3. Another project shares a team

After the yes, the Ruvi of the other project has the team in its pending list, and never opens it by itself.

![The shared team in the pending list of the other Ruvi](https://raw.githubusercontent.com/Rue0612/ruvi-media/1c5cb94637f8ee43f67160864cab9f023417be43/ruvi-harness/team-of-two-projects/pending.png)

Opened, it asks on this screen. A new team has the name that the other one has, or `<name> of <project>` when there is one of that name here. `Use one of these` is there only when the project has a team. The choice changes the draft, and counts after `y`. So far it only joins the two teams, and the question says so. The picture is from before that text: its first two lines are older.

![The question on the screen of the other Ruvi](https://raw.githubusercontent.com/Rue0612/ruvi-media/1c5cb94637f8ee43f67160864cab9f023417be43/ruvi-harness/team-of-two-projects/asked.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Open the folders and files of the team | `<CR>` | Ruvi |
| Use these teams | `y` | `teams.accept` |
| Rename, join with another, remove | `r`, `J`, `x` | `teams.rename`, `teams.join`, `teams.remove` |
| Choose the other project | `w` | `teams.with` |
| Add a folder or file | `p` | `teams.add` |
| New team | `n` | `teams.new` |
| Undo, suggest from the code again | `u`, `S` | `teams.undo`, `teams.suggest` |
| Stop choosing a team | `c` | `teams.cancel` |
| In a team: mark, split, send, take out | `<Space>`, `s`, `m`, `x` | `teams.mark`, `teams.split`, `teams.send`, `teams.take_out` |

## Colors

| On screen | Theme key |
| --- | --- |
| Cards and windows | as on the [project's map](project.md#colors) and in [the limits](limits.md#colors) |
| `draft`, `Needs you`, the question while you choose a team | `plugin_warn_fg` |
| Files, folders, `with` and the other project | `plugin_muted_fg` |

## Kinds of box

Cards on a map, a popup window with a list, and a dialog for the last question.

## Idea or terminal

**Keep in any front end:** every change is a draft until one yes for all of them, and what another project shares waits until you look.

**Only because of the terminal:** choosing the other team with `<CR>` on the map, in place of dragging one card onto another.

## Choices

| Decided | Record |
| --- | --- |
| The teams are confirmed on a map of cards | [0044](../decisions/0044-the-screen-that-confirms-teams.md) |
| A team of two projects is two halves | [0153](../decisions/0153-a-team-of-two-projects.md) |

## Not built yet

- A goal with a part for each project, and the team in a folder of its own on the project's map ([0153](../decisions/0153-a-team-of-two-projects.md)).
