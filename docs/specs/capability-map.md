# Capability Map: kiwilib — V1

Status: handed-off

Full specification: [SPEC-kiwilib-v1.md](SPEC-kiwilib-v1.md) (the handoff spec for implementation).
Research basis: `research/tui-wiki-stack.md` (§1 stack, §3 data model, §4 graph, §6 roadmap, §7 risks) — stays in `research/`, unrenamed.

## Modules

| Module id | Responsibility | Depends on |
|---|---|---|
| `config` | Load/merge TOML (local `.kiwilib/config.toml` > global `~/.config/kiwilib/config.toml`), schema validation (error on unknown top-level keys, ignore unknown keys in future-versioned sections), startup display of loaded config source(s), vault selection + latest-vault record (global `vault` field updated on every successful open; picker only on first run or invalid recorded path) | — |
| `vault-index` | Vault open per §3.1 precedence (`--vault` > launch-directory local `vault` > global latest-vault record > picker), recursive scan, parse (frontmatter/wikilinks/tags, research §3.3), in-memory index, `notify` watcher + debounce + per-file reindex, linked-mention backlinks, unresolved targets | `config` |
| `preview` | Own Markdown renderer over `pulldown-cmark` (ratatui has no Markdown widget, research §1), wikilink/tag styling, link navigation, code-block syntax highlighting (verified crate TBD, plain-style fallback) | `vault-index` |
| `edit` | `$EDITOR` lifecycle only: resolve editor, suspend terminal, launch child, resume, reload from disk, no-clobber; create-from-unresolved-link opens in `$EDITOR` | `vault-index` |
| `graph-explorer` | Full graph explorer: local (depth 1–2, default) + global views, force-directed layout with scaling caps, zoom/pan/drag, tag/direction/depth/unresolved filters, incident-edge labels, clustering colours (tag/folder guaranteed; Louvain only if verified feasible), braille canvas rendering (research §4) | `vault-index` |
| `navigation` | Keyboard+mouse contract for all panes, Vim-navigation defaults (`hjkl`, `gg`/`G`, `Ctrl-d/u`, `/`, `q`/`Esc`), pane focus cycle, in-pane `/` find, `Ctrl+P` fuzzy quick-open | all above (bindings land per pane; module is one tested contract) |

Dependency direction is one-way, no cycles. `navigation` binds into each pane as it lands but introduces no dependency back into the other modules.

## Build order (MVP slice first)

1. Rename (`tui-wiki` → `kiwilib`) + `config` (incl. latest-vault auto-open + picker fallback) + `vault-index` core (scan/parse/backlinks, no watcher yet) + `preview` (plain code style) + `navigation` basics → **MVP: open vault, read notes, follow wikilinks, backlinks work.**
2. Realtime watcher + `edit` (`$EDITOR` lifecycle, no-clobber, create-from-unresolved).
3. Local graph explorer.
4. Global graph + clustering + edge labels + syntax-highlighting crate verification.
5. Hardening: error/empty states complete, synthetic-scale validation, rename-sweep verification.

Detail: SPEC-kiwilib-v1.md §10.

## Out of scope (Deferred) — future specs, not V1 requirements

User-deferred: vault statistics; web server with beautiful interface; UI customizations; add notes with headless mode; export vault as compressed tar/zip archives; export vault statistics.

Also deferred: embedded `tui-textarea-2` editor; in-app rename/refactor with link rewriting; unlinked-mention backlinks; command palette (`>`); transclusion/embed expansion; full-text search (ripgrep/tantivy/FTS5); image rendering. Each gets its own delta spec (`docs/specs/SPEC-<change>.md`) when pulled in. Full list: SPEC-kiwilib-v1.md §8.
