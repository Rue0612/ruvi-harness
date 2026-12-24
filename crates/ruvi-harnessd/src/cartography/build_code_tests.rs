//! Tests for finding what a build runs.

use super::*;

fn code(manifests: &[(&str, &str)]) -> BuildCode {
    let mut code = BuildCode::default();
    for (dir, text) in manifests {
        code.add(dir, text.as_bytes());
    }
    code
}

#[test]
fn a_procedural_macro_is_its_own_crate_only() {
    let code = code(&[
        ("", "[workspace]\n# proc-macro = true\n"),
        ("macros", "[lib]\nproc-macro  =  true\n"),
        ("macros/inner", "[package]\nname = \"inner\"\n"),
        ("inline", "lib = { proc_macro = true }\n"),
    ]);
    assert!(code.contains("macros/src/lib.rs"));
    assert!(code.contains("inline/src/lib.rs"));
    assert!(!code.contains("macros/inner/src/lib.rs"));
    assert!(!code.contains("macros2/src/lib.rs"));
    assert!(!code.contains("src/lib.rs"));
}

#[test]
fn a_macro_at_the_root_holds_the_whole_tree() {
    let code = code(&[("", "[lib]\nproc-macro = true\n")]);
    assert!(code.contains("src/lib.rs"));
}

#[test]
fn a_build_script_with_another_name_is_found() {
    let code = code(&[
        ("a", "[package]\nbuild = \"./gen/make.rs\" # why\n"),
        ("b", "package.build = '../shared.rs'\n"),
        ("c", "[package]\nbuild = [\"one.rs\", \"two.rs\"]\n"),
        (
            "d",
            "[package]\nbuild = \"../../out.rs\"\nrebuild = \"no.rs\"\n",
        ),
    ]);
    for path in ["a/gen/make.rs", "shared.rs", "c/one.rs", "c/two.rs"] {
        assert!(code.contains(path), "{path}");
    }
    for path in ["gen/make.rs", "out.rs", "d/no.rs"] {
        assert!(!code.contains(path), "{path}");
    }
}

#[test]
fn a_manifest_that_is_not_text_or_too_large_names_nothing() {
    let mut code = BuildCode::default();
    code.add("a", b"proc-macro = true\n\xff");
    let padding = "#".repeat(MAX_MANIFEST_BYTES);
    code.add("b", format!("proc-macro = true\n{padding}").as_bytes());
    assert!(!code.contains("a/src/lib.rs"));
    assert!(!code.contains("b/src/lib.rs"));
}
