# 0095. The daemon tells Ruvi when an agent is at work

Accepted, 2026-12-28.

**Decision:** while an agent takes a turn, the daemon keeps a second connection to `RUVI_SERVICES` open, whose first line is `service/work` (Ruvi's decision 0087). It also opens and closes one when it starts, so that an idle daemon shows as idle. Nothing is read from it.

**Why:** Ruvi's tray icon says which project is at work, and Ruvi can't see into its services. A Ruvi without the icon closes the connection, and nothing else changes.

**Rejected:**
- Ruvi looking at the sandboxes the daemon asks for: an agent's process lives between its turns too.
