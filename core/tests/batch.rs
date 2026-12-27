mod common;
use common::*;
use duo_core::batch::{plan, run, Case, Item, Rules};
use duo_core::format::from_local;
use duo_core::transfer::{Control, Report};
use std::path::{Path, PathBuf};

fn items(names: &[&str]) -> Vec<Item> {
    names
        .iter()
        .map(|n| Item {
            name: (*n).to_owned(),
            is_dir: false,
            modified: from_local([2026, 7, 4, 9, 5, 0]),
        })
        .collect()
}

fn new_names(names: &[&str], rules: &Rules) -> Vec<String> {
    let rows = plan(&items(names), &[], rules).unwrap();
    assert!(rows.iter().all(|r| r.error.is_none()), "{rows:?}");
    rows.into_iter().map(|r| r.new).collect()
}

fn rename(dir: &Path, pairs: &[(&str, &str)]) -> Report {
    let jobs: Vec<(PathBuf, String)> = pairs.iter().map(|(a, b)| (dir.join(a), (*b).to_owned())).collect();
    run(&jobs, &Control::default())
}

#[test]
fn search_and_replace() {
    let r = Rules { search: "img".into(), replace: "Bild".into(), ..Rules::default() };
    assert_eq!(new_names(&["IMG_1.jpg", "x.img"], &r), ["Bild_1.jpg", "x.img"]);
    let r = Rules { match_case: true, ..r };
    assert_eq!(new_names(&["IMG_1.jpg"], &r), ["IMG_1.jpg"]);
    // Ohne Regex sind Sonderzeichen und $ gewöhnlicher Text.
    let r = Rules { search: ".".into(), replace: "$1".into(), ..Rules::default() };
    assert_eq!(new_names(&["a.b.txt"], &r), ["a$1b.txt"]);
    let r = Rules { search: "jpeg".into(), replace: "jpg".into(), with_extension: true, ..Rules::default() };
    assert_eq!(new_names(&["a.jpeg"], &r), ["a.jpg"]);
}

#[test]
fn regex() {
    let r = Rules {
        search: r"^(\w+)-(\d+)$".into(),
        replace: "$2 $1".into(),
        regex: true,
        ..Rules::default()
    };
    assert_eq!(new_names(&["Köln-07.txt", "ohne.txt"], &r), ["07 Köln.txt", "ohne.txt"]);
    let r = Rules { search: "(".into(), ..r };
    assert!(plan(&items(&["a"]), &[], &r).is_err());
}

#[test]
fn counter_date_and_case() {
    let r = Rules {
        template: "{datum} {nr} {name}".into(),
        start: 9,
        step: 2,
        digits: 3,
        case: Case::Upper,
        ..Rules::default()
    };
    assert_eq!(new_names(&["maß.txt", "{nr}.txt"], &r), ["2026-07-04 009 MAẞ.txt", "2026-07-04 011 {NR}.txt"]);
    let r = Rules { case: Case::Words, ..Rules::default() };
    assert_eq!(new_names(&["der ALTE baum's_ast.TXT"], &r), ["Der Alte Baum's_Ast.TXT"]);
    let r = Rules { template: "{zeit}{x".into(), ..Rules::default() };
    assert_eq!(new_names(&["a"], &r), ["09-05-00{x"]);
}

#[test]
fn duplicates_and_invalid_names_are_blocked() {
    let same = Rules { template: "gleich".into(), ..Rules::default() };
    let rows = plan(&items(&["a.txt", "b.TXT", "c.doc"]), &[], &same).unwrap();
    assert_eq!(rows.iter().map(|r| r.error.is_some()).collect::<Vec<_>>(), [true, true, false]);

    let taken = plan(&items(&["a.txt"]), &["GLEICH.txt".into()], &same).unwrap();
    assert!(taken[0].error.as_ref().unwrap().contains("schon"));

    let bad = Rules { search: "a".into(), replace: "?".into(), ..Rules::default() };
    assert!(plan(&items(&["a.txt"]), &[], &bad).unwrap()[0].error.is_some());
    let empty = Rules { template: String::new(), ..Rules::default() };
    assert!(plan(&items(&["a"]), &[], &empty).unwrap()[0].error.is_some());
}

#[test]
fn chains_swaps_and_case_changes() {
    let d = temp();
    for n in ["1", "2", "3", "a", "b", "c", "klein"] {
        write(&d.path().join(n), n);
    }
    let r = rename(
        d.path(),
        &[("1", "2"), ("2", "3"), ("3", "4"), ("a", "b"), ("b", "c"), ("c", "a"), ("klein", "KLEIN")],
    );
    clean(&r);
    assert_eq!(r.done, 7);
    assert_eq!(names(d.path()), ["2", "3", "4", "KLEIN", "a", "b", "c"]);
    for (name, content) in [("2", "1"), ("3", "2"), ("4", "3"), ("a", "c"), ("b", "a"), ("c", "b")] {
        assert_eq!(text(&d.path().join(name)), content);
    }
}

#[test]
fn never_overwrites_and_keeps_old_names_on_failure() {
    let d = temp();
    for n in ["a", "b", "neu"] {
        write(&d.path().join(n), n);
    }
    // „neu“ ist erst nach der Vorschau entstanden.
    let r = rename(d.path(), &[("a", "neu"), ("b", "a")]);
    assert_eq!(r.done, 0);
    assert_eq!(r.problems.len(), 2);
    assert_eq!(names(d.path()), ["a", "b", "neu"]);
    assert_eq!(text(&d.path().join("a")), "a");
    assert_eq!(text(&d.path().join("neu")), "neu");
}
