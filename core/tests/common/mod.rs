//! Hilfen für die Tests. Alles passiert in `TempDir`-Ordnern.
#![allow(dead_code)]

use duo_core::sys::long;
use duo_core::transfer::{run, Answer, Choice, Control, Kind, Report, Request};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
pub use tempfile::TempDir;

pub fn temp() -> TempDir {
    tempfile::Builder::new()
        .prefix("duocommander-test-")
        .tempdir()
        .unwrap()
}

pub fn write(path: &Path, text: &str) {
    fs::create_dir_all(long(path.parent().unwrap())).unwrap();
    fs::write(long(path), text).unwrap();
}

pub fn text(path: &Path) -> String {
    fs::read_to_string(long(path)).unwrap()
}

pub fn age(path: &Path, seconds: u64) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(seconds))
        .unwrap();
}

/// Alle Namen in einem Ordner, sortiert.
pub fn names(path: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(long(path))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

pub fn request(kind: Kind, sources: &[PathBuf], dest: &Path) -> Request {
    Request {
        kind,
        sources: sources.to_vec(),
        dest_dir: dest.to_path_buf(),
        always_copy: false,
    }
}

/// Auftrag, bei dem es keine Rückfrage geben darf.
pub fn quiet(kind: Kind, sources: &[PathBuf], dest: &Path) -> Report {
    run(&request(kind, sources, dest), &Control::default(), &mut |c| {
        panic!("unerwartete Rückfrage: {c:?}")
    })
}

/// Verschieben über den Weg „kopieren, prüfen, löschen“.
pub fn cross_move(sources: &[PathBuf], dest: &Path) -> Report {
    let mut r = request(Kind::Move, sources, dest);
    r.always_copy = true;
    run(&r, &Control::default(), &mut |c| {
        panic!("unerwartete Rückfrage: {c:?}")
    })
}

/// Auftrag mit fester Antwort; liefert auch die Zahl der Rückfragen.
pub fn answering(
    kind: Kind,
    sources: &[PathBuf],
    dest: &Path,
    choice: Choice,
    for_all: bool,
) -> (Report, usize) {
    let mut asked = 0;
    let report = run(&request(kind, sources, dest), &Control::default(), &mut |_| {
        asked += 1;
        Some(Answer { choice, for_all })
    });
    (report, asked)
}

pub fn junction(link: &Path, target: &Path) {
    // mklink versteht "/" als Option.
    let link = PathBuf::from(link.to_string_lossy().replace('/', "\\"));
    let ok = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok, "Junction ließ sich nicht anlegen");
}

pub fn clean(report: &Report) {
    assert!(report.problems.is_empty(), "{:?}", report.problems);
    assert!(!report.cancelled);
}
