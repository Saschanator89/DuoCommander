//! Kleine Vorschaubilder und Programmsymbole für die Dateiliste. Beides kommt
//! von Windows, der Explorer benutzt dieselben.

use crate::delete::Com;
use crate::preview::Picture;
use crate::sys;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHGetStockIconInfo, SHFILEINFOW, SHGFI_FLAGS, SHGFI_ICON,
    SHGFI_SMALLICON, SHGFI_USEFILEATTRIBUTES, SHGSI_ICON, SHGSI_SMALLICON, SHSTOCKICONINFO, SIID_MYNETWORK, SIIGBF_INCACHEONLY, SIIGBF_THUMBNAILONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

/// Bild, das in `width` mal `height` Pixel passt. `None`, wenn es keines gibt.
/// Kann dauern, nur im Hintergrund aufrufen.
pub fn load(path: &Path, width: u32, height: u32) -> Option<Picture> {
    let meta = fs::metadata(sys::long(path)).ok()?;
    let mut flags = SIIGBF_THUMBNAILONLY;
    if sys::is_cloud_only(&meta) {
        // Blättern darf nichts herunterladen: nur nehmen, was Windows schon hat.
        flags |= SIIGBF_INCACHEONLY;
    }
    let _com = Com::init();
    let size = SIZE { cx: width as i32, cy: height as i32 };
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&sys::hs(&sys::short(path)), None).ok()?;
        let bitmap = item.GetImage(size, flags).ok()?;
        let picture = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        picture
    }
}

/// Symbol, das Windows für diese Endung zeigt. Fasst keine Datei an.
pub fn type_icon(ext: &str) -> Option<Picture> {
    let name = if ext.is_empty() { "x".to_owned() } else { format!("x.{ext}") };
    icon(&HSTRING::from(name), SHGFI_USEFILEATTRIBUTES)
}

/// Diese Dateien bringen ihr eigenes Symbol mit.
pub fn has_own_icon(ext: &str) -> bool {
    ["exe", "lnk", "url", "scr", "cur", "ani"].iter().any(|k| ext.eq_ignore_ascii_case(k))
}

/// Eigenes Symbol einer Datei, sonst das ihrer Endung.
pub fn file_icon(path: &Path) -> Option<Picture> {
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    // Das Symbol steckt in der Datei, Lesen würde sie aus der Cloud laden.
    if fs::metadata(sys::long(path)).is_ok_and(|m| !sys::is_cloud_only(&m)) {
        if let Some(picture) = icon(&sys::hs(&sys::short(path)), SHGFI_FLAGS::default()) {
            return Some(picture);
        }
    }
    type_icon(&ext)
}

/// Symbol eines Laufwerks oder Ordners, wie es der Explorer zeigt.
pub fn place_icon(path: &Path) -> Option<Picture> {
    icon(&sys::hs(&sys::short(path)), SHGFI_FLAGS::default())
}

pub fn network_icon() -> Option<Picture> {
    let _com = Com::init();
    let mut info = SHSTOCKICONINFO { cbSize: size_of::<SHSTOCKICONINFO>() as u32, ..Default::default() };
    unsafe {
        SHGetStockIconInfo(SIID_MYNETWORK, SHGSI_ICON | SHGSI_SMALLICON, &mut info).ok()?;
        let picture = icon_pixels(info.hIcon);
        let _ = DestroyIcon(info.hIcon);
        picture
    }
}

fn icon(name: &HSTRING, extra: SHGFI_FLAGS) -> Option<Picture> {
    // Fragen mehrere Threads gleichzeitig, liefert Windows oft kein Symbol.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let _com = Com::init();
    let mut info = SHFILEINFOW::default();
    let size = size_of::<SHFILEINFOW>() as u32;
    let flags = SHGFI_ICON | SHGFI_SMALLICON | extra;
    unsafe {
        if SHGetFileInfoW(name, FILE_ATTRIBUTE_NORMAL, Some(&mut info), size, flags) == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let picture = icon_pixels(info.hIcon);
        let _ = DestroyIcon(info.hIcon);
        picture
    }
}

unsafe fn icon_pixels(icon: HICON) -> Option<Picture> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    let (color, mask) = unsafe { (raw(info.hbmColor), raw(info.hbmMask)) };
    for bitmap in [info.hbmColor, info.hbmMask] {
        if !bitmap.is_invalid() {
            let _ = unsafe { DeleteObject(bitmap.into()) };
        }
    }
    let mut picture = color?;
    icon_to_rgba(&mut picture.pixels, mask.as_ref().map(|m| m.pixels.as_slice()));
    Some(picture)
}

/// Bei Symbolen ist die Deckkraft nicht eingerechnet. Alte Symbole haben keine,
/// dort sagt die Maske, was durchsichtig ist (weiß).
fn icon_to_rgba(data: &mut [u8], mask: Option<&[u8]>) {
    let no_alpha = data.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for (i, p) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        p.swap(0, 2);
        if no_alpha {
            let clear = mask.and_then(|m| m.get(i * 4)).is_some_and(|m| *m != 0);
            p[3] = if clear { 0 } else { 255 };
        }
    }
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<Picture> {
    let mut picture = unsafe { raw(bitmap) }?;
    to_rgba(&mut picture.pixels);
    Some(picture)
}

/// Inhalt einer Bitmap, noch als BGRA.
unsafe fn raw(bitmap: HBITMAP) -> Option<Picture> {
    let mut info = BITMAP::default();
    let len = size_of::<BITMAP>() as i32;
    if unsafe { GetObjectW(bitmap.into(), len, Some((&raw mut info).cast())) } == 0 {
        return None;
    }
    let (w, h) = (info.bmWidth, info.bmHeight.abs());
    if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
        return None;
    }
    let mut head = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            // Negativ heißt: oberste Zeile zuerst.
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut data = vec![0u8; w as usize * h as usize * 4];
    let lines = unsafe {
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(dc, bitmap, 0, h as u32, Some(data.as_mut_ptr().cast()), &mut head, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        lines
    };
    if lines != h {
        return None;
    }
    Some(Picture { width: w as u32, height: h as u32, pixels: data })
}

/// Windows liefert BGRA mit eingerechneter Deckkraft. Ist sie überall 0, kennt
/// das Bild keine und ist deckend.
fn to_rgba(data: &mut [u8]) {
    let opaque = data.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for p in data.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        let alpha = u32::from(p[3]);
        if opaque {
            p[3] = 255;
        } else {
            for c in &mut p[..3] {
                *c = (u32::from(*c) * 255).checked_div(alpha).unwrap_or(0).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_use_alpha_or_mask() {
        let mut modern = [10, 20, 30, 128, 1, 2, 3, 0];
        icon_to_rgba(&mut modern, Some(&[255; 8]));
        assert_eq!(modern, [30, 20, 10, 128, 3, 2, 1, 0]);
        let mut old = [10, 20, 30, 0, 0, 0, 0, 0];
        icon_to_rgba(&mut old, Some(&[0, 0, 0, 0, 255, 255, 255, 0]));
        assert_eq!(old, [30, 20, 10, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn icons_work_from_several_threads() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("kaputt.exe");
        fs::write(&file, "x").unwrap();
        for _ in 0..20 {
            std::thread::scope(|s| {
                s.spawn(|| assert!(type_icon("txt").is_some()));
                s.spawn(|| assert!(type_icon("docx").is_some()));
                s.spawn(|| assert!(file_icon(&file).is_some()));
            });
        }
    }

    #[test]
    fn every_file_gets_an_icon() {
        for ext in ["txt", "", "gibtesnicht"] {
            let p = type_icon(ext).unwrap();
            assert!(p.width >= 16 && p.pixels.as_chunks::<4>().0.iter().any(|c| c[3] > 0), "{ext}");
        }
        assert!(has_own_icon("EXE") && !has_own_icon("docx"));
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("kaputt.exe");
        fs::write(&file, "x").unwrap();
        assert!(file_icon(&file).is_some() && file_icon(&d.path().join("fehlt.exe")).is_some());
    }

    #[test]
    fn colors_are_converted() {
        let mut opaque = [10, 20, 30, 0, 0, 0, 0, 0];
        to_rgba(&mut opaque);
        assert_eq!(opaque, [30, 20, 10, 255, 0, 0, 0, 255]);
        let mut half = [0, 64, 128, 128, 0, 0, 0, 0];
        to_rgba(&mut half);
        assert_eq!(half, [255, 127, 0, 128, 0, 0, 0, 0]);
    }
}