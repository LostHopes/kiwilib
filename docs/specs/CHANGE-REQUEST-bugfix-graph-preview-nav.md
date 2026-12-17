# Change Request: Graph/Preview/Navigation Bugfix & UX Improvements

Status: handed-off (routing note)

## Context

- Baseline specs are handed-off and unchanged:
  - `docs/specs/SPEC-kiwilib-v1.md` (Status: handed-off)
  - `docs/specs/capability-map.md` (Status: handed-off)
- This change is captured as delta spec: `docs/specs/SPEC-bugfix-graph-preview-nav.md` (Status: handed-off, final BA edit on explicit coordinator handoff).
- BA did not edit any handed-off baseline spec.

## Confirmed Decisions (coordinator)

1. Files pane: `Enter` on dir = toggle, on note = open; `Space` on dir = toggle, on note = no-op; left click on dir = toggle, on note = select; double-click note = open.
2. Tree default: all expanded by default; session-only (not persisted).
3. Heading palette: H1 Magenta+Bold, H2 LightMagenta+Bold, H3 Green+Bold, H4-H6 LightBlue+Bold; links/tags/attachments/unresolved keep existing colors.
4. Graph clickability: any node visible in current (filtered) view must be clickable/selectable; offscreen nodes reachable via pan/zoom/auto-fit/keyboard; filtered-out nodes remain hidden.
5. Ctrl+Space fallback: accept `Ctrl+P` as fallback where Ctrl+Space is swallowed (some terminals send NUL).
6. New requirement: ignore non-`.md` files for vault index/tree/search/graph inputs. Non-`.md` files are not shown in Files tree, not in quick-open, not parsed as notes for links/tags, not graph note nodes; watcher/rescan must not create phantom indexed notes. Existing Markdown references to non-md assets may remain link/render concerns only insofar as already supported; the non-md file itself is not an indexed note.

## Scope Summary (see delta spec for acceptance criteria)

- Bug: graph flicker/self-rotation + not-all-nodes-clickable (QA repro matrix required; respect SPEC §3.5 caps).
- Bug: Markdown link loses preceding space in preview (`Sometext [Link]` -> `SometextLink`); regression test in `tests/preview.rs` (markdown link + wikilink).
- Feature: distinct heading vs link colors (confirmed palette).
- Feature: collapsible Files folder tree (confirmed controls/default/session-only).
- Feature: `Ctrl+Space` fuzzy quick-open alias (keep `Ctrl+P` fallback + graph `f`).
- Rule: ignore non-`.md` files in index/tree/search/graph.

## Ownership / Routing Constraints

- `rust-developer`: may edit only `src/**`, `tests/**`, `Cargo.toml`. No `docs/`, `.github/`, `scripts/`.
- `rust-code-reviewer`: read-only review.
- `quality-engineer`: runs fmt/clippy/test/build and reports; no file edits.
- DevOps: `.github/**`, `scripts/**` only — **DO NOT ENGAGE NOW**.

## DevOps Gate (explicit, unchanged)

User instruction: "After the quality gates were passed, I'll explicitly give instruction to coordinator to pass results, fixes or modification for DevOps to be made."

No DevOps task is created/executed now. Coordinator may route to DevOps only after quality gates pass AND the user explicitly instructs the coordinator to pass results/fixes/modifications to DevOps.

## Routing (recommended)

1. Coordinator routes to `rust-developer` for implementation (src/tests/Cargo.toml only) per handed-off delta spec.
2. `rust-code-reviewer` reviews (read-only).
3. `quality-engineer` runs gates and records QA repro matrix/evidence.
4. Coordinator reports results to user.
5. Only if user explicitly instructs: coordinator passes results/fixes/modifications to DevOps.

## BA Note

Delta spec is handed-off; BA will not edit it again. Any further spec change requires a new delta spec or a coordinator-routed change request.
