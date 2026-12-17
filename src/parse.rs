//! Pure Markdown/wikilink/frontmatter parser.
//!
//! Everything here takes `&str` (no filesystem), so the parser is pure
//! and side-effect free. Rules follow research §3.3 and SPEC §3.2:
//!
//! - Frontmatter only when the file starts with `---`; collect `title`, `tags`
//!   (string or list), `aliases`. The frontmatter body is not scanned for
//!   inline links/tags. **Limitation:** quoted property values that contain
//!   links are not extracted (documented in the implementation report).
//! - Body scan is code-aware: fenced code blocks, inline code spans and HTML
//!   comments are skipped. ATX headings are collected (setext headings are not;
//!   documented limitation).
//! - `[[wikilinks]]`, `![[embeds]]`, Markdown links, inline `#tags`, trailing
//!   block ids `^id`.
//!
//! All byte offsets are relative to the full file content passed to
//! [`parse_note`], so a caller that renders only the body must subtract
//! [`ParsedNote::body_start`].

/// The kind of a link found in a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LinkKind {
    Wiki,
    Embed,
    Markdown,
}

impl LinkKind {
    pub fn label(self) -> &'static str {
        match self {
            LinkKind::Wiki => "wikilink",
            LinkKind::Embed => "embed",
            LinkKind::Markdown => "markdown",
        }
    }
}

/// One parsed link with the pieces SPEC §3.2 requires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLink {
    pub kind: LinkKind,
    /// Note part of a wiki/embed target (no anchor). Empty means "this note".
    pub target: String,
    /// Original target text (wiki/embed) or original destination (markdown).
    pub raw: String,
    pub heading: Option<String>,
    pub block_id: Option<String>,
    pub alias: Option<String>,
    /// Decoded destination for Markdown links (`None` for wiki/embed).
    pub dest: Option<String>,
    pub byte_start: usize,
    pub byte_end: usize,
    /// Markdown link with a URL scheme (`http:`, `mailto:`, ...).
    pub external: bool,
}

/// An inline `#tag` occurrence (original text + normalized form + offsets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagSpan {
    pub text: String,
    pub normalized: String,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub text: String,
    pub byte_start: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockId {
    pub id: String,
    pub byte_start: usize,
}

/// Everything the index needs from one note's text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedNote {
    pub frontmatter_title: Option<String>,
    pub aliases: Vec<String>,
    pub frontmatter_tags: Vec<String>,
    pub inline_tags: Vec<TagSpan>,
    pub headings: Vec<Heading>,
    pub links: Vec<ParsedLink>,
    pub blocks: Vec<BlockId>,
    /// Byte offset where the body starts (after frontmatter).
    pub body_start: usize,
}

impl ParsedNote {
    /// Merged, normalized (lowercase), deduped tags from frontmatter + inline.
    pub fn tags(&self) -> Vec<String> {
        let mut tags: Vec<String> = Vec::new();
        for tag in &self.frontmatter_tags {
            let normalized = normalize_tag(tag);
            if !normalized.is_empty() && !tags.contains(&normalized) {
                tags.push(normalized);
            }
        }
        for span in &self.inline_tags {
            if !tags.contains(&span.normalized) {
                tags.push(span.normalized.clone());
            }
        }
        tags
    }

    pub fn first_h1(&self) -> Option<&str> {
        self.headings
            .iter()
            .find(|heading| heading.level == 1)
            .map(|heading| heading.text.as_str())
    }
}

/// Parse one note's full text.
pub fn parse_note(content: &str) -> ParsedNote {
    let (frontmatter, body_start) = split_frontmatter(content);
    let mut parsed = ParsedNote {
        body_start,
        ..ParsedNote::default()
    };
    if let Some(fm) = frontmatter {
        let (title, tags, aliases) = parse_frontmatter(fm);
        parsed.frontmatter_title = title;
        parsed.frontmatter_tags = tags;
        parsed.aliases = aliases;
    }
    scan_body(&content[body_start..], body_start, &mut parsed);
    parsed
}

/// Split frontmatter off `content`. Returns `(Some(frontmatter_text), body_start)`
/// or `(None, 0)` when the file does not start with a `---` line.
fn split_frontmatter(content: &str) -> (Option<&str>, usize) {
    let mut lines = content.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return (None, 0);
    };
    if first.trim_end_matches(is_line_end).trim() != "---" {
        return (None, 0);
    }
    let fm_start = first.len();
    let mut offset = fm_start;
    for line in lines {
        if line.trim_end_matches(is_line_end).trim() == "---" {
            let body_start = offset + line.len();
            return (Some(&content[fm_start..offset]), body_start);
        }
        offset += line.len();
    }
    // No closing fence: not frontmatter after all.
    (None, 0)
}

fn is_line_end(c: char) -> bool {
    c == '\n' || c == '\r'
}

fn parse_frontmatter(text: &str) -> (Option<String>, Vec<String>, Vec<String>) {
    let mut title = None;
    let mut tags = Vec::new();
    let mut aliases = Vec::new();
    let mut current: Option<String> = None;

    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Block-list item: `- value` (indented or at column 0).
        if let Some(item) = trimmed.strip_prefix("- ") {
            if let Some(key) = &current {
                let value = unquote(item.trim());
                match key.as_str() {
                    "tags" => push_tag(&mut tags, &value),
                    "aliases" => push_alias(&mut aliases, &value),
                    _ => {}
                }
            }
            continue;
        }

        // Any other indented content belongs to a mapping we do not model.
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }

        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let value = rest.trim();
        current = None;
        if value.is_empty() {
            current = Some(key.to_string());
            continue;
        }
        match key {
            "title" => title = Some(unquote(value)),
            "tags" => parse_list_or_scalar(value, &mut tags, true),
            "aliases" => parse_list_or_scalar(value, &mut aliases, false),
            _ => {}
        }
    }

    (title.filter(|t| !t.is_empty()), tags, aliases)
}

fn parse_list_or_scalar(value: &str, out: &mut Vec<String>, is_tags: bool) {
    let value = value.trim();
    if value.starts_with('[') && value.ends_with(']') {
        for item in split_inline_list(&value[1..value.len() - 1]) {
            let item = unquote(item.trim());
            if is_tags {
                push_tag(out, &item);
            } else {
                push_alias(out, &item);
            }
        }
    } else if is_tags && value.contains(',') {
        for item in value.split(',') {
            push_tag(out, item.trim());
        }
    } else if is_tags {
        push_tag(out, &unquote(value));
    } else if value.contains(',') {
        for item in value.split(',') {
            push_alias(out, item.trim());
        }
    } else {
        push_alias(out, &unquote(value));
    }
}

fn split_inline_list(text: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let mut start = 0;
    let mut quote: Option<char> = None;
    for (idx, ch) in text.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == ',' => {
                items.push(&text[start..idx]);
                start = idx + 1;
            }
            None => {}
        }
    }
    items.push(&text[start..]);
    items
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        let inner = &value[1..value.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        value[1..value.len() - 1].replace("''", "'")
    } else {
        value.to_string()
    }
}

fn push_tag(out: &mut Vec<String>, value: &str) {
    let normalized = normalize_tag(value);
    if !normalized.is_empty() && !out.contains(&normalized) {
        out.push(normalized);
    }
}

fn push_alias(out: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if !value.is_empty() && !out.iter().any(|existing| existing == value) {
        out.push(value.to_string());
    }
}

/// Tags are case-insensitive; leading `#` and surrounding whitespace stripped.
pub fn normalize_tag(tag: &str) -> String {
    tag.trim().trim_start_matches('#').trim().to_lowercase()
}

fn scan_body(body: &str, body_start: usize, parsed: &mut ParsedNote) {
    let mut in_fence: Option<(char, usize)> = None;
    let mut in_html_comment = false;
    let mut offset = 0usize;

    for line in body.split_inclusive('\n') {
        let line_start = body_start + offset;
        offset += line.len();
        let text = line.trim_end_matches(is_line_end);

        if let Some((fence_char, fence_len)) = in_fence {
            if is_closing_fence(text, fence_char, fence_len) {
                in_fence = None;
            }
            continue;
        }

        if !in_html_comment {
            if let Some(fence) = opening_fence(text) {
                in_fence = Some(fence);
                continue;
            }
            if let Some(heading) = parse_heading(text, line_start) {
                parsed.headings.push(heading);
            }
        }

        let mask = build_mask(text, &mut in_html_comment);
        scan_line(text, line_start, &mask, parsed);

        if let Some((id, pos)) = find_block_id(text, &mask) {
            parsed.blocks.push(BlockId {
                id,
                byte_start: line_start + pos,
            });
        }
    }
}

fn indent_len(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn opening_fence(line: &str) -> Option<(char, usize)> {
    if indent_len(line) > 3 {
        return None;
    }
    let trimmed = line.trim_start();
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let run = trimmed.chars().take_while(|&c| c == ch).count();
    if run >= 3 { Some((ch, run)) } else { None }
}

fn is_closing_fence(line: &str, fence_char: char, fence_len: usize) -> bool {
    if indent_len(line) > 3 {
        return false;
    }
    let trimmed = line.trim_start();
    let run = trimmed.chars().take_while(|&c| c == fence_char).count();
    run >= fence_len && trimmed[run..].trim().is_empty()
}

fn parse_heading(line: &str, line_start: usize) -> Option<Heading> {
    if indent_len(line) > 3 {
        return None;
    }
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let text = rest.trim().trim_end_matches('#').trim().to_string();
    Some(Heading {
        level: hashes as u8,
        text,
        byte_start: line_start + indent_len(line),
    })
}

/// Mark bytes that must not be scanned: HTML comments and inline code spans.
fn build_mask(line: &str, in_html_comment: &mut bool) -> Vec<bool> {
    let bytes = line.as_bytes();
    let mut mask = vec![false; bytes.len()];
    let mut i = 0;

    if *in_html_comment {
        if let Some(pos) = line.find("-->") {
            let end = pos + 3;
            mask[..end].fill(true);
            i = end;
            *in_html_comment = false;
        } else {
            mask.fill(true);
            return mask;
        }
    }

    while i < bytes.len() {
        if line[i..].starts_with("<!--") {
            if let Some(pos) = line[i + 4..].find("-->") {
                let end = i + 4 + pos + 3;
                mask[i..end].fill(true);
                i = end;
            } else {
                mask[i..].fill(true);
                *in_html_comment = true;
                break;
            }
        } else {
            i += char_len_at(line, i);
        }
    }

    // Inline code spans, only in unmasked regions. Backtick runs bind tighter
    // than HTML comments in CommonMark; this simplified order favours comments.
    let mut i = 0;
    while i < bytes.len() {
        if mask[i] {
            i += 1;
            continue;
        }
        if bytes[i] == b'`' {
            let run = count_run(bytes, i, b'`');
            let mut j = i + run;
            let mut end = None;
            while j < bytes.len() {
                if mask[j] {
                    j += 1;
                    continue;
                }
                if bytes[j] == b'`' {
                    let other = count_run(bytes, j, b'`');
                    if other == run {
                        end = Some(j + other);
                        break;
                    }
                    j += other;
                } else {
                    j += 1;
                }
            }
            if let Some(end) = end {
                mask[i..end].fill(true);
                i = end;
            } else {
                i += run;
            }
        } else {
            i += 1;
        }
    }

    mask
}

fn count_run(bytes: &[u8], start: usize, byte: u8) -> usize {
    let mut n = 0;
    while start + n < bytes.len() && bytes[start + n] == byte {
        n += 1;
    }
    n
}

fn char_len_at(s: &str, i: usize) -> usize {
    s[i..].chars().next().map(char::len_utf8).unwrap_or(1)
}

fn scan_line(line: &str, line_start: usize, mask: &[bool], parsed: &mut ParsedNote) {
    let mut i = 0;
    while i < line.len() {
        if mask[i] {
            i += char_len_at(line, i);
            continue;
        }
        let rest = &line[i..];

        if rest.starts_with("![[") {
            if let Some((inner_start, inner_end, end)) = find_wikilink_end(line, i + 3) {
                let inner = &line[inner_start..inner_end];
                if !inner.is_empty() {
                    parsed.links.push(parse_wikilink(
                        inner,
                        LinkKind::Embed,
                        line_start + i,
                        line_start + end,
                    ));
                    i = end;
                    continue;
                }
            }
        } else if rest.starts_with("[[") {
            if let Some((inner_start, inner_end, end)) = find_wikilink_end(line, i + 2) {
                let inner = &line[inner_start..inner_end];
                if !inner.is_empty() {
                    parsed.links.push(parse_wikilink(
                        inner,
                        LinkKind::Wiki,
                        line_start + i,
                        line_start + end,
                    ));
                    i = end;
                    continue;
                }
            }
        } else if rest.starts_with("![") {
            // Markdown image: consume it so its `[` is not read as a link.
            if let Some((_, _, end)) = parse_markdown_link(line, i + 1) {
                i = end;
                continue;
            }
        } else if rest.starts_with('[') {
            if let Some((start, dest, end)) = parse_markdown_link(line, i)
                && !mask[start..end].iter().any(|&m| m)
            {
                parsed
                    .links
                    .push(parse_markdown(&dest, line_start + start, line_start + end));
                i = end;
                continue;
            }
        } else if rest.starts_with('#')
            && let Some((end, tag)) = parse_tag(line, i)
            && !mask[i..end].iter().any(|&m| m)
        {
            parsed.inline_tags.push(TagSpan {
                normalized: tag.to_lowercase(),
                text: tag,
                byte_start: line_start + i,
                byte_end: line_start + end,
            });
            i = end;
            continue;
        }

        i += char_len_at(line, i);
    }
}

/// Find `]]` starting at `inner_start`. Returns `(inner_start, inner_end, end_after)`.
fn find_wikilink_end(line: &str, inner_start: usize) -> Option<(usize, usize, usize)> {
    if inner_start > line.len() {
        return None;
    }
    let pos = line[inner_start..].find("]]")?;
    let inner_end = inner_start + pos;
    let inner = &line[inner_start..inner_end];
    if inner.contains('[') {
        return None;
    }
    Some((inner_start, inner_end, inner_end + 2))
}

fn parse_wikilink(inner: &str, kind: LinkKind, byte_start: usize, byte_end: usize) -> ParsedLink {
    let (target_part, alias) = match inner.split_once('|') {
        Some((target, alias)) => (target.trim(), Some(alias.trim().to_string())),
        None => (inner.trim(), None),
    };
    let (note_part, anchor) = match target_part.split_once('#') {
        Some((note, anchor)) => (note.trim(), Some(anchor.trim())),
        None => (target_part, None),
    };
    let (heading, block_id) = match anchor {
        Some(anchor) if anchor.starts_with('^') => {
            let id = anchor[1..].trim();
            (
                None,
                if id.is_empty() {
                    None
                } else {
                    Some(id.to_string())
                },
            )
        }
        Some(anchor) if !anchor.is_empty() => (Some(anchor.to_string()), None),
        _ => (None, None),
    };

    ParsedLink {
        kind,
        target: note_part.to_string(),
        raw: target_part.to_string(),
        heading,
        block_id,
        alias,
        dest: None,
        byte_start,
        byte_end,
        external: false,
    }
}

/// Parse `[text](dest)` at `start` (which points at `[`).
/// Returns `(start, dest, end_after_paren)`.
fn parse_markdown_link(line: &str, start: usize) -> Option<(usize, String, usize)> {
    let bytes = line.as_bytes();
    if start >= bytes.len() || bytes[start] != b'[' {
        return None;
    }
    let close_rel = line[start + 1..].find(']')?;
    let close = start + 1 + close_rel;
    if close + 1 >= bytes.len() || bytes[close + 1] != b'(' {
        return None;
    }
    let paren_rel = line[close + 2..].find(')')?;
    let paren = close + 2 + paren_rel;
    let dest = split_dest_title(line[close + 2..paren].trim());
    Some((start, dest, paren + 1))
}

fn split_dest_title(raw: &str) -> String {
    let raw = raw.trim();
    if raw.starts_with('<')
        && let Some(end) = raw.find('>')
    {
        return raw[1..end].trim().to_string();
    }
    raw.split_whitespace().next().unwrap_or("").to_string()
}

fn parse_markdown(dest: &str, byte_start: usize, byte_end: usize) -> ParsedLink {
    let external = is_external_dest(dest);
    let (target, heading) = if let Some(anchor) = dest.strip_prefix('#') {
        (
            String::new(),
            if anchor.is_empty() {
                None
            } else {
                Some(anchor.to_string())
            },
        )
    } else {
        (String::new(), None)
    };
    ParsedLink {
        kind: LinkKind::Markdown,
        target,
        raw: dest.to_string(),
        heading,
        block_id: None,
        alias: None,
        dest: Some(percent_decode(dest)),
        byte_start,
        byte_end,
        external,
    }
}

/// True when a Markdown destination is an absolute URL (not a vault note).
pub fn is_external_dest(dest: &str) -> bool {
    let lower = dest.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("ftp://")
        || lower.starts_with("tel:")
        || lower.starts_with("//")
}

fn parse_tag(line: &str, start: usize) -> Option<(usize, String)> {
    let bytes = line.as_bytes();
    // Reject `foo#bar`, URL fragments and `##`.
    if let Some(prev) = line[..start].chars().next_back()
        && (prev.is_alphanumeric() || matches!(prev, '_' | '-' | '/' | '#'))
    {
        return None;
    }
    let mut i = start + 1;
    let mut tag = String::new();
    while i < bytes.len() {
        let ch = line[i..].chars().next()?;
        if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/') {
            tag.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    if tag.is_empty()
        || tag.ends_with('/')
        || tag.contains("//")
        || !tag.chars().any(|c| c.is_alphabetic())
    {
        return None;
    }
    // A `#tag#` (double hash) is not a tag: the tag candidate is immediately
    // followed by another `#`.
    if i < bytes.len() && line.as_bytes()[i] == b'#' {
        return None;
    }
    Some((i, tag))
}

fn find_block_id(line: &str, mask: &[bool]) -> Option<(String, usize)> {
    let trimmed_end = line.trim_end().len();
    let slice = &line[..trimmed_end];
    let pos = slice.rfind('^')?;
    if pos == 0
        || !slice.as_bytes()[pos - 1].is_ascii_whitespace()
        || mask.get(pos).copied().unwrap_or(true)
    {
        return None;
    }
    let id = &slice[pos + 1..];
    if id.is_empty() || !id.chars().all(|c| c.is_alphanumeric() || c == '-') {
        return None;
    }
    Some((id.to_string(), pos))
}

/// Decode `%XX` escapes (UTF-8 lossy on invalid sequences).
pub fn percent_decode(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = hex_value(bytes[i + 1]);
            let lo = hex_value(bytes[i + 2]);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
