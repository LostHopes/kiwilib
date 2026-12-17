//! Vault scan, note model, link resolution, backlinks and graph-ready edges.
//!
//! Design notes:
//! - Note ids are relative paths with forward slashes (e.g. `folder/Note.md`),
//!   stable across reloads and suitable as graph node ids (phase 3).
//! - Resolution order (SPEC §3.2): path → stem → alias → display title.
//!   Ambiguous names pick deterministically and emit a warning (never silent).
//! - Unresolved links are first-class: `ResolvedLink::target == None` plus the
//!   raw target text; aggregated in [`VaultIndex::unresolved`] for phantom nodes.
//! - Incremental updates reparse only the changed file (content-hash skip) and
//!   then rebuild the derived resolution maps from the in-memory notes. That is
//!   O(notes + links) in memory and performs no full disk rescan; a personal
//!   vault is small enough for this to be cheap and it keeps resolution exact.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use crate::parse::{self, Heading, LinkKind, ParsedLink, ParsedNote};

/// Stable note identifier: relative path with `/` separators.
pub type NoteId = String;

/// A file read from disk, ready to be parsed into a [`Note`].
#[derive(Debug, Clone)]
pub struct ScannedFile {
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub content: String,
    pub mtime: Option<SystemTime>,
}

/// One indexed note.
#[derive(Debug, Clone)]
pub struct Note {
    pub id: NoteId,
    pub abs_path: PathBuf,
    /// Display title: frontmatter title → first H1 → filename stem.
    pub title: String,
    pub stem: String,
    pub aliases: Vec<String>,
    /// Merged, normalized (lowercase), deduped tags.
    pub tags: Vec<String>,
    pub headings: Vec<Heading>,
    pub parsed: ParsedNote,
    /// Body text (after frontmatter), used by the preview renderer.
    pub body: String,
    pub content_hash: u64,
}

/// A link after resolution. `outgoing[source][i]` aligns with
/// `notes[source].parsed.links[i]`, which the preview renderer relies on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLink {
    pub source: NoteId,
    pub kind: LinkKind,
    /// Raw target text for display / unresolved phantoms.
    pub raw_target: String,
    /// `None` for unresolved links, attachments, and external URLs.
    pub target: Option<NoteId>,
    pub heading: Option<String>,
    pub block_id: Option<String>,
    pub alias: Option<String>,
    /// Decoded destination for Markdown links.
    pub dest: Option<String>,
    pub byte_start: usize,
    pub byte_end: usize,
    pub external: bool,
    /// Non-Markdown attachment target (image, PDF, ...): rendered as a link
    /// name only and never offered for note creation.
    pub attachment: bool,
}

/// Collapsed directed edge for the graph (phase 3). Parallel links between the
/// same pair with the same kind are collapsed with `count`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub source: NoteId,
    pub target: NoteId,
    pub kind: LinkKind,
    pub count: usize,
}

/// Aggregated unresolved target (phantom node candidate).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedTarget {
    pub raw: String,
    pub count: usize,
    pub attachment: bool,
}

/// Result of an incremental `apply_paths` update.
#[derive(Debug, Clone, Default)]
pub struct ApplyReport {
    pub changed: bool,
    pub warnings: Vec<String>,
}

/// Output of a full disk scan.
#[derive(Debug, Clone, Default)]
pub struct ScanOutcome {
    pub files: Vec<ScannedFile>,
    pub warnings: Vec<String>,
}

/// In-memory vault index.
#[derive(Debug, Clone)]
pub struct VaultIndex {
    root: PathBuf,
    notes: BTreeMap<NoteId, Note>,
    outgoing: BTreeMap<NoteId, Vec<ResolvedLink>>,
    backlinks: BTreeMap<NoteId, Vec<NoteId>>,
    edges: Vec<Edge>,
    unresolved: Vec<UnresolvedTarget>,
    warnings: Vec<String>,
}

impl VaultIndex {
    /// Build an index from already-scanned files.
    pub fn build(root: &Path, files: Vec<ScannedFile>) -> Self {
        let mut notes = BTreeMap::new();
        let mut warnings = Vec::new();
        for file in files {
            match build_note(file) {
                Ok(note) => {
                    notes.insert(note.id.clone(), note);
                }
                Err(err) => warnings.push(err),
            }
        }
        let mut index = Self::assemble(root.to_path_buf(), notes);
        if !warnings.is_empty() {
            warnings.extend(std::mem::take(&mut index.warnings));
            index.warnings = warnings;
        }
        index
    }

    fn assemble(root: PathBuf, notes: BTreeMap<NoteId, Note>) -> Self {
        let data = resolve_all(&notes);
        Self {
            root,
            notes,
            outgoing: data.outgoing,
            backlinks: data.backlinks,
            edges: data.edges,
            unresolved: data.unresolved,
            warnings: data.warnings,
        }
    }

    fn rebuild_derived(&mut self) {
        let data = resolve_all(&self.notes);
        self.outgoing = data.outgoing;
        self.backlinks = data.backlinks;
        self.edges = data.edges;
        self.unresolved = data.unresolved;
        self.warnings = data.warnings;
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn notes(&self) -> &BTreeMap<NoteId, Note> {
        &self.notes
    }

    pub fn note_ids(&self) -> impl Iterator<Item = &NoteId> {
        self.notes.keys()
    }

    pub fn note(&self, id: &str) -> Option<&Note> {
        self.notes.get(id)
    }

    pub fn note_count(&self) -> usize {
        self.notes.len()
    }

    pub fn outgoing(&self, id: &str) -> &[ResolvedLink] {
        self.outgoing.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Notes with resolved links *to* `id` (linked mentions only).
    pub fn backlinks(&self, id: &str) -> &[NoteId] {
        self.backlinks.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    pub fn unresolved(&self) -> &[UnresolvedTarget] {
        &self.unresolved
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn link_count(&self) -> usize {
        self.outgoing.values().map(Vec::len).sum()
    }

    /// Notes in deterministic path order (for the files pane).
    pub fn notes_sorted(&self) -> Vec<&Note> {
        self.notes.values().collect()
    }

    /// Tags across the vault with note counts, most frequent first.
    pub fn tags_ranked(&self) -> Vec<(String, usize)> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for note in self.notes.values() {
            for tag in &note.tags {
                *counts.entry(tag.as_str()).or_insert(0) += 1;
            }
        }
        let mut ranked: Vec<(String, usize)> = counts
            .into_iter()
            .map(|(tag, count)| (tag.to_string(), count))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked
    }

    /// Reload everything from disk (manual `r` rescan; also the recovery path
    /// when the watcher is degraded). Returns current warnings.
    pub fn rescan(&mut self) -> Result<Vec<String>, String> {
        let outcome = scan_vault(&self.root)?;
        let mut parse_warnings = Vec::new();
        let mut notes = BTreeMap::new();
        for file in outcome.files {
            match build_note(file) {
                Ok(note) => {
                    notes.insert(note.id.clone(), note);
                }
                Err(err) => parse_warnings.push(err),
            }
        }
        self.notes = notes;
        self.rebuild_derived();
        let mut all = outcome.warnings;
        all.extend(parse_warnings);
        all.extend(std::mem::take(&mut self.warnings));
        self.warnings = all.clone();
        Ok(all)
    }

    /// Apply a batch of changed filesystem paths (create/modify/delete/rename).
    /// Only changed `.md` files are re-read and reparsed; unchanged content is
    /// hash-skipped. A directory event falls back to a full reconcile.
    pub fn apply_paths(&mut self, paths: &[PathBuf]) -> ApplyReport {
        let mut report = ApplyReport::default();
        for path in paths {
            if path.strip_prefix(&self.root).is_err() {
                continue;
            }
            if path.is_dir() {
                match self.rescan() {
                    Ok(warnings) => report.warnings.extend(warnings),
                    Err(err) => report.warnings.push(err),
                }
                report.changed = true;
                return report;
            }
            if !is_md_path(path) {
                continue;
            }
            let id = relative_slash_path(&self.root, path);
            if path.is_file() {
                match fs::read_to_string(path) {
                    Ok(content) => {
                        let hash = hash_str(&content);
                        if self.notes.get(&id).map(|note| note.content_hash) == Some(hash) {
                            continue;
                        }
                        let scanned = ScannedFile {
                            rel_path: id.clone(),
                            abs_path: path.clone(),
                            content,
                            mtime: fs::metadata(path).ok().and_then(|m| m.modified().ok()),
                        };
                        match build_note(scanned) {
                            Ok(note) => {
                                self.notes.insert(id, note);
                                report.changed = true;
                            }
                            Err(err) => report.warnings.push(err),
                        }
                    }
                    Err(err) => {
                        if self.notes.remove(&id).is_some() {
                            report.changed = true;
                        }
                        report
                            .warnings
                            .push(format!("cannot read {}: {err}", path.display()));
                    }
                }
            } else if self.notes.remove(&id).is_some() {
                // File vanished or was removed: drop the note; inbound links
                // automatically become unresolved phantoms on re-resolution.
                report.changed = true;
            }
        }
        if report.changed {
            self.rebuild_derived();
        }
        if !report.warnings.is_empty() {
            self.warnings.extend(report.warnings.iter().cloned());
        }
        report
    }

    /// Where a note for an unresolved link should be created, following the
    /// resolution rules (wiki targets from vault root, Markdown destinations
    /// relative to the source). `None` when the link cannot create a note
    /// (external, attachment, empty, or escaping the vault).
    pub fn create_path_for_unresolved(
        &self,
        source_id: &str,
        link: &ResolvedLink,
    ) -> Option<PathBuf> {
        if link.target.is_some() || link.external || link.attachment {
            return None;
        }
        let rel = match link.kind {
            LinkKind::Wiki | LinkKind::Embed => normalize_relative("", &link.raw_target)?,
            LinkKind::Markdown => {
                let dest = link.dest.as_deref()?;
                let (path_part, _) = split_markdown_anchor(dest);
                if path_part.is_empty() {
                    return None;
                }
                let source_dir = source_id.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
                normalize_relative(source_dir, path_part)?
            }
        };
        let rel = if rel.to_lowercase().ends_with(".md") {
            rel
        } else {
            format!("{rel}.md")
        };
        Some(self.root.join(rel))
    }
}

/// Full disk scan + index build.
pub fn open_vault(root: &Path) -> Result<VaultIndex, String> {
    let outcome = scan_vault(root)?;
    let mut index = VaultIndex::build(root, outcome.files);
    if !outcome.warnings.is_empty() {
        let mut all = outcome.warnings;
        all.extend(std::mem::take(&mut index.warnings));
        index.warnings = all;
    }
    Ok(index)
}

/// Recursively scan `root` for `*.md` files, skipping hidden directories
/// (`.kiwilib`, `.git`, ...) and `node_modules`.
pub fn scan_vault(root: &Path) -> Result<ScanOutcome, String> {
    let mut outcome = ScanOutcome::default();
    let read_dir =
        fs::read_dir(root).map_err(|err| format!("cannot read vault {}: {err}", root.display()))?;
    walk_dir(root, root, &mut outcome);
    drop(read_dir);
    outcome.files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(outcome)
}

fn walk_dir(root: &Path, dir: &Path, outcome: &mut ScanOutcome) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            outcome
                .warnings
                .push(format!("cannot read directory {}: {err}", dir.display()));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if file_type.is_dir() {
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            walk_dir(root, &path, outcome);
        } else if file_type.is_file() {
            if name.starts_with('.') || !is_md_path(&path) {
                continue;
            }
            match fs::read_to_string(&path) {
                Ok(content) => {
                    let rel_path = relative_slash_path(root, &path);
                    let mtime = entry.metadata().ok().and_then(|m| m.modified().ok());
                    outcome.files.push(ScannedFile {
                        rel_path,
                        abs_path: path,
                        content,
                        mtime,
                    });
                }
                Err(err) => outcome
                    .warnings
                    .push(format!("cannot read {}: {err}", path.display())),
            }
        }
    }
}

fn is_md_path(path: &Path) -> bool {
    path.extension()
        .map(|ext| ext.to_string_lossy().eq_ignore_ascii_case("md"))
        .unwrap_or(false)
}

fn relative_slash_path(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    rel.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn hash_str(content: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

fn build_note(file: ScannedFile) -> Result<Note, String> {
    let parsed = parse::parse_note(&file.content);
    let body_start = parsed.body_start.min(file.content.len());
    let body = file.content[body_start..].to_string();
    let stem = Path::new(&file.rel_path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| file.rel_path.clone());

    let title = parsed
        .frontmatter_title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            parsed
                .first_h1()
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty())
        })
        .unwrap_or_else(|| stem.clone());

    let aliases = parsed
        .aliases
        .iter()
        .map(|alias| alias.trim().to_string())
        .filter(|alias| !alias.is_empty())
        .collect();

    let tags = parsed.tags();
    let content_hash = hash_str(&file.content);

    Ok(Note {
        id: file.rel_path,
        abs_path: file.abs_path,
        title,
        stem,
        aliases,
        tags,
        headings: parsed.headings.clone(),
        parsed,
        body,
        content_hash,
    })
}

struct ResolvedData {
    outgoing: BTreeMap<NoteId, Vec<ResolvedLink>>,
    backlinks: BTreeMap<NoteId, Vec<NoteId>>,
    edges: Vec<Edge>,
    unresolved: Vec<UnresolvedTarget>,
    warnings: Vec<String>,
}

fn resolve_all(notes: &BTreeMap<NoteId, Note>) -> ResolvedData {
    let lookup = Lookup::new(notes);
    let mut outgoing = BTreeMap::new();
    let mut backlink_sets: BTreeMap<NoteId, BTreeSet<NoteId>> = BTreeMap::new();
    let mut edge_counts: BTreeMap<(NoteId, NoteId, LinkKind), usize> = BTreeMap::new();
    let mut unresolved_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut warnings = Vec::new();

    for (source_id, note) in notes {
        let mut resolved_links = Vec::with_capacity(note.parsed.links.len());
        for pl in &note.parsed.links {
            let mut rl = ResolvedLink {
                source: source_id.clone(),
                kind: pl.kind,
                raw_target: display_raw(pl),
                target: None,
                heading: pl.heading.clone(),
                block_id: pl.block_id.clone(),
                alias: pl.alias.clone(),
                dest: pl.dest.clone(),
                byte_start: pl.byte_start,
                byte_end: pl.byte_end,
                external: pl.external,
                attachment: false,
            };

            if pl.external {
                resolved_links.push(rl);
                continue;
            }

            let target = match pl.kind {
                LinkKind::Wiki | LinkKind::Embed => {
                    if pl.target.trim().is_empty() {
                        Some(source_id.clone())
                    } else if is_attachment_name(&pl.target) {
                        rl.attachment = true;
                        None
                    } else {
                        lookup.resolve_wiki(&pl.target, source_id, &mut warnings)
                    }
                }
                LinkKind::Markdown => {
                    let dest = pl.dest.as_deref().unwrap_or("");
                    let (path_part, anchor) = split_markdown_anchor(dest);
                    if rl.heading.is_none()
                        && rl.block_id.is_none()
                        && let Some(anchor) = anchor
                    {
                        if let Some(block) = anchor.strip_prefix('^') {
                            if !block.is_empty() {
                                rl.block_id = Some(block.to_string());
                            }
                        } else if !anchor.is_empty() {
                            rl.heading = Some(anchor.to_string());
                        }
                    }
                    if path_part.is_empty() {
                        Some(source_id.clone())
                    } else if is_attachment_name(path_part) {
                        rl.attachment = true;
                        None
                    } else {
                        lookup.resolve_markdown(source_id, path_part)
                    }
                }
            };

            if let Some(target) = target {
                if target != *source_id {
                    backlink_sets
                        .entry(target.clone())
                        .or_default()
                        .insert(source_id.clone());
                }
                *edge_counts
                    .entry((source_id.clone(), target.clone(), pl.kind))
                    .or_insert(0) += 1;
                rl.target = Some(target);
            } else if !rl.attachment {
                *unresolved_counts.entry(rl.raw_target.clone()).or_insert(0) += 1;
            }

            resolved_links.push(rl);
        }
        outgoing.insert(source_id.clone(), resolved_links);
    }

    let backlinks = backlink_sets
        .into_iter()
        .map(|(id, set)| (id, set.into_iter().collect()))
        .collect();

    let edges = edge_counts
        .into_iter()
        .map(|((source, target, kind), count)| Edge {
            source,
            target,
            kind,
            count,
        })
        .collect();

    let unresolved = unresolved_counts
        .into_iter()
        .map(|(raw, count)| UnresolvedTarget {
            raw,
            count,
            attachment: false,
        })
        .collect();

    ResolvedData {
        outgoing,
        backlinks,
        edges,
        unresolved,
        warnings,
    }
}

fn display_raw(link: &ParsedLink) -> String {
    match link.kind {
        LinkKind::Wiki | LinkKind::Embed => {
            if !link.target.is_empty() {
                link.target.clone()
            } else if let Some(block) = &link.block_id {
                format!("#^{block}")
            } else if let Some(heading) = &link.heading {
                format!("#{heading}")
            } else {
                link.raw.clone()
            }
        }
        LinkKind::Markdown => link.raw.clone(),
    }
}

fn split_markdown_anchor(dest: &str) -> (&str, Option<&str>) {
    match dest.split_once('#') {
        Some((path, anchor)) => (path, Some(anchor)),
        None => (dest, None),
    }
}

/// Non-note attachment extensions (rendered as link names only; never phantom
/// note targets). Unknown dots in names (e.g. dates) are treated as notes.
const ATTACHMENT_EXTS: &[&str] = &[
    "png",
    "jpg",
    "jpeg",
    "gif",
    "svg",
    "webp",
    "bmp",
    "ico",
    "pdf",
    "mp3",
    "mp4",
    "webm",
    "ogg",
    "wav",
    "m4a",
    "mov",
    "avi",
    "canvas",
    "excalidraw",
    "zip",
    "csv",
    "json",
];

fn is_attachment_name(name: &str) -> bool {
    let last = name.rsplit('/').next().unwrap_or(name);
    match last.rsplit_once('.') {
        Some((_, ext)) => ATTACHMENT_EXTS.contains(&ext.to_lowercase().as_str()),
        None => false,
    }
}

/// Normalize `target` relative to `base_dir` (vault-relative, `/`-separated).
/// Leading `/` makes `target` root-relative. `..` cannot escape the vault.
fn normalize_relative(base_dir: &str, target: &str) -> Option<String> {
    let target = target.replace('\\', "/");
    let mut parts: Vec<String> = Vec::new();
    if !target.starts_with('/') && !base_dir.is_empty() {
        for segment in base_dir.split('/') {
            if !segment.is_empty() {
                parts.push(segment.to_string());
            }
        }
    }
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_string()),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

struct Lookup {
    by_path_no_ext: HashMap<String, Vec<NoteId>>,
    by_stem: HashMap<String, Vec<NoteId>>,
    by_alias: HashMap<String, Vec<NoteId>>,
    by_title: HashMap<String, Vec<NoteId>>,
}

impl Lookup {
    fn new(notes: &BTreeMap<NoteId, Note>) -> Self {
        let mut by_path_no_ext: HashMap<String, Vec<NoteId>> = HashMap::new();
        let mut by_stem: HashMap<String, Vec<NoteId>> = HashMap::new();
        let mut by_alias: HashMap<String, Vec<NoteId>> = HashMap::new();
        let mut by_title: HashMap<String, Vec<NoteId>> = HashMap::new();

        for (id, note) in notes {
            let lower_id = id.to_lowercase();
            let no_ext = lower_id
                .strip_suffix(".md")
                .unwrap_or(&lower_id)
                .to_string();
            by_path_no_ext.entry(no_ext).or_default().push(id.clone());
            by_stem
                .entry(note.stem.to_lowercase())
                .or_default()
                .push(id.clone());
            by_title
                .entry(note.title.to_lowercase())
                .or_default()
                .push(id.clone());
            for alias in &note.aliases {
                let key = alias.trim().to_lowercase();
                if !key.is_empty() {
                    by_alias.entry(key).or_default().push(id.clone());
                }
            }
        }

        Self {
            by_path_no_ext,
            by_stem,
            by_alias,
            by_title,
        }
    }

    fn resolve_wiki(
        &self,
        target: &str,
        source: &str,
        warnings: &mut Vec<String>,
    ) -> Option<NoteId> {
        let key = normalize_target_key(target);
        if key.is_empty() {
            return None;
        }
        let candidates = if key.contains('/') {
            let mut found = self.by_path_no_ext.get(&key).cloned().unwrap_or_default();
            if found.is_empty() {
                let suffix = format!("/{key}");
                for (path, ids) in &self.by_path_no_ext {
                    if path.ends_with(&suffix) {
                        found.extend(ids.iter().cloned());
                    }
                }
            }
            found
        } else {
            let mut found = self.by_stem.get(&key).cloned().unwrap_or_default();
            if found.is_empty() {
                found = self.by_alias.get(&key).cloned().unwrap_or_default();
            }
            if found.is_empty() {
                found = self.by_title.get(&key).cloned().unwrap_or_default();
            }
            found
        };
        pick_candidate(candidates, target, source, warnings)
    }

    fn resolve_markdown(&self, source: &str, path_part: &str) -> Option<NoteId> {
        let source_dir = source.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
        let rel = normalize_relative(source_dir, path_part)?;
        let lower = rel.to_lowercase();
        let no_ext = lower.strip_suffix(".md").unwrap_or(&lower);
        self.by_path_no_ext
            .get(no_ext)
            .and_then(|ids| ids.first().cloned())
    }
}

fn normalize_target_key(target: &str) -> String {
    let mut key = target.trim().replace('\\', "/").to_lowercase();
    while let Some(rest) = key.strip_prefix("./") {
        key = rest.to_string();
    }
    if let Some(rest) = key.strip_suffix(".md") {
        key = rest.to_string();
    }
    key
}

fn pick_candidate(
    mut candidates: Vec<NoteId>,
    target: &str,
    source: &str,
    warnings: &mut Vec<String>,
) -> Option<NoteId> {
    if candidates.is_empty() {
        return None;
    }
    candidates.sort();
    candidates.dedup();
    if candidates.len() > 1 {
        warnings.push(format!(
            "ambiguous link `{target}` in `{source}` matches {}; using `{}`",
            candidates.join(", "),
            candidates[0]
        ));
    }
    Some(candidates.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "kiwilib_idx_{name}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn scan_ignores_non_md_files() {
        let dir = temp_dir("non_md");
        fs::write(dir.join("A.md"), "# A").unwrap();
        fs::write(dir.join("image.png"), "bin").unwrap();
        fs::write(dir.join("notes.txt"), "txt").unwrap();
        fs::write(dir.join("noext"), "x").unwrap();
        fs::write(dir.join("UPPER.MD"), "# Upper").unwrap();
        let idx = open_vault(&dir).expect("open vault");
        let mut ids: Vec<_> = idx.note_ids().cloned().collect();
        ids.sort();
        assert_eq!(ids, vec!["A.md".to_string(), "UPPER.MD".to_string()]);
    }

    #[test]
    fn apply_paths_ignores_non_md_changes() {
        let dir = temp_dir("apply_non_md");
        fs::write(dir.join("A.md"), "# A").unwrap();
        let mut idx = open_vault(&dir).expect("open vault");
        fs::write(dir.join("pic.png"), "bin").unwrap();
        let report = idx.apply_paths(&[dir.join("pic.png")]);
        assert!(!report.changed);
        assert_eq!(idx.note_count(), 1);
        assert!(idx.note("pic.png").is_none());
    }
}
