//! Own Markdown renderer over `pulldown-cmark` to styled ratatui lines.
//!
//! Wikilinks, embeds and inline tags are not CommonMark. Before parsing we
//! rewrite them into ordinary Markdown links with a private scheme
//! (`kiwilib://wiki/<i>`, `kiwilib://embed/<i>`, `kiwilib://tag/<i>`), using the
//! byte offsets already produced by [`crate::parse`] so code spans/fences and
//! HTML comments are never touched. During rendering those destinations are
//! mapped back to a [`LinkTarget`] for styling and activation.
//!
//! # Link-focus model (chosen)
//!
//! Every rendered link gets a [`LinkRegion`] (rendered line/column range).
//! - Mouse: clicking inside a region activates it.
//! - Keyboard: `Enter` in the preview activates the **topmost link currently
//!   visible** (the first region intersecting the visible line window). This is
//!   the spec's "Enter on the line under scroll position" option; scrolling a
//!   link into view is enough to follow it, so no action is mouse-only.
//!
//! Code blocks use a plain distinct style (dark background). Syntax highlighting
//! is deliberately deferred to phase 4; unknown languages are plain too.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::index::{Note, NoteId, VaultIndex};
use crate::parse::{self, LinkKind, ParsedLink};

/// Where an activated link points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Note {
        id: NoteId,
        heading: Option<String>,
        block_id: Option<String>,
    },
    Unresolved {
        source: NoteId,
        link_index: usize,
    },
    Attachment {
        name: String,
    },
    External {
        url: String,
    },
    Tag {
        tag: String,
    },
}

impl LinkTarget {
    pub fn is_activatable(&self) -> bool {
        !matches!(self, LinkTarget::Tag { .. })
    }
}

/// A clickable/followable region in the rendered output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRegion {
    pub line_start: usize,
    pub col_start: usize,
    pub line_end: usize,
    pub col_end: usize,
    pub target: LinkTarget,
}

impl LinkRegion {
    pub fn contains(&self, line: usize, col: usize) -> bool {
        if line < self.line_start || line > self.line_end {
            return false;
        }
        if self.line_start == self.line_end {
            col >= self.col_start && col <= self.col_end
        } else if line == self.line_start {
            col >= self.col_start
        } else if line == self.line_end {
            col <= self.col_end
        } else {
            true
        }
    }
}

/// Rendered preview of one note.
#[derive(Debug, Clone)]
pub struct RenderedPreview {
    pub note_id: NoteId,
    pub lines: Vec<Line<'static>>,
    pub links: Vec<LinkRegion>,
    /// `(heading text, rendered line index)`.
    pub headings: Vec<(String, usize)>,
    pub width: u16,
}

impl RenderedPreview {
    pub fn max_scroll(&self, height: usize) -> usize {
        self.lines.len().saturating_sub(height)
    }

    /// First link region intersecting the visible window `[scroll, scroll+height)`.
    pub fn first_visible_link(&self, scroll: usize, height: usize) -> Option<usize> {
        let end = scroll.saturating_add(height.max(1));
        self.links
            .iter()
            .position(|link| link.line_end >= scroll && link.line_start < end)
    }

    pub fn link_at(&self, line: usize, col: usize) -> Option<usize> {
        self.links.iter().position(|link| link.contains(line, col))
    }

    pub fn heading_line(&self, heading: &str) -> Option<usize> {
        let needle = normalize_heading(heading);
        self.headings
            .iter()
            .find(|(text, _)| normalize_heading(text) == needle)
            .map(|(_, line)| *line)
    }

    /// First non-empty rendered line at or after `scroll`, used as a reload anchor.
    pub fn anchor_text(&self, scroll: usize) -> Option<String> {
        self.lines.iter().skip(scroll).find_map(|line| {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            if text.trim().is_empty() {
                None
            } else {
                Some(text)
            }
        })
    }

    /// Find the rendered line matching a previously recorded anchor.
    pub fn find_anchor(&self, anchor: &str) -> Option<usize> {
        let anchor = anchor.trim();
        if anchor.is_empty() {
            return None;
        }
        self.lines.iter().position(|line| {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            text.trim() == anchor
        })
    }
}

fn normalize_heading(text: &str) -> String {
    text.trim()
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Render `note_id` at the given pane width.
pub fn render(index: &VaultIndex, note_id: &str, width: u16) -> Option<RenderedPreview> {
    let note = index.note(note_id)?;
    let width = width.max(10) as usize;
    let rewritten = rewrite_body(note);
    let mut renderer = Renderer::new(index, note, width);
    renderer.render(&rewritten);
    Some(renderer.finish())
}

/// Rewrite wikilinks/embeds/tags to private Markdown links using parser offsets.
fn rewrite_body(note: &Note) -> String {
    let body = &note.body;
    let body_offset = note.parsed.body_start;
    let mut rewrites: Vec<(usize, usize, String)> = Vec::new();

    for (idx, link) in note.parsed.links.iter().enumerate() {
        if !matches!(link.kind, LinkKind::Wiki | LinkKind::Embed) {
            continue;
        }
        let Some((start, end)) = body_range(body, body_offset, link.byte_start, link.byte_end)
        else {
            continue;
        };
        let mut display = display_for_link(link);
        let scheme = if link.kind == LinkKind::Embed {
            display = format!("!{display}");
            "embed"
        } else {
            "wiki"
        };
        rewrites.push((
            start,
            end,
            format!("[{}](kiwilib://{scheme}/{idx})", escape_link_text(&display)),
        ));
    }

    for (idx, span) in note.parsed.inline_tags.iter().enumerate() {
        let Some((start, end)) = body_range(body, body_offset, span.byte_start, span.byte_end)
        else {
            continue;
        };
        rewrites.push((
            start,
            end,
            format!("[#{}](kiwilib://tag/{idx})", escape_link_text(&span.text)),
        ));
    }

    rewrites.sort_by_key(|(start, _, _)| *start);

    let mut out = String::with_capacity(body.len() + rewrites.len() * 24);
    let mut cursor = 0;
    for (start, end, replacement) in rewrites {
        if start < cursor || end > body.len() {
            continue;
        }
        out.push_str(&body[cursor..start]);
        out.push_str(&replacement);
        cursor = end;
    }
    out.push_str(&body[cursor..]);
    out
}

fn body_range(
    body: &str,
    body_offset: usize,
    byte_start: usize,
    byte_end: usize,
) -> Option<(usize, usize)> {
    let start = byte_start.checked_sub(body_offset)?;
    let end = byte_end.checked_sub(body_offset)?;
    if start >= end || end > body.len() {
        return None;
    }
    if !body.is_char_boundary(start) || !body.is_char_boundary(end) {
        return None;
    }
    Some((start, end))
}

fn display_for_link(link: &ParsedLink) -> String {
    if let Some(alias) = link.alias.as_deref().filter(|alias| !alias.is_empty()) {
        return alias.to_string();
    }
    if !link.target.is_empty() {
        return link.target.clone();
    }
    if let Some(block) = &link.block_id {
        return format!("#^{block}");
    }
    if let Some(heading) = &link.heading {
        return format!("#{heading}");
    }
    link.raw.clone()
}

fn escape_link_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '[' | ']' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' | '\r' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

fn line_width(line: &Line<'_>) -> usize {
    line.spans
        .iter()
        .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
        .sum()
}

#[derive(Debug, Clone, Copy)]
struct ListKind {
    ordered: bool,
    next: u64,
}

/// One open list item. `prefix` starts as the marker (`- ` / `1. `, with any
/// nesting indent) and is replaced by same-width spaces once a content line
/// carrying the marker has been flushed, so continuation lines never emit a
/// second marker. `has_content`/`emitted_line` distinguish a genuinely empty
/// source item (emit its marker once) from a pending prefix left over after
/// real content (discard it — emitting it would be a phantom marker).
#[derive(Debug, Clone)]
struct ItemState {
    prefix: String,
    has_content: bool,
    emitted_line: bool,
}

#[derive(Debug, Clone)]
enum Mark {
    Paragraph,
    Heading(u8),
    BlockQuote,
    CodeBlock,
    List,
    Item,
    Emphasis,
    Strong,
    Strikethrough,
    Link {
        target: LinkTarget,
        start_line: usize,
        start_col: usize,
    },
    Image,
    Table,
    TableHead,
    TableRow,
    TableCell,
    Other,
}

struct Renderer<'a> {
    index: &'a VaultIndex,
    note: &'a Note,
    source: NoteId,
    width: usize,
    lines: Vec<Line<'static>>,
    current: Vec<Span<'static>>,
    current_width: usize,
    line_prefix_width: usize,
    quote_depth: usize,
    list_stack: Vec<ListKind>,
    item_stack: Vec<ItemState>,
    line_item_idx: Option<usize>,
    line_item_prefix_width: usize,
    heading_level: Option<u8>,
    heading_text: String,
    heading_line: Option<usize>,
    in_code_block: bool,
    stack: Vec<Mark>,
    links: Vec<LinkRegion>,
    headings: Vec<(String, usize)>,
    markdown_cursor: usize,
    table_first_cell: bool,
}

impl<'a> Renderer<'a> {
    fn new(index: &'a VaultIndex, note: &'a Note, width: usize) -> Self {
        Self {
            index,
            note,
            source: note.id.clone(),
            width,
            lines: Vec::new(),
            current: Vec::new(),
            current_width: 0,
            line_prefix_width: 0,
            quote_depth: 0,
            list_stack: Vec::new(),
            item_stack: Vec::new(),
            line_item_idx: None,
            line_item_prefix_width: 0,
            heading_level: None,
            heading_text: String::new(),
            heading_line: None,
            in_code_block: false,
            stack: Vec::new(),
            links: Vec::new(),
            headings: Vec::new(),
            markdown_cursor: 0,
            table_first_cell: true,
        }
    }

    fn render(&mut self, source: &str) {
        let mut options = Options::empty();
        options.insert(Options::ENABLE_TABLES);
        options.insert(Options::ENABLE_TASKLISTS);
        options.insert(Options::ENABLE_STRIKETHROUGH);
        for event in Parser::new_ext(source, options) {
            self.event(event);
        }
        if self.current_width > 0 {
            self.newline();
        }
        while self
            .lines
            .last()
            .map(|line| line_width(line) == 0)
            .unwrap_or(false)
        {
            self.lines.pop();
        }
    }

    fn finish(self) -> RenderedPreview {
        RenderedPreview {
            note_id: self.source,
            lines: self.lines,
            links: self.links,
            headings: self.headings,
            width: self.width as u16,
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => {
                if self.in_code_block {
                    self.push_code_text(&text);
                } else if self.heading_level.is_some() {
                    self.heading_text.push_str(&text);
                    let style = self.current_style();
                    self.push_text(&text, style);
                } else {
                    let style = self.current_style();
                    self.push_text(&text, style);
                }
            }
            Event::Code(text) => {
                let style = self.current_style().fg(Color::Yellow);
                self.push_text(&text, style);
            }
            Event::Html(text) | Event::InlineHtml(text) => {
                if !text.trim_start().starts_with("<!--") {
                    let style = self.current_style().fg(Color::DarkGray);
                    self.push_text(&text, style);
                }
            }
            Event::SoftBreak => {
                let style = self.current_style();
                self.emit_space(style);
            }
            Event::HardBreak => self.newline(),
            Event::Rule => {
                self.push_blank();
                let rule = "─".repeat(self.width);
                self.lines.push(Line::from(Span::styled(
                    rule,
                    Style::default().fg(Color::DarkGray),
                )));
                self.push_blank();
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                self.push_span(Span::styled(
                    marker.to_string(),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            Event::FootnoteReference(name) => {
                let style = self.current_style();
                self.push_text(&format!("[^{name}]"), style);
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                if self.current_width > 0 {
                    self.newline();
                }
                self.start_line();
                self.stack.push(Mark::Paragraph);
            }
            Tag::Heading { level, .. } => {
                self.begin_heading(level);
                self.stack.push(Mark::Heading(level_number(level)));
            }
            Tag::BlockQuote(_) => {
                if self.current_width > 0 {
                    self.newline();
                }
                self.quote_depth += 1;
                self.stack.push(Mark::BlockQuote);
            }
            Tag::CodeBlock(kind) => {
                self.begin_code_block(kind);
                self.stack.push(Mark::CodeBlock);
            }
            Tag::List(start) => {
                self.list_stack.push(ListKind {
                    ordered: start.is_some(),
                    next: start.unwrap_or(1),
                });
                self.stack.push(Mark::List);
            }
            Tag::Item => {
                if self.current_width > 0 {
                    self.newline();
                }
                self.begin_item();
                self.stack.push(Mark::Item);
            }
            Tag::Emphasis => self.stack.push(Mark::Emphasis),
            Tag::Strong => self.stack.push(Mark::Strong),
            Tag::Strikethrough => self.stack.push(Mark::Strikethrough),
            Tag::Link { dest_url, .. } => {
                let target = self.link_target(&dest_url);
                let start_line = self.lines.len();
                let start_col = self.current_width;
                self.stack.push(Mark::Link {
                    target,
                    start_line,
                    start_col,
                });
            }
            Tag::Image { dest_url, .. } => {
                let marker = format!("[image: {dest_url}]");
                self.push_text(&marker, Style::default().fg(Color::DarkGray));
                self.stack.push(Mark::Image);
            }
            Tag::Table(_) => {
                self.begin_table();
                self.stack.push(Mark::Table);
            }
            Tag::TableHead => self.stack.push(Mark::TableHead),
            Tag::TableRow => {
                self.begin_table_row();
                self.stack.push(Mark::TableRow);
            }
            Tag::TableCell => {
                self.begin_table_cell();
                self.stack.push(Mark::TableCell);
            }
            _ => self.stack.push(Mark::Other),
        }
    }

    fn end(&mut self, _tag: TagEnd) {
        let mark = self.stack.pop().unwrap_or(Mark::Other);
        match mark {
            Mark::Paragraph => {
                self.newline();
                if self.list_stack.is_empty() && self.quote_depth == 0 {
                    self.push_blank();
                }
            }
            Mark::Heading(level) => self.finish_heading(level),
            Mark::BlockQuote => {
                self.quote_depth = self.quote_depth.saturating_sub(1);
                self.newline();
                self.push_blank();
            }
            Mark::CodeBlock => self.finish_code_block(),
            Mark::List => {
                self.list_stack.pop();
                if self.list_stack.is_empty() {
                    self.push_blank();
                }
            }
            Mark::Item => self.end_item(),
            Mark::Link {
                target,
                start_line,
                start_col,
            } => self.finish_link(target, start_line, start_col),
            Mark::Table => {
                if self.current_width > 0 {
                    self.newline();
                }
                self.push_blank();
            }
            Mark::TableHead => {
                let separator = "─".repeat(self.width);
                self.lines.push(Line::from(Span::styled(
                    separator,
                    Style::default().fg(Color::DarkGray),
                )));
            }
            Mark::TableRow => {
                self.newline();
            }
            Mark::TableCell => {}
            Mark::Emphasis | Mark::Strong | Mark::Strikethrough | Mark::Image | Mark::Other => {}
        }
    }

    fn begin_heading(&mut self, level: HeadingLevel) {
        if self.current_width > 0 {
            self.newline();
        }
        self.push_blank();
        self.heading_level = Some(level_number(level));
        self.heading_text.clear();
        self.heading_line = Some(self.lines.len());
        self.start_line();
    }

    fn finish_heading(&mut self, _level: u8) {
        self.newline();
        if let Some(line) = self.heading_line.take() {
            let text = self.heading_text.trim().to_string();
            if !text.is_empty() {
                self.headings.push((text, line));
            }
        }
        self.heading_level = None;
        self.push_blank();
    }

    fn begin_code_block(&mut self, kind: CodeBlockKind<'_>) {
        if self.current_width > 0 {
            self.newline();
        }
        self.push_blank();
        if let CodeBlockKind::Fenced(info) = kind {
            let language = info.trim();
            if !language.is_empty() {
                self.lines.push(Line::from(Span::styled(
                    format!(" {language} "),
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Gray)
                        .add_modifier(Modifier::BOLD),
                )));
            }
        }
        self.in_code_block = true;
    }

    fn finish_code_block(&mut self) {
        self.in_code_block = false;
        if self.current_width > 0 {
            self.newline();
        }
        self.push_blank();
    }

    /// Before a nested item starts, a still-pending outer marker (outer item
    /// has produced no content line yet, e.g. `-\n  - b`) is a real source
    /// item marker: flush it as a standalone marker line and mark the outer
    /// item emitted so it is not re-emitted later. The inner item's prefix
    /// (with its own nesting indent) then stands alone — prefixes are never
    /// stacked. A pending continuation prefix after real content is simply
    /// discarded.
    fn flush_pending_item_marker(&mut self) {
        if self.line_has_content() {
            self.newline();
            return;
        }
        if self.current_width == 0 {
            return;
        }
        let pending_idx = self.line_item_idx;
        let flush_standalone = pending_idx.is_some_and(|idx| {
            self.item_stack
                .get(idx)
                .is_some_and(|item| !item.has_content && !item.emitted_line)
        });
        if flush_standalone {
            let idx = pending_idx.expect("checked above");
            let prefix_width = self.line_item_prefix_width;
            if let Some(item) = self.item_stack.get_mut(idx) {
                item.has_content = true;
                item.emitted_line = true;
                item.prefix = " ".repeat(prefix_width);
            }
            let spans = std::mem::take(&mut self.current);
            self.lines.push(Line::from(spans));
            self.current_width = 0;
            self.line_prefix_width = 0;
            self.line_item_idx = None;
            self.line_item_prefix_width = 0;
        } else {
            self.clear_current_line();
        }
    }

    fn begin_item(&mut self) {
        self.flush_pending_item_marker();
        let depth = self.list_stack.len().saturating_sub(1);
        let indent = "  ".repeat(depth);
        let marker = match self.list_stack.last_mut() {
            Some(kind) if kind.ordered => {
                let number = kind.next;
                kind.next += 1;
                format!("{indent}{number}. ")
            }
            _ => format!("{indent}- "),
        };
        self.item_stack.push(ItemState {
            prefix: marker,
            has_content: false,
            emitted_line: false,
        });
        self.start_line();
    }

    fn begin_table(&mut self) {
        if self.current_width > 0 {
            self.newline();
        }
        self.push_blank();
    }

    fn begin_table_row(&mut self) {
        if self.current_width > 0 {
            self.newline();
        }
        self.table_first_cell = true;
        self.start_line();
    }

    fn begin_table_cell(&mut self) {
        if !self.table_first_cell {
            self.push_span(Span::styled(
                " │ ".to_string(),
                Style::default().fg(Color::DarkGray),
            ));
        }
        self.table_first_cell = false;
    }

    fn start_line(&mut self) {
        // Idempotent for prefix-only lines: several callers (Paragraph start
        // after `newline()`, heading/table-row starts, nested `begin_item`)
        // call `start_line()` on a line that already carries a materialized
        // prefix. Clearing it first prevents stacked prefixes ("- - text",
        // "> > text"); a line that already has content keeps its spans and
        // prefix untouched.
        if self.line_has_content() {
            return;
        }
        self.clear_current_line();
        let prefix = self.build_prefix();
        self.line_item_idx = if self.item_stack.is_empty() {
            None
        } else {
            Some(self.item_stack.len() - 1)
        };
        self.line_item_prefix_width = self
            .item_stack
            .last()
            .map(|item| UnicodeWidthStr::width(item.prefix.as_str()))
            .unwrap_or(0);
        if prefix.is_empty() {
            self.line_prefix_width = 0;
            return;
        }
        let width = UnicodeWidthStr::width(prefix.as_str());
        self.current
            .push(Span::styled(prefix, Style::default().fg(Color::DarkGray)));
        self.current_width = width;
        self.line_prefix_width = width;
    }

    fn build_prefix(&self) -> String {
        let mut prefix = String::new();
        for _ in 0..self.quote_depth {
            prefix.push_str("> ");
        }
        if let Some(item) = self.item_stack.last() {
            prefix.push_str(&item.prefix);
        }
        prefix
    }

    fn line_has_content(&self) -> bool {
        self.current_width > self.line_prefix_width
    }

    fn clear_current_line(&mut self) {
        self.current.clear();
        self.current_width = 0;
        self.line_prefix_width = 0;
        self.line_item_idx = None;
        self.line_item_prefix_width = 0;
    }

    /// Flush the pending line, which must carry content beyond its prefix.
    /// Marks the owning item and switches its prefix to continuation spaces
    /// so no later line of the same item repeats the marker.
    fn flush_content_line(&mut self) {
        if let Some(idx) = self.line_item_idx
            && let Some(item) = self.item_stack.get_mut(idx)
        {
            item.has_content = true;
            item.emitted_line = true;
            item.prefix = " ".repeat(self.line_item_prefix_width);
        }
        let spans = std::mem::take(&mut self.current);
        self.lines.push(Line::from(spans));
        self.current_width = 0;
        self.line_prefix_width = 0;
        self.line_item_idx = None;
        self.line_item_prefix_width = 0;
    }

    /// End a list item. A pending content line is flushed; a genuinely empty
    /// item emits its marker exactly once; a prefix-only line left pending
    /// after real content is discarded (it is not a source item).
    fn end_item(&mut self) {
        let has_content_line = self.line_has_content();
        let (item_has_content, item_emitted) = self
            .item_stack
            .last()
            .map(|item| (item.has_content, item.emitted_line))
            .unwrap_or((false, false));
        let mut emitted_marker_line = false;
        if has_content_line {
            self.flush_content_line();
        } else if !item_has_content && !item_emitted {
            if !self.current.is_empty() {
                let spans = std::mem::take(&mut self.current);
                self.lines.push(Line::from(spans));
                emitted_marker_line = true;
            } else {
                let prefix = self.build_prefix();
                if !prefix.is_empty() {
                    self.lines.push(Line::from(Span::styled(
                        prefix,
                        Style::default().fg(Color::DarkGray),
                    )));
                    emitted_marker_line = true;
                }
            }
            self.clear_current_line();
        } else {
            self.clear_current_line();
        }
        let finished_has_content =
            has_content_line || item_has_content || item_emitted || emitted_marker_line;
        self.item_stack.pop();
        if finished_has_content && let Some(parent) = self.item_stack.last_mut() {
            parent.has_content = true;
        }
        self.start_line();
    }

    fn push_blank(&mut self) {
        if self.current_width > 0 {
            self.newline();
        }
        if self.lines.is_empty() {
            return;
        }
        let last_empty = self
            .lines
            .last()
            .map(|line| line_width(line) == 0)
            .unwrap_or(true);
        if !last_empty {
            self.lines.push(Line::default());
        }
    }

    fn newline(&mut self) {
        if self.line_has_content() {
            self.flush_content_line();
        } else if self.current.is_empty() {
            // Intentional blank line (e.g. hard break, blank code line).
            self.lines.push(Line::default());
            self.current_width = 0;
            self.line_prefix_width = 0;
            self.line_item_idx = None;
            self.line_item_prefix_width = 0;
        } else {
            // Prefix-only pending line: no content was emitted on it, so it
            // must not become a (phantom) marker line. Drop it; the next
            // content re-materializes the prefix via `start_line`.
            self.clear_current_line();
        }
        self.start_line();
    }

    fn push_span(&mut self, span: Span<'static>) {
        self.current_width += UnicodeWidthStr::width(span.content.as_ref());
        self.current.push(span);
    }

    fn push_text(&mut self, text: &str, style: Style) {
        let mut word = String::new();
        let mut pending_space = false;
        for ch in text.chars() {
            if ch.is_whitespace() {
                if !word.is_empty() {
                    self.emit_word(&word, style);
                    word.clear();
                }
                pending_space = true;
            } else {
                if pending_space {
                    self.emit_space(style);
                    pending_space = false;
                }
                word.push(ch);
            }
        }
        if !word.is_empty() {
            self.emit_word(&word, style);
        }
        // Preserve a trailing space from the source text node. pulldown-cmark
        // commonly emits the space before an inline link as a trailing space in
        // the preceding Text event ("Sometext " + [Link]); dropping it collapses
        // the word into the link label.
        if pending_space {
            self.emit_space(style);
        }
    }

    fn emit_space(&mut self, style: Style) {
        if self.current_width == 0 || self.current_width == self.line_prefix_width {
            return;
        }
        // Avoid introducing double spaces (can happen when source has trailing
        // whitespace before an inline element and the next text also starts
        // with whitespace).
        if self
            .current
            .last()
            .map(|s| s.content.ends_with(' '))
            .unwrap_or(false)
        {
            return;
        }
        if self.current_width + 1 > self.width {
            self.newline();
            return;
        }
        self.push_span(Span::styled(" ".to_string(), style));
    }

    fn emit_word(&mut self, word: &str, style: Style) {
        let word_width = UnicodeWidthStr::width(word);
        if self.current_width > self.line_prefix_width
            && self.current_width + word_width > self.width
        {
            self.newline();
        }
        self.push_span(Span::styled(word.to_string(), style));
    }

    fn push_code_text(&mut self, text: &str) {
        let style = code_style();
        let segments: Vec<&str> = text.split('\n').collect();
        let last_idx = segments.len().saturating_sub(1);
        for (i, line) in segments.iter().enumerate() {
            if i > 0 {
                // Flush the previous segment's line without `newline()`'s
                // blank-line-on-empty behavior, which would double-count
                // explicitly emitted blank code lines.
                if self.line_has_content() {
                    self.flush_content_line();
                } else if !self.current.is_empty() {
                    self.clear_current_line();
                }
                self.start_line();
            }
            if line.is_empty() {
                if i < last_idx {
                    // Interior blank code line: emit it explicitly. The
                    // final segment (after a trailing '\n') is a terminator,
                    // not a blank line, and is skipped. Re-materializing the
                    // prefix afterwards means the next segment's flush above
                    // discards it instead of emitting a phantom marker.
                    self.clear_current_line();
                    self.lines.push(Line::default());
                    if !self.build_prefix().is_empty() {
                        self.start_line();
                    }
                }
                continue;
            }
            self.push_code_line(line, style);
        }
    }

    fn push_code_line(&mut self, line: &str, style: Style) {
        let mut chunk = String::new();
        let mut width = self.current_width;
        for ch in line.chars() {
            let ch_width = UnicodeWidthChar::width(ch).unwrap_or(0);
            if width + ch_width > self.width && !chunk.is_empty() {
                self.push_span(Span::styled(std::mem::take(&mut chunk), style));
                self.newline();
                width = self.current_width;
            }
            chunk.push(ch);
            width += ch_width;
        }
        if !chunk.is_empty() {
            self.push_span(Span::styled(chunk, style));
        }
    }

    fn current_style(&self) -> Style {
        let mut style = Style::default();
        for mark in &self.stack {
            match mark {
                Mark::Heading(level) => {
                    style = style.add_modifier(Modifier::BOLD).fg(heading_color(*level));
                }
                Mark::Emphasis => style = style.add_modifier(Modifier::ITALIC),
                Mark::Strong => style = style.add_modifier(Modifier::BOLD),
                Mark::Strikethrough => style = style.add_modifier(Modifier::CROSSED_OUT),
                Mark::BlockQuote => style = style.fg(Color::Gray),
                Mark::Link { target, .. } => style = link_style(target),
                _ => {}
            }
        }
        style
    }

    fn link_target(&mut self, dest: &str) -> LinkTarget {
        if let Some(rest) = dest.strip_prefix("kiwilib://wiki/") {
            return self.target_from_resolved(rest.parse().unwrap_or(usize::MAX));
        }
        if let Some(rest) = dest.strip_prefix("kiwilib://embed/") {
            return self.target_from_resolved(rest.parse().unwrap_or(usize::MAX));
        }
        if let Some(rest) = dest.strip_prefix("kiwilib://tag/") {
            let idx: usize = rest.parse().unwrap_or(usize::MAX);
            if let Some(span) = self.note.parsed.inline_tags.get(idx) {
                return LinkTarget::Tag {
                    tag: span.text.clone(),
                };
            }
            return LinkTarget::Tag { tag: String::new() };
        }
        if let Some(idx) = self.next_markdown_link(dest) {
            return self.target_from_resolved(idx);
        }
        if parse::is_external_dest(dest) {
            LinkTarget::External {
                url: dest.to_string(),
            }
        } else {
            LinkTarget::Unresolved {
                source: self.source.clone(),
                link_index: usize::MAX,
            }
        }
    }

    fn target_from_resolved(&self, idx: usize) -> LinkTarget {
        let Some(link) = self.index.outgoing(&self.source).get(idx) else {
            return LinkTarget::Unresolved {
                source: self.source.clone(),
                link_index: idx,
            };
        };
        if link.external {
            return LinkTarget::External {
                url: link.dest.clone().unwrap_or_else(|| link.raw_target.clone()),
            };
        }
        if link.attachment {
            return LinkTarget::Attachment {
                name: link.raw_target.clone(),
            };
        }
        match &link.target {
            Some(target) => LinkTarget::Note {
                id: target.clone(),
                heading: link.heading.clone(),
                block_id: link.block_id.clone(),
            },
            None => LinkTarget::Unresolved {
                source: self.source.clone(),
                link_index: idx,
            },
        }
    }

    fn next_markdown_link(&mut self, dest: &str) -> Option<usize> {
        let len = self.note.parsed.links.len();
        for idx in self.markdown_cursor..len {
            let matches = {
                let link = &self.note.parsed.links[idx];
                link.kind == LinkKind::Markdown
                    && (link.dest.as_deref() == Some(dest) || link.raw == dest)
            };
            if matches {
                self.markdown_cursor = idx + 1;
                return Some(idx);
            }
        }
        let mut idx = self.markdown_cursor;
        while idx < len {
            if self.note.parsed.links[idx].kind == LinkKind::Markdown {
                self.markdown_cursor = idx + 1;
                return Some(idx);
            }
            idx += 1;
        }
        None
    }

    fn finish_link(&mut self, target: LinkTarget, start_line: usize, start_col: usize) {
        let line_end = self.lines.len();
        let col_end = self.current_width;
        if line_end == start_line && col_end <= start_col {
            return;
        }
        self.links.push(LinkRegion {
            line_start: start_line,
            col_start: start_col,
            line_end,
            col_end,
            target,
        });
    }
}

fn level_number(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn heading_color(level: u8) -> Color {
    match level {
        1 => Color::Magenta,
        2 => Color::LightMagenta,
        3 => Color::Green,
        _ => Color::LightBlue,
    }
}

fn link_style(target: &LinkTarget) -> Style {
    match target {
        LinkTarget::Tag { .. } => Style::default().fg(Color::Green),
        LinkTarget::Attachment { .. } => Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::UNDERLINED),
        LinkTarget::External { .. } => Style::default()
            .fg(Color::Blue)
            .add_modifier(Modifier::UNDERLINED),
        LinkTarget::Note { .. } => Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::UNDERLINED),
        LinkTarget::Unresolved { .. } => Style::default()
            .fg(Color::Red)
            .add_modifier(Modifier::UNDERLINED),
    }
}

fn code_style() -> Style {
    Style::default().bg(Color::DarkGray)
}
