# The project

The teams, agents and tasks of the project, seen in three ways: a map, a board and a timeline. The harness sends the cards once, and Ruvi draws the three and moves in them ([0128](../decisions/0128-one-tab-for-the-project.md)).

Pictures: Ruvi at `e7c1936a`, 100×28 cells, with a scripted test agent and an invented plan. The first ones have the theme of the project's owner; the last has Ruvi's default one.

## What it is for

To see at a glance who works on what, what needs you, what can start now and what waits for what, and to get to it. It opens with `:Harness project`, `<leader>hm`, `m` in the start screen's menu or `m` in a chat, which goes to the card of its agent ([0133](../decisions/0133-any-chat-goes-to-its-card.md)).

## Layout

| Part | What it shows |
| --- | --- |
| First line | The project. Ruvi adds `▲ N need you` and the names of the views |
| Project card | Label `PROJECT`, double border: its name, how many goals and agents, how many tasks of the plan are done, and how many things need you |
| Team card | A folder labelled `TEAM`: its goals, its tasks, its agents and what needs you |
| `Other tasks` | A folder labelled `PLAN`: the tasks of no team, and the done ones |
| Goal card | Label `GOAL`: its name, how far it is and who works on it |
| Agent card | A bar in the color of its state: the name of its task, or the first message to it; its own name; and `Needs you:`, `Now:` (its last action, or `in line:` and the command that waits for its turn), `Turn started` or `Turn ended` |
| Task card, with nobody on it | A bar in the color of its status: its name, who has it, and `Needs:` or `Then:` |
| Label of a task, a goal or an agent | The number of its task in the plan. `NEW` when it is not in the plan, once there is one |
| Last line | The keys |

A task that an agent or a goal works on has no other card. At most 512 cards; the rest are counted as `N not shown`, and done tasks are the first to go. Projects of another Ruvi are on the map too, and `<CR>` on them says in which Ruvi to answer ([0085](../decisions/0085-open-ruvis-tell-each-other.md)).

## States

### 1. Teams

![The project among its teams and agents](https://raw.githubusercontent.com/Rue0612/ruvi-media/e0ee052a6d7fd40a95f2137c10ddc5eed39da858/ruvi-harness/project-tab-3/teams.png)

### 2. Inside a team

![The tasks and agents of a team](https://raw.githubusercontent.com/Rue0612/ruvi-media/e0ee052a6d7fd40a95f2137c10ddc5eed39da858/ruvi-harness/project-tab-3/team.png)

### 3. The board

A column for each status: `Waits`, `Can start`, `Working`, `Needs you` and `Done`, each in the color of its status. A narrow window has the last ones at the side, counted on the first line. An agent that ended its turn stays in `Working` until its task is done.

![The board](https://raw.githubusercontent.com/Rue0612/ruvi-media/e0ee052a6d7fd40a95f2137c10ddc5eed39da858/ruvi-harness/project-tab-3/board.png)

### 4. The timeline

`Now` has what someone works on and what needs you. `After` has the rest, each task after the ones it needs. When tasks have a version (`stage`), each version is a folder with how much of it is done, and only one is open. `Other` has the rest, and `Decisions` lists those in `docs/decisions`: `<CR>` opens one ([0134](../decisions/0134-a-folder-for-each-version.md)).

![The timeline, with the second version open](https://raw.githubusercontent.com/Rue0612/ruvi-media/973be97a58a8c4ce5794b1c6653b7b84141003d9/ruvi-harness/versions/version.png)

![A version that is done lists its tasks](https://raw.githubusercontent.com/Rue0612/ruvi-media/973be97a58a8c4ce5794b1c6653b7b84141003d9/ruvi-harness/versions/done.png)

![The decisions of the project](https://raw.githubusercontent.com/Rue0612/ruvi-media/9eaa610515df320b0c554ad0d412626e3ae58ed7/ruvi-harness/decisions/decisions.png)

### 5. Copying the tasks of `TASKS.md`

`c` on the project's card, or on any card while the plan is empty, offers the tasks of the project's `TASKS.md` that the plan doesn't have ([0111](../decisions/0111-tasks-from-a-markdown-list.md)). Nothing is added without a yes.

![The question before the copy](https://raw.githubusercontent.com/Rue0612/ruvi-media/2f00baf7ee0a3427eceb61cfc9697f1d58abff41/ruvi-harness/project-plan/question.png)

### 6. Keeping work in the plan

`K` on a card that an agent or a goal works on chooses its task ([0132](../decisions/0132-work-goes-in-the-plan-when-you-keep-it.md)). `NEW` work becomes a new task or one that nobody works on. Work that has a task can take another, or be `NEW` again. Nothing is saved before you choose.

![The window that keeps new work in the plan](https://raw.githubusercontent.com/Rue0612/ruvi-media/39e0f31dbf481db9afa3d74ec12f8cad795109c5/ruvi-harness/keep-in-plan/keep.png)

### 7. Without a plan

![The agents of a project without a plan, in the default theme](https://raw.githubusercontent.com/Rue0612/ruvi-media/e0ee052a6d7fd40a95f2137c10ddc5eed39da858/ruvi-harness/project-tab-3/no-plan.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Move | `h` `j` `k` `l` | Ruvi |
| Next view | `Tab` | Ruvi |
| Next card that needs you | `Ctrl-n` | Ruvi |
| Open the card: the agent's chat, or what is in a folder | `<CR>` | Ruvi |
| Show all the text of a task in the message line | `<CR>` on a task, or its menu | Ruvi |
| The card's menu | `a` | Ruvi |
| New agent | `n` | `new_agent` |
| All the teams, on the project's card | `t` | `all_teams` |
| Everything that waits in the project or team of the card | `p` | `all_waits` |
| Copy the tasks of `TASKS.md`, on the project's card, or on any while the plan is empty | `c` | `copy_tasks` |
| Keep its work in the plan, or change its task | `K` | `keep_task` |
| Change its model, change its limit | `M`, `L` | `map_model`, `map_limit` |
| Tidy the map, put it back | `T`, `U` | `tidy_map`, `untidy_map` |
| Back to the chat you were in | `m` | Ruvi |
| Back or close | `-`, `q` | Ruvi |

The keys of a plan that waits are in [team-plan.md](team-plan.md). The ones of a goal and of a team's task are in the [README](../../README.md). The other keys of the map are in Ruvi's `:help map-cards`.

## Colors

| On screen | Theme key |
| --- | --- |
| Card, selected card, its line and title | `map_node_bg`, `map_selected_bg`, `map_selected_fg` |
| Lines, group names | `map_link_fg`, `map_group_fg` |
| Waits, working, needs you, done | `plugin_muted_fg`, `plugin_info_fg`, `plugin_warn_fg`, `plugin_ok_fg` |
| Can start, a team, and `Other tasks` | `plugin_accent_fg` |
| What needs you, as a whole card (with `map_blocks`) | `map_waiting_bg` |
| Quiet text | `plugin_muted_fg` |

## Kinds of box

Cards (project, teams, goals, agents and tasks), a menu (the card's actions), a dialog (before the copy) and a key line.

## Idea or terminal

**Keep in any front end:** the same cards seen in three ways, one card for each piece of work, the state said in words and in color, and what needs you easy to find.

**Only because of the terminal:** cells, cards cut with `…`, moving with `hjkl`.

## Choices

| Decided | Record |
| --- | --- |
| One tab for teams, board and timeline | [0128](../decisions/0128-one-tab-for-the-project.md) |
| Ruvi draws the map; only the daemon's memory keeps what agents do | [0023](../decisions/0023-map-of-agents.md), [Ruvi 0042](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0042-one-map-two-layouts.md) |
| A map for each level | [0039](../decisions/0039-the-map-of-teams.md) |
| The plan is on your computer, and no agent reads it | [0107](../decisions/0107-the-plan-of-a-project.md) |
| What needs you is a card of its own color | [0126](../decisions/0126-what-needs-you-is-one-card.md) |
| A new card picks its place; a key tidies the map | [0050](../decisions/0050-a-new-card-picks-its-place.md), [0056](../decisions/0056-a-key-tidies-the-map.md) |

## Not built yet

- Keeping a `NEW` card in the plan, and changing a task from here. Until then, the plan changes only with the copy.
- Going from a chat to its card on any view.
- A folder on the timeline for each version.
