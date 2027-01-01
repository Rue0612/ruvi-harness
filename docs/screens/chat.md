# Chat

A conversation with one agent, in its own tab, named `Chat <agent>`. The harness sends typed blocks of plain text and Ruvi draws them ([Ruvi 0032](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0032-harness-chat-blocks-modes-pending.md), [0020](../decisions/0020-chat-blocks-and-pending.md)).

Pictures: Ruvi at `1175f11`, default theme, 100×28 cells, with a scripted test agent. The pictures of the cancelled turn and of the plan that ran out are older. The one of the saved chats is of Ruvi at `069273d`.

## What it is for

To tell an agent what to do, watch it work, and answer what it needs from you. Everything that waits for you stays here until you deal with it.

It opens when you send a first message from the start screen, from `:Harness chat` or `<leader>hc` (the list of saved chats), and from an agent's card on the map.

## Layout

From top to bottom:

| Part | What it shows |
| --- | --- |
| Place line, only for an agent on a map | The way to the agent (`project › team › goal › task`) and the keys to the map and to the next thing that waits. The small map is over the chat, and goes while it would cover text |
| Blocks | The conversation, oldest first, one empty row between blocks. The chat follows new ones until you move |
| Text box | `> ` and what you write, from 1 to 8 rows. Empty: `Message the agent; Enter sends, Ctrl-j adds a line`. Pasted or named images are listed under the text |
| Statusline | The mode (Normal, Insert or Visual), the tab's name, then `Build` or `Plan` and the AI's name. `N pending` at the right end when something waits |

A **panel** has a bar on its left and an empty row above and below. A **plain** block is only indented. The selected block has its own background, `❯` on its first row, and that row in bold. A message marked to reply to has a solid bar (`█`).

## Blocks

| Block | Look | Says | `<CR>` on it |
| --- | --- | --- | --- |
| Your message | panel | The text you sent | nothing |
| Agent's text | `●`, plain | Streams in as it is written | nothing |
| Tool | `∵` | The tool and what it works on, paths from the agent's folder | Opens that file, only if it is inside the agent's folder |
| End of turn | `■`, muted | `<agent> · turn ended`, what it spent, and why it stopped when that was not normal | nothing |
| Review | panel, title in bold | `Review N · k files`, or `Review N · nothing left to apply` when your files changed in the same lines, what to watch, and whether the agent is explaining, or what that cost and how many parts it left out | Opens the review |
| Review ended | panel | What you kept, one line per file, and what happens to your reasons | On reasons not sent yet, says that they go with your next message |
| Question, permission | panel, warning color | What is asked, with its answers below | see [Answering](#4-answering) |
| Notice | muted | A note of the harness, such as `error: …` or `status: …`. A command that finds all places taken says `` status: `cargo test` waits for its turn `` | On a failed turn, takes it off the pending list |
| Warning | warning color | A note not to miss, such as a spending limit and the key that raises it | nothing |
| Agent or plan opened from here | one line: `├─` or `╰─` under the answer, or on its own at the end once it ended | The mark of its state, its name, its part, and the state in words | Opens its chat, or its review when one waits. A plan opens what waits for you there, or its card |
| Image | panel | The file's name, type and size, and `Enter: open in your viewer` | Opens your viewer |

All text is plain: control characters are dropped, and no block can bring its own color. A chat keeps its last 2000 blocks.

## States

### 1. Ready and working

The text box has the keys when the chat opens. `<CR>` sends, the chat jumps to the end, and the agent's text and tool lines arrive in place. Closing the tab stops the turn, but not that of an agent opened from the project's chat. Closing Ruvi doesn't, and the chat shows what happened when you open it again ([0077](../decisions/0077-a-turn-outlives-its-ruvi.md)).

`<Tab>` switches Build and Plan for the next message, not for the turn that runs. In Plan the agent only reads. `<C-a>` changes the AI, and `<C-l>` opens the spending limits.

![The end of a turn, with its review](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/04-review.png)

### 2. A message sent while it works

It waits in the chat, marked `waiting:`, and goes as its own turn when this one finishes. If the turn is cancelled or fails, it is not sent: the chat says so and the text goes back to the box, unless you are writing another ([0027](../decisions/0027-messages-wait-for-the-turn.md)).

![A message waiting for the turn to end](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/07-waiting.png)

![Not sent, because the turn was cancelled](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/09-not-sent.png)

### 3. Reading and marking

`<Esc>` leaves the box. `j` and `k` go from block to block. A block taller than half the chat is walked line by line (`chat_move`). `/` searches as in a file, and `yy` copies the block.

`v` marks a message and `i` writes a reply to the marked ones. The agent is told which ones they are by name, never by quoting them in your words ([0021](../decisions/0021-marked-messages-by-name.md)).

![Two messages marked to reply to](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/05-marked.png)

### 4. Answering

A tool that needs your yes asks in its own block: the tool, the summary and the **whole** input, then `Deny` and `Allow once`. A call too long to show whole is refused without asking ([0019](../decisions/0019-questions-carry-the-whole-call.md), [0026](../decisions/0026-tool-questions-in-the-chat.md)). The block then says what you answered.

No key answers by accident:

- A question never takes the keyboard. Its keys work only while its block is selected and you are not writing.
- It answers only after the whole of it was on the screen for `question_delay`. Before that it says `Read it from the top to answer`.
- A window too narrow for the answers says `Widen the window to answer`.

Then: `y` says yes, an answer's letter picks it (`d` denies), `<CR>` starts choosing (`j` `k` move, `<CR>` picks, `<Esc>` goes back), and a click on an answer picks it. The safe answer is first.

No answer in 5 minutes is a no. You can also answer from [everything that waits](everything-that-waits.md). **An agent of a team is different:** its call waits as long as it takes, and is answered in its chat ([0049](../decisions/0049-a-team-waits-for-your-yes.md)). So does that of an agent opened from the project's chat, which can be [answered there](#the-agents-it-opens) too.

![A question before it was read whole](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/01-question.png)

![The selected question](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/02-selected.png)

![Choosing the answer](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/03-choosing.png)

Other cards use the same block:

| Card | Answers |
| --- | --- |
| `Your <AI> sign-in ended` | `Sign in again`, `Not now`. After signing in, your message goes out by itself ([0060](../decisions/0060-an-ended-sign-in-asks-in-the-chat.md)) |
| `The AI no longer has this conversation` | `Send and go on`, `Not now`. The first tells a new conversation the chat's messages and your rules, and your message goes out by itself ([0138](../decisions/0138-a-lost-conversation-asks-to-go-on.md)) |
| `Your <AI> plan ran out`, or `<AI> has no usage left` | Wait and go on when it renews, try or go on now, pay for extra usage, choose another AI, stop. Which ones show depends on the AI. Paying is never selected at first ([0075](../decisions/0075-a-plan-that-ran-out-asks-once.md)) |
| `<agent> asks for access` | `Write the command`, `Deny`. The first opens a window ([access.md](access.md)) |
| `A command you allowed has changed` | `See the change`, `Deny`. The first opens the same window |
| `One agent is enough`, when the plan needs no team | `One agent, start now`, `Several agents` |

![The AI no longer has the conversation](https://raw.githubusercontent.com/Rue0612/ruvi-media/5ffec16bebbb314da76a228f0e0ae5e36e1c13ee/ruvi-harness/lost-conversation/1-asks.png)

![The plan of the AI ran out](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/11-plan-ran-out.png)

While it waits, the block has no options and says so. Opening it offers `Keep waiting`, `Try again now`, `Choose another AI` and `Stop waiting`; `Esc` keeps waiting.

![Waiting for the plan to renew](https://raw.githubusercontent.com/Rue0612/ruvi-media/8f03fcbd8e11a6db5c8ed04e2209701c4851dfdf/ruvi-harness/stitch-2026-12-29/waiting.png)

![The choices of the opened block](https://raw.githubusercontent.com/Rue0612/ruvi-media/8f03fcbd8e11a6db5c8ed04e2209701c4851dfdf/ruvi-harness/stitch-2026-12-29/choices.png)

### 5. Review

A turn that changed files ends with a review block, and the review opens in tabs behind the chat. The block waits in the pending list until the review ends. When your files already have all that the turn changed, there is no review, and the chat says `Nothing changed: your files already have this work.` ([0145](../decisions/0145-no-review-of-nothing.md)). The review itself is a screen of Ruvi ([review.md](https://github.com/Rue0612/ruvi/blob/main/docs/screens/review.md)).

When it ends, the chat says what you kept. Your reject reasons go ahead of your next message. A rejection never starts a turn by itself.

When the accepted code went to GitHub and a plugin opens its pull request there, its number and address come in a line of their own, some seconds later ([Ruvi 0161](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0161-a-plugin-opens-the-pull-request.md)):

![The number and address of the pull request](https://raw.githubusercontent.com/Rue0612/ruvi-media/eda5a9d54f09558b2e82d3886763fc62c2b6aa99/ruvi/plugin-opens-pull-request/3-chat.png)

When you asked for the pull request itself, the block also says what comes of it: `For a pull request: Ruvi asks you when the tests end`, then `Checked for a pull request: no known secret is in it` under Ruvi's question, or why you have to read the review first. Code that you sent this way is `sent unread`, and not accepted ([0155](../decisions/0155-a-pull-request-before-the-review.md)).

![Code that went out unread](https://raw.githubusercontent.com/Rue0612/ruvi-media/6ddfe1c5856b26197d03b85942f9878b97279f1e/ruvi-harness/direct-pull-request/2-sent.png)

![A secret, so the review has to be read](https://raw.githubusercontent.com/Rue0612/ruvi-media/6ddfe1c5856b26197d03b85942f9878b97279f1e/ruvi-harness/direct-pull-request/3-secret.png)

When the project's newest code changed the same places as the chat's pull request, GitHub can't merge it. Pull that code, then ask the chat to solve it. The new review says so, shows all that the pull request changes in the newest code, and goes to the same pull request:

![A review that solves the pull request](https://raw.githubusercontent.com/Rue0612/ruvi-media/510c67d6d1520aa45e47808bc6605e437d439a20/ruvi-harness/chat-solves-conflict/1-chat.png)

### 6. What waits for you

A question, a permission, an open review, unsent reasons, notes and a failed turn count in `N pending`. `<C-n>` goes to the next one. `p`, `<leader>hp` or a click on the count lists them from every chat; `<CR>` goes to the message, `<C-t>` shows its card on the map ([Ruvi 0052](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0052-the-pending-list-leads-to-the-chat.md)).

![What waits for you](https://raw.githubusercontent.com/Rue0612/ruvi-media/4c6092dc2ea5ec1a51532b71aac4ce3f436de5bb/ruvi-harness/screens-chat/06-pending.png)

### 7. Saved chats

`:Harness chat`, or `<leader>hc`, lists the project's chats in a window titled `Chats`, the last used first: the agent, `running` or how long ago, `to review` when its work waits for you ([0125](../decisions/0125-reviews-wait-after-ruvi-closes.md)), and the first message. `<CR>` goes on with one, also when its agent ended. `d` deletes it, after a question that starts on `Cancel` and that no single letter can confirm ([0024](../decisions/0024-saved-chats.md)).

![The saved chats, two of them with work to review](https://raw.githubusercontent.com/Rue0612/ruvi-media/90751af3af65b4a1f368b2cbfe7ef492a10b5c67/ruvi-harness/reviews-wait/chats-list.png)

### 8. The project's chat

`:Harness` goes to it. It is a chat as the others, named `Project chat`, where you ask about the whole project ([0110](../decisions/0110-one-chat-for-each-project.md)). What differs:

- Its own agent only reads, so there is no `Build` or `Plan`, no review and no permission of its own. The statusline shows only the AI, and the empty box says `Message the project; Enter sends`.
- `<C-a>` chooses the AI of the `Orchestrator`, which answers here.
- `<CR>` on a tool's line opens your own file.
- Nothing shows when the AI's conversation starts again: for you it is one chat.

![The project's chat](https://raw.githubusercontent.com/Rue0612/ruvi-media/b836b6f4461a40950c5ef6416be3affeff930178/ruvi-harness/project-chat/chat.png)

#### The agents it opens

Ask for work, and it opens an agent for each separate thing ([0117](../decisions/0117-the-projects-chat-opens-agents.md)). Each is one line under the answer, and you can go on talking.

![Two agents just opened, each on a line under the answer](https://raw.githubusercontent.com/Rue0612/ruvi-media/174a503a000944c061ef96dac4290f18a969923e/ruvi-harness/agents-from-chat/1-opened.png)

The line says how the agent is doing: `●` `working`, `●` `needs you`, `✓` `review ready` or `finished`, `✗` `failed`, `■` `stopped`. Once it ended, a line at the end of the chat says so too, and stays in the pending list while there is work to review. Selected, it shows its keys: `<CR>` opens the review, or the chat when there is none, and `m` the agent's card on the map.

![One agent finished: its line at the end is selected and shows its keys](https://raw.githubusercontent.com/Rue0612/ruvi-media/174a503a000944c061ef96dac4290f18a969923e/ruvi-harness/agents-from-chat/2-one-finished.png)

![Enter on that line opened the review of its work](https://raw.githubusercontent.com/Rue0612/ruvi-media/174a503a000944c061ef96dac4290f18a969923e/ruvi-harness/agents-from-chat/4-its-review.png)

When an agent needs you, its question comes at the end of this chat, with the agent's name in the title ([0118](../decisions/0118-an-opened-agent-waits-for-your-yes.md)). It works as in [Answering](#4-answering), and `o` opens the agent's chat on the same question. It waits as long as it takes. Once you answer, the agent goes on by itself.

![claude-1 needs a yes for an edit, and the card is selected](https://raw.githubusercontent.com/Rue0612/ruvi-media/ccf37baf909292764d70cc84d83d883673d019d1/ruvi-harness/questions-in-project-chat/1-question.png)

![Allowed once: the card says so, and claude-1 works again](https://raw.githubusercontent.com/Rue0612/ruvi-media/ccf37baf909292764d70cc84d83d883673d019d1/ruvi-harness/questions-in-project-chat/2-goes-on.png)

A request for a command is asked here as well. `w` opens the window where you write it ([access.md](access.md)).

![claude-1 asks for a way to run the tests](https://raw.githubusercontent.com/Rue0612/ruvi-media/ccf37baf909292764d70cc84d83d883673d019d1/ruvi-harness/questions-in-project-chat/3-access.png)

The agent's own chat starts with your message and, as a notice, the part it got.

#### About one goal

`<CR>` on a goal's line in the [project's tab](project.md#2-inside-a-team) opens this chat about that goal ([0130](../decisions/0130-the-projects-chat-about-one-goal.md)). A line over the box names it until you press `<BS>` in the empty box. Each message about a goal keeps the goal's name over its text, also when the chat opens again. For such a message, the AI is told how each task of the goal is doing, and it opens no agents.

![A message about a goal, one about the whole project, and the line over the box](https://raw.githubusercontent.com/Rue0612/ruvi-media/773e73793b7bc1eb31c64ed9758e242028207d6b/ruvi-harness/chat-about-a-goal/chat.png)

![From the goal to the chat, and back to the whole project](https://raw.githubusercontent.com/Rue0612/ruvi-media/773e73793b7bc1eb31c64ed9758e242028207d6b/ruvi-harness/chat-about-a-goal/goal-chat.gif)

#### The plans it proposes

With `teams` on, big work can come back as a plan for a team ([0139](../decisions/0139-the-projects-chat-plans-teams.md)). The plan is one line under the answer, named `plan`, and nothing starts before your yes. It says `needs you`, `working`, `paused`, `finished` or `stopped`. `<CR>` opens what waits for you: the pages of the plan, the stuck task, or the agent that asks. `m` goes to its card on the map, where you start it.

![A plan waits under the answer](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8be9d4499d88e6139d5a266f879f52e76df8958/ruvi-harness/plans-in-project-chat/1-plan.png)

When its agents give up on a task, the chat answers once by itself. A notice says why, and the line of the plan is there again.

![The agents gave up on longest, and the chat proposes another text for it](https://raw.githubusercontent.com/Rue0612/ruvi-media/c8be9d4499d88e6139d5a266f879f52e76df8958/ruvi-harness/plans-in-project-chat/2-woke.png)

`<CR>` on that line asks [what to do with the task](stuck-task.md).

#### The notes it writes

What the AI finds out it can write down, as any agent ([Notes of the agent](#9-notes-of-the-agent)), and a line at the end of the chat counts what waits for you ([0157](../decisions/0157-notes-in-the-projects-chat.md)). This chat never ends, so the line moves to the end when more notes come, and the place where it was says `More notes wait further down`.

![Three notes wait in the line at the end](https://raw.githubusercontent.com/Rue0612/ruvi-media/7dca2505cf7d8fc89935369fc20528163b248b32/ruvi-harness/notes-in-project-chat/1-line-at-the-end.png)

`<CR>` opens all of them as text, in the tab `Notes Project chat`.

![Two notes kept and one left out](https://raw.githubusercontent.com/Rue0612/ruvi-media/7dca2505cf7d8fc89935369fc20528163b248b32/ruvi-harness/notes-in-project-chat/2-as-text.png)

![What came of them, in the place of the line](https://raw.githubusercontent.com/Rue0612/ruvi-media/7dca2505cf7d8fc89935369fc20528163b248b32/ruvi-harness/notes-in-project-chat/3-kept.png)

### 9. Notes of the agent

An agent can write down a place or a command for the next ones. When it did, the turn ends with a line that waits, `2 notes to look at`. `<CR>` opens them as text, in a review of Ruvi that shows a list ([0103](../decisions/0103-memory-is-on-by-default.md)). Each note has its title, its text and the places it is about, which start with `at`. You change them as any text, and the keys of the review keep or leave out each one.

![Two notes wait](https://raw.githubusercontent.com/Rue0612/ruvi-media/94279b93725039265c3d3f852115123f84f1d3ae/ruvi-harness/agent-notes/chat.png)

![The notes as text, one kept and one being changed](https://raw.githubusercontent.com/Rue0612/ruvi-media/94279b93725039265c3d3f852115123f84f1d3ae/ruvi-harness/agent-notes/notes.png)

When you finish, the line says what was kept. A note you left out is deleted. One with no answer, or that you changed into something that can't be checked, waits again with your text, and the line says why.

![What came of them](https://raw.githubusercontent.com/Rue0612/ruvi-media/94279b93725039265c3d3f852115123f84f1d3ae/ruvi-harness/agent-notes/kept.png)

![A changed note that was refused](https://raw.githubusercontent.com/Rue0612/ruvi-media/94279b93725039265c3d3f852115123f84f1d3ae/ruvi-harness/agent-notes/refused.png)

## Actions

In the chat, names are for `[keymaps.chat]`:

| Action | Default key |
| --- | --- |
| `chat.insert` | `i`, `a`, `I`, `A` |
| `chat.next_message`, `chat.prev_message` | `j` `k`, `<Down>` `<Up>` |
| `chat.first_message`, `chat.last_message` | `gg`, `G` (follows new blocks again) |
| `chat.open_message` | `<CR>` |
| `chat.copy_message` | `yy` |
| `chat.mark_message`, `chat.clear_marks` | `v` `V` `<C-v>`, `<Esc>` |
| `chat.pending`, `chat.next_pending` | `p` (`<leader>hp` anywhere), `<C-n>` |
| `chat.map`, `chat.open_map` | `-` (this chat's card), `m` |
| `chat.scroll_down`, `chat.scroll_up` | `<C-e>`, `<C-y>` |
| `chat.half_page_down`, `chat.half_page_up` | `<C-d>`, `<C-u>` |

In the text box these are fixed: `<CR>` sends; `<C-j>` or a modified `<CR>` adds a line; `<Esc>`, `<C-[>` or `<C-c>` leaves; `<Up>` and `<Down>` bring back what you sent; `<C-b>` `<C-e>` go to the ends; `<C-w>` and `<C-u>` delete a word or to the start. `<C-v>` pastes an image (`paste_key` in `[images]`). The harness's keys in the box are in its own config: `switch_mode` (`<Tab>`), `change_model` (`<C-a>`), `change_limit` (`<C-l>`); in the list of chats, `delete_chat` (`d`).

The mouse wheel scrolls. A click selects a message, and on a review or an image also opens it. A click in the box writes there.

Options: `chat_move`, `chat_block_max_height`, `question_delay` and `[images]` in Ruvi; `saved_chats_days` and `explain_reviews` in the harness.

## Colors

The `plugin_*` colors can be set for the harness alone, with a `[plugin.ruvi-harness]` table in the theme (`:help theme` in Ruvi).

| On screen | Theme key |
| --- | --- |
| Panel background, selected block | `transcript_panel_bg`, `transcript_selected_bg` (without them, mixed from `float_bg` and the text color) |
| Bar and marks: your message, image | `plugin_info_fg` |
| Bar, mark, title: review, end of turn's `■` | `plugin_accent_fg` |
| Review ended, tool's `∵` | `plugin_key_fg` |
| Question, permission, warning, marked bar | `plugin_warn_fg` |
| Notices, end of turn's text, hints, placeholder | `plugin_muted_fg` |
| An opened agent: working, needs you | `plugin_info_fg`, `plugin_warn_fg` |
| Finished, failed, stopped and the branches | `plugin_ok_fg`, `plugin_error_fg`, `plugin_muted_fg` |
| `❯`, an answer's key; the answer being chosen | `dialog_key_fg`; `dialog_selected_bg` |
| Search matches | the editor's search colors |
| Text box; its prompt | `float_bg`, `float_fg`; `plugin_accent_fg` |
| `Build`, `Plan` | `plugin_info_fg`, `plugin_warn_fg` |
| `N pending` | `statusline_mode_fg` on `statusline_other_bg` |

## Kinds of box

Cards (questions and reviews), panels for blocks, a text box, notices, a popup window with a list (saved chats), a dialog (deleting one) and the pending list.

## Idea or terminal

**Keep in any front end:**

- The conversation is a list of typed blocks, each one selectable and with its own action. It is not one block of text.
- What needs you waits in place, is counted, and is never a box that opens over your work.
- You can answer only what you could read, and no answer comes from a key you were typing.
- The whole input of a call is shown. Paying and deleting are never the default.
- The agent's text is plain text. Only the front end decides how a block looks.
- Color is never the only sign: tools, turn ends and the selection have their own marks.
- A message you write is never lost: it waits, goes, or comes back to the box.

**Only because of the terminal:**

- Cells: bars, `❯`, `∵` and `■` drawn as characters, and answers that need the window wide enough.
- Modes. Normal, Insert and Visual come from Vim; a graphical version needs focus and selection, and keeps the keys.
- The box has at most 8 rows.
- Images are a card with the file's name, opened in another program. A graphical version can show them in place.

## Choices

| Decided | Record |
| --- | --- |
| A tab, never a side panel or split | [0005](../decisions/0005-v1-agent-chat-tab.md) |
| Typed blocks drawn by Ruvi, modes, pending list | [Ruvi 0032](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0032-harness-chat-blocks-modes-pending.md), [0020](../decisions/0020-chat-blocks-and-pending.md) |
| Questions in the chat, after you stop typing | [Ruvi 0044](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0044-questions-wait-for-typing.md), [Ruvi 0045](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0045-questions-in-the-chat.md), [0026](../decisions/0026-tool-questions-in-the-chat.md) |
| One chat for the project, which only reads and opens agents | [0110](../decisions/0110-one-chat-for-each-project.md), [0117](../decisions/0117-the-projects-chat-opens-agents.md), [Ruvi 0114](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0114-a-chat-shows-tasks-as-lines.md) |
| An agent opened there waits for your yes, with no time limit | [0118](../decisions/0118-an-opened-agent-waits-for-your-yes.md) |
| It plans teams, and answers once when a task of its plan gets stuck | [0139](../decisions/0139-the-projects-chat-plans-teams.md) |
| Messages wait for the turn | [0027](../decisions/0027-messages-wait-for-the-turn.md) |
| Notes open as text, to change before you keep them | [0103](../decisions/0103-memory-is-on-by-default.md) |
| In the project's chat one line counts all notes that wait, and moves to the end | [0157](../decisions/0157-notes-in-the-projects-chat.md) |
| Images | [Ruvi 0060](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0060-images-in-a-plugin-chat.md), [0065](../decisions/0065-images-go-to-the-agent.md) |

Each record lists what was rejected and why.

## Not built yet

- A message sent during a turn can't reach the agent in the middle of it ([0027](../decisions/0027-messages-wait-for-the-turn.md)).
- A Ruvi whose chat is already open doesn't show the turns that another Ruvi starts ([0077](../decisions/0077-a-turn-outlives-its-ruvi.md)).
