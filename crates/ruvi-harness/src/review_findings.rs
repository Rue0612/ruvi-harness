//! A problem that an AI found, and what its test showed
//! (`docs/reviewer-design.md` §5), in the words of the map.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat_output::clean;

/// What the AI says may be wrong.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Finding {
    pub node: Option<String>,
    pub path: String,
    pub line: u32,
    pub text: String,
    /// The test that it wrote to show it.
    #[serde(default)]
    pub test: Option<String>,
    /// Which AI says it.
    #[serde(default)]
    pub by: String,
    /// What the harness saw when it ran the test.
    #[serde(skip)]
    pub proof: Option<Proof>,
}

/// What the harness saw when it ran a test.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Proof {
    pub outcome: Outcome,
    /// The line of the test that fails, and what it compared.
    pub failed: Option<String>,
}

/// As the daemon names them, the strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Outcome {
    FailsNow,
    FailsOnNew,
    Unproven,
    NotFromChange,
    Passes,
}

impl Outcome {
    /// What the second line of a box says of it, and its style.
    pub(crate) const fn mark(self) -> (&'static str, &'static str) {
        match self {
            Self::FailsNow => (" · AI: a test fails now", "risk"),
            Self::FailsOnNew => (" · AI: a test fails", "warn"),
            Self::NotFromChange => (" · AI: not from this change", "muted"),
            Self::Unproven | Self::Passes => (" · AI: maybe a problem", "warn"),
        }
    }
}

impl Finding {
    /// Whether both are the same problem, tested or not.
    pub(crate) fn same(&self, other: &Self) -> bool {
        let key = |f: &Self| (f.path.clone(), f.line, f.text.clone(), f.by.clone());
        key(self) == key(other)
    }

    /// Its test, as the daemon takes it.
    pub(crate) fn to_test(&self) -> Value {
        json!({ "path": self.path, "test": self.test })
    }

    pub(crate) fn outcome(&self) -> Outcome {
        let proof = self.proof.as_ref();
        proof.map_or(Outcome::Unproven, |proof| proof.outcome)
    }

    /// As its box says it, with its place when that is `inside` no box.
    pub(crate) fn said(&self, inside: bool) -> String {
        let place = if inside {
            String::new()
        } else {
            format!(" in {}, line {}", self.path, self.line)
        };
        let proven = match self.outcome() {
            Outcome::Unproven | Outcome::Passes => ", not proven",
            _ => "",
        };
        format!("{} found{place}{proven}: {}", self.by, self.text)
    }

    /// What the harness checked of it, for the facts of its box.
    pub(crate) fn fact(&self) -> Option<String> {
        let proof = self.proof.as_ref()?;
        let what = match proof.outcome {
            Outcome::FailsNow => "The AI's test passed before this change and fails now",
            Outcome::FailsOnNew => {
                "The AI's test fails. It can't run on the old code, so only the AI says what is right"
            }
            Outcome::NotFromChange => "The AI's test fails without this change too",
            Outcome::Unproven => {
                "The AI's test proves nothing: it didn't run, build or end the same way twice"
            }
            Outcome::Passes => return None,
        };
        let failed = proof.failed.as_ref();
        let failed = failed.map_or_else(String::new, |line| format!(": {}", clean(line)));
        let judge = match proof.outcome {
            Outcome::FailsNow => " Only you know if that is wrong.",
            _ => "",
        };
        Some(format!("{what}{failed}.{judge}"))
    }
}

/// Puts what the daemon answered about the `tested` problems on them.
pub(crate) fn take_proofs(found: &mut [Finding], tested: &[Finding], answer: &Value) {
    let results = answer["results"].as_array().into_iter().flatten();
    for (finding, result) in tested.iter().zip(results) {
        let same = found.iter_mut().find(|other| other.same(finding));
        if let Some(same) = same {
            same.proof = Proof::deserialize(result).ok();
        }
    }
}
