//! Cohorts and path-based risk (`docs/walkthrough-design.md` §3).

use collective::cartography::symbol::{QUALNAME_SEPARATOR, SymbolKind};

/// Path segments that mark presentation code.
pub const UI_PATH_SEGMENTS: &[&str] = &[
    "ui", "tui", "gui", "view", "views", "render", "theme", "keymap", "widgets",
];
/// Path segments that hold tests, benchmarks or documentation.
const TEST_DOC_SEGMENTS: &[&str] = &["tests", "benches", "docs"];
/// File name suffix of a sibling test module.
const TEST_FILE_SUFFIX: &str = "_tests.rs";
/// Qualname segment of an inline test module.
const TEST_QUALNAME_SEGMENT: &str = "tests";
/// Extensions of documentation files.
const DOC_EXTENSIONS: &[&str] = &["md"];
/// Extensions of manifests and data contracts.
const CONTRACT_EXTENSIONS: &[&str] = &["toml", "json", "yaml", "yml"];
/// Files that change dependencies, builds or CI.
const RISK_FILE_NAMES: &[&str] = &["Cargo.toml", "Cargo.lock", "deny.toml", "build.rs"];
/// Directory whose files are CI workflows.
const RISK_DIR_PREFIX: &str = ".github/workflows/";

/// The review zones, in the order a reader goes through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cohort {
    /// Types and constants.
    Data,
    /// Functions, methods, modules and macros.
    Core,
    /// Traits, trait impls, manifests.
    Api,
    /// Presentation code.
    Ui,
    /// Tests and documentation.
    TestsDocs,
}

impl Cohort {
    /// The flow `group` label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Data => "Data / Types",
            Self::Core => "Core Logic",
            Self::Api => "API / Contracts",
            Self::Ui => "UI / Presentation",
            Self::TestsDocs => "Tests & Docs",
        }
    }
}

fn segments(path: &str) -> impl Iterator<Item = &str> {
    path.split('/')
}

fn extension(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    name.rsplit_once('.').map(|(_, ext)| ext)
}

fn is_test_or_doc_path(path: &str) -> bool {
    segments(path).any(|s| TEST_DOC_SEGMENTS.contains(&s))
        || path.ends_with(TEST_FILE_SUFFIX)
        || extension(path).is_some_and(|e| DOC_EXTENSIONS.contains(&e))
}

fn is_ui_path(path: &str) -> bool {
    segments(path).any(|s| UI_PATH_SEGMENTS.contains(&s))
}

/// The cohort of a whole file (non-Rust files, collapsed nodes).
#[must_use]
pub fn file_cohort(path: &str) -> Cohort {
    if is_test_or_doc_path(path) {
        Cohort::TestsDocs
    } else if extension(path).is_some_and(|e| CONTRACT_EXTENSIONS.contains(&e)) {
        Cohort::Api
    } else if is_ui_path(path) {
        Cohort::Ui
    } else {
        Cohort::Core
    }
}

/// The cohort of a symbol; the first matching rule wins.
#[must_use]
pub fn symbol_cohort(path: &str, qualname: &str, kind: SymbolKind) -> Cohort {
    let in_tests = qualname
        .split(QUALNAME_SEPARATOR)
        .any(|s| s == TEST_QUALNAME_SEGMENT);
    if in_tests || is_test_or_doc_path(path) {
        return Cohort::TestsDocs;
    }
    let trait_impl = qualname.starts_with('<') && qualname.contains(" as ");
    if kind == SymbolKind::Trait || trait_impl {
        return Cohort::Api;
    }
    if is_ui_path(path) {
        return Cohort::Ui;
    }
    match kind {
        SymbolKind::Struct
        | SymbolKind::Enum
        | SymbolKind::Union
        | SymbolKind::Type
        | SymbolKind::Const
        | SymbolKind::Static => Cohort::Data,
        _ => Cohort::Core,
    }
}

/// Whether a change to `path` touches dependencies, builds or CI.
#[must_use]
pub fn is_risk_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    RISK_FILE_NAMES.contains(&name) || path.starts_with(RISK_DIR_PREFIX)
}
