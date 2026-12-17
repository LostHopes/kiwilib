# Spec: kiwilib — V1

Status: handed-off

Handoff spec for the rust-developer. Capability overview: [capability-map.md](capability-map.md).
Research basis: `research/tui-wiki-stack.md` (§1 stack recommendation, §3 Markdown/wikilink data model, §4 graph explorer, §5 ratatui traps/checklist, §6 phased roadmap, §7 risks/open questions). The research file stays in `research/` unrenamed; this spec supersedes it for product decisions.
Stack (accepted, `AGENTS.md`): Rust + ratatui 0.30 + crossterm 0.29. Do not contradict without flagging to the coordinator.

## 0. Confirmed decisions (coordinator-approved; do not re-open)

1. **Editor:** `$EDITOR` shell-out only in V1 (terminal restore/init around child). Edit mode = launch `$EDITOR`; Preview = in-app rendered Markdown. Embedded `tui-textarea-2` is post-V1.
2. **Graph:** FULL graph explorer in V1: zoom/pan, tag/direction/depth filters, edge labels, clustering (research §4). Scaling caps copied from `graf`: live physics ≤~500 nodes, static/precomputed >~1000 nodes, local depth 1–2 default (validated by synthetic-scale testing, §9).
3. **Vault/config:** local `.kiwilib/config.toml` overrides global `~/.config/kiwilib/config.toml` field-by-field. Picker writes **global by default**; `--local` writes `.kiwilib/config.toml` inside the chosen vault. An existing local config always wins on subsequent loads. **Startup must show which config file(s) were loaded** (status line and/or help overlay) — required V1 behavior, not optional polish.
4. **Vim:** navigation only in V1 (`hjkl`, `gg`/`G`, `Ctrl-d`/`Ctrl-u`, `/`, `q`/`Esc` per pane; exact quit semantics §6). No modal editing. Config `vim_navigation = false` disables it.
5. **Edge labels (Q1):** incident-to-selected-node edges only; label text = link alias/display text if present, else `#heading` anchor if present, else none; toggle `e` in graph pane.
6. **Clustering (Q2):** tag and folder/top-path colour modes guaranteed in V1. Louvain community mode ships in V1 only if a verified pure-Rust implementation is feasible; otherwise it is a documented deferral via delta spec (no silent absence — UI/help must not advertise a mode that does not exist).
7. **Embeds (Q3):** `![[...]]` embeds ARE graph edges with `kind=embed` (distinct styling, filterable). In preview, embeds render as styled links/stubs, never transcluded.
8. **Search (Q4):** V1 = in-memory fuzzy quick-open (`Ctrl+P`, title/path/tag, nucleo-style) + in-pane `/` find only. **No ripgrep/full-text dependency in V1**; full-text search is deferred (§8).
9. **CLI surface:** `--vault <path>` selects the vault for the session (decision 12; a missing value is a CLI usage error, §5); `--local` per decision 3. No other CLI flags in V1.
10. **File ops (Q8):** beyond create-from-unresolved-link (opens in `$EDITOR`, never silent), V1 has no in-app create/delete/rename of note files. Files are managed via `$EDITOR`/external tools; kiwilib reacts via the watcher.
11. **Config errors (Q10):** unknown top-level keys = error; unknown keys inside future-versioned sections = ignored. Loaded config source(s) shown at startup.
12. **Vault selection:** `--vault <path>` selects a specific vault for the session. Without `--vault`, kiwilib opens the most recently used ("latest") vault automatically; the vault picker is shown only when no latest vault exists (first run) or the latest vault is missing/invalid. **Latest vault** = last successfully opened vault, persisted in the global config's `vault` field and updated on every successful vault open (picker selection, `--vault`, or auto-open of the same vault). An empty vault (0 notes) is a valid vault, not a missing one. Vault-location precedence is stated once in §3.1.

No blocking open questions remain. Items in §7 are unverified implementation-research notes, not blockers.

## 1. Product goal

A terminal app for managing a personal wiki vault of plain Markdown files on disk (Obsidian-style `[[wikilinks]]`, `#tags`, YAML frontmatter, backlinks), updating in realtime as files are edited externally (by the user or LLM tooling writing `.md` files), with:

- in-app rendered preview with syntax-highlighted code blocks,
- `$EDITOR`-based editing,
- a full graph explorer over referenced notes as the differentiator (research §4),
- keyboard (Vim-navigation defaults) and mouse support in every pane,
- TOML-only configuration (local + global), no UI settings in V1.

**Success criteria (observable):**

- Open a vault, read notes rendered, follow wikilinks, see linked-mention backlinks — without restarting when files change externally.
- Reopen the latest vault automatically, or the vault named by `--vault`; the picker appears only on first run or when the recorded vault path is missing/invalid.
- Edit a note in `$EDITOR` and return to an updated preview/backlinks/graph; never lose or clobber an external edit.
- Open the graph on a 1,000+ note vault and pan/zoom without UI stalls (static layout above cap).
- Navigate every pane by keyboard alone, and equivalently by mouse.

## 2. Rename scope

| Surface | Change |
|---|---|
| Cargo package + binary | `tui-wiki` → `kiwilib` (version unchanged unless coordinator decides otherwise) |
| Config dirs | Global `~/.config/kiwilib/config.toml`; local `.kiwilib/config.toml` inside the vault |
| Docs in `docs/` | Reference kiwilib; note the rename where `tui-wiki` previously appeared |
| `AGENTS.md` | Status/package name updated by coordinator process (this spec does not edit it) |
| `research/tui-wiki-stack.md` | **Untouched, unrenamed, stays in `research/`** per `AGENTS.md` layout. Its "tui-wiki" references are historical research context. |
| `src/main.rs` placeholder | Replaced by real kiwilib entry point (implementation phase) |
| `tests/` dir | Autodiscovered by Cargo (default discovery). |

Rename-sweep verification is a V1 acceptance item (§9).

## 3. Capabilities

Module ids are stable (capability-map.md). For each: user stories, Given/When/Then acceptance criteria, non-goals.

### 3.1 `config` — TOML config, local/global precedence

**Stories:** remember my vault/preferences globally; override per-vault locally; a broken config names the file and field instead of silently falling back or crashing.

**Schema (V1, complete — no other fields):**

```toml
# ~/.config/kiwilib/config.toml (global) and/or <vault>/.kiwilib/config.toml (local, wins)
vault = "/absolute/path/to/vault"  # optional; last successfully opened vault ("latest"); updated on every successful open; absent -> picker on startup (first run)
editor = "nvim"                    # optional override (may contain args; shell-split)
vim_navigation = true              # default true
watch_debounce_ms = 300            # watcher debounce; ~300ms end-to-end is a target (research §6 Phase 2), verified in testing (§9)
```

**Acceptance:**

- Given only a global config, when kiwilib starts, then settings come from global and the loaded-file display names the global path.
- Given global and local configs, when kiwilib starts for that vault, then every set local field wins, unset fields fall back to global, and the loaded-file display names **both** files (local marked effective).
- **Vault-location precedence (single rule, applies at startup):** `--vault <path>` → `vault` from a local `.kiwilib/config.toml` in the launch directory (if that file exists and sets `vault`) → `vault` in the global config (the latest-vault record) → none, which means first run and the picker. This is the field-by-field rule applied to the `vault` field: a local config's `vault` overrides the global one; `--vault` overrides both. Only the launch-directory local config and the global config can supply a `vault` for selection; once a vault is chosen, a `vault` value in that vault's own `.kiwilib/config.toml` does not re-select another vault (it is not a selection input).
- Given `--vault <path>`, then that vault is opened for the session regardless of the recorded latest vault or a local `vault` value; other config fields still load per the precedence above. On successful open, the path is recorded as the new latest vault in the global config (decision 12). A `--vault` path that is missing or not a directory uses the same error path as an invalid latest vault (below), never implicit directory creation.
- Given no `--vault` and a recorded latest vault that exists and is a directory, then kiwilib opens it directly — no picker — and shows the loaded config source(s) as required (decision 3).
- Given no `--vault` and no recorded latest vault (first run), then built-in defaults apply and the vault picker is shown, no error.
- Given no `--vault` and a recorded latest vault whose path is missing or not a directory, then startup fails visibly naming the path and offers a re-pick via the picker; kiwilib never silently creates directories. The same applies to a `vault` value from a local config.
- Given an empty vault (0 `.md` notes) is opened, then it is a valid vault: it opens with empty states (§5), never a "missing vault" error.
- Given the picker saves a vault (no `--local`), then the path is written to the global config; given `--local`, it is written to `<vault>/.kiwilib/config.toml` (creating `.kiwilib/` if needed); given a pre-existing local config, later loads use it regardless of picker write target. On every successful picker selection the global `vault` field is also updated as the latest-vault record (decision 12), including under `--local`.
- Given `kiwilib --vault` with no value, then it is a CLI usage error: message naming the missing argument and a non-zero exit; no TUI starts.
- Given malformed TOML or an unknown top-level key, when loading, then startup fails visibly naming file + field/key; the app never starts on silently-guessed settings. Blocking error screen or non-zero exit with message — implementer picks one, tests it, documents it.
- Given unknown keys inside a future-versioned section (section keyed by a version field the V1 schema does not define — i.e. any nested table), then they are ignored, not errors. *(If implementer concludes no such section can exist in the V1 schema, this rule collapses to "unknown top-level keys error" and must be noted in code docs.)*
- Given no config files, when kiwilib starts, then built-in defaults apply, vault picker is shown (no latest vault), no error.

**Non-goals:** settings UI of any kind; hot-reload (restart applies config — document); themes/colours, keybinding remaps, graph/search parameters in schema.

### 3.2 `vault-index` — selection, scan, parse, watcher, backlinks

**Stories:** pick a vault once, then reopen it directly without the picker (latest vault); external edits (mine or an LLM's) appear in preview/backlinks/graph in realtime without restart/rescan; unresolved wikilinks are first-class, visible, not errors (research §3.4).

**Acceptance:**

- Given a vault path (resolved per §3.1: `--vault`, launch-directory local-config `vault`, global latest-vault record, or picker), when kiwilib opens it, then it recursively indexes `*.md`, extracting per research §3.3: frontmatter first (only if file starts with `---`; collect `title`, `tags`, `aliases`; frontmatter body not scanned for inline tags/links except quoted property values), then a code-aware body scan (skip fenced blocks, inline code, HTML comments) for `[[wikilinks]]`, `![[embeds]]`, Markdown links, inline `#tags` (merged with frontmatter tags; case-insensitive; nested `#a/b` allowed; `#` headings are never tags).
- Resolution order: path → stem → alias → display title (frontmatter title → first H1 → filename stem); Markdown destinations percent-decoded, relative to source, `.md` optional; ambiguous names produce a visible warning, never a silent pick (research §3.4).
- Given a file created/modified/deleted/renamed externally while running, when the debounce window passes, then index, open preview, backlinks, and graph update without user action and without full rescan (per-file reparse, hash-skip if unchanged; external rename may reconcile by path diff — acceptable).
- Given a deleted note still linked from others, then inbound links become unresolved targets (phantom retained) and graph unresolved styling/filter applies.
- Given the open preview note changes on disk, then preview reloads preserving approximate scroll position (line/heading anchor where feasible).
- Given manual rescan (`r` in graph / global equivalent if exposed), then the vault is reconciled (covers watcher misses on network/WSL filesystems, research §7.7).
- Given note X, when backlinks are requested, then exactly the notes with resolved links to X are listed (linked mentions). Unlinked plain-text mentions are out of V1.
- Broken/unresolved links are stored with raw target text and null resolved target (research §3.5 schema guidance) and rendered distinctly.

**Non-goals:** in-app rename/move refactor rewriting inbound links (deferred, §8); unlinked-mention backlinks; full-text indexing; transclusion; non-`.md` files as notes.

### 3.3 `preview` — rendered Markdown, highlighting, link navigation

**Stories:** read rendered notes (no raw `[[ ]]`/`#` noise); follow links; code blocks readable/highlighted.

**Acceptance:**

- Given a CommonMark note, when opened, then headings/lists/quotes/tables/code/links/tags render via kiwilib's own renderer over `pulldown-cmark` (ratatui ships no Markdown widget, research §1/§7.5 — do not depend on third-party Markdown widgets for V1).
- Given a fenced code block with a language tag, when rendered, then code is syntax-highlighted using a crate verified during implementation (§7); if none verifies in time, plain distinct code styling ships **and the limitation is documented** in help/docs. Unknown language → plain code style.
- Given an activated wikilink/Markdown link (click or `Enter` with link focused/hovered per implementation's link-focus model), then the target note opens in preview; `#heading` scrolls to the heading where feasible; `#^block` resolves to the block where feasible, else degrades to opening the note.
- Given an unresolved `[[target]]`, then it renders with unresolved styling; activating it offers create-note (creates the file at the resolved path and opens it in `$EDITOR` via `edit`). Creation is never silent/automatic on render or traversal alone.
- Given an embed `![[...]]`, then it renders as a styled link/stub (never expanded/transcluded, decision 7).
- Given a long note, then preview scrolls (`j/k`, arrows, `Ctrl-d/u`, `gg/G`, wheel) and `/` finds within the pane (§6).

**Non-goals:** Obsidian callouts and other non-CommonMark dialect fidelity beyond §4 scope; transclusion; image rendering (no graphics protocols — attachment name/link only, research §5.0/§7.9); WYSIWYG/live-editing preview.

### 3.4 `edit` — `$EDITOR` lifecycle

**Stories:** edit drops me into my editor with full terminal control and returns me to a refreshed app; missing editor gives a clear error, never a hung/corrupted terminal.

**Acceptance:**

- Given a note open/selected, when edit is invoked (`e` in preview), then kiwilib restores the terminal, launches the resolved editor on that file as a child process (value shell-split; may contain args), waits, re-initializes the TUI, and reloads that file + index.
- Resolution order: config `editor` → `$GIT_EDITOR` → git `core.editor` → `$VISUAL` → `$EDITOR` → platform/git fallback (research §5.0); if none resolves, error names the missing editor and the config field/env vars to set, TUI intact.
- Given the editor exits non-zero, then the TUI is still restored, the file is reloaded from disk (partial saves honored), and the non-zero exit is surfaced in the status line. Save success is never assumed.
- **No-clobber rule:** while `$EDITOR` owns the file, kiwilib writes nothing to it; on editor exit, disk state is truth. kiwilib itself never saves note files in V1 (the editor does) — except creating the empty file for create-from-unresolved (§3.3), which then opens in `$EDITOR`.
- Create-from-unresolved: user confirmation required before file creation; created path follows §3.2 resolution rules.

**Non-goals:** embedded editor; modal editing inside kiwilib; autosave; any other in-app file operation (decision 10).

### 3.5 `graph-explorer` — full graph, filters, labels, clustering

**Stories:** see referenced-notes graph; zoom/pan; filter by tag/direction/depth; see clusters by colour; jump from node to note; large vaults stay responsive.

**Acceptance:**

- Given the index, when graph opens, then default view is the **local graph** of the active/selected note, depth 1–2 (research §4.2); global view (all notes) toggles with `g`.
- Nodes = notes (+ unresolved targets iff show-unresolved filter on). Edges = resolved links, directed src→dst, parallel links collapsed with count weight; embeds are edges with `kind=embed` (decision 7); Markdown links are edges with their kind recorded.
- Node size ∝ backlink count + 1 (research §4.1).
- Layout: force-directed (Fruchterman–Reingold local; Barnes–Hut or static/cached global preferred), simulation on a **background thread**, rendering via ratatui `Canvas` + `Marker::Braille` or own braille-buffer widget with cell-text labels on top (research §4.3). Never block the UI thread on physics/IO (research §5.0).
- **Scaling caps (hard):** live physics ≤~500 nodes; 500–1000 slower tick acceptable; >1000 nodes → static/precomputed positions, no live simulation (research §4.2/§4.6, `graf` precedent). Caps validated by synthetic-scale tests (§9); if validation shows caps unsound on test hardware, report to coordinator — do not silently raise limits.
- Node positions persist by note ID across reloads/edits so a single-note change does not reshuffle the graph (research §3.6).
- Filters (combinable, applied before layout, visible state in UI): tag filter (`t`, toggles `1..9`), direction (incoming/outgoing/both, cycle `d`), depth (`[`/`]`, local), show-unresolved, orphans-only.
- Interaction: zoom `+`/`-`/wheel about cursor or selection; pan by dragging background or `h/j/k/l`/arrows recentring; `a` auto-fit; dragging a node repositions it and reheats physics locally; keyboard selection moves to incident/spatially-nearest node in the pressed direction; mouse click selects (inverse-transform hit test, research §4.5), double-click or `Enter` opens the note in preview; `Space` on a node expands depth+1 neighbours.
- **Edge labels (decision 5):** only edges incident to the selected node; text = alias/display text if present, else `#heading`, else no label; toggle `e`; labels drawn as cell text at edge midpoint, elided (`…`) on collision; never all-edges-at-once.
- **Clustering (decision 6):** `c` cycles colour modes community → tag → folder/top-path → none. Tag and folder modes MUST ship. Community mode ships only with a verified pure-Rust Louvain/Leiden implementation (§7); otherwise the mode is absent from the cycle and the deferral is documented (delta spec stub, §8) — help text must match shipped behavior.
- Status line shows `{files}/{links}/{selected}` (graf precedent, research §4.3) — required. Minimap (`m`) ships if feasible within phase 4 (§10); if cut for schedule, coordinator decision required, not silent.
- Empty vault / zero visible nodes after filtering → explicit empty-state message, app responsive, `r` works.

**Non-goals:** graph editing (add/remove edges or nodes); 3D; attachment nodes as first-class citizens (unresolved styling only); performance/legibility claims beyond the caps until measured (§9).

### 3.6 `navigation` — keyboard/mouse/Vim contract

**Stories:** Vim user gets `hjkl`/`gg`/`G`/`Ctrl-d`/`Ctrl-u`/`/`/`q`/`Esc` everywhere by default; non-Vim user disables it in config; mouse equivalents exist for every keyboard action and no action is mouse-only (research §5.0).

**Acceptance:**

- Every binding in §6 works in its pane; arrows always work alongside Vim keys (either or both depending on `vim_navigation`).
- `Ctrl+P` quick-open filters title/path/tag in-memory as you type (nucleo-style scoring; implementation may use `nucleo` per research §1 or equivalent own matcher — fuzzy quality is not otherwise specified, responsiveness is).
- Mouse capture enabled via crossterm; wheel scrolls preview/file lists and zooms graph; drag pans graph/repositions nodes; click selects, double-click opens.
- Terminal resize redraws correctly; no operation requires hover; nothing panics at small sizes (§5 states).

**Non-goals:** remappable keybindings; leader sequences; command palette; modal editing keys.

## 4. Cross-cutting

### 4.1 Realtime semantics

- Watcher: `notify` debounced (research §1/§3.6), default `watch_debounce_ms = 300`. Editor atomic saves (temp-write + rename) collapse into one reparse.
- Per-file reparse on create/modify (hash-skip unchanged); delete → phantom unresolved inbound (§3.2); external rename → path reconciliation; manual `r` always available.
- Open preview auto-reloads on external edit to its file, scroll preserved approximately. While `$EDITOR` owns a file, kiwilib writes nothing to it (§3.4 no-clobber) and on exit trusts disk.
- End-to-end latency target ≈ debounce + parse (≈300 ms class, research §6 Phase 2) — a testing target (§9), not a shipped guarantee.
- Watcher failure modes (network FS/WSL2 paths, research §7.7): polling fallback or visible degraded notice; manual rescan always works. Never silently stale with no recovery path.

### 4.2 Markdown scope

CommonMark via `pulldown-cmark` + GFM extensions as needed (tables, task lists, strikethrough); own renderer. Wikilinks/embeds/block-refs are not CommonMark — pre-pass per research §3.3 (skip code/comments; split `|` alias, `#` heading, `#^` block; record `![[ ]]` embed kind; keep source offsets). Frontmatter YAML (`title`/`tags`/`aliases`; display title = frontmatter title → first H1 → filename stem, research §3.1). Tags case-insensitive, inline + frontmatter merged. Backlinks = linked mentions only (decision: V1 yes; unlinked mentions deferred §8).

### 4.3 Syntax highlighting scope

Preview code blocks only. Language from fence info string; unknown → plain code style. **Highlighter crate is unverified/TBD** (§7) — implementer verifies a candidate against ratatui 0.30 with primary-source evidence (`AGENTS.md` conventions) or ships documented plain-style fallback (§3.3). No crate is named by this spec.

## 5. Empty / error states (all required, all testable)

| State | Required behavior |
|---|---|
| No latest vault (first run / no recorded vault) | Vault picker on startup with built-in defaults; no crash, no fake empty panes |
| Latest vault (or launch-directory local-config `vault`, or `--vault`) path missing / not a directory | Error naming the path; picker offered for re-pick; never silently create directories |
| `kiwilib --vault` with no value | CLI usage error: message + non-zero exit; TUI never starts |
| Invalid TOML / unknown top-level key | Error naming file + key (§3.1); no silent defaults |
| Empty vault (0 `.md`) | Explicit empty states in files/preview/graph; `r` still works |
| File unreadable / vanished mid-session | Per-file error surfaced; index marks missing; app keeps running |
| `$EDITOR` unset/unresolvable | §3.4 error; TUI intact |
| Editor exits non-zero | §3.4 status surfaced; disk-truth reload |
| Ambiguous wikilink resolution | Visible warning; no silent pick (§3.2) |
| Terminal too small | Minimum-size message or collapsed panes; never panic/corrupt (threshold is implementation's, behavior is required) |
| No colour/braille support | Degrade gracefully where feasible (research §7.9); `--no-color`/ASCII fallback may be deferred only by explicit coordinator decision |

(No ripgrep/full-text state in V1 — decision 8 removed that dependency.)

## 6. Keybindings (V1, normative)

Vim keys marked **V**; inert when `vim_navigation = false` (arrows always remain).

**Quit/escape semantics (single rule, applies everywhere):**

- **`Esc`** always cancels the innermost transient state: pending `g` of `gg`, open find prompt, quick-open, filter/help overlay (in that priority if several stack — only one transient should stack by design). `Esc` never quits the app.
- **`q`** closes the current overlay/pane-transient if one is open (same stack as `Esc`); if nothing is open and no key is pending, `q` quits the app. `q` is never captured as text input anywhere in V1 (there are no text-input panes besides find/quick-open prompts, where typing `q` types `q` — prompts consume printable keys, and `Esc` is their exit).
- In find/quick-open prompts: printable keys are literal input; `Enter` confirms/jumps; `Esc` cancels; arrows/j-k navigate results where applicable.

| Context | Keyboard | Mouse | Action |
|---|---|---|---|
| Global | `Tab` / `Shift+Tab` | Click pane | Cycle pane focus (files, preview, graph, backlinks) |
| Global | `Ctrl+P` | — | Fuzzy quick-open (title/path/tag) |
| Global | `q` / `Esc` | — | Per quit/escape rule above |
| Global | `r` (graph context primary; global rescan if exposed) | — | Manual vault rescan |
| Files list | `j/k` **V**, ↑/↓, `gg`/`G` **V**, `Ctrl-d`/`Ctrl-u` **V**, `Enter` | Click select, double-click/`Enter` open, wheel scroll | Move/open note |
| Preview | `j/k` **V**, ↑/↓, `gg`/`G` **V**, `Ctrl-d`/`Ctrl-u` **V** | Wheel scroll; click/`Enter` on link follows | Scroll; follow wikilink/Markdown link; embed = styled link |
| Preview | `/` **V** | — | In-pane find (Enter = next match, `Esc` cancel) |
| Preview | `e` | — | Edit current note in `$EDITOR` |
| Backlinks | `j/k` **V**, ↑/↓, `Enter` | Click/`Enter` opens source note | Jump to linking note |
| Graph | `h/j/k/l` **V** + arrows | Click select; double-click/`Enter` open | Move selection to neighbour / nearest-in-direction |
| Graph | `+` / `-` | Wheel (zoom about cursor/selection) | Zoom |
| Graph | `a` | — | Auto-fit visible nodes |
| Graph | — | Drag background / drag node | Pan / reposition + local reheat |
| Graph | `f` | — | Fuzzy-find node (shares quick-open) |
| Graph | `t`, then `1..9` | — | Tag filter overlay; toggle filters |
| Graph | `d` | — | Cycle direction: both → outgoing → incoming |
| Graph | `[` / `]` | — | Local-graph depth − / + |
| Graph | `Space` (on node) | — | Expand depth+1 neighbours |
| Graph | `e` | — | Toggle incident-edge labels (pane-scoped; differs from preview `e` intentionally) |
| Graph | `c` | — | Cycle clustering colours: community → tag → folder → none (community only if shipped, §3.5) |
| Graph | `g` | — | Toggle local ↔ global graph |
| Graph | `?` | — | Help overlay (incl. loaded config source(s)) |
| Graph | `m` | — | Minimap toggle (if shipped, §3.5) |

`gg`: first `g` arms pending state (cleared by `Esc` or timeout — timeout value implementation's, must exist); second `g` = top; `G` alone = bottom (preview/files).

## 7. Unverified / implementation research items (non-blocking)

Verify during implementation with primary sources (`AGENTS.md` convention: cite, mark unverified explicitly); report divergences to coordinator rather than silently substituting:

1. **Syntax-highlighting crate** for ratatui 0.30 buffers: none verified in research. Pick candidate, verify version/API/language coverage evidence, else plain-style fallback (§3.3/§4.3).
2. **Pure-Rust Louvain/Leiden:** none verified; `petgraph` has no community detection (research §4.4/§7.11). Own minimal implementation or documented deferral (decision 6).
3. **Graph performance/legibility numbers:** ~500 live / ~1000 static caps and ~300 ms reload are `graf`-derived estimates & research targets, not kiwilib measurements (research §7.1–7.2). §9 validation decides if caps hold.
4. **Force-layout crate** (`fdg-sim` per research §1, used by `graf`) vs own Barnes–Hut: verify ratatui-0.30 compatibility at implementation time.

## 8. Out of Scope (Deferred)

User-deferred (future spec stubs, not V1 requirements):

1. Vault statistics.
2. Web server with beautiful interface.
3. UI customizations (themes, settings UI, keybinding remaps).
4. Add notes with headless mode.
5. Export vault as compressed tar / zip archives.
6. Export vault statistics.

Also deferred, each via its own delta spec when pulled in: embedded `tui-textarea-2` editor; in-app rename/move refactor with link rewriting; unlinked-mention backlinks; command palette (`>`); transclusion/embed expansion; full-text search (ripgrep/tantivy/SQLite FTS5); image rendering; Louvain community mode if deferred under decision 6.

Anything not in §§1–6 is out of V1 even if convenient during implementation. Park new ideas here via delta spec, not by expanding scope mid-build.

## 9. Testing & validation notes

- Test dir is `tests/` per `AGENTS.md`; Cargo auto-discovers tests there.
- **Acceptance coverage:** every Given/When/Then in §3 and every row of §5 gets at least one automated or scripted manual check; state up front which checks are automated vs manual-verification steps.
- **Realtime tests:** external create/edit/delete/rename while running; atomic-save (temp+rename) burst; edit-while-`$EDITOR`-open no-clobber; editor non-zero exit.
- **Synthetic-scale graph validation (required, decision 2/Q6):** generate synthetic vaults of 200 / 500 / 1,000 / 5,000 notes with realistic link density; measure/report open time, pan/zoom responsiveness, tick behavior at caps, label legibility. Caps that fail validation are reported to coordinator with data — spec numbers are estimates until this runs (research §7.1).
- **Reload latency:** measure debounce+reparse end-to-end against the ~300 ms target; report actuals.
- **Rename sweep verification:** binary name, config paths (`.kiwilib`, `~/.config/kiwilib`), docs references, help/status text all say `kiwilib`; `research/` untouched; no stale `tui-wiki` in shipped surfaces (historical research file excepted).
- **Config tests:** precedence matrix (global-only / local-only / both / neither), vault-location precedence (`--vault` > launch-directory local `vault` > global latest-vault record), picker write targets (global default vs `--local`), latest-vault behavior (auto-open valid; missing path and not-a-directory error paths offer re-pick; first run shows picker), latest-vault record updated on every successful open, empty vault opens with empty states, `--vault` without a value exits non-zero, unknown-key error, loaded-source display.
- No CI/test commands are established yet in this repo (`AGENTS.md`); implementation phase establishes them and updates `AGENTS.md` accordingly (coordinator-owned edit, not spec'd here).

## 10. Phased delivery order (within V1)

1. **MVP slice:** rename → `config` (load/merge/errors/loaded-source display, vault selection: latest-vault auto-open with picker fallback) → `vault-index` core (scan/parse/index/backlinks, no watcher) → `preview` (own `pulldown-cmark` renderer, plain code style) → `navigation` basics (panes, arrows + Vim keys, `Tab`, quit/escape rule). *Exit: open a real vault, read notes, follow wikilinks, backlinks pane correct.*
2. **Realtime + edit:** `notify` watcher/debounce/per-file reindex; preview auto-reload; `edit` (`$EDITOR` lifecycle, no-clobber, create-from-unresolved). *Exit: external edit reflects everywhere without restart; `$EDITOR` round-trip never clobbers.*
3. **Local graph:** depth 1–2 ego graph, background FR physics, braille render, keyboard/mouse selection, zoom/pan/fit, depth + tag/direction filters. *Exit: ~150-node local graph interactive; every action mouse-free (research §6 Phase 3 criteria).*
4. **Global graph + labels + clustering + highlighting:** global view with caps/static policy, unresolved/orphan filters, edge-label rule, tag/folder clustering (+ Louvain iff verified, §7), minimap/status line, highlighting-crate verification or documented fallback. *Exit: 1,000+ node vault opens/pans without physics stalls; cluster colours toggle; edge labels legible on selected node.*
5. **Hardening:** §5 states complete; resize/small-terminal behavior; synthetic-scale + latency validation runs (§9); rename-sweep verification; docs/help match shipped behavior exactly.

Spike guidance (research §6 Phase 0) is implementation's choice; the phases above are delivery commitments, not internal task plans.

## 11. Judgment calls recorded in this spec

- **Latest-vault recording (user decision, decision 12):** the rule is "choose the latest vault unless specified", so an explicitly selected vault (`--vault` or picker) becomes the latest vault on successful open. The record lives in the global config (`~/.config/kiwilib/config.toml`, `vault` field) and is updated on every successful open — including auto-open of the same vault and picker saves made with `--local` (which additionally write the chosen vault's `.kiwilib/config.toml` per decision 3). Vault-location precedence is stated once in §3.1: `--vault` > launch-directory local `vault` > global latest-vault record > picker.
- **`--vault` scope:** it overrides which vault opens for the session (and is recorded as latest), but does not rewrite other config fields and adds no other CLI surface. If implementation finds a conflict with the picker flow, flag to coordinator rather than expanding CLI.
- **Quit semantics:** `Esc` never quits and always cancels the innermost transient/pending key; `q` closes a transient if one is open, else quits from a root pane; in text prompts (find/quick-open) printable keys including `q` are literal input. One rule, stated once (§6), applied uniformly.
- **`e` key reuse:** preview `e` = edit; graph `e` = toggle edge labels. Pane-scoped by design (decision 9), not a conflict.
- **Config future-section rule:** if the V1 schema ends up with no nested/versioned sections where unknown keys could hide, §3.1's ignore-rule is vacuous; implementer notes that rather than inventing a versioning scheme.
- **Minimap (`m`):** desirable V1, but the only graph feature explicitly cuttable within V1 — and only by coordinator decision (§3.5), never silently.
- **Error presentation:** blocking screen vs non-zero exit for invalid config is implementer's pick (§3.1) provided it's tested and documented; all other §5 states are in-app and non-fatal.
