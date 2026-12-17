use kiwilib::index::*;
use kiwilib::parse::LinkKind;
use std::path::{Path, PathBuf};

fn file(rel: &str, content: &str) -> ScannedFile {
    ScannedFile {
        rel_path: rel.to_string(),
        abs_path: PathBuf::from("/vault").join(rel),
        content: content.to_string(),
        mtime: None,
    }
}

fn build(files: Vec<ScannedFile>) -> VaultIndex {
    VaultIndex::build(Path::new("/vault"), files)
}

#[test]
fn backlinks_are_linked_mentions_only() {
    let index = build(vec![
        file("A.md", "See [[B]] and [[B#Head|alias]]"),
        file("B.md", "# B\n\nPlain text mentions A."),
        file("C.md", "No links here"),
    ]);
    assert_eq!(index.backlinks("B.md"), &["A.md".to_string()]);
    assert!(index.backlinks("C.md").is_empty());
    // Two links collapse into one backlink entry.
    assert_eq!(index.backlinks("B.md").len(), 1);
}

#[test]
fn unresolved_links_become_phantoms() {
    let index = build(vec![file("A.md", "[[Missing]] and ![[Missing]]")]);
    let links = index.outgoing("A.md");
    assert_eq!(links.len(), 2);
    assert!(links.iter().all(|link| link.target.is_none()));
    assert_eq!(index.unresolved().len(), 1);
    assert_eq!(index.unresolved()[0].raw, "Missing");
    assert_eq!(index.unresolved()[0].count, 2);
}

#[test]
fn ambiguous_names_warn_and_pick_deterministically() {
    let index = build(vec![
        file("a/Note.md", "# A"),
        file("b/Note.md", "# B"),
        file("C.md", "[[Note]]"),
    ]);
    let link = &index.outgoing("C.md")[0];
    assert_eq!(link.target.as_deref(), Some("a/Note.md"));
    assert!(index.warnings().iter().any(|w| w.contains("ambiguous")));
}

#[test]
fn path_qualified_link_disambiguates() {
    let index = build(vec![
        file("a/Note.md", "# A"),
        file("b/Note.md", "# B"),
        file("C.md", "[[b/Note]]"),
    ]);
    let link = &index.outgoing("C.md")[0];
    assert_eq!(link.target.as_deref(), Some("b/Note.md"));
    assert!(index.warnings().is_empty());
}

#[test]
fn resolution_falls_back_to_alias_then_title() {
    let index = build(vec![
        file(
            "Target.md",
            "---\ntitle: Display Title\naliases: [Nick]\n---\n",
        ),
        file("A.md", "[[Nick]] [[Display Title]] [[Target]]"),
    ]);
    let targets: Vec<_> = index
        .outgoing("A.md")
        .iter()
        .map(|l| l.target.as_deref())
        .collect();
    assert_eq!(
        targets,
        vec![Some("Target.md"), Some("Target.md"), Some("Target.md")]
    );
}

#[test]
fn display_title_prefers_frontmatter_then_h1_then_stem() {
    let index = build(vec![
        file("fm.md", "---\ntitle: From FM\n---\n# H1\n"),
        file("h1.md", "# Heading One\n"),
        file("stem.md", "no heading"),
    ]);
    assert_eq!(index.note("fm.md").expect("note fm.md").title, "From FM");
    assert_eq!(
        index.note("h1.md").expect("note h1.md").title,
        "Heading One"
    );
    assert_eq!(index.note("stem.md").expect("note stem.md").title, "stem");
}

#[test]
fn markdown_links_resolve_relative_to_source() {
    let index = build(vec![
        file("sub/A.md", "[x](../B.md) [y](../B) [z](/B.md#H)"),
        file("B.md", "# B"),
    ]);
    for link in index.outgoing("sub/A.md") {
        assert_eq!(link.kind, LinkKind::Markdown);
        assert_eq!(link.target.as_deref(), Some("B.md"));
    }
    assert_eq!(index.outgoing("sub/A.md")[2].heading.as_deref(), Some("H"));
}

#[test]
fn same_note_links_resolve_to_source() {
    let index = build(vec![file("A.md", "[[#Heading]] [top](#top)")]);
    let links = index.outgoing("A.md");
    assert_eq!(links[0].target.as_deref(), Some("A.md"));
    assert_eq!(links[1].target.as_deref(), Some("A.md"));
    // No self-backlink entry.
    assert!(index.backlinks("A.md").iter().all(|id| id != "A.md"));
}

#[test]
fn embed_kind_is_preserved_on_edges() {
    let index = build(vec![file("A.md", "![[B]] [[B]]"), file("B.md", "x")]);
    let kinds: Vec<_> = index.edges().iter().map(|e| (e.kind, e.count)).collect();
    assert!(kinds.contains(&(LinkKind::Embed, 1)));
    assert!(kinds.contains(&(LinkKind::Wiki, 1)));
}

#[test]
fn attachment_is_not_unresolved_phantom() {
    let index = build(vec![file("A.md", "![[image.png|640x480]]")]);
    let link = &index.outgoing("A.md")[0];
    assert!(link.attachment);
    assert!(link.target.is_none());
    assert!(index.unresolved().is_empty());
}

#[test]
fn create_path_for_unresolved_wiki_follows_resolution() {
    let index = build(vec![file("A.md", "[[New Note]] [[folder/Deep]]")]);
    let links = index.outgoing("A.md");
    let p1 = index
        .create_path_for_unresolved("A.md", &links[0])
        .expect("create path for unresolved link");
    assert_eq!(p1, PathBuf::from("/vault/New Note.md"));
    let p2 = index
        .create_path_for_unresolved("A.md", &links[1])
        .expect("create path for unresolved link");
    assert_eq!(p2, PathBuf::from("/vault/folder/Deep.md"));
}

#[test]
fn create_path_for_unresolved_markdown_is_relative_to_source() {
    let index = build(vec![file("sub/A.md", "[x](New.md) [up](../Top.md)")]);
    let links = index.outgoing("sub/A.md");
    let p1 = index
        .create_path_for_unresolved("sub/A.md", &links[0])
        .expect("create path for unresolved link");
    assert_eq!(p1, PathBuf::from("/vault/sub/New.md"));
    let p2 = index
        .create_path_for_unresolved("sub/A.md", &links[1])
        .expect("create path for unresolved link");
    assert_eq!(p2, PathBuf::from("/vault/Top.md"));
}

#[test]
fn tags_are_merged_and_normalized() {
    let index = build(vec![file(
        "A.md",
        "---\ntags: [Alpha]\n---\n#rust #Nested/Tag #alpha",
    )]);
    let note = index.note("A.md").expect("note lookup");
    let mut tags = note.tags.clone();
    tags.sort();
    assert_eq!(tags, vec!["alpha", "nested/tag", "rust"]);
}

#[test]
fn external_links_are_kept_but_not_resolved_or_phantom() {
    let index = build(vec![file("A.md", "[site](https://example.com)")]);
    let link = &index.outgoing("A.md")[0];
    assert!(link.external);
    assert!(link.target.is_none());
    assert!(index.unresolved().is_empty());
}
