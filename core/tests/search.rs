mod common;
use common::*;
use duo_core::search::{run, Query, Summary};
use duo_core::transfer::Control;
use std::fs;
use std::path::Path;

fn find(root: &Path, names: &str, text: &str, match_case: bool) -> (Vec<String>, Summary) {
    let query = Query { root: root.into(), names: names.into(), text: text.into(), match_case };
    let mut out = Vec::new();
    let summary = run(&query, &Control::default(), &mut |h| {
        out.push(h.path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
    })
    .unwrap();
    out.sort();
    (out, summary)
}

#[test]
fn by_name() {
    let d = temp();
    for f in ["a.txt", "sub/B.TXT", "sub/tief/bild.jpg", "sub/tief/notiz.md"] {
        write(&d.path().join(f), "");
    }
    let f = |n: &str| find(d.path(), n, "", false).0;
    assert_eq!(f("*.txt"), ["a.txt", "sub/B.TXT"]);
    assert_eq!(f("*.jpg; notiz"), ["sub/tief/bild.jpg", "sub/tief/notiz.md"]);
    assert_eq!(f("tief"), ["sub/tief"]);
    assert_eq!(f("?.txt").len(), 2);
    assert_eq!(f("").len(), 6);
}

#[test]
fn by_content_in_all_encodings() {
    let d = temp();
    let put = |n: &str, b: &[u8]| fs::write(d.path().join(n), b).unwrap();
    put("utf8", "Der Müller".as_bytes());
    put("ansi", b"Der M\xFCller");
    let wide: Vec<u8> = "\u{FEFF}Der Müller".encode_utf16().flat_map(u16::to_le_bytes).collect();
    put("utf16", &wide);
    put("anders", "Der Muller".as_bytes());
    let f = |t: &str, case| find(d.path(), "", t, case).0;
    assert_eq!(f("müller", false), ["ansi", "utf16", "utf8"]);
    assert_eq!(f("MÜLLER", false).len(), 3);
    assert!(f("müller", true).is_empty());
    assert_eq!(f("Müller", true).len(), 3);
    // Sonderzeichen sind gewöhnlicher Text.
    assert!(f("M.ller", false).is_empty());
}

#[test]
fn hit_across_a_block_border() {
    let d = temp();
    for shift in 0..8 {
        let mut data = vec![b'x'; (1 << 20) - 4 + shift];
        data.extend(b"nadel");
        data.extend(vec![b'y'; 3_000_000]);
        fs::write(d.path().join(format!("f{shift}")), data).unwrap();
    }
    assert_eq!(find(d.path(), "", "NADEL", false).0.len(), 8);
}

#[test]
fn links_are_not_followed_and_locks_are_counted() {
    let d = temp();
    write(&d.path().join("fremd/x.txt"), "nadel");
    write(&d.path().join("suche/a.txt"), "nadel");
    write(&d.path().join("suche/b.txt"), "nadel");
    junction(&d.path().join("suche/link"), &d.path().join("fremd"));
    junction(&d.path().join("suche/kreis"), &d.path().join("suche"));
    let root = d.path().join("suche");
    use std::os::windows::fs::OpenOptionsExt;
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(root.join("b.txt")).unwrap();
    let (hits, summary) = find(&root, "*.txt", "nadel", false);
    drop(lock);
    assert_eq!(hits, ["a.txt"]);
    assert_eq!(summary.unreadable, 1);
}

#[test]
fn cancel_and_missing_root() {
    let d = temp();
    write(&d.path().join("a"), "");
    let ctl = Control::default();
    let query = Query { root: d.path().into(), ..Query::default() };
    ctl.cancel();
    let s = run(&query, &ctl, &mut |_| panic!("kein Treffer erwartet")).unwrap();
    assert!(s.cancelled);
    let gone = Query { root: d.path().join("fehlt"), ..Query::default() };
    assert!(run(&gone, &Control::default(), &mut |_| {}).is_err());
}
