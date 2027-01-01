# Notes of the project

A window with the notes that the project keeps for its agents ([0103](../decisions/0103-memory-is-on-by-default.md)). The notes that still wait for your answer are in the chat of their agent ([chat.md](chat.md)).

Pictures: Ruvi with a list that shows details, default theme, 100×28 cells, with notes written for the picture.

## What it is for

To read what agents are told about the project, put a note right, and delete one that is wrong. It opens with `t` in the start screen's menu (which counts the notes), or with `:Harness notes` from any tab.

## States

### 1. The list

The newest note first: its title, who wrote it and how long ago. Under the list is the text of the selected one, with its places, and it changes as you move. With no notes, one line says where they come from. A note from the project's chat has `Project chat` as its author.

![The notes of a project](https://raw.githubusercontent.com/Rue0612/ruvi-media/ee07fed1b446d2c0a5c5ce2c23ebd0b5abff0092/ruvi-harness/stopped-agent-notes/list.png)

![Notes from the project's chat](https://raw.githubusercontent.com/Rue0612/ruvi-media/7dca2505cf7d8fc89935369fc20528163b248b32/ruvi-harness/notes-in-project-chat/5-window.png)

### 2. A whole note

`<CR>` shows all of the selected note in the place of the list: its whole title, which the list may cut, who wrote it and when, its text and its places. A long one scrolls. `<BS>` goes back to the list, on that note and with the same search. Every note opens, also one that you can't change.

![A whole note](https://raw.githubusercontent.com/Rue0612/ruvi-media/10a843f5f6d1a116cac819b113e30a551a286d8a/ruvi-harness/whole-note/note.png)

### 3. A note that no agent gets

`not used` stands in the place of its age, and the first line of its text says why: the agent that wrote it broke a rule, such as sending out a secret. You can only delete it. One you never said yes to also says in how many days with work it is deleted by itself ([0154](../decisions/0154-notes-of-a-stopped-agent.md)).

![A note that is not used](https://raw.githubusercontent.com/Rue0612/ruvi-media/ee07fed1b446d2c0a5c5ce2c23ebd0b5abff0092/ruvi-harness/stopped-agent-notes/not-used.png)

### 4. Searching

A field above the list. `<CR>` leaves only the notes that have every word, in the title, the text or the places, in any case. The first line then says what you looked for and how many have it.

![Writing what to look for](https://raw.githubusercontent.com/Rue0612/ruvi-media/45e5eab4eac7548512213ed7efb814a378aa8f16/ruvi-harness/kept-notes/search.png)

![The notes that have the word](https://raw.githubusercontent.com/Rue0612/ruvi-media/45e5eab4eac7548512213ed7efb814a378aa8f16/ruvi-harness/kept-notes/found.png)

### 5. Deleting

A question first, with "Keep it" selected. A deleted note is gone for good.

![The question before a note is deleted](https://raw.githubusercontent.com/Rue0612/ruvi-media/45e5eab4eac7548512213ed7efb814a378aa8f16/ruvi-harness/kept-notes/delete.png)

### 6. Deleting several

`D` asks about the notes from the same chat as the selected one, by their titles, and about those of every agent. It counts them also when a search hides some. "Keep them" is selected. The notes that the harness wrote itself stay. Those of the project's chat are `From the project's chat`.

![The question before several notes are deleted](https://raw.githubusercontent.com/Rue0612/ruvi-media/ee07fed1b446d2c0a5c5ce2c23ebd0b5abff0092/ruvi-harness/stopped-agent-notes/delete-several.png)

### 7. Changing

The window closes and the note opens as text, in the same review as the notes that wait. When the review finishes, the window comes back on that note. Keeping a change sends it to the daemon; leaving a change out, or closing without changes, sends nothing and shows no change notice.

The change passes the checks of an agent's note: no secrets, a command that was seen passing, places that exist in your files as saved. One that fails says why. The note stays as it was, and your text is there when you open it again.

![A note open as text](https://raw.githubusercontent.com/Rue0612/ruvi-media/45e5eab4eac7548512213ed7efb814a378aa8f16/ruvi-harness/kept-notes/edit.png)

A note that the harness wrote from a test run can't be changed, only deleted: it says what the run showed.

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Show all of the selected note | `<CR>` | `read_note` |
| Open the selected note as text | `e` | `edit_note` |
| Delete it, after a question | `d` | `delete_note` |
| Delete those of the same chat, or of all agents, after a question | `D` | `delete_notes` |
| Search | `/` | `find_note` |
| Back to the list, or show all again | `<BS>` | `back` |
| Move; close | `j` `k`; `q`, `<Esc>` | Ruvi |

The keys of the text are Ruvi's review keys, shown at the bottom.

## Colors

By style: `Muted` for who, when and the places, `Warn` for a note that is not used, `Accent` for what you looked for. The rest is Ruvi's window.

## Kinds of box

A popup window with a list and a text below it, a dialog, and a tab with text.

## Idea or terminal

**Keep in any front end:** the title apart from the text, who wrote the note, the words `not used`, and a question before a note is deleted.

**Only because of the terminal:** the text is under the list, because a window has no room beside it.

## Choices

| Decided | Record |
| --- | --- |
| Only you delete a note you kept; several go with one answer | [0154](../decisions/0154-notes-of-a-stopped-agent.md) |
| A list of titles with the text below, and not every note in one text | [0103](../decisions/0103-memory-is-on-by-default.md) |
| Ruvi shows the text of the selected line by itself | [Ruvi 0120](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0120-a-list-shows-more-about-its-line.md) |
