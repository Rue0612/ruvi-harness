# 0078. An agent asks Ruvi's help

Accepted, 2026-12-27

**Decision:**
- **Every agent has a read-only tool of its own, `ruvi_help`,** in Build and in Plan, whatever its AI. It searches the pages of `:help`, the keys in effect and the commands of plugins, or shows part of a page.
- **The help comes from Ruvi,** with `help/topics` and `help/keys` (Ruvi decision 0064). So it is right for the version and the keys the user has. When a page names a key the user changed, the answer says so, and where that action is now.
- **It needs `help-read`.** Without it the plugin asks Ruvi for nothing, the tool says how to allow it, and everything else works as before.
- **The plugin sends the help with each prompt.** The daemon keeps the last one in memory for all agents of the project, never on disk. A prompt sent without the permission makes the daemon forget it.

**Why:** an agent asked about Ruvi could only guess, from other editors or an older Ruvi. Answers are short, so a question costs few tokens, and the pages cost none until asked for.

**Rejected:**
- Putting the help in each prompt's text: about 150 KB, paid for every time.
- Pages shipped with the harness: they could be of another version, and know no key of the user.
- Letting agents run `:help` in Ruvi: they would need control of the editor.
- A search with a model or a new crate: a count of the words asked for finds the right lines.

**Limits:**
- The help is in English, so the agent has to ask in English words.
- A key you change in the middle of a turn is known from your next message on.
- With two Ruvis open in one project, the tool answers with the keys of the one that sent the last message.
- A Ruvi older than 0.3.0 refuses a plugin that asks for `help-read`.
