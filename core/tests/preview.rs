mod common;
use common::*;
use duo_core::preview::{load, Preview};
use std::fs;

/// Unkomprimiertes TIFF, 4 breit und 2 hoch, links rot und rechts blau.
fn tiff(orientation: u16) -> Vec<u8> {
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    let bits_at = 8 + 2 + 10 * 12 + 4;
    let data_at = bits_at + 6;
    let entries: [(u16, u16, u32, u32); 10] = [
        (256, 3, 1, 4),
        (257, 3, 1, 2),
        (258, 3, 3, bits_at),
        (259, 3, 1, 1),
        (262, 3, 1, 2),
        (273, 4, 1, data_at),
        (274, 3, 1, u32::from(orientation)),
        (277, 3, 1, 3),
        (278, 3, 1, 2),
        (279, 4, 1, 24),
    ];
    out.extend(10u16.to_le_bytes());
    for (tag, kind, count, value) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        out.extend(value.to_le_bytes());
    }
    out.extend([0; 4]);
    out.extend([8, 0, 8, 0, 8, 0]);
    for _ in 0..2 {
        out.extend([[255u8, 0, 0], [255, 0, 0], [0, 0, 255], [0, 0, 255]].concat());
    }
    out
}

/// Zwei leere Seiten im Hochformat, von Hand geschrieben.
fn pdf() -> Vec<u8> {
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]>>",
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
    }
    let start = out.len();
    out += "xref\n0 5\n0000000000 65535 f \n";
    for o in offsets {
        out += &format!("{o:010} 00000 n \n");
    }
    out += &format!("trailer\n<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n");
    out.into_bytes()
}

#[test]
fn images_scale_and_respect_orientation() {
    let d = temp();
    let path = d.path().join("bild.tif");
    fs::write(&path, tiff(1)).unwrap();
    let Ok(Preview::Image { picture, original }) = load(&path, 0, 100) else { panic!() };
    assert_eq!((picture.width, picture.height, original), (4, 2, (4, 2)));
    assert_eq!(picture.pixels[..4], [255, 0, 0, 255]);
    assert_eq!(picture.pixels[12..16], [0, 0, 255, 255]);

    // Um 90 Grad gedreht: oben rot, unten blau.
    fs::write(&path, tiff(6)).unwrap();
    let Ok(Preview::Image { picture, original }) = load(&path, 0, 100) else { panic!() };
    assert_eq!((picture.width, picture.height, original), (2, 4, (2, 4)));
    assert_eq!(picture.pixels[..4], [255, 0, 0, 255]);
    assert_eq!(picture.pixels[28..], [0, 0, 255, 255]);

    let Ok(Preview::Image { picture, .. }) = load(&path, 0, 2) else { panic!() };
    assert_eq!((picture.width, picture.height), (1, 2));
}

#[test]
fn pdf_pages() {
    let d = temp();
    let path = d.path().join("a.pdf");
    fs::write(&path, pdf()).unwrap();
    for (ask, got) in [(0, 0), (1, 1), (9, 1)] {
        let Ok(Preview::Pdf { picture, page, pages }) = load(&path, ask, 400) else { panic!() };
        assert_eq!((page, pages), (got, 2));
        assert_eq!((picture.width, picture.height), (200, 400));
        assert_eq!(picture.pixels[..4], [255; 4]);
    }
}

#[test]
fn text_folders_and_broken_files() {
    let d = temp();
    write(&d.path().join("a.txt"), "hallo");
    assert!(matches!(load(&d.path().join("a.txt"), 0, 100), Ok(Preview::Text(t)) if t.lines == ["hallo"]));
    assert!(matches!(load(d.path(), 0, 100), Ok(Preview::Folder)));
    for name in ["kaputt.png", "kaputt.pdf", "leer.jpg"] {
        fs::write(d.path().join(name), if name.starts_with("leer") { "" } else { "unsinn" }).unwrap();
        assert!(load(&d.path().join(name), 0, 100).err().unwrap().contains("beschädigt"));
    }
    assert!(load(&d.path().join("fehlt.txt"), 0, 100).is_err());
}
