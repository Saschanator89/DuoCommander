//! Cloud-Ordner, die bei Windows angemeldet sind: iCloud, OneDrive, Dropbox
//! und andere. Windows führt darüber selbst Buch.

use crate::delete::Com;
use crate::error::CLOUD_NOT_RUNNING;
use crate::sys;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fs, io};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Storage::CloudFilters::{
    CfGetSyncRootInfoByPath, CF_PROVIDER_STATUS_DISCONNECTED, CF_PROVIDER_STATUS_TERMINATED, CF_SYNC_PROVIDER_STATUS,
    CF_SYNC_ROOT_INFO_PROVIDER, CF_SYNC_ROOT_PROVIDER_INFO,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    RRF_RT_REG_SZ,
};
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, SHLoadIndirectString, AO_NOERRORUI,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cloud {
    pub name: String,
    pub path: PathBuf,
}

const ROOTS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\SyncRootManager";

/// Alle Cloud-Ordner, die es wirklich gibt. Liest keinen Inhalt.
pub fn list() -> Vec<Cloud> {
    let Some(roots) = Key::open(ROOTS) else { return Vec::new() };
    let mut out: Vec<Cloud> = Vec::new();
    for id in roots.names(false) {
        let Some(folders) = Key::open(&format!(r"{ROOTS}\{id}\UserSyncRoots")) else {
            continue;
        };
        let title = read_text(&format!(r"{ROOTS}\{id}"), "DisplayNameResource").and_then(resolve);
        for user in folders.names(true) {
            let Some(path) = read_text(&format!(r"{ROOTS}\{id}\UserSyncRoots"), &user).map(PathBuf::from) else {
                continue;
            };
            // Ordner anderer Benutzer und Reste alter Programme fallen hier heraus.
            if !path.is_absolute() || !fs::metadata(&path).is_ok_and(|m| m.is_dir()) || out.iter().any(|c| c.path == path) {
                continue;
            }
            let name = title
                .clone()
                .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "Cloud".into());
            if cfg!(feature = "weitergabe") && is_icloud(&id, &name, &path) {
                continue;
            }
            out.push(Cloud { name, path });
        }
    }
    out.sort_by_key(|c| c.name.to_lowercase());
    out
}

/// iCloud Drive und iCloud-Fotos, egal wie Windows sie gerade nennt.
fn is_icloud(id: &str, name: &str, path: &Path) -> bool {
    let folder = path.file_name().unwrap_or_default().to_string_lossy();
    [id, name, &folder].iter().any(|t| t.to_lowercase().contains("icloud"))
}

/// So lange darf das Cloud-Programm zum Starten brauchen.
const START_LIMIT: Duration = Duration::from_secs(30);
/// Nach einem Fehlschlag so lange nicht erneut warten, sonst hinge das Kopieren
/// vieler Dateien an jeder einzelnen.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// Vor dem Lesen einer Datei aufrufen. Liegt sie nur in der Cloud und läuft das
/// Cloud-Programm nicht, wird es gestartet, wie es der Explorer auch tut. Sonst
/// könnte niemand die Datei lesen. Kann dauern, nur im Hintergrund aufrufen.
pub fn make_readable(path: &Path, cancelled: &dyn Fn() -> bool) -> io::Result<()> {
    let cloud_only = fs::metadata(sys::long(path)).is_ok_and(|m| sys::is_cloud_only(&m));
    let stopped = || provider_status(path).is_some_and(is_stopped);
    if !cloud_only || !stopped() {
        return Ok(());
    }
    static FAILED: Mutex<Option<Instant>> = Mutex::new(None);
    // Nur einer startet, alle anderen warten hier auf das Ergebnis.
    let mut failed = FAILED.lock().unwrap_or_else(PoisonError::into_inner);
    if !stopped() {
        return Ok(());
    }
    if failed.is_none_or(|at| at.elapsed() > RETRY_AFTER) && start_provider(path) {
        let begin = Instant::now();
        while begin.elapsed() < START_LIMIT {
            if cancelled() {
                return Err(io::Error::from_raw_os_error(1235));
            }
            if !stopped() {
                *failed = None;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    if failed.is_none_or(|at| at.elapsed() > RETRY_AFTER) {
        *failed = Some(Instant::now());
    }
    Err(io::Error::from_raw_os_error(CLOUD_NOT_RUNNING))
}

/// Startet das Programm, das für diesen Cloud-Ordner bei Windows eingetragen ist.
fn start_provider(path: &Path) -> bool {
    let Some(app) = app_id(path) else { return false };
    let _com = Com::init();
    unsafe {
        CoCreateInstance::<_, IApplicationActivationManager>(&ApplicationActivationManager, None, CLSCTX_ALL)
            .and_then(|m| m.ActivateApplication(&HSTRING::from(app), PCWSTR::null(), AO_NOERRORUI))
    }
    .is_ok()
}

fn app_id(path: &Path) -> Option<String> {
    let path = sys::short(path);
    let id = Key::open(ROOTS)?.names(false).into_iter().find(|id| {
        let key = format!(r"{ROOTS}\{id}\UserSyncRoots");
        Key::open(&key).is_some_and(|folders| {
            folders.names(true).iter().any(|user| read_text(&key, user).is_some_and(|root| path.starts_with(root)))
        })
    })?;
    read_text(&format!(r"{ROOTS}\{id}"), "AUMID").filter(|app| !app.is_empty())
}

/// `None` außerhalb von Cloud-Ordnern.
fn provider_status(path: &Path) -> Option<CF_SYNC_PROVIDER_STATUS> {
    let mut info = CF_SYNC_ROOT_PROVIDER_INFO::default();
    let size = size_of_val(&info) as u32;
    let path = sys::hs(&sys::short(path));
    unsafe { CfGetSyncRootInfoByPath(&path, CF_SYNC_ROOT_INFO_PROVIDER, (&raw mut info).cast(), size, None) }.ok()?;
    Some(info.ProviderStatus)
}

fn is_stopped(status: CF_SYNC_PROVIDER_STATUS) -> bool {
    status == CF_PROVIDER_STATUS_DISCONNECTED || status == CF_PROVIDER_STATUS_TERMINATED
}

/// Namen können auf Texte in Programmdateien verweisen (`@{…}`).
fn resolve(text: String) -> Option<String> {
    if !text.starts_with('@') {
        return Some(text).filter(|t| !t.is_empty());
    }
    let mut buffer = [0u16; 512];
    unsafe { SHLoadIndirectString(&HSTRING::from(text), &mut buffer, None) }.ok()?;
    let end = buffer.iter().position(|c| *c == 0)?;
    Some(String::from_utf16_lossy(&buffer[..end])).filter(|t| !t.is_empty())
}

struct Key(HKEY);

impl Key {
    fn open(path: &str) -> Option<Self> {
        let mut key = HKEY::default();
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(path), None, KEY_READ, &mut key) }
            .is_ok()
            .then_some(Self(key))
    }

    /// Namen aller Unterschlüssel oder, mit `values`, aller Werte.
    fn names(&self, values: bool) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0.. {
            let mut buffer = [0u16; 1024];
            let mut len = buffer.len() as u32;
            let name = Some(PWSTR(buffer.as_mut_ptr()));
            let code = unsafe {
                if values {
                    RegEnumValueW(self.0, i, name, &mut len, None, None, None, None)
                } else {
                    RegEnumKeyExW(self.0, i, name, &mut len, None, None, None, None)
                }
            };
            if code.is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&buffer[..len as usize]));
        }
        out
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn read_text(key: &str, value: &str) -> Option<String> {
    let mut buffer = [0u16; 2048];
    let mut size = (buffer.len() * 2) as u32;
    let value = HSTRING::from(value);
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(key),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    }
    .is_ok()
    .then(|| {
        let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Storage::CloudFilters::{CF_PROVIDER_STATUS_IDLE, CF_PROVIDER_STATUS_SYNC_INCREMENTAL};

    #[test]
    fn only_a_stopped_provider_blocks() {
        assert!(is_stopped(CF_PROVIDER_STATUS_TERMINATED) && is_stopped(CF_PROVIDER_STATUS_DISCONNECTED));
        assert!(!is_stopped(CF_PROVIDER_STATUS_IDLE) && !is_stopped(CF_PROVIDER_STATUS_SYNC_INCREMENTAL));
    }

    #[test]
    fn icloud_is_recognised() {
        assert!(is_icloud("x", "iCloud Drive", Path::new(r"C:\a\Drive")));
        assert!(is_icloud("x", "Fotos", Path::new(r"C:\a\iCloud Photos")));
        assert!(is_icloud("AppleInc.iCloud!1", "Fotos", Path::new(r"C:\a\Photos")));
        assert!(!is_icloud("OneDrive!1", "OneDrive", Path::new(r"C:\iCloud\OneDrive")));
        #[cfg(feature = "weitergabe")]
        assert!(list().iter().all(|c| !is_icloud("", &c.name, &c.path)));
    }

    #[test]
    fn local_files_pass() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("bild.jpg");
        fs::write(&file, "x").unwrap();
        assert!(make_readable(&file, &|| false).is_ok());
        assert!(provider_status(&file).is_none() && app_id(&file).is_none());
        let message = crate::error::describe(&io::Error::from_raw_os_error(CLOUD_NOT_RUNNING));
        assert!(message.contains("Cloud-Programm"));
    }

    /// Startet echte Cloud-Programme, fasst aber keine Dateien an. Von Hand:
    /// `cargo test -p duo-core providers_can_be_started -- --ignored`
    #[test]
    #[ignore = "startet die Cloud-Programme dieses Computers"]
    fn providers_can_be_started() {
        for c in list().iter().filter(|c| app_id(&c.path).is_some()) {
            assert!(start_provider(&c.path), "{}", c.name);
            assert!(provider_status(&c.path).is_some(), "{}", c.name);
        }
    }
}