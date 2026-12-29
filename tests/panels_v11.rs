use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use kiwilib::config::{Config, LoadedConfig};
use kiwilib::index::{ScannedFile, VaultIndex};
use kiwilib::ui::{
    ALL_PANES, Action, App, FileRowKind, Overlay, Pane, compute_layout_with, panels_overlay_rect,
    status_panels_rect, title_edit_rect, title_maximize_rect, visible_pane_set,
};
use ratatui::layout::Rect;
use std::path::{Path, PathBuf};

fn file(rel: &str, content: &str) -> ScannedFile {
    ScannedFile {
        rel_path: rel.to_string(),
        abs_path: PathBuf::from("/vault").join(rel),
        content: content.to_string(),
        mtime: None,
    }
}

fn loaded() -> LoadedConfig {
    LoadedConfig {
        config: Config::default(),
        sources: Vec::new(),
        global_path: PathBuf::from("/g/config.toml"),
        local_path: PathBuf::from("/l/config.toml"),
        global_loaded: false,
        local_loaded: false,
        global_vault: None,
        local_vault: None,
    }
}

fn make_app() -> App {
    let index = VaultIndex::build(
        Path::new("/vault"),
        vec![
            file("A.md", "[[B]] and [[Missing]]"),
            file("B.md", "[[A]]"),
            file("sub/C.md", "[[A]]"),
        ],
    );
    let mut app = App::new_with_vault(
        PathBuf::from("/vault"),
        Config::default(),
        loaded(),
        index,
        None,
        None,
        false,
    );
    app.last_layout_area = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 30,
    };
    app
}

fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> Action {
    app.handle_event(Event::Key(KeyEvent::new(code, modifiers)))
}

fn plain(app: &mut App, code: KeyCode) -> Action {
    key(app, code, KeyModifiers::NONE)
}

fn click(app: &mut App, column: u16, row: u16) -> Action {
    app.handle_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

#[test]
fn z_maximizes_focused_and_tab_cycles_while_maximized() {
    let mut app = make_app();
    app.focus = Pane::Graph;
    plain(&mut app, KeyCode::Char('z'));
    assert_eq!(app.maximized_panel, Some(Pane::Graph));
    plain(&mut app, KeyCode::Tab);
    assert_eq!(app.focus, Pane::Backlinks);
    assert_eq!(app.maximized_panel, Some(Pane::Backlinks));
    plain(&mut app, KeyCode::Char('z'));
    assert_eq!(app.maximized_panel, None);
    assert_eq!(app.focus, Pane::Backlinks);
}

#[test]
fn z_is_no_op_with_single_visible_panel() {
    let mut app = make_app();
    for pane in [Pane::Files, Pane::Graph, Pane::Backlinks] {
        app.toggle_panel_visibility(pane).expect("hide");
    }
    app.focus = Pane::Preview;
    plain(&mut app, KeyCode::Char('z'));
    assert_eq!(app.maximized_panel, None);
    let layout = compute_layout_with(
        app.last_layout_area,
        &visible_pane_set(&app.hidden_panels),
        app.maximized_panel,
    );
    assert_eq!(layout.preview.width, 100);
    assert_eq!(layout.preview.height, 29);
}

#[test]
fn panels_overlay_keyboard_toggle_focus_and_guard() {
    let mut app = make_app();
    app.focus = Pane::Files;
    plain(&mut app, KeyCode::Char('v'));
    assert!(matches!(app.overlay, Some(Overlay::Panels { .. })));
    // Hide Preview (non-focused): focus stays, overlay stays open.
    plain(&mut app, KeyCode::Char('2'));
    assert!(matches!(app.overlay, Some(Overlay::Panels { .. })));
    assert!(app.hidden_panels.contains(&Pane::Preview));
    assert_eq!(app.focus, Pane::Files);
    // Hide focused Files: focus moves to next visible (Graph, skipping
    // hidden Preview).
    plain(&mut app, KeyCode::Char('1'));
    assert_eq!(app.focus, Pane::Graph);
    plain(&mut app, KeyCode::Esc);
    assert!(app.overlay.is_none());

    // Only Graph visible now if we also hide Backlinks; last guard fires.
    app.toggle_panel_visibility(Pane::Backlinks).expect("hide");
    plain(&mut app, KeyCode::Char('v'));
    plain(&mut app, KeyCode::Char('3'));
    assert!(app.is_visible(Pane::Graph));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Panels { message: Some(_) })
    ));
    plain(&mut app, KeyCode::Char('q'));
    assert!(app.overlay.is_none());
}

#[test]
fn tab_skips_hidden_panels() {
    let mut app = make_app();
    app.toggle_panel_visibility(Pane::Preview).expect("hide");
    app.focus = Pane::Files;
    plain(&mut app, KeyCode::Tab);
    assert_eq!(app.focus, Pane::Graph);
    plain(&mut app, KeyCode::BackTab);
    assert_eq!(app.focus, Pane::Files);
}

#[test]
fn hiding_maximized_panel_ends_maximize() {
    let mut app = make_app();
    app.focus = Pane::Graph;
    plain(&mut app, KeyCode::Char('z'));
    assert_eq!(app.maximized_panel, Some(Pane::Graph));
    app.toggle_panel_visibility(Pane::Graph)
        .expect("hide graph");
    assert_eq!(app.maximized_panel, None);
    assert_eq!(app.focus, Pane::Backlinks);
}

#[test]
fn cross_pane_open_reveals_preview_maximized_when_maximize_active() {
    let mut app = make_app();
    app.toggle_panel_visibility(Pane::Preview).expect("hide");
    app.toggle_maximize_pane(Pane::Files);
    assert_eq!(app.maximized_panel, Some(Pane::Files));
    app.open_note("B.md", None);
    assert!(app.is_visible(Pane::Preview));
    assert_eq!(app.focus, Pane::Preview);
    assert_eq!(app.maximized_panel, Some(Pane::Preview));
    assert_eq!(app.hidden_panels.len(), 0);
}

#[test]
fn universal_edit_targets_per_pane_and_no_target_cases() {
    // Files: note row edits, directory row does not.
    let mut app = make_app();
    let note_idx = app
        .file_rows
        .iter()
        .position(|r| matches!(&r.kind, FileRowKind::Note { id } if id == "A.md"))
        .expect("A row");
    app.files_state.select(Some(note_idx));
    assert_eq!(
        app.universal_edit_for(Pane::Files),
        Action::OpenEditor(PathBuf::from("/vault/A.md"))
    );
    let dir_idx = app
        .file_rows
        .iter()
        .position(|r| matches!(&r.kind, FileRowKind::Dir { .. }))
        .expect("dir row");
    app.files_state.select(Some(dir_idx));
    assert_eq!(app.universal_edit_for(Pane::Files), Action::None);
    assert!(app.status.contains("directory"), "{}", app.status);

    // Preview.
    let mut app = make_app();
    app.open_note("A.md", None);
    assert_eq!(
        app.universal_edit_for(Pane::Preview),
        Action::OpenEditor(PathBuf::from("/vault/A.md"))
    );

    // Graph: resolved edits, unresolved does not.
    app.graph_selected = Some("B.md".to_string());
    assert_eq!(
        app.universal_edit_for(Pane::Graph),
        Action::OpenEditor(PathBuf::from("/vault/B.md"))
    );
    app.graph_selected = Some("unresolved:Missing".to_string());
    assert_eq!(app.universal_edit_for(Pane::Graph), Action::None);
    assert!(app.status.contains("unresolved"), "{}", app.status);

    // Backlinks: selected linking note of A.
    let mut app = make_app();
    app.open_note("A.md", None);
    app.backlinks_state.select(Some(0));
    match app.universal_edit_for(Pane::Backlinks) {
        Action::OpenEditor(path) => {
            assert!(
                path == Path::new("/vault/B.md") || path == Path::new("/vault/sub/C.md"),
                "{path:?}"
            );
        }
        other => panic!("expected editor, got {other:?}"),
    }
}

#[test]
fn upper_e_universal_lower_e_unchanged() {
    let mut app = make_app();
    app.open_note("A.md", None);
    app.focus = Pane::Files;
    let note_idx = app
        .file_rows
        .iter()
        .position(|r| matches!(&r.kind, FileRowKind::Note { id } if id == "A.md"))
        .expect("A row");
    app.files_state.select(Some(note_idx));
    assert_eq!(
        key(&mut app, KeyCode::Char('E'), KeyModifiers::SHIFT),
        Action::OpenEditor(PathBuf::from("/vault/A.md"))
    );
    // Graph lowercase e still toggles edge labels, not the editor.
    app.focus = Pane::Graph;
    let before = app.graph_show_labels;
    assert_eq!(plain(&mut app, KeyCode::Char('e')), Action::None);
    assert_eq!(app.graph_show_labels, !before);
    // Preview lowercase e still edits.
    app.focus = Pane::Preview;
    assert_eq!(
        plain(&mut app, KeyCode::Char('e')),
        Action::OpenEditor(PathBuf::from("/vault/A.md"))
    );
}

#[test]
fn mouse_status_panels_and_title_controls() {
    let mut app = make_app();
    let visible = app.visible_panels();
    assert_eq!(visible.len(), 4);
    assert!(ALL_PANES.iter().all(|pane| visible.contains(pane)));
    let layout = compute_layout_with(app.last_layout_area, &visible, None);

    // Title-bar maximize on Graph.
    let max_rect = title_maximize_rect(layout.graph);
    click(&mut app, max_rect.x, max_rect.y);
    assert_eq!(app.maximized_panel, Some(Pane::Graph));
    assert_eq!(app.focus, Pane::Graph);
    // Restore via the same control while maximized (full-area rect).
    let layout_max = compute_layout_with(
        app.last_layout_area,
        &app.visible_panels(),
        app.maximized_panel,
    );
    let max_rect = title_maximize_rect(layout_max.graph);
    click(&mut app, max_rect.x, max_rect.y);
    assert_eq!(app.maximized_panel, None);

    // Title-bar edit on Preview opens the editor for the open note and
    // does not change the selected note.
    app.open_note("A.md", None);
    let layout = compute_layout_with(app.last_layout_area, &app.visible_panels(), None);
    let edit_rect = title_edit_rect(layout.preview);
    assert_eq!(
        click(&mut app, edit_rect.x, edit_rect.y),
        Action::OpenEditor(PathBuf::from("/vault/A.md"))
    );
    assert_eq!(app.selected_note.as_deref(), Some("A.md"));

    // Status-line Panels opens the overlay; clicking the Preview row
    // (second row) hides it while the overlay stays open.
    let status_rect = status_panels_rect(layout.status);
    click(&mut app, status_rect.x, status_rect.y);
    assert!(matches!(app.overlay, Some(Overlay::Panels { .. })));
    let popup = panels_overlay_rect(app.last_layout_area);
    let inner_y = popup.y + 1;
    click(&mut app, popup.x + 2, inner_y + 1);
    assert!(app.hidden_panels.contains(&Pane::Preview));
    assert!(matches!(app.overlay, Some(Overlay::Panels { .. })));
}

#[test]
fn panels_overlay_keyboard_hiding_maximized_panel_ends_maximize() {
    let mut app = make_app();
    app.focus = Pane::Graph;
    plain(&mut app, KeyCode::Char('z'));
    assert_eq!(app.maximized_panel, Some(Pane::Graph));
    plain(&mut app, KeyCode::Char('v'));
    plain(&mut app, KeyCode::Char('3')); // Graph
    assert_eq!(app.maximized_panel, None);
    assert!(app.hidden_panels.contains(&Pane::Graph));
    assert_eq!(app.focus, Pane::Backlinks);
    assert!(matches!(app.overlay, Some(Overlay::Panels { .. })));
}

#[test]
fn upper_e_works_while_maximized() {
    let mut app = make_app();
    app.open_note("A.md", None);
    plain(&mut app, KeyCode::Char('z')); // maximize Preview (focused by open)
    assert_eq!(app.maximized_panel, Some(Pane::Preview));
    assert_eq!(
        key(&mut app, KeyCode::Char('E'), KeyModifiers::SHIFT),
        Action::OpenEditor(PathBuf::from("/vault/A.md"))
    );
    assert_eq!(app.maximized_panel, Some(Pane::Preview));
}

#[test]
fn mouse_row_click_last_panel_guard() {
    let mut app = make_app();
    for pane in [Pane::Files, Pane::Graph, Pane::Backlinks] {
        app.toggle_panel_visibility(pane).expect("hide");
    }
    app.focus = Pane::Preview;
    let status_rect = status_panels_rect(
        compute_layout_with(app.last_layout_area, &app.visible_panels(), None).status,
    );
    click(&mut app, status_rect.x, status_rect.y);
    assert!(matches!(app.overlay, Some(Overlay::Panels { .. })));
    let popup = panels_overlay_rect(app.last_layout_area);
    // Preview is row 2 (index 1); clicking it must be guarded.
    click(&mut app, popup.x + 2, popup.y + 1 + 1);
    assert!(app.is_visible(Pane::Preview));
    assert!(matches!(
        app.overlay,
        Some(Overlay::Panels { message: Some(_) })
    ));
    plain(&mut app, KeyCode::Esc);
}

#[test]
fn title_controls_inert_at_minimum_size() {
    let mut app = make_app();
    app.last_layout_area = Rect {
        x: 0,
        y: 0,
        width: 40,
        height: 12,
    };
    let layout = compute_layout_with(app.last_layout_area, &app.visible_panels(), None);
    // Files pane is <10 wide at 40 cols: clicks where its controls *would*
    // be must not maximize (border-row click only focuses, as before).
    let files = layout.files;
    assert!(files.width < 10, "test premise: files={files:?}");
    click(&mut app, files.x + files.width - 2, files.y);
    assert_eq!(app.maximized_panel, None);
    click(&mut app, files.x + files.width - 5, files.y);
    assert_eq!(app.maximized_panel, None);
}

#[test]
fn disabled_edit_click_restores_focus() {
    let mut app = make_app();
    app.open_note("A.md", None); // focus Preview
    let dir_idx = app
        .file_rows
        .iter()
        .position(|r| matches!(&r.kind, FileRowKind::Dir { .. }))
        .expect("dir row");
    app.files_state.select(Some(dir_idx));
    let layout = compute_layout_with(app.last_layout_area, &app.visible_panels(), None);
    let edit_rect = title_edit_rect(layout.files);
    assert_eq!(click(&mut app, edit_rect.x, edit_rect.y), Action::None);
    assert!(app.status.contains("directory"), "{}", app.status);
    assert_eq!(app.focus, Pane::Preview);
}

#[test]
fn editor_reload_preserves_selection_identities_and_graph_view() {
    // Real temp vault so reload_after_editor_exit rescans actual files.
    let dir = std::env::temp_dir().join(format!("kiwilib-panels-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("sub")).expect("mkdir");
    std::fs::write(dir.join("A.md"), "[[B]]").expect("write A");
    std::fs::write(dir.join("B.md"), "[[A]]").expect("write B");
    std::fs::write(dir.join("sub/C.md"), "[[A]]").expect("write C");

    let index = kiwilib::index::open_vault(&dir).expect("open vault");
    let mut app = App::new_with_vault(
        dir.clone(),
        Config::default(),
        loaded(),
        index,
        None,
        None,
        false,
    );
    app.last_layout_area = Rect {
        x: 0,
        y: 0,
        width: 100,
        height: 30,
    };
    app.open_note("A.md", None);
    // Snapshot-worthy state: Files on the sub/ directory row, Backlinks on
    // sub/C.md, non-default graph zoom/pan.
    let dir_idx = app
        .file_rows
        .iter()
        .position(|r| matches!(&r.kind, FileRowKind::Dir { path } if path == "sub"))
        .expect("sub dir row");
    app.files_state.select(Some(dir_idx));
    let backlinks: Vec<String> = app
        .index
        .as_ref()
        .expect("index")
        .backlinks("A.md")
        .to_vec();
    let c_idx = backlinks
        .iter()
        .position(|id| id == "sub/C.md")
        .expect("C backlink");
    app.backlinks_state.select(Some(c_idx));
    app.graph_zoom = 2.5;
    app.graph_pan_x = 1.25;
    app.graph_pan_y = -2.5;

    // A new linking note appears on disk while the editor is "open"; its
    // insertion shifts Backlinks indices (A2 sorts before B and sub/C).
    std::fs::write(dir.join("A2.md"), "[[A]]").expect("write A2");
    app.reload_after_editor_exit(&dir.join("A.md"));

    let files_kind_ok = app
        .files_state
        .selected()
        .and_then(|i| app.file_rows.get(i))
        .is_some_and(|r| matches!(&r.kind, FileRowKind::Dir { path } if path == "sub"));
    let backlink_id = app
        .backlinks_state
        .selected()
        .and_then(|sel| app.index.as_ref()?.backlinks("A.md").get(sel).cloned());
    let (zoom, pan_x, pan_y) = (app.graph_zoom, app.graph_pan_x, app.graph_pan_y);
    let _ = std::fs::remove_dir_all(&dir);

    assert!(files_kind_ok, "Files directory selection not preserved");
    assert_eq!(backlink_id.as_deref(), Some("sub/C.md"));
    assert_eq!((zoom, pan_x, pan_y), (2.5, 1.25, -2.5));
}

#[test]
fn mouse_disabled_edit_control_shows_status_and_launches_nothing() {
    let mut app = make_app();
    let dir_idx = app
        .file_rows
        .iter()
        .position(|r| matches!(&r.kind, FileRowKind::Dir { .. }))
        .expect("dir row");
    app.files_state.select(Some(dir_idx));
    let layout = compute_layout_with(app.last_layout_area, &app.visible_panels(), None);
    let edit_rect = title_edit_rect(layout.files);
    assert_eq!(click(&mut app, edit_rect.x, edit_rect.y), Action::None);
    assert!(app.status.contains("directory"), "{}", app.status);
}
