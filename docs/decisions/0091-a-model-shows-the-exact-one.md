# 0091. A model's name shows the exact model behind it

Accepted, 2026-12-28. Adds to [0042](./0042-choosing-the-ai-model.md).

**Decision:**
- A driver may send `resolved_model` with a model: the exact one behind its name, such as `claude-sonnet-5` for `sonnet`. It comes from the agent's program, never from a table of ours.
- The window of AI models shows it. What is chosen and saved stays the name.
- `models.json` keeps them in a map of its own, `resolved`. A file without it is asked again once.
- The window fits the width that Ruvi tells ([Ruvi 0076](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0076-a-plugin-is-told-the-room-of-its-view.md)): what each role is about is cut, then left out, before a model's name.

**Why:**
- `sonnet` and `default` don't say which version runs.
- Services of other projects share `models.json`, and an older one must still read it.

**Rejected:**
- Saving nothing: the window would start the agent's program each time it opens.
- Changing the shape of `seen`: an older service would count the file as damaged and lose your choices.
