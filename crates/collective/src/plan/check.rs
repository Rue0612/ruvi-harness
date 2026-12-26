//! What is wrong with a plan. Every problem is found at once, so the planner
//! can fix them in one go.

use std::collections::{BTreeMap, BTreeSet};

use super::{Contract, Item, Piece, Plan};

/// Most pieces of a plan.
pub const MAX_PIECES: usize = 24;
/// Most contracts of a plan.
pub const MAX_CONTRACTS: usize = 24;
/// Most conventions of a plan.
pub const MAX_CONVENTIONS: usize = 10;
/// Most places one piece owns.
pub const MAX_OWNED: usize = 40;
/// Longest name of a piece, a contract or a test, in characters.
pub const MAX_NAME_CHARS: usize = 60;
/// Longest goal or convention, in characters.
pub const MAX_TEXT_CHARS: usize = 400;
/// Longest signature of a contract, in characters.
pub const MAX_SIGNATURE_CHARS: usize = 1000;
/// What a signature may not have: comments, attributes and text values,
/// which could carry a message to the agent that reads it.
const NOT_IN_SIGNATURES: &[&str] = &["//", "/*", "#", "\""];
/// The directory of a crate's integration tests.
const TESTS_DIR: &str = "tests";
/// Files that have only tests, besides those in [`TESTS_DIR`].
const TESTS_SUFFIX: &str = "tests.rs";

/// One thing wrong with a plan. Names are safe to show; free text is never
/// quoted.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// No pieces.
    #[error("the plan has no pieces")]
    Empty,
    /// More of something than a person can review.
    #[error("too many {what}: {count}, and the limit is {limit}")]
    TooMany {
        /// Of what.
        what: &'static str,
        /// How many there are.
        count: usize,
        /// How many there can be.
        limit: usize,
    },
    /// A text that is empty or too long.
    #[error("the {what} must have 1 to {limit} characters")]
    Length {
        /// Which text.
        what: String,
        /// The most it can have.
        limit: usize,
    },
    /// A name with other characters than ASCII letters, digits, `_` and `-`.
    #[error("the name of {what} must have 1 to {MAX_NAME_CHARS} ASCII letters, digits, `_` or `-`")]
    Name {
        /// Whose name, by its place in the plan.
        what: String,
    },
    /// Two pieces or two contracts with one name.
    #[error("two {what} are called `{name}`")]
    SameName {
        /// Pieces or contracts.
        what: &'static str,
        /// The name.
        name: String,
    },
    /// A piece that owns nothing.
    #[error("piece `{0}` owns no code")]
    OwnsNothing(String),
    /// Two pieces that own the same code.
    #[error("pieces `{first}` and `{second}` both own `{item}`")]
    Overlap {
        /// The first piece.
        first: String,
        /// The other one.
        second: String,
        /// What both own.
        item: Item,
    },
    /// A name that nothing in the plan has.
    #[error("piece `{piece}` names {what} `{name}`, which is not in the plan")]
    Unknown {
        /// The piece that names it.
        piece: String,
        /// A piece or a contract.
        what: &'static str,
        /// The name.
        name: String,
    },
    /// A contract that no piece, or more than one, provides.
    #[error("contract `{name}` must be provided by one piece, not {count}")]
    Providers {
        /// The contract.
        name: String,
        /// How many provide it.
        count: usize,
    },
    /// A contract that no other piece needs.
    #[error("no other piece needs contract `{0}`")]
    Unused(String),
    /// A contract outside the code of the piece that provides it.
    #[error("piece `{piece}` provides contract `{name}` but does not own `{item}`")]
    ContractNotOwned {
        /// The piece.
        piece: String,
        /// The contract.
        name: String,
        /// Where the contract is.
        item: Item,
    },
    /// A contract that is a whole file.
    #[error("contract `{0}` must name a function or a type, not a file")]
    ContractNotSymbol(String),
    /// A signature with more than names and types.
    #[error("the signature of contract `{0}` has a comment, an attribute or a text value")]
    Signature(String),
    /// Pieces that wait for each other.
    #[error("these pieces wait for each other: {}", .0.join(" > "))]
    Circle(Vec<String>),
    /// A judging test outside a test file.
    #[error("the test of piece `{0}` must be in a new file in `tests/`, or ending in `tests.rs`")]
    TestPlace(String),
    /// A judging test in code that a piece owns, or in another test's file.
    #[error("the test of piece `{piece}` is in `{item}`, which `{other}` has too")]
    TestShared {
        /// The piece the test judges.
        piece: String,
        /// Where the test is.
        item: Item,
        /// The other piece.
        other: String,
    },
    /// A judging test whose code does not have it.
    #[error("the test code of piece `{piece}` has no `fn {name}`")]
    TestMissing {
        /// The piece.
        piece: String,
        /// The test's name.
        name: String,
    },
}

impl Plan {
    /// Everything wrong with the plan; empty when it can run.
    #[must_use]
    pub fn check(&self) -> Vec<Problem> {
        let mut problems = self.check_sizes();
        // The other checks compare pieces with each other, so only a plan of
        // a normal size gets there.
        if !problems.is_empty() {
            return problems;
        }
        problems.extend(same_names("pieces", self.pieces.iter().map(|p| &p.id)));
        let names = self.contracts.iter().map(|c| &c.name);
        problems.extend(same_names("contracts", names));
        problems.extend(self.check_names());
        problems.extend(self.check_owners());
        problems.extend(self.check_contracts());
        problems.extend(self.check_tests());
        // Only names that exist, each once, make an order.
        if problems.is_empty() {
            problems.extend(self.circle().map(Problem::Circle));
        }
        problems
    }

    fn check_sizes(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        if self.pieces.is_empty() {
            problems.push(Problem::Empty);
        }
        let owned = self.pieces.iter().map(|p| p.owns.len()).max();
        for (what, count, limit) in [
            ("pieces", self.pieces.len(), MAX_PIECES),
            ("contracts", self.contracts.len(), MAX_CONTRACTS),
            ("conventions", self.conventions.len(), MAX_CONVENTIONS),
            ("places in one piece", owned.unwrap_or(0), MAX_OWNED),
        ] {
            if count > limit {
                problems.push(Problem::TooMany { what, count, limit });
            }
        }
        problems.extend(length("plan's goal", &self.goal, MAX_TEXT_CHARS));
        for (convention, at) in self.conventions.iter().zip(1..) {
            let what = format!("convention {at}");
            problems.extend(length(&what, convention, MAX_TEXT_CHARS));
        }
        for (contract, at) in self.contracts.iter().zip(1..) {
            problems.extend(name(&format!("contract {at}"), &contract.name));
            let what = format!("signature of contract {at}");
            problems.extend(length(&what, &contract.signature, MAX_SIGNATURE_CHARS));
        }
        for (piece, at) in self.pieces.iter().zip(1..) {
            problems.extend(name(&format!("piece {at}"), &piece.id));
            problems.extend(name(&format!("the test of piece {at}"), &piece.test.name));
            let what = format!("goal of piece {at}");
            problems.extend(length(&what, &piece.goal, MAX_TEXT_CHARS));
        }
        problems
    }

    /// Names a piece gives that are not in the plan.
    fn check_names(&self) -> Vec<Problem> {
        let pieces: BTreeSet<&String> = self.pieces.iter().map(|p| &p.id).collect();
        let contracts: BTreeSet<&String> = self.contracts.iter().map(|c| &c.name).collect();
        let mut problems = Vec::new();
        for piece in &self.pieces {
            let used = piece.provides.iter().chain(&piece.needs);
            let used = used.map(|name| ("contract", name, &contracts));
            let after = piece.after.iter().map(|name| ("piece", name, &pieces));
            for (what, name, known) in used.chain(after) {
                if !known.contains(name) {
                    problems.push(Problem::Unknown {
                        piece: piece.id.clone(),
                        what,
                        name: name.escape_default().to_string(),
                    });
                }
            }
        }
        problems
    }

    fn check_owners(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for (at, piece) in self.pieces.iter().enumerate() {
            if piece.owns.is_empty() {
                problems.push(Problem::OwnsNothing(piece.id.clone()));
            }
            for other in &self.pieces[at + 1..] {
                problems.extend(shared(piece, other).map(|item| Problem::Overlap {
                    first: piece.id.clone(),
                    second: other.id.clone(),
                    item: item.clone(),
                }));
            }
        }
        problems
    }

    fn check_contracts(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for contract in &self.contracts {
            let name = &contract.name;
            if contract.item.symbol().is_none() {
                problems.push(Problem::ContractNotSymbol(name.clone()));
            }
            let signature = &contract.signature;
            if NOT_IN_SIGNATURES.iter().any(|bad| signature.contains(bad)) {
                problems.push(Problem::Signature(name.clone()));
            }
            let providers: Vec<&Piece> = self.providers(name).collect();
            let [provider] = providers.as_slice() else {
                problems.push(Problem::Providers {
                    name: name.clone(),
                    count: providers.len(),
                });
                continue;
            };
            problems.extend(not_owned(provider, contract));
            let needs = |p: &Piece| p.id != provider.id && p.needs.contains(name);
            if !self.pieces.iter().any(needs) {
                problems.push(Problem::Unused(name.clone()));
            }
        }
        problems
    }

    fn check_tests(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        for (at, piece) in self.pieces.iter().enumerate() {
            let test = &piece.test;
            if !is_test_file(&test.file) {
                problems.push(Problem::TestPlace(piece.id.clone()));
            }
            if !has_fn(&test.code, &test.name) {
                problems.push(Problem::TestMissing {
                    piece: piece.id.clone(),
                    name: test.name.clone(),
                });
            }
            let owns = |p: &&Piece| p.owns.iter().any(|item| item.overlaps(&test.file));
            let same = |p: &&Piece| p.test.file.overlaps(&test.file);
            let other = self.pieces.iter().find(owns);
            if let Some(other) = other.or_else(|| self.pieces[..at].iter().find(same)) {
                problems.push(Problem::TestShared {
                    piece: piece.id.clone(),
                    item: test.file.clone(),
                    other: other.id.clone(),
                });
            }
        }
        problems
    }

    /// The pieces that write contract `name`.
    fn providers<'a>(&'a self, name: &'a String) -> impl Iterator<Item = &'a Piece> {
        self.pieces
            .iter()
            .filter(move |piece| piece.provides.contains(name))
    }

    /// Pieces that wait for each other, the first one again at the end. A
    /// piece's work joins after the pieces it names in `after` and those that
    /// provide what it needs.
    fn circle(&self) -> Option<Vec<String>> {
        let waits: BTreeMap<&String, BTreeSet<&String>> = self
            .pieces
            .iter()
            .map(|piece| {
                let provide = piece.needs.iter().flat_map(|name| self.providers(name));
                let first = piece.after.iter().chain(provide.map(|p| &p.id));
                (&piece.id, first.collect())
            })
            .collect();
        let mut left = waits.clone();
        // Takes away the pieces that wait for none of those left.
        while let Some(ready) = left
            .iter()
            .find(|(_, first)| !first.iter().any(|id| left.contains_key(*id)))
            .map(|(id, _)| *id)
        {
            left.remove(ready);
        }
        // Each piece left waits for another one left, so this walk comes back.
        let mut at = *left.keys().next()?;
        let mut walk: Vec<&String> = Vec::new();
        while !walk.contains(&at) {
            walk.push(at);
            at = left.get(at)?.iter().find(|id| left.contains_key(*id))?;
        }
        let circle = walk.iter().skip_while(|id| **id != at).copied();
        Some(circle.chain([at]).cloned().collect())
    }
}

fn same_names<'a>(
    what: &'static str,
    names: impl Iterator<Item = &'a String>,
) -> impl Iterator<Item = Problem> {
    let mut count: BTreeMap<&String, usize> = BTreeMap::new();
    for name in names {
        *count.entry(name).or_default() += 1;
    }
    let twice = count.into_iter().filter(|(_, count)| *count > 1);
    twice.map(move |(name, _)| Problem::SameName {
        what,
        name: name.clone(),
    })
}

fn length(what: &str, text: &str, limit: usize) -> Option<Problem> {
    let fits = !text.trim().is_empty() && text.chars().count() <= limit;
    (!fits).then(|| Problem::Length {
        what: what.to_owned(),
        limit,
    })
}

fn name(what: &str, name: &str) -> Option<Problem> {
    let known = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
    let fits = (1..=MAX_NAME_CHARS).contains(&name.len()) && name.chars().all(known);
    (!fits).then(|| Problem::Name {
        what: what.to_owned(),
    })
}

/// The code that both pieces own, by its narrowest name.
fn shared<'a>(piece: &'a Piece, other: &'a Piece) -> impl Iterator<Item = &'a Item> {
    piece.owns.iter().flat_map(move |mine| {
        let both = other.owns.iter().filter(move |item| mine.overlaps(item));
        both.map(move |item| if mine.contains(item) { item } else { mine })
    })
}

fn not_owned(provider: &Piece, contract: &Contract) -> Option<Problem> {
    let owned = provider.owns.iter().any(|o| o.contains(&contract.item));
    (!owned).then(|| Problem::ContractNotOwned {
        piece: provider.id.clone(),
        name: contract.name.clone(),
        item: contract.item.clone(),
    })
}

fn is_test_file(item: &Item) -> bool {
    let (dirs, file) = item.path().rsplit_once('/').unwrap_or(("", item.path()));
    item.symbol().is_none()
        && item.is_rust()
        && (dirs.split('/').any(|dir| dir == TESTS_DIR) || file.ends_with(TESTS_SUFFIX))
}

/// Whether `code` has a function called `name`. The run of the test is what
/// proves it; this only catches a wrong name early.
fn has_fn(code: &str, name: &str) -> bool {
    code.split("fn ")
        .skip(1)
        .filter_map(|rest| rest.trim_start().strip_prefix(name))
        .any(|rest| rest.trim_start().starts_with('('))
}
