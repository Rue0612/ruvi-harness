# 0111. Tasks from a Markdown list

Accepted, 2026-12-29.

**Decision:** `roadmap/import` offers the tasks of the project's `TASKS.md` for its plan ([0107](./0107-the-plan-of-a-project.md)). It writes nothing: after your yes, `roadmap/write` puts the new text in the plan.
- **What is a task:** an item with a checkbox, or an item or row of a table that begins with a number such as `T8.1`.
- **What is taken from it:** the first part of its text as the name, its number, the heading it is under as the stage, the numbers after "needs", the first decision it links to ([0129](./0129-decisions-beside-the-plan.md)), and whether it is done (a ticked box, or a heading "Done"). There is no owner, since the list doesn't say it.
- **What is already in the plan stays as it is.** The same number is the same task, and so is the same name when one of them has no number. A second import only offers what is new.
- **No item is dropped in silence.** An item with several numbers, or with one that another task has, keeps them in its name.

**Safety:**
- Only the file `TASKS.md` at the top of the project is read, and only when you ask. A link, a pipe, or a file over 256 KiB is refused.
- Its text is only cut into tasks. Nothing in it runs, no model reads it, and no agent can ask for this.
- What comes out passes the same checks as a plan that you write.

**Limits:**
- The rest of a task's text stays in `TASKS.md`. A number says where to find it.
- A task that is done later in `TASKS.md` doesn't change in the plan.
- "Needs" and "Done" are found in English only.

**Rejected:**
- Reading the file at every start: two places would say how far a task is.
- A Markdown library: a list needs a few rules, not a new dependency.
- A model that reads the file: it costs tokens and can invent a task.
