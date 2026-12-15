# Test-only TLS fixtures

Throwaway certificates for the egress proxy's TLS re-origination tests
(`egress_tls_tests.rs`). Nothing outside `#[cfg(test)]` reads them.

- `tls-test-ca.pem`: self-signed test CA (`CN=ruvi-harness test CA`).
- `tls-test-leaf.pem` / `tls-test-leaf.key.pem`: server certificate for
  `api.anthropic.com` signed by that CA, with its PKCS#8 private key.

Regenerate with OpenSSL (EC P-256, 36500 days) if they ever expire.
