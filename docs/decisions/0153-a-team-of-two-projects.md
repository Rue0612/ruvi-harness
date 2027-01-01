# 0153. A team of two projects is two halves

Accepted by Rue, 2027-01-01: the look on 2026-12-31, and how it works on this day. Details item 11 of [0013](./0013-collective.md), written before each project had a service of its own ([0081](./0081-one-service-for-each-project.md)). Built in steps, listed at the end.

**Decision:** a team can work on two projects, such as a plugin and the editor it runs in. Each project has one half of it, and no agent or service sees the other project.

- **Each service owns its half:** the tasks, agents, tokens and reviews. Nobody owns the whole, and no service talks to another. The map puts the halves together.
- **A team names its other project** (`with` in `team/set_areas`): the harness's key of that project, its name and a hash of its path, so two folders of one name are not confused. The project that joins also names the team it joins. You set it, each half in its own Ruvi.
- **The project that provides goes first.** Its agent plans only its own half. For the other project it writes one sentence, the goal there, and names the contracts that this one will use.
- **The other project plans its half itself,** with an agent that sees its code. Nothing there starts from what it is told: once you accepted the first half, its Ruvi shows you the sentence and the signatures, and asks.
- **The new version of the first project gets to the other as it does today:** you merge, and move the version that the other one uses.
- **Each half is reviewed, accepted and merged in its own Ruvi.** The goal is done when both are.
- **A Ruvi that closes takes only its half with it.** Its agents finish their turns, the other half goes on, and what one has to tell waits until both are open.
- **On the map** the team is a folder of its own after the projects ([0144](./0144-open-projects-are-folders-of-one-map.md)). Open, it shows the goal, and under it a part for each project, with its own bar and its agents. What waits there counts in the team, not again in the projects.

**What gets looser:** today nothing that an agent writes in one project reaches an agent of another ([0085](./0085-open-ruvis-tell-each-other.md)). Here a sentence and signatures do. You read all of it before it leaves, with the plan, and again before it is used. It has a limit of size, hidden characters are shown, and a signature has no comments ([0035](./0035-contracts-and-their-stubs.md)). Files, sandboxes, and who approves and answers stay as they are.

**Changes what was accepted before:**

| Before | Now |
| --- | --- |
| One plan names the project of each piece ([design](../collective-design.md)) | Each project has a plan of its own: whoever plans one never saw the code of the other |
| The same agent may do a piece in each project, one after the other (0013) | Never: it would see both |
| Both new versions are tested together (0013) | Not yet, see the limits |
| No service hears what another Ruvi tells (0085) | The sentence and the signatures, after your yes |

**Why:** the wall between projects is what stops an agent that escapes its sandbox from reaching everything you work on. Two halves keep it, and you still see one piece of work.

**Rejected:**
- One service that sees both projects: the wall would be gone, and Ruvi gives a service one project ([Ruvi decision 0069](https://github.com/Rue0612/ruvi/blob/main/docs/decisions/0069-the-sandbox-of-a-plugins-service.md)).
- Two common goals with a link between them: the same underneath, but you would never see the work whole.
- The path of the other project in place of its key: the service doesn't need to know where it is.
- Both halves at once, with a stub of the other's contract: the code that uses it builds against the other project's package, where a stub can't be written.

**Limits:**
- A mistake between the two shows only in the second half, when the first may be merged already. Testing both new versions together needs the code of both in one sandbox, and a decision of its own.
- A team with a goal on the map can't change its other project.
- A project that moves to another folder has another key, and its teams have to be joined again.

**How the two halves are joined:**
- **`w` on a team** ([0044](./0044-the-screen-that-confirms-teams.md)) lists the projects that are open in other Ruvis, and `only <project>` takes the other one away. Like every change there, it counts after `y` and your yes.
- **The open Ruvis tell each other the `with` of each team,** besides its id and name ([0143](./0143-open-ruvis-tell-their-teams.md)). The message's version is 3. What comes in must be a key and an id that the harness gives, else the team has no other project.
- **The other Ruvi lists the team in its pending list** and in what waits for the project (`p`). It never opens by itself, and nothing there is made from it. Opened, it asks on the screen of the teams: a new team, one that is there, or not now. The first two change only the draft.
- **It leaves the list** once a team there, which you confirmed, names it, or when that Ruvi closes. While the service is down or `teams` is off, nothing is offered.
- **No service hears of it** before your yes.

**Steps:**
1. A team keeps its other project. Done.
2. The screen of the teams sets it, and the other Ruvi asks to join. Done, see above. Until the next step this only joins the two teams, and its question says so: each goal stays in one project.
3. The plan has the part for the other project, and the other Ruvi asks to start its half. Not built.
4. The team on the map. Not built.
