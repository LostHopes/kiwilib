//! Terminal UI: state, rendering, and input handling.
//!
//! The app owns [`App`]. `app::run` drives the terminal/event loop and calls
//! into this module.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::prelude::*;
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::canvas::{Canvas, Circle, Context, Line as CanvasLine};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::config::{self, Config, LoadedConfig};
use crate::graph::{self, ClusterMode, Dir, GraphData, GraphFilters, GraphSimulation, GraphView};
use crate::index::VaultIndex;
use crate::preview::{self, LinkTarget, RenderedPreview};
use crate::watcher::WatcherHandle;

const MIN_WIDTH: u16 = 40;
const MIN_HEIGHT: u16 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pane {
    Files,
    Preview,
    Graph,
    Backlinks,
}

/// Cycle order used by Tab/Shift+Tab and focus-after-hide.
pub const ALL_PANES: [Pane; 4] = [Pane::Files, Pane::Preview, Pane::Graph, Pane::Backlinks];

impl Pane {
    fn next(self) -> Self {
        match self {
            Pane::Files => Pane::Preview,
            Pane::Preview => Pane::Graph,
            Pane::Graph => Pane::Backlinks,
            Pane::Backlinks => Pane::Files,
        }
    }
    fn prev(self) -> Self {
        match self {
            Pane::Files => Pane::Backlinks,
            Pane::Preview => Pane::Files,
            Pane::Graph => Pane::Preview,
            Pane::Backlinks => Pane::Graph,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Pane::Files => "Files",
            Pane::Preview => "Preview",
            Pane::Graph => "Graph",
            Pane::Backlinks => "Backlinks",
        }
    }

    pub fn index(self) -> usize {
        match self {
            Pane::Files => 0,
            Pane::Preview => 1,
            Pane::Graph => 2,
            Pane::Backlinks => 3,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        ALL_PANES.get(index).copied()
    }
}

/// Visible set implied by a hidden set.
pub fn visible_pane_set(hidden: &BTreeSet<Pane>) -> BTreeSet<Pane> {
    ALL_PANES
        .into_iter()
        .filter(|pane| !hidden.contains(pane))
        .collect()
}

/// Next visible pane after `current` in cycle order (wrapping). Returns
/// `current` itself when it is the only visible pane.
pub fn next_visible_pane(current: Pane, visible: &BTreeSet<Pane>) -> Pane {
    if visible.is_empty() {
        return current;
    }
    let mut candidate = current;
    for _ in 0..ALL_PANES.len() {
        candidate = candidate.next();
        if visible.contains(&candidate) {
            return candidate;
        }
    }
    current
}

/// Previous visible pane before `current` in cycle order (wrapping).
pub fn prev_visible_pane(current: Pane, visible: &BTreeSet<Pane>) -> Pane {
    if visible.is_empty() {
        return current;
    }
    let mut candidate = current;
    for _ in 0..ALL_PANES.len() {
        candidate = candidate.prev();
        if visible.contains(&candidate) {
            return candidate;
        }
    }
    current
}

/// Pure visibility toggle: updates hidden set, focus (only when the focused
/// panel is hidden), and maximize (ends when the maximized panel is hidden).
/// Err is the last-visible-panel guard message.
pub fn toggle_panel_visibility_in_set(
    hidden: &mut BTreeSet<Pane>,
    focus: &mut Pane,
    maximized: &mut Option<Pane>,
    pane: Pane,
) -> Result<(), String> {
    if hidden.contains(&pane) {
        hidden.remove(&pane);
        return Ok(());
    }
    if visible_pane_set(hidden).len() <= 1 {
        return Err("Cannot hide the last visible panel".to_string());
    }
    hidden.insert(pane);
    if *maximized == Some(pane) {
        *maximized = None;
    }
    if *focus == pane {
        *focus = next_visible_pane(pane, &visible_pane_set(hidden));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub enum Overlay {
    Help,
    Find {
        query: String,
    },
    QuickOpen {
        query: String,
        selected: usize,
    },
    Picker {
        input: String,
        selected: usize,
        entries: Vec<PathBuf>,
        message: Option<String>,
    },
    ConfirmCreate {
        source_note: String,
        link_index: usize,
        path: PathBuf,
        display: String,
    },
    Panels {
        message: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
    OpenEditor(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileRowKind {
    Dir { path: String },
    Note { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub kind: FileRowKind,
    pub depth: usize,
    pub label: String,
    pub collapsed: bool,
}

#[derive(Debug, Default, Clone)]
struct FileTreeNode {
    children: BTreeMap<String, FileTreeNode>,
    note_id: Option<String>,
}

pub fn build_file_rows(note_ids: &[String], collapsed: &BTreeSet<String>) -> Vec<FileRow> {
    let mut root = FileTreeNode::default();
    for id in note_ids {
        insert_note_path(&mut root, id, id);
    }
    let mut rows = Vec::new();
    flatten_tree(&root, 0, "", collapsed, &mut rows);
    rows
}

pub fn selection_index_after_dir_toggle(
    rows: &[FileRow],
    dir_path: &str,
    selected_before: Option<&FileRowKind>,
    selected_note: Option<&str>,
) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let toggled_dir_selected = matches!(
        selected_before,
        Some(FileRowKind::Dir { path }) if path == dir_path
    );
    let selected_note_row = selected_note.and_then(|nid| {
        rows.iter()
            .position(|r| matches!(&r.kind, FileRowKind::Note { id } if id == nid))
    });

    if let Some(note_id) = selected_note
        && selected_note_row.is_none()
    {
        let mut best: Option<(usize, usize)> = None;
        for (idx, row) in rows.iter().enumerate() {
            if let FileRowKind::Dir { path } = &row.kind
                && row.collapsed
            {
                let prefix = format!("{path}/");
                if note_id.starts_with(&prefix) {
                    match best {
                        Some((d, _)) if d >= row.depth => {}
                        _ => best = Some((row.depth, idx)),
                    }
                }
            }
        }
        if let Some((_, idx)) = best {
            return Some(idx);
        }
    }

    if toggled_dir_selected
        && let Some(pos) = rows
            .iter()
            .position(|r| matches!(&r.kind, FileRowKind::Dir { path } if path == dir_path))
    {
        return Some(pos);
    }

    if let Some(pos) = selected_note_row {
        return Some(pos);
    }

    if let Some(FileRowKind::Dir { path }) = selected_before
        && let Some(pos) = rows
            .iter()
            .position(|r| matches!(&r.kind, FileRowKind::Dir { path: p } if p == path))
    {
        return Some(pos);
    }

    Some(0)
}

fn insert_note_path(node: &mut FileTreeNode, remaining: &str, full_id: &str) {
    let mut parts = remaining.splitn(2, '/');
    let first = parts.next().unwrap_or(remaining);
    let rest = parts.next();
    match rest {
        Some(rest) => {
            let child = node.children.entry(first.to_string()).or_default();
            insert_note_path(child, rest, full_id);
        }
        None => {
            let child = node.children.entry(first.to_string()).or_default();
            child.note_id = Some(full_id.to_string());
        }
    }
}

fn flatten_tree(
    node: &FileTreeNode,
    depth: usize,
    prefix: &str,
    collapsed: &BTreeSet<String>,
    out: &mut Vec<FileRow>,
) {
    // Dirs first, then note-only leaves, both alpha. A node can be both a
    // note and a directory (e.g. foo.md and foo/bar.md) — emit the note row
    // and also a collapsible dir row for its children.
    let mut dirs: Vec<(&String, &FileTreeNode)> = Vec::new();
    let mut files: Vec<(&String, &FileTreeNode)> = Vec::new();
    for (name, child) in &node.children {
        let has_children = !child.children.is_empty();
        if has_children {
            dirs.push((name, child));
        } else {
            files.push((name, child));
        }
    }

    for (name, child) in dirs {
        let path = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };

        // If this path is also a note, emit the note row first so it remains
        // reachable/openable.
        if let Some(id) = &child.note_id {
            out.push(FileRow {
                kind: FileRowKind::Note { id: id.clone() },
                depth,
                label: name.to_string(),
                collapsed: false,
            });
        }

        let is_collapsed = collapsed.contains(&path);
        out.push(FileRow {
            kind: FileRowKind::Dir { path: path.clone() },
            depth,
            label: name.to_string(),
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            flatten_tree(child, depth + 1, &path, collapsed, out);
        }
    }

    for (name, child) in files {
        let id = child.note_id.clone().unwrap_or_else(|| {
            if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            }
        });
        out.push(FileRow {
            kind: FileRowKind::Note { id },
            depth,
            label: name.to_string(),
            collapsed: false,
        });
    }
}

pub struct App {
    pub vault_path: Option<PathBuf>,
    pub config: Config,
    pub loaded: LoadedConfig,
    pub index: Option<VaultIndex>,
    pub watcher: Option<WatcherHandle>,
    pub watcher_error: Option<String>,

    pub focus: Pane,
    pub overlay: Option<Overlay>,
    /// Session-only hidden panels (v1.1 §3.4); empty at startup.
    pub hidden_panels: BTreeSet<Pane>,
    /// Session-only maximized panel (v1.1 §3.2); equals `focus` while set.
    pub maximized_panel: Option<Pane>,

    pub files_state: ListState,
    pub file_rows: Vec<FileRow>,
    pub collapsed_dirs: BTreeSet<String>,
    pub backlinks_state: ListState,
    pub selected_note: Option<String>,
    pub preview: Option<RenderedPreview>,
    pub preview_scroll: usize,

    pub graph_filters: GraphFilters,
    pub graph_data: GraphData,
    pub graph_sim: GraphSimulation,
    pub graph_selected: Option<String>,
    pub graph_zoom: f64,
    pub graph_pan_x: f64,
    pub graph_pan_y: f64,
    pub graph_show_labels: bool,
    pub graph_cluster: ClusterMode,
    pub graph_minimap: bool,
    pub graph_last_area: Rect,
    /// One-shot initial framing: consumed by the first `draw_graph` (which
    /// knows the real pane rect), never re-armed by hide/show or reloads.
    pub graph_needs_initial_fit: bool,
    pub last_layout_area: Rect,

    pub pending_g: Option<Instant>,
    pub status: String,
    pub status_is_error: bool,

    dragging_graph_node: Option<String>,
    dragging_graph_pan: Option<(u16, u16, f64, f64)>,
    graph_drag_moved: bool,
    last_click: Option<(Instant, u16, u16, Pane)>,

    pub picker_save_local: bool,
    pub needs_redraw: bool,
}

impl App {
    pub fn new_picker(
        config: Config,
        loaded: LoadedConfig,
        picker_save_local: bool,
        start_message: Option<String>,
    ) -> Self {
        let entries = Vec::new();
        let mut app = Self {
            vault_path: None,
            config,
            loaded,
            index: None,
            watcher: None,
            watcher_error: None,
            focus: Pane::Files,
            hidden_panels: BTreeSet::new(),
            maximized_panel: None,
            overlay: Some(Overlay::Picker {
                input: String::new(),
                selected: 0,
                entries,
                message: start_message,
            }),
            files_state: ListState::default(),
            file_rows: Vec::new(),
            collapsed_dirs: BTreeSet::new(),
            backlinks_state: ListState::default(),
            selected_note: None,
            preview: None,
            preview_scroll: 0,
            graph_filters: GraphFilters::default(),
            graph_data: GraphData::default(),
            graph_sim: GraphSimulation::new(),
            graph_selected: None,
            graph_zoom: 1.0,
            graph_pan_x: 0.0,
            graph_pan_y: 0.0,
            graph_show_labels: false,
            graph_cluster: ClusterMode::Tag,
            graph_minimap: false,
            graph_last_area: Rect::default(),
            graph_needs_initial_fit: true,
            pending_g: None,
            status: String::new(),
            status_is_error: false,
            dragging_graph_node: None,
            dragging_graph_pan: None,
            graph_drag_moved: false,
            last_click: None,
            picker_save_local,
            needs_redraw: true,
            last_layout_area: Rect::default(),
        };
        app.set_status(
            format!("Loaded config: {}", app.loaded.source_label()),
            false,
        );
        app
    }

    pub fn new_with_vault(
        vault_path: PathBuf,
        config: Config,
        loaded: LoadedConfig,
        index: VaultIndex,
        watcher: Option<WatcherHandle>,
        watcher_error: Option<String>,
        picker_save_local: bool,
    ) -> Self {
        let mut app = Self {
            vault_path: Some(vault_path),
            config,
            loaded,
            index: Some(index),
            watcher,
            watcher_error,
            focus: Pane::Files,
            hidden_panels: BTreeSet::new(),
            maximized_panel: None,
            overlay: None,
            files_state: ListState::default(),
            file_rows: Vec::new(),
            collapsed_dirs: BTreeSet::new(),
            backlinks_state: ListState::default(),
            selected_note: None,
            preview: None,
            preview_scroll: 0,
            graph_filters: GraphFilters::default(),
            graph_data: GraphData::default(),
            graph_sim: GraphSimulation::new(),
            graph_selected: None,
            graph_zoom: 1.0,
            graph_pan_x: 0.0,
            graph_pan_y: 0.0,
            graph_show_labels: false,
            graph_cluster: ClusterMode::Tag,
            graph_minimap: false,
            graph_last_area: Rect::default(),
            graph_needs_initial_fit: true,
            pending_g: None,
            status: String::new(),
            status_is_error: false,
            dragging_graph_node: None,
            dragging_graph_pan: None,
            graph_drag_moved: false,
            last_click: None,
            picker_save_local,
            needs_redraw: true,
            last_layout_area: Rect::default(),
        };
        let msg = if let Some(err) = &app.watcher_error {
            format!(
                "Loaded config: {} | watcher: {}",
                app.loaded.source_label(),
                err
            )
        } else {
            format!("Loaded config: {}", app.loaded.source_label())
        };
        app.set_status(msg, app.watcher_error.is_some());
        app.refresh_files_keep_selection(None);
        app
    }

    pub fn set_status(&mut self, msg: impl Into<String>, error: bool) {
        self.status = msg.into();
        self.status_is_error = error;
    }

    pub fn vim(&self) -> bool {
        self.config.vim_navigation
    }

    pub fn visible_panels(&self) -> BTreeSet<Pane> {
        visible_pane_set(&self.hidden_panels)
    }

    pub fn is_visible(&self, pane: Pane) -> bool {
        !self.hidden_panels.contains(&pane)
    }

    /// Toggle a panel's visibility (last visible panel is guarded).
    pub fn toggle_panel_visibility(&mut self, pane: Pane) -> Result<(), String> {
        let result = toggle_panel_visibility_in_set(
            &mut self.hidden_panels,
            &mut self.focus,
            &mut self.maximized_panel,
            pane,
        );
        match &result {
            Ok(()) => {
                let state = if self.hidden_panels.contains(&pane) {
                    "hidden"
                } else {
                    "shown"
                };
                self.set_status(format!("{} {state} (v panels)", pane.label()), false);
            }
            Err(message) => self.set_status(message.clone(), true),
        }
        result
    }

    fn toggle_panel_from_overlay(&mut self, pane: Pane) {
        let result = self.toggle_panel_visibility(pane);
        let message = match &result {
            Ok(()) => None,
            Err(message) => Some(message.clone()),
        };
        if matches!(self.overlay, Some(Overlay::Panels { .. })) {
            self.overlay = Some(Overlay::Panels { message });
        }
    }

    /// `z` from a root pane, or a title-bar maximize/restore click for `pane`.
    pub fn toggle_maximize_pane(&mut self, pane: Pane) {
        if self.visible_panels().len() <= 1 {
            return;
        }
        self.focus = pane;
        if self.maximized_panel == Some(pane) {
            self.maximized_panel = None;
            self.set_status(
                format!("Restored layout (z maximize {})", pane.label()),
                false,
            );
        } else {
            self.maximized_panel = Some(pane);
            self.set_status(format!("Maximized {} (z restore)", pane.label()), false);
        }
    }

    pub fn toggle_maximize(&mut self) {
        let pane = self.focus;
        self.toggle_maximize_pane(pane);
    }

    fn cycle_focus(&mut self, forward: bool) {
        let visible = self.visible_panels();
        self.focus = if forward {
            next_visible_pane(self.focus, &visible)
        } else {
            prev_visible_pane(self.focus, &visible)
        };
        if self.maximized_panel.is_some() {
            self.maximized_panel = Some(self.focus);
        }
    }

    /// Note file that `E` (or a title-bar edit click) would open for `pane`.
    pub fn edit_target_for(&self, pane: Pane) -> Option<PathBuf> {
        let index = self.index.as_ref()?;
        let id = match pane {
            Pane::Files => match self.selected_file_row().map(|r| &r.kind) {
                Some(FileRowKind::Note { id }) => id.clone(),
                _ => return None,
            },
            Pane::Preview => self.selected_note.clone()?,
            Pane::Graph => {
                let selected = self.graph_selected.as_ref()?;
                if selected.starts_with("unresolved:") {
                    return None;
                }
                selected.clone()
            }
            Pane::Backlinks => {
                let backlinks = self.current_backlinks();
                let selected = self.backlinks_state.selected()?;
                backlinks.get(selected)?.clone()
            }
        };
        index.note(&id).map(|note| note.abs_path.clone())
    }

    fn no_edit_target_message(&self, pane: Pane) -> String {
        match pane {
            Pane::Files => {
                if matches!(
                    self.selected_file_row().map(|r| &r.kind),
                    Some(FileRowKind::Dir { .. })
                ) {
                    "No editable note: selected Files row is a directory".to_string()
                } else {
                    "No editable note in Files (no note selected)".to_string()
                }
            }
            Pane::Preview => "No editable note in Preview (no note open)".to_string(),
            Pane::Graph => {
                if self
                    .graph_selected
                    .as_deref()
                    .map(|id| id.starts_with("unresolved:"))
                    .unwrap_or(false)
                {
                    "No editable note: selected Graph node is unresolved".to_string()
                } else {
                    "No editable note in Graph (no note selected)".to_string()
                }
            }
            Pane::Backlinks => "No editable note in Backlinks (no note selected)".to_string(),
        }
    }

    /// Universal `E` for `pane`; no target shows a status message and
    /// launches/creates nothing.
    pub fn universal_edit_for(&mut self, pane: Pane) -> Action {
        match self.edit_target_for(pane) {
            Some(path) => Action::OpenEditor(path),
            None => {
                let message = self.no_edit_target_message(pane);
                self.set_status(message, false);
                Action::None
            }
        }
    }

    pub fn universal_edit(&mut self) -> Action {
        let pane = self.focus;
        self.universal_edit_for(pane)
    }

    fn rebuild_file_rows(&mut self) {
        let ids: Vec<String> = self
            .index
            .as_ref()
            .map(|i| i.notes_sorted().into_iter().map(|n| n.id.clone()).collect())
            .unwrap_or_default();
        self.file_rows = build_file_rows(&ids, &self.collapsed_dirs);
    }

    fn selected_file_row(&self) -> Option<&FileRow> {
        self.files_state
            .selected()
            .and_then(|i| self.file_rows.get(i))
    }

    fn refresh_files_keep_selection(&mut self, prefer: Option<String>) {
        self.rebuild_file_rows();
        let preferred = prefer.or_else(|| self.selected_note.clone());

        if self.file_rows.is_empty() {
            self.files_state.select(None);
            self.selected_note = None;
            self.preview = None;
            self.backlinks_state.select(None);
            self.sync_after_note_change(false);
            return;
        }

        // Prefer selecting the note row for the preferred note.
        let mut selected_idx: Option<usize> = None;
        if let Some(pref) = preferred.as_deref() {
            selected_idx = self
                .file_rows
                .iter()
                .position(|r| matches!(&r.kind, FileRowKind::Note { id } if id == pref));
            // If the note row is hidden by a collapsed ancestor, select the
            // nearest visible ancestor directory row.
            if selected_idx.is_none() {
                selected_idx = self.collapsed_ancestor_row_for_note(pref);
            }
        }
        if selected_idx.is_none() {
            // Fallback: first note row, else first row.
            selected_idx = self
                .file_rows
                .iter()
                .position(|r| matches!(r.kind, FileRowKind::Note { .. }))
                .or(Some(0));
        }

        let selected_idx = selected_idx.unwrap_or(0).min(self.file_rows.len() - 1);
        self.files_state.select(Some(selected_idx));
        match &self.file_rows[selected_idx].kind {
            FileRowKind::Note { id } => self.selected_note = Some(id.clone()),
            FileRowKind::Dir { .. } => {
                // Keep selected_note if it is still valid; otherwise pick nearest note.
                let keep = self.selected_note.as_ref().and_then(|id| {
                    self.index
                        .as_ref()
                        .and_then(|idx| idx.note(id))
                        .map(|_| id.clone())
                });
                self.selected_note = keep.or_else(|| self.first_note_id());
            }
        }
        self.sync_after_note_change(false);
    }

    fn collapsed_ancestor_row_for_note(&self, note_id: &str) -> Option<usize> {
        // Find which collapsed dir hides this note path.
        let mut best: Option<(usize, usize)> = None; // (depth, row_idx)
        for (idx, row) in self.file_rows.iter().enumerate() {
            if let FileRowKind::Dir { path } = &row.kind
                && row.collapsed
            {
                let prefix = format!("{path}/");
                if note_id.starts_with(&prefix) {
                    match best {
                        Some((d, _)) if d >= row.depth => {}
                        _ => best = Some((row.depth, idx)),
                    }
                }
            }
        }
        best.map(|(_, idx)| idx)
    }

    fn first_note_id(&self) -> Option<String> {
        self.file_rows.iter().find_map(|r| match &r.kind {
            FileRowKind::Note { id } => Some(id.clone()),
            _ => None,
        })
    }

    fn sync_after_note_change(&mut self, preserve_scroll: bool) {
        let has_notes = self
            .index
            .as_ref()
            .map(|i| i.note_count() > 0)
            .unwrap_or(false);
        if !has_notes {
            self.selected_note = None;
            self.files_state.select(None);
            self.file_rows.clear();
            self.preview = None;
            self.backlinks_state.select(None);
            self.graph_selected = None;
            self.rebuild_graph();
            return;
        }

        // Ensure selected_note is valid.
        if let Some(id) = &self.selected_note {
            let exists = self
                .index
                .as_ref()
                .map(|i| i.note(id).is_some())
                .unwrap_or(false);
            if !exists {
                self.selected_note = None;
            }
        }
        if self.selected_note.is_none() {
            self.selected_note = self.first_note_id().or_else(|| {
                self.index
                    .as_ref()
                    .and_then(|i| i.notes_sorted().first().map(|n| n.id.clone()))
            });
        }

        // Keep files tree selection consistent.
        if self.file_rows.is_empty() {
            self.rebuild_file_rows();
        }
        if self.file_rows.is_empty() {
            self.files_state.select(None);
        } else {
            let current = self.files_state.selected().unwrap_or(0);
            let current = current.min(self.file_rows.len() - 1);
            // If current row is a note, follow it as selected note.
            match self.file_rows.get(current).map(|r| &r.kind) {
                Some(FileRowKind::Note { id }) => {
                    self.selected_note = Some(id.clone());
                    self.files_state.select(Some(current));
                }
                Some(FileRowKind::Dir { .. }) => {
                    // Keep dir selection; ensure selected_note is valid.
                    self.files_state.select(Some(current));
                }
                None => {
                    self.files_state.select(Some(0));
                }
            }
            // If selected_note is set but no visible row is selected for it and
            // current selection is not a dir, prefer note row.
            if let Some(id) = &self.selected_note {
                let selected_is_note_for_id = matches!(
                    self.selected_file_row().map(|r| &r.kind),
                    Some(FileRowKind::Note { id: nid }) if nid == id
                );
                let selected_is_dir = matches!(
                    self.selected_file_row().map(|r| &r.kind),
                    Some(FileRowKind::Dir { .. })
                );
                if !selected_is_note_for_id
                    && !selected_is_dir
                    && let Some(pos) = self
                        .file_rows
                        .iter()
                        .position(|r| matches!(&r.kind, FileRowKind::Note { id: nid } if nid == id))
                {
                    self.files_state.select(Some(pos));
                }
            }
        }

        self.refresh_preview(preserve_scroll);
        self.refresh_backlinks();
        if self.graph_selected.is_none() {
            self.graph_selected = self.selected_note.clone();
        } else if let Some(gs) = &self.graph_selected {
            let exists = self
                .index
                .as_ref()
                .map(|i| i.note(gs).is_some())
                .unwrap_or(false);
            if !exists && !gs.starts_with("unresolved:") {
                self.graph_selected = self.selected_note.clone();
            }
        }
        self.rebuild_graph();
    }

    fn refresh_preview(&mut self, preserve_scroll: bool) {
        let anchor = if preserve_scroll {
            self.preview
                .as_ref()
                .and_then(|p| p.anchor_text(self.preview_scroll))
        } else {
            None
        };
        let width = 80u16;
        if let (Some(index), Some(id)) = (&self.index, &self.selected_note) {
            self.preview = preview::render(index, id, width);
            if !preserve_scroll {
                self.preview_scroll = 0;
            } else if let (Some(p), Some(a)) = (&self.preview, anchor.as_deref()) {
                if let Some(line) = p.find_anchor(a) {
                    self.preview_scroll = line;
                } else {
                    self.preview_scroll = self.preview_scroll.min(p.lines.len().saturating_sub(1));
                }
            }
        } else {
            self.preview = None;
            self.preview_scroll = 0;
        }
    }

    fn refresh_backlinks(&mut self) {
        let count = self.current_backlinks().len();
        if count == 0 {
            self.backlinks_state.select(None);
        } else {
            let sel = self.backlinks_state.selected().unwrap_or(0).min(count - 1);
            self.backlinks_state.select(Some(sel));
        }
    }

    fn current_backlinks(&self) -> Vec<String> {
        let (Some(index), Some(id)) = (&self.index, &self.selected_note) else {
            return Vec::new();
        };
        index.backlinks(id).to_vec()
    }

    fn rebuild_graph(&mut self) {
        let Some(index) = &self.index else {
            self.graph_data = GraphData::default();
            return;
        };
        let active = self
            .graph_selected
            .clone()
            .or_else(|| self.selected_note.clone());
        let old_ids: Vec<String> = self.graph_data.nodes.iter().map(|n| n.id.clone()).collect();
        let old_edges_len = self.graph_data.edges.len();
        self.graph_data = graph::build_graph_data(index, active.as_deref(), &self.graph_filters);
        if let Some(sel) = &self.graph_selected {
            if self.graph_data.node_idx(sel).is_none() {
                self.graph_selected = active
                    .filter(|a| self.graph_data.node_idx(a).is_some())
                    .or_else(|| self.graph_data.nodes.first().map(|n| n.id.clone()));
            }
        } else {
            self.graph_selected = self.graph_data.nodes.first().map(|n| n.id.clone());
        }
        let new_ids: Vec<String> = self.graph_data.nodes.iter().map(|n| n.id.clone()).collect();
        let topology_changed = old_ids != new_ids || old_edges_len != self.graph_data.edges.len();
        self.graph_sim.update_graph(&self.graph_data);
        if topology_changed && let Some(rect) = self.graph_currently_displayed() {
            // Frame visible nodes so offscreen nodes are not mistaken as
            // missing — but only when Graph is actually on screen. Auto-fit
            // against a hidden pane's stale/zero rect would destroy the
            // user's zoom/pan (e.g. after an editor-exit reload while Graph
            // is hidden or another pane is maximized).
            self.graph_last_area = rect;
            self.graph_auto_fit();
        }
    }

    /// Current on-screen Graph rect from the last drawn layout, if Graph is
    /// visible and not occluded by maximize. `None` before the first draw.
    fn graph_currently_displayed(&self) -> Option<Rect> {
        if self.last_layout_area.width == 0 || self.last_layout_area.height == 0 {
            return None;
        }
        let layout = compute_layout_with(
            self.last_layout_area,
            &self.visible_panels(),
            self.maximized_panel,
        );
        let graph = layout.graph;
        (graph.width > 0 && graph.height > 0).then_some(graph)
    }

    pub fn open_note(&mut self, id: &str, heading: Option<&str>) {
        let exists = self
            .index
            .as_ref()
            .map(|i| i.note(id).is_some())
            .unwrap_or(false);
        if !exists {
            self.set_status(format!("Note not found: {id}"), true);
            return;
        }
        // Cross-pane navigation reveals Preview (v1.1 §3.4); while maximize
        // is active the destination becomes the maximized panel (§3.2).
        self.hidden_panels.remove(&Pane::Preview);
        if self.maximized_panel.is_some() {
            self.maximized_panel = Some(Pane::Preview);
        }
        self.selected_note = Some(id.to_string());
        if self.file_rows.is_empty() {
            self.rebuild_file_rows();
        }
        if let Some(pos) = self
            .file_rows
            .iter()
            .position(|r| matches!(&r.kind, FileRowKind::Note { id: nid } if nid == id))
        {
            self.files_state.select(Some(pos));
        } else {
            // Note row may be hidden by collapsed ancestor; keep selection on ancestor.
            if let Some(pos) = self.collapsed_ancestor_row_for_note(id) {
                self.files_state.select(Some(pos));
            }
        }
        self.refresh_preview(false);
        self.refresh_backlinks();
        self.graph_selected = Some(id.to_string());
        self.rebuild_graph();
        if let Some(h) = heading
            && let Some(p) = &self.preview
            && let Some(line) = p.heading_line(h)
        {
            self.preview_scroll = line;
        }
        self.focus = Pane::Preview;
    }

    pub fn tick(&mut self) {
        if let Some(t) = self.pending_g
            && t.elapsed() > Duration::from_millis(900)
        {
            self.pending_g = None;
        }
        let mut batches: Vec<Vec<PathBuf>> = Vec::new();
        let mut disconnected = false;
        if let Some(w) = &self.watcher {
            while let Some(batch) = w.try_recv() {
                batches.push(batch.paths);
            }
            disconnected = w.is_disconnected();
        }
        if disconnected {
            self.watcher_error = Some("file watcher disconnected; use `r` to rescan".to_string());
        }
        let mut changed_any = false;
        let mut warnings: Vec<String> = Vec::new();
        if let Some(index) = &mut self.index {
            for paths in batches {
                let report = index.apply_paths(&paths);
                if report.changed {
                    changed_any = true;
                }
                warnings.extend(report.warnings);
            }
        }
        for w in warnings {
            self.set_status(w, true);
        }
        if changed_any {
            let selected = self.selected_note.clone();
            self.refresh_files_keep_selection(selected);
            self.refresh_preview(true);
            self.rebuild_graph();
        }
    }

    pub fn handle_event(&mut self, ev: Event) -> Action {
        match ev {
            Event::Key(key) => {
                if key.kind != KeyEventKind::Press {
                    return Action::None;
                }
                self.handle_key(key)
            }
            Event::Mouse(me) => self.handle_mouse(me),
            Event::Resize(_, _) => Action::None,
            _ => Action::None,
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        // Overlay handling first.
        if let Some(overlay) = self.overlay.clone() {
            return self.handle_overlay_key(key, overlay);
        }

        // pending 'g' sequence
        if self.vim() && self.pending_g.is_some() {
            if key.code == KeyCode::Char('g') && key.modifiers.is_empty() {
                self.pending_g = None;
                self.go_top();
                return Action::None;
            }
            // any other key cancels pending g (Esc handled below too)
            self.pending_g = None;
        }

        match (key.modifiers, key.code) {
            (KeyModifiers::CONTROL, KeyCode::Char('p'))
            | (KeyModifiers::CONTROL, KeyCode::Char(' '))
            | (KeyModifiers::CONTROL, KeyCode::Char('\u{0000}'))
            | (KeyModifiers::NONE, KeyCode::Null) => {
                self.overlay = Some(Overlay::QuickOpen {
                    query: String::new(),
                    selected: 0,
                });
                return Action::None;
            }
            (KeyModifiers::NONE, KeyCode::Tab) => {
                self.cycle_focus(true);
                return Action::None;
            }
            (KeyModifiers::SHIFT, KeyCode::BackTab) | (_, KeyCode::BackTab) => {
                self.cycle_focus(false);
                return Action::None;
            }
            (KeyModifiers::NONE, KeyCode::Esc) => {
                // cancels transient; if nothing pending, does nothing (never quits)
                self.pending_g = None;
                return Action::None;
            }
            (KeyModifiers::NONE, KeyCode::Char('q')) => {
                // no overlay/pending here
                return Action::Quit;
            }
            (KeyModifiers::NONE, KeyCode::Char('?')) => {
                self.overlay = Some(Overlay::Help);
                return Action::None;
            }
            (KeyModifiers::NONE, KeyCode::Char('r')) => {
                self.manual_rescan();
                return Action::None;
            }
            (KeyModifiers::NONE, KeyCode::Char('z')) => {
                self.toggle_maximize();
                return Action::None;
            }
            (KeyModifiers::NONE, KeyCode::Char('v')) => {
                self.overlay = Some(Overlay::Panels { message: None });
                return Action::None;
            }
            (KeyModifiers::SHIFT, KeyCode::Char('E'))
            | (KeyModifiers::NONE, KeyCode::Char('E')) => {
                return self.universal_edit();
            }
            _ => {}
        }

        // Pane-specific
        match self.focus {
            Pane::Files => self.handle_files_key(key),
            Pane::Preview => self.handle_preview_key(key),
            Pane::Backlinks => self.handle_backlinks_key(key),
            Pane::Graph => self.handle_graph_key(key),
        }
    }

    fn handle_overlay_key(&mut self, key: KeyEvent, overlay: Overlay) -> Action {
        match overlay {
            Overlay::Help => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('?') => {
                        self.overlay = None;
                    }
                    KeyCode::Char('q') if key.modifiers.is_empty() => {
                        self.overlay = None;
                    }
                    _ => {}
                }
                Action::None
            }
            Overlay::Find { mut query } => {
                match key.code {
                    KeyCode::Esc => {
                        self.overlay = None;
                    }
                    KeyCode::Enter => {
                        self.overlay = None;
                        self.find_next(&query, true);
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        self.overlay = Some(Overlay::Find {
                            query: query.clone(),
                        });
                        self.find_next(&query, false);
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        query.push(c);
                        self.overlay = Some(Overlay::Find {
                            query: query.clone(),
                        });
                        self.find_next(&query, false);
                    }
                    _ => {}
                }
                Action::None
            }
            Overlay::QuickOpen {
                mut query,
                mut selected,
            } => {
                let matches = self.quick_open_matches(&query);
                match key.code {
                    KeyCode::Esc => {
                        self.overlay = None;
                    }
                    KeyCode::Enter => {
                        if let Some(id) = matches.get(selected).cloned() {
                            self.overlay = None;
                            self.open_note(&id, None);
                        } else {
                            self.overlay = None;
                        }
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        selected = 0;
                        self.overlay = Some(Overlay::QuickOpen { query, selected });
                    }
                    KeyCode::Up => {
                        selected = selected.saturating_sub(1);
                        self.overlay = Some(Overlay::QuickOpen { query, selected });
                    }
                    KeyCode::Down => {
                        if !matches.is_empty() {
                            selected = (selected + 1).min(matches.len() - 1);
                        }
                        self.overlay = Some(Overlay::QuickOpen { query, selected });
                    }
                    KeyCode::Char('k')
                        if self.vim() && key.modifiers.is_empty() && query.is_empty() =>
                    {
                        // when query empty, allow j/k? No - prompt consumes printable keys.
                        // so only treat as char.
                        query.push('k');
                        self.overlay = Some(Overlay::QuickOpen { query, selected: 0 });
                    }
                    KeyCode::Char(c) => {
                        if !key.modifiers.contains(KeyModifiers::CONTROL) {
                            query.push(c);
                            selected = 0;
                            self.overlay = Some(Overlay::QuickOpen { query, selected });
                        }
                    }
                    _ => {
                        self.overlay = Some(Overlay::QuickOpen { query, selected });
                    }
                }
                Action::None
            }
            Overlay::Panels { message } => {
                match (key.modifiers, key.code) {
                    (KeyModifiers::NONE, KeyCode::Esc)
                    | (KeyModifiers::NONE, KeyCode::Char('q')) => {
                        self.overlay = None;
                    }
                    (KeyModifiers::NONE, KeyCode::Char(digit @ '1'..='4')) => {
                        let index = digit.to_digit(10).unwrap_or(1) as usize - 1;
                        if let Some(pane) = Pane::from_index(index) {
                            self.overlay = Some(Overlay::Panels {
                                message: message.clone(),
                            });
                            self.toggle_panel_from_overlay(pane);
                        } else {
                            self.overlay = Some(Overlay::Panels { message });
                        }
                    }
                    _ => {
                        self.overlay = Some(Overlay::Panels { message });
                    }
                }
                Action::None
            }
            Overlay::Picker {
                mut input,
                mut selected,
                mut entries,
                message,
            } => {
                match key.code {
                    KeyCode::Esc => {
                        // If no vault is open, Esc in picker quits? Spec says Esc never quits.
                        // But if there's no vault loaded yet, quitting is the only way out; keep Esc as cancel
                        // and let q quit. We'll do nothing.
                        if self.index.is_some() {
                            self.overlay = None;
                        } else {
                            // keep picker open; show hint
                            self.overlay = Some(Overlay::Picker {
                                input,
                                selected,
                                entries,
                                message: Some(
                                    "Use q to quit, or enter a vault path and press Enter."
                                        .to_string(),
                                ),
                            });
                        }
                    }
                    KeyCode::Char('q') if key.modifiers.is_empty() && input.is_empty() => {
                        if self.index.is_none() {
                            return Action::Quit;
                        }
                        self.overlay = None;
                    }
                    KeyCode::Backspace => {
                        input.pop();
                        self.overlay = Some(Overlay::Picker {
                            input,
                            selected,
                            entries,
                            message: None,
                        });
                    }
                    KeyCode::Up => {
                        selected = selected.saturating_sub(1);
                        self.overlay = Some(Overlay::Picker {
                            input,
                            selected,
                            entries,
                            message,
                        });
                    }
                    KeyCode::Down => {
                        if !entries.is_empty() {
                            selected = (selected + 1).min(entries.len() - 1);
                        }
                        self.overlay = Some(Overlay::Picker {
                            input,
                            selected,
                            entries,
                            message,
                        });
                    }
                    KeyCode::Tab => {
                        // autocomplete from entries
                        if let Some(e) = entries.get(selected) {
                            input = e.display().to_string();
                        }
                        self.overlay = Some(Overlay::Picker {
                            input,
                            selected,
                            entries,
                            message,
                        });
                    }
                    KeyCode::Enter => {
                        let path_str = if !input.trim().is_empty() {
                            input.trim().to_string()
                        } else if let Some(e) = entries.get(selected) {
                            e.display().to_string()
                        } else {
                            String::new()
                        };
                        if path_str.is_empty() {
                            self.overlay = Some(Overlay::Picker {
                                input,
                                selected,
                                entries,
                                message: Some("Enter a vault path.".to_string()),
                            });
                            return Action::None;
                        }
                        let path = expand_tilde(&path_str);
                        match self.try_open_vault(path.clone(), true) {
                            Ok(()) => {
                                self.overlay = None;
                                self.set_status(format!("Opened vault {}", path.display()), false);
                            }
                            Err(msg) => {
                                self.overlay = Some(Overlay::Picker {
                                    input: path.display().to_string(),
                                    selected: 0,
                                    entries: Vec::new(),
                                    message: Some(msg),
                                });
                            }
                        }
                    }
                    KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        input.push(c);
                        selected = 0;
                        // refresh entries
                        entries = browse_dir_candidates(&input);
                        self.overlay = Some(Overlay::Picker {
                            input,
                            selected,
                            entries,
                            message: None,
                        });
                    }
                    _ => {
                        self.overlay = Some(Overlay::Picker {
                            input,
                            selected,
                            entries,
                            message,
                        });
                    }
                }
                Action::None
            }
            Overlay::ConfirmCreate {
                source_note,
                link_index,
                path,
                display,
            } => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('n') => {
                        self.overlay = None;
                        self.set_status("Create cancelled".to_string(), false);
                    }
                    KeyCode::Char('y') | KeyCode::Enter => {
                        self.overlay = None;
                        if let Some(parent) = path.parent()
                            && let Err(err) = fs::create_dir_all(parent)
                        {
                            self.set_status(
                                format!("cannot create {}: {err}", parent.display()),
                                true,
                            );
                            return Action::None;
                        }
                        if !path.exists()
                            && let Err(err) = fs::write(&path, "")
                        {
                            self.set_status(
                                format!("cannot create {}: {err}", path.display()),
                                true,
                            );
                            return Action::None;
                        }
                        // rescan/index the new file
                        if let Some(index) = &mut self.index {
                            let report = index.apply_paths(std::slice::from_ref(&path));
                            for w in report.warnings {
                                self.set_status(w, true);
                            }
                        }
                        self.refresh_files_keep_selection(None);
                        // open the new note
                        if let Some(index) = &self.index {
                            let root = index.root().to_path_buf();
                            let rel = path
                                .strip_prefix(&root)
                                .unwrap_or(&path)
                                .to_string_lossy()
                                .replace('\\', "/");
                            if index.note(&rel).is_some() {
                                self.open_note(&rel, None);
                            }
                        }
                        // then open in editor
                        return Action::OpenEditor(path);
                    }
                    _ => {
                        self.overlay = Some(Overlay::ConfirmCreate {
                            source_note,
                            link_index,
                            path,
                            display,
                        });
                    }
                }
                Action::None
            }
        }
    }

    fn go_top(&mut self) {
        match self.focus {
            Pane::Files => {
                if !self.file_rows.is_empty() {
                    self.files_state.select(Some(0));
                    if let Some(FileRowKind::Note { id }) =
                        self.file_rows.first().map(|r| r.kind.clone())
                    {
                        self.selected_note = Some(id);
                    }
                    self.sync_after_note_change(false);
                }
            }
            Pane::Preview => {
                self.preview_scroll = 0;
            }
            Pane::Backlinks => {
                if !self.current_backlinks().is_empty() {
                    self.backlinks_state.select(Some(0));
                }
            }
            Pane::Graph => {
                if let Some(first) = self.graph_data.nodes.first() {
                    self.graph_selected = Some(first.id.clone());
                }
            }
        }
    }

    fn go_bottom(&mut self) {
        match self.focus {
            Pane::Files => {
                if !self.file_rows.is_empty() {
                    let idx = self.file_rows.len() - 1;
                    self.files_state.select(Some(idx));
                    if let Some(FileRowKind::Note { id }) =
                        self.file_rows.get(idx).map(|r| r.kind.clone())
                    {
                        self.selected_note = Some(id);
                    } else if let Some(id) = self.first_note_id() {
                        // keep a valid note selected
                        if self.selected_note.is_none() {
                            self.selected_note = Some(id);
                        }
                    }
                    self.sync_after_note_change(false);
                }
            }
            Pane::Preview => {
                if let Some(p) = &self.preview {
                    self.preview_scroll = p.lines.len().saturating_sub(1);
                }
            }
            Pane::Backlinks => {
                let bl = self.current_backlinks();
                if !bl.is_empty() {
                    self.backlinks_state.select(Some(bl.len() - 1));
                }
            }
            Pane::Graph => {
                if let Some(last) = self.graph_data.nodes.last() {
                    self.graph_selected = Some(last.id.clone());
                }
            }
        }
    }

    fn scroll_down(&mut self, n: usize) {
        match self.focus {
            Pane::Files => {
                if self.file_rows.is_empty() {
                    return;
                }
                let sel = self.files_state.selected().unwrap_or(0);
                let new = (sel + n).min(self.file_rows.len() - 1);
                self.files_state.select(Some(new));
                if let Some(FileRowKind::Note { id }) =
                    self.file_rows.get(new).map(|r| r.kind.clone())
                {
                    self.selected_note = Some(id);
                }
                self.sync_after_note_change(false);
            }
            Pane::Preview => {
                if let Some(p) = &self.preview {
                    let max = p.lines.len().saturating_sub(1);
                    self.preview_scroll = (self.preview_scroll + n).min(max);
                }
            }
            Pane::Backlinks => {
                let bl = self.current_backlinks();
                if bl.is_empty() {
                    return;
                }
                let sel = self.backlinks_state.selected().unwrap_or(0);
                self.backlinks_state
                    .select(Some((sel + n).min(bl.len() - 1)));
            }
            Pane::Graph => {
                self.move_graph_selection(Dir::Down);
            }
        }
    }

    fn scroll_up(&mut self, n: usize) {
        match self.focus {
            Pane::Files => {
                if self.file_rows.is_empty() {
                    return;
                }
                let sel = self.files_state.selected().unwrap_or(0);
                let new = sel.saturating_sub(n);
                self.files_state.select(Some(new));
                if let Some(FileRowKind::Note { id }) =
                    self.file_rows.get(new).map(|r| r.kind.clone())
                {
                    self.selected_note = Some(id);
                }
                self.sync_after_note_change(false);
            }
            Pane::Preview => {
                self.preview_scroll = self.preview_scroll.saturating_sub(n);
            }
            Pane::Backlinks => {
                let bl = self.current_backlinks();
                if bl.is_empty() {
                    return;
                }
                let sel = self.backlinks_state.selected().unwrap_or(0);
                self.backlinks_state.select(Some(sel.saturating_sub(n)));
            }
            Pane::Graph => {
                self.move_graph_selection(Dir::Up);
            }
        }
    }

    fn toggle_file_dir(&mut self, dir_path: &str) {
        let selected_before = self.selected_file_row().map(|r| r.kind.clone());
        let selected_note = self.selected_note.clone();

        if self.collapsed_dirs.contains(dir_path) {
            self.collapsed_dirs.remove(dir_path);
        } else {
            self.collapsed_dirs.insert(dir_path.to_string());
        }
        self.rebuild_file_rows();

        let sel = selection_index_after_dir_toggle(
            &self.file_rows,
            dir_path,
            selected_before.as_ref(),
            selected_note.as_deref(),
        );
        self.files_state.select(sel);
    }

    fn handle_files_key(&mut self, key: KeyEvent) -> Action {
        match (key.modifiers, key.code) {
            (_, KeyCode::Down) => self.scroll_down(1),
            (_, KeyCode::Up) => self.scroll_up(1),
            (KeyModifiers::NONE, KeyCode::Char('j')) if self.vim() => self.scroll_down(1),
            (KeyModifiers::NONE, KeyCode::Char('k')) if self.vim() => self.scroll_up(1),
            (KeyModifiers::NONE, KeyCode::Char('g')) if self.vim() => {
                self.pending_g = Some(Instant::now());
            }
            (KeyModifiers::SHIFT, KeyCode::Char('G'))
            | (KeyModifiers::NONE, KeyCode::Char('G'))
                if self.vim() =>
            {
                self.go_bottom()
            }
            (KeyModifiers::CONTROL, KeyCode::Char('d')) => self.scroll_down(10),
            (KeyModifiers::CONTROL, KeyCode::Char('u')) => self.scroll_up(10),
            (_, KeyCode::Enter) => match self.selected_file_row().map(|r| r.kind.clone()) {
                Some(FileRowKind::Dir { path }) => self.toggle_file_dir(&path),
                Some(FileRowKind::Note { id }) => self.open_note(&id, None),
                None => {}
            },
            (KeyModifiers::NONE, KeyCode::Char(' ')) => {
                match self.selected_file_row().map(|r| r.kind.clone()) {
                    Some(FileRowKind::Dir { path }) => self.toggle_file_dir(&path),
                    Some(FileRowKind::Note { .. }) => {
                        // no-op per spec (must NOT open editor / trigger graph expansion)
                    }
                    None => {}
                }
            }
            _ => {}
        }
        Action::None
    }

    fn handle_preview_key(&mut self, key: KeyEvent) -> Action {
        match (key.modifiers, key.code) {
            (_, KeyCode::Down) => self.scroll_down(1),
            (_, KeyCode::Up) => self.scroll_up(1),
            (KeyModifiers::NONE, KeyCode::Char('j')) if self.vim() => self.scroll_down(1),
            (KeyModifiers::NONE, KeyCode::Char('k')) if self.vim() => self.scroll_up(1),
            (KeyModifiers::NONE, KeyCode::Char('g')) if self.vim() => {
                self.pending_g = Some(Instant::now());
            }
            (KeyModifiers::SHIFT, KeyCode::Char('G'))
            | (KeyModifiers::NONE, KeyCode::Char('G'))
                if self.vim() =>
            {
                self.go_bottom()
            }
            (KeyModifiers::CONTROL, KeyCode::Char('d')) => self.scroll_down(10),
            (KeyModifiers::CONTROL, KeyCode::Char('u')) => self.scroll_up(10),
            (KeyModifiers::NONE, KeyCode::Char('/')) => {
                self.overlay = Some(Overlay::Find {
                    query: String::new(),
                });
            }
            (KeyModifiers::NONE, KeyCode::Char('e')) => {
                if let Some(id) = self.selected_note.clone()
                    && let Some(index) = &self.index
                    && let Some(note) = index.note(&id)
                {
                    return Action::OpenEditor(note.abs_path.clone());
                }
            }
            (_, KeyCode::Enter) => self.activate_top_visible_link(),
            _ => {}
        }
        Action::None
    }

    fn handle_backlinks_key(&mut self, key: KeyEvent) -> Action {
        match (key.modifiers, key.code) {
            (_, KeyCode::Down) => self.scroll_down(1),
            (_, KeyCode::Up) => self.scroll_up(1),
            (KeyModifiers::NONE, KeyCode::Char('j')) if self.vim() => self.scroll_down(1),
            (KeyModifiers::NONE, KeyCode::Char('k')) if self.vim() => self.scroll_up(1),
            (KeyModifiers::NONE, KeyCode::Char('g')) if self.vim() => {
                self.pending_g = Some(Instant::now());
            }
            (KeyModifiers::SHIFT, KeyCode::Char('G'))
            | (KeyModifiers::NONE, KeyCode::Char('G'))
                if self.vim() =>
            {
                self.go_bottom()
            }
            (KeyModifiers::CONTROL, KeyCode::Char('d')) => self.scroll_down(10),
            (KeyModifiers::CONTROL, KeyCode::Char('u')) => self.scroll_up(10),
            (_, KeyCode::Enter) => {
                let bl = self.current_backlinks();
                if let Some(sel) = self.backlinks_state.selected()
                    && let Some(id) = bl.get(sel)
                {
                    let id = id.clone();
                    self.open_note(&id, None);
                }
            }
            _ => {}
        }
        Action::None
    }

    fn handle_graph_key(&mut self, key: KeyEvent) -> Action {
        let is_h = key.code == KeyCode::Left
            || (self.vim() && key.code == KeyCode::Char('h') && key.modifiers.is_empty());
        let is_l = key.code == KeyCode::Right
            || (self.vim() && key.code == KeyCode::Char('l') && key.modifiers.is_empty());
        let is_k = key.code == KeyCode::Up
            || (self.vim() && key.code == KeyCode::Char('k') && key.modifiers.is_empty());
        let is_j = key.code == KeyCode::Down
            || (self.vim() && key.code == KeyCode::Char('j') && key.modifiers.is_empty());
        if is_h {
            self.move_graph_selection(Dir::Left);
            return Action::None;
        }
        if is_l {
            self.move_graph_selection(Dir::Right);
            return Action::None;
        }
        if is_k {
            self.move_graph_selection(Dir::Up);
            return Action::None;
        }
        if is_j {
            self.move_graph_selection(Dir::Down);
            return Action::None;
        }
        match (key.modifiers, key.code) {
            (KeyModifiers::NONE, KeyCode::Char('+')) | (KeyModifiers::NONE, KeyCode::Char('=')) => {
                self.graph_zoom = (self.graph_zoom * 1.2).min(20.0);
            }
            (KeyModifiers::NONE, KeyCode::Char('-')) => {
                self.graph_zoom = (self.graph_zoom / 1.2).max(0.1);
            }
            (KeyModifiers::NONE, KeyCode::Char('a')) => self.graph_auto_fit(),
            (KeyModifiers::NONE, KeyCode::Char('f')) => {
                self.overlay = Some(Overlay::QuickOpen {
                    query: String::new(),
                    selected: 0,
                });
            }
            (KeyModifiers::NONE, KeyCode::Char('t')) => self.toggle_next_top_tag(),
            (KeyModifiers::NONE, KeyCode::Char('T')) => {
                self.graph_filters.tags.clear();
                self.rebuild_graph();
                self.set_status("Tag filters cleared".to_string(), false);
            }
            (KeyModifiers::NONE, KeyCode::Char('d')) => {
                self.graph_filters.direction = self.graph_filters.direction.next();
                self.rebuild_graph();
                self.set_status(
                    format!("Direction: {}", self.graph_filters.direction.label()),
                    false,
                );
            }
            (KeyModifiers::NONE, KeyCode::Char('[')) => {
                self.graph_filters.depth = self.graph_filters.depth.saturating_sub(1).max(1);
                self.rebuild_graph();
                self.set_status(format!("Depth: {}", self.graph_filters.depth), false);
            }
            (KeyModifiers::NONE, KeyCode::Char(']')) => {
                self.graph_filters.depth = (self.graph_filters.depth + 1).min(8);
                self.rebuild_graph();
                self.set_status(format!("Depth: {}", self.graph_filters.depth), false);
            }
            (KeyModifiers::NONE, KeyCode::Char(' ')) => self.expand_selected_node(),
            (KeyModifiers::NONE, KeyCode::Char('e')) => {
                self.graph_show_labels = !self.graph_show_labels;
                self.set_status(
                    format!(
                        "Edge labels: {}",
                        if self.graph_show_labels { "on" } else { "off" }
                    ),
                    false,
                );
            }
            (KeyModifiers::NONE, KeyCode::Char('c')) => {
                self.graph_cluster = self.graph_cluster.next();
                self.set_status(
                    format!("Cluster colors: {}", self.graph_cluster.label()),
                    false,
                );
            }
            (KeyModifiers::NONE, KeyCode::Char('g')) => {
                self.graph_filters.view = match self.graph_filters.view {
                    GraphView::Local => GraphView::Global,
                    GraphView::Global => GraphView::Local,
                };
                self.rebuild_graph();
                self.set_status(
                    format!(
                        "Graph view: {}",
                        match self.graph_filters.view {
                            GraphView::Local => "local",
                            GraphView::Global => "global",
                        }
                    ),
                    false,
                );
            }
            (KeyModifiers::NONE, KeyCode::Char('u')) => {
                self.graph_filters.show_unresolved = !self.graph_filters.show_unresolved;
                self.rebuild_graph();
                self.set_status(
                    format!("Show unresolved: {}", self.graph_filters.show_unresolved),
                    false,
                );
            }
            (KeyModifiers::NONE, KeyCode::Char('o')) => {
                self.graph_filters.orphans_only = !self.graph_filters.orphans_only;
                self.rebuild_graph();
                self.set_status(
                    format!("Orphans only: {}", self.graph_filters.orphans_only),
                    false,
                );
            }
            (KeyModifiers::NONE, KeyCode::Char('m')) => {
                self.graph_minimap = !self.graph_minimap;
            }
            (_, KeyCode::Enter) => {
                if let Some(id) = &self.graph_selected {
                    if !id.starts_with("unresolved:") {
                        let id = id.clone();
                        self.open_note(&id, None);
                    } else {
                        self.set_status("Unresolved node (no note file)".to_string(), false);
                    }
                }
            }
            _ => {}
        }
        Action::None
    }

    fn toggle_next_top_tag(&mut self) {
        let Some(index) = &self.index else {
            return;
        };
        let tags = index.tags_ranked();
        if tags.is_empty() {
            self.set_status("No tags in vault".to_string(), false);
            return;
        }
        let top: Vec<String> = tags.iter().take(9).map(|(t, _)| t.clone()).collect();
        let mut next = None;
        for t in &top {
            if !self.graph_filters.tags.contains(t) {
                next = Some(t.clone());
                break;
            }
        }
        if let Some(t) = next {
            self.graph_filters.tags.insert(t.clone());
            self.set_status(
                format!(
                    "Tag filter +{} (T clears). Active: {}",
                    t,
                    self.graph_filters
                        .tags
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                false,
            );
        } else {
            self.graph_filters.tags.clear();
            self.set_status("Tag filters cleared".to_string(), false);
        }
        self.rebuild_graph();
    }

    fn expand_selected_node(&mut self) {
        if self.graph_filters.view == GraphView::Local {
            self.graph_filters.depth = (self.graph_filters.depth + 1).min(8);
            self.rebuild_graph();
            self.set_status(format!("Depth: {}", self.graph_filters.depth), false);
        } else {
            self.graph_sim.reheat();
        }
    }

    fn move_graph_selection(&mut self, dir: Dir) {
        let Some(selected) = self.graph_selected.clone() else {
            self.graph_selected = self.graph_data.nodes.first().map(|n| n.id.clone());
            return;
        };
        let snapshot = self.graph_sim.snapshot();
        if let Some(next) =
            graph::nearest_in_direction(&snapshot, &self.graph_data.nodes, &selected, dir)
        {
            self.graph_selected = Some(next);
            return;
        }
        let (sx, sy) = snapshot.position(&selected).unwrap_or((0.0, 0.0));
        let mut best: Option<(String, f64)> = None;
        for n in &self.graph_data.nodes {
            if n.id == selected {
                continue;
            }
            let Some((x, y)) = snapshot.position(&n.id) else {
                continue;
            };
            let (dx, dy) = (x - sx, y - sy);
            let score = match dir {
                Dir::Left => {
                    if dx < -0.001 {
                        dx.abs() + dy.abs() * 2.0
                    } else {
                        f64::INFINITY
                    }
                }
                Dir::Right => {
                    if dx > 0.001 {
                        dx.abs() + dy.abs() * 2.0
                    } else {
                        f64::INFINITY
                    }
                }
                Dir::Up => {
                    if dy < -0.001 {
                        dy.abs() + dx.abs() * 2.0
                    } else {
                        f64::INFINITY
                    }
                }
                Dir::Down => {
                    if dy > 0.001 {
                        dy.abs() + dx.abs() * 2.0
                    } else {
                        f64::INFINITY
                    }
                }
            };
            if score.is_finite() && best.as_ref().map(|(_, b)| score < *b).unwrap_or(true) {
                best = Some((n.id.clone(), score));
            }
        }
        if let Some((id, _)) = best {
            self.graph_selected = Some(id);
        }
    }

    fn graph_auto_fit(&mut self) {
        let snap = self.graph_sim.snapshot();
        let (min_x, min_y, max_x, max_y) = snap.bounds;
        let w = (max_x - min_x).abs().max(1.0);
        let h = (max_y - min_y).abs().max(1.0);
        let area = self.graph_last_area;
        let aw = area.width.saturating_sub(2).max(10) as f64;
        let ah = area.height.saturating_sub(2).max(5) as f64;
        let zx = (aw / w) * 0.35;
        let zy = (ah / h) * 0.35;
        self.graph_zoom = zx.min(zy).clamp(0.1, 20.0);
        self.graph_pan_x = (min_x + max_x) / 2.0;
        self.graph_pan_y = (min_y + max_y) / 2.0;
    }

    fn activate_top_visible_link(&mut self) {
        let Some(preview) = &self.preview else {
            return;
        };
        let visible_height = 20usize;
        let idx = preview.first_visible_link(self.preview_scroll, visible_height);
        if let Some(i) = idx {
            let target = preview.links[i].target.clone();
            self.activate_link_target(target);
        } else {
            self.set_status("No visible link".to_string(), false);
        }
    }

    fn activate_link_target(&mut self, target: LinkTarget) {
        match target {
            LinkTarget::Note { id, heading, .. } => {
                self.open_note(&id, heading.as_deref());
            }
            LinkTarget::External { url } => {
                self.set_status(format!("External link: {url} (not opened)"), false);
            }
            LinkTarget::Attachment { name } => {
                self.set_status(format!("Attachment: {name}"), false);
            }
            LinkTarget::Tag { tag } => {
                self.set_status(format!("Tag: #{tag} (graph filter: t/T)"), false);
            }
            LinkTarget::Unresolved { source, link_index } => {
                let Some(index) = &self.index else {
                    return;
                };
                let link = index.outgoing(&source).get(link_index).cloned();
                let Some(link) = link else {
                    self.set_status("Unresolved link (stale)".to_string(), true);
                    return;
                };
                if let Some(path) = index.create_path_for_unresolved(&source, &link) {
                    let display = link.raw_target.clone();
                    self.overlay = Some(Overlay::ConfirmCreate {
                        source_note: source,
                        link_index,
                        path,
                        display,
                    });
                } else {
                    self.set_status("Cannot create note for this link target".to_string(), true);
                }
            }
        }
    }

    fn find_next(&mut self, query: &str, from_next: bool) {
        if query.is_empty() {
            return;
        }
        let Some(preview) = &self.preview else {
            return;
        };
        let needle = query.to_lowercase();
        let start = if from_next {
            self.preview_scroll.saturating_add(1)
        } else {
            self.preview_scroll
        };
        let mut found = None;
        for (i, line) in preview.lines.iter().enumerate().skip(start) {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            if text.to_lowercase().contains(&needle) {
                found = Some(i);
                break;
            }
        }
        if found.is_none() && from_next {
            for (i, line) in preview.lines.iter().enumerate().take(start) {
                let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
                if text.to_lowercase().contains(&needle) {
                    found = Some(i);
                    break;
                }
            }
        }
        if let Some(line) = found {
            self.preview_scroll = line;
        }
    }

    fn quick_open_matches(&self, query: &str) -> Vec<String> {
        let Some(index) = &self.index else {
            return Vec::new();
        };
        let q = query.trim().to_lowercase();
        let mut scored: Vec<(i32, String)> = Vec::new();
        for note in index.notes_sorted() {
            let hay = format!("{} {} {}", note.title, note.id, note.tags.join(" ")).to_lowercase();
            let score = fuzzy_score(&q, &hay);
            if q.is_empty() || hay.contains(&q) || score > 0 {
                scored.push((score, note.id.clone()));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().take(50).map(|(_, id)| id).collect()
    }

    pub fn manual_rescan(&mut self) {
        let Some(index) = &mut self.index else {
            self.set_status("No vault open".to_string(), true);
            return;
        };
        match index.rescan() {
            Ok(warnings) => {
                self.refresh_files_keep_selection(self.selected_note.clone());
                self.refresh_preview(true);
                self.rebuild_graph();
                if warnings.is_empty() {
                    self.set_status("Rescanned vault".to_string(), false);
                } else {
                    self.set_status(
                        format!("Rescanned with {} warning(s)", warnings.len()),
                        true,
                    );
                }
            }
            Err(err) => self.set_status(format!("Rescan failed: {err}"), true),
        }
    }

    pub fn try_open_vault(&mut self, path: PathBuf, record_latest: bool) -> Result<(), String> {
        if !path.is_dir() {
            return Err(format!(
                "vault path does not exist or is not a directory: {}",
                path.display()
            ));
        }
        let index = crate::index::open_vault(&path)
            .map_err(|e| format!("failed to index vault {}: {e}", path.display()))?;
        let debounce = Duration::from_millis(self.config.watch_debounce_ms.max(50));
        let (watcher, watcher_error) = match crate::watcher::spawn(&path, debounce) {
            Ok(w) => (Some(w), None),
            Err(err) => (None, Some(err)),
        };
        self.vault_path = Some(path.clone());
        self.index = Some(index);
        self.watcher = watcher;
        self.watcher_error = watcher_error.clone();
        self.selected_note = None;
        self.preview = None;
        self.preview_scroll = 0;
        self.graph_selected = None;
        self.graph_needs_initial_fit = true;
        self.refresh_files_keep_selection(None);
        self.rebuild_graph();
        if record_latest {
            if let Err(err) = config::save_latest_vault(&self.loaded.global_path, &path) {
                self.set_status(
                    format!("Opened vault but failed to record latest: {err}"),
                    true,
                );
            }
            if self.picker_save_local
                && let Err(err) = config::save_vault_local(&path)
            {
                self.set_status(
                    format!("Opened vault but failed to write local config: {err}"),
                    true,
                );
            }
        }
        if let Some(err) = watcher_error {
            self.set_status(
                format!("Opened vault {} (watcher degraded: {err})", path.display()),
                true,
            );
        }
        Ok(())
    }

    pub fn selected_note_path(&self) -> Option<PathBuf> {
        let id = self.selected_note.as_ref()?;
        let index = self.index.as_ref()?;
        Some(index.note(id)?.abs_path.clone())
    }

    pub fn reload_after_editor_exit(&mut self, edited_path: &Path) {
        // Snapshot by identity (not index) so the reload below — which
        // re-selects the current note row and clamps list selections by
        // index — cannot silently move the user's Files row (incl.
        // directory selections), Backlinks row, or graph view. Items that
        // no longer exist simply are not restored (existing fallback).
        let files_row_snapshot = self.selected_file_row().map(|r| r.kind.clone());
        let backlink_snapshot = self
            .backlinks_state
            .selected()
            .and_then(|sel| self.current_backlinks().get(sel).cloned());
        let (zoom_snapshot, pan_x_snapshot, pan_y_snapshot) =
            (self.graph_zoom, self.graph_pan_x, self.graph_pan_y);

        let mut warnings: Vec<String> = Vec::new();
        if let Some(index) = &mut self.index {
            let report = index.apply_paths(std::slice::from_ref(&edited_path.to_path_buf()));
            let changed = report.changed;
            warnings.extend(report.warnings);
            if !changed {
                // still rescan to be safe (editor may have saved in a way watcher missed)
                match index.rescan() {
                    Ok(ws) => warnings.extend(ws),
                    Err(err) => warnings.push(err),
                }
            }
        }
        for w in warnings {
            self.set_status(w, true);
        }
        let selected = self.selected_note.clone();
        self.refresh_files_keep_selection(selected);
        self.refresh_preview(true);
        self.rebuild_graph();

        // Restore identity-based selections where the item still exists.
        // (Preview scroll is already preserved by anchor in refresh_preview;
        // occurrence-index anchoring for duplicated identical lines is
        // deferred: `anchor_text` returns only the line text, and changing
        // that contract touches watcher/manual-rescan paths too.)
        if let Some(kind) = &files_row_snapshot {
            let restored = match kind {
                FileRowKind::Dir { path } => self
                    .file_rows
                    .iter()
                    .position(|r| matches!(&r.kind, FileRowKind::Dir { path: p } if p == path)),
                FileRowKind::Note { id } => self
                    .file_rows
                    .iter()
                    .position(|r| matches!(&r.kind, FileRowKind::Note { id: n } if n == id)),
            };
            if let Some(pos) = restored {
                self.files_state.select(Some(pos));
            }
        }
        if let Some(id) = &backlink_snapshot
            && let Some(pos) = self.current_backlinks().iter().position(|b| b == id)
        {
            self.backlinks_state.select(Some(pos));
        }
        self.graph_zoom = zoom_snapshot;
        self.graph_pan_x = pan_x_snapshot;
        self.graph_pan_y = pan_y_snapshot;
        // The restored view wins over any pending one-shot initial fit.
        self.graph_needs_initial_fit = false;
    }

    pub fn handle_mouse(&mut self, me: MouseEvent) -> Action {
        if matches!(self.overlay, Some(Overlay::Panels { .. })) {
            return self.handle_panels_mouse(me);
        }
        if self.overlay.is_some() {
            return Action::None;
        }
        let visible = self.visible_panels();
        let layout = compute_layout_with(self.last_layout_area, &visible, self.maximized_panel);
        let pos = Position {
            x: me.column,
            y: me.row,
        };
        if matches!(me.kind, MouseEventKind::Down(MouseButton::Left)) {
            // Status-line Panels control (reachable with panels hidden).
            if rect_contains(status_panels_rect(layout.status), pos) {
                self.overlay = Some(Overlay::Panels { message: None });
                return Action::None;
            }
            // Title-bar controls: checked before any pane content action so
            // they never trigger focus/selection on pane content.
            for pane in ALL_PANES {
                let pane_area = layout.area_for(pane);
                if !title_controls_drawn(pane_area) {
                    continue;
                }
                if rect_contains(title_maximize_rect(pane_area), pos) {
                    self.toggle_maximize_pane(pane);
                    return Action::None;
                }
                if rect_contains(title_edit_rect(pane_area), pos) {
                    let previous_focus = self.focus;
                    self.focus = pane;
                    let action = self.universal_edit_for(pane);
                    if action == Action::None {
                        // Disabled/no-target edit: don't steal focus.
                        self.focus = previous_focus;
                    }
                    return action;
                }
            }
        }
        match me.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let pane = pane_at(layout, pos);
                if let Some(p) = pane {
                    self.focus = p;
                }
                let now = Instant::now();
                let double = self
                    .last_click
                    .map(|(t, c, r, p)| {
                        t.elapsed() < Duration::from_millis(350)
                            && c == me.column
                            && r == me.row
                            && Some(p) == pane
                    })
                    .unwrap_or(false);
                self.last_click = Some((now, me.column, me.row, pane.unwrap_or(self.focus)));
                match pane {
                    Some(Pane::Files) => self.click_files(layout.files, pos, double),
                    Some(Pane::Backlinks) => self.click_backlinks(layout.backlinks, pos, double),
                    Some(Pane::Preview) => self.click_preview(layout.preview, pos),
                    Some(Pane::Graph) => self.click_graph(layout.graph, pos, double),
                    None => {}
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.focus == Pane::Graph {
                    self.drag_graph(layout.graph, pos);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(id) = self.dragging_graph_node.take() {
                    self.graph_sim.unpin_node(&id);
                    if self.graph_drag_moved {
                        // Reheat only after an actual drag/pin interaction.
                        self.graph_sim.reheat();
                    }
                }
                self.dragging_graph_pan = None;
                self.graph_drag_moved = false;
            }
            MouseEventKind::ScrollDown => {
                if pane_at(layout, pos) == Some(Pane::Graph) || self.focus == Pane::Graph {
                    self.graph_zoom = (self.graph_zoom / 1.15).max(0.1);
                } else {
                    self.focus = pane_at(layout, pos).unwrap_or(self.focus);
                    self.scroll_down(3);
                }
            }
            MouseEventKind::ScrollUp => {
                if pane_at(layout, pos) == Some(Pane::Graph) || self.focus == Pane::Graph {
                    self.graph_zoom = (self.graph_zoom * 1.15).min(20.0);
                } else {
                    self.focus = pane_at(layout, pos).unwrap_or(self.focus);
                    self.scroll_up(3);
                }
            }
            _ => {}
        }
        Action::None
    }

    fn handle_panels_mouse(&mut self, me: MouseEvent) -> Action {
        if !matches!(me.kind, MouseEventKind::Down(MouseButton::Left)) {
            return Action::None;
        }
        let popup = panels_overlay_rect(self.last_layout_area);
        let inner = inner_area(popup);
        let pos = Position {
            x: me.column,
            y: me.row,
        };
        if !rect_contains(inner, pos) {
            return Action::None;
        }
        let index = (pos.y - inner.y) as usize;
        if let Some(pane) = Pane::from_index(index) {
            self.toggle_panel_from_overlay(pane);
        }
        Action::None
    }

    fn click_files(&mut self, area: Rect, pos: Position, double: bool) {
        let inner = inner_area(area);
        if pos.y < inner.y || pos.y >= inner.y + inner.height {
            return;
        }
        let visual_idx = (pos.y - inner.y) as usize;
        let offset = self.files_state.offset();
        let idx = visual_idx + offset;
        if idx >= self.file_rows.len() {
            return;
        }
        let row = self.file_rows[idx].clone();
        self.files_state.select(Some(idx));
        match row.kind {
            FileRowKind::Dir { path } => {
                // Single click toggles; double click also toggles (acceptable).
                self.toggle_file_dir(&path);
            }
            FileRowKind::Note { id } => {
                self.selected_note = Some(id.clone());
                self.sync_after_note_change(false);
                if double {
                    self.open_note(&id, None);
                }
            }
        }
    }

    fn click_backlinks(&mut self, area: Rect, pos: Position, double: bool) {
        let inner = inner_area(area);
        if pos.y < inner.y || pos.y >= inner.y + inner.height {
            return;
        }
        let visual_idx = (pos.y - inner.y) as usize;
        let idx = visual_idx + self.backlinks_state.offset();
        let bl = self.current_backlinks();
        if idx < bl.len() {
            self.backlinks_state.select(Some(idx));
            let id = bl[idx].clone();
            // single click opens too (spec says click/Enter opens source note)
            self.open_note(&id, None);
            let _ = double;
        }
    }

    fn click_preview(&mut self, area: Rect, pos: Position) {
        let inner = inner_area(area);
        if pos.x < inner.x
            || pos.y < inner.y
            || pos.x >= inner.x + inner.width
            || pos.y >= inner.y + inner.height
        {
            return;
        }
        let line = self.preview_scroll + (pos.y - inner.y) as usize;
        let col = (pos.x - inner.x) as usize;
        let target = self
            .preview
            .as_ref()
            .and_then(|p| p.link_at(line, col).map(|i| p.links[i].target.clone()));
        if let Some(target) = target {
            self.activate_link_target(target);
        }
    }

    fn click_graph(&mut self, area: Rect, pos: Position, double: bool) {
        let inner = inner_area(area);
        if pos.x < inner.x
            || pos.y < inner.y
            || pos.x >= inner.x + inner.width
            || pos.y >= inner.y + inner.height
        {
            return;
        }
        let (gx, gy) = self.screen_to_graph(inner, pos.x, pos.y);
        let nearest = self.nearest_graph_node(gx, gy);
        if let Some((id, dist)) = nearest {
            let threshold = 3.0 / self.graph_zoom.max(0.1);
            if dist <= threshold {
                self.graph_selected = Some(id.clone());
                if double && !id.starts_with("unresolved:") {
                    self.open_note(&id, None);
                } else {
                    self.dragging_graph_node = Some(id);
                }
                return;
            }
        }
        self.dragging_graph_node = None;
        self.dragging_graph_pan = Some((pos.x, pos.y, self.graph_pan_x, self.graph_pan_y));
    }

    fn drag_graph(&mut self, area: Rect, pos: Position) {
        let inner = inner_area(area);
        let (gx, gy) = self.screen_to_graph(inner, pos.x, pos.y);
        if let Some(id) = &self.dragging_graph_node.clone() {
            self.graph_sim.set_node_position(id, gx, gy, true);
            self.graph_drag_moved = true;
        } else if let Some((sx, sy, pan_x, pan_y)) = self.dragging_graph_pan {
            let dx = pos.x as f64 - sx as f64;
            let dy = pos.y as f64 - sy as f64;
            let scale_x = (inner.width.max(1) as f64) / (self.graph_zoom.max(0.1) * 20.0);
            let scale_y = (inner.height.max(1) as f64) / (self.graph_zoom.max(0.1) * 10.0);
            self.graph_pan_x = pan_x - dx / scale_x.max(0.001);
            self.graph_pan_y = pan_y + dy / scale_y.max(0.001);
            self.graph_drag_moved = true;
        }
    }

    fn screen_to_graph(&self, inner: Rect, sx: u16, sy: u16) -> (f64, f64) {
        let nx = ((sx.saturating_sub(inner.x)) as f64 / inner.width.max(1) as f64) * 2.0 - 1.0;
        let ny = ((sy.saturating_sub(inner.y)) as f64 / inner.height.max(1) as f64) * 2.0 - 1.0;
        let scale = 20.0 / self.graph_zoom.max(0.1);
        let gx = self.graph_pan_x + nx * scale;
        let gy = self.graph_pan_y - ny * scale * 0.5;
        (gx, gy)
    }

    fn nearest_graph_node(&self, gx: f64, gy: f64) -> Option<(String, f64)> {
        let snap = self.graph_sim.snapshot();
        let mut best: Option<(String, f64)> = None;
        for n in &self.graph_data.nodes {
            if let Some((x, y)) = snap.position(&n.id) {
                let d = ((x - gx).powi(2) + (y - gy).powi(2)).sqrt();
                if best.as_ref().map(|(_, bd)| d < *bd).unwrap_or(true) {
                    best = Some((n.id.clone(), d));
                }
            }
        }
        best
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LayoutAreas {
    pub files: Rect,
    pub preview: Rect,
    pub graph: Rect,
    pub backlinks: Rect,
    pub status: Rect,
}

pub fn compute_layout(area: Rect) -> LayoutAreas {
    compute_layout_with(area, &visible_pane_set(&BTreeSet::new()), None)
}

/// Layout for a given visible set / maximized panel (v1.1 §3.2/§3.4).
/// Hidden (or non-maximized-while-maximized) panes get a zero-size rect:
/// no gap, no placeholder, no hit area. Visible column groups keep their
/// original proportions (Files 22, Preview 43, right column 35) renormalized
/// over the groups present; a lone right-column pane takes its full height.
pub fn compute_layout_with(
    area: Rect,
    visible: &BTreeSet<Pane>,
    maximized: Option<Pane>,
) -> LayoutAreas {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(5), Constraint::Length(1)])
        .split(area);
    let main = chunks[0];
    let status = chunks[1];
    let mut areas = LayoutAreas {
        files: Rect::default(),
        preview: Rect::default(),
        graph: Rect::default(),
        backlinks: Rect::default(),
        status,
    };
    if let Some(pane) = maximized
        && visible.contains(&pane)
    {
        *areas.area_mut(pane) = main;
        return areas;
    }
    let has_files = visible.contains(&Pane::Files);
    let has_preview = visible.contains(&Pane::Preview);
    let has_right = visible.contains(&Pane::Graph) || visible.contains(&Pane::Backlinks);
    // Column groups in display order: (original percentage, is-right-column).
    // Record each group's column index as it is pushed so assignment below is
    // direct (never inferred from rect contents).
    let mut columns: Vec<(u16, bool)> = Vec::new();
    let (mut files_col, mut preview_col, mut right_col) = (None, None, None);
    if has_files {
        files_col = Some(columns.len());
        columns.push((22, false));
    }
    if has_preview {
        preview_col = Some(columns.len());
        columns.push((43, false));
    }
    if has_right {
        right_col = Some(columns.len());
        columns.push((35, true));
    }
    if columns.is_empty() {
        return areas;
    }
    let total: u16 = columns.iter().map(|(pct, _)| pct).sum();
    let mut constraints: Vec<Constraint> = Vec::new();
    let mut assigned: u16 = 0;
    for (idx, (pct, _)) in columns.iter().enumerate() {
        let share = if idx + 1 == columns.len() {
            100 - assigned
        } else {
            (pct * 100 / total).max(1)
        };
        assigned += share;
        constraints.push(Constraint::Percentage(share));
    }
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(constraints)
        .split(main);
    if let Some(idx) = files_col {
        areas.files = cols[idx];
    }
    if let Some(idx) = preview_col {
        areas.preview = cols[idx];
    }
    if let Some(idx) = right_col {
        let has_graph = visible.contains(&Pane::Graph);
        let has_backlinks = visible.contains(&Pane::Backlinks);
        if has_graph && has_backlinks {
            let right = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
                .split(cols[idx]);
            areas.graph = right[0];
            areas.backlinks = right[1];
        } else if has_graph {
            areas.graph = cols[idx];
        } else {
            areas.backlinks = cols[idx];
        }
    }
    areas
}

impl LayoutAreas {
    pub fn area_for(&self, pane: Pane) -> Rect {
        match pane {
            Pane::Files => self.files,
            Pane::Preview => self.preview,
            Pane::Graph => self.graph,
            Pane::Backlinks => self.backlinks,
        }
    }

    fn area_mut(&mut self, pane: Pane) -> &mut Rect {
        match pane {
            Pane::Files => &mut self.files,
            Pane::Preview => &mut self.preview,
            Pane::Graph => &mut self.graph,
            Pane::Backlinks => &mut self.backlinks,
        }
    }
}

fn inner_area(area: Rect) -> Rect {
    Block::default().borders(Borders::ALL).inner(area)
}

/// Title-bar controls "[z] [E]" drawn at the right of a pane's top border:
/// 3 cells each plus one space, ending one cell (the corner) from the edge.
/// Drawing and hit-testing must agree: controls exist only when this
/// predicate holds, and their rects are clamped inside the pane.
fn title_controls_drawn(area: Rect) -> bool {
    area.width >= 10 && area.height >= 2
}

fn title_controls_origin(area: Rect) -> u16 {
    area.x + area.width.saturating_sub(8)
}

pub fn title_maximize_rect(area: Rect) -> Rect {
    if !title_controls_drawn(area) {
        return Rect::default();
    }
    Rect {
        x: title_controls_origin(area),
        y: area.y,
        width: 3,
        height: 1,
    }
}

pub fn title_edit_rect(area: Rect) -> Rect {
    if !title_controls_drawn(area) {
        return Rect::default();
    }
    Rect {
        x: title_controls_origin(area) + 4,
        y: area.y,
        width: 3,
        height: 1,
    }
}

/// Clickable "[Panels]" control at the right end of the status line.
pub fn status_panels_rect(area: Rect) -> Rect {
    let width = 8.min(area.width);
    Rect {
        x: area.x + area.width.saturating_sub(width),
        y: area.y,
        width,
        height: 1.min(area.height),
    }
}

/// Popup rect for the Panels overlay (shared by drawing and mouse handling
/// so clickable rows always match the rendered rows). Height is at least 9
/// (clamped to the frame) so that at the minimum 40x12 size all four rows,
/// the hint, and a guard message fit inside the borders.
pub fn panels_overlay_rect(area: Rect) -> Rect {
    let width = ((area.width as u32 * 60 / 100) as u16)
        .max(1)
        .min(area.width.max(1));
    let height = ((area.height as u32 * 35 / 100) as u16)
        .max(9)
        .min(area.height);
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

fn pane_at(layout: LayoutAreas, pos: Position) -> Option<Pane> {
    if rect_contains(layout.files, pos) {
        Some(Pane::Files)
    } else if rect_contains(layout.preview, pos) {
        Some(Pane::Preview)
    } else if rect_contains(layout.graph, pos) {
        Some(Pane::Graph)
    } else if rect_contains(layout.backlinks, pos) {
        Some(Pane::Backlinks)
    } else {
        None
    }
}

fn rect_contains(r: Rect, pos: Position) -> bool {
    pos.x >= r.x && pos.x < r.x + r.width && pos.y >= r.y && pos.y < r.y + r.height
}

fn expand_tilde(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = config::home_dir()
    {
        return home.join(rest);
    }
    if s == "~"
        && let Some(home) = config::home_dir()
    {
        return home;
    }
    PathBuf::from(s)
}

fn browse_dir_candidates(input: &str) -> Vec<PathBuf> {
    let expanded = expand_tilde(input);
    let (dir, prefix) = if input.is_empty() {
        (
            config::home_dir().unwrap_or_else(|| PathBuf::from(".")),
            String::new(),
        )
    } else if expanded.is_dir() && input.ends_with(std::path::MAIN_SEPARATOR) {
        (expanded.clone(), String::new())
    } else {
        let parent = expanded
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let pref = expanded
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        (parent, pref)
    };
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if prefix.is_empty() || name.to_lowercase().starts_with(&prefix.to_lowercase()) {
                out.push(p);
            }
        }
    }
    out.sort();
    out.truncate(30);
    out
}

fn fuzzy_score(query: &str, haystack: &str) -> i32 {
    if query.is_empty() {
        return 0;
    }
    if haystack.contains(query) {
        return 100 - (haystack.len() as i32 - query.len() as i32).min(50);
    }
    // subsequence match
    let mut score = 0i32;
    let mut last_pos: usize = 0;
    let mut pos: usize = 0;
    let hchars: Vec<char> = haystack.chars().collect();
    for qc in query.chars() {
        let mut found = false;
        while pos < hchars.len() {
            if hchars[pos] == qc {
                score += 10;
                if pos == 0 || matches!(hchars[pos - 1], '/' | ' ' | '-' | '_' | '.') {
                    score += 5;
                }
                if pos == last_pos + 1 {
                    score += 2;
                }
                last_pos = pos;
                pos += 1;
                found = true;
                break;
            }
            pos += 1;
        }
        if !found {
            return i32::MIN / 2;
        }
    }
    score
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    app.last_layout_area = area;
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        let msg = Paragraph::new(format!(
            "Terminal too small ({}x{}). Need at least {}x{}.",
            area.width, area.height, MIN_WIDTH, MIN_HEIGHT
        ))
        .block(Block::default().borders(Borders::ALL).title("kiwilib"))
        .wrap(Wrap { trim: false });
        frame.render_widget(msg, area);
        return;
    }

    let visible = app.visible_panels();
    let layout = compute_layout_with(area, &visible, app.maximized_panel);
    if layout.files.width > 0 && layout.files.height > 0 {
        draw_files(frame, app, layout.files);
    }
    if layout.preview.width > 0 && layout.preview.height > 0 {
        draw_preview(frame, app, layout.preview);
    }
    if layout.graph.width > 0 && layout.graph.height > 0 {
        draw_graph(frame, app, layout.graph);
    }
    if layout.backlinks.width > 0 && layout.backlinks.height > 0 {
        draw_backlinks(frame, app, layout.backlinks);
    }
    draw_status(frame, app, layout.status);

    if let Some(overlay) = app.overlay.clone() {
        draw_overlay(frame, app, area, overlay);
    }
}

/// Truncate to a *display-width* budget (CJK chars count 2, etc.), adding
/// an ellipsis (width 1, reserved from the budget) when anything is cut.
fn truncate_to_width(s: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(s) <= max_width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut width = 0usize;
    for ch in s.chars() {
        let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + char_width + 1 > max_width {
            break;
        }
        out.push(ch);
        width += char_width;
    }
    out.push('…');
    out
}

/// Fit `base + suffix` into a pane's title area. When the "[z] [E]" controls
/// are drawn the budget is `width - 9` display cells; the suffix (the
/// maximized indicator) is preserved by truncating only the base into the
/// remaining budget. Only when the suffix alone exceeds the budget
/// (extremely narrow panes) is the combined string truncated.
fn fit_pane_title(base: &str, suffix: &str, area: Rect) -> String {
    if !title_controls_drawn(area) {
        return format!("{base}{suffix}");
    }
    let budget = area.width.saturating_sub(9) as usize;
    let suffix_width = UnicodeWidthStr::width(suffix);
    let base_budget = budget.saturating_sub(suffix_width);
    let fitted = format!("{}{suffix}", truncate_to_width(base, base_budget));
    if UnicodeWidthStr::width(fitted.as_str()) <= budget {
        fitted
    } else {
        truncate_to_width(&fitted, budget)
    }
}

/// Pane title for `area`: maximized suffix applied first, then width-fit so
/// the "[z] [E]" controls (right-aligned, ~8 cells incl. corner) never
/// overwrite it and the suffix survives truncation where it fits.
fn pane_title(app: &App, pane: Pane, base: String, area: Rect) -> String {
    let suffix = if app.maximized_panel == Some(pane) {
        " [MAX:z restore]"
    } else {
        ""
    };
    fit_pane_title(&base, suffix, area)
}

/// Clickable "[z]"/"[E]" controls on a pane's title bar (v1.1 §3.5).
fn draw_title_controls(frame: &mut Frame, app: &App, area: Rect, pane: Pane) {
    if !title_controls_drawn(area) {
        return;
    }
    let single_visible = app.visible_panels().len() <= 1;
    let is_maximized = app.maximized_panel == Some(pane);
    let maximize_style = if single_visible {
        Style::default().fg(Color::DarkGray)
    } else if is_maximized {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Gray)
    };
    let edit_style = if app.edit_target_for(pane).is_some() {
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let line = Line::from(vec![
        Span::styled("[z]", maximize_style),
        Span::raw(" "),
        Span::styled("[E]", edit_style),
    ]);
    let rect = Rect {
        x: title_controls_origin(area),
        y: area.y,
        width: 7,
        height: 1,
    };
    frame.render_widget(Paragraph::new(line), rect);
}

fn pane_block(title: &str, focused: bool) -> Block<'_> {
    let style = if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    };
    Block::default()
        .borders(Borders::ALL)
        .title(title)
        .border_style(style)
}

fn draw_files(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Pane::Files;
    let items: Vec<ListItem> = if app.file_rows.is_empty() {
        vec![ListItem::new(Line::from(Span::styled(
            "(no notes)",
            Style::default().fg(Color::DarkGray),
        )))]
    } else {
        app.file_rows
            .iter()
            .map(|row| {
                let indent = "  ".repeat(row.depth);
                match &row.kind {
                    FileRowKind::Dir { .. } => {
                        let marker = if row.collapsed { "▸" } else { "▾" };
                        ListItem::new(Line::from(Span::styled(
                            format!("{indent}{marker} {}/", row.label),
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        )))
                    }
                    FileRowKind::Note { id } => {
                        let title = app
                            .index
                            .as_ref()
                            .and_then(|i| i.note(id))
                            .map(|n| n.title.as_str())
                            .unwrap_or("");
                        let label = if title.is_empty() || title == row.label {
                            row.label.clone()
                        } else {
                            format!("{}  ({})", title, row.label)
                        };
                        ListItem::new(Line::from(format!("{indent}  {label}")))
                    }
                }
            })
            .collect()
    };
    let title = pane_title(app, Pane::Files, "Files".to_string(), area);
    let list = List::new(items)
        .block(pane_block(&title, focused))
        .highlight_style(
            Style::default()
                .bg(Color::Blue)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, area, &mut app.files_state);
    draw_title_controls(frame, app, area, Pane::Files);
}

fn draw_preview(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Pane::Preview;
    let title = if let Some(id) = &app.selected_note {
        format!("Preview - {}", id)
    } else {
        "Preview".to_string()
    };
    let inner = inner_area(area);
    let text = if let Some(preview) = &app.preview {
        // re-render not needed; use existing lines (width may differ slightly, acceptable)
        let start = app.preview_scroll.min(preview.lines.len());
        let end = (start + inner.height as usize).min(preview.lines.len());
        preview.lines[start..end].to_vec()
    } else if app.index.is_some() {
        vec![Line::from(Span::styled(
            "No note selected. (empty vault?)",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        vec![Line::from(Span::styled(
            "No vault open. Use picker to open a vault.",
            Style::default().fg(Color::DarkGray),
        ))]
    };
    let title = pane_title(app, Pane::Preview, title, area);
    let p = Paragraph::new(text)
        .block(pane_block(&title, focused))
        .wrap(Wrap { trim: false });
    frame.render_widget(p, area);
    draw_title_controls(frame, app, area, Pane::Preview);
}

fn draw_backlinks(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Pane::Backlinks;
    let bl = app.current_backlinks();
    let items: Vec<ListItem> = if bl.is_empty() {
        vec![ListItem::new(Line::from(Span::styled(
            "(no backlinks)",
            Style::default().fg(Color::DarkGray),
        )))]
    } else {
        bl.iter()
            .map(|id| {
                let title = app
                    .index
                    .as_ref()
                    .and_then(|i| i.note(id))
                    .map(|n| n.title.clone())
                    .unwrap_or_else(|| id.clone());
                ListItem::new(Line::from(format!("{}  ({})", title, id)))
            })
            .collect()
    };
    let title = pane_title(
        app,
        Pane::Backlinks,
        "Backlinks (linked mentions)".to_string(),
        area,
    );
    let list = List::new(items)
        .block(pane_block(&title, focused))
        .highlight_style(Style::default().bg(Color::Blue).fg(Color::White))
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, area, &mut app.backlinks_state);
    draw_title_controls(frame, app, area, Pane::Backlinks);
}

fn draw_graph(frame: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Pane::Graph;
    app.graph_last_area = area;
    if app.graph_needs_initial_fit {
        // First on-screen Graph pane: frame once against the real rect.
        // `rebuild_graph` cannot do this before the first draw (no layout
        // exists yet), and hide/show must not re-arm it.
        app.graph_needs_initial_fit = false;
        app.graph_auto_fit();
    }
    let snap = app.graph_sim.snapshot();
    let title = format!(
        "Graph [{} {} depth={} dir={} unl={} orphans={} labels={} cluster={}]",
        match app.graph_filters.view {
            GraphView::Local => "local",
            GraphView::Global => "global",
        },
        if snap.static_layout { "static" } else { "live" },
        app.graph_filters.depth,
        app.graph_filters.direction.label(),
        if app.graph_filters.show_unresolved {
            "on"
        } else {
            "off"
        },
        if app.graph_filters.orphans_only {
            "on"
        } else {
            "off"
        },
        if app.graph_show_labels { "on" } else { "off" },
        app.graph_cluster.label(),
    );
    let title = pane_title(app, Pane::Graph, title, area);
    let block = pane_block(&title, focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    draw_title_controls(frame, app, area, Pane::Graph);

    if inner.width < 4 || inner.height < 2 {
        return;
    }
    if app.graph_data.nodes.is_empty() {
        let msg = if app.index.as_ref().map(|i| i.note_count()).unwrap_or(0) == 0 {
            "Empty vault (no notes). Press r to rescan."
        } else {
            "No visible graph nodes (filters may hide all). Press r to rescan, T to clear tags, o/u to change filters."
        };
        frame.render_widget(
            Paragraph::new(msg)
                .style(Style::default().fg(Color::DarkGray))
                .wrap(Wrap { trim: false }),
            inner,
        );
        return;
    }

    let scale = 20.0 / app.graph_zoom.max(0.1);
    let x_min = app.graph_pan_x - scale;
    let x_max = app.graph_pan_x + scale;
    let y_min = app.graph_pan_y - scale * 0.5;
    let y_max = app.graph_pan_y + scale * 0.5;

    let selected = app.graph_selected.clone();
    let show_labels = app.graph_show_labels;
    let cluster = app.graph_cluster;
    let nodes = app.graph_data.nodes.clone();
    let edges = app.graph_data.edges.clone();
    let positions = snap.positions.clone();

    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .x_bounds([x_min, x_max])
        .y_bounds([y_min, y_max])
        .paint(move |ctx: &mut Context| {
            // edges
            for e in &edges {
                let (Some(&(x1, y1)), Some(&(x2, y2))) =
                    (positions.get(&e.source), positions.get(&e.target))
                else {
                    continue;
                };
                let color = if Some(&e.source) == selected.as_ref()
                    || Some(&e.target) == selected.as_ref()
                {
                    Color::Yellow
                } else {
                    Color::DarkGray
                };
                ctx.draw(&CanvasLine {
                    x1,
                    y1,
                    x2,
                    y2,
                    color,
                });
            }
            // nodes
            for n in &nodes {
                let Some(&(x, y)) = positions.get(&n.id) else {
                    continue;
                };
                let is_selected = selected.as_deref() == Some(&n.id);
                let color = node_color(n, cluster, is_selected);
                let radius = (0.4 + (n.backlink_count as f64).sqrt() * 0.15).min(2.0);
                ctx.draw(&Circle {
                    x,
                    y,
                    radius,
                    color,
                });
                let label = truncate(&n.label, 18);
                let style = if is_selected {
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(color)
                };
                ctx.print(x + radius + 0.2, y, Line::styled(label, style));
            }
            // edge labels only for selected node
            if show_labels && let Some(sel) = &selected {
                for e in &edges {
                    if &e.source != sel && &e.target != sel {
                        continue;
                    }
                    if e.label.is_empty() {
                        continue;
                    }
                    let (Some(&(x1, y1)), Some(&(x2, y2))) =
                        (positions.get(&e.source), positions.get(&e.target))
                    else {
                        continue;
                    };
                    let mx = (x1 + x2) / 2.0;
                    let my = (y1 + y2) / 2.0;
                    ctx.print(
                        mx,
                        my,
                        Line::styled(
                            truncate(&e.label, 16),
                            Style::default().fg(Color::LightYellow),
                        ),
                    );
                }
            }
        });
    frame.render_widget(canvas, inner);

    // minimap (simple)
    if app.graph_minimap && inner.width > 20 && inner.height > 10 {
        let mw = 18u16.min(inner.width.saturating_sub(2));
        let mh = 8u16.min(inner.height.saturating_sub(2));
        let marea = Rect {
            x: inner.x + inner.width.saturating_sub(mw + 1),
            y: inner.y + 1,
            width: mw,
            height: mh,
        };
        let mini = Paragraph::new(format!(
            "minimap\n{} nodes\n{} edges",
            snap.node_count, snap.edge_count
        ))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title("map")
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .style(Style::default().fg(Color::DarkGray));
        frame.render_widget(Clear, marea);
        frame.render_widget(mini, marea);
    }
}

fn node_color(node: &graph::GraphNode, cluster: ClusterMode, selected: bool) -> Color {
    if selected {
        return Color::Yellow;
    }
    if node.kind == graph::NodeKind::Unresolved {
        return Color::Red;
    }
    match cluster {
        ClusterMode::None => Color::Cyan,
        ClusterMode::Folder => folder_color(&node.folder),
        ClusterMode::Tag => tag_color(node.primary_tag.as_deref().unwrap_or("")),
    }
}

fn folder_color(folder: &str) -> Color {
    let palette = [
        Color::Cyan,
        Color::Green,
        Color::Magenta,
        Color::Blue,
        Color::LightCyan,
        Color::LightGreen,
        Color::LightMagenta,
        Color::LightBlue,
    ];
    let mut h: usize = 0;
    for b in folder.as_bytes() {
        h = h.wrapping_mul(31).wrapping_add(*b as usize);
    }
    palette[h % palette.len()]
}

fn tag_color(tag: &str) -> Color {
    if tag.is_empty() {
        return Color::Gray;
    }
    let palette = [
        Color::Green,
        Color::Cyan,
        Color::Magenta,
        Color::Blue,
        Color::LightGreen,
        Color::LightCyan,
        Color::LightMagenta,
        Color::LightBlue,
    ];
    let mut h: usize = 0;
    for b in tag.as_bytes() {
        h = h.wrapping_mul(33).wrapping_add(*b as usize);
    }
    palette[h % palette.len()]
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let index = app.index.as_ref();
    let files = index.map(|i| i.note_count()).unwrap_or(0);
    let links = index.map(|i| i.link_count()).unwrap_or(0);
    let selected = app
        .graph_selected
        .as_deref()
        .or(app.selected_note.as_deref())
        .unwrap_or("-");
    let vault = app
        .vault_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "(no vault)".to_string());
    let watcher = if app.watcher_error.is_some() {
        " watcher:DEGRADED"
    } else {
        ""
    };
    let msg = if app.status.is_empty() {
        String::new()
    } else {
        format!(" | {}", app.status)
    };
    let focus_label = app.focus.label();
    let max_label = match app.maximized_panel {
        Some(pane) => format!(" max:{}", pane.label()),
        None => String::new(),
    };
    let hidden_count = app.hidden_panels.len();
    let hidden_label = if hidden_count > 0 {
        format!(" hidden:{hidden_count}")
    } else {
        String::new()
    };
    let line = format!(
        " {vault} | files:{files} links:{links} selected:{selected}{watcher} | focus:{focus_label}{max_label}{hidden_label} | z:max E:edit v:panels{msg}"
    );
    let style = if app.status_is_error {
        Style::default().fg(Color::Black).bg(Color::Yellow)
    } else {
        Style::default().fg(Color::Black).bg(Color::Gray)
    };
    frame.render_widget(Paragraph::new(line).style(style), area);
    // Clickable Panels control, right-aligned so it stays reachable even
    // when the info text above is truncated on narrow terminals.
    let panels_style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    frame.render_widget(
        Paragraph::new("[Panels]").style(panels_style),
        status_panels_rect(area),
    );
}

fn draw_overlay(frame: &mut Frame, app: &App, area: Rect, overlay: Overlay) {
    match overlay {
        Overlay::Help => {
            let text = vec![
                Line::from("kiwilib help (? to close, Esc/q closes overlay)"),
                Line::from(""),
                Line::from(format!("Config loaded: {}", app.loaded.source_label())),
                Line::from(format!(
                    "Vault: {}",
                    app.vault_path
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "(none)".to_string())
                )),
                Line::from(""),
                Line::from(
                    "Global: Tab/Shift+Tab focus panes (skips hidden) | Ctrl+Space quick open (Ctrl+P fallback) | r rescan | q quit | Esc cancels transient",
                ),
                Line::from(
                    "Layout: z maximize/restore focused panel (Tab cycles while maximized) | v Panels overlay, 1-4 toggle Files/Preview/Graph/Backlinks",
                ),
                Line::from(
                    "Edit: E edits the active panel's note (Files row, Preview note, Graph node, Backlinks row); no target = status message only",
                ),
                Line::from(
                    "Mouse: title-bar [z] maximize/restore and [E] edit per pane | status-line [Panels] opens panel overlay (rows clickable)",
                ),
                Line::from(
                    "Files: j/k or arrows, gg/G, Ctrl-d/u, Enter open, Space/Enter toggles dir, mouse click/double-click",
                ),
                Line::from(
                    "Preview: scroll j/k/arrows/Ctrl-d/u/gg/G, / find, e edit in $EDITOR, Enter/click follows link",
                ),
                Line::from("Backlinks: j/k/arrows, Enter/click opens source note"),
                Line::from(
                    "Graph: hjkl/arrows move, +/-/wheel zoom, drag pan/node, click select, dblclick/Enter open",
                ),
                Line::from(
                    "Graph: a auto-fit, g local/global, d direction, [/] depth, Space expand, t tag filter, T clear tags",
                ),
                Line::from(
                    "Graph: u unresolved toggle, o orphans-only, e edge labels (selected node), c cluster (tag/folder/none), m minimap",
                ),
                Line::from(""),
                Line::from(
                    "Notes: community/Louvain clustering not shipped (no verified pure-Rust impl). Full-text search deferred.",
                ),
            ];
            let popup = centered_rect(80, 70, area);
            frame.render_widget(Clear, popup);
            frame.render_widget(
                Paragraph::new(text)
                    .block(Block::default().borders(Borders::ALL).title("Help"))
                    .wrap(Wrap { trim: false }),
                popup,
            );
        }
        Overlay::Find { query } => {
            let popup = centered_rect(60, 20, area);
            frame.render_widget(Clear, popup);
            let p = Paragraph::new(format!("/{query}")).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Find in preview (Enter next, Esc cancel)"),
            );
            frame.render_widget(p, popup);
        }
        Overlay::QuickOpen { query, selected } => {
            let popup = centered_rect(70, 60, area);
            frame.render_widget(Clear, popup);
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(3), Constraint::Min(1)])
                .split(popup);
            frame.render_widget(
                Paragraph::new(format!("> {query}")).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title("Quick Open (Ctrl+Space / Ctrl+P)"),
                ),
                chunks[0],
            );
            let matches = app.quick_open_matches(&query);
            let items: Vec<ListItem> = matches
                .iter()
                .map(|id| {
                    let title = app
                        .index
                        .as_ref()
                        .and_then(|i| i.note(id))
                        .map(|n| n.title.clone())
                        .unwrap_or_default();
                    ListItem::new(format!("{}  ({})", title, id))
                })
                .collect();
            let mut state = ListState::default();
            if !matches.is_empty() {
                state.select(Some(selected.min(matches.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title("Matches"))
                .highlight_style(Style::default().bg(Color::Blue).fg(Color::White));
            frame.render_stateful_widget(list, chunks[1], &mut state);
        }
        Overlay::Picker {
            input,
            selected,
            entries,
            message,
        } => {
            let popup = centered_rect(80, 70, area);
            frame.render_widget(Clear, popup);
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(3),
                    Constraint::Length(3),
                ])
                .split(popup);
            frame.render_widget(
                Paragraph::new(format!("> {input}")).block(
                    Block::default().borders(Borders::ALL).title(
                        "Open vault (Enter open, Tab complete, q quit when no vault, Esc cancel)",
                    ),
                ),
                chunks[0],
            );
            let items: Vec<ListItem> = if entries.is_empty() {
                vec![ListItem::new("(type a directory path; Tab completes)")]
            } else {
                entries
                    .iter()
                    .map(|p| ListItem::new(p.display().to_string()))
                    .collect()
            };
            let mut state = ListState::default();
            if !entries.is_empty() {
                state.select(Some(selected.min(entries.len() - 1)));
            }
            let list = List::new(items)
                .block(Block::default().borders(Borders::ALL).title("Directories"))
                .highlight_style(Style::default().bg(Color::Blue).fg(Color::White));
            frame.render_stateful_widget(list, chunks[1], &mut state);
            let msg = message.unwrap_or_else(|| {
                format!(
                    "Config: {} | --local save: {}",
                    app.loaded.source_label(),
                    app.picker_save_local
                )
            });
            frame.render_widget(
                Paragraph::new(msg)
                    .block(Block::default().borders(Borders::ALL).title("Info"))
                    .wrap(Wrap { trim: false }),
                chunks[2],
            );
        }
        Overlay::Panels { message } => {
            let popup = panels_overlay_rect(area);
            frame.render_widget(Clear, popup);
            let mut lines: Vec<Line> = Vec::new();
            for pane in ALL_PANES {
                let visible = app.is_visible(pane);
                let mark = if visible { "x" } else { " " };
                let mut text = format!("{}. [{}] {}", pane.index() + 1, mark, pane.label());
                if !visible {
                    text.push_str(" (hidden)");
                }
                if app.maximized_panel == Some(pane) {
                    text.push_str(" [maximized]");
                }
                if app.focus == pane && visible {
                    text.push_str(" [focused]");
                }
                lines.push(Line::from(text));
            }
            lines.push(Line::from(""));
            lines.push(Line::from("1-4 toggle visibility | Esc/q close"));
            if let Some(message) = &message {
                lines.push(Line::styled(
                    message.clone(),
                    Style::default()
                        .fg(Color::Black)
                        .bg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            frame.render_widget(
                Paragraph::new(lines)
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title("Panels (toggle visibility)"),
                    )
                    .wrap(Wrap { trim: false }),
                popup,
            );
        }
        Overlay::ConfirmCreate { display, path, .. } => {
            let popup = centered_rect(70, 25, area);
            frame.render_widget(Clear, popup);
            let text = format!(
                "Create note for unresolved link '{}'? \n\nPath: {}\n\n[y/Enter] create + open in $EDITOR   [n/Esc] cancel",
                display,
                path.display()
            );
            frame.render_widget(
                Paragraph::new(text)
                    .block(Block::default().borders(Borders::ALL).title("Create note"))
                    .wrap(Wrap { trim: false }),
                popup,
            );
        }
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_tree_builds_dirs_and_notes() {
        let ids = vec![
            "dir1/note1.md".to_string(),
            "dir1/note2.md".to_string(),
            "dir2/note3.md".to_string(),
            "root.md".to_string(),
        ];
        let collapsed = BTreeSet::new();
        let rows = build_file_rows(&ids, &collapsed);
        let labels: Vec<String> = rows
            .iter()
            .map(|r| match &r.kind {
                FileRowKind::Dir { path } => format!("D:{}:{}", r.depth, path),
                FileRowKind::Note { id } => format!("N:{}:{}", r.depth, id),
            })
            .collect();
        assert!(labels.contains(&"D:0:dir1".to_string()));
        assert!(labels.contains(&"N:1:dir1/note1.md".to_string()));
        assert!(labels.contains(&"D:0:dir2".to_string()));
        assert!(labels.contains(&"N:0:root.md".to_string()));
    }

    #[test]
    fn file_tree_collapse_hides_descendants() {
        let ids = vec![
            "dir1/note1.md".to_string(),
            "dir1/note2.md".to_string(),
            "dir2/note3.md".to_string(),
        ];
        let mut collapsed = BTreeSet::new();
        collapsed.insert("dir1".to_string());
        let rows = build_file_rows(&ids, &collapsed);
        assert!(rows.iter().any(
            |r| matches!(&r.kind, FileRowKind::Dir { path } if path == "dir1" && r.collapsed)
        ));
        assert!(
            !rows
                .iter()
                .any(|r| matches!(&r.kind, FileRowKind::Note { id } if id == "dir1/note1.md"))
        );
        assert!(
            rows.iter()
                .any(|r| matches!(&r.kind, FileRowKind::Note { id } if id == "dir2/note3.md"))
        );
    }

    #[test]
    fn collapse_unrelated_dir_keeps_visible_note_selected() {
        let ids = vec!["dir1/note1.md".to_string(), "dir2/note3.md".to_string()];
        let mut collapsed = BTreeSet::new();
        let rows_before = build_file_rows(&ids, &collapsed);
        let selected_note = "dir2/note3.md".to_string();
        let selected_before = rows_before
            .iter()
            .find(|r| matches!(&r.kind, FileRowKind::Note { id } if id == &selected_note))
            .map(|r| r.kind.clone());

        collapsed.insert("dir1".to_string());
        let rows_after = build_file_rows(&ids, &collapsed);
        let sel = selection_index_after_dir_toggle(
            &rows_after,
            "dir1",
            selected_before.as_ref(),
            Some(&selected_note),
        );
        let selected_row = sel.and_then(|i| rows_after.get(i));
        assert!(matches!(
            selected_row.map(|r| &r.kind),
            Some(FileRowKind::Note { id }) if id == "dir2/note3.md"
        ));
    }

    fn area(width: u16, height: u16) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    fn visible_set(panes: &[Pane]) -> BTreeSet<Pane> {
        panes.iter().copied().collect()
    }

    #[test]
    fn layout_all_visible_matches_original_proportions() {
        let layout = compute_layout_with(area(100, 31), &visible_set(&ALL_PANES), None);
        assert_eq!(layout.files.width, 22);
        assert_eq!(layout.preview.width, 43);
        assert_eq!(layout.graph.width, 35);
        assert_eq!(layout.graph.height + layout.backlinks.height, 30);
        assert_eq!(layout.status.height, 1);
    }

    #[test]
    fn layout_hidden_panes_leave_no_gap_or_zero_size_visible() {
        // Every non-empty visibility combination at supported sizes
        // (including the minimum 40x12 and an odd 41x13): visible panes are
        // non-zero and tile the main area without gaps or overlaps.
        for (w, h) in [(120u16, 40u16), (40, 12), (41, 13)] {
            for mask in 1u8..16 {
                let visible: BTreeSet<Pane> = ALL_PANES
                    .into_iter()
                    .filter(|pane| mask & (1 << pane.index()) != 0)
                    .collect();
                let layout = compute_layout_with(area(w, h), &visible, None);
                let mut covered: BTreeSet<(u16, u16)> = BTreeSet::new();
                for pane in ALL_PANES {
                    let rect = layout.area_for(pane);
                    if visible.contains(&pane) {
                        assert!(
                            rect.width > 0 && rect.height > 0,
                            "{w}x{h} mask {mask} pane {pane:?} zero-size"
                        );
                        for y in rect.y..rect.y + rect.height {
                            for x in rect.x..rect.x + rect.width {
                                assert!(
                                    covered.insert((x, y)),
                                    "{w}x{h} mask {mask} overlap at {x},{y}"
                                );
                            }
                        }
                    } else {
                        assert_eq!(
                            rect,
                            Rect::default(),
                            "{w}x{h} mask {mask} pane {pane:?} not removed"
                        );
                    }
                }
                assert_eq!(
                    covered.len(),
                    w as usize * (h - 1) as usize,
                    "{w}x{h} mask {mask} main area not fully tiled"
                );
            }
        }
    }

    #[test]
    fn title_control_rects_inside_pane_or_absent_at_minimum_size() {
        // At 40x12 some panes are narrower than the drawing predicate:
        // their rects must be empty (inert), never partially outside.
        let layout = compute_layout(area(40, 12));
        for pane in ALL_PANES {
            let pane_area = layout.area_for(pane);
            for rect in [title_maximize_rect(pane_area), title_edit_rect(pane_area)] {
                if rect == Rect::default() {
                    assert!(
                        !title_controls_drawn(pane_area),
                        "{pane:?} empty rect but controls drawn at {pane_area:?}"
                    );
                } else {
                    assert!(title_controls_drawn(pane_area), "{pane:?}");
                    assert!(
                        rect.x >= pane_area.x
                            && rect.y >= pane_area.y
                            && rect.x + rect.width <= pane_area.x + pane_area.width
                            && rect.y + rect.height <= pane_area.y + pane_area.height,
                        "{pane:?} rect {rect:?} escapes pane {pane_area:?}"
                    );
                    assert_eq!(rect.y, pane_area.y);
                }
            }
        }
        // A too-narrow pane (width < 10) draws nothing and hits nothing.
        let narrow = Rect {
            x: 3,
            y: 2,
            width: 9,
            height: 5,
        };
        assert_eq!(title_maximize_rect(narrow), Rect::default());
        assert_eq!(title_edit_rect(narrow), Rect::default());
        let short = Rect {
            x: 0,
            y: 0,
            width: 20,
            height: 1,
        };
        assert_eq!(title_maximize_rect(short), Rect::default());
        assert_eq!(title_edit_rect(short), Rect::default());
    }

    #[test]
    fn pane_title_fits_width_budget_and_keeps_max_suffix() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 40,
            height: 5,
        };
        let budget = 40 - 9;
        let long_graph =
            "Graph [local live depth=2 dir=both unl=off orphans=off labels=off cluster=tag]";
        let fitted = fit_pane_title(long_graph, " [MAX:z restore]", area);
        assert!(
            fitted.ends_with(" [MAX:z restore]"),
            "suffix lost: {fitted:?}"
        );
        assert!(
            UnicodeWidthStr::width(fitted.as_str()) <= budget,
            "over budget: {fitted:?}"
        );
        // CJK base: display width, not char count, decides truncation.
        let cjk_base = format!("Preview - {}", "\u{30db}".repeat(20));
        let fitted = fit_pane_title(&cjk_base, " [MAX:z restore]", area);
        assert!(
            fitted.ends_with(" [MAX:z restore]"),
            "suffix lost: {fitted:?}"
        );
        assert!(
            UnicodeWidthStr::width(fitted.as_str()) <= budget,
            "over budget: {fitted:?}"
        );
        // Without a suffix the long title still fits the budget.
        let fitted = fit_pane_title(long_graph, "", area);
        assert!(UnicodeWidthStr::width(fitted.as_str()) <= budget);
    }

    #[test]
    fn layout_maximized_pane_fills_main_and_hiding_right_pane_reflows() {
        let layout =
            compute_layout_with(area(100, 31), &visible_set(&ALL_PANES), Some(Pane::Graph));
        assert_eq!(
            layout.graph,
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 30
            }
        );
        assert_eq!(layout.files, Rect::default());

        // Only Graph in the right column: full right-column height + width
        // freed by hiding Preview goes to Files/Graph.
        let visible = visible_set(&[Pane::Files, Pane::Graph]);
        let layout = compute_layout_with(area(100, 31), &visible, None);
        assert_eq!(layout.graph.height, 30);
        assert_eq!(layout.backlinks, Rect::default());
        assert_eq!(layout.files.width + layout.graph.width, 100);
    }

    #[test]
    fn focus_cycling_skips_hidden_and_wraps() {
        let visible = visible_set(&[Pane::Files, Pane::Graph]);
        assert_eq!(next_visible_pane(Pane::Files, &visible), Pane::Graph);
        assert_eq!(next_visible_pane(Pane::Graph, &visible), Pane::Files);
        assert_eq!(prev_visible_pane(Pane::Files, &visible), Pane::Graph);
        let single = visible_set(&[Pane::Preview]);
        assert_eq!(next_visible_pane(Pane::Preview, &single), Pane::Preview);
        assert_eq!(prev_visible_pane(Pane::Preview, &single), Pane::Preview);
    }

    #[test]
    fn toggle_visibility_guards_last_panel_and_moves_focus() {
        let mut hidden = BTreeSet::new();
        let mut focus = Pane::Preview;
        let mut maximized = Some(Pane::Preview);
        // Hiding focused + maximized Preview: focus moves to next visible
        // (Graph), maximize ends.
        toggle_panel_visibility_in_set(&mut hidden, &mut focus, &mut maximized, Pane::Preview)
            .expect("hide preview");
        assert_eq!(focus, Pane::Graph);
        assert_eq!(maximized, None);
        // Hide everything else down to one visible panel, then guard fires.
        for pane in [Pane::Graph, Pane::Backlinks] {
            toggle_panel_visibility_in_set(&mut hidden, &mut focus, &mut maximized, pane)
                .expect("hide");
        }
        assert_eq!(focus, Pane::Files);
        let err =
            toggle_panel_visibility_in_set(&mut hidden, &mut focus, &mut maximized, Pane::Files);
        assert!(err.is_err());
        assert!(visible_pane_set(&hidden).contains(&Pane::Files));
        // Showing again works and does not move focus.
        toggle_panel_visibility_in_set(&mut hidden, &mut focus, &mut maximized, Pane::Graph)
            .expect("show graph");
        assert_eq!(focus, Pane::Files);
    }

    #[test]
    fn file_tree_emits_note_when_path_prefix_is_shared_with_dir() {
        let ids = vec!["foo.md".to_string(), "foo.md/bar.md".to_string()];
        let collapsed = BTreeSet::new();
        let rows = build_file_rows(&ids, &collapsed);
        assert!(
            rows.iter()
                .any(|r| matches!(&r.kind, FileRowKind::Note { id } if id == "foo.md"))
        );
        assert!(
            rows.iter()
                .any(|r| matches!(&r.kind, FileRowKind::Dir { path } if path == "foo.md"))
        );
        assert!(
            rows.iter()
                .any(|r| matches!(&r.kind, FileRowKind::Note { id } if id == "foo.md/bar.md"))
        );
    }
}
