//! Checks on the GitHub Actions workflows that no pull request run covers.

use std::path::Path;

fn workflow_text(workflow: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.github/workflows")
        .join(workflow);
    std::fs::read_to_string(&path).unwrap()
}

fn concurrency_group(workflow: &str) -> String {
    workflow_text(workflow)
        .lines()
        .find_map(|line| line.trim().strip_prefix("group: "))
        .unwrap()
        .to_owned()
}

/// `release.yml` calls `ci.yml`, where `github.workflow` is the caller's
/// name. A shared group makes GitHub cancel the CI job as a deadlock, so a
/// version tag would never publish.
#[test]
fn release_and_the_ci_it_calls_use_different_concurrency_groups() {
    assert!(concurrency_group("ci.yml").contains("github.workflow"));
    assert!(!concurrency_group("release.yml").contains("github.workflow"));
}

/// GitHub Actions isolates pull request caches from version tags and `main`,
/// so saving caches on pull requests wastes quota while leaving tags cold.
#[test]
fn release_caches_save_on_main_and_tags_only() {
    let text = workflow_text("release.yml");
    let rust_cache_steps = text
        .lines()
        .filter(|line| {
            line.trim()
                .trim_start_matches("- ")
                .starts_with("uses: Swatinem/rust-cache")
        })
        .count();
    let save_ifs: Vec<&str> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("save-if:"))
        .map(str::trim)
        .collect();

    assert_ne!(rust_cache_steps, 0);
    assert_eq!(save_ifs.len(), rust_cache_steps);
    for expr in save_ifs {
        assert!(
            !expr.contains("pull_request"),
            "release.yml must not save caches on pull requests: {expr}"
        );
        assert!(
            !expr.eq_ignore_ascii_case("false"),
            "release.yml must not disable cache saving: {expr}"
        );
        assert!(
            expr.contains("refs/heads/main"),
            "release.yml must allow saving caches on main: {expr}"
        );
        assert!(
            expr.contains("refs/tags/"),
            "release.yml must allow saving caches on tags: {expr}"
        );
    }
}

/// The name of every crate of the workspace that builds a program.
fn programs() -> Vec<String> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut names: Vec<String> = std::fs::read_dir(crates)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("src/main.rs").is_file())
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// An install needs every program: the daemon runs the indexer from the
/// folder it is in, and a release without it has no review map.
#[test]
fn the_release_ships_every_program_of_the_workspace() {
    let text = workflow_text("release.yml");
    // Once for the Linux build and once for the macOS one.
    let builds = 2;
    let loop_line = text
        .lines()
        .find(|line| line.trim().starts_with("for bin in "))
        .unwrap();
    let programs = programs();
    let installed = ["ruvi-harness", "ruvi-harnessd", "ruvi-harness-indexer"];
    for name in installed {
        assert!(programs.iter().any(|program| program == name), "{name}");
    }
    let service = "for name, files in service.items()";
    let service_linux = "for file, files in service.items()";
    assert!(text.contains(service) && text.contains(service_linux));
    for name in &programs {
        let count = |part: String| text.matches(&part).count();
        assert_eq!(
            count(format!("./target/release/{name} --version")),
            builds,
            "{name}"
        );
        assert_eq!(
            count(format!(
                "install -m 0755 target/release/{name} \"dist/{name}-"
            )),
            builds,
            "{name}"
        );
        assert!(
            loop_line.split([' ', ';']).any(|word| word == name),
            "{name} is not checked when the macOS build is attached"
        );
        // The names of what Ruvi installs come from `ruvi-plugin.toml`.
        if !installed.contains(&name.as_str()) {
            assert_eq!(count(format!("f\"{name}-{{target}}\"")), builds, "{name}");
        }
    }
}

/// Ruvi puts the daemon and the indexer in one folder, and refuses to install
/// a plugin that lacks one of them for the computer's platform.
#[test]
fn ruvi_installs_the_daemon_and_the_indexer_on_every_platform() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ruvi-plugin.toml");
    let manifest: toml::Table = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let platforms = manifest["release"]["assets"].as_table().unwrap();
    let files = manifest["service"]["files"].as_table().unwrap();
    for name in ["ruvi-harnessd", "ruvi-harness-indexer"] {
        let assets = files[name].as_table().unwrap();
        assert_eq!(assets.len(), platforms.len(), "{name}");
        for platform in platforms.keys() {
            let asset = format!("{name}-{platform}");
            assert_eq!(assets[platform].as_str(), Some(asset.as_str()));
        }
    }
    let command = manifest["service"]["command"].as_array().unwrap();
    assert!(files.contains_key(command[0].as_str().unwrap()));
}

/// The words of the first `allow` after `section`.
fn words_after(readme: &str, section: &str) -> Vec<String> {
    let (_, rest) = readme.split_once(section).unwrap();
    let line = rest.lines().find(|line| line.starts_with("allow")).unwrap();
    let table: toml::Table = toml::from_str(line).unwrap();
    strings(&table["allow"])
}

fn strings(list: &toml::Value) -> Vec<String> {
    let words = list.as_array().unwrap().iter();
    words.map(|w| w.as_str().unwrap().to_owned()).collect()
}

/// Ruvi starts neither the plugin nor its daemon while a word is missing, so
/// the lines that the README tells users to copy have what both ask for.
#[test]
fn the_readme_allows_what_the_manifest_asks_for() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
    let manifest: toml::Table = toml::from_str(&read("ruvi-plugin.toml")).unwrap();
    let readme = read("README.md");
    assert_eq!(
        words_after(&readme, "\n[plugin.ruvi-harness]\n"),
        strings(&manifest["permissions"]["request"])
    );
    assert_eq!(
        words_after(&readme, "\n[plugin.ruvi-harness.service]"),
        strings(&manifest["service"]["request"])
    );
}

/// `ci` skips pull requests and `build` explicitly accepts
/// `needs.ci.result == 'skipped'`. Without an explicit `if:` on `package`,
/// GitHub Actions applies implicit `success()` and skips `package` whenever
/// ancestor `ci` is skipped.
#[test]
fn release_package_job_guards_condition_for_pull_requests() {
    let text = workflow_text("release.yml");
    let mut lines = text.lines();
    assert!(
        lines.any(|line| line.trim_end() == "  package:"),
        "release.yml must define a `package` job"
    );

    let package_if = lines
        .take_while(|line| {
            let is_next_job = line.starts_with("  ")
                && !line.starts_with("   ")
                && !line.trim_start().starts_with('#');
            let is_top_level = !line.is_empty() && !line.starts_with(' ');
            !is_next_job && !is_top_level
        })
        .find_map(|line| line.strip_prefix("    if:").map(str::trim));

    let expr = package_if.expect("`package` job in release.yml must define an explicit `if:`");
    assert!(
        expr.contains("needs.build.result == 'success'"),
        "`package` job `if:` must check `needs.build.result == 'success'`: {expr}"
    );
    assert!(
        expr.contains("!cancelled()") || expr.contains("always()"),
        "`package` job `if:` must guard with `!cancelled()` or `always()`: {expr}"
    );
}
