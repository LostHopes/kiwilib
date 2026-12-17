use std::fs;
use std::path::PathBuf;

use kiwilib::config::{self, ConfigError};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiwilib_test_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn merge_global_local_and_unknown_key() {
    let dir = temp_dir("config_disk");
    let global_path = dir.join("global.toml");
    let local_path = dir.join("local.toml");
    fs::write(
        &global_path,
        "vault = \"/tmp/global-vault\"\neditor = \"nvim\"\nwatch_debounce_ms = 100\n",
    )
    .expect("write global config file");
    fs::write(&local_path, "vim_navigation = false\n").expect("write local config file");

    let loaded = config::load_config(&global_path, &local_path).expect("load config");
    assert!(!loaded.config.vim_navigation);
    assert_eq!(loaded.config.editor.as_deref(), Some("nvim"));
    assert_eq!(loaded.config.watch_debounce_ms, 100);
    assert_eq!(loaded.config.vault.as_deref(), Some("/tmp/global-vault"));
    assert_eq!(loaded.sources.len(), 2);
    let label = loaded.source_label();
    assert!(label.contains("global.toml"));
    assert!(label.contains("local.toml"));

    // Unknown top-level key must error.
    let bad_path = dir.join("bad.toml");
    fs::write(&bad_path, "bogus = 1\n").expect("write bad config file");
    match config::parse_config_str("bogus = 1\n", &bad_path) {
        Err(ConfigError::UnknownKey { key, .. }) => assert_eq!(key, "bogus"),
        other => panic!("expected UnknownKey, got {:?}", other.err()),
    }
}
