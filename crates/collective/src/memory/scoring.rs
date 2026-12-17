//! Deterministic, I/O-free scoring for the memory engine: outcome surprise and
//! `FadeMem`-style decay (`docs/memory-design.md` §5).

/// Number of most recent outcomes that define a test's "prediction".
pub const SURPRISE_WINDOW: usize = 32;
/// Minimum surprise, in bits, for an outcome to be promoted to a note.
pub const SURPRISE_PROMOTE_BITS: f64 = 3.0;
/// Surprise, in bits, at which a note starts at full strength.
pub const SURPRISE_FULL_BITS: f64 = 8.0;

/// `FadeMem` starting default (per active day); to be tuned by the benchmark (§8).
pub const DECAY_LAMBDA_BASE: f64 = 0.1;
/// `FadeMem` starting default importance sensitivity; to be tuned by the benchmark (§8).
pub const DECAY_MU: f64 = 1.0;
/// `FadeMem` starting default shape for the long-term layer; to be tuned by the benchmark (§8).
pub const DECAY_BETA_LONG: f64 = 0.8;
/// `FadeMem` starting default shape for the short-term layer; to be tuned by the benchmark (§8).
pub const DECAY_BETA_SHORT: f64 = 1.2;
/// `FadeMem` starting default reinforcement step; to be tuned by the benchmark (§8).
pub const REINFORCE_DELTA: f64 = 0.1;
/// `FadeMem` starting default prune threshold; to be tuned by the benchmark (§8).
pub const PRUNE_EPSILON: f64 = 0.05;

/// Result of one run of a test or check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The run passed.
    Pass,
    /// The run failed.
    Fail,
}

/// Memory layer; selects the decay shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// Slow-decaying layer (`beta < 1`).
    Long,
    /// Fast-decaying layer (`beta > 1`).
    Short,
}

/// Surprise of `outcome` in bits: `-log2(P)` with the Laplace-smoothed
/// `P = (count(outcome) + 1) / (count(all) + 2)` over the last
/// [`SURPRISE_WINDOW`] entries of `history` (oldest first). An empty history
/// yields exactly 1 bit.
#[must_use]
pub fn surprise_bits(history: &[Outcome], outcome: Outcome) -> f64 {
    let start = history.len().saturating_sub(SURPRISE_WINDOW);
    let window = &history[start..];
    let same = window.iter().filter(|&&o| o == outcome).count();
    // Counts are at most `SURPRISE_WINDOW`, so the conversions are exact.
    #[expect(
        clippy::cast_precision_loss,
        reason = "counts are bounded by SURPRISE_WINDOW"
    )]
    let p = (same + 1) as f64 / (window.len() + 2) as f64;
    -p.log2()
}

/// Whether `bits` of surprise is enough to promote an outcome to a note.
#[must_use]
pub fn is_promotable(bits: f64) -> bool {
    bits >= SURPRISE_PROMOTE_BITS
}

/// Initial note strength: `bits / SURPRISE_FULL_BITS` clamped to `[0, 1]`.
/// A NaN input yields 0.
#[must_use]
pub fn initial_strength(bits: f64) -> f64 {
    if bits.is_nan() {
        return 0.0;
    }
    (bits / SURPRISE_FULL_BITS).clamp(0.0, 1.0)
}

/// Strength after `active_days`: `v0 * exp(-lambda * t^beta)` with
/// `lambda = DECAY_LAMBDA_BASE * exp(-DECAY_MU * importance)`.
/// `importance` is clamped to `[0, 1]`; negative or NaN `active_days` count as 0.
#[must_use]
pub fn strength(v0: f64, importance: f64, active_days: f64, layer: Layer) -> f64 {
    let importance = if importance.is_nan() {
        0.0
    } else {
        importance.clamp(0.0, 1.0)
    };
    let days = if active_days.is_nan() {
        0.0
    } else {
        active_days.max(0.0)
    };
    let beta = match layer {
        Layer::Long => DECAY_BETA_LONG,
        Layer::Short => DECAY_BETA_SHORT,
    };
    let lambda = DECAY_LAMBDA_BASE * (-DECAY_MU * importance).exp();
    v0 * (-lambda * days.powf(beta)).exp()
}

/// Reinforcement on access: `v + REINFORCE_DELTA * (1 - v)`. The input is
/// clamped to `[0, 1]`, so the result never exceeds 1.
#[must_use]
pub fn reinforce(v: f64) -> f64 {
    let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    v + REINFORCE_DELTA * (1.0 - v)
}

/// Whether a note with strength `v` should be pruned (`v < PRUNE_EPSILON`).
#[must_use]
pub fn should_prune(v: f64) -> bool {
    v < PRUNE_EPSILON
}

#[cfg(test)]
#[path = "scoring_tests.rs"]
mod tests;
