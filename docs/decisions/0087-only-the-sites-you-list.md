# 0087. Ruvi opens only the sites you list

Accepted, 2026-12-27. Changes how [0002](./0002-credential-hosts-tls-origination.md) reaches a site, and where the browser answers in [0058](./0058-a-login-only-for-the-agents.md). Follows Ruvi's decision 0073.

**Decision:**
- **`egress_hosts` is now `sites`,** the name Ruvi reads. Ruvi opens the harness to the `sites` of all its agents and to nothing else, and the harness's proxy opens to each agent only its own. The old name is an error that gives the new one.
- **Only you open a site.** The `sites` in a driver's `[driver]` table say what its agent can't work without. They used to be a default. Now an agent without one of them doesn't start, and the message has the line to write.
- **The proxy goes out through Ruvi's filter,** the address in `HTTPS_PROXY`, and only when that is on this computer. It has no other way out, and no fallback. Ruvi looks the names up and refuses private addresses, so the harness no longer does. The proxy still checks each agent's list, adds the API keys and looks for secrets before anything leaves.
- **Only port 443.** An address with `http://` works for a host with a key in `inject`, which the proxy reaches with TLS.
- **Ruvi opens the port of a sign-in,** for minutes, and gives the harness only the path and query of what the browser asked. The harness listens on no port of the computer.
- **An answer passes only with the `state` of the page.** Any page open in the browser can send something to that port. One without that `state`, with another or with two of them is dropped. A page that sends the browser to this computer and has no `state` isn't opened.
- **A site that only the sign-in uses** is asked for when you sign in, or when the login can't be renewed. An agent never reaches it, as before.

**Why:** the harness is a plugin's service, and Ruvi gives that no network. A list that Ruvi checks also holds if the harness itself is broken into.

**Rejected:**
- Keep the driver's sites as a default: a new release of a driver could open a site without you.
- Look names up in the harness too: it has no DNS in its sandbox, and two checks that differ help nobody.
- Leave the `state` to the provider's program alone: it should check it too, but one that doesn't would let another page sign the agents in to somebody else's account.

**Limits:**
- Ruvi reads new sites when it starts the harness. That happens by itself once no agent works, or with `:Harness restart`, which stops the agents at work. A site you remove closes at once.
- In the answer to a sign-in, the program gets a plain `GET` with none of the browser's headers, and what it answers isn't shown: the browser shows a page of Ruvi's.
