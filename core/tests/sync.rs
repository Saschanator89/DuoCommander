mod common;
use common::*;
use duo_core::sync::{apply, compare, propose, Action, Direction, Relation, Row};
use duo_core::transfer::Control;
use std::fs;
use std::path::{Path, PathBuf};

struct Pair {
    _dir: TempDir,
    l: PathBuf,
    r: PathBuf,
}

/// Links und rechts mit typischen Unterschieden.
fn pair() -> Pair {
    let dir = temp();
    let (l, r) = (dir.path().join("l"), dir.path().join("r"));
    for side in [&l, &r] {
        write(&side.join("gleich.txt"), "gleich");
        write(&side.join("sub/tief.txt"), "t");
        age(&side.join("gleich.txt"), 5000);
        age(&side.join("sub/tief.txt"), 5000);
    }
    write(&l.join("links neuer.txt"), "neu!");
    write(&r.join("links neuer.txt"), "alt");
    age(&r.join("links neuer.txt"), 5000);
    write(&l.join("rechts neuer.txt"), "alt");
    write(&r.join("rechts neuer.txt"), "neu!");
    age(&l.join("rechts neuer.txt"), 5000);
    write(&l.join("nur links/a.txt"), "a");
    write(&l.join("nur links/b/c.txt"), "cc");
    write(&r.join("sub/nur rechts.txt"), "r");
    Pair { _dir: dir, l, r }
}

fn rows(p: &Pair, content: bool) -> Vec<Row> {
    compare(&p.l, &p.r, content, &Control::default()).unwrap()
}

fn row<'a>(rows: &'a [Row], name: &str) -> &'a Row {
    rows.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("{name} fehlt"))
}

fn go(rows: &[Row]) -> duo_core::transfer::Report {
    let (report, not_recyclable) = apply(rows, &Control::default());
    assert!(not_recyclable.is_empty());
    report
}

/// Alle Dateien mit Inhalt, zum Vergleichen ganzer Bäume.
fn tree(root: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for name in names(root) {
        let path = root.join(&name);
        if path.is_dir() {
            out.extend(tree(&path).into_iter().map(|(n, t)| (format!("{name}/{n}"), t)));
        } else {
            out.push((name, text(&path)));
        }
    }
    out
}

#[test]
fn finds_all_differences_without_changing_anything() {
    let p = pair();
    let before = (tree(&p.l), tree(&p.r));
    let rows = rows(&p, false);
    assert_eq!(rows.len(), 6);
    assert_eq!(row(&rows, "gleich.txt").relation, Relation::Same);
    assert_eq!(row(&rows, "links neuer.txt").relation, Relation::LeftNewer);
    assert_eq!(row(&rows, "rechts neuer.txt").relation, Relation::RightNewer);
    assert_eq!(row(&rows, r"sub\nur rechts.txt").relation, Relation::OnlyRight);
    let only = row(&rows, "nur links");
    assert_eq!(only.relation, Relation::OnlyLeft);
    assert_eq!((only.left.as_ref().unwrap().files, only.left.as_ref().unwrap().size), (2, 3));
    assert!(rows.iter().all(|r| r.action == Action::Nothing));
    assert_eq!((tree(&p.l), tree(&p.r)), before);
}

#[test]
fn both_directions_make_both_sides_equal() {
    let p = pair();
    let mut list = rows(&p, false);
    propose(&mut list, Direction::Both, true);
    // „Überzähliges löschen“ gilt in beide Richtungen nie.
    assert!(list.iter().all(|r| !matches!(r.action, Action::RecycleLeft | Action::RecycleRight)));
    clean(&go(&list));
    assert_eq!(tree(&p.l), tree(&p.r));
    assert_eq!(text(&p.l.join("rechts neuer.txt")), "neu!");
    assert_eq!(text(&p.r.join("links neuer.txt")), "neu!");
    assert!(rows(&p, true).iter().all(|r| r.relation == Relation::Same));
}

#[test]
fn mirror_to_the_right() {
    let p = pair();
    let left = tree(&p.l);
    let mut list = rows(&p, false);
    propose(&mut list, Direction::ToRight, false);
    assert_eq!(row(&list, r"sub\nur rechts.txt").action, Action::Nothing);
    assert!(row(&list, "rechts neuer.txt").replaces_newer());
    propose(&mut list, Direction::ToRight, true);
    assert_eq!(row(&list, r"sub\nur rechts.txt").action, Action::RecycleRight);
    clean(&go(&list));
    assert_eq!(tree(&p.l), left);
    assert_eq!(tree(&p.r), left);
}

#[test]
fn same_size_and_date_but_other_content() {
    let d = temp();
    let (l, r) = (d.path().join("l"), d.path().join("r"));
    let time = std::time::SystemTime::now() - std::time::Duration::from_secs(500);
    for (side, t) in [(&l, "aaaa"), (&r, "bbbb")] {
        write(&side.join("x"), t);
        fs::OpenOptions::new().write(true).open(side.join("x")).unwrap().set_modified(time).unwrap();
    }
    let look = |content| compare(&l, &r, content, &Control::default()).unwrap()[0].relation;
    assert_eq!(look(false), Relation::Same);
    assert_eq!(look(true), Relation::Differs);
    let mut list = compare(&l, &r, true, &Control::default()).unwrap();
    propose(&mut list, Direction::Both, false);
    assert_eq!(list[0].action, Action::Nothing);
}

#[test]
fn changes_after_the_comparison_are_left_alone() {
    let p = pair();
    let mut list = rows(&p, false);
    propose(&mut list, Direction::ToRight, true);
    // Alles ändert sich, nachdem der Benutzer die Liste gesehen hat.
    write(&p.r.join("links neuer.txt"), "eben bearbeitet");
    write(&p.r.join("nur links/a.txt"), "plötzlich da");
    write(&p.l.join("sub/nur rechts.txt"), "jetzt auch links");
    write(&p.l.join("rechts neuer.txt"), "auch bearbeitet");
    let r = go(&list);
    assert_eq!(r.problems.len(), 4, "{:?}", r.problems);
    assert_eq!(r.done, 0);
    assert_eq!(text(&p.r.join("links neuer.txt")), "eben bearbeitet");
    assert_eq!(text(&p.r.join("nur links/a.txt")), "plötzlich da");
    assert_eq!(text(&p.r.join("rechts neuer.txt")), "neu!");
    assert!(p.r.join("sub/nur rechts.txt").exists());
}

#[test]
fn links_clashes_and_locked_files_get_no_action() {
    let d = temp();
    let (l, r, x) = (d.path().join("l"), d.path().join("r"), d.path().join("x"));
    write(&x.join("geheim"), "g");
    fs::create_dir_all(&l).unwrap();
    write(&r.join("typ/innen"), "i");
    write(&l.join("typ"), "datei");
    junction(&l.join("link"), &x);
    for side in [&l, &r] {
        write(&side.join("offen"), "same");
    }
    use std::os::windows::fs::OpenOptionsExt;
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(r.join("offen")).unwrap();
    let mut list = compare(&l, &r, true, &Control::default()).unwrap();
    drop(lock);
    propose(&mut list, Direction::ToRight, true);
    assert_eq!(row(&list, "link").relation, Relation::Link);
    assert_eq!(row(&list, "typ").relation, Relation::Clash);
    assert_eq!(row(&list, "offen").relation, Relation::Unreadable);
    assert!(list.iter().all(|r| r.action == Action::Nothing && r.allowed() == [Action::Nothing]));
}

#[test]
fn unreadable_folder_never_counts_as_empty() {
    let p = pair();
    // Rechte am Testordner entziehen: Auflisten verboten.
    let locked = p.r.join("sub");
    let acl = |args: &[&str]| {
        let ok = std::process::Command::new("icacls").arg(&locked).args(args).output().unwrap().status.success();
        assert!(ok);
    };
    acl(&["/deny", "*S-1-1-0:(RD)"]);
    let list = compare(&p.l, &p.r, false, &Control::default());
    acl(&["/remove:d", "*S-1-1-0"]);
    let mut list = list.unwrap();
    propose(&mut list, Direction::ToLeft, true);
    let row = row(&list, "sub");
    assert_eq!((row.relation, row.action), (Relation::Unreadable, Action::Nothing));
    assert!(!list.iter().any(|r| r.name.starts_with(r"sub\")));
}

#[test]
fn refuses_nested_folders() {
    let p = pair();
    let c = |a: &Path, b: &Path| compare(a, b, false, &Control::default());
    assert!(c(&p.l, &p.l).is_err());
    assert!(c(&p.l, &p.l.join("sub")).is_err());
    assert!(c(&p.l.join("sub"), &p.l).is_err());
    assert!(c(&p.l, &p.l.join("fehlt")).is_err());
}
