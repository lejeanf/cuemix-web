mod support;

use std::path::{Path, PathBuf};

use support::tmp::test_dir;

#[test]
fn a_test_directory_is_removed_when_its_owner_goes_away_even_by_panic() {
    let dir = test_dir("guard", "drop");
    std::fs::create_dir_all(dir.join("nested")).unwrap();
    std::fs::write(dir.join("nested/file"), b"x").unwrap();
    let path = dir.to_path_buf();
    let outcome = std::panic::catch_unwind(move || {
        let _owned = dir;
        panic!("a failing test");
    });
    assert!(outcome.is_err());
    assert!(!path.exists());
}

#[test]
fn a_write_still_in_flight_does_not_leave_the_directory_behind() {
    let dir = test_dir("guard", "late");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.to_path_buf();
    let seen = path.clone();
    let late = std::thread::spawn(move || {
        while seen.exists() {
            std::thread::yield_now();
        }
        std::fs::create_dir_all(seen.join("late")).unwrap();
    });
    drop(dir);
    late.join().unwrap();
    assert!(!path.exists());
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn every_test_takes_its_scratch_directory_from_the_guard() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("tests"), &mut files);
    println!("examined {} files", files.len());
    assert!(files.len() > 30, "only {} files examined", files.len());
    let needle = ["temp", "_dir()"].concat();
    let users: Vec<_> = files
        .iter()
        .filter(|f| std::fs::read_to_string(f).unwrap().contains(&needle))
        .map(|f| f.strip_prefix(root).unwrap().to_path_buf())
        .collect();
    assert_eq!(users, [PathBuf::from("tests/support/tmp.rs")]);
}
