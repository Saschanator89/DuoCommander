mod common;

use common::*;
use duo_core::delete::{delete_forever, recycle};
use duo_core::sys::{self, long};
use duo_core::transfer::Control;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;

#[test]
fn delete_forever_removes_links_but_not_their_targets() {
    let t = temp();
    let outside = t.path().join("aussen");
    write(&outside.join("wichtig"), "1");
    let dir = t.path().join("weg");
    write(&dir.join("sub/a"), "1");
    write(&dir.join("schutz"), "1");
    sys::set_attributes(&dir.join("schutz"), sys::ATTR_READONLY).unwrap();
    junction(&dir.join("sub/link"), &outside);
    junction(&t.path().join("direkt"), &outside);
    clean(&delete_forever(&[dir.clone(), t.path().join("direkt")], &Control::default()));
    assert_eq!(names(t.path()), ["aussen"]);
    assert_eq!(names(&outside), ["wichtig"]);
}

#[test]
fn locked_file_is_reported_and_rest_deleted() {
    let t = temp();
    let dir = t.path().join("d");
    write(&dir.join("a"), "1");
    write(&dir.join("b"), "1");
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(dir.join("a"))
        .unwrap();
    let r = delete_forever(std::slice::from_ref(&dir), &Control::default());
    drop(lock);
    assert_eq!(r.problems.len(), 1);
    assert!(r.problems[0].message.contains("anderen Programm"));
    assert_eq!(names(&dir), ["a"]);
}

/// Legt kleine Testdateien in den echten Papierkorb.
#[test]
fn recycle_moves_files_folders_and_only_the_link() {
    let t = temp();
    let outside = t.path().join("aussen");
    write(&outside.join("wichtig"), "1");
    let file = t.path().join("duocommander-test ä.txt");
    write(&file, "Test");
    let dir = t.path().join("duocommander-testordner");
    write(&dir.join("a"), "1");
    let link = t.path().join("duocommander-testlink");
    junction(&link, &outside);
    let r = recycle(&[file, dir, link], &Control::default());
    clean(&r.report);
    assert!(r.not_recyclable.is_empty(), "{:?}", r.not_recyclable);
    assert_eq!(r.report.done, 3);
    assert_eq!(names(t.path()), ["aussen"]);
    assert_eq!(names(&outside), ["wichtig"]);
}

#[test]
fn recycle_refuses_instead_of_deleting_forever() {
    let t = temp();
    // Zu langer Pfad.
    let mut deep = t.path().to_path_buf();
    for _ in 0..6 {
        deep = deep.join("ein sehr langer Ordnername 0123456789 0123456789");
    }
    let far = deep.join("datei.txt");
    write(&far, "1");
    // „name.“ darf nie „name“ treffen.
    let (plain, dotted) = (t.path().join("name"), t.path().join("name."));
    write(&plain, "richtig");
    write(&dotted, "mit Punkt");
    // Freigabe auf dem eigenen Rechner: verhält sich wie ein Netzlaufwerk.
    let unc = std::path::PathBuf::from(format!(
        r"\\localhost\{}",
        plain.display().to_string().replace(':', "$")
    ));
    let mut paths = vec![far.clone(), dotted.clone()];
    let share = fs::metadata(&unc).is_ok();
    if share {
        paths.push(unc);
    } else {
        eprintln!("Hinweis: Adminfreigabe nicht erreichbar, Netzwerkfall nicht geprüft");
    }
    let r = recycle(&paths, &Control::default());
    assert_eq!(r.not_recyclable.len(), paths.len(), "{r:?}");
    assert!(sys::exists(&far).unwrap());
    assert_eq!(text(&plain), "richtig");
    assert_eq!(fs::read_to_string(long(&dotted)).unwrap(), "mit Punkt");
    clean(&delete_forever(&[dotted, t.path().join("ein sehr langer Ordnername 0123456789 0123456789")], &Control::default()));
    assert_eq!(names(t.path()), ["name"]);
}

#[test]
fn recycle_reports_locked_file() {
    let t = temp();
    let f = t.path().join("a");
    write(&f, "1");
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&f).unwrap();
    let r = recycle(std::slice::from_ref(&f), &Control::default());
    drop(lock);
    assert_eq!(r.report.problems.len(), 1, "{r:?}");
    eprintln!("{}", r.report.problems[0].message);
    assert!(f.exists());
}
