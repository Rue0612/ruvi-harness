# 0002. Credential hosts: the egress proxy re-originates TLS and injects the token

- Status: accepted
- Decided by: Rue, 2026-12-15

## Context
Ruvi ADR `0015` says Zone A agents never hold raw credentials: the Zone B
egress proxy injects API keys on the proxy side. In `v0` the proxy injected
headers only on plain `http://` forward requests, and HTTPS had to go through
`CONNECT`. A `CONNECT` tunnel is opaque TLS between the agent and the
upstream, so the proxy cannot add a header there. Every real LLM API
(`api.anthropic.com` included) is HTTPS-only, so in practice no credential
could reach an agent's provider without handing the agent the token itself.
Injecting on a plain-HTTP upstream would also send the credential across the
network in cleartext.

## Decision
A host with injected headers is a **credential host**
(`EgressPolicy::inject_header`). For such a host:

- The agent sends a plain `http://host/...` forward request to the proxy (for
  Claude Code, a base URL of `http://api.anthropic.com` and a placeholder
  token), and only on the default HTTP port; any other port is denied.
- The proxy, never the agent, opens TLS to `host:443`, verifies the server
  certificate against the bundled Mozilla roots (`webpki-roots`), and fails
  closed with `502` before sending anything when verification fails.
- Each injected header replaces every agent header of the same name, compared
  case-insensitively, so the placeholder never leaves the proxy.
- The allowlist is checked against the port actually dialed (`443`).
- `CONNECT` to a credential host stays an opaque tunnel and carries no
  injected header.

Plain forward requests to other hosts keep their behaviour and never receive
injected headers.

New dependencies (Rue approved `rustls`, 2026-12-15): `rustls` with the `ring`
provider (`Apache-2.0 OR ISC OR MIT`; `ring` is `Apache-2.0 AND ISC`) and
`webpki-roots` (`CDLA-Permissive-2.0`), all in the `deny.toml` allow list.

## Rationale
The token stays in Zone B and never enters the sandbox, which is the point of
ADR `0015`. The agent cannot read it from a file or an environment variable,
and the secret scanner still checks the agent's request before the token is
added. Bundled roots keep static release binaries independent of the host's
certificate store.

## Alternatives rejected
- **Read-only mount of the Claude Code credential file into Zone A:** simpler,
  but the agent can read the token and send it to any allowlisted host.
  Still rejected for API keys; decision `0003` uses it for Claude
  subscriptions, which the harness may not intermediate.
- **Token in an environment variable for the driver:** same exposure as the
  file.
- **`aws-lc-rs` provider (rustls' default, with post-quantum key exchange):**
  its `aws-lc-sys` crate carries the OpenSSL license, which is outside the
  `deny.toml` allow list, and it needs a C and CMake build on every release
  target. `ring` lacks post-quantum key exchange; rustls marks its provider
  deprecated for that reason, so the one call site carries an `expect` with
  this record as the reason.
- **System certificate store (`rustls-native-certs`):** depends on the host
  setup and on platform code; the bundled roots are enough for the few
  credential hosts.
