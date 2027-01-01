# 0154. Notes of a stopped agent wait for you, then go

Accepted, 2027-01-01. Fills in §4 of the [memory design](../memory-design.md) (Ruvi decision 0027).

When an agent sends out a secret or a canary, no agent gets its notes any more. This was built already. Here is what happens to them next.

**Decision:**
- **A note you said yes to is deleted only by you.** While it is quarantined it doesn't fade either, which it would do outside the quarantine.
- **A note you never said yes to is deleted after 7 days with work in the project,** if you don't answer. The days count from the first alarm, or from the note when it is newer. A day on which nothing happened in the project doesn't count, so a vacation is no answer. The harness looks when it opens the memory.
- **The window of the notes says so:** how many days with work are left.
- **You can delete several notes with one answer.** `D` in that window asks about the notes from the same chat as the selected one, and about those of every agent. It goes by the chat and not by the agent's name, because names are used again. A yes deletes exactly the notes that the question counted, never one that came later. The harness's own notes stay.
- **The log says why:** a quarantined note goes with the reason `canary`, also when you delete it.

**Changes:**

| The design said | Now |
| --- | --- |
| When you don't answer, every note of that session is purged | Only those you never kept |
| No time was given | 7 days with activity |
| `forget <note, agent or task>` | `d` and `D` in the window of the notes |
| Detaching a repository purges its `agent` and `repo` notes | You do it with `D`, "of all agents" |

**Why:** a false alarm must not delete what you chose to keep. What you never read is worth less, and it is the text of an agent that broke a rule, so it doesn't stay for good.

**Rejected:**
- Delete all of them when you don't answer: an alarm while you are away would take notes you had kept.
- Keep all of them until you answer: text of a hostile agent would stay on the disk because nobody looked.
- Delete when a task lets go of a repository (`task/detach_repo`): tasks do that one by one, and it isn't you saying that you no longer trust the project. Nothing in the harness says that today.
- Take a note out of the quarantine: it would loosen a protection. You can write the fact down again.
- A key in `config.toml` for the 7 days: nobody has asked for another number.

**Limits:**
- A note that waits in an open chat isn't in the window, so `D` doesn't count it. You answer it in its chat.
