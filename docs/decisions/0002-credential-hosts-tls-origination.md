# 0002. The proxy opens TLS and adds the API key

Accepted, 2026-12-15. Decision 0014 checks each request and refuses tunnels to a credential host.

**Decision:** a host with an injected header is a credential host.
- The agent sends plain `http://host/...` to the proxy with a placeholder key, on port 80 only.
- The proxy opens TLS to `host:443` and checks the certificate against Mozilla's roots (`webpki-roots`). If that fails, it answers `502` and sends nothing.
- The real header replaces every header of the same name, in any case.
- The allowlist checks the port really used, 443.
- Other hosts get no header, and the proxy can't read what is encrypted to them.
- New crates: `rustls` with `ring`, and `webpki-roots`.

**Why:** LLM APIs are HTTPS only, and a proxy can't add a header inside a `CONNECT` tunnel. This way the key never enters the sandbox, and the secret scanner still checks the request. Bundled roots work the same on every system.

**Rejected:**
- Mount the login file in Zone A: the agent could send the token to any allowed host. Decision 0003 uses it for subscriptions only.
- Key in an environment variable: same problem.
- `aws-lc-rs`: its OpenSSL license isn't allowed, and it needs C and CMake. `ring` has no post-quantum key exchange, so rustls calls it deprecated; one `expect` says so in the code.
- System certificates (`rustls-native-certs`): they depend on the machine.
