//! Dünne Schicht über die Windows-Aufrufe, die `std` nicht anbietet.

use crate::error::from_win;
use std::ffi::{c_void, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use windows::core::HSTRING;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, MoveFileExW, SetFileAttributesW, BY_HANDLE_FILE_INFORMATION,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows::Win32::System::Ioctl::{FSCTL_GET_REPARSE_POINT, FSCTL_SET_REPARSE_POINT};
use windows::Win32::System::IO::DeviceIoControl;

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;

/// Erweiterte Schreibweise (`\\?\`) eines absoluten Pfads. Damit entfällt die
/// 260-Zeichen-Grenze, und Namen mit Punkt oder Leerzeichen am Ende bleiben
/// unverändert.
pub fn long(path: &Path) -> PathBuf {
    let raw: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|c| if c == u16::from(b'/') { u16::from(b'\\') } else { c })
        .collect();
    let starts = |s: &str| raw.starts_with(&s.encode_utf16().collect::<Vec<_>>());
    if starts(r"\\?\") || starts(r"\\.\") {
        return path.to_path_buf();
    }
    let (prefix, rest) = if starts(r"\\") {
        (r"\\?\UNC\", &raw[2..])
    } else if raw.len() >= 3 && raw[1] == u16::from(b':') && raw[2] == u16::from(b'\\') {
        (r"\\?\", &raw[..])
    } else {
        return match std::path::absolute(path) {
            Ok(abs) if abs != path => long(&abs),
            _ => path.to_path_buf(),
        };
    };
    let mut wide: Vec<u16> = prefix.encode_utf16().collect();
    wide.extend_from_slice(rest);
    PathBuf::from(OsString::from_wide(&wide))
}

/// Gegenstück zu [`long`], für Anzeige und Shell-Aufrufe.
pub fn short(path: &Path) -> PathBuf {
    let text = path.as_os_str().encode_wide().collect::<Vec<_>>();
    let strip = |prefix: &str, with: &str| {
        let p: Vec<u16> = prefix.encode_utf16().collect();
        text.strip_prefix(p.as_slice()).map(|rest| {
            let mut out: Vec<u16> = with.encode_utf16().collect();
            out.extend_from_slice(rest);
            PathBuf::from(OsString::from_wide(&out))
        })
    };
    strip(r"\\?\UNC\", r"\\")
        .or_else(|| strip(r"\\?\", ""))
        .unwrap_or_else(|| path.to_path_buf())
}

pub fn hs(path: &Path) -> HSTRING {
    HSTRING::from(path.as_os_str())
}

/// Metadaten des Eintrags selbst; Links werden nicht verfolgt.
pub fn meta(path: &Path) -> io::Result<Metadata> {
    fs::symlink_metadata(long(path))
}

pub fn exists(path: &Path) -> io::Result<bool> {
    match meta(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Symbolischer Link oder Junction.
pub fn is_link(meta: &Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Liegt der Inhalt nur in der Cloud (z. B. OneDrive)? Lesen würde ihn erst
/// herunterladen.
pub fn is_cloud_only(meta: &Metadata) -> bool {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    meta.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

/// Belegt der Eintrag einen Ordnerplatz? Gilt auch für Ordner-Links.
pub fn is_dir_like(meta: &Metadata) -> bool {
    meta.is_dir() || meta.file_type().is_symlink_dir()
}

/// Eindeutige Kennung einer Datei oder eines Ordners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    pub volume: u32,
    pub index: u64,
}

pub fn identity(path: &Path) -> io::Result<Identity> {
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(long(path))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(from_win)?;
    Ok(Identity {
        volume: info.dwVolumeSerialNumber,
        index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    })
}

/// Nächster Ordner auf dem Weg nach oben, den es wirklich gibt.
pub fn nearest_existing(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .find(|p| fs::metadata(long(p)).is_ok_and(|m| m.is_dir()))
        .map(Path::to_path_buf)
}

/// Liegt `inner` in `outer` oder ist es derselbe Ordner? Vergleicht echte
/// Ordner-Kennungen, damit Umwege über Junctions, SUBST-Laufwerke oder andere
/// Groß-/Kleinschreibung auffallen. `inner` muss noch nicht existieren.
pub fn is_same_or_inside(inner: &Path, outer: &Path) -> io::Result<bool> {
    let outer_id = identity(outer)?;
    let Some(start) = nearest_existing(inner) else {
        return Ok(false);
    };
    let real = fs::canonicalize(long(&start)).unwrap_or(start);
    Ok(real
        .ancestors()
        .any(|p| identity(p).is_ok_and(|id| id == outer_id)))
}

pub fn set_attributes(path: &Path, attributes: u32) -> io::Result<()> {
    // Nur die Bits, die SetFileAttributes überhaupt setzen darf.
    const SETTABLE: u32 = 0x1 | 0x2 | 0x4 | 0x20 | 0x100 | 0x1000 | 0x2000;
    let value = match attributes & SETTABLE {
        0 => 0x80,
        v => v,
    };
    unsafe { SetFileAttributesW(&hs(&long(path)), FILE_FLAGS_AND_ATTRIBUTES(value)) }
        .map_err(from_win)
}

pub fn clear_readonly(path: &Path, meta: &Metadata) -> io::Result<()> {
    let attributes = meta.file_attributes();
    if attributes & ATTR_READONLY != 0 {
        set_attributes(path, attributes & !ATTR_READONLY)?;
    }
    Ok(())
}

/// Umbenennen innerhalb eines Laufwerks. Ohne `replace` schlägt der Aufruf
/// fehl, wenn das Ziel existiert. Es wird nie heimlich kopiert.
pub fn rename(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    let mut flags = MOVEFILE_WRITE_THROUGH;
    if replace {
        flags |= MOVEFILE_REPLACE_EXISTING;
    }
    let go = || {
        unsafe { MoveFileExW(&hs(&long(from)), &hs(&long(to)), flags) }.map_err(from_win)
    };
    match go() {
        // Ein schreibgeschütztes Ziel lässt sich nicht ersetzen. Das Ersetzen
        // ist hier bereits bestätigt, also Schutz kurz aufheben.
        Err(e) if replace && e.raw_os_error() == Some(5) => {
            let target = meta(to)?;
            if target.file_attributes() & ATTR_READONLY == 0 {
                return Err(e);
            }
            clear_readonly(to, &target)?;
            go().inspect_err(|_| {
                let _ = set_attributes(to, target.file_attributes());
            })
        }
        other => other,
    }
}

/// Legt an `to` denselben Link an wie an `from`. Das Ziel des Links wird
/// weder gelesen noch verändert.
pub fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    const TAG_SYMLINK: u32 = 0xA000_000C;
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(long(from))?;
    // u32-Puffer, damit die Ausrichtung stimmt; 16 KB ist das Maximum.
    let mut buffer = vec![0u32; 4096];
    let mut size = 0u32;
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            FSCTL_GET_REPARSE_POINT,
            None,
            0,
            Some(buffer.as_mut_ptr().cast::<c_void>()),
            (buffer.len() * 4) as u32,
            Some(&mut size),
            None,
        )
    }
    .map_err(from_win)?;

    if buffer[0] == TAG_SYMLINK {
        let target = fs::read_link(long(from))?;
        return if is_dir_like(&meta(from)?) {
            std::os::windows::fs::symlink_dir(target, long(to))
        } else {
            std::os::windows::fs::symlink_file(target, long(to))
        };
    }

    // Junctions brauchen keine Sonderrechte.
    fs::create_dir(long(to))?;
    let result = (|| {
        let dir = OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(long(to))?;
        unsafe {
            DeviceIoControl(
                HANDLE(dir.as_raw_handle()),
                FSCTL_SET_REPARSE_POINT,
                Some(buffer.as_ptr().cast::<c_void>()),
                size,
                None,
                0,
                None,
                None,
            )
        }
        .map_err(from_win)
    })();
    if result.is_err() {
        let _ = fs::remove_dir(long(to));
    }
    result
}

/// Entfernt einen Link oder Ordner/Datei-Eintrag, ohne Links zu folgen.
/// Ordner müssen leer sein.
pub fn remove_entry(path: &Path, meta: &Metadata) -> io::Result<()> {
    clear_readonly(path, meta)?;
    let result = if is_dir_like(meta) {
        fs::remove_dir(long(path))
    } else {
        fs::remove_file(long(path))
    };
    if result.is_err() && meta.file_attributes() & ATTR_READONLY != 0 {
        let _ = set_attributes(path, meta.file_attributes());
    }
    result
}

pub fn open_dir_for_times(path: &Path) -> io::Result<File> {
    const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
    OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(long(path))
}

/// `C:\` oder `\\server\freigabe\` zu einem Pfad.
pub fn root_of(path: &Path) -> Option<PathBuf> {
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                Some(PathBuf::from(format!("{}:\\", char::from(d).to_ascii_uppercase())))
            }
            Prefix::UNC(s, r) | Prefix::VerbatimUNC(s, r) => {
                let mut out = OsString::from(r"\\");
                out.push(s);
                out.push(r"\");
                out.push(r);
                out.push(r"\");
                Some(PathBuf::from(out))
            }
            _ => None,
        },
        _ => None,
    }
}
