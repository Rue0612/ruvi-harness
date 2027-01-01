# 0045. You read and answer a plan on the map

Accepted, 2026-12-26. Follows [0038](./0038-a-plan-waits-as-a-draft.md) and [0039](./0039-the-map-of-teams.md).

**Decision:**
- **`<CR>` on a draft opens its pages in a window:** one for the whole plan, with the rules, the contracts and who waits for whom, and one for each task, with the test that judges it. The plan of a goal that runs has the same pages.
- **All of the text shows.** A long line goes on in the next one, and hidden characters show their code.
- **A page counts as read once it is on the screen** ([0152](./0152-a-page-is-read-after-all-of-it-was-on-the-screen.md): all of it), until its text changes. Only this Ruvi knows it, and forgets it when it closes.
- **Starting asks first,** with "Not yet" selected. The question says how many agents work at once, the token limit and how many pages you did not read. You can still start.
- **"One agent does it all"** drops the plan and tells the agent that wrote it to do the work.
- **What you ask to change goes to that agent as your message in its chat.** The harness adds only which draft to change, and none of the plan's own words.

**Why:**
- A plan is text from an agent that others will follow, so you must be able to see all of it.
- The plugin can't see how far you scrolled, so "read" means "opened", and the question doesn't claim more. Changed by 0152: Ruvi now says it.

**Rejected:**
- No start before every page is read: you would turn the pages without reading them.
- A new model to change the plan: the agent that wrote it already knows the project.
