use kiwilib::index::{ScannedFile, VaultIndex};
use kiwilib::preview::*;
use std::path::{Path, PathBuf};

fn file(rel: &str, content: &str) -> ScannedFile {
    ScannedFile {
        rel_path: rel.to_string(),
        abs_path: PathBuf::from("/vault").join(rel),
        content: content.to_string(),
        mtime: None,
    }
}

fn index(files: Vec<ScannedFile>) -> VaultIndex {
    VaultIndex::build(Path::new("/vault"), files)
}

#[test]
fn markdown_link_preserves_preceding_space() {
    let idx = index(vec![
        file("A.md", "Sometext [Link](B.md)"),
        file("B.md", "x"),
    ]);
    let preview = render(&idx, "A.md", 60).expect("renders");
    let text: String = preview
        .lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|s| s.content.as_ref()))
        .collect::<Vec<_>>()
        .join("");
    assert!(
        text.contains("Sometext Link"),
        "expected preceding space before markdown link, got: {text:?}"
    );
    assert!(
        !text.contains("SometextLink"),
        "space before markdown link must not be collapsed: {text:?}"
    );
    assert!(matches!(
        preview.links.first().map(|l| &l.target),
        Some(LinkTarget::Note { id, .. }) if id == "B.md"
    ));
}

#[test]
fn wikilink_preserves_preceding_space() {
    let idx = index(vec![file("A.md", "Sometext [[B]]"), file("B.md", "x")]);
    let preview = render(&idx, "A.md", 60).expect("renders");
    let text: String = preview
        .lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|s| s.content.as_ref()))
        .collect::<Vec<_>>()
        .join("");
    assert!(
        text.contains("Sometext B"),
        "expected preceding space before wikilink, got: {text:?}"
    );
    assert!(
        !text.contains("SometextB"),
        "space before wikilink must not be collapsed: {text:?}"
    );
    assert!(matches!(
        preview.links.first().map(|l| &l.target),
        Some(LinkTarget::Note { id, .. }) if id == "B.md"
    ));
}

#[test]
fn embed_and_tag_preserve_adjacent_spaces() {
    let idx = index(vec![
        file("A.md", "See ![[B]] and #rust now"),
        file("B.md", "x"),
    ]);
    let preview = render(&idx, "A.md", 80).expect("renders");
    let text: String = preview
        .lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|s| s.content.as_ref()))
        .collect::<Vec<_>>()
        .join("");
    assert!(text.contains("See !B"), "embed adjacency broken: {text:?}");
    assert!(
        text.contains("and #rust now"),
        "tag adjacency broken: {text:?}"
    );
    assert!(
        !text.contains("See!B"),
        "missing space before embed: {text:?}"
    );
    assert!(
        !text.contains("and#rust"),
        "missing space before tag: {text:?}"
    );
}
