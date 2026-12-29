# Spec Delta: kiwilib v1.1 — Panel Focus, Editor Access, and List Rendering

Status: handed-off

## 1. Objective

v1.1 improves focus and editing workflows after V1 and fixes a Markdown preview defect. It adds three related capabilities:

1. **Maximize a panel** — expand the focused panel to the full content area (for example, a full-window graph), then restore the previous layout.
2. **Edit from any panel** — open the note selected or displayed in the current panel in `$EDITOR`.
3. **Hide/show panels** — remove chosen panels from the layout so the remaining panels can use the space.

It also fixes a list-rendering defect where preview output can show a marker-only list line that is not present in the note source.

This is a delta to the handed-off baseline:

- `docs/specs/SPEC-kiwilib-v1.md` (Status: handed-off, do not edit)
- `docs/specs/capability-map.md` (Status: handed-off, do not edit)
- `docs/specs/SPEC-bugfix-graph-preview-nav.md` (Status: handed-off, do not edit)

This delta does not replace those specs. It changes only the behaviors stated below; all other V1 behavior and acceptance criteria remain in force.

## 2. Current Behavior (baseline)

- The main layout contains four panes: Files (left), Preview (center), Graph (top right), and Backlinks (bottom right), plus a status line. There is no maximize or hide/show control. The full graph is still rendered inside the fixed Graph pane.
- Preview renders Markdown with kiwilib's own renderer over `pulldown-cmark`. Lists are rendered with `- ` or ordered-number markers.
- `$EDITOR` support already exists: Preview `e` launches the resolved editor on the open note, and the unresolved-link creation flow launches it on a created note. There is no way to launch the editor from Files, Graph, or Backlinks.
- V1 navigation requires keyboard access and mouse equivalents for actions, keyboard-only pane focus cycling with `Tab`/`Shift+Tab`, and `Esc`/`q` overlay semantics.
- V1 config contains no UI/layout settings; state such as Files-tree collapse is session-only.

Reported preview defect:

- A note with adjacent list items can show an extra marker-only line between them (for example, `-` on a line by itself) even when the source does not contain an empty list item. The extra line varies with blank-line/spacing structure in the source.

## 3. New Behavior

### 3.1 Preview: no phantom list markers

**Intent:** list markers in the preview correspond one-to-one with source list items. Source whitespace may affect vertical spacing but must not create a list item.

**Acceptance criteria:**

- Given adjacent tight list items:

  ```md
  - text1
  - text2
  ```

  when rendered, then the preview contains exactly two unordered marker lines (`text1` and `text2`) and no marker-only line between, before, or after them.

- Given a loose list with a blank line between items:

  ```md
  - text1

  - text2
  ```

  when rendered, then the preview still contains exactly two marker lines. Inter-item vertical spacing is allowed (including a blank line), but no extra `-` or other list marker may be rendered for the blank line.

- The same rule applies to ordered lists (no invented `1.`/`2.` line), nested lists, and lists whose items contain multiple paragraphs, blockquotes, or code blocks. List numbering remains continuous across items.
- Given a source list item that genuinely has no content after its marker, when rendered, then that real item remains one marker line (it is not removed or merged with a neighbour), and no additional marker is emitted for surrounding blank lines.
- List rendering must not change link/tag/embed rendering, link hit regions, or code-block rendering.

**Regression tests:** Add tests in `tests/preview.rs` (or `tests/preview_spacing.rs`) covering tight lists, loose lists, ordered lists, nested lists, and a marker-only source item. The loose-list test must fail against the reported defect and pass after the fix.

### 3.2 Maximize the focused panel

**Intent:** the user can devote the whole content area to one panel, especially a full graph or long preview, without losing their place or layout.

**Acceptance criteria:**

- From a root pane (no overlay open), pressing `z` toggles **maximize** on the currently focused, visible panel for every panel (Files, Preview, Graph, Backlinks). Maximizing Graph is the full-graph mode; no separate graph view state is introduced and the existing local/global graph toggle and scaling caps remain unchanged.
- While maximized, the panel occupies the entire content area above the status line. Other panels are not displayed and consume no space; the status line remains visible. The active panel's title or status area clearly indicates maximized state and the restore action.
- Pressing `z` again restores the normal layout with:
  - the same panel focused;
  - the same hidden/visible panel set as before maximizing;
  - each panel's logical state preserved, including Files selection and tree collapse state, Preview note and approximate scroll position, Graph view (local/global), filters, selection, zoom/pan, and Backlinks selection.
- While maximized, `Tab` and `Shift+Tab` cycle focus among the currently visible panels and keep maximize active, displaying the newly focused panel full-area. Hidden panels are skipped. If only one panel is visible, `Tab`/`Shift+Tab` do not change the displayed panel.
- When only one panel is visible, the normal layout already gives it the full content area; `z` is a no-op (no separate maximize state with no visible change).
- Existing global actions and overlays continue to work while maximized: help, quick-open, rescan, find-in-preview where applicable, Panels overlay, and edit. The active panel's own keybindings apply in the usual way.
- A cross-pane navigation action from a maximized panel (for example, `Enter` on a Graph node or a Backlinks row, or confirming quick-open) displays the destination (Preview) as the maximized panel. Exiting maximize afterward restores the normal layout with that destination panel focused.
- Maximize changes only layout state: it never changes which panels are hidden/visible, never edits files, and never restarts or reconfigures graph physics except as required by the existing rendering/resize behavior.
- Resizing the terminal while maximized redraws correctly. Existing minimum-size behavior and graph scaling caps are preserved.

**Keyboard binding:** `z` (unmodified) toggles maximize/restore from a root pane. Existing panel bindings, including Graph `m` (minimap), `e` (edge labels), and Preview `e` (edit), are unchanged.

### 3.3 Open the current note in `$EDITOR` from any panel

**Intent:** the editor is available from whichever panel the user is working in, using the note that panel points at.

**Target rule:**

| Focused panel | Target note |
|---|---|
| Files | The selected note row. A selected directory row has no edit target. |
| Preview | The currently open note. |
| Graph | The selected resolved note node. An unresolved node has no edit target. |
| Backlinks | The selected/highlighted linking note. |

**Acceptance criteria:**

- From a root pane, pressing `E` (Shift+e) launches `$EDITOR` on the target defined above from Files, Preview, Graph, or Backlinks. This also works while a panel is maximized.
- If the focused panel has no edit target (empty pane, directory row, unresolved Graph node, no selection), kiwilib shows a visible status message and launches no editor; it does not suspend/restore the terminal and does not create a file. Existing create-from-unresolved behavior remains unchanged and is not triggered by `E`.
- Existing lower-case `e` bindings are not changed: Preview `e` continues to edit the open note; Graph `e` continues to toggle incident-edge labels.
- The launch lifecycle, editor resolution order, shell-splitting, terminal suspend/resume, no-clobber rule, and non-zero-exit reporting remain exactly as specified in V1 §3.4. v1.1 adds only the universal invocation and target rule.
- After the editor exits (zero or non-zero), kiwilib re-initializes the TUI and reloads the vault/index from disk. All panels reflect the updated file. Focus, maximize state, hidden/visible panel set, and each panel's selection/scroll are preserved where the referenced item still exists; stale selections fall back to the panel's existing empty/invalid-selection behavior without crashing.
- If the edited file was deleted or renamed while the editor was open, kiwilib follows existing missing/deleted-note behavior and remains responsive; no clobbered file is written by kiwilib.
- Help text lists the universal `E` action and makes clear that the per-pane target follows the active panel.

### 3.4 Hide/show panels and reflow

**Intent:** the user can remove one or more panels from the layout for a custom focus setup, then restore them without restarting.

**Acceptance criteria:**

- Pressing `v` from a root pane opens a **Panels** overlay (or equivalent panel chooser) listing Files, Preview, Graph, and Backlinks with their current visible/hidden state. `Esc` or `q` closes the overlay without quitting the app, following V1 overlay semantics.
- In the Panels overlay, keys `1`, `2`, `3`, `4` toggle visibility for Files, Preview, Graph, Backlinks respectively. The overlay stays open after a toggle so multiple panels can be changed. Making a change updates the overlay state immediately.
- The last visible panel cannot be hidden. Attempting to hide it leaves it visible and shows a visible message (in the overlay); the app never reaches a zero-panel layout.
- Hiding a panel removes it completely from the normal layout: no empty column, row, border, or placeholder is left behind. Showing a panel restores it in its standard position:

  - Files is the left column.
  - Preview is the center column.
  - Graph is the upper pane of the right column.
  - Backlinks is the lower pane of the right column.

- Remaining panels reflow into freed space while preserving that structure and ordering. At minimum:
  - hiding Files gives its width to the remaining columns;
  - hiding Preview gives its width to the remaining columns;
  - hiding Graph or Backlinks lets the remaining right-column pane use the full right-column height;
  - hiding Graph and Backlinks gives their width to the remaining Files/Preview area;
  - when only one panel is visible, it uses the full content area.
- No visible panel is rendered at zero size at a supported terminal size. Hidden panels have no interactive area.
- If the focused panel is hidden, focus moves to the next visible panel in the cycle order Files → Preview → Graph → Backlinks (wrapping). If a non-focused panel is hidden, focus does not move. Showing a hidden panel does not move focus.
- If the maximized panel is hidden from the Panels overlay, maximize ends and focus moves to the next visible panel. Hiding other panels while maximized does not end maximize.
- `Tab` and `Shift+Tab` cycle only through visible panels, skipping hidden ones. A panel that is hidden and later shown returns to the cycle.
- While hidden, a panel retains its logical state (current note, scroll/selection, graph view/filters/zoom, tree collapse state) and is kept up to date from the index; when shown again it displays current disk/index state rather than stale content.
- **Cross-pane navigation reveals its destination.** When an action opens a note in Preview (quick-open result, Files open, Backlinks open, Graph open, or following a link), Preview becomes visible if it was hidden and receives focus. If a panel is maximized, that destination is shown maximized. Other hidden panels remain hidden. This is the only automatic change to the visibility set.
- Visibility is session-only: on restart all four panels are visible and no panel is maximized. It is not written to config. Maximize and visibility are independent: maximizing does not alter the visibility set, and restoring from maximize does not reveal hidden panels.
- Panel titles and the status line expose the new controls sufficiently for discoverability; the Help overlay lists `z`, `E`, and `v` and their mouse equivalents.

**Keyboard bindings:** `v` opens the Panels overlay; `1`–`4` toggle visibility while it is open. These bindings apply only at root level or inside the Panels overlay and do not alter existing bindings in other overlays or prompts.

### 3.5 Mouse controls and discoverability

**Intent:** the new layout and editor actions are available by mouse as well as keyboard, and hidden panels remain recoverable without knowing a keybinding.

**Acceptance criteria:**

- Each visible pane's title bar has a clickable maximized/restore control that performs the same action as `z` for that pane. When only one panel is visible, the control is inert (matching the no-op rule).
- A visible pane with an edit target has a clickable title-bar edit control that performs the same action as `E` for that pane. Clicking a disabled/non-target edit control shows the same status message as `E` and launches nothing.
- A clickable **Panels** control in the status line opens the Panels overlay. In the overlay, each panel row is clickable to toggle its visibility (with the same last-panel guard and messages as keyboard toggling). This control remains reachable even when panels are hidden.
- Clicking a title-bar control does not also trigger pane focus/selection actions on the pane content. Existing mouse behavior — pane click-to-focus, Files click/select/open, Preview link click, Graph select/drag/pan/zoom/double-click, Backlinks click/open, wheel scrolling — is unchanged.
- New controls are labeled or accompanied by enough text/symbols to identify their action. Help lists the equivalent keyboard bindings.

## 4. Boundaries

### Always

- Preserve all V1 behavior not explicitly changed here, including config schema, vault selection, indexing, watcher, preview link handling, graph scaling caps and background simulation, no-clobber editing, and quit/escape semantics.
- Keep handed-off specs unchanged. This file is the only new product spec for v1.1.
- Treat hidden/maximized layout and panel logical state as in-memory session state only.
- Keep the editor launch implementation and resolution rules unchanged; only add entry points and target selection.
- Keep focus on a visible panel; never allow zero visible panels.
- Update Help/status text to match shipped behavior exactly.

### Ask first

- Persisting visibility, maximize state, or workspace layouts in config or on disk.
- Adding any new config key or CLI flag.
- Changing any existing keybinding, especially lower-case `e` in Preview or Graph, Graph `g`, `m`, or `a`, or V1 quit/escape rules.
- Adding a new dependency or changing the editor resolution order.
- Changing the baseline column proportions, pane ordering, or graph layout/scaling behavior beyond the reflow rules in §3.4.

### Never

- Edit `SPEC-kiwilib-v1.md`, `capability-map.md`, or `SPEC-bugfix-graph-preview-nav.md`.
- Introduce an embedded editor, in-app text editing, in-app file management, or autosave.
- Add themes, settings UI, keybinding remaps, workspace persistence, or other deferred V1 items under the guise of v1.1.
- Launch a shell through the editor command, write to a note while the editor owns it, or create a file implicitly from `E`.
- Allow a hidden panel to retain a visible layout gap or interactive hit area.
- Change graph force-physics caps, static-layout thresholds, Windows/Unix terminal behavior, or CI/DevOps configuration in this delta.

## 5. Success Criteria

- Every acceptance criterion in §3.1–§3.5 is met and can be demonstrated by an automated test or a recorded manual check.
- The preview list regression tests required by §3.1 exist and pass, covering tight, loose, ordered, nested, and marker-only source cases.
- State/layout logic extracted for panel visibility, maximize, focus cycling, hidden-target reveal, and editor target selection has unit tests where practical.
- Manual QA covers at least:
  - `z` maximize/restore on every panel, including full Graph, with state preserved;
  - `Tab` cycling while maximized and with hidden panels;
  - every non-empty visibility combination (or an equivalent systematic matrix) with no empty gaps or zero-size panes;
  - hiding the last panel blocked, hiding the focused panel, hiding the maximized panel, and restoring hidden panels via keyboard and mouse;
  - cross-pane navigation to a hidden Preview and from a maximized panel;
  - `E` from every panel with a valid target, plus no-target/directory/unresolved cases;
  - editor round-trip success and non-zero exit from a non-Preview panel, with layout/focus/state preserved;
  - terminal resize during maximize and hidden-panel layouts;
  - existing mouse interactions not regressed.
- Existing automated checks pass: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo build --release` (toolchain per `AGENTS.md`).
- Help overlay and status/title indicators match shipped bindings and controls.
- No handed-off spec is modified.

## 6. Out of Scope (Deferred)

- Persisted layouts/workspaces, named presets, or restoring layout on next launch.
- User-defined pane proportions, reordering, left/right swapping, or arbitrary tiling.
- Thin “collapsed” panel handles; v1.1 hides a panel fully or shows it normally.
- Multiple preview tabs, split previews, or multiple simultaneous editor targets.
- Opening folders, assets, or unresolved targets in the editor from `E`.
- An embedded editor, modal editing, autosave, or any in-app file create/rename/delete operation beyond existing V1 behavior.
- Per-pane font/zoom changes; “upscale” means maximize the panel, not scale text.
- Mouse context menus, drag-to-resize panes, or drag-to-reorder.
- Changes to graph layout, clustering, edge semantics, filtering, scaling caps, or full-text search.
- Config keys, CLI flags, themes, keybinding remaps, or settings UI.
- CI/DevOps workflow changes (separately gated).

## 7. Assumptions

- “Upscale a particular panel” means maximize that panel to the full content area; it does not mean font scaling, per-pane zoom, or a separate graph renderer. Full graph mode is the Graph panel maximized; existing graph local/global, filter, and scaling behavior is unchanged.
- “Open file in the editor” means use the existing `$EDITOR` launch path from the note that the active panel points to. It does not add an editor picker, a file browser inside the editor flow, or a new editor engine.
- “Hide/collapse a panel” means remove the panel completely and reflow the remaining panels. A collapsed title strip is not included; a user who wants that can request it as a follow-up.
- `z`, `E`, and `v` are the default bindings. They are available at root level and do not override existing lower-case pane bindings; prompts and overlays continue to consume typed input literally.
- A genuinely empty source list item remains a visible marker line. Only markers not backed by a source item are defects. The exact user-reported note text should be added as an additional regression fixture when available; the cases in §3.1 define the required behavior regardless of that sample.
- The Panels overlay names map to fixed numbers in the order Files = 1, Preview = 2, Graph = 3, Backlinks = 4.
- Mouse parity for the new actions is provided by the title-bar maximize/edit controls and the status-line Panels control; no new mouse gestures are required. Cycling focus with `Tab` while maximized needs no separate mouse gesture beyond restoring or clicking a pane.
- Maximize and visibility state are in-memory only. No config schema change is needed for v1.1.

## 8. Confirmed Decisions

User-approved plan (v1.1 defaults):

1. **Maximize key:** `z` toggles maximize/restore on the focused visible panel; Graph maximized is full graph mode. Maximized mode permits `Tab` cycling among visible panels and preserves state on restore.
2. **Editor key:** `E` launches `$EDITOR` on the note selected/displayed by the active panel; lower-case preview `e` and graph `e` stay unchanged. No-target cases do not launch or create.
3. **Panel menu key:** `v` opens the Panels overlay; `1`–`4` toggle Files, Preview, Graph, Backlinks. Last visible panel cannot be hidden.
4. **Hide model:** hidden panels are fully removed and remaining panels reflow; state is retained logically and restored when shown.
5. **Scope:** visibility and maximize state are session-only, default all visible/unmaximized; maximize never alters the visibility set; cross-pane navigation reveals a hidden destination; destination becomes the maximized panel while maximize is active.
6. **Preview fix:** no phantom list markers; source list items and markers map one-to-one. Real marker-only items remain visible.

## 9. Validation / Test Notes

- Preview: add focused regression tests in `tests/preview.rs` or `tests/preview_spacing.rs` per §3.1; include at least one tight-list and one loose-list case with exact expected marker counts.
- Layout/state: extracting pure panel-layout and focus/visibility/editor-target logic makes combinations testable. Add unit tests for:
  - visible-panel reflow at representative rectangle sizes (no gaps, no zero-size visible panes, hidden panes excluded);
  - focus next/previous skipping hidden panes and wrapping;
  - last-visible hide guard;
  - hiding the focused/maximized panel;
  - cross-pane reveal of hidden Preview;
  - editor target resolution for each panel and no-target cases.
- Manual QA matrix: panels × maximize, panels × visibility, and at least one test of every acceptance bullet in §3.2–§3.5. Record terminal size and mode (normal/maximized, hidden set) for UI-only checks.
- Editor checks: use a test editor command configured via `editor` or environment per existing `$EDITOR` tests; verify terminal restore on success and non-zero exit, file reload in all panes, and preserved focus/layout.
- Run the standard gates listed in §5. Do not change CI/workflows as part of this delta.

## 10. Ownership / Handoff

- Authored by Business Analyst as a v1.1 delta spec. `Status: handed-off` on explicit coordinator/user approval; this is the final BA edit to this file.
- After handoff, BA must not edit it again; changes require a new delta spec or coordinator-routed change request.
- Implementation ownership (unchanged from V1):
  - `rust-developer`: `src/**`, `tests/**`, `Cargo.toml` only.
  - `rust-code-reviewer`: read-only review.
  - `quality-engineer`: runs fmt/clippy/test/build and reports evidence; no file edits.
  - DevOps: `.github/**`, `scripts/**` only; not engaged for this delta without explicit coordinator instruction after gates pass.
- Recommended routing: coordinator/user approves spec → `rust-developer` implements → `rust-code-reviewer` reviews → `quality-engineer` runs gates and records QA evidence (including the manual matrix in §5) → coordinator reports results. Any needed spec change goes back through a new delta/change request, never a silent edit to handed-off specs.

## 11. Open Questions

No blocking open questions. One non-blocking input is requested: the exact source text that produced the reported phantom list marker, so it can be added as an additional regression fixture. The acceptance criteria in §3.1 apply regardless.
