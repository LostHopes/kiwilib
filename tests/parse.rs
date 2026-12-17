use kiwilib::parse::*;

fn links_of(text: &str) -> Vec<ParsedLink> {
    parse_note(text).links
}

#[test]
fn parses_wikilink_with_alias_heading_and_block() {
    let note = parse_note("See [[Note|Display]] and [[Note#Head|H]] and [[Note#^abc]].");
    assert_eq!(note.links.len(), 3);

    let first = &note.links[0];
    assert_eq!(first.kind, LinkKind::Wiki);
    assert_eq!(first.target, "Note");
    assert_eq!(first.alias.as_deref(), Some("Display"));
    assert_eq!(first.heading, None);

    assert_eq!(note.links[1].heading.as_deref(), Some("Head"));
    assert_eq!(note.links[1].alias.as_deref(), Some("H"));

    assert_eq!(note.links[2].block_id.as_deref(), Some("abc"));
}

#[test]
fn parses_embed() {
    let note = parse_note("![[Image.png|640x480]] and ![[Other Note]]");
    assert_eq!(note.links[0].kind, LinkKind::Embed);
    assert_eq!(note.links[0].target, "Image.png");
    assert_eq!(note.links[0].alias.as_deref(), Some("640x480"));
    assert_eq!(note.links[1].target, "Other Note");
}

#[test]
fn same_note_heading_link_has_empty_target() {
    let note = parse_note("[[#Preview]]");
    assert_eq!(note.links.len(), 1);
    assert_eq!(note.links[0].target, "");
    assert_eq!(note.links[0].heading.as_deref(), Some("Preview"));
}

#[test]
fn skips_wikilinks_in_fenced_code_and_inline_code_and_comments() {
    let text = "\
```md
[[InFence]]
```
Inline `[[InCode]]` and <!-- [[InComment]] --> done.
";
    let links = links_of(text);
    assert!(links.is_empty(), "unexpected links: {links:?}");
}

#[test]
fn skips_multiline_html_comment() {
    let text = "<!--\n[[Hidden]]\n-->\n[[Visible]]";
    let links = links_of(text);
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].target, "Visible");
}

#[test]
fn parses_markdown_link_with_percent_decoding() {
    let note = parse_note("See [text](My%20Note.md#Heading).");
    let link = &note.links[0];
    assert_eq!(link.kind, LinkKind::Markdown);
    assert_eq!(link.dest.as_deref(), Some("My Note.md#Heading"));
    assert_eq!(link.heading, None);
    assert!(!link.external);
}

#[test]
fn external_markdown_link_flagged() {
    let note = parse_note("[site](https://example.com)");
    assert!(note.links[0].external);
}

#[test]
fn markdown_image_is_not_a_link() {
    let note = parse_note("![alt](image.png) and [real](note.md)");
    assert_eq!(note.links.len(), 1);
    assert_eq!(note.links[0].kind, LinkKind::Markdown);
}

#[test]
fn parses_inline_tags_not_headings_or_urls() {
    let note = parse_note("# Heading\n\nText #rust and #nested/tag.\nhttp://x/#frag #C# nope");
    let tags: Vec<_> = note
        .inline_tags
        .iter()
        .map(|t| t.normalized.as_str())
        .collect();
    assert_eq!(tags, vec!["rust", "nested/tag"]);
    assert_eq!(note.headings.len(), 1);
    assert_eq!(note.headings[0].text, "Heading");
}

#[test]
fn numeric_only_tag_is_rejected() {
    let note = parse_note("issue #123 here");
    assert!(note.inline_tags.is_empty());
}

#[test]
fn frontmatter_title_tags_aliases_and_block_list() {
    let text = "\
---
title: \"My Note\"
tags:
  - Alpha
  - beta/nested
aliases: [One, \"Two Words\"]
---
# Body H1
";
    let note = parse_note(text);
    assert_eq!(note.frontmatter_title.as_deref(), Some("My Note"));
    assert_eq!(note.aliases, vec!["One", "Two Words"]);
    let tags = note.tags();
    assert!(tags.contains(&"alpha".to_string()));
    assert!(tags.contains(&"beta/nested".to_string()));
    assert_eq!(note.first_h1(), Some("Body H1"));
    assert_eq!(&text[note.body_start..], "# Body H1\n");
}

#[test]
fn frontmatter_inline_list_of_tags() {
    let text = "---\ntags: [a, b]\n---\nbody";
    let note = parse_note(text);
    assert_eq!(note.frontmatter_tags, vec!["a", "b"]);
}

#[test]
fn frontmatter_not_scanned_for_links() {
    let text = "---\nrelated: \"[[Other]]\"\n---\n[[Real]]";
    let note = parse_note(text);
    assert_eq!(note.links.len(), 1);
    assert_eq!(note.links[0].target, "Real");
}

#[test]
fn no_frontmatter_without_leading_fence() {
    let note = parse_note("text\n---\nmore");
    assert_eq!(note.body_start, 0);
    assert_eq!(note.frontmatter_title, None);
}

#[test]
fn unterminated_frontmatter_is_body() {
    let note = parse_note("---\ntitle: x\n");
    assert_eq!(note.body_start, 0);
}

#[test]
fn parses_block_ids() {
    let note = parse_note("A paragraph ^abc123\n\nAnother ^def");
    let ids: Vec<_> = note.blocks.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, vec!["abc123", "def"]);
}

#[test]
fn heading_levels_and_offsets() {
    let text = "## Two\n### Three\n";
    let note = parse_note(text);
    assert_eq!(note.headings.len(), 2);
    assert_eq!(note.headings[0].level, 2);
    assert_eq!(note.headings[0].byte_start, 0);
    assert_eq!(note.headings[1].level, 3);
}

#[test]
fn tag_inside_inline_code_skipped() {
    let note = parse_note("`#notatag` but #yes");
    let tags: Vec<_> = note.inline_tags.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(tags, vec!["yes"]);
}

#[test]
fn link_offsets_are_full_content_offsets() {
    let text = "---\ntitle: t\n---\n[[Note]]";
    let note = parse_note(text);
    let link = &note.links[0];
    assert_eq!(&text[link.byte_start..link.byte_end], "[[Note]]");
    assert_eq!(
        link.byte_start,
        text.find("[[Note]]").expect("find Note link")
    );
}

#[test]
fn percent_decode_handles_utf8() {
    assert_eq!(percent_decode("a%20b"), "a b");
    assert_eq!(percent_decode("caf%C3%A9"), "café");
    assert_eq!(percent_decode("no-escapes"), "no-escapes");
}
