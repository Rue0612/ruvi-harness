# Commands that agents may run

A window with the commands you allowed in this project ([0112](../decisions/0112-you-see-and-remove-what-you-allowed.md)).

Pictures: Ruvi at `c9890e0`, default theme, 100×28 cells, with a scripted test agent.

## What it is for

To see what you allowed, add a command before an agent asks, and take one away. Only you can; an agent can't. It opens with `r` in the start screen's menu (which counts the commands), or with `:Harness commands` from any tab.

## States

### 1. The list

Each command, exactly as it runs, and how long ago you allowed it. Below it is what every agent may run without asking. An empty list says so and hides the `remove` action.

![The commands of a project](https://raw.githubusercontent.com/Rue0612/ruvi-media/ce38df80c0ee456fa45d5a664a15d40419ad27c6/ruvi-harness/stitch-round-2026-12-31/423-commands.png)

### 2. Adding one

The same field and the same rules as when an agent asks ([access.md](access.md)). A command that can't be allowed leaves the window here and says why.

![A command that can't be allowed](https://raw.githubusercontent.com/Rue0612/ruvi-media/70b0e1eadd9459347abb531528ab7b5a01193db8/ruvi-harness/allowed-commands/commands-refused.png)

### 3. Removing one

A caution question first (the command can be added again), with "Keep it" selected by default and no single-key shortcut to confirm. Once you confirm, the line is gone and no agent can run it from then on. What already runs goes on to its end.

![The question before a command is removed](https://raw.githubusercontent.com/Rue0612/ruvi-media/d4a5ddcdf43b42a9372304f825a79af611f8c8af/ruvi-harness/stitch-round-2026-12-31/423-remove-confirm-caution.png)

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Add a command | `a` | `add_command` |
| Remove the selected one, after a question | `d` | `remove_command` |
| Send the command | `<CR>` in the field | Ruvi |
| Go to `Back to the list`, below the field | `<Tab>` | Ruvi |
| Close | `q`, `<Esc>` | Ruvi |

## Colors

By style: `Muted` for what the harness explains and for the ages, `Error` for a command that can't be allowed. The rest is Ruvi's window.

## Kinds of box

A popup window with a list, a page with a field, and a dialog.

## Idea or terminal

**Keep in any front end:** the exact command, the line that says agents and project files can't change the list, and a question before a command is removed.

**Only because of the terminal:** the field has a page of its own.

## Choices

| Decided | Record |
| --- | --- |
| The list is yours, kept outside the project | [0112](../decisions/0112-you-see-and-remove-what-you-allowed.md) |
| What a command can do | [0101](../decisions/0101-commands-you-allow-are-exact.md) |
