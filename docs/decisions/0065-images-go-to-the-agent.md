# 0065. Images go to the agent as copies

Accepted, 2026-12-27

**Decision:** the user can send images with a message, and sees the ones an agent makes.
- The daemon copies each image the user sends into `.ruvi-images` in the agent's read-only home ([0016](./0016-read-only-agent-home.md)), `0400`, and removes the copies of the message before. `driver/prompt` names them in `images`, only for a driver whose `driver/initialize` says `supportsImages`.
- Only PNG, JPEG, GIF and WebP by content, at most 5 MB each and 8 a message. One bad file refuses the message before anything runs.
- After a turn, the image files its worktree has new or changed (not ignored, not links) get a card in the chat.

**What it changes:** an agent reads those copies and nothing else of yours. The check for secrets going out can't read text inside an image, so a password in a screenshot reaches the model.

**Rejected:**
- Let the agent read the original: it would need a mount of the folder it is in.
- Send the bytes in `driver/prompt`: a line of the protocol holds 4 MiB.
- Cards from the agent's words: a path in a reply can name any file.
