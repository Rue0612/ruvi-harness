# 0103. Memory is on by default

Accepted, 2026-12-29. Changes §3 and §8 of the [memory design](../memory-design.md) (Ruvi decision 0027). The rest of it holds.

**Decision:**
- **Memory is on, with a switch for each project.** The design kept notes off until a benchmark showed that they save tokens. The benchmark stays, to show the saving and to tune.
- **Notes hold facts about the code, never conversations.** So they aren't a history of what you did, and they age by decay (§5), not by a number of days.
- **A note has a title,** one line of up to 100 characters. A list can show titles alone, and an agent opens only the notes it needs.
- **A note says which task found it,** because an agent's note is only for that task until it is promoted (§4).
- **A place or a command can reach other tasks,** when you say yes to it. The design let a note pass only with a surprising result, which "the daily limit is counted in `day_spend.rs`" never has. It must name an exact place or a command that worked, never give an overview.
- **A place that the code map already finds is no note.** The daemon checks it, never a model: it searches the map's file and symbol names for the words of the title, without the name of the place itself. When the place is among the first results, the note is refused. What stays is what names don't tell, such as "search is called `picker` here". The map holds symbols of Rust only, so in other files the check sees just file names. It also can't answer who calls what, since many links aren't resolved.
- **The daemon writes a note by itself** when a test that used to pass fails with a change (§5). It goes to other tasks without your yes, because no model wrote it and it names only code that you accepted. An agent can still fake a failure, by making a test fail on purpose. The worst it gets is a wrong note that names two real places, never a text of its own.
- **An agent hears only titles, and only those that fit.** They come before the first message of a conversation, up to 2 KiB, and only when that message names their file or symbol, or half of the words of such a name. The harness compares words, with no model, so a message that says the same thing in other words gets no titles, and the agent has to search. A list of every title would cost tokens in each conversation, mostly for nothing.
- **You read an agent's notes as text.** After a turn, one line in its chat says how many wait, and `<CR>` opens them in a review that shows a list ([Ruvi 0118](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0118-a-review-can-be-a-list-of-texts.md)). You change, keep or leave out each one. One with no answer goes on waiting, and one you leave out is deleted.
- **What you change is checked as if an agent had written it:** no secrets, a command that was seen passing, places that exist. A note that fails says why and goes on waiting, with your text. It still counts as from an agent, confirmed by you, since a model wrote the rest.
- **You see every kept note in one window:** a list of titles, with the text of the selected one below. You can search, change and delete. A change passes the same checks, in the project's files as you saved them, since no agent may be running. The changed note takes the place of the old one, under a new id. Two kinds can only be deleted: one from an agent that broke a rule, which no agent gets, and one that the harness wrote from a test run, since it would no longer say what the run showed.
- **What an agent reads is marked as data,** with where it comes from and how many lines it has, and only when the code it is about is still the same in the agent's files.
- **Limits of a note:** 2 KiB of text and 1 to 8 anchors.

**In the event log:** `note_created` can name the observation it is about and how much of a surprise it was, `observation` has the hashes of the failed tests, `confirmed` is your yes, and a `tombstone` says why. No release has written this format, and a log without the newer fields still reads, so it is still version 1.

**Order of the writes:** the event of a new note goes before its file, and the tombstone of a purge before the deletion. A crash in between leaves an event without a file, which is reported and ignored, or a purge that ends the next time the memory opens.

**The switch** is `memory` in your config: `off_in` lists projects, or folders with projects, and `on = false` is for all. A path there that isn't whole is refused, or the memory would stay on where you turned it off. Off, nothing is written or read, and what was there stays until you delete it. It counts from the next start of the daemon, so a conversation never changes in the middle.

**An agent never waits for its memory.** When it can't be opened or written, the daemon's log says so and the agent works without it.

**Why:** Rue wants every agent to start with what the earlier ones found, without turning anything on.

**Rejected:**
- Off until measured: nobody turns on what they don't know about, and nothing would be measured in real use.
- All kept notes in one text, to edit in place: Rue chose the list of titles.
- A card with a yes for all notes at once: nobody reads them, and a wrong word can't be put right.
- A new note that writes its file first: a crash would leave a file that nothing explains.
