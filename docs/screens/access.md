# An agent asks for a command

An agent needs a command that no tool gives it. It says why, and you write the command ([0102](../decisions/0102-an-agent-asks-for-a-command.md)).

Pictures: Ruvi at `c9890e0`, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To let an agent run one more thing without letting it choose what.

## States

### 1. The card in the chat

It says who asks and quotes the reason, under a line that says who wrote it. The approve key does nothing here, since there is nothing to approve yet.

![The card, with the agent's reason](https://raw.githubusercontent.com/Rue0612/ruvi-media/30b83a8140a9e00316165d01d38911d5c28f3e49/ruvi-harness/request-access/1-card.png)

### 2. Writing the command

A window with the reason and an empty field. Nothing the agent wrote gets to the field. A command that can't be allowed, such as one with a `|`, leaves the window here and says why.

![Writing the command](https://raw.githubusercontent.com/Rue0612/ruvi-media/30b83a8140a9e00316165d01d38911d5c28f3e49/ruvi-harness/request-access/2-write.png)

### 3. Allowing it

The exact command alone. `Only this time` is selected at first. When a file it names isn't the same in your project, the window shows what differs, as in state 5, and nothing is chosen for you.

### 4. After it

The card says what you allowed. In a chat the agent hears of it with your next message. In a team, or when the project's chat opened it, it goes on by itself. A no is never told.

![The agent ran it](https://raw.githubusercontent.com/Rue0612/ruvi-media/30b83a8140a9e00316165d01d38911d5c28f3e49/ruvi-harness/request-access/5-ran.png)

### 5. A command you allowed has changed

`Always` stops when a file that the command names changes. The agent hears that it doesn't run, and a card asks you.

![The card](https://raw.githubusercontent.com/Rue0612/ruvi-media/70b0e1eadd9459347abb531528ab7b5a01193db8/ruvi-harness/allowed-commands/changed-card.png)

The window opens on the change: removed lines, added lines, and three lines around them. Nothing is cut. A change too long to read here can't be allowed. `Only this time` runs it once and leaves the list as it was. `Always` keeps the new file.

![What changed in the script](https://raw.githubusercontent.com/Rue0612/ruvi-media/70b0e1eadd9459347abb531528ab7b5a01193db8/ruvi-harness/allowed-commands/changed-window.png)

## Actions

| Where | Action | Key |
| --- | --- | --- |
| Card | Write the command | `w` |
| Card of a changed command | See the change | `s` |
| Card | Deny | `d` |
| Window | Send the command | `<CR>` in the field |
| Window | Go to `Deny`, below the field | `<Tab>` |
| Window | Only this time, always in this project, deny | `1`, `2`, `d` |
| Window | Back to the card, which still waits | `<Esc>` |

The request is also in the [pending list](pending.md), as `permission`, and the agent's card on the [map](agents-map.md) says `Needs you`.

## Colors

The [chat's](chat.md) for the card. In the window, by style: `Muted` for what the harness explains, `Accent` for the command, `Warn` for a file that differs, `Ok` and `Error` for its added and removed lines, `Error` for a command that can't be allowed.

## Kinds of box

A card in the chat, then a window.

## Idea or terminal

**Keep in any front end:** the reason is marked as the agent's words. The command is written by you, and seen alone before the yes. A key pressed on one page never chooses on the next.

**Only because of the terminal:** the window over the chat. A front end with text fields in its cards can do all of it there.

## Choices

| Decided | Record |
| --- | --- |
| The agent never suggests the command | [0102](../decisions/0102-an-agent-asks-for-a-command.md) |
| A changed file stops it and shows the change; what you allowed is in [a list](commands.md) | [0112](../decisions/0112-you-see-and-remove-what-you-allowed.md) |
| What a command can do | [0101](../decisions/0101-commands-you-allow-are-exact.md) |
