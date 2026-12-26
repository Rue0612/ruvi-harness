//! The names in a signature that an agent proposes (decision `0043`).
//!
//! Another agent will read the signature, so it may not carry a message: it
//! has a small set of characters, on one line, and only names that exist. A
//! new name can say anything, so it needs the user's yes.

use std::collections::BTreeSet;

use crate::plan::{MAX_SIGNATURE_CHARS, Plan};

/// Characters of a signature besides letters, digits, `_` and spaces. No
/// quotes, `#` or `/`: they start texts, attributes and comments.
const SIGNS: &str = "<>()[]{},:;&'*!=+-?";
/// Longest number, in digits.
const MAX_DIGITS: usize = 10;
/// The words of Rust and of its standard library that any signature may use.
const RUST: &[&str] = &[
    "_",
    "Self",
    "as",
    "async",
    "const",
    "crate",
    "dyn",
    "enum",
    "fn",
    "for",
    "impl",
    "in",
    "mut",
    "pub",
    "ref",
    "self",
    "static",
    "struct",
    "super",
    "trait",
    "type",
    "where",
    "bool",
    "char",
    "f32",
    "f64",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "str",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
    "alloc",
    "borrow",
    "boxed",
    "cell",
    "cmp",
    "collections",
    "core",
    "error",
    "ffi",
    "fmt",
    "hash",
    "io",
    "iter",
    "marker",
    "num",
    "ops",
    "option",
    "path",
    "rc",
    "result",
    "std",
    "string",
    "sync",
    "time",
    "vec",
    "Arc",
    "AsMut",
    "AsRef",
    "BTreeMap",
    "BTreeSet",
    "Box",
    "Cell",
    "Clone",
    "Copy",
    "Cow",
    "Debug",
    "Default",
    "Display",
    "Duration",
    "Eq",
    "Err",
    "Error",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "HashMap",
    "HashSet",
    "Hash",
    "Instant",
    "Into",
    "IntoIterator",
    "Item",
    "Iterator",
    "Mutex",
    "None",
    "Ok",
    "Option",
    "Ord",
    "OsStr",
    "OsString",
    "Output",
    "PartialEq",
    "PartialOrd",
    "Path",
    "PathBuf",
    "PhantomData",
    "Rc",
    "Read",
    "RefCell",
    "Result",
    "RwLock",
    "Send",
    "Sized",
    "Some",
    "String",
    "Sync",
    "SystemTime",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "Vec",
    "VecDeque",
    "Write",
];
/// What comes before the name of something declared.
const DECLARES: &[&str] = &[
    "const", "enum", "fn", "mod", "static", "struct", "trait", "type", "union",
];

/// Why a text can't be the signature of a contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotASignature {
    /// Empty or too long.
    #[error("the signature must have 1 to {MAX_SIGNATURE_CHARS} characters")]
    Length,
    /// Characters that names and types don't have.
    #[error(
        "the signature must have only names and types, in ASCII: no comment, attribute or text"
    )]
    Characters,
    /// A number that is long enough to say something.
    #[error("a number in the signature must have at most {MAX_DIGITS} digits and nothing else")]
    Number,
}

/// A signature an agent wrote, safe to show on one line. Its names still
/// have to be [known](Self::new_names).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature(String);

impl Signature {
    /// Reads what an agent wrote.
    ///
    /// # Errors
    ///
    /// [`NotASignature`] for a text with more than names and types.
    pub fn read(text: &str) -> Result<Self, NotASignature> {
        // Before anything else, so a huge text costs nothing.
        if text.len() > MAX_SIGNATURE_CHARS {
            return Err(NotASignature::Length);
        }
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            return Err(NotASignature::Length);
        }
        if !line
            .chars()
            .all(|c| is_word(c) || c == ' ' || SIGNS.contains(c))
        {
            return Err(NotASignature::Characters);
        }
        let starts_number = |word: &&str| word.starts_with(|c: char| c.is_ascii_digit());
        let number =
            |word: &str| word.len() <= MAX_DIGITS && word.bytes().all(|b| b.is_ascii_digit());
        if !words(&line).filter(starts_number).all(number) {
            return Err(NotASignature::Number);
        }
        Ok(Self(line))
    }

    /// The text, on one line.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Its names that are not among `known` and are no words of Rust.
    #[must_use]
    pub fn new_names(&self, known: &BTreeSet<String>) -> BTreeSet<String> {
        words(&self.0)
            .filter(|word| !word.starts_with(|c: char| c.is_ascii_digit()))
            .filter(|word| !RUST.contains(word) && !known.contains(*word))
            .map(str::to_owned)
            .collect()
    }
}

/// The names in the contracts of `plan`, which the user approved.
#[must_use]
pub fn plan_names(plan: &Plan) -> BTreeSet<String> {
    let texts = plan.contracts.iter().flat_map(|contract| {
        let symbol = contract.item.symbol().unwrap_or_default();
        [contract.signature.as_str(), symbol]
    });
    texts.flat_map(words).map(str::to_owned).collect()
}

/// Takes out of `names` those that `code`, a file of the user, declares.
pub fn drop_declared(names: &mut BTreeSet<String>, code: &str) {
    for line in code.lines() {
        let mut before = "";
        for word in words(line) {
            if DECLARES.contains(&before) {
                names.remove(word);
            }
            before = word;
        }
    }
}

const fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !is_word(c)).filter(|word| !word.is_empty())
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
