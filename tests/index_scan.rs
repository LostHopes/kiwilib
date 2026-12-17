use std::fs;
use std::path::PathBuf;

use kiwilib::index;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiwilib_test_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn scan_and_unresolved_link() {
    let dir = temp_dir("index_scan");
    fs::write(dir.join("A.md"), "# A\n\n[[B]]\n").expect("write A.md");
    let index = index::open_vault(&dir).expect("open vault index");
    assert_eq!(index.note_count(), 1);
    let unresolved = index.unresolved();
    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0].raw, "B");
}
