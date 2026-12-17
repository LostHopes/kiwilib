# Spec Delta: Graph/Preview/Navigation Bugfix & UX Improvements

Status: handed-off

## 1. Objective

Address user-reported V1 bugs and small UX improvements discovered after the V1 handoff, without expanding kiwilib into new product areas. This delta covers: graph motion/clickability defects, a Markdown preview spacing defect around links, clearer heading-vs-link styling in preview, a collapsible folder tree in the Files pane, an explicit `Ctrl+Space` fuzzy-search binding (with `Ctrl+P` fallback), and an explicit non-`.md` ignore rule for index/tree/search/graph inputs.

This is a delta to the handed-off baseline:
- `docs/specs/SPEC-kiwilib-v1.md` (Status: handed-off, do not edit)
- `docs/specs/capability-map.md` (Status: handed-off, do not edit)

This delta does not replace those specs; after implementation ships, the owner (per handoff rule) folds the outcome back into the baseline spec/version as appropriate.

## 2. Current Behavior (baseline)

- Graph explorer: local default view (depth 1-2) + global view, force-directed layout, background simulation, braille canvas, mouse click select/double-click open, drag pan/node, keyboard selection (`hjkl`/arrows), zoom/pan/fit/filters per `SPEC-kiwilib-v1.md` §3.5/§6. Scaling caps: live physics <=~500 nodes, slower tick 500-1000, static/precomputed >1000; local depth 1-2 default.
- Preview: own Markdown renderer over `pulldown-cmark` (`src/preview.rs`) renders headings/lists/quotes/tables/code/links/tags; links are styled and clickable (`src/ui.rs` activates link targets). Headings are bold and colored by level (`H1` Magenta, `H2` Cyan, `H3` Green, other Blue); note links are Cyan underlined, external links Blue underlined, unresolved Red underlined, tags Green, attachments Yellow underlined.
- Files pane: flat list of notes (`title (id)`) with `j/k`/arrows/`gg`/`G`/`Ctrl-d`/`Ctrl-u`, `Enter` opens, mouse click selects, double-click opens.
- Search/open: `Ctrl+P` opens in-memory fuzzy quick-open (title/path/tag) per §3.6/§6; graph `f` shares quick-open. No `Ctrl+Space` binding.
- Vault scan/index (`src/index.rs`) currently scans for `*.md` files (case-insensitive `.md` extension check) and skips hidden dirs / `node_modules`; behavior is not stated explicitly in this delta's user-facing acceptance before this change.

Observed user-reported defects (to be reproduced/confirmed by QA matrix below):
1. "Graph flickering exist, it rotates by itself"
2. "I don't see and I can't click to all other nodes"
3. Markdown link loses preceding space in preview: `Sometext [Link]` renders as `SometextLink` (expected `Sometext Link`).

## 3. New Behavior / Change Scope

### 3.1 Bug: Graph flicker / self-rotation / not-all-nodes-clickable

**Intent:** the graph is readable and stable when idle, and every visible node is reachable/selectable by the supported input methods.

**Required QA repro matrix (must be executed and recorded before closing this bug):**

| Dimension | Cases |
|---|---|
| View | Local (default, depth 1-2) and Global |
| Node count | small (~10), medium (~150), at live-physics cap boundary (~500), above static cap (>1000, synthetic) |
| Terminal/size | typical (e.g. 120x40), small-but-supported, resized during session |
| Selection/input | mouse click-hit, mouse drag pan, mouse wheel zoom, keyboard selection (`hjkl`/arrows), `Enter` open, `a` auto-fit |
| State | idle (no input, no vault change, no filter/view change), during active interaction, after filter/view change, after external file change/reload |

For each failing case record: view, node/edge count, terminal size, whether simulation mode is live/static (status/title), exact symptom, and whether nodes are offscreen vs onscreen-but-not-hittable.

**Acceptance criteria:**

- Given a graph in a stable state (no user input, no vault change, no filter/view change), when the simulation has settled (or layout is static per cap), then node positions do not continuously rotate/drift and the graph does not visibly flicker frame-to-frame.
- Given live-physics mode is active (<=~500 nodes per §3.5), when the layout is settling, then motion is smooth/limited to settling; it stops within a bounded settle period after the last topology/interaction change. A user action that does not change graph topology or node pinning (e.g. moving selection focus, scrolling preview) must not restart physics/re-layout.
- Given >1000 nodes, then layout is static/precomputed and there is no live simulation tick causing motion (§3.5 cap preserved). Given 500-1000 nodes, behavior follows the existing "slower tick acceptable" cap; no continuous uncontrolled rotation at idle.
- Given any node that is visible in the current (filtered) graph view, when the user clicks it (mouse) or navigates to it by keyboard selection, then it becomes selected; double-click/`Enter` opens the note when it is a note node (existing behavior). (Coordinator-confirmed.)
- Given nodes exist outside the current viewport (common in global view / zoomed-in local view), then the user can reach them via pan/zoom/auto-fit (`a`) and/or keyboard selection; nodes are not considered "missing" solely because they are offscreen. Auto-fit (`a`) must frame all currently visible graph nodes.
- Given local view is default (depth 1-2) and global view is toggled (`g`), then node visibility/clickability follows the active filter/view; filtered-out nodes remain hidden and are not clickable. (Coordinator-confirmed.)
- The fix must not regress §3.5 scaling caps, background-thread simulation rule (no UI-thread blocking), node-position persistence by note ID across reloads where topology is unchanged, or existing graph key/mouse bindings.

**Non-goal / diagnosis note:** this spec defines observable behavior and repro evidence; it does not mandate a root cause. Implementer must include a short root-cause note in the PR/commit message or handoff summary (evidence-based).

### 3.2 Bug: Markdown link loses preceding space in preview

**Intent:** inline Markdown links/wikilinks render with the same surrounding whitespace as the source text.

**Acceptance criteria:**

- Given source text `Sometext [Link](B.md)` (or equivalent rendered inline link form), when rendered in preview, then the visible text preserves the space: `Sometext Link` (no collapsed/missing space).
- Given source text containing a wikilink with preceding text, e.g. `Sometext [[B]]`, when rendered, then a space is preserved before the wikilink label (unless source has no space).
- Given source text containing an embed/tag adjacent to text, when rendered, then existing whitespace behavior remains correct (no double spaces introduced, no missing spaces where source has one).
- A regression test is added in `tests/preview.rs` that fails before the fix and passes after. It must cover at minimum: a standard Markdown link preceded by a space; a wikilink preceded by a space. (Tag/embed adjacency may be covered by an additional assertion in the same test or a sibling test.)
- The fix must not change link target resolution, link activation hit regions, or code-block rendering.

### 3.3 Feature: Header color distinct from link color

**Intent:** headings are visually distinguishable from links at a glance.

**Current conflict (grounded):** H2 uses Cyan (same family as note-link Cyan) and H4 uses Blue (same as external-link Blue). Heading styles are bold but color also collides.

**Acceptance criteria (concrete style, coordinator-confirmed):**

- Headings use a distinct heading palette that does not reuse note-link/external-link primary colors for the same role. Required palette:
  - H1: Magenta + Bold (unchanged)
  - H2: LightMagenta + Bold (changed; no longer Cyan)
  - H3: Green + Bold (unchanged)
  - H4/H5/H6: LightBlue + Bold (changed; no longer Blue)
- Note links remain Cyan underlined; external links remain Blue underlined; unresolved remain Red underlined; attachments remain Yellow underlined; tags remain Green (non-heading context). Code block style remains DarkGray background.
- Given a preview containing `## Heading` and a `[[Note Link]]`, when rendered, then the heading text color/style is visibly different from the note-link style.
- Existing preview tests remain valid except where they explicitly assert the old heading color (update only if such test exists); add/adjust a focused test only if the preview test harness can assert styles cleanly. Otherwise document the manual visual check in QA notes.

### 3.4 Feature: Collapsible folder tree in Files pane

**Intent:** users can browse notes by folder structure and collapse/expand folders.

**Acceptance criteria (coordinator-confirmed):**

- The Files pane presents vault notes as a folder/file tree rooted at the vault (virtual root not shown as a note). Example shape:

  ```text
  dir1/
    note1
    note2
  dir2/
    note3
    note4
  ```

- Directories are derived from note relative paths (`/` separators). Empty directories are not required to be shown (only directories containing indexed notes, directly or indirectly).
- Each directory row is collapsible/expandable. Collapsed state hides descendants; expanded state shows direct children.
- Default state: **all directories expanded by default** on initial open/rebuild. (Coordinator-confirmed.)
- State scope: **session-only** (not persisted to config). (Coordinator-confirmed.)
- Controls (must not conflict with existing bindings; coordinator-confirmed as proposed):
  - **`Enter` on a directory row:** toggle collapse/expand.
  - **`Enter` on a note row:** open note in Preview (existing behavior preserved).
  - **`Space` on a directory row (Files pane focused):** toggle collapse/expand.
  - **`Space` on a note row (Files pane focused):** no-op (must NOT open editor, must NOT trigger graph expansion).
  - **Left click on a directory row:** toggle collapse/expand.
  - **Left click on a note row:** select note (existing).
  - **Double-click on a note row:** open note (existing).
  - **Double-click on a directory row:** toggle collapse/expand (acceptable; single-click toggle is required).
- Existing Files-pane navigation remains: `j/k` or arrows move selection across visible rows (dirs + notes), `gg/G`, `Ctrl-d/u`, `Tab/Shift+Tab` focus behavior unchanged.
- Selection remains valid after collapse/expand: if the selected row becomes hidden by collapsing an ancestor, selection moves to the collapsed ancestor directory row.
- The flat note lookup/open behavior (quick-open, backlinks jump, graph open) continues to open the correct note; Files tree reflects the same underlying index.
- Empty vault still shows the existing explicit empty state.

**Out-of-scope for this feature:** creating/renaming/moving folders/files in-app; persisting tree state; drag-and-drop; file icons beyond simple text markers.

### 3.5 Feature: Fuzzy search binding `Ctrl+Space` (fzf-like) with fallback

**Intent:** provide the requested `Ctrl+Space` binding for fuzzy page search while preserving existing quick-open behavior.

**Acceptance criteria (coordinator-confirmed):**

- `Ctrl+Space` opens the fuzzy quick-open overlay (same behavior as existing `Ctrl+P`).
- `Ctrl+P` remains supported as a fallback where `Ctrl+Space` is swallowed by the terminal (some terminals send NUL). No regression for `Ctrl+P`. (Coordinator-confirmed.)
- Graph `f` continues to open quick-open per existing spec.
- "Fzf-like" minimum for this delta means: fuzzy matching/ranking over note title, path/id, and tags; results update as the user types; `Enter` opens selected result; `Esc` cancels; arrows / existing prompt navigation work as already specified.
- The quick-open overlay title/help text may mention both bindings where practical; help overlay must list `Ctrl+Space` and `Ctrl+P` (fallback note acceptable).
- No new full-text search/index dependency is introduced (decision 8 preserved).

### 3.6 Rule: Ignore non-`.md` files for wiki index/tree/search/graph

**Intent:** non-Markdown files are not wiki notes and must not pollute the note index, Files tree, quick-open, or graph.

**Acceptance criteria (coordinator-confirmed new requirement):**

- Vault scan/index picks up only `*.md` note files (case-insensitive `.md` extension policy, consistent with existing implementation). Non-`.md` files are ignored by the index.
- Non-`.md` files are not shown in the Files tree.
- Non-`.md` files are not included in quick-open results.
- Non-`.md` files are not parsed for wikilinks/tags/frontmatter as notes.
- Non-`.md` files are not rendered as graph note nodes and do not create graph edges as source notes.
- If an existing Markdown note references a non-`.md` asset by path/name, the reference may remain a link/render concern only insofar as already supported (e.g. rendered as an attachment/external-style link target per existing behavior); the non-`.md` file itself is not an indexed note and is not added to Files/quick-open/graph as a note.
- Watcher/rescan events for non-`.md` files must not create phantom indexed notes.

**Assumption (edge case):** "Non-`.md`" means any file whose extension is not `.md` (case-insensitive). Files with no extension and files like `.txt`, `.png`, `.pdf`, etc. are ignored by note indexing. Hidden directories/files already excluded by scan rules remain excluded.

## 4. Boundaries (delta)

- **Always:** keep `SPEC-kiwilib-v1.md` and `capability-map.md` unchanged (handed-off). Add new delta/change-request docs only. Keep changes within V1 product shape (no web server, no settings UI, no embedded editor, no full-text search engine).
- **Ask first:** any change that would alter §3.5 graph scaling caps, config schema, or keybindings beyond the bindings named here; any decision to persist tree-collapse state in config.
- **Never:** silently edit handed-off specs; silently expand scope into deferred V1 items (§8 of original spec); introduce ripgrep/tantivy/FTS dependency for this delta.

## 5. Success Criteria

- All acceptance criteria in §3.1-§3.6 pass.
- `tests/preview.rs` contains the Markdown-link-preceding-space regression (and wikilink-preceding-space case) and passes.
- Existing automated tests still pass (`cargo test`); `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo build --release` pass per AGENTS.md.
- QA repro matrix for §3.1 is executed and recorded (manual evidence acceptable where UI behavior cannot be fully asserted by unit tests).
- No handed-off spec file is modified.

## 6. Out of Scope (Deferred)

- Persisting Files-pane collapse state across sessions (would require config/schema decision).
- File/folder management (create/rename/move/delete) in Files pane.
- Full-text content search (ripgrep/tantivy/FTS5) — remains deferred per original §8.
- Graph semantic/layout redesign beyond fixing the reported defects.
- Community/Louvain clustering.
- Image/attachment preview rendering.
- Any DevOps/CI workflow changes (gated; see change-request note).

## 7. Assumptions

- "Fzf-like" is interpreted minimally as fuzzy quick-open over title/path/tag with responsive incremental filtering, not as shelling out to `fzf` and not as full-text content search.
- `Ctrl+Space` is added as an alias for the existing quick-open (Ctrl+P remains canonical/fallback). Some terminals swallow Ctrl+Space (NUL); Ctrl+P is the supported fallback.
- Files-pane tree default is all expanded; collapse state is session-only.
- The heading color change is limited to preview heading styles; it does not introduce a theme system.
- Graph "all nodes clickable" means all nodes visible in the active graph view/filter can be selected/reached; nodes filtered out by local-depth/tag/direction/orphan/unresolved rules are intentionally not shown. Offscreen nodes are reachable via pan/zoom/auto-fit/keyboard selection.
- Non-`.md` ignore rule uses case-insensitive `.md` extension matching (consistent with existing index). Non-note assets referenced from Markdown may still be surfaced as attachment/link targets by existing behavior, but are not indexed notes.

## 8. Confirmed Decisions (resolved open questions)

Coordinator-confirmed (explicit handoff):

1. **Files pane Enter on directory row:** toggle (on note row: open). Confirmed.
2. **Files pane Space on note row:** no-op. Space on directory row toggles. Confirmed.
3. **Tree default state:** all expanded by default; session-only, not persisted. Confirmed.
4. **Graph "can't click" expectation:** any node visible in current (filtered) view must be clickable/selectable; offscreen nodes reachable via pan/zoom/auto-fit/keyboard; filtered-out nodes remain hidden. Confirmed.
5. **Heading palette:** H1 Magenta+Bold, H2 LightMagenta+Bold, H3 Green+Bold, H4-H6 LightBlue+Bold; links/tags/attachments/unresolved keep existing colors. Confirmed.
6. **Ctrl+Space terminal fallback:** accept `Ctrl+P` as fallback where Ctrl+Space is swallowed (some terminals send NUL). Confirmed.
7. **Graph `f`:** keep as-is (opens quick-open). Confirmed.
8. **New requirement:** ignore non-`.md` files for vault index/tree/search/graph inputs (see §3.6). Confirmed.

## 9. Validation / Test Notes

- Add/adjust preview regression tests in `tests/preview.rs` for §3.2 (required).
- Add unit tests where practical for Files tree row model (collapse/expand, visible-row flattening, selection remap on collapse) if the implementation exposes a pure model; otherwise document manual checks.
- Add/adjust tests for non-`.md` ignore rule where practical (index/scan/quick-open inputs should not include non-md files).
- Graph §3.1: primarily manual QA per repro matrix; add deterministic tests for any pure logic extracted (e.g. hit-test mapping, "do not rebuild on selection-only" guard) where feasible.
- Run: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release`.
- Do not run/modify DevOps workflows as part of this delta; DevOps is gated (see change-request note).

## 10. Ownership / Handoff

- This delta spec is authored by Business Analyst. Coordinator gave explicit handoff for this delta spec; `Status` is set to `handed-off` as the final BA edit. BA must not edit this file again.
- After handoff, developer owns implementation and any spec status updates per team workflow. Any further spec change requires a new delta spec or a coordinator-routed change request (BA will not edit this handed-off file).
- Implementation ownership (must be respected):
  - `rust-developer`: may edit only `src/**`, `tests/**`, `Cargo.toml`. No `docs/`, no `.github/`, no `scripts/`.
  - `rust-code-reviewer`: read-only review.
  - `quality-engineer`: runs fmt/clippy/test/build and reports; no file edits.
  - DevOps: `.github/**`, `scripts/**` only — **NOT engaged now**.
- Gate: "After the quality gates were passed, I'll explicitly give instruction to coordinator to pass results, fixes or modification for DevOps to be made." No DevOps work is requested or performed before that explicit coordinator instruction.
- Recommended routing: coordinator -> rust-developer (implement) -> rust-code-reviewer (review) -> quality-engineer (gates) -> coordinator reports results; only then coordinator may involve DevOps if explicitly instructed by user.
