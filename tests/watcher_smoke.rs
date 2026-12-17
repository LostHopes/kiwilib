use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use kiwilib::watcher;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kiwilib_test_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn watcher_emits_batch_for_new_file() {
    let dir = temp_dir("watcher_smoke");
    fs::write(dir.join("A.md"), "# A\n").expect("write A.md");

    let handle = watcher::spawn(&dir, Duration::from_millis(50)).expect("spawn watcher");
    // Give the watcher thread a moment to start, then create a file.
    thread::sleep(Duration::from_millis(100));
    fs::write(dir.join("B.md"), "# B\n").expect("write B.md");

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut batch = None;
    while Instant::now() < deadline {
        if let Some(b) = handle.try_recv() {
            batch = Some(b);
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let batch = batch.expect("no watch batch within timeout");
    assert!(batch.paths.iter().any(|p| p.ends_with("B.md")));
}
