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

fn rendered_lines(content: &str) -> Vec<String> {
    let idx = index(vec![file("A.md", content)]);
    let preview = render(&idx, "A.md", 60).expect("renders");
    preview
        .lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect()
}

fn is_unordered_marker_line(text: &str) -> bool {
    let t = text.trim();
    t == "-" || t.starts_with("- ")
}

fn is_ordered_marker_line(text: &str) -> bool {
    let t = text.trim();
    let Some(rest) = t.split_once(". ") else {
        return t.ends_with('.')
            && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit())
            && t.len() > 1;
    };
    !rest.0.is_empty() && rest.0.chars().all(|c| c.is_ascii_digit())
}

fn is_marker_only_line(text: &str) -> bool {
    let t = text.trim();
    if t == "-" {
        return true;
    }
    t.len() > 1 && t.ends_with('.') && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit())
}

#[test]
fn tight_list_has_no_phantom_marker() {
    let lines = rendered_lines("- text1\n- text2\n");
    assert_eq!(
        lines.iter().filter(|l| is_unordered_marker_line(l)).count(),
        2,
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        0,
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains("text1")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("text2")), "{lines:?}");
}

#[test]
fn loose_list_has_no_phantom_marker_for_blank_line() {
    let lines = rendered_lines("- text1\n\n- text2\n");
    // Exact content lines (blank placement between items is allowed):
    // a stacked prefix would show up here as "- - text1".
    let content: Vec<&str> = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    assert_eq!(content, vec!["- text1", "- text2"], "{lines:?}");
    assert!(
        lines.iter().all(|l| !l.trim_start().starts_with("- - ")),
        "doubled marker: {lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        0,
        "{lines:?}"
    );
}

#[test]
fn ordered_lists_have_no_phantom_markers_tight_and_loose() {
    for content in ["1. text1\n2. text2\n", "1. text1\n\n2. text2\n"] {
        let lines = rendered_lines(content);
        // Exact content lines: a stacked prefix would be "1. 1. text1".
        let content_lines: Vec<&str> = lines
            .iter()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();
        assert_eq!(
            content_lines,
            vec!["1. text1", "2. text2"],
            "{content:?} -> {lines:?}"
        );
        assert!(
            lines
                .iter()
                .all(|l| !l.trim_start().starts_with("1. 1.")
                    && !l.trim_start().starts_with("2. 2.")),
            "doubled marker: {lines:?}"
        );
        assert_eq!(
            lines.iter().filter(|l| is_ordered_marker_line(l)).count(),
            2,
            "{content:?} -> {lines:?}"
        );
        assert_eq!(
            lines.iter().filter(|l| is_marker_only_line(l)).count(),
            0,
            "{content:?} -> {lines:?}"
        );
    }
}

#[test]
fn nested_list_markers_map_to_source_items() {
    let lines = rendered_lines("- a\n  - b\n  - c\n- d\n");
    assert_eq!(
        lines.iter().filter(|l| is_unordered_marker_line(l)).count(),
        4,
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        0,
        "{lines:?}"
    );
}

#[test]
fn genuinely_empty_source_item_remains_one_marker_line() {
    let lines = rendered_lines("- text1\n-\n- text2\n");
    assert_eq!(
        lines.iter().filter(|l| is_unordered_marker_line(l)).count(),
        3,
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        1,
        "{lines:?}"
    );
}

#[test]
fn multi_paragraph_item_emits_one_marker_per_item() {
    let lines = rendered_lines("- p1\n\n  p2\n\n- next\n");
    // Exact non-blank lines: p2 is a continuation (indent only, no marker),
    // so only the two source items carry markers.
    let content: Vec<&str> = lines
        .iter()
        .map(|l| l.as_str())
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(content, vec!["- p1", "  p2", "- next"], "{lines:?}");
    assert!(
        lines.iter().all(|l| !l.trim_start().starts_with("- - ")),
        "doubled marker: {lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_unordered_marker_line(l)).count(),
        2,
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        0,
        "{lines:?}"
    );
}

#[test]
fn code_block_blank_lines_inside_list_item_are_preserved() {
    // Fenced block inside a list item with an interior blank line and a
    // trailing blank line before the closing fence. Neither may collapse,
    // and exactly one marker line (for the single item) may appear.
    let lines = rendered_lines("- item\n\n  ```\n  code1\n\n  code2\n\n  ```\n\n- next\n");
    let trimmed: Vec<&str> = lines.iter().map(|l| l.trim()).collect();
    assert_eq!(
        trimmed,
        vec!["- item", "", "code1", "", "code2", "", "- next"],
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_unordered_marker_line(l)).count(),
        2,
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        0,
        "{lines:?}"
    );
}

#[test]
fn outer_item_with_only_nested_list_emits_its_marker() {
    // The outer item has no direct content; its marker must still appear
    // exactly once, and the nested item keeps its own indent (no stacking).
    let lines = rendered_lines("-\n  - b\n");
    assert_eq!(lines, vec!["- ".to_string(), "  - b".to_string()]);
    assert_eq!(
        lines.iter().filter(|l| is_unordered_marker_line(l)).count(),
        2,
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        1,
        "outer marker line is the genuine empty outer item: {lines:?}"
    );
}

#[test]
fn ordered_list_starting_above_one_keeps_numbering() {
    let lines = rendered_lines("3. a\n4. b\n");
    assert!(
        lines.iter().any(|l| l.contains("3.") && l.contains("a")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("4.") && l.contains("b")),
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_ordered_marker_line(l)).count(),
        2,
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        0,
        "{lines:?}"
    );
}

#[test]
fn genuinely_empty_ordered_item_remains_one_marker_line() {
    let lines = rendered_lines("1. a\n2.\n3. b\n");
    assert_eq!(
        lines.iter().filter(|l| is_ordered_marker_line(l)).count(),
        3,
        "{lines:?}"
    );
    assert_eq!(
        lines.iter().filter(|l| is_marker_only_line(l)).count(),
        1,
        "{lines:?}"
    );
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
