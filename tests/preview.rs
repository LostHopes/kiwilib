use kiwilib::index::{ScannedFile, VaultIndex};
use kiwilib::preview::*;
use ratatui::style::Color;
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
fn renders_headings_and_collects_them() {
    let idx = index(vec![file("A.md", "# Title\n\nBody text\n")]);
    let preview = render(&idx, "A.md", 40).expect("renders");
    assert!(!preview.lines.is_empty());
    assert_eq!(preview.headings[0].0, "Title");
    assert_eq!(preview.heading_line("title"), Some(preview.headings[0].1));
}

#[test]
fn extracts_resolved_and_unresolved_links() {
    let idx = index(vec![
        file("A.md", "[[B]] and [[Missing]]"),
        file("B.md", "# B"),
    ]);
    let preview = render(&idx, "A.md", 60).expect("renders");
    let targets: Vec<_> = preview.links.iter().map(|l| l.target.clone()).collect();
    assert!(
        targets
            .iter()
            .any(|t| matches!(t, LinkTarget::Note { id, .. } if id == "B.md"))
    );
    assert!(
        targets
            .iter()
            .any(|t| matches!(t, LinkTarget::Unresolved { .. }))
    );
}

#[test]
fn embed_renders_as_styled_link_with_marker() {
    let idx = index(vec![file("A.md", "![[B]]"), file("B.md", "x")]);
    let preview = render(&idx, "A.md", 60).expect("renders");
    assert_eq!(preview.links.len(), 1);
    assert!(matches!(preview.links[0].target, LinkTarget::Note { .. }));
    let text: String = preview.lines[0]
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
    assert!(text.contains("!B"));
}

#[test]
fn tags_render_as_tag_links() {
    let idx = index(vec![file("A.md", "a #rust tag")]);
    let preview = render(&idx, "A.md", 60).expect("renders");
    assert!(matches!(
        preview.links[0].target,
        LinkTarget::Tag { ref tag } if tag == "rust"
    ));
}

#[test]
fn code_block_renders_plain_distinct_style() {
    let idx = index(vec![file("A.md", "```rust\nfn main() {}\n```\n")]);
    let preview = render(&idx, "A.md", 40).expect("renders");
    let text: String = preview
        .lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|s| s.content.as_ref()))
        .collect::<Vec<_>>()
        .join("");
    assert!(text.contains("fn main"));
    // No syntax-highlighting crate: every code span uses the plain code style.
    assert!(
        preview
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .any(|s| { s.style.bg == Some(Color::DarkGray) && s.content.contains("fn main") })
    );
}

#[test]
fn markdown_link_maps_to_resolved_note() {
    let idx = index(vec![file("A.md", "[go](B.md)"), file("B.md", "x")]);
    let preview = render(&idx, "A.md", 60).expect("renders");
    assert!(matches!(
        preview.links[0].target,
        LinkTarget::Note { ref id, .. } if id == "B.md"
    ));
}

#[test]
fn external_link_target() {
    let idx = index(vec![file("A.md", "[site](https://example.com)")]);
    let preview = render(&idx, "A.md", 60).expect("renders");
    assert!(matches!(
        preview.links[0].target,
        LinkTarget::External { .. }
    ));
}

#[test]
fn first_visible_link_respects_scroll() {
    let idx = index(vec![
        file("A.md", "[[B]]\n\n\n\n\n[[C]]"),
        file("B.md", "b"),
        file("C.md", "c"),
    ]);
    let preview = render(&idx, "A.md", 40).expect("renders");
    assert!(preview.first_visible_link(0, 2).is_some());
    assert!(preview.links.len() >= 2);
}

#[test]
fn list_and_quote_render_without_panicking() {
    let idx = index(vec![file(
        "A.md",
        "- one\n- two\n\n> quoted\n\n1. first\n2. second\n",
    )]);
    let preview = render(&idx, "A.md", 30).expect("renders");
    let text: String = preview
        .lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|s| s.content.as_ref()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("one"));
    assert!(text.contains("quoted"));
}

#[test]
fn table_renders_rows() {
    let idx = index(vec![file("A.md", "| a | b |\n|---|---|\n| 1 | 2 |\n")]);
    let preview = render(&idx, "A.md", 40).expect("renders");
    let text: String = preview
        .lines
        .iter()
        .flat_map(|line| line.spans.iter().map(|s| s.content.as_ref()))
        .collect::<Vec<_>>()
        .join("");
    assert!(text.contains('a') && text.contains('1'));
}

#[test]
fn narrow_width_does_not_panic() {
    let idx = index(vec![file(
        "A.md",
        "a very long line of words that must wrap",
    )]);
    let preview = render(&idx, "A.md", 1).expect("renders");
    assert!(!preview.lines.is_empty());
}
