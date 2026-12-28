//! Tests of which values look like credentials.

use super::*;

#[test]
fn passwords_inside_addresses_are_credentials() {
    for value in [
        "postgres://app:sunshine@db.example.com/app",
        "redis://:sunshine@localhost:6379/0",
        "postgres://app:sun/shine@localhost/app",
        "https://example.com/hook?token=abc",
        "Server=db;User=app;Password=sunshine;",
        "https://one.example.com https://app:sunshine@two.example.com",
    ] {
        assert!(looks_like_credential(value), "{value}");
    }
}

#[test]
fn long_random_text_is_a_credential() {
    for value in [
        "3f2504e0-4f89-11d3-9a0c-0305e82c3301",
        "ab12-cd34-ef56-gh78",
        "aBcDeFgHiJkL",
        "abcdefghijklmnopqrstuvwxyz",
        "dGhpcyBpcyBhIHNlY3JldA==",
        "9f86d081884c7d659a2feaa0c55ad015",
        "1234567890123456",
        "https://hooks.example.com/services/T0AB12CD/B0XY98ZW/x7Kq9LmP2vRt",
        "https://9f86d081884c7d65@errors.example.com/42",
    ] {
        assert!(looks_like_credential(value), "{value}");
    }
}

#[test]
fn known_token_formats_are_credentials() {
    let token = ["ghp_", "abcdefghijabcdefghij"].concat();
    assert!(looks_like_credential(&token));
}

/// These appear in ordinary code, where they must not stop the agent.
#[test]
fn ordinary_settings_are_not_credentials() {
    for value in [
        "",
        "3000",
        "true",
        "development",
        "http://localhost:3000",
        "https://api.example.com/v1beta1/users?page=2",
        "ssh://git@github.com/example/project.git",
        "127.0.0.1:5432",
        "ada@example.com",
        "José Álvarez",
        "us-east-1",
        "postgres16-alpine3",
        "gpt-4o-mini",
        "claude-opus-5-6",
        "--max-old-space-size=4096 --max-tokens=100",
        "ruvi=debug,hyper::client=info",
        "/home/ada/projects/myApp/data",
        "MyCompanyProductName",
        "2026-12-23T08:11:11Z",
        "+5511999999999",
        "a long sentence with v1a b2c d3e f4g h5i j6k in it",
    ] {
        assert!(!looks_like_credential(value), "{value}");
    }
}
