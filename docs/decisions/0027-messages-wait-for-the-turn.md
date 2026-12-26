# 0027. A message sent during a turn waits for it to finish

Accepted, 2026-12-26.

**Decision:**
- A message sent while a turn runs waits in the chat, in the plugin, and goes as its own turn when that one finishes. It keeps the mode and the marks it was sent with.
- A turn that was cancelled or failed, as when its agent is stopped, takes no message after it. Each one that waited is shown as not sent, and its text goes back to the box unless you are writing another. Closing the tab sends nothing more either.
- Delivery in the middle of a turn comes later, after the Collective.

**Why:** the box is empty as soon as a message is sent, so a refused message was lost. Waiting needs no change between Ruvi, the harness and a driver.

**Rejected:**
- Only giving the text back to the box: you would have to watch for the turn to end.
- Delivering in the middle of the turn now: it needs a way into a running turn in the daemon and in every driver.
