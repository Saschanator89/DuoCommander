//! Laufwerke und freier Speicherplatz.

use std::path::PathBuf;
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows::Win32::System::Diagnostics::Debug::{SetErrorMode, SEM_FAILCRITICALERRORS};
use windows::Win32::System::WindowsProgramming::{DRIVE_CDROM, DRIVE_REMOTE, DRIVE_REMOVABLE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    pub letter: char,
    pub root: PathBuf,
    pub label: String,
    /// (frei, gesamt); `None`, wenn kein Datenträger eingelegt ist.
    pub space: Option<(u64, u64)>,
}

/// Kann bei getrennten Netzlaufwerken lange dauern, daher nur im Hintergrund
/// aufrufen.
pub fn list() -> Vec<Drive> {
    // Verhindert den Systemdialog „Kein Datenträger im Laufwerk“.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    let mask = unsafe { GetLogicalDrives() };
    (0u8..26)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| {
            let letter = char::from(b'A' + i);
            let root = format!("{letter}:\\");
            let wide = HSTRING::from(root.as_str());
            let mut name = [0u16; 261];
            let label = unsafe { GetVolumeInformationW(&wide, Some(&mut name), None, None, None, None) }
                .ok()
                .map(|()| {
                    let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
                    String::from_utf16_lossy(&name[..len])
                })
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| {
                    match unsafe { GetDriveTypeW(&wide) } {
                        DRIVE_REMOVABLE => "Wechseldatenträger",
                        DRIVE_REMOTE => "Netzlaufwerk",
                        DRIVE_CDROM => "CD/DVD",
                        _ => "Lokaler Datenträger",
                    }
                    .to_owned()
                });
            let (mut free, mut total) = (0u64, 0u64);
            let space =
                unsafe { GetDiskFreeSpaceExW(&wide, Some(&mut free), Some(&mut total), None) }
                    .is_ok()
                    .then_some((free, total));
            Drive {
                letter,
                root: PathBuf::from(root),
                label,
                space,
            }
        })
        .collect()
}
