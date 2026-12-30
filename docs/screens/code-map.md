# Code map

The parts of one program in folders, who uses whom, and what changed since the last look.

Pictures: the default theme, 100×28 cells, in a terminal window frame. The folders by an agent are a scripted answer.

## What it is for

To find your way in the code, and to see what changed in it without reading a list of files. It opens with `:Harness code-map` or `<leader>hC`, on the program with the most changes.

Ruvi draws both views and moves in them; its page is [The parts of a program](https://github.com/Rue0612/ruvi/blob/main/docs/screens/program-parts.md). This page has what the harness puts in them.

## States

![The folders of a program, with a dot on what changed](https://raw.githubusercontent.com/Rue0612/ruvi-media/5255a04fa80fa8b605a4588b2b6806568f266833/ruvi-harness/code-map/folders.png)

![Into a folder, a part and one that it uses, then from above and back](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ac268af74bde1b8c04bccd18c48a2885eb836e1/ruvi-harness/code-map/walk.gif)

![One part, with what it is for and what changed](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ac268af74bde1b8c04bccd18c48a2885eb836e1/ruvi-harness/code-map/one-part.png)

`o` asks how to organize the folders.

![The three ways](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ac268af74bde1b8c04bccd18c48a2885eb836e1/ruvi-harness/code-map/ways.png)

![Another way](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ac268af74bde1b8c04bccd18c48a2885eb836e1/ruvi-harness/code-map/another-way.png)

![While the agent works](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ac268af74bde1b8c04bccd18c48a2885eb836e1/ruvi-harness/code-map/agent-works.png)

What comes out is seen on the map before it counts.

![Suggested folders](https://raw.githubusercontent.com/Rue0612/ruvi-media/8ac268af74bde1b8c04bccd18c48a2885eb836e1/ruvi-harness/code-map/suggested.png)

| State | On screen |
| --- | --- |
| Folders | Each with a dot when a part in it changed. Parts in no folder come after them |
| One part | Beside it, the first sentence of its own comment, then `what changed`: titles of commits, or names of functions when no title fits |
| The first look, or nothing changed | No dots, and no `n` |
| `o` | A window with three ways to organize, and what each costs |
| Another way | The same window with a text field |
| At work | `An agent is reading the parts…`. Closing the window stops it |
| Suggested folders | The map with them, and `9 folders suggested by claude` on the first line. They are kept only with `y` |
| The same folders as before, or a problem | The window says so, over the three ways |

## Actions

| Action | Default key |
| --- | --- |
| Into a folder or a part; on the open part, its file | `<CR>` |
| The next part that changed (`code_map_next`) | `n` |
| Organize the folders (`code_map_organize`) | `o` |
| Keep the suggested folders (`code_map_keep`) | `y` |
| Back to the folders from before (`code_map_back`) | `u` |
| Another program | in the menu, `a` |
| The other view; out; close | `<Tab>`; `-`; `q` |

## Colors

The styles of Ruvi's map cards: `warn` for the dot and `what changed`, `muted` for the name of the program.

## Kinds of box

Cards (folder and part), a menu (the card's actions), a window with a list or a field, and a key line.

## Idea or terminal

**Keep in any front end:** what changed is marked, no model writes about the code, a suggestion is seen on the map before it counts, and what costs tokens says so.

**Only because of the terminal:** a window for the three ways, and a second page for the text field.

## Choices

| Decided | Record |
| --- | --- |
| What a part is, where the folders come from, and what an agent may do | [0115](../decisions/0115-the-code-map-opens-on-what-changed.md) |
| Only links that are sure | [0108](../decisions/0108-a-common-name-proves-no-link.md) |

## Not built yet

- Work that isn't committed, and languages other than Rust.
- Reaching the map from the code or from a review.
- Moving one part to another folder by hand.
