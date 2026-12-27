//! Jede Quelle und jedes Ziel liegt in einem eigenen `TempDir`.
mod common;

use common::*;
use duo_core::sys;
use duo_core::transfer::{run, Answer, Choice, Control, Kind};
use std::fs;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;

fn one(path: &std::path::Path) -> Vec<PathBuf> {
    vec![path.to_path_buf()]
}

#[test]
fn copies_tree_with_umlauts_dates_and_attributes() {
    let t = temp();
    let (src, dst) = (t.path().join("Übung"), t.path().join("Ziel"));
    write(&src.join("größe.txt"), "Straße");
    write(&src.join("tief/日本.txt"), "x");
    fs::create_dir(src.join("leer")).unwrap();
    age(&src.join("größe.txt"), 90_000);
    sys::set_attributes(&src.join("größe.txt"), sys::ATTR_READONLY | sys::ATTR_HIDDEN).unwrap();

    clean(&quiet(Kind::Copy, &one(&src), &dst));
    let copy = dst.join("Übung");
    assert_eq!(text(&copy.join("größe.txt")), "Straße");
    assert_eq!(text(&copy.join("tief/日本.txt")), "x");
    let (a, b) = (
        fs::metadata(src.join("größe.txt")).unwrap(),
        fs::metadata(copy.join("größe.txt")).unwrap(),
    );
    assert_eq!(a.modified().unwrap(), b.modified().unwrap());
    assert_eq!(b.file_attributes() & 3, 3);
    assert_eq!(names(&copy), ["größe.txt", "leer", "tief"]);
}

#[test]
fn conflict_choices() {
    let t = temp();
    let src = t.path().join("a.txt");
    let dst = t.path().join("ziel");
    let target = dst.join("a.txt");
    let reset = || {
        write(&src, "neu");
        write(&target, "alt");
    };
    let copy = |choice| answering(Kind::Copy, &one(&src), &dst, choice, false);

    reset();
    let (r, asked) = copy(Choice::Skip);
    clean(&r);
    assert_eq!((asked, r.skipped, text(&target).as_str()), (1, 1, "alt"));

    copy(Choice::Overwrite);
    assert_eq!(text(&target), "neu");
    assert_eq!(names(&dst), ["a.txt"]);

    // Quelle älter: bleibt. Quelle neuer: wird ersetzt.
    reset();
    age(&src, 5000);
    let (r, _) = copy(Choice::NewerOnly);
    assert_eq!((r.skipped, text(&target).as_str()), (1, "alt"));
    reset();
    age(&target, 5000);
    copy(Choice::NewerOnly);
    assert_eq!(text(&target), "neu");

    reset();
    copy(Choice::KeepBoth);
    copy(Choice::KeepBoth);
    assert_eq!(text(&target), "alt");
    assert_eq!(text(&dst.join("a (2).txt")), "neu");
    assert_eq!(names(&dst), ["a (2).txt", "a (3).txt", "a.txt"]);
}

#[test]
fn for_all_asks_once_otherwise_every_time() {
    let t = temp();
    let (src, dst) = (t.path().join("q"), t.path().join("z"));
    for n in 0..4 {
        write(&src.join(format!("{n}.txt")), "neu");
        write(&dst.join(format!("q/{n}.txt")), "alt");
    }
    let (_, asked) = answering(Kind::Copy, &one(&src), &dst, Choice::Skip, false);
    assert_eq!(asked, 4);
    let (_, asked) = answering(Kind::Copy, &one(&src), &dst, Choice::Overwrite, true);
    assert_eq!(asked, 1);
    assert_eq!(text(&dst.join("q/3.txt")), "neu");
}

#[test]
fn overwrite_policy_never_replaces_a_folder_with_a_file() {
    let t = temp();
    let (src, dst) = (t.path().join("q"), t.path().join("z"));
    write(&src.join("a"), "neu");
    write(&src.join("x"), "datei");
    write(&dst.join("a"), "alt");
    write(&dst.join("x/wichtig.txt"), "behalten");
    let mut clashes = 0;
    let sources = [src.join("a"), src.join("x")];
    let r = run(&request(Kind::Copy, &sources, &dst), &Control::default(), &mut |c| {
        clashes += usize::from(c.type_clash);
        Some(Answer { choice: Choice::Overwrite, for_all: true })
    });
    clean(&r);
    assert_eq!(clashes, 1);
    assert_eq!(text(&dst.join("a")), "neu");
    assert_eq!(text(&dst.join("x/wichtig.txt")), "behalten");
}

#[test]
fn overwrites_readonly_target_after_confirmation() {
    let t = temp();
    let (src, dst) = (t.path().join("a"), t.path().join("z"));
    write(&src, "neu");
    write(&dst.join("a"), "alt");
    sys::set_attributes(&dst.join("a"), sys::ATTR_READONLY).unwrap();
    let (r, _) = answering(Kind::Copy, &one(&src), &dst, Choice::Overwrite, false);
    clean(&r);
    assert_eq!(text(&dst.join("a")), "neu");
}

#[test]
fn copy_into_own_folder_makes_a_duplicate() {
    let t = temp();
    write(&t.path().join("a.tar.gz"), "1");
    write(&t.path().join("ordner/b"), "2");
    let r = quiet(Kind::Copy, &[t.path().join("a.tar.gz"), t.path().join("ordner")], t.path());
    clean(&r);
    assert_eq!(text(&t.path().join("a.tar (2).gz")), "1");
    assert_eq!(text(&t.path().join("ordner (2)/b")), "2");
}

#[test]
fn move_onto_itself_changes_nothing() {
    let t = temp();
    let f = t.path().join("a.txt");
    write(&f, "1");
    for r in [quiet(Kind::Move, &one(&f), t.path()), cross_move(&one(&f), t.path())] {
        assert_eq!(r.problems.len(), 1);
        assert_eq!(names(t.path()), ["a.txt"]);
        assert_eq!(text(&f), "1");
    }
}

#[test]
fn never_into_itself() {
    let t = temp();
    let src = t.path().join("Ordner");
    write(&src.join("sub/a"), "1");
    let link = t.path().join("umweg");
    junction(&link, &src.join("sub"));
    for dest in [
        src.clone(),
        src.join("sub"),
        src.join("neu/noch tiefer"),
        link.join("x"),
        link,
        t.path().join("oRDNER").join("SUB"),
    ] {
        for r in [
            quiet(Kind::Copy, &one(&src), &dest),
            quiet(Kind::Move, &one(&src), &dest),
            cross_move(&one(&src), &dest),
        ] {
            assert_eq!(r.problems.len(), 1, "{dest:?}");
            assert!(r.problems[0].message.contains("in sich selbst"), "{:?}", r.problems);
        }
    }
    assert_eq!(names(&src), ["sub"]);
    assert_eq!(names(&src.join("sub")), ["a"]);
}

#[test]
fn similar_folder_name_is_not_inside() {
    let t = temp();
    write(&t.path().join("ab/a"), "1");
    fs::create_dir(t.path().join("abc")).unwrap();
    clean(&quiet(Kind::Move, &[t.path().join("ab")], &t.path().join("abc")));
    assert_eq!(text(&t.path().join("abc/ab/a")), "1");
}

#[test]
fn moves_and_merges_on_same_volume() {
    let t = temp();
    let (src, dst) = (t.path().join("q"), t.path().join("z"));
    write(&src.join("a"), "neu");
    write(&src.join("b"), "b");
    write(&dst.join("q/a"), "alt");
    write(&dst.join("q/c"), "c");
    let (r, _) = answering(Kind::Move, &one(&src), &dst, Choice::Skip, false);
    clean(&r);
    // Übersprungenes bleibt in der Quelle, der Rest ist umgezogen.
    assert_eq!(names(&src), ["a"]);
    assert_eq!(names(&dst.join("q")), ["a", "b", "c"]);
    assert_eq!(text(&dst.join("q/a")), "alt");
    let (r, _) = answering(Kind::Move, &one(&src), &dst, Choice::Overwrite, false);
    clean(&r);
    assert!(!src.exists());
    assert_eq!(text(&dst.join("q/a")), "neu");
}

#[test]
fn cross_volume_move_removes_source_after_success() {
    let t = temp();
    let (src, dst) = (t.path().join("q"), t.path().join("z"));
    write(&src.join("a/b/c.txt"), "inhalt");
    let file = src.join("schutz.txt");
    write(&file, "ro");
    age(&file, 90_000);
    let before = fs::metadata(&file).unwrap();
    sys::set_attributes(&file, sys::ATTR_READONLY).unwrap();
    clean(&cross_move(&one(&src), &dst));
    assert!(!src.exists());
    assert_eq!(text(&dst.join("q/a/b/c.txt")), "inhalt");
    let after = fs::metadata(dst.join("q/schutz.txt")).unwrap();
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    assert_eq!(after.created().unwrap(), before.created().unwrap());
    assert!(after.permissions().readonly());
}

#[test]
fn cross_volume_move_keeps_whole_source_when_one_file_fails() {
    let t = temp();
    let (src, dst) = (t.path().join("q"), t.path().join("z"));
    write(&src.join("a"), "1");
    write(&src.join("gesperrt"), "2");
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(src.join("gesperrt"))
        .unwrap();
    let r = cross_move(&one(&src), &dst);
    drop(lock);
    assert!(r.problems[0].message.contains("anderen Programm"), "{:?}", r.problems);
    assert_eq!(names(&src), ["a", "gesperrt"]);
    assert_eq!(names(&dst.join("q")), ["a"]);
}

#[test]
fn locked_target_survives_and_leaves_no_temp_file() {
    let t = temp();
    let (src, dst) = (t.path().join("a"), t.path().join("z"));
    write(&src, "neu");
    write(&dst.join("a"), "alt");
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dst.join("a"))
        .unwrap();
    for kind in [Kind::Move, Kind::Copy] {
        let (r, _) = answering(kind, &one(&src), &dst, Choice::Overwrite, false);
        assert_eq!(r.problems.len(), 1);
    }
    drop(lock);
    assert_eq!(names(&dst), ["a"]);
    assert_eq!(text(&dst.join("a")), "alt");
    assert_eq!(text(&src), "neu");
}

#[test]
fn cancel_during_copy_leaves_nothing_behind() {
    const SIZE: u64 = 256 << 20;
    let t = temp();
    let (src, dst) = (t.path().join("gross"), t.path().join("z"));
    fs::File::create(&src).unwrap().set_len(SIZE).unwrap();
    let ctl = Control::default();
    let mut r = request(Kind::Move, &one(&src), &dst);
    r.always_copy = true;
    let report = std::thread::scope(|s| {
        let job = s.spawn(|| run(&r, &ctl, &mut |_| None));
        while ctl.bytes_done.load(Relaxed) == 0 && !job.is_finished() {
            std::thread::yield_now();
        }
        ctl.cancel();
        job.join().unwrap()
    });
    assert!(report.cancelled);
    assert!(names(&dst).is_empty());
    assert_eq!(fs::metadata(&src).unwrap().len(), SIZE);
}

#[test]
fn cancel_in_conflict_dialog_keeps_everything() {
    let t = temp();
    let (src, dst) = (t.path().join("q"), t.path().join("z"));
    write(&src.join("a"), "1");
    write(&src.join("b"), "neu");
    write(&dst.join("q/b"), "alt");
    let mut r = request(Kind::Move, &one(&src), &dst);
    r.always_copy = true;
    let report = run(&r, &Control::default(), &mut |_| None);
    assert!(report.cancelled);
    assert_eq!(names(&src), ["a", "b"]);
    assert_eq!(text(&dst.join("q/b")), "alt");
}

#[test]
fn junctions_are_copied_as_links() {
    let t = temp();
    let outside = t.path().join("aussen");
    write(&outside.join("geheim"), "1");
    let (src, dst) = (t.path().join("q"), t.path().join("z"));
    fs::create_dir(&src).unwrap();
    junction(&src.join("link"), &outside);
    clean(&quiet(Kind::Copy, &one(&src), &dst));
    let copy = dst.join("q/link");
    assert!(sys::is_link(&sys::meta(&copy).unwrap()));
    assert_eq!(text(&copy.join("geheim")), "1");

    clean(&cross_move(&one(&src), &t.path().join("y")));
    assert!(!src.exists());
    assert!(sys::is_link(&sys::meta(&t.path().join("y/q/link")).unwrap()));
    assert_eq!(names(&outside), ["geheim"]);
}

#[test]
fn does_not_write_through_a_junction_in_the_target() {
    let t = temp();
    let outside = t.path().join("aussen");
    fs::create_dir(&outside).unwrap();
    let (src, dst) = (t.path().join("q"), t.path().join("z"));
    write(&src.join("sub/a"), "1");
    fs::create_dir_all(dst.join("q")).unwrap();
    junction(&dst.join("q/sub"), &outside);
    let (r, asked) = answering(Kind::Copy, &one(&src), &dst, Choice::Skip, false);
    clean(&r);
    assert_eq!(asked, 1);
    assert!(names(&outside).is_empty());
}

#[test]
fn long_paths_work() {
    let t = temp();
    let mut deep = t.path().join("q");
    for _ in 0..8 {
        deep = deep.join("ein sehr langer Ordnername mit Umlauten äöü ß 0123456789");
    }
    assert!(deep.as_os_str().len() > 400);
    write(&deep.join("datei.txt"), "tief");
    let rel = deep.strip_prefix(t.path()).unwrap();
    let source = t.path().join("q");
    clean(&quiet(Kind::Copy, &one(&source), &t.path().join("z")));
    assert_eq!(text(&t.path().join("z").join(rel).join("datei.txt")), "tief");
    clean(&cross_move(&one(&source), &t.path().join("y")));
    assert_eq!(text(&t.path().join("y").join(rel).join("datei.txt")), "tief");
    assert!(!sys::exists(&source).unwrap());
}

#[test]
fn missing_source_is_reported_and_creates_no_target() {
    let t = temp();
    let r = quiet(Kind::Copy, &[t.path().join("fehlt")], &t.path().join("z"));
    assert_eq!(r.problems.len(), 1);
    assert!(!t.path().join("z").exists());
}

#[test]
fn background_job_asks_and_reports() {
    use duo_core::jobs::{start, Task};
    let t = temp();
    write(&t.path().join("a"), "neu");
    write(&t.path().join("z/a"), "alt");
    let job = start(
        Task::Transfer(request(Kind::Copy, &[t.path().join("a")], &t.path().join("z"))),
        || {},
    );
    let c = job.conflicts.recv().unwrap();
    assert!(c.target.path.ends_with("a"));
    job.answers
        .send(Some(Answer { choice: Choice::Overwrite, for_all: false }))
        .unwrap();
    clean(&job.outcome.recv().unwrap().report);
    assert_eq!(text(&t.path().join("z/a")), "neu");
}
