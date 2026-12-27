//! Löschen: in den Papierkorb oder, nur nach ausdrücklicher Bestätigung,
//! endgültig.

use crate::error::{describe, from_win, Problem};
use crate::sys;
use crate::transfer::{Control, Phase, Report};
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};
use std::sync::Arc;
use windows::core::{implement, w, Ref, Result as WinResult, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::Storage::FileSystem::{
    GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
    IShellItem, SHCreateItemFromParsingName, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NO_UI,
    FOF_WANTNUKEWARNING, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};

#[derive(Debug, Default)]
pub struct RecycleReport {
    pub report: Report,
    /// Einträge, die der Papierkorb nicht aufnehmen kann, mit Begründung. Sie
    /// sind noch da; der Benutzer muss entscheiden.
    pub not_recyclable: Vec<Problem>,
}

/// COM für die Dauer eines Threads.
pub struct Com;

impl Com {
    pub fn init() -> Option<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .is_ok()
            .then_some(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// Verschiebt Einträge in den Papierkorb. Löscht nie endgültig: Was nicht in
/// den Papierkorb passt, bleibt liegen und steht in `not_recyclable`.
pub fn recycle(paths: &[PathBuf], ctl: &Control) -> RecycleReport {
    let mut out = RecycleReport::default();
    ctl.items_total.store(paths.len() as u64, Relaxed);
    let _com = Com::init();
    for path in paths {
        if ctl.is_cancelled() {
            out.report.cancelled = true;
            break;
        }
        ctl.set_state(Phase::Working, path);
        if let Err(e) = sys::meta(path) {
            out.report.problems.push(Problem::io(path, &e));
        } else if let Err(reason) = can_recycle(path, ctl) {
            if ctl.is_cancelled() {
                out.report.cancelled = true;
                break;
            }
            out.not_recyclable.push(Problem::new(path, reason));
        } else {
            match recycle_one(path) {
                Ok(true) => out.report.done += 1,
                Ok(false) => out.not_recyclable.push(Problem::new(
                    path,
                    "Windows würde diesen Eintrag endgültig löschen.",
                )),
                Err(message) => out.report.problems.push(Problem::new(path, message)),
            }
        }
        ctl.items_done.fetch_add(1, Relaxed);
    }
    out
}

/// Prüft vorab, ob der Papierkorb zuständig ist.
fn can_recycle(path: &Path, ctl: &Control) -> Result<(), String> {
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    // Die Shell würde bei solchen Namen einen anderen Eintrag treffen.
    if matches!(units.last(), Some(&c) if c == u16::from(b'.') || c == u16::from(b' ')) {
        return Err("Der Name endet mit Punkt oder Leerzeichen, das kann der Papierkorb nicht.".into());
    }
    if units.len() >= 260 {
        return Err("Der Pfad ist zu lang für den Papierkorb.".into());
    }

    let parent = path
        .parent()
        .ok_or("Ein Laufwerk lässt sich nicht löschen.")?;
    let mut root = [0u16; 512];
    unsafe { GetVolumePathNameW(&sys::hs(parent), &mut root) }
        .map_err(|e| describe(&from_win(e)))?;
    let root = PCWSTR(root.as_ptr());
    let kind = unsafe { GetDriveTypeW(root) };
    if kind != DRIVE_FIXED && kind != DRIVE_REMOVABLE {
        return Err("Auf diesem Laufwerk gibt es keinen Papierkorb (z. B. Netzlaufwerk).".into());
    }

    // Einstellungen des Papierkorbs für dieses Laufwerk.
    let mut volume = [0u16; 64];
    if unsafe { GetVolumeNameForVolumeMountPointW(root, &mut volume) }.is_ok() {
        let name = String::from_utf16_lossy(&volume);
        if let Some(guid) = name.find('{').and_then(|a| {
            let b = name[a..].find('}')?;
            Some(&name[a..=a + b])
        }) {
            let key = HSTRING::from(format!(
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}"
            ));
            if read_dword(&key, w!("NukeOnDelete")) == Some(1) {
                return Err("Der Papierkorb ist für dieses Laufwerk abgeschaltet.".into());
            }
            if let Some(mb) = read_dword(&key, w!("MaxCapacity")) {
                let limit = u64::from(mb) << 20;
                if exceeds(path, limit, &mut 0, ctl) {
                    return Err("Der Eintrag ist zu groß für den Papierkorb.".into());
                }
            }
        }
    }
    Ok(())
}

fn read_dword(key: &HSTRING, value: PCWSTR) -> Option<u32> {
    let mut data = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut data).cast()),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(data)
}

fn exceeds(path: &Path, limit: u64, sum: &mut u64, ctl: &Control) -> bool {
    if ctl.is_cancelled() {
        return true;
    }
    let Ok(meta) = sys::meta(path) else {
        return false;
    };
    if meta.is_dir() && !sys::is_link(&meta) {
        if let Ok(children) = fs::read_dir(sys::long(path)) {
            for child in children.flatten() {
                let over = match child.metadata() {
                    Ok(m) if m.is_dir() => {
                        exceeds(&path.join(child.file_name()), limit, sum, ctl)
                    }
                    Ok(m) => {
                        *sum += m.len();
                        *sum > limit
                    }
                    Err(_) => false,
                };
                if over {
                    return true;
                }
            }
        }
    } else {
        *sum += meta.len();
    }
    *sum > limit
}

/// `Ok(false)`: Windows wollte endgültig löschen und wurde daran gehindert.
fn recycle_one(path: &Path) -> Result<bool, String> {
    let refused = Arc::new(AtomicBool::new(false));
    let failure = Arc::new(AtomicI32::new(0));
    let result: WinResult<bool> = (|| unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(FOF_NO_UI | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING)?;
        let item: IShellItem = SHCreateItemFromParsingName(&sys::hs(path), None)?;
        let sink: IFileOperationProgressSink = RecycleOnly {
            refused: refused.clone(),
            failure: failure.clone(),
        }
        .into();
        op.DeleteItem(&item, &sink)?;
        op.PerformOperations()?;
        Ok(op.GetAnyOperationsAborted()?.as_bool())
    })();

    if refused.load(Relaxed) {
        return Ok(false);
    }
    if failure.load(Relaxed) < 0 {
        let error = windows::core::Error::from_hresult(HRESULT(failure.load(Relaxed)));
        return Err(shell_message(error));
    }
    match result {
        Err(e) => Err(shell_message(e)),
        Ok(aborted) => match sys::exists(path) {
            Ok(false) => Ok(true),
            _ if aborted => Err("Windows hat das Löschen abgebrochen.".into()),
            _ => Err("Der Eintrag ist noch vorhanden. Vielleicht wird er gerade benutzt.".into()),
        },
    }
}

fn shell_message(error: windows::core::Error) -> String {
    // COPYENGINE_E_*: eigene Fehlercodes der Shell ohne Win32-Entsprechung.
    match error.code().0 as u32 {
        0x8027_0021 | 0x8027_0022 => "Zugriff verweigert. Dir fehlen die nötigen Rechte.".into(),
        0x8027_0024..=0x8027_0027 => {
            "Der Eintrag ist gerade in einem anderen Programm geöffnet.".into()
        }
        _ => describe(&from_win(error)),
    }
}

/// Lässt nur echte Papierkorb-Vorgänge zu.
#[implement(IFileOperationProgressSink)]
struct RecycleOnly {
    refused: Arc<AtomicBool>,
    failure: Arc<AtomicI32>,
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for RecycleOnly_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> WinResult<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.refused.store(true, Relaxed);
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        result: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        if result.is_err() {
            self.failure.store(result.0, Relaxed);
        }
        Ok(())
    }
    fn StartOperations(&self) -> WinResult<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> WinResult<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> WinResult<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> WinResult<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> WinResult<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> WinResult<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> WinResult<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> WinResult<()> {
        Ok(())
    }
}

/// Löscht endgültig. Links werden entfernt, ihr Ziel bleibt unberührt.
pub fn delete_forever(paths: &[PathBuf], ctl: &Control) -> Report {
    let mut report = Report::default();
    for path in paths {
        if path.parent().is_none() {
            report
                .problems
                .push(Problem::new(path, "Ein Laufwerk lässt sich nicht löschen."));
            continue;
        }
        remove_tree(path, ctl, &mut report);
        if ctl.is_cancelled() {
            report.cancelled = true;
            break;
        }
    }
    report
}

/// Liefert `true`, wenn der Eintrag vollständig weg ist.
fn remove_tree(path: &Path, ctl: &Control, report: &mut Report) -> bool {
    if ctl.is_cancelled() {
        return false;
    }
    ctl.set_state(Phase::Working, path);
    let meta = match sys::meta(path) {
        Ok(m) => m,
        Err(e) => {
            report.problems.push(Problem::io(path, &e));
            return false;
        }
    };
    if meta.is_dir() && !sys::is_link(&meta) {
        let children = fs::read_dir(sys::long(path))
            .and_then(|d| d.map(|c| c.map(|c| c.file_name())).collect::<std::io::Result<Vec<_>>>());
        match children {
            Ok(children) => {
                let mut all = true;
                for name in children {
                    all &= remove_tree(&path.join(name), ctl, report);
                }
                // Reste sind bereits gemeldet; der Ordner muss dann bleiben.
                if !all {
                    return false;
                }
            }
            Err(e) => {
                report.problems.push(Problem::io(path, &e));
                return false;
            }
        }
    }
    match sys::remove_entry(path, &meta) {
        Ok(()) => {
            report.done += 1;
            ctl.items_done.fetch_add(1, Relaxed);
            true
        }
        Err(e) => {
            report.problems.push(Problem::io(path, &e));
            false
        }
    }
}
