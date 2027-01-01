# The project

The teams, agents and tasks of the project, seen in three ways: folders, a board and a timeline. The harness sends the cards once, and Ruvi draws the three and moves in them ([0128](../decisions/0128-one-tab-for-the-project.md)).

Pictures: Ruvi at `e7c1936a`, 100×28 cells, with a scripted test agent and an invented plan. The first ones have the theme of the project's owner; the last has Ruvi's default one.

## What it is for

To see at a glance who works on what, what needs you, what can start now and what waits for what, and to get to it. It opens with `:Harness project`, `<leader>hm`, `m` in the start screen's menu or `m` in a chat, which goes to the card of its agent ([0133](../decisions/0133-any-chat-goes-to-its-card.md)).

## Layout

| Part | What it shows |
| --- | --- |
| First line | The project, or how many are open. Ruvi adds `▲ N need you` and the names of the views |
| Project folder | Open, labelled `PROJECT`: its name and how many tasks of the plan are done. Inside are its teams, its agents of no team and `Other tasks` |
| Team folder | Labelled `TEAM`. Closed: its goals, its tasks, its agents and what needs you. Open: a line for each goal over its agents, then `No goal`, `Other tasks` and the plans that wait for your yes |
| `Other tasks` | A folder labelled `PLAN`: the tasks of no team, and the done ones |
| Goal line | Label `GOAL`: its name, how far it is, how many tasks did not start (`next`) and the other teams that work on it. On the board it is a card |
| Agent card | A bar in the color of its state: the name of its task, or the first message to it; its own name; and `Needs you:`, `Now:` (its last action, or `in line:` and the command that waits for its turn), `Turn started` or `Turn ended`. Under a goal, its own name comes first |
| Task card, with nobody on it | A bar in the color of its status: its name, who has it, and `Needs:` or `Then:` |
| Label of a task, a goal or an agent | The number of its task in the plan. `NEW` when it is not in the plan, once there is one |
| Last line | The keys |

A task that an agent or a goal works on has no other card. At most 512 cards; the rest are counted as `N not shown`, and done tasks are the first to go. Other open projects are folders beside this one ([state 8](#8-several-open-projects)).

## States

### 1. Teams

The project is an open folder ([0136](../decisions/0136-the-project-and-its-teams-are-open-folders.md)). A plan of no team that waits for a yes is a line at its end.

![The project as an open folder](https://raw.githubusercontent.com/Rue0612/ruvi-media/54a209567a563b77da8566a35b4169e9f528447f/ruvi-harness/open-folders/project.png)

### 2. Inside a team

`<CR>` on a team opens it, on the first card that needs you. `k` goes up to a goal. `<CR>` there opens the [project's chat about it](chat.md#about-one-goal), and `T` says what each of its tasks does. `-` goes out.

![A team, with its goal over its agents](https://raw.githubusercontent.com/Rue0612/ruvi-media/54a209567a563b77da8566a35b4169e9f528447f/ruvi-harness/open-folders/team.png)

![A goal chosen](https://raw.githubusercontent.com/Rue0612/ruvi-media/773e73793b7bc1eb31c64ed9758e242028207d6b/ruvi-harness/chat-about-a-goal/goal.png)

![What each task of the goal does](https://raw.githubusercontent.com/Rue0612/ruvi-media/54a209567a563b77da8566a35b4169e9f528447f/ruvi-harness/open-folders/tasks.png)

`<CR>` on a goal of the board goes there too.

![From the project to a team, to the board and back](https://raw.githubusercontent.com/Rue0612/ruvi-media/54a209567a563b77da8566a35b4169e9f528447f/ruvi-harness/open-folders/folders.gif)

### 3. The board

A column for each status: `Waits`, `Can start`, `Working`, `Needs you` and `Done`, each in the color of its status. A narrow window has the last ones at the side, counted on the first line. An agent that ended its turn stays in `Working` until its task is done. The last line of a goal has its agents: `●` works, `▲` needs you.

![The board](https://raw.githubusercontent.com/Rue0612/ruvi-media/e0ee052a6d7fd40a95f2137c10ddc5eed39da858/ruvi-harness/project-tab-3/board.png)

![A goal with an agent that needs you and one that works](https://raw.githubusercontent.com/Rue0612/ruvi-media/2da8e10542d8120b752d3090b7c4bb1f9c4ca367/ruvi-harness/stitch-january/marks.png)

### 4. The timeline

`Now` has what someone works on and what needs you. `After` has the rest, each task after the ones it needs. When tasks have a version (`stage`), each version is a folder with how much of it is done, and only one is open. `Other` has the rest, and `Decisions` lists those in `docs/decisions`: `<CR>` opens one ([0134](../decisions/0134-a-folder-for-each-version.md)).

![The timeline, with the second version open](https://raw.githubusercontent.com/Rue0612/ruvi-media/973be97a58a8c4ce5794b1c6653b7b84141003d9/ruvi-harness/versions/version.png)

![A version that is done lists its tasks](https://raw.githubusercontent.com/Rue0612/ruvi-media/973be97a58a8c4ce5794b1c6653b7b84141003d9/ruvi-harness/versions/done.png)

![The decisions of the project](https://raw.githubusercontent.com/Rue0612/ruvi-media/9eaa610515df320b0c554ad0d412626e3ae58ed7/ruvi-harness/decisions/decisions.png)

### 5. Copying the tasks of `TASKS.md`

`c` on the project's folder, or on any card while the plan is empty, offers the tasks of the project's `TASKS.md` that the plan doesn't have ([0111](../decisions/0111-tasks-from-a-markdown-list.md)). Nothing is added without a yes.

![The question before the copy](https://raw.githubusercontent.com/Rue0612/ruvi-media/2f00baf7ee0a3427eceb61cfc9697f1d58abff41/ruvi-harness/project-plan/question.png)

### 6. Keeping work in the plan

`K` on a card that an agent or a goal works on chooses its task ([0132](../decisions/0132-work-goes-in-the-plan-when-you-keep-it.md)). `NEW` work becomes a new task or one that nobody works on. Work that has a task can take another, or be `NEW` again. Nothing is saved before you choose.

![The window that keeps new work in the plan](https://raw.githubusercontent.com/Rue0612/ruvi-media/39e0f31dbf481db9afa3d74ec12f8cad795109c5/ruvi-harness/keep-in-plan/keep.png)

### 7. Without a plan

![The agents of a project without a plan, in the default theme](https://raw.githubusercontent.com/Rue0612/ruvi-media/e0ee052a6d7fd40a95f2137c10ddc5eed39da858/ruvi-harness/project-tab-3/no-plan.png)

### 8. Several open projects

Each project with a Ruvi open is a folder beside this one, which comes first ([0144](../decisions/0144-open-projects-are-folders-of-one-map.md)). `-` goes to the project's folder, `h` and `l` open another one, `j` goes in. A closed one says how many teams it has, or agents, and how many things need you there.

![Three open projects](https://raw.githubusercontent.com/Rue0612/ruvi-media/b8671a30f21aad3d106427caacafe137a343a54f/ruvi-harness/open-projects/own.png)

Its teams, goals and agents show as in its own Ruvi, but only to look at: `<CR>` on what waits says in which Ruvi to answer.

![Another project](https://raw.githubusercontent.com/Rue0612/ruvi-media/b8671a30f21aad3d106427caacafe137a343a54f/ruvi-harness/open-projects/other.png)

![A team of another project, and where to answer](https://raw.githubusercontent.com/Rue0612/ruvi-media/b8671a30f21aad3d106427caacafe137a343a54f/ruvi-harness/open-projects/team.png)

![From this project to another, into a team and back](https://raw.githubusercontent.com/Rue0612/ruvi-media/b8671a30f21aad3d106427caacafe137a343a54f/ruvi-harness/open-projects/tour.gif)

With Ruvi's `map_folders_layout = "side"` the closed ones are in a column.

![The closed projects at the side](https://raw.githubusercontent.com/Rue0612/ruvi-media/b8671a30f21aad3d106427caacafe137a343a54f/ruvi-harness/open-projects/side.png)

A project whose Ruvi closes leaves, and a message says so.

![After the Ruvi of a project closed](https://raw.githubusercontent.com/Rue0612/ruvi-media/b8671a30f21aad3d106427caacafe137a343a54f/ruvi-harness/open-projects/closed.png)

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
| All the teams, on the project's folder | `t` | `all_teams` |
| Everything that waits in the project or team of the card | `p` | `all_waits` |
| Copy the tasks of `TASKS.md`, on the project's folder, or on any card while the plan is empty | `c` | `copy_tasks` |
| Keep its work in the plan, or change its task | `K` | `keep_task` |
| Change its model, change its limit | `M`, `L` | `map_model`, `map_limit` |
| Open the project's chat about a goal ([0130](../decisions/0130-the-projects-chat-about-one-goal.md)) | `<CR>` on its line | Ruvi |
| Read the plan of a goal | `o`, or `<CR>` when it waits for your yes | `goal_plan` |
| What each task of a goal does | `T` | `goal_tasks` |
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
| Every open project is a folder of one map | [0144](../decisions/0144-open-projects-are-folders-of-one-map.md), [Ruvi 0145](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0145-open-folders-stay-side-by-side.md) |
| The project and each team are open folders | [0136](../decisions/0136-the-project-and-its-teams-are-open-folders.md), [Ruvi 0140](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0140-a-map-can-be-an-open-folder.md) |
| The plan is on your computer, and no agent reads it | [0107](../decisions/0107-the-plan-of-a-project.md) |
| What needs you is a card of its own color | [0126](../decisions/0126-what-needs-you-is-one-card.md) |

## Not built yet

- Changing a task from here.
