//! Dateien mit dem Standardprogramm oder dem Editor öffnen.

use crate::clouds;
use crate::delete::Com;
use crate::error::describe;
use crate::sys;
use std::io;
use std::path::Path;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::UI::Shell::{
    ILCreateFromPathW, ILFree, SHObjectProperties, SHOpenFolderAndSelectItems, ShellExecuteW,
    SHOP_FILEPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, SW_SHOWNORMAL};

/// Öffnet eine Datei wie ein Doppelklick im Explorer. Kann dauern, daher nur
/// im Hintergrund aufrufen.
pub fn with_default(path: &Path) -> Result<(), String> {
    clouds::make_readable(path, &|| false).map_err(|e| describe(&e))?;
    let _com = Com::init();
    let path = sys::short(path);
    let dir = path.parent().unwrap_or(&path).to_path_buf();
    let launch = |verb: PCWSTR| {
        let code = unsafe {
            ShellExecuteW(None, verb, &sys::hs(&path), PCWSTR::null(), &sys::hs(&dir), SW_SHOWNORMAL)
        }
        .0 as isize;
        // Werte bis 32 sind Fehlercodes.
        (code > 32).then_some(()).ok_or(code as i32)
    };
    let result = match launch(PCWSTR::null()) {
        // 31: kein Programm zugeordnet, also Windows auswählen lassen.
        Err(31) => launch(w!("openas")),
        other => other,
    };
    result.map_err(|code| match code {
        31 => "Für diesen Dateityp ist kein Programm festgelegt.".to_owned(),
        26 => describe(&io::Error::from_raw_os_error(32)),
        // Beim Ablehnen der Adminabfrage meldet Windows ebenfalls 5.
        c => describe(&io::Error::from_raw_os_error(c)),
    })
}

pub fn with_editor(editor: &str, path: &Path) -> Result<(), String> {
    clouds::make_readable(path, &|| false).map_err(|e| describe(&e))?;
    let editor = editor.trim().trim_matches('"');
    let editor = if editor.is_empty() { "notepad.exe" } else { editor };
    std::process::Command::new(editor)
        .arg(sys::short(path))
        .spawn()
        .map(drop)
        .map_err(|e| format!("Der Editor „{editor}“ ließ sich nicht starten. {}", describe(&e)))
}

/// Letzte Rettung, falls das Fenster gar nicht erst aufgeht.
pub fn error_box(text: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("DuoCommander"), MB_ICONERROR) };
}

/// Fragt, mit welchem Programm die Datei geöffnet werden soll.
pub fn choose_program(path: &Path) -> Result<(), String> {
    clouds::make_readable(path, &|| false).map_err(|e| describe(&e))?;
    let _com = Com::init();
    let path = sys::short(path);
    let code = unsafe {
        ShellExecuteW(None, w!("openas"), &sys::hs(&path), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
    }
    .0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(describe(&io::Error::from_raw_os_error(code as i32)))
    }
}

/// Zeigt den Eintrag ausgewählt im Windows-Explorer.
pub fn show_in_explorer(path: &Path) -> Result<(), String> {
    let _com = Com::init();
    let item = unsafe { ILCreateFromPathW(&sys::hs(&sys::short(path))) };
    if item.is_null() {
        return Err("Der Explorer findet diesen Eintrag nicht. Vielleicht ist der Pfad zu lang.".into());
    }
    let result = unsafe { SHOpenFolderAndSelectItems(item, None, 0) };
    unsafe { ILFree(Some(item)) };
    result.map_err(|e| describe(&crate::error::from_win(e)))
}

/// Öffnet das Eigenschaften-Fenster von Windows.
pub fn properties(path: &Path) -> Result<(), String> {
    let _com = Com::init();
    let path = sys::hs(&sys::short(path));
    let ok = unsafe { SHObjectProperties(None, SHOP_FILEPATH, &path, PCWSTR::null()) };
    if ok.as_bool() {
        Ok(())
    } else {
        Err("Windows kann die Eigenschaften nicht anzeigen.".into())
    }
}