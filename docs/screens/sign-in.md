# Sign-in of the agents

A window that says who the agents are signed in as, and signs them in and out ([0058](../decisions/0058-a-login-only-for-the-agents.md)).

Pictures: Ruvi 0.6, default theme, 100×28 cells, with a stand-in for the provider's program, so the account is made up.

## What it is for

To give the agents a login of their own, apart from the one you already use. It opens with `s` in the start screen's menu, with `:Harness sign-in` from any tab, and by itself when you start an agent that isn't signed in. The names of the AI and of its program come from the driver.

When a login ends during a chat, a card asks there instead ([chat.md](chat.md)).

## States

### 1. Nobody is signed in

What the sign-in is for, and that your own one is not touched. The first choice starts it.

![Setting up the agents' login](https://raw.githubusercontent.com/Rue0612/ruvi-media/958c967fe60b579b4313d74cb0a638b460eef42a/ruvi-harness/sign-in-fits/setup.png)

### 2. A site is missing

The program needs a site that `config.toml` doesn't open yet, so the window shows the exact lines to write. Nothing opens a site but your own config ([0087](../decisions/0087-only-the-sites-you-list.md)).

![The lines to write in config.toml](https://raw.githubusercontent.com/Rue0612/ruvi-media/958c967fe60b579b4313d74cb0a638b460eef42a/ruvi-harness/sign-in-fits/missing.png)

### 3. Waiting for the page

The provider's program gets its page ready. `Cancel`, or closing the window, stops it.

![The program gets its page ready](https://raw.githubusercontent.com/Rue0612/ruvi-media/958c967fe60b579b4313d74cb0a638b460eef42a/ruvi-harness/sign-in-fits/nopage.png)

### 4. May the browser open?

Ruvi's own question, every time, with the site and the whole address. "Don't open" is selected.

![Ruvi asks before it opens the page](https://raw.githubusercontent.com/Rue0612/ruvi-media/958c967fe60b579b4313d74cb0a638b460eef42a/ruvi-harness/sign-in-fits/question.png)

### 5. Signing in

The browser has the page, and the window waits. If you said no, it says so and waits for you to open the page or to cancel. If the browser can't open, it says why and shows the address to open yourself, in a window that may fill the screen.

![Waiting for the sign-in in the browser](https://raw.githubusercontent.com/Rue0612/ruvi-media/958c967fe60b579b4313d74cb0a638b460eef42a/ruvi-harness/sign-in-fits/waiting.png)

![The address to open yourself](https://raw.githubusercontent.com/Rue0612/ruvi-media/958c967fe60b579b4313d74cb0a638b460eef42a/ruvi-harness/sign-in-fits/address.png)

### 6. Signed in

The account, its plan, when the login ends and where it is kept. From here you can change the account or sign out.

![The account of the agents](https://raw.githubusercontent.com/Rue0612/ruvi-media/958c967fe60b579b4313d74cb0a638b460eef42a/ruvi-harness/sign-in-fits/account.png)

### 7. Signing out

![Waiting for the program to sign out](https://raw.githubusercontent.com/Rue0612/ruvi-media/958c967fe60b579b4313d74cb0a638b460eef42a/ruvi-harness/sign-in-fits/out.png)

### 8. Several AIs

With more than one AI that keeps a login here, a list comes first: each one and its account, or `not signed in`. `<BS>` and the choice `Back` return to it. With none, it says `No agent keeps a sign-in in the harness.`

What went wrong last is in red above the rest, in the program's own words.

Every page fits whole in a terminal of 28 rows.

## Actions

| Action | Default key | Set in |
| --- | --- | --- |
| Open it from the start screen's menu | `s` | `sign_ins` |
| Take the selected choice | `<CR>` | fixed |
| Back to the list of AIs | `<BS>` | fixed |
| Move; close | `j` `k`; `q`, `<Esc>` | Ruvi |

## Colors

| On screen | Theme key |
| --- | --- |
| Waiting, `not signed in`, a missing site | `plugin_warn_fg` |
| What went wrong | `plugin_error_fg` |
| The lines for `config.toml`, and the address | `plugin_accent_fg` |
| Names of the account's facts, and who keeps the password | `plugin_muted_fg` |

The rest is Ruvi's window.

## Kinds of box

A popup window with choices below a text, and a dialog (Ruvi's question before the browser).

## Idea or terminal

**Keep in any front end:** that this login is only for the agents, who keeps the password, the whole address before the browser opens, and a way to cancel at each step.

**Only because of the terminal:** the address is cut in lines when you have to copy it yourself.

## Choices

| Decided | Record |
| --- | --- |
| The agents have a login of their own, and the provider's program signs in | [0058](../decisions/0058-a-login-only-for-the-agents.md) |
| Ruvi asks before it opens the browser | [Ruvi 0056](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0056-ruvi-opens-the-browser.md) |
| You open each site in `config.toml` | [0087](../decisions/0087-only-the-sites-you-list.md) |
| A login that ended asks in the chat | [0060](../decisions/0060-an-ended-sign-in-asks-in-the-chat.md) |

## Not built yet

- Signing in with a code that you paste, for a browser on another computer.
