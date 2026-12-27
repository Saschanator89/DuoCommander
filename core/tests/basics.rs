mod common;

use common::*;
use duo_core::listing::{self, Column, Sort};
use duo_core::{drives, format, names as nm, settings, sys, viewer};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::Duration;

#[test]
fn validates_names() {
    for good in ["a", "Ä ö.txt", ".gitignore", "COM10", "console", "a.b.c"] {
        assert!(nm::validate(good).is_ok(), "{good}");
    }
    for bad in [
        "", ".", "..", "a/b", "a\\b", "a:b", "a*", "a?", "\"", "<", "|", "a.", "a ", "con", "NUL.txt",
        "com1", "LPT9.log", "a\tb",
    ] {
        assert!(nm::validate(bad).is_err(), "{bad:?}");
    }
    assert!(nm::validate(&"x".repeat(256)).is_err());
}

#[test]
fn rename_never_overwrites_but_changes_case() {
    let t = temp();
    write(&t.path().join("a.txt"), "1");
    write(&t.path().join("b.txt"), "2");
    let e = nm::rename(&t.path().join("a.txt"), "b.txt").unwrap_err();
    assert!(e.contains("existiert bereits"), "{e}");
    assert_eq!(text(&t.path().join("b.txt")), "2");
    nm::rename(&t.path().join("a.txt"), "A.TXT").unwrap();
    assert_eq!(names(t.path()), ["A.TXT", "b.txt"]);
    assert!(nm::rename(&t.path().join("b.txt"), r"..\c.txt").is_err());
    nm::create_folder(t.path(), "Neu").unwrap();
    assert!(nm::create_folder(t.path(), "neu").is_err());
}

#[test]
fn wildcards_and_filter() {
    assert!(nm::wildcard("bericht.txt", "*.txt"));
    assert!(nm::wildcard("aXbXc", "a*b?c"));
    assert!(!nm::wildcard("abc", "a?"));
    assert!(nm::wildcard("", "*"));
    assert!(nm::matches_filter("ÜBUNG.txt", "übung"));
    assert!(!nm::matches_filter("abc", "b*"));
}

#[test]
fn sorts_folders_first_and_numbers_naturally() {
    let t = temp();
    for f in ["Bild 10.jpg", "Bild 2.png", "Zebra", "Äpfel", "Birne"] {
        write(&t.path().join(f), &"x".repeat(f.len()));
    }
    fs::create_dir(t.path().join("Zz.ordner")).unwrap();
    write(&t.path().join("versteckt"), "");
    sys::set_attributes(&t.path().join("versteckt"), sys::ATTR_HIDDEN).unwrap();
    let e = listing::read(t.path()).unwrap();
    let show = |column, descending, filter: &str, hidden| -> Vec<String> {
        listing::view(&e, Sort { column, descending }, filter, hidden)
            .into_iter()
            .map(|i| e[i].display_name())
            .collect()
    };
    assert_eq!(
        show(Column::Name, false, "", false),
        ["Zz.ordner", "Äpfel", "Bild 2.png", "Bild 10.jpg", "Birne", "Zebra"]
    );
    assert_eq!(show(Column::Name, true, "", false)[..2], ["Zz.ordner", "Zebra"]);
    assert_eq!(show(Column::Size, true, "", false)[1], "Bild 10.jpg");
    assert_eq!(show(Column::Ext, false, "bild", false), ["Bild 10.jpg", "Bild 2.png"]);
    assert_eq!(show(Column::Name, false, "", true).len(), 7);
    let folder = e.iter().find(|e| e.is_dir).unwrap();
    assert_eq!((folder.stem.as_str(), folder.ext.as_str()), ("Zz.ordner", ""));
}

#[test]
fn missing_folder_gives_message() {
    assert!(listing::read(&temp().path().join("x")).unwrap_err().contains("Nicht gefunden"));
}

#[test]
fn watcher_reports_changes() {
    let t = temp();
    let (tx, rx) = channel();
    let _w = listing::watch(t.path(), move || {
        let _ = tx.send(());
    })
    .unwrap();
    write(&t.path().join("neu"), "1");
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn settings_roundtrip_and_broken_file() {
    let t = temp();
    let file = t.path().join("DuoCommander/settings.toml");
    assert_eq!(settings::load(&file).0, settings::Settings::default());
    let mut s = settings::Settings {
        dark: false,
        favorites: vec![PathBuf::from(r"C:\Übung")],
        ..Default::default()
    };
    s.left.tabs.push(settings::TabState {
        path: PathBuf::from(r"D:\x"),
        sort: Sort { column: Column::Date, descending: true },
    });
    settings::save(&file, &s).unwrap();
    settings::save(&file, &s).unwrap();
    assert_eq!(settings::load(&file), (s, None));
    fs::write(&file, "kaputt = [").unwrap();
    let (loaded, note) = settings::load(&file);
    assert_eq!(loaded, settings::Settings::default());
    assert!(note.is_some());
    assert_eq!(names(file.parent().unwrap()).len(), 2);
}

#[test]
fn program_starts_at_the_drives() {
    let sort = Sort { column: Column::Date, descending: true };
    let tab = |p: &str, sort| settings::TabState { path: PathBuf::from(p), sort };
    let mut s = settings::Settings { active_side: 1, ..Default::default() };
    s.left.tabs = vec![tab(r"C:\alt", Sort::default()), tab(r"D:\x", sort)];
    s.left.active_tab = 1;
    s.start_at_drives();
    assert_eq!(s.left, settings::Side { active_tab: 0, tabs: vec![tab(r"C:\", sort)] });
    assert_eq!(s.right, settings::Side { active_tab: 0, tabs: vec![tab(r"D:\", Sort::default())] });
    assert_eq!(s.active_side, 0);
}

#[test]
fn viewer_detects_encodings() {
    let t = temp();
    let f = t.path().join("f");
    let load = |bytes: &[u8]| {
        fs::write(&f, bytes).unwrap();
        viewer::load(&f).unwrap()
    };
    assert_eq!(load("Größe\r\n\nx".as_bytes()).lines, ["Größe", "", "x"]);
    let d = load(b"Gr\xF6\xDFe \x80");
    assert_eq!((d.lines[0].as_str(), d.encoding), ("Größe €", "Windows-1252"));
    assert_eq!(load(b"\xFF\xFEA\x00\xFC\x00").lines, ["Aü"]);
    let d = load(b"MZ\x00\x01");
    assert!(d.binary);
    assert!(d.hex_row(0).starts_with("00000000  4D 5A 00 01 "));
    assert!(d.hex_row(0).ends_with("MZ.."));
    assert!(load(b"").lines.is_empty());
    assert_eq!(load(&vec![b'a'; 1000]).lines.len(), 4);
}

#[test]
fn formats() {
    assert_eq!(format::size(0), "0 B");
    assert_eq!(format::size(1536), "1,5 KB");
    assert_eq!(format::size((1 << 20) - 1), "1,0 MB");
    assert_eq!(format::space(1085 << 30, 1870 << 30), "42% belegt, 1,06 TB verfügbar");
    assert_eq!(format::space(0, 0), "0% belegt, 0 B verfügbar");
    assert_eq!(format::number(1_234_567), "1.234.567");
    assert_eq!(format::number(123), "123");
    assert_eq!(format::duration(3725), "1 h 02 min");
    assert_eq!(format::date(std::time::UNIX_EPOCH + Duration::from_secs(86_400 * 30)).len(), 16);
}

#[test]
fn path_forms() {
    assert_eq!(sys::long(Path::new(r"C:\a/b")), Path::new(r"\\?\C:\a\b"));
    assert_eq!(sys::long(Path::new(r"\\s\f\x")), Path::new(r"\\?\UNC\s\f\x"));
    assert_eq!(sys::short(Path::new(r"\\?\UNC\s\f\x")), Path::new(r"\\s\f\x"));
    assert_eq!(sys::root_of(Path::new(r"c:\a")).unwrap(), Path::new(r"C:\"));
    assert!(drives::list().iter().any(|d| d.letter == 'C' && d.space.is_some()));
}
