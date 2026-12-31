# Start screen

A tab named `Harness` with one text box. The harness sends the logo, the line under the box and the menu; Ruvi draws them ([0022](../decisions/0022-start-screen.md)).

Pictures: Ruvi at `1175f11`, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To start an agent by writing what you want, and to reach the harness's other screens. It opens with `<leader>hn` or `:HarnessNew`. `:Harness` opens it only while the project has no chat, for the first message of that chat.

## States

### 1. Writing

The logo, the box, and under its placeholder the mode and the AI. Sending starts a new agent in its own chat, with that text as its first message. If the agent can't start, the text goes back to the box and the reason shows under it.

![The start screen with its text box](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/start.png)

### 2. The menu

`<Esc>` in the box puts the menu in its place. Each line has its letter and, on the right, a real count: agents open, what waits for you, worktrees, chats, [commands](commands.md) you allow, [notes](notes.md) of the agents, money spent.

![The menu of the start screen](https://raw.githubusercontent.com/Rue0612/ruvi-media/8980a0f755eff6431bed7e95a4a989840bc80f34/ruvi-harness/screens-other-2/start-menu.png)

### 3. The project's first message

The same screen, before the project's chat exists ([0110](../decisions/0110-one-chat-for-each-project.md)). Under the box stand `Project chat` and the AI that answers. There is no mode and no other AI to switch to here, and `n` in the menu goes to the screen for a separate agent.

![The start screen for the project's chat](https://raw.githubusercontent.com/Rue0612/ruvi-media/b836b6f4461a40950c5ef6416be3affeff930178/ruvi-harness/project-chat/start.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Send | `<CR>` | Ruvi |
| Build or Plan; next AI; saved chats | `<Tab>`, `<C-a>`, `<C-o>` | `switch_mode`, `switch_agent`, `open_chats` |
| Menu, and back to the box | `<Esc>`, `i` | Ruvi |
| New agent, map, pending | `n`, `m`, `p` | `new_agent`, `map`, `pending` |
| Worktrees, chats, commands, notes, AI models, limits | `w`, `c`, `r`, `t`, `a`, `l` | `worktrees`, `chats`, `commands`, `notes`, `models`, `limits` |
| Notifications, with `teams` on | `o` | `notifications` |
| Move and open a line; close | `j` `k` `<CR>`; `q` | Ruvi |

With a login kept by the harness, the menu has a line for sign-ins too. That screen is changing and has no page yet. `home.animation = false` keeps the logo still.

## Colors

| On screen | Theme key |
| --- | --- |
| Logo | `plugin_brand_fg`, `plugin_brand_dark_fg` |
| Bar of the box: Build, Plan | `plugin_info_fg`, `plugin_warn_fg` |
| Counts and hints | `plugin_muted_fg`, `plugin_info_fg`, `plugin_warn_fg` |
| Menu letters | `plugin_key_fg` |

## Kinds of box

A text box and a menu without a border.

## Idea or terminal

**Keep in any front end:** one box first, everything shown is counted and never guessed, and the text is never lost when an agent can't start.

**Only because of the terminal:** the logo made of block characters, and letters as the way to pick a line.

## Choices

| Decided | Record |
| --- | --- |
| `:Harness` goes to the project's chat; a separate agent has its own command | [0110](../decisions/0110-one-chat-for-each-project.md) |
| A tab with one box; Plan is not remembered | [0022](../decisions/0022-start-screen.md), [Ruvi 0041](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0041-a-home-tab-you-write-in.md) |

## Not built yet

- Nothing known.
