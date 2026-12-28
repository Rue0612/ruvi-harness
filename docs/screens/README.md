# Screens

One page per screen of the harness, written so that the same screen can be built again in another front end, such as a graphical one. Today Ruvi's terminal is the only one.

Ruvi draws every screen. The harness sends what goes on it. A page says both, so it can be read alone. The screens of Ruvi itself are in [Ruvi's `docs/screens/`](https://github.com/Rue0612/ruvi/tree/main/docs/screens).

A page doesn't repeat what [`docs/decisions/`](../decisions/README.md) and the [README](../../README.md) say in full. It links to them and keeps what a front end needs.

| Screen | Page |
| --- | --- |
| Chat with an agent | [chat.md](chat.md) |

## What a page holds

1. **What it is for.**
2. **States,** each with a picture of the real screen.
3. **Actions,** by the name used in `config.toml`, with the default key.
4. **Colors,** by theme key. A front end never picks a color of its own.
5. **Idea or terminal.** What any front end must keep, and what only the terminal forces.
6. **Choices:** what was decided, and what was rejected, with links.
7. **Not built yet,** and known gaps.

## Keeping a page current

A pull request that changes a screen updates its page and replaces the pictures that changed. The pictures are in [`ruvi-media`](https://github.com/Rue0612/ruvi-media), like the ones of pull requests, linked by commit, so this repository doesn't grow with them.
