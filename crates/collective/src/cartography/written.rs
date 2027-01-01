//! The types written in a file, and what each method is called on, as the
//! parser helper reports them (`docs/cartography-design.md` §4, Whose method).
//!
//! Like [`refs`](super::refs), these are names as written: nothing is looked
//! up here. They come from hostile source code, so
//! [`validate_refs`](super::refs::validate_refs) checks them with the rest.

use serde::{Deserialize, Serialize};

use super::refs::{MAX_PATH_SEGMENTS, MAX_SEGMENT_BYTES};

/// Most written types accepted for one file.
pub const MAX_WRITTEN_PER_FILE: usize = 65_536;
/// Most levels of type arguments kept (`Option<Vec<T>>` has two).
pub const MAX_TYPE_DEPTH: usize = 4;
/// Most type arguments kept at one level.
pub const MAX_TYPE_ARGS: usize = 4;
/// Most steps from a value to the one a method is called on.
pub const MAX_STEPS: usize = 8;

/// The name a slice or an array goes by. No path has it.
pub const SLICE: &str = "[]";
/// The name a tuple goes by. No path has it.
pub const TUPLE: &str = "()";

/// A type as written, references and lifetimes dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WrittenType {
    /// Its path, or [`SLICE`] or [`TUPLE`]. A type parameter goes by its
    /// bound. Empty when the code doesn't say.
    pub path: Vec<String>,
    /// Its type arguments.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<Self>,
}

/// Where the value that a method is called on comes from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Start {
    /// A value of this type.
    Type(WrittenType),
    /// What this function gives, or this constant.
    Item(Vec<String>),
}

/// One step from a value to another.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Its field of this name.
    Field(String),
    /// What its method of this name gives.
    Method(String),
    /// What it holds: `x?`, `x[0]`, `Some(x)`, `for x in …`.
    Inner,
}

/// What a method is called on.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Receiver {
    /// The value it starts at; none when the code doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Start>,
    /// The way from there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
}

/// The type written for a symbol or for one of its fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    /// Index of the symbol in the file's symbol list.
    pub of: u32,
    /// The field, or empty for the symbol itself: what a function gives, the
    /// type of a constant, what an alias stands for, whose an `impl` is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub field: String,
    /// The type.
    pub ty: WrittenType,
}

impl WrittenType {
    /// Whether its names, arguments and levels keep to the limits.
    pub(super) fn fits(&self) -> bool {
        self.fits_within(MAX_TYPE_DEPTH)
    }

    fn fits_within(&self, levels: usize) -> bool {
        path_fits(&self.path)
            && self.args.len() <= MAX_TYPE_ARGS
            && (self.args.is_empty() || levels > 0)
            && self.args.iter().all(|arg| arg.fits_within(levels - 1))
    }
}

impl Receiver {
    /// Whether its names and steps keep to the limits.
    pub(super) fn fits(&self) -> bool {
        let start = match &self.start {
            None => true,
            Some(Start::Type(ty)) => ty.fits(),
            Some(Start::Item(path)) => path_fits(path),
        };
        start
            && self.steps.len() <= MAX_STEPS
            && self.steps.iter().all(|step| match step {
                Step::Field(name) | Step::Method(name) => segment_fits(name),
                Step::Inner => true,
            })
    }
}

impl Written {
    pub(super) fn fits(&self) -> bool {
        self.field.len() <= MAX_SEGMENT_BYTES && self.ty.fits()
    }
}

fn path_fits(path: &[String]) -> bool {
    path.len() <= MAX_PATH_SEGMENTS && path.iter().all(|segment| segment_fits(segment))
}

fn segment_fits(segment: &str) -> bool {
    !segment.is_empty() && segment.len() <= MAX_SEGMENT_BYTES
}
