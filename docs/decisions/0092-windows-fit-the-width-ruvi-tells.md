# 0092. Windows fit the width Ruvi tells

Accepted, 2026-12-28. Adds to [0091](./0091-a-model-shows-the-exact-one.md).

**Decision:**
- Every window with columns lays out for the width Ruvi tells ([Ruvi 0076](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0076-a-plugin-is-told-the-room-of-its-view.md)), and again when the terminal is resized: spending limits, saved chats, a team's folders and sign-ins, as well as AI models.
- Columns are counted with `unicode-width`, the library Ruvi counts them with. The user approved it.
- What says the least is cut or left out first. A chat's title loses its end and a path its start. An address to copy is split, never cut.
- A Ruvi that tells no width gets the layout as before.

**Why:**
- Ruvi wraps a long line back to the first column, which breaks the columns.
- Counting characters is wrong for wide ones, such as Chinese.

**Rejected:**
- Estimating the width of each character ourselves: titles would be cut too early.
