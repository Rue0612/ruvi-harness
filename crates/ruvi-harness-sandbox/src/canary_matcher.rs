//! Single-pass Aho-Corasick automaton for [`crate::canary::SecretScanner`].
//!
//! Indexes every registered canary token, every precomputed base64 alignment
//! variant, every registered secret, and all 15 fixed credential prefixes (plus
//! the PEM `PRIVATE KEY-----` marker) in one [`AhoCorasick`] matcher so clean
//! scan cost is O(payload length) independent of registry size.

use std::collections::{BTreeMap, BTreeSet, HashMap};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;

use aho_corasick::{AhoCorasick, MatchKind};

use crate::canary::ScanVerdict;
use crate::canary_patterns::{FIXED_PATTERN_RULES, PatternRule};

/// Test-only telemetry counters for verifying deduplicated scanning and lazy
/// decoding without allocating unnecessary copies.
#[cfg(test)]
#[derive(Debug, Default)]
pub(crate) struct ScanStats {
    pub(crate) scan_calls: AtomicUsize,
    pub(crate) scanned_bytes: AtomicUsize,
    pub(crate) percent_decode_allocs: AtomicUsize,
    pub(crate) json_unescape_allocs: AtomicUsize,
}

/// JSON structural characters that can split a secret across JSON tokens.
const JSON_STRUCTURAL_BYTES: &[u8] = b"\":,{}[]";

/// Metadata attached to each unique literal pattern in the automaton.
#[derive(Clone, Copy, Debug, Default)]
struct PatternMeta {
    /// Smallest index into `CompiledMatcher::canaries` matching this literal.
    canary_idx: Option<usize>,
    /// `true` when this literal is a registered secret value.
    is_secret: bool,
    /// Fixed credential prefix/marker rule if this literal is a known prefix.
    pattern_rule: Option<PatternRule>,
}

/// Precompiled single-pass matcher cached inside [`crate::canary::CanaryRegistry`].
#[derive(Debug)]
pub(crate) struct CompiledMatcher {
    ac: AhoCorasick,
    canaries: Vec<String>,
    metas: Vec<PatternMeta>,
    has_structural_secret: bool,
}

impl CompiledMatcher {
    /// Compiles all canaries, base64 canary variants, secrets, and fixed
    /// credential prefixes into one [`AhoCorasick`] automaton.
    pub(crate) fn compile(
        canaries: &BTreeSet<String>,
        encoded_canaries: &BTreeMap<String, Vec<String>>,
        secrets: &BTreeSet<String>,
    ) -> Self {
        let canary_list: Vec<String> = canaries.iter().cloned().collect();
        let mut patterns: Vec<String> = Vec::new();
        let mut metas: Vec<PatternMeta> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();

        for (canary_idx, token) in canary_list.iter().enumerate() {
            let meta = upsert_pattern(&mut patterns, &mut metas, &mut index, token);
            meta.canary_idx = Some(
                meta.canary_idx
                    .map_or(canary_idx, |cur| cur.min(canary_idx)),
            );
            if let Some(variants) = encoded_canaries.get(token) {
                for encoded in variants {
                    if !encoded.is_empty() {
                        let vmeta = upsert_pattern(&mut patterns, &mut metas, &mut index, encoded);
                        vmeta.canary_idx = Some(
                            vmeta
                                .canary_idx
                                .map_or(canary_idx, |cur| cur.min(canary_idx)),
                        );
                    }
                }
            }
        }

        for secret in secrets {
            if !secret.is_empty() {
                upsert_pattern(&mut patterns, &mut metas, &mut index, secret).is_secret = true;
            }
        }

        for &(prefix, rule) in FIXED_PATTERN_RULES {
            upsert_pattern(&mut patterns, &mut metas, &mut index, prefix).pattern_rule = Some(rule);
        }

        let has_structural_secret = secrets
            .iter()
            .chain(canaries.iter())
            .any(|s| contains_json_structural_char(s));

        let ac = AhoCorasick::builder()
            .match_kind(MatchKind::Standard)
            .build(&patterns)
            .expect("fixed and registered literal patterns always build an Aho-Corasick automaton");

        Self {
            ac,
            canaries: canary_list,
            metas,
            has_structural_secret,
        }
    }

    /// `true` when any registered secret or canary contains JSON structural
    /// punctuation (`"`, `:`, `,`, `{`, `}`, `[`, `]`).
    pub(crate) const fn has_structural_secret(&self) -> bool {
        self.has_structural_secret
    }

    /// Scans `text` in a single overlapping pass, preserving exact precedence:
    /// `CanaryTriggered` (lexicographically smallest token) > `RegisteredSecret`
    /// > `SecretPattern` (in `detect_secret_pattern` order).
    pub(crate) fn scan_slice(&self, text: &str) -> ScanVerdict {
        let mut best_canary: Option<usize> = None;
        let mut found_secret = false;
        let mut best_pattern: Option<(u8, &'static str)> = None;
        let mut seen_pem_begin = false;
        let mut seen_pem_end = false;

        for m in self.ac.find_overlapping_iter(text) {
            let meta = self.metas[m.pattern().as_usize()];
            if let Some(idx) = meta.canary_idx {
                let updated = best_canary.map_or(idx, |cur| cur.min(idx));
                best_canary = Some(updated);
                if updated == 0 {
                    // Index 0 is the lexicographically smallest canary; nothing
                    // can outrank it.
                    break;
                }
            }
            if meta.is_secret {
                found_secret = true;
            }
            if best_canary.is_none()
                && !found_secret
                && let Some(rule) = meta.pattern_rule
            {
                match rule {
                    PatternRule::PemBegin => seen_pem_begin = true,
                    PatternRule::PemPrivateKeyEnd => seen_pem_end = true,
                    _ => {
                        let rank = rule.rank();
                        let dominated = best_pattern.is_some_and(|(cur_rank, _)| cur_rank <= rank);
                        if !dominated && rule.matches_suffix_at(text, m.end()) {
                            best_pattern = Some((rank, rule.kind()));
                        }
                    }
                }
            }
        }

        if let Some(idx) = best_canary {
            return ScanVerdict::CanaryTriggered {
                token: self.canaries[idx].clone(),
            };
        }
        if found_secret {
            return ScanVerdict::RegisteredSecret;
        }
        if best_pattern.is_none() && seen_pem_begin && seen_pem_end {
            best_pattern = Some((PatternRule::PemBegin.rank(), PatternRule::PemBegin.kind()));
        }
        match best_pattern {
            Some((_, kind)) => ScanVerdict::SecretPattern { kind },
            None => ScanVerdict::Clean,
        }
    }
}

fn upsert_pattern<'a>(
    patterns: &mut Vec<String>,
    metas: &'a mut Vec<PatternMeta>,
    index: &mut HashMap<String, usize>,
    literal: &str,
) -> &'a mut PatternMeta {
    if let Some(&pos) = index.get(literal) {
        return &mut metas[pos];
    }
    let pos = patterns.len();
    patterns.push(literal.to_owned());
    metas.push(PatternMeta::default());
    index.insert(literal.to_owned(), pos);
    &mut metas[pos]
}

fn contains_json_structural_char(s: &str) -> bool {
    s.as_bytes()
        .iter()
        .any(|b| JSON_STRUCTURAL_BYTES.contains(b))
}
