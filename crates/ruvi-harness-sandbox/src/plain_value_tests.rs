//! Tests of what counts as an everyday value.

use super::*;

/// Addresses, names and numbers appear in ordinary code and prose.
#[test]
fn addresses_names_and_numbers_are_plain() {
    for value in [
        "http://localhost:3000",
        "https://api.example.com/v1/users",
        "localhost",
        "127.0.0.1:5432",
        "ada@example.com",
        "Ada Lovelace",
        "development",
        "us-east-1",
        "postgres16",
        "PRODUCTION",
        "86400",
        "2026-12-23",
        "José Álvarez",
    ] {
        assert!(is_plain_value(value), "{value}");
    }
}

/// Everything else still counts as a credential.
#[test]
fn credentials_are_not_plain() {
    for value in [
        "hunter22-secret-9f3a",
        "ab12-cd34-ef56-gh78",
        "postgres://app:sunshine@db.example.com/app",
        "https://hooks.example.com/services/T0AB12CD/B0XY",
        "https://example.com/?token=abc",
        "3f2504e0-4f89-11d3-9a0c-0305e82c3301",
        "1234567890123456",
        "aBcDeFgHiJkL",
        "abcdefghijklmnopqrstuvwxyz",
        "p@ssw0rd!",
        "correct-horse-battery-staple",
        concat!("sk-ant-", "real-value-998877"),
        "dGhpcyBpcyBhIHNlY3JldA==",
    ] {
        assert!(!is_plain_value(value), "{value}");
    }
}
