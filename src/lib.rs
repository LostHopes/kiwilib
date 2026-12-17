//! kiwilib — a terminal personal wiki over plain Markdown files.
//!
//! Phase 1 (MVP slice) + phase 2 (realtime watcher + `$EDITOR` lifecycle) of
//! `docs/specs/SPEC-kiwilib-v1.md`. The graph explorer (phases 3–4) is not
//! implemented yet; the graph pane is a placeholder that reports index counts.
//!
//! Module map:
//! - [`config`]: TOML config load/merge, vault selection precedence, latest-vault record.
//! - [`parse`]: frontmatter + code-aware wikilink/tag/Markdown-link parser (pure, `&str` in).
//! - [`index`]: vault scan, note model, link resolution, backlinks, graph edges.
//! - [`watcher`]: `notify` watcher with debounce, forwarding coalesced batches.
//! - [`preview`]: own Markdown renderer over `pulldown-cmark` to styled ratatui lines.
//! - [`editor`]: `$EDITOR` resolution and child-process launch.
//! - [`app`] / [`ui`]: terminal lifecycle, event loop, panes, overlays.

pub mod app;
pub mod config;
pub mod editor;
pub mod graph;
pub mod index;
pub mod parse;
pub mod preview;
pub mod ui;
pub mod watcher;

pub use app::run;
