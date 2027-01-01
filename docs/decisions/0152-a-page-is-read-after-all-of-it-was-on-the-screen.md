# 0152. A page is read after all of it was on the screen

Accepted, 2027-01-01. Rue chose it. Changes [0045](./0045-reading-and-answering-a-plan.md), where a page counted as read once it opened. Uses Ruvi decision 0154.

**Decision:** a page of a team's plan counts as read only after Ruvi says that all of it was on the screen: every row, the last one for `question_delay`, with nothing over the window.
- **The name of a page is its hash,** so a page whose text changed has to be read again, as before.
- **Ruvi says it with the key that turns the page, or when the window closes.** The map counts again then.
- **It still blocks nothing.** The question before the start says how many pages you did not read, and you can start.

**Why:** a page can be longer than the window, and its end holds the test that judges the task. The question should count a page whose end you never saw.

**Limits:** with a Ruvi that doesn't know it, every page stays "not read". That is the safe side, and changes only what the map and the question say. Opening another plan closes the window without the user, so the page that was open then isn't counted.
