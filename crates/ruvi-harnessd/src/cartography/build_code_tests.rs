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
fn a_procedural_macro_by_its_crate_type_is_found() {
    let code = code(&[
        ("a", "[lib]\ncrate-type = [\"proc-macro\"]\n"),
        ("b", "[lib]\ncrate_type = ['proc-macro']\n"),
        (
            "c",
            "[lib]\ncrate-type = [\n  # why ]\n  \"proc-macro\", # why\n]\n",
        ),
        ("d", "[lib]\n\"crate-type\" = [\"proc-macro\"]\n"),
        ("e", "[lib]\n\"proc-macro\" = true\n"),
        ("f", "lib = { crate-type = [\"proc-macro\"] }\n"),
        ("g", "[lib]\ncrate-type = \"proc-macro\"\n"),
        (
            "n",
            "[lib]\ncrate-type = [\"cdylib\"]\nname = \"proc-macro\"\n",
        ),
        ("o", "[lib]\n# crate-type = [\"proc-macro\"]\n"),
        ("p", "[dependencies]\nproc-macro2 = \"1\"\n"),
    ]);
    for dir in ["a", "b", "c", "d", "e", "f", "g"] {
        assert!(code.contains(&format!("{dir}/src/lib.rs")), "{dir}");
    }
    for dir in ["n", "o", "p"] {
        assert!(!code.contains(&format!("{dir}/src/lib.rs")), "{dir}");
    }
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
        (
            "e",
            "[package]\nbuild = [ # ]\n  \"../tools/gen.rs\", # \"no.rs\"\n  'it#s.rs',\n]\n\
             name = \"no.rs\"\n",
        ),
        ("f", "[package]\n\"build\" = \"make.rs\"\n"),
        ("g", "\"package\".build = \"make.rs\"\n"),
    ]);
    for path in [
        "a/gen/make.rs",
        "shared.rs",
        "c/one.rs",
        "c/two.rs",
        "tools/gen.rs",
        "e/it#s.rs",
        "f/make.rs",
        "g/make.rs",
    ] {
        assert!(code.contains(path), "{path}");
    }
    for path in ["gen/make.rs", "out.rs", "d/no.rs", "e/no.rs", "no.rs"] {
        assert!(!code.contains(path), "{path}");
    }
}

/// Its `path` may lead out of the crate's directory.
#[test]
fn the_file_of_a_procedural_macro_is_found_anywhere() {
    let code = code(&[
        (
            "a",
            "[lib]\nproc-macro = true\npath = \"../shared.rs\"\n[[test]]\npath = \"../t.rs\"\n",
        ),
        ("b", "lib = { path = \"../b.rs\", proc-macro = true }\n"),
        ("c", "[lib]\npath = \"../plain.rs\"\n"),
    ]);
    assert!(code.contains("shared.rs") && code.contains("b.rs"));
    assert!(!code.contains("plain.rs") && !code.contains("t.rs"));
}

/// A text that looks like a list with no end hides nothing after it.
#[test]
fn a_list_with_no_end_hides_nothing() {
    let text = "[package]\ndescription = \"\"\"\nbuild = [\n\"\"\"\nbuild = \"make.rs\"\n\
                [lib]\ncrate-type = [\"proc-macro\"]\n";
    let code = code(&[("a", text)]);
    assert!(code.contains("a/make.rs") && code.contains("a/src/lib.rs"));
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
