# TLS test fixtures

Throwaway certificates for `egress_tls_tests.rs`. Only tests read them.

- `tls-test-ca.pem`: self-signed test CA (`CN=ruvi-harness test CA`).
- `tls-test-leaf.pem`, `tls-test-leaf.key.pem`: certificate for `api.anthropic.com` signed by that CA, and its PKCS#8 key.

If they expire, make new ones with OpenSSL (EC P-256, 36500 days).
