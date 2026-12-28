# 0058. The agents have a login of their own

Accepted, 2026-12-26. Changes [0003](./0003-agent-launch-and-login.md).

**Decision:**
- **The harness keeps one login for each agent of the config,** apart from the user's. It is in a private directory under the shared directory ([0081](./0081-one-service-for-each-project.md)), and only the provider's own unmodified program writes it. The harness never reads the login.
- **The driver knows how to sign in.** It has the commands `sign-in status`, `start` and `end`, and a `[driver.sign_in]` table that says which variable names the directory, which file an agent needs and where.
- **Those steps run in a sandbox of their own,** with no project and none of the user's files. They write only the login's directory.
- **The browser answers through the daemon.** The provider sends the browser to a port of the computer. The daemon listens there only while the user signs in, and passes what comes into that sandbox, which shares no network with the computer. Any other port stays closed to it.
- **A new login takes the place of the old one at the end.** The sign-in writes in a directory of its own, and the daemon moves the login over once the user is signed in and no renewal runs. If the daemon ends or crashes first, the next step on that login moves it. A sign-in that fails or is cancelled changes nothing and leaves nothing on disk. Nobody signs out while a sign-in is open.
- **The daemon ends after a renewal that runs,** for up to 30 seconds. A provider may end the old login as soon as it gives the new one.
- **Agents see the login read-only.** The driver renews it before each start and every two minutes while an agent runs.
- **The sites that only the sign-in uses never open to an agent,** even when the user lists them. The driver declares them, and that opens nothing: the user writes them in the agent's table.
- **`home_files` written by the user still wins,** and then the harness keeps no login for that agent.

**Why:** an agent with a read-only login can't renew it, so it stopped working when the login ended. It could also spend the renewal without saving it, which ended the user's own login too.

**Rejected:**
- Sharing the computer's network with the sign-in: it would reach every local program and any site.
- Letting agents write the login: a hostile agent could replace it.
- Mounting only the login's file: a renewal replaces the file, and running agents would keep the old one.
- Sign-in steps for Claude inside the harness: the harness works with any provider through its driver.
