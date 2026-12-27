mod common;
use common::*;
use duo_core::archive::{self, create, extract, list, split, Extract};
use duo_core::transfer::{Answer, Choice, Control, Kind, Report};
use duo_core::viewer;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

/// ZIP mit beliebigen, auch bösartigen Namen.
fn make(path: &Path, entries: &[(&str, &str)]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, text) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn all(zip: &Path, dest: &Path) -> Extract {
    Extract { zip: zip.into(), base: String::new(), names: vec![], dest: dest.into() }
}

fn unpack(request: &Extract) -> Report {
    extract(request, &Control::default(), &mut |c| panic!("unerwartete Rückfrage: {c:?}"))
}

fn entry_names(zip: &Path, inner: &str) -> Vec<(String, bool)> {
    list(zip, inner).unwrap().iter().map(|e| (e.display_name(), e.is_dir)).collect()
}

#[test]
fn round_trip_keeps_content_folders_and_dates() {
    let d = temp();
    let src = d.path().join("Übung");
    write(&src.join("grüße.txt"), "Grüße");
    write(&src.join("tief/日本.txt"), "x");
    write(&src.join("bild.jpg"), &"j".repeat(300_000));
    fs::create_dir(src.join("leer")).unwrap();
    age(&src.join("grüße.txt"), 100_000);
    let zip = d.path().join("neu/a.zip");
    let ctl = Control::default();
    clean(&create(std::slice::from_ref(&src), &zip, &ctl));
    assert_eq!(names(zip.parent().unwrap()), ["a.zip"]);

    let out = d.path().join("aus");
    clean(&unpack(&all(&zip, &out)));
    assert_eq!(text(&out.join("Übung/grüße.txt")), "Grüße");
    assert_eq!(text(&out.join("Übung/tief/日本.txt")), "x");
    assert_eq!(text(&out.join("Übung/bild.jpg")).len(), 300_000);
    assert!(out.join("Übung/leer").is_dir());
    let time = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
    let (a, b) = (time(&src.join("grüße.txt")), time(&out.join("Übung/grüße.txt")));
    let gap = a.duration_since(b).unwrap_or_else(|e| e.duration());
    assert!(gap <= Duration::from_secs(2), "{gap:?}");
}

#[test]
fn zip_slip_is_blocked() {
    let d = temp();
    let zip = d.path().join("boese.zip");
    make(
        &zip,
        &[
            ("../raus1.txt", "!"),
            ("ok/../../raus2.txt", "!"),
            ("..\\raus3.txt", "!"),
            ("/raus4.txt", "!"),
            ("C:\\raus5.txt", "!"),
            ("gut.txt:strom", "!"),
            ("NUL", "!"),
            ("gut.txt", "gut"),
        ],
    );
    let dest = d.path().join("ziel/tief");
    let r = unpack(&all(&zip, &dest));
    assert_eq!(names(&dest), ["gut.txt"]);
    assert_eq!(names(&d.path().join("ziel")), ["tief"]);
    assert_eq!(names(d.path()), ["boese.zip", "ziel"]);
    assert_eq!(r.problems.len(), 7, "{:?}", r.problems);
    assert!(r.problems.iter().all(|p| p.message.starts_with("Blockiert")));
    assert_eq!(entry_names(&zip, ""), [("gut.txt".to_owned(), false)]);
}

#[test]
fn links_in_the_way_and_in_the_zip_are_not_followed() {
    let d = temp();
    let zip = d.path().join("a.zip");
    let mut w = ZipWriter::new(File::create(&zip).unwrap());
    w.add_symlink("link", "..", SimpleFileOptions::default()).unwrap();
    w.start_file("sub/x.txt", SimpleFileOptions::default()).unwrap();
    w.write_all(b"x").unwrap();
    w.finish().unwrap();
    let outside = d.path().join("fremd");
    fs::create_dir(&outside).unwrap();
    let dest = d.path().join("ziel");
    fs::create_dir(&dest).unwrap();
    junction(&dest.join("sub"), &outside);
    let r = unpack(&all(&zip, &dest));
    assert_eq!(r.problems.len(), 2, "{:?}", r.problems);
    assert!(names(&outside).is_empty());
    assert_eq!(names(&dest), ["sub"]);
}

#[test]
fn listing_like_a_folder() {
    let d = temp();
    let zip = d.path().join("A.ZIP");
    make(&zip, &[("a/b/c.txt", "123"), ("a/d.txt", "1"), ("z.txt", "")]);
    assert_eq!(entry_names(&zip, ""), [("a".to_owned(), true), ("z.txt".to_owned(), false)]);
    assert_eq!(entry_names(&zip, "A"), [("b".to_owned(), true), ("d.txt".to_owned(), false)]);
    assert_eq!(list(&zip, "a/b").unwrap()[0].size, 3);
    assert!(list(&zip, "fehlt").is_err());

    assert_eq!(split(&zip.join("a").join("b")), Some((zip.clone(), "a/b".into())));
    assert_eq!(split(&zip), Some((zip.clone(), String::new())));
    // Ein Ordner, der nur so heißt, ist kein ZIP.
    let folder = d.path().join("ordner.zip");
    fs::create_dir(&folder).unwrap();
    assert_eq!(split(&folder.join("x")), None);
    assert_eq!(split(&d.path().join("fehlt.zip")), None);
    assert_eq!(viewer::load(&zip.join("a/b/c.txt")).ok().unwrap().lines, ["123"]);
}

#[test]
fn extracting_a_selection_is_relative_to_the_open_folder() {
    let d = temp();
    let zip = d.path().join("a.zip");
    make(&zip, &[("a/b/c.txt", "c"), ("a/d.txt", "d"), ("a/e.txt", "e")]);
    let dest = d.path().join("ziel");
    let r = unpack(&Extract {
        zip,
        base: "a".into(),
        names: vec!["b".into(), "d.txt".into()],
        dest: dest.clone(),
    });
    clean(&r);
    assert_eq!(names(&dest), ["b", "d.txt"]);
    assert_eq!(text(&dest.join("b/c.txt")), "c");
}

#[test]
fn conflicts() {
    let d = temp();
    let zip = d.path().join("a.zip");
    make(&zip, &[("a.txt", "zip"), ("b.txt", "zip")]);
    let dest = d.path().join("ziel");
    let go = |choice, for_all| {
        write(&dest.join("a.txt"), "alt");
        write(&dest.join("b.txt"), "alt");
        let mut asked = 0;
        let r = extract(&all(&zip, &dest), &Control::default(), &mut |_| {
            asked += 1;
            Some(Answer { choice, for_all })
        });
        clean(&r);
        (asked, text(&dest.join("a.txt")), names(&dest).len())
    };
    assert_eq!(go(Choice::Skip, false), (2, "alt".into(), 2));
    assert_eq!(go(Choice::NewerOnly, true), (1, "alt".into(), 2));
    assert_eq!(go(Choice::Overwrite, true), (1, "zip".into(), 2));
    assert_eq!(go(Choice::KeepBoth, true), (1, "alt".into(), 4));
    let r = extract(&all(&zip, &dest), &Control::default(), &mut |_| None);
    assert!(r.cancelled);
}

#[test]
fn damaged_files_leave_nothing_behind() {
    let d = temp();
    let zip = d.path().join("a.zip");
    let mut w = ZipWriter::new(File::create(&zip).unwrap());
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    w.start_file("kaputt.txt", stored).unwrap();
    w.write_all(b"AAAABBBBCCCC").unwrap();
    w.start_file("heil.txt", stored).unwrap();
    w.write_all(b"ok").unwrap();
    w.finish().unwrap();
    let mut bytes = fs::read(&zip).unwrap();
    let at = bytes.windows(4).position(|w| w == b"BBBB").unwrap();
    bytes[at] = b'X';
    fs::write(&zip, &bytes).unwrap();
    let dest = d.path().join("ziel");
    let r = unpack(&all(&zip, &dest));
    assert_eq!(names(&dest), ["heil.txt"]);
    assert_eq!(r.problems.len(), 1);
    assert!(r.problems[0].message.contains("beschädigt"), "{:?}", r.problems);

    fs::write(&zip, "kein zip").unwrap();
    assert!(list(&zip, "").unwrap_err().contains("keine gültige ZIP"));
}

#[test]
fn create_never_overwrites_and_reports_what_is_missing() {
    let d = temp();
    write(&d.path().join("q/a.txt"), "a");
    write(&d.path().join("q/gesperrt.txt"), "b");
    write(&d.path().join("fremd/geheim.txt"), "g");
    junction(&d.path().join("q/link"), &d.path().join("fremd"));
    let zip = d.path().join("q/a.zip");
    write(&zip, "vorhanden");
    let sources = [d.path().join("q")];
    let r = create(&sources, &zip, &Control::default());
    assert_eq!(r.problems.len(), 1);
    assert_eq!(text(&zip), "vorhanden");
    fs::remove_file(&zip).unwrap();

    use std::os::windows::fs::OpenOptionsExt;
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(d.path().join("q/gesperrt.txt")).unwrap();
    // Das Ziel liegt im gepackten Ordner und darf sich nicht selbst enthalten.
    let r = create(&sources, &zip, &Control::default());
    drop(lock);
    let about: Vec<_> = r.problems.iter().map(|p| p.path.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(about.len(), 3, "{:?}", r.problems);
    assert!(about.contains(&"link") && about.contains(&"gesperrt.txt") && about.contains(&"a.zip"));
    assert_eq!(entry_names(&zip, "q"), [("a.txt".to_owned(), false)]);
    assert_eq!(names(&d.path().join("q")), ["a.txt", "a.zip", "gesperrt.txt", "link"]);
}

#[test]
fn cancelling_leaves_no_partial_zip() {
    let d = temp();
    write(&d.path().join("q/a.txt"), "a");
    let ctl = Control::default();
    ctl.cancel();
    let r = create(&[d.path().join("q")], &d.path().join("a.zip"), &ctl);
    assert!(r.cancelled && r.problems.is_empty());
    assert_eq!(names(d.path()), ["q"]);
}

#[test]
fn copying_into_a_zip_is_refused() {
    let d = temp();
    write(&d.path().join("a.txt"), "a");
    let zip = d.path().join("z.zip");
    make(&zip, &[("x", "x")]);
    let before = fs::read(&zip).unwrap();
    let r = quiet(Kind::Copy, &[d.path().join("a.txt")], &zip);
    assert!(r.problems[0].message.contains("Alt+F5"));
    let r = unpack(&all(&zip, &zip.join("sub")));
    assert!(r.problems[0].message.contains("Alt+F5"));
    assert_eq!(fs::read(&zip).unwrap(), before);
}

#[test]
fn internet_mark_is_passed_on() {
    let d = temp();
    let zip = d.path().join("a.zip");
    make(&zip, &[("setup.exe", "x")]);
    let mark = "[ZoneTransfer]\r\nZoneId=3\r\n";
    fs::write(d.path().join("a.zip:Zone.Identifier"), mark).unwrap();
    let dest = d.path().join("ziel");
    clean(&unpack(&all(&zip, &dest)));
    assert_eq!(fs::read_to_string(dest.join("setup.exe:Zone.Identifier")).unwrap(), mark);
}

#[test]
fn opening_a_file_from_a_zip() {
    let d = temp();
    let zip = d.path().join("a.zip");
    make(&zip, &[("sub/a.txt", "hallo")]);
    let file = archive::extract_to_open(&zip.join("sub/a.txt")).unwrap();
    assert_eq!(text(&file), "hallo");
    let meta = fs::metadata(&file).unwrap();
    assert!(meta.permissions().readonly());
    assert!(meta.modified().unwrap() <= SystemTime::now() + Duration::from_secs(3));
    // Eigene Reste gleich wieder entfernen.
    duo_core::sys::set_attributes(&file, 0).unwrap();
    fs::remove_file(&file).unwrap();
    fs::remove_dir(file.parent().unwrap()).unwrap();
    assert!(archive::extract_to_open(&zip.join("fehlt.txt")).is_err());
}
