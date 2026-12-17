use kiwilib::editor::*;

#[test]
fn splits_plain_command() {
    assert_eq!(split_command("nvim -u NONE"), vec!["nvim", "-u", "NONE"]);
}

#[test]
fn splits_quoted_arguments() {
    assert_eq!(
        split_command("code --user-data-dir '/tmp/with space' \"a b\""),
        vec!["code", "--user-data-dir", "/tmp/with space", "a b"]
    );
}

#[test]
fn splits_escaped_spaces() {
    assert_eq!(split_command("my\\ editor -x"), vec!["my editor", "-x"]);
}

#[test]
fn empty_input_yields_no_tokens() {
    assert!(split_command("   ").is_empty());
}

#[test]
fn configured_editor_wins_without_touching_env() {
    let resolved = resolve_editor(Some("nvim -u NONE")).expect("configured");
    assert_eq!(resolved.program, "nvim");
    assert_eq!(resolved.args, vec!["-u", "NONE"]);
}

#[test]
fn display_includes_args() {
    let command = EditorCommand {
        program: "vim".into(),
        args: vec!["-p".into()],
    };
    assert_eq!(command.display(), "vim -p");
}
