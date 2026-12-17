//! Graph model, filtering, force-directed layout, and background simulation.
//!
//! Layout uses a simple Fruchterman-Reingold pass (own implementation, no
//! external layout crate). The simulation runs on a background thread and
//! publishes positions via a shared snapshot so the UI thread never blocks on
//! physics.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::index::VaultIndex;
use crate::parse::LinkKind;

/// Maximum nodes for live physics. Above this, positions are static.
pub const LIVE_PHYSICS_CAP: usize = 500;
/// Above this, no live simulation and layout is computed once (static).
pub const STATIC_CAP: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphView {
    Local,
    Global,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectionFilter {
    Both,
    Outgoing,
    Incoming,
}

impl DirectionFilter {
    pub fn next(self) -> Self {
        match self {
            DirectionFilter::Both => DirectionFilter::Outgoing,
            DirectionFilter::Outgoing => DirectionFilter::Incoming,
            DirectionFilter::Incoming => DirectionFilter::Both,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DirectionFilter::Both => "both",
            DirectionFilter::Outgoing => "outgoing",
            DirectionFilter::Incoming => "incoming",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterMode {
    Tag,
    Folder,
    None,
}

impl ClusterMode {
    pub fn next(self) -> Self {
        match self {
            ClusterMode::Tag => ClusterMode::Folder,
            ClusterMode::Folder => ClusterMode::None,
            ClusterMode::None => ClusterMode::Tag,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ClusterMode::Tag => "tag",
            ClusterMode::Folder => "folder",
            ClusterMode::None => "none",
        }
    }
}

#[derive(Debug, Clone)]
pub struct GraphFilters {
    pub view: GraphView,
    pub depth: usize,
    pub direction: DirectionFilter,
    /// Lowercased tag names; empty = no tag filter.
    pub tags: BTreeSet<String>,
    pub show_unresolved: bool,
    pub orphans_only: bool,
}

impl Default for GraphFilters {
    fn default() -> Self {
        Self {
            view: GraphView::Local,
            depth: 1,
            direction: DirectionFilter::Both,
            tags: BTreeSet::new(),
            show_unresolved: false,
            orphans_only: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Note,
    Unresolved,
}

#[derive(Debug, Clone)]
pub struct GraphNode {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    /// Backlink count (notes only), used for sizing.
    pub backlink_count: usize,
    /// Primary tag (lowercased) for tag clustering/coloring.
    pub primary_tag: Option<String>,
    /// Top folder/path component for folder clustering.
    pub folder: String,
}

#[derive(Debug, Clone)]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
    pub kind: LinkKind,
    pub count: usize,
    /// Label text for incident-edge display (alias/heading), may be empty.
    pub label: String,
}

#[derive(Debug, Clone, Default)]
pub struct GraphData {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    /// node id -> index in `nodes`
    pub node_index: HashMap<String, usize>,
}

impl GraphData {
    pub fn node(&self, id: &str) -> Option<&GraphNode> {
        self.node_index.get(id).and_then(|&i| self.nodes.get(i))
    }

    pub fn node_idx(&self, id: &str) -> Option<usize> {
        self.node_index.get(id).copied()
    }
}

/// Build graph data from the index according to filters and the active note.
pub fn build_graph_data(
    index: &VaultIndex,
    active: Option<&str>,
    filters: &GraphFilters,
) -> GraphData {
    let mut visible: BTreeSet<String> = BTreeSet::new();

    match filters.view {
        GraphView::Global => {
            for id in index.note_ids() {
                visible.insert(id.clone());
            }
            if filters.show_unresolved {
                // unresolved targets are represented by raw names (prefixed to avoid collisions)
                for u in index.unresolved() {
                    visible.insert(unresolved_id(&u.raw));
                }
            }
        }
        GraphView::Local => {
            if let Some(active) = active
                && (index.note(active).is_some() || filters.show_unresolved)
            {
                let mut q: VecDeque<(String, usize)> = VecDeque::new();
                let mut seen: HashSet<String> = HashSet::new();
                q.push_back((active.to_string(), 0));
                seen.insert(active.to_string());
                visible.insert(active.to_string());
                while let Some((cur, d)) = q.pop_front() {
                    if d >= filters.depth {
                        continue;
                    }
                    // outgoing
                    if matches!(
                        filters.direction,
                        DirectionFilter::Both | DirectionFilter::Outgoing
                    ) {
                        for link in index.outgoing(&cur) {
                            if let Some(target) = &link.target {
                                if seen.insert(target.clone()) {
                                    visible.insert(target.clone());
                                    q.push_back((target.clone(), d + 1));
                                }
                            } else if filters.show_unresolved && !link.attachment && !link.external
                            {
                                let uid = unresolved_id(&link.raw_target);
                                if seen.insert(uid.clone()) {
                                    visible.insert(uid);
                                }
                            }
                        }
                    }
                    // incoming (backlinks)
                    if matches!(
                        filters.direction,
                        DirectionFilter::Both | DirectionFilter::Incoming
                    ) {
                        for src in index.backlinks(&cur) {
                            if seen.insert(src.clone()) {
                                visible.insert(src.clone());
                                q.push_back((src.clone(), d + 1));
                            }
                        }
                    }
                }
            }
        }
    }

    // Apply tag/orphan filters on notes (unresolved nodes kept only if show_unresolved and connected context).
    if !filters.tags.is_empty() {
        visible.retain(|id| {
            if let Some(note) = index.note(id) {
                note.tags.iter().any(|t| filters.tags.contains(t))
            } else {
                // unresolved node: keep if it was included and show_unresolved is on
                filters.show_unresolved && id.starts_with("unresolved:")
            }
        });
        // Ensure active note remains visible for context when local? Spec says filters applied before layout;
        // keeping active note avoids confusing empty graph if it doesn't match tag.
        if let Some(active) = active
            && index.note(active).is_some()
        {
            // only keep active if it matches? No, filters apply before layout; respect filter.
            // But avoid losing everything silently: we won't force-add.
            let _ = active;
        }
    }

    if filters.orphans_only {
        visible.retain(|id| {
            if index.note(id).is_some() {
                let out = index.outgoing(id).iter().any(|l| l.target.is_some());
                let incoming = !index.backlinks(id).is_empty();
                !out && !incoming
            } else {
                false
            }
        });
    }

    // Build nodes.
    let mut nodes: Vec<GraphNode> = Vec::new();
    for id in &visible {
        if let Some(note) = index.note(id) {
            let backlink_count = index.backlinks(id).len();
            let primary_tag = note.tags.first().cloned();
            let folder = id
                .rsplit_once('/')
                .map(|(dir, _)| dir.split('/').next().unwrap_or(dir).to_string())
                .unwrap_or_else(|| "(root)".to_string());
            nodes.push(GraphNode {
                id: id.clone(),
                label: note.title.clone(),
                kind: NodeKind::Note,
                backlink_count,
                primary_tag,
                folder,
            });
        } else if filters.show_unresolved
            && let Some(raw) = id.strip_prefix("unresolved:")
        {
            nodes.push(GraphNode {
                id: id.clone(),
                label: raw.to_string(),
                kind: NodeKind::Unresolved,
                backlink_count: 0,
                primary_tag: None,
                folder: "(unresolved)".to_string(),
            });
        }
    }
    nodes.sort_by(|a, b| a.id.cmp(&b.id));
    let mut node_index: HashMap<String, usize> = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        node_index.insert(n.id.clone(), i);
    }

    // Build edges among visible nodes.
    let mut edges: Vec<GraphEdge> = Vec::new();
    // Use collapsed edges from index when possible.
    for e in index.edges() {
        if !node_index.contains_key(&e.source) || !node_index.contains_key(&e.target) {
            continue;
        }
        let label = edge_label_for(index, &e.source, &e.target, e.kind);
        edges.push(GraphEdge {
            source: e.source.clone(),
            target: e.target.clone(),
            kind: e.kind,
            count: e.count,
            label,
        });
    }
    // Add unresolved edges (not in index.edges collapsed as unresolved targets have no NoteId target).
    if filters.show_unresolved {
        let mut unresolved_edge_counts: BTreeMap<(String, String, LinkKind), (usize, String)> =
            BTreeMap::new();
        for id in node_index.keys() {
            if index.note(id).is_none() {
                continue;
            }
            for link in index.outgoing(id) {
                if link.target.is_some() || link.attachment || link.external {
                    continue;
                }
                let uid = unresolved_id(&link.raw_target);
                if !node_index.contains_key(&uid) {
                    continue;
                }
                let entry = unresolved_edge_counts
                    .entry((id.clone(), uid.clone(), link.kind))
                    .or_insert((
                        0,
                        edge_label_for_link(link.alias.as_deref(), link.heading.as_deref()),
                    ));
                entry.0 += 1;
                if entry.1.is_empty() {
                    entry.1 = edge_label_for_link(link.alias.as_deref(), link.heading.as_deref());
                }
            }
        }
        for ((source, target, kind), (count, label)) in unresolved_edge_counts {
            edges.push(GraphEdge {
                source,
                target,
                kind,
                count,
                label,
            });
        }
    }

    // If direction filter is outgoing/incoming in global view, we still show nodes but edges are directional;
    // edge visibility is natural. For local BFS we already constrained.

    GraphData {
        nodes,
        edges,
        node_index,
    }
}

pub fn unresolved_id(raw: &str) -> String {
    format!("unresolved:{raw}")
}

fn edge_label_for(index: &VaultIndex, source: &str, target: &str, kind: LinkKind) -> String {
    // Find first matching link to get alias/heading.
    for link in index.outgoing(source) {
        if link.target.as_deref() == Some(target) && link.kind == kind {
            return edge_label_for_link(link.alias.as_deref(), link.heading.as_deref());
        }
    }
    String::new()
}

fn edge_label_for_link(alias: Option<&str>, heading: Option<&str>) -> String {
    if let Some(a) = alias.map(str::trim).filter(|s| !s.is_empty()) {
        return a.to_string();
    }
    if let Some(h) = heading.map(str::trim).filter(|s| !s.is_empty()) {
        return format!("#{h}");
    }
    String::new()
}

#[derive(Debug, Clone)]
pub struct LayoutNode {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub pinned: bool,
}

#[derive(Debug, Clone, Default)]
pub struct LayoutSnapshot {
    pub positions: HashMap<String, (f64, f64)>,
    pub bounds: (f64, f64, f64, f64), // min_x, min_y, max_x, max_y
    pub node_count: usize,
    pub edge_count: usize,
    pub static_layout: bool,
}

impl LayoutSnapshot {
    pub fn position(&self, id: &str) -> Option<(f64, f64)> {
        self.positions.get(id).copied()
    }
}

/// Shared state between UI thread and simulation thread.
struct SimState {
    nodes: Vec<LayoutNode>,
    edges: Vec<(usize, usize)>, // indices into nodes
    iterations_left: usize,
    static_layout: bool,
    changed: bool,
    /// Canonical topology signature to avoid restarting simulation when the
    /// visible graph did not actually change (selection-only actions rebuild).
    topology: (Vec<String>, Vec<(usize, usize)>),
}

pub struct GraphSimulation {
    state: Arc<Mutex<SimState>>,
    snapshot: Arc<Mutex<LayoutSnapshot>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl GraphSimulation {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(SimState {
            nodes: Vec::new(),
            edges: Vec::new(),
            iterations_left: 0,
            static_layout: true,
            changed: false,
            topology: (Vec::new(), Vec::new()),
        }));
        let snapshot = Arc::new(Mutex::new(LayoutSnapshot::default()));
        let stop = Arc::new(AtomicBool::new(false));

        let state_t = Arc::clone(&state);
        let snapshot_t = Arc::clone(&snapshot);
        let stop_t = Arc::clone(&stop);
        let join = thread::spawn(move || simulation_loop(state_t, snapshot_t, stop_t));

        Self {
            state,
            snapshot,
            stop,
            join: Some(join),
        }
    }

    pub fn snapshot(&self) -> LayoutSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Update the graph topology. Positions for existing ids are preserved.
    pub fn update_graph(&self, data: &GraphData) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());

        let n = data.nodes.len();
        let mut edges: Vec<(usize, usize)> = Vec::new();
        for e in &data.edges {
            if let (Some(&s), Some(&t)) = (
                data.node_index.get(&e.source),
                data.node_index.get(&e.target),
            ) && s != t
            {
                edges.push((s, t));
            }
        }
        edges.sort_unstable();
        edges.dedup();
        let node_ids: Vec<String> = data.nodes.iter().map(|n| n.id.clone()).collect();
        let new_topology = (node_ids.clone(), edges.clone());

        // Selection-only / no-op rebuilds must not restart physics or re-layout.
        if state.topology == new_topology {
            let static_layout = n > STATIC_CAP;
            state.static_layout = static_layout;
            // If a static layout finished, keep it settled. For live layouts that
            // already settled (iterations_left == 0), do not restart.
            drop(state);
            return;
        }

        let old_positions: HashMap<String, (f64, f64, bool)> = state
            .nodes
            .iter()
            .map(|n| (n.id.clone(), (n.x, n.y, n.pinned)))
            .collect();

        let mut nodes: Vec<LayoutNode> = Vec::with_capacity(n);
        for (i, node) in data.nodes.iter().enumerate() {
            if let Some((x, y, pinned)) = old_positions.get(&node.id).copied() {
                nodes.push(LayoutNode {
                    id: node.id.clone(),
                    x,
                    y,
                    vx: 0.0,
                    vy: 0.0,
                    pinned,
                });
            } else {
                // Deterministic initial placement on a circle.
                let angle = if n == 0 {
                    0.0
                } else {
                    (i as f64) * 2.0 * PI / (n as f64)
                };
                let radius = 10.0 + (n as f64).sqrt() * 2.0;
                nodes.push(LayoutNode {
                    id: node.id.clone(),
                    x: radius * angle.cos(),
                    y: radius * angle.sin(),
                    vx: 0.0,
                    vy: 0.0,
                    pinned: false,
                });
            }
        }

        let static_layout = n > STATIC_CAP;
        let had_previous_layout = !old_positions.is_empty();
        let iterations_left = if n == 0 {
            0
        } else if n > STATIC_CAP {
            // Precompute/static: run a fixed number of iterations then stop.
            300
        } else if n > LIVE_PHYSICS_CAP {
            // Slower tick range: limited iterations.
            200
        } else {
            // Live physics.
            300
        };

        // For a brand new layout, give more iterations so it settles quickly.
        let iterations_left = if had_previous_layout {
            iterations_left
        } else {
            iterations_left.max(350)
        };

        state.nodes = nodes;
        state.edges = edges;
        state.static_layout = static_layout;
        state.iterations_left = iterations_left;
        state.changed = true;
        state.topology = new_topology;
        drop(state);
        // Publish an immediate snapshot so UI sees nodes.
        publish_snapshot(&self.state, &self.snapshot);
    }

    /// Pin/move a node (drag). Marks layout as needing some reheating.
    pub fn set_node_position(&self, id: &str, x: f64, y: f64, pin: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(node) = state.nodes.iter_mut().find(|n| n.id == id) {
            node.x = x;
            node.y = y;
            node.vx = 0.0;
            node.vy = 0.0;
            node.pinned = pin;
            // Reheat locally unless static.
            if !state.static_layout && state.iterations_left < 80 {
                state.iterations_left = 80;
            }
            state.changed = true;
        }
        drop(state);
        publish_snapshot(&self.state, &self.snapshot);
    }

    pub fn unpin_node(&self, id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(node) = state.nodes.iter_mut().find(|n| n.id == id) {
            node.pinned = false;
        }
    }

    pub fn reheat(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.static_layout {
            state.iterations_left = state.iterations_left.max(120);
        }
    }

    pub fn is_static(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .static_layout
    }
}

impl Default for GraphSimulation {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for GraphSimulation {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn publish_snapshot(state: &Arc<Mutex<SimState>>, snapshot: &Arc<Mutex<LayoutSnapshot>>) {
    let state = state.lock().unwrap_or_else(|e| e.into_inner());
    let mut positions = HashMap::with_capacity(state.nodes.len());
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for n in &state.nodes {
        positions.insert(n.id.clone(), (n.x, n.y));
        min_x = min_x.min(n.x);
        min_y = min_y.min(n.y);
        max_x = max_x.max(n.x);
        max_y = max_y.max(n.y);
    }
    if state.nodes.is_empty() {
        min_x = -1.0;
        min_y = -1.0;
        max_x = 1.0;
        max_y = 1.0;
    }
    let snap = LayoutSnapshot {
        positions,
        bounds: (min_x, min_y, max_x, max_y),
        node_count: state.nodes.len(),
        edge_count: state.edges.len(),
        static_layout: state.static_layout,
    };
    drop(state);
    *snapshot.lock().unwrap_or_else(|e| e.into_inner()) = snap;
}

fn simulation_loop(
    state: Arc<Mutex<SimState>>,
    snapshot: Arc<Mutex<LayoutSnapshot>>,
    stop: Arc<AtomicBool>,
) {
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let (did_work, static_layout, publish_now) = {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if st.iterations_left == 0 || st.nodes.is_empty() {
                (false, st.static_layout, false)
            } else if st.static_layout {
                // Static/precomputed (>STATIC_CAP): step without publishing
                // intermediate frames (no visible motion), then publish once.
                step_layout(&mut st);
                st.iterations_left -= 1;
                let done = st.iterations_left == 0;
                if done {
                    st.changed = false;
                }
                (true, true, done)
            } else {
                step_layout(&mut st);
                st.iterations_left -= 1;
                st.changed = false;
                (true, false, true)
            }
        };
        if did_work {
            if publish_now {
                publish_snapshot(&state, &snapshot);
            }
            // Slower tick for 500-1000 range; live mode ticks at ~60fps-ish.
            let sleep_ms = if static_layout {
                // Yield between static precompute steps; no intermediate publish.
                2
            } else {
                let n = state.lock().unwrap_or_else(|e| e.into_inner()).nodes.len();
                if n > LIVE_PHYSICS_CAP { 50 } else { 16 }
            };
            if sleep_ms > 0 {
                thread::sleep(Duration::from_millis(sleep_ms));
            }
        } else {
            thread::sleep(Duration::from_millis(30));
        }
    }
}

fn step_layout(state: &mut SimState) {
    let n = state.nodes.len();
    if n == 0 {
        return;
    }
    // FR parameters.
    let area = (n as f64 * 100.0).max(400.0);
    let k = (area / n as f64).sqrt().max(1.0);
    let temperature = (k * 0.5).max(0.5);
    let mut disp: Vec<(f64, f64)> = vec![(0.0, 0.0); n];

    // Repulsive forces (O(n^2), fine for <=1000 in background; static mode precomputes).
    for i in 0..n {
        for j in (i + 1)..n {
            let dx = state.nodes[i].x - state.nodes[j].x;
            let dy = state.nodes[i].y - state.nodes[j].y;
            let dist = (dx * dx + dy * dy).sqrt().max(0.01);
            let force = (k * k) / dist;
            let ux = dx / dist;
            let uy = dy / dist;
            disp[i].0 += ux * force;
            disp[i].1 += uy * force;
            disp[j].0 -= ux * force;
            disp[j].1 -= uy * force;
        }
    }

    // Attractive forces.
    for &(s, t) in &state.edges {
        if s >= n || t >= n {
            continue;
        }
        let dx = state.nodes[s].x - state.nodes[t].x;
        let dy = state.nodes[s].y - state.nodes[t].y;
        let dist = (dx * dx + dy * dy).sqrt().max(0.01);
        let force = (dist * dist) / k;
        let ux = dx / dist;
        let uy = dy / dist;
        disp[s].0 -= ux * force;
        disp[s].1 -= uy * force;
        disp[t].0 += ux * force;
        disp[t].1 += uy * force;
    }

    // Gentle gravity toward center to keep components visible.
    for i in 0..n {
        disp[i].0 -= state.nodes[i].x * 0.01;
        disp[i].1 -= state.nodes[i].y * 0.01;
    }

    for i in 0..n {
        if state.nodes[i].pinned {
            state.nodes[i].vx = 0.0;
            state.nodes[i].vy = 0.0;
            continue;
        }
        let dx = disp[i].0;
        let dy = disp[i].1;
        let dist = (dx * dx + dy * dy).sqrt().max(0.01);
        let limited = dist.min(temperature);
        state.nodes[i].x += (dx / dist) * limited;
        state.nodes[i].y += (dy / dist) * limited;
        state.nodes[i].vx = dx / dist * limited;
        state.nodes[i].vy = dy / dist * limited;
    }
}

/// Utility: find nearest node in direction from selected.
pub fn nearest_in_direction(
    snapshot: &LayoutSnapshot,
    nodes: &[GraphNode],
    selected: &str,
    dir: Dir,
) -> Option<String> {
    let (sx, sy) = snapshot.position(selected)?;
    let mut best: Option<(String, f64)> = None;
    for n in nodes {
        if n.id == selected {
            continue;
        }
        let Some((x, y)) = snapshot.position(&n.id) else {
            continue;
        };
        let dx = x - sx;
        let dy = y - sy;
        let ok = match dir {
            Dir::Left => dx < -0.001,
            Dir::Right => dx > 0.001,
            Dir::Up => dy < -0.001, // smaller y is up in graph coords? we'll be consistent
            Dir::Down => dy > 0.001,
        };
        if !ok {
            continue;
        }
        // Prefer nodes aligned with the direction.
        let primary = match dir {
            Dir::Left | Dir::Right => dx.abs(),
            Dir::Up | Dir::Down => dy.abs(),
        };
        let secondary = match dir {
            Dir::Left | Dir::Right => dy.abs(),
            Dir::Up | Dir::Down => dx.abs(),
        };
        let score = primary + secondary * 2.0 + ((dx * dx + dy * dy).sqrt() * 0.1);
        if best.as_ref().map(|(_, s)| score < *s).unwrap_or(true) {
            best = Some((n.id.clone(), score));
        }
    }
    best.map(|(id, _)| id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}
