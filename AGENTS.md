# AGENTS.md

## Status

- **V1 in progress:** package/binary renamed to `kiwilib` (0.1.0, edition 2024); `src/` implements phases 1–2: TOML config (local/global precedence, latest-vault selection, `--vault`), vault scan/parse/index (wikilinks, embeds, tags, frontmatter, backlinks, unresolved phantoms), own Markdown preview renderer over `pulldown-cmark`, debounced `notify` watcher, and `$EDITOR` resolution/launch. The full TUI (app shell, panes, graph explorer UI) is not yet implemented; `src/app.rs` is a minimal entry that loads config and opens the vault index. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo build --release` all pass (tooling chain rustc/cargo 1.100.1). Tests: all in `tests/` (auto-discovered by Cargo). CI: `.github/workflows/ci.yml`.
- **Accepted stack: Rust + ratatui 0.30 + crossterm 0.29.** Rationale, rejected alternatives, and version evidence are in `research/tui-wiki-stack.md` — read it (esp. §1, §7) before making stack/design decisions.

## Layout (user-mandated — follow exactly)

- `src/` — all source code
- `docs/` — documentation and specs (new docs go here)
- `tests/` — tests (Cargo autodiscovery).
- `.github/` — CI / GitHub workflows
- `research/` — research notes (existing `research/tui-wiki-stack.md` stays here; do not move it to `docs/`)

## Product shape (decided)

- Personal wiki over **plain Markdown files on disk**, Obsidian-style: `[[wikilinks]]`, `#tags`, frontmatter, backlinks.
- **Full graph explorer**: zoom/pan, tag/direction/depth filters, edge labels, clustering. Graph is the differentiator — see research §4 for algorithm (force-directed), rendering (`Canvas` + `Marker::Braille`), and interaction design.

## Ratatui traps (from research — easy to get wrong)

- ratatui has **no Markdown viewer, editor, command palette, or tree widget**. Markdown rendering is a small own renderer over `pulldown-cmark`; don't expect a widget.
- **Version pin hazard:** original `tui-textarea` 0.7.0 still depends on ratatui `^0.29`; the maintained fork `tui-textarea-2` (0.14.1) targets `^0.30`. Check a crate's ratatui requirement before adding it.
- **Editing:** shell out to `$EDITOR` first (terminal restore/init around the child process); embed `tui-textarea-2` only later.
- **Graph scaling:** default to a depth-1–2 local graph; cap live force physics at ~500 nodes, switch to static/precomputed layout above ~1,000 (copy the approach of `graf`, see research §1).
- **Search:** start with `ripgrep --json` subprocess; add tantivy/SQLite FTS5 only when persistent ranking/snippets are needed.
- **Prior art worth copying:** `graf` and `emeraldian` (both ratatui 0.30; details in research §1/§8).

## Unverified — do not assume (research §7)

- No pure-Rust Louvain/Leiden crate was verified; `petgraph` has no community detection.
- No TUI graph-legibility benchmarks exist; node-count limits above are estimates.
- Edge-label semantics are undecided (Obsidian's graph has no edge labels) — needs a product decision, not an assumption.
- Whether Obsidian counts `![[embeds]]` as graph edges.

## Conventions

- Cite primary sources (official docs/source) for library/API capabilities, as `research/tui-wiki-stack.md` does; mark anything unverified explicitly instead of stating it as fact.
