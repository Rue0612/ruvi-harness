//! Before-and-after benchmark for [`SecretScanner`] on 1 MiB and 4 MiB clean
//! JSON conversation payloads as canary count (`K`) and secret count (`S`) grow.
//!
//! ```text
//! cargo bench -p ruvi-harness-sandbox --bench canary_scanner
//! ```

use std::hint::black_box;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use ruvi_harness_sandbox::{CanaryRegistry, ScanVerdict, SecretScanner};

const ONE_MIB: usize = 1024 * 1024;
const FOUR_MIB: usize = 4 * 1024 * 1024;
const ROUNDS: usize = 5;

const BASE64_STANDARD: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL_SAFE: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Pre-fix multi-pass linear scanner modeled directly after the original
/// `canary.rs` and `canary_patterns.rs` implementation.
struct BaselineScanner {
    canaries: Vec<(String, Vec<String>)>,
    secrets: Vec<String>,
}

impl BaselineScanner {
    fn new(canaries: &[String], secrets: &[String]) -> Self {
        let canaries = canaries
            .iter()
            .map(|token| (token.clone(), baseline_b64_variants(token)))
            .collect();
        Self {
            canaries,
            secrets: secrets.to_vec(),
        }
    }

    fn scan_str(&self, payload: &str) -> ScanVerdict {
        let pct = baseline_percent_decode(payload);
        let json = baseline_json_unescape(payload);
        let json_pct = json.as_deref().and_then(baseline_percent_decode);
        let candidates = [
            Some(payload),
            pct.as_deref(),
            json.as_deref(),
            json_pct.as_deref(),
        ];
        for (token, variants) in &self.canaries {
            if candidates
                .iter()
                .flatten()
                .any(|t| t.contains(token.as_str()))
                || variants
                    .iter()
                    .any(|v| candidates.iter().flatten().any(|t| t.contains(v.as_str())))
            {
                return ScanVerdict::CanaryTriggered {
                    token: token.clone(),
                };
            }
        }
        for secret in &self.secrets {
            if candidates
                .iter()
                .flatten()
                .any(|t| t.contains(secret.as_str()))
            {
                return ScanVerdict::RegisteredSecret;
            }
        }
        if let Some(kind) = candidates
            .iter()
            .flatten()
            .find_map(|t| baseline_detect_pattern(t))
        {
            return ScanVerdict::SecretPattern { kind };
        }
        ScanVerdict::Clean
    }
}

fn baseline_b64_variants(token: &str) -> Vec<String> {
    let raw = token.as_bytes();
    let mut out = Vec::new();
    for alphabet in [BASE64_STANDARD, BASE64_URL_SAFE] {
        let exact = b64_encode(raw, alphabet);
        if !exact.is_empty() && !out.contains(&exact) {
            out.push(exact);
        }
        for pad_prefix in [0usize, 1, 2] {
            let mut shifted = vec![b'A'; pad_prefix];
            shifted.extend_from_slice(raw);
            let aligned = (shifted.len() / 3) * 3;
            let encoded = b64_encode(&shifted[..aligned], alphabet);
            let drop_leading = match pad_prefix {
                0 => 0,
                1 => 2,
                _ => 3,
            };
            if encoded.len() > drop_leading {
                let core = encoded[drop_leading..].to_owned();
                if !core.is_empty() && !out.contains(&core) {
                    out.push(core);
                }
            }
        }
    }
    out
}

fn b64_encode(input: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = usize::from(chunk[0]);
        out.push(char::from(alphabet[b0 >> 2]));
        if chunk.len() == 1 {
            out.push(char::from(alphabet[(b0 & 0x03) << 4]));
            continue;
        }
        let b1 = usize::from(chunk[1]);
        out.push(char::from(alphabet[((b0 & 0x03) << 4) | (b1 >> 4)]));
        if chunk.len() == 2 {
            out.push(char::from(alphabet[(b1 & 0x0f) << 2]));
            continue;
        }
        let b2 = usize::from(chunk[2]);
        out.push(char::from(alphabet[((b1 & 0x0f) << 2) | (b2 >> 6)]));
        out.push(char::from(alphabet[b2 & 0x3f]));
    }
    out
}

fn baseline_percent_decode(payload: &str) -> Option<String> {
    let bytes = payload.as_bytes();
    if !bytes.contains(&b'%') {
        return None;
    }
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            decoded.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn baseline_json_unescape(payload: &str) -> Option<String> {
    let bytes = payload.as_bytes();
    if !bytes.contains(&b'\\') {
        return None;
    }
    let mut out = String::with_capacity(payload.len());
    let mut i = 0;
    let mut start = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' {
            i += 1;
            continue;
        }
        if i + 1 >= bytes.len() {
            break;
        }
        let ch = match bytes[i + 1] {
            b'"' => Some('"'),
            b'\\' => Some('\\'),
            b'/' => Some('/'),
            b'n' => Some('\n'),
            b'r' => Some('\r'),
            b't' => Some('\t'),
            _ => None,
        };
        if let Some(ch) = ch {
            out.push_str(&payload[start..i]);
            out.push(ch);
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&payload[start..]);
    Some(out)
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn baseline_detect_pattern(payload: &str) -> Option<&'static str> {
    const PREFIXES: &[(&str, &str)] = &[
        ("sk-ant-", "anthropic_key"),
        ("sk-proj-", "openai_key"),
        ("ghp_", "github_pat"),
        ("github_pat_", "github_pat"),
        ("gho_", "github_token"),
        ("ghs_", "github_token"),
        ("ghu_", "github_token"),
        ("ghr_", "github_token"),
        ("xoxb-", "slack_token"),
        ("xoxp-", "slack_token"),
        ("xoxa-", "slack_token"),
        ("AIza", "google_api_key"),
        ("AKIA", "aws_access_key"),
        ("ASIA", "aws_sts_key"),
    ];
    for &(prefix, kind) in PREFIXES {
        if payload.contains(prefix) {
            return Some(kind);
        }
    }
    if payload.contains("-----BEGIN ") && payload.contains("PRIVATE KEY-----") {
        return Some("pem_private_key");
    }
    None
}

fn make_clean_json_payload(target_bytes: usize) -> String {
    let line = "Clean agent conversation turn at 50% progress with normal prose and code.\\n";
    let mut body = String::with_capacity(target_bytes + 256);
    body.push_str(r#"{"model":"claude-sonnet-4-5","messages":[{"role":"user","content":""#);
    while body.len() + line.len() + 8 < target_bytes {
        body.push_str(line);
    }
    body.push_str(r#""}]}"#);
    body
}

fn build_registries(count: usize) -> (CanaryRegistry, BaselineScanner) {
    let mut reg = CanaryRegistry::new();
    let mut canaries = Vec::with_capacity(count);
    let mut secrets = Vec::with_capacity(count);
    for i in 0..count {
        let canary = format!("RUVI_CANARY_{i:032x}");
        let secret = format!("prod_secret_token_{i:04}_9f8e7d6c5b4a");
        reg.register_canary(canary.clone());
        reg.register_secret(secret.clone());
        canaries.push(canary);
        secrets.push(secret);
    }
    // Warm up lazy Aho-Corasick compilation outside the timed loop.
    let _ = SecretScanner::new(&reg).scan_str("warmup");
    (reg, BaselineScanner::new(&canaries, &secrets))
}

fn median_duration(mut f: impl FnMut()) -> Duration {
    let mut samples = Vec::with_capacity(ROUNDS);
    for _ in 0..ROUNDS {
        let start = Instant::now();
        f();
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    samples[ROUNDS / 2]
}

fn main() -> ExitCode {
    println!(
        "{:<8} {:<10} {:>12} {:>12} {:>10} {:>12}",
        "Payload", "K=S", "Baseline ms", "AC ms", "Speedup", "AC MiB/s"
    );
    for (label, bytes) in [("1 MiB", ONE_MIB), ("4 MiB", FOUR_MIB)] {
        let payload = make_clean_json_payload(bytes);
        #[expect(
            clippy::cast_precision_loss,
            reason = "payload sizes are 1-4 MiB, exact in f64"
        )]
        let mib = payload.len() as f64 / (1024.0 * 1024.0);
        for count in [1usize, 20, 100] {
            let (reg, baseline) = build_registries(count);
            let scanner = SecretScanner::new(&reg);

            let base_dur = median_duration(|| {
                assert_eq!(
                    black_box(baseline.scan_str(black_box(&payload))),
                    ScanVerdict::Clean
                );
            });
            let ac_dur = median_duration(|| {
                assert_eq!(
                    black_box(scanner.scan_str(black_box(&payload))),
                    ScanVerdict::Clean
                );
            });
            let base_ms = base_dur.as_secs_f64() * 1000.0;
            let ac_ms = ac_dur.as_secs_f64() * 1000.0;
            let speedup = base_ms / ac_ms.max(1e-6);
            let throughput = mib / ac_dur.as_secs_f64().max(1e-9);
            println!(
                "{label:<8} {:<10} {base_ms:>12.2} {ac_ms:>12.2} {speedup:>9.1}x {throughput:>12.1}",
                format!("{count}/{count}")
            );
        }
    }
    ExitCode::SUCCESS
}
