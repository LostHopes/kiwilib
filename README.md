# kiwilib

A terminal personal wiki over plain Markdown files on disk (Obsidian-style `[[wikilinks]]`, `#tags`, YAML frontmatter, backlinks), with realtime updates, an in-app rendered preview, `$EDITOR`-based editing, and a full graph explorer.

> **Status:** V1 is implemented, including the full graph explorer UI. The v1.1 delta spec adds panel maximize (`z`), universal edit (`E`), hide/show panels (`v`), and preview list-rendering fixes. The authoritative product spec is [`docs/specs/SPEC-kiwilib-v1.md`](docs/specs/SPEC-kiwilib-v1.md); the v1.1 delta spec is [`docs/specs/SPEC-kiwilib-v1.1.md`](docs/specs/SPEC-kiwilib-v1.1.md).

## Features (V1 scope)

- **Vault selection** — `--vault <path>` to select a specific vault; otherwise the most recently used ("latest") vault is opened automatically; the vault picker appears only on first run or when the recorded vault is missing/invalid.
- **Configuration** — TOML only, no settings UI. Global: `~/.config/kiwilib/config.toml`; local: `.kiwilib/config.toml` inside the vault or launch directory. Local overrides global field-by-field.
- **Realtime updates** — files created/modified/deleted/renamed externally (or by `$EDITOR`) are picked up via a debounced (`watch_debounce_ms = 300`) watcher and re-parsed per file, updating the index, preview, backlinks, and graph without restart.
- **Preview** — own Markdown renderer over `pulldown-cmark` (ratatui has no Markdown widget): headings, lists, quotes, tables, code blocks (plain code style in this phase; syntax highlighting is a phase 3/4 task), links, tags, wikilink/embed handling, unresolved-link styling, link navigation, scroll/find. Lists and fenced code blocks preserve source blank lines; no phantom list markers.
- **Edit** — launch your `$EDITOR` from the active pane with `E` (opens `$EDITOR`); `e` still edits from the Preview. Resolution order: config `editor` → `$GIT_EDITOR` → git `core.editor` → `$VISUAL` → `$EDITOR`, with terminal restore/re-init; kiwilib never writes note files while the editor owns them (no-clobber rule).
- **Graph explorer** — local graph of the active note at depth 1–2 (default), global view toggle, zoom/pan/drag, tag/direction/depth/unresolved/orphans filters, edge labels (incident to selected node only), clustering colours (tag/folder guaranteed; Louvain only if verified), braille canvas rendering, scaling caps (~500 live physics nodes, static above ~1000).
- **Navigation** — keyboard with Vim defaults (`hjkl`, `gg`/`G`, `Ctrl-d`/`Ctrl-u`, `/`, `q`/`Esc`) plus arrows; mouse support in every pane (click, wheel, drag).
- **Panel focus (v1.1)** — `z` maximizes the focused panel; `Tab`/`Shift+Tab` cycle visible panes while maximized; `v` opens the Panels overlay to hide/show panels, with `1`–`4` toggling visibility.

## Installation

- **Rust stable toolchain** (edition 2024 requires a recent rustc; rustc 1.100+ recommended).
- Build: `cargo build --release` → binary at `target/release/kiwilib`.
- No other runtime dependencies (all Rust; `rg`/full-text search is out of scope in V1).

## Quick start

```sh
cargo build --release
./target/release/kiwilib                 # opens the latest vault, or shows the picker
./target/release/kiwilib --vault ~/my-vault
```

- Create a vault directory with some `*.md` notes (Obsidian-style), then run kiwilib.
- Select notes in the files pane, open in preview, follow wikilinks (`Enter` on a link line, or click), edit with `E` (opens `$EDITOR` from the active pane; `e` still edits from Preview).
- Press `?` in the graph pane for help; `Tab` cycles panes.

## Configuration

Global config: `~/.config/kiwilib/config.toml`. Local config (inside the vault): `.kiwilib/config.toml`.

```toml
# ~/.config/kiwilib/config.toml
vault = "/home/me/my-vault"   # optional; last successfully opened vault
editor = "nvim"               # optional; shell-split, may contain args
vim_navigation = true         # default true; false disables Vim-style nav (arrows still work)
watch_debounce_ms = 300       # watcher debounce
```

Local config (e.g. `<vault>/.kiwilib/config.toml`) overrides global field-by-field. Unknown top-level keys are an error; unknown keys inside future-versioned sections are ignored. The loaded config source(s) are shown at startup (status line/help).

## Development

Commands (these are the project's established commands; CI runs them):

- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`
- `cargo build --release`

Tests live in `tests/` (auto-discovered by Cargo). CI: `.github/workflows/ci.yml`.

## Out of scope (V1)

Vault statistics; web server; UI customization; headless note creation; export to tar/zip; export of statistics; embedded editor (`tui-textarea-2` is post-V1); full-text search (ripgrep/tantivy); in-app create/delete/rename of notes (create-from-unresolved-link is the only file creation path, with confirmation, opening in `$EDITOR`).

## Specs

- [docs/specs/SPEC-kiwilib-v1.md](docs/specs/SPEC-kiwilib-v1.md) — handoff spec (confirmed decisions, capabilities, keybindings, testing).
- [docs/specs/SPEC-kiwilib-v1.1.md](docs/specs/SPEC-kiwilib-v1.1.md) — v1.1 delta spec (panel focus, universal edit, panel visibility, list rendering fixes).
- [docs/specs/capability-map.md](docs/specs/capability-map.md) — capability map.
- `research/tui-wiki-stack.md` — stack research (stays in `research/`).
