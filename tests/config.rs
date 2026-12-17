use kiwilib::config::*;
use std::path::{Path, PathBuf};

fn path() -> PathBuf {
    PathBuf::from("/tmp/test/config.toml")
}

#[test]
fn defaults_when_empty() {
    let partial = parse_config_str("", &path()).expect("empty parses");
    let config = partial.into_config();
    assert_eq!(config, Config::default());
    assert!(config.vim_navigation);
    assert_eq!(config.watch_debounce_ms, 300);
}

#[test]
fn parses_all_fields() {
    let text = r#"
vault = "/vault"
editor = "nvim -u NONE"
vim_navigation = false
watch_debounce_ms = 750
"#;
    let partial = parse_config_str(text, &path()).expect("parses");
    assert_eq!(partial.vault.as_deref(), Some("/vault"));
    assert_eq!(partial.editor.as_deref(), Some("nvim -u NONE"));
    assert_eq!(partial.vim_navigation, Some(false));
    assert_eq!(partial.watch_debounce_ms, Some(750));
}

#[test]
fn unknown_top_level_scalar_is_error_naming_key() {
    let err = parse_config_str("mystery = 1\n", &path()).expect_err("must fail");
    let msg = err.to_string();
    match err {
        ConfigError::UnknownKey { key, .. } => assert_eq!(key, "mystery"),
        other => panic!("unexpected error: {other}"),
    }
    assert!(msg.contains("mystery"));
    assert!(msg.contains("config.toml"));
}

#[test]
fn nested_tables_are_ignored() {
    let text = r#"
vim_navigation = false
[future]
unknown = true
[[future.sections]]
also_unknown = 1
"#;
    let partial = parse_config_str(text, &path()).expect("sections ignored");
    assert_eq!(partial.vim_navigation, Some(false));
}

#[test]
fn malformed_toml_names_file() {
    let err = parse_config_str("vault = [unterminated\n", &path()).expect_err("must fail");
    assert!(matches!(err, ConfigError::Parse { .. }));
    assert!(err.to_string().contains("config.toml"));
}

#[test]
fn wrong_type_is_invalid_value_naming_key() {
    let err = parse_config_str("vim_navigation = \"yes\"\n", &path()).expect_err("must fail");
    match err {
        ConfigError::InvalidValue { key, .. } => assert_eq!(key, "vim_navigation"),
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn negative_debounce_is_invalid() {
    let err = parse_config_str("watch_debounce_ms = -5\n", &path()).expect_err("must fail");
    assert!(matches!(err, ConfigError::InvalidValue { .. }));
}

#[test]
fn local_overrides_global_field_by_field() {
    let global = PartialConfig {
        vault: Some("/global-vault".into()),
        editor: Some("global-editor".into()),
        vim_navigation: Some(true),
        watch_debounce_ms: Some(300),
    };
    let local = PartialConfig {
        vault: None,
        editor: Some("local-editor".into()),
        vim_navigation: Some(false),
        watch_debounce_ms: None,
    };
    let config = local.merge_over(global).into_config();
    assert_eq!(config.vault.as_deref(), Some("/global-vault"));
    assert_eq!(config.editor.as_deref(), Some("local-editor"));
    assert!(!config.vim_navigation);
    assert_eq!(config.watch_debounce_ms, 300);
}

#[test]
fn vault_precedence_cli_wins() {
    let choice = resolve_vault_choice(Some(Path::new("/cli")), Some("/local"), Some("/global"));
    assert_eq!(choice.value.as_deref(), Some("/cli"));
    assert_eq!(choice.source, VaultSource::Cli);
}

#[test]
fn vault_precedence_local_over_global() {
    let choice = resolve_vault_choice(None, Some("/local"), Some("/global"));
    assert_eq!(choice.value.as_deref(), Some("/local"));
    assert_eq!(choice.source, VaultSource::LocalConfig);
}

#[test]
fn vault_precedence_global_fallback() {
    let choice = resolve_vault_choice(None, None, Some("/global"));
    assert_eq!(choice.value.as_deref(), Some("/global"));
    assert_eq!(choice.source, VaultSource::GlobalConfig);
}

#[test]
fn vault_precedence_none_and_empty() {
    let choice = resolve_vault_choice(None, Some("   "), Some(""));
    assert_eq!(choice.value, None);
    assert_eq!(choice.source, VaultSource::None);
}

#[test]
fn source_label_names_both_files() {
    let loaded = LoadedConfig {
        config: Config::default(),
        sources: vec![
            PathBuf::from("/g/config.toml"),
            PathBuf::from("/l/config.toml"),
        ],
        global_path: PathBuf::from("/g/config.toml"),
        local_path: PathBuf::from("/l/config.toml"),
        global_loaded: true,
        local_loaded: true,
        global_vault: None,
        local_vault: None,
    };
    let label = loaded.source_label();
    assert!(label.contains("/g/config.toml"));
    assert!(label.contains("/l/config.toml"));
    assert!(label.contains("local, effective"));
}

#[test]
fn source_label_defaults_when_no_files() {
    let loaded = LoadedConfig {
        config: Config::default(),
        sources: Vec::new(),
        global_path: PathBuf::from("/g/config.toml"),
        local_path: PathBuf::from("/l/config.toml"),
        global_loaded: false,
        local_loaded: false,
        global_vault: None,
        local_vault: None,
    };
    assert!(loaded.source_label().contains("defaults"));
}
