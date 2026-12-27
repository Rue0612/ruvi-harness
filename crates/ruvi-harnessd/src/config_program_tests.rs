use super::*;

fn install(sidecars: &Path, executable: &str) -> PathBuf {
    let dir = sidecars.with_file_name(PROGRAMS_DIR);
    let dir = dir.join(HARNESS_PLUGIN_NAME).join("claude");
    std::fs::create_dir_all(dir.join(BIN_DIR)).unwrap();
    let text = format!("version = \"2.1.0\"\nexecutable = \"{executable}\"\n");
    std::fs::write(dir.join(INSTALLED_FILE), text).unwrap();
    dir.join(BIN_DIR)
}

#[test]
fn the_program_is_found_next_to_the_drivers() {
    let tmp = tempfile::tempdir().unwrap();
    let sidecars = tmp.path().join("plugin-sidecars");
    assert_eq!(installed_program("claude", &sidecars), Ok(None));
    let bin = install(&sidecars, "claude");
    assert_eq!(installed_program("claude", &sidecars), Ok(Some(bin)));
    install(&sidecars, "../claude");
    assert!(installed_program("claude", &sidecars).is_err());
}

#[test]
fn the_installed_program_comes_before_another_copy() {
    let config = |dir: Option<&str>| {
        let mut config: BackendConfig =
            serde_json::from_value(serde_json::json!({ "kind": "driver", "command": ["d"] }))
                .unwrap();
        config.program_dir = dir.map(PathBuf::from);
        config
    };
    let path = std::env::var_os(PATH_ENV);
    assert_eq!(config(None).search_path(), path);
    let with = config(Some("/programs/bin")).search_path().unwrap();
    let dirs: Vec<PathBuf> = std::env::split_paths(&with).collect();
    assert_eq!(dirs[0], Path::new("/programs/bin"));
    assert_eq!(
        dirs.len(),
        1 + std::env::split_paths(&path.unwrap()).count()
    );
    assert_eq!(
        config(Some("/a:b")).search_path(),
        std::env::var_os(PATH_ENV)
    );
}
