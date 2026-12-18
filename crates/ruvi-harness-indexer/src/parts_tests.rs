//! Tests that a file indexed in parts gives what it gives whole.

use std::fmt::Write as _;

use crate::index::{index_blob, index_whole};
use crate::parts::{index_part, parallel_with};
use crate::precheck::outline;
use crate::split::PARALLEL_MIN_BYTES;

/// Threads the parts in these tests are made for.
const THREADS: usize = 4;

/// Members enough to make a container past [`PARALLEL_MIN_BYTES`].
fn methods() -> String {
    let mut source = String::new();
    let mut index = 0;
    while source.len() < PARALLEL_MIN_BYTES * 2 {
        write!(source,
            "    /// Doc.\n    pub fn m{index}(&self, x: Other) -> Self {{\n        helper(x, {index})\n    }}\n\n"
        ).expect("writes to a String");
        index += 1;
    }
    source
}

/// Asserts that `source` is cut into parts and that joining them gives
/// the whole file's symbols, references and imports.
fn assert_parts_match_whole(source: &str) {
    let outline = outline(source.as_bytes()).expect("shallow");
    let parts = parallel_with(source, &outline, THREADS).expect("cut and joined");
    let whole = index_part(source).expect("indexes whole");
    assert_eq!(parts.symbols, whole.symbols);
    assert_eq!(parts.refs, whole.refs);
    assert_eq!(parts.imports, whole.imports);
    assert_eq!(
        index_blob(source.as_bytes()),
        index_whole(source.as_bytes())
    );
}

#[test]
fn top_level_items_join_to_the_whole_file() {
    // Verifies plain top-level parts: lines and reference indexes shift.
    let source = format!(
        "use std::fmt;\n\nstruct Other;\n\n{}",
        methods().replace("&self, ", "")
    );
    assert_parts_match_whole(&source);
}

#[test]
fn a_large_impl_joins_to_the_whole_impl() {
    // Verifies members parts: one record for the impl, its hash over every
    // member, its lines from header to closing brace, its own references
    // kept once, and later items after it.
    let source = format!(
        "use a::Other;\n\nstruct S<T>(T);\n\nimpl<T: Clone> From<Other> for S<T> {{\n{}}}\n\nfn after() {{}}\n",
        methods()
    );
    assert_parts_match_whole(&source);
}

#[test]
fn large_traits_and_inline_modules_join_too() {
    // Verifies the other two containers, with a `use` inside the module.
    let trait_source = format!("pub trait Big: Clone {{\n{}}}\n", methods());
    assert_parts_match_whole(&trait_source);
    let module = format!(
        "#[cfg(test)]\nmod tests {{\n    use super::Other;\n\n{}}}\n",
        methods().replace("&self, ", "")
    );
    assert_parts_match_whole(&module);
}

#[test]
fn a_part_that_fails_falls_back_to_the_whole_file() {
    // Verifies a cut inside a raw string, where the real lexer would not
    // cut, still gives the whole file's result.
    let source = format!(
        "const RAW: &str = r#\"\n}}\nfn fake() {{}}\n\"#;\n{}",
        methods().replace("&self, ", "")
    );
    assert_eq!(
        index_blob(source.as_bytes()),
        index_whole(source.as_bytes())
    );
}
