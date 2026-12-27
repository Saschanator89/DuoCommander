//! Computer und Freigaben im Netzwerk. Alles hier kann viele Sekunden dauern
//! und gehört in den Hintergrund.
//!
//! Anmeldedaten fragt Windows in seinem eigenen Fenster ab. DuoCommander
//! bekommt sie nie zu sehen und speichert nichts.

use crate::delete::Com;
use crate::error::{describe, from_win};
use crate::sys;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf, Prefix};
use std::{fs, io};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::NetworkManagement::NetManagement::NetApiBufferFree;
use windows::Win32::NetworkManagement::WNet::{
    WNetAddConnection2W, CONNECT_INTERACTIVE, CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_ANY,
};
use windows::Win32::Storage::FileSystem::{NetShareEnum, SHARE_INFO_1};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_NetworkFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem, KF_FLAG_DEFAULT,
    SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    /// `\\NAME`
    pub path: String,
}

/// Meldet jeden Computer, sobald Windows ihn im Netzwerk gefunden hat.
pub fn servers(found: &mut dyn FnMut(Server)) -> Result<(), String> {
    let _com = Com::init();
    let mut find = || -> windows::core::Result<()> {
        let folder: IShellItem = unsafe { SHGetKnownFolderItem(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None)? };
        let items: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems)? };
        loop {
            let mut item = [None];
            // Das Ende der Liste meldet Windows als Erfolg ohne Eintrag.
            if unsafe { items.Next(&mut item, None) }.is_err() {
                break;
            }
            let [Some(item)] = item else { break };
            let path = display(&item, SIGDN_DESKTOPABSOLUTEPARSING);
            // Router, Drucker und Fernseher stehen hier auch, haben aber keinen Pfad.
            if let Some(path) = path.filter(|p| is_server(p)) {
                let name = display(&item, SIGDN_NORMALDISPLAY).unwrap_or_else(|| path.trim_matches('\\').to_owned());
                found(Server { name, path });
            }
        }
        Ok(())
    };
    find().map_err(|e| describe(&from_win(e)))
}

fn is_server(path: &str) -> bool {
    path.strip_prefix(r"\\").is_some_and(|n| !n.is_empty() && !n.contains('\\'))
}

fn display(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let text = item.GetDisplayName(kind).ok()?;
        let out = text.to_string().ok();
        CoTaskMemFree(Some(text.as_ptr().cast()));
        out
    }
}

/// Warum etwas im Netzwerk nicht ging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub message: String,
    /// Eine Anmeldung könnte helfen.
    pub login: bool,
}

impl Refused {
    fn new(code: u32) -> Self {
        Self {
            message: describe(&io::Error::from_raw_os_error(code as i32)),
            login: matches!(code, 5 | 86 | 1244 | 1312 | 1326 | 1327 | 1331 | 2202),
        }
    }
}

/// Sichtbare Ordner-Freigaben eines Computers. Mit `login` darf Windows nach
/// Benutzername und Passwort fragen.
pub fn shares(server: &str, login: bool) -> Result<Vec<String>, Refused> {
    if login {
        sign_in(&format!(r"{server}\IPC$")).map_err(Refused::new)?;
    }
    // Nur das obere Bit unterscheidet versteckte Freigaben wie C$.
    const KIND: u32 = 0xFF;
    const SPECIAL: u32 = 0x8000_0000;
    let mut buffer: *mut u8 = std::ptr::null_mut();
    let (mut read, mut total) = (0u32, 0u32);
    let code = unsafe { NetShareEnum(&HSTRING::from(server), 1, &mut buffer, u32::MAX, &mut read, &mut total, None) };
    let mut out = Vec::new();
    if !buffer.is_null() {
        if code == 0 {
            // Windows liefert genau `read` Einträge dieses Typs.
            let list = unsafe { std::slice::from_raw_parts(buffer.cast::<SHARE_INFO_1>(), read as usize) };
            for share in list.iter().filter(|s| s.shi1_type.0 & (KIND | SPECIAL) == 0) {
                if let Ok(name) = unsafe { share.shi1_netname.to_string() } {
                    if !name.ends_with('$') {
                        out.push(name);
                    }
                }
            }
        }
        unsafe { NetApiBufferFree(Some(buffer.cast())) };
    }
    if code != 0 {
        return Err(Refused::new(code));
    }
    out.sort_by_key(|n| n.to_lowercase());
    Ok(out)
}

/// Meldet sich bei einer Freigabe an, nur für diese Windows-Sitzung.
fn sign_in(remote: &str) -> Result<(), u32> {
    let mut wide: Vec<u16> = remote.encode_utf16().chain([0]).collect();
    let resource = NETRESOURCEW {
        dwType: RESOURCETYPE_ANY,
        lpRemoteName: PWSTR(wide.as_mut_ptr()),
        ..Default::default()
    };
    let flags = CONNECT_INTERACTIVE | CONNECT_TEMPORARY;
    match unsafe { WNetAddConnection2W(&resource, PCWSTR::null(), PCWSTR::null(), flags) }.0 {
        0 => Ok(()),
        code => Err(code),
    }
}

/// Deutet eine eingetippte Adresse: `\\nas\filme`, `//nas/filme` oder `nas`.
pub fn parse(address: &str) -> Option<String> {
    let clean = address.trim().trim_matches('"').replace('/', "\\");
    let clean = clean.strip_prefix("smb:").unwrap_or(&clean);
    let rest = clean.trim_matches('\\');
    let mut parts = rest.split('\\');
    let valid = |p: &str| !p.is_empty() && !p.contains([':', '*', '?', '"', '<', '>', '|']);
    let server = parts.next().filter(|s| valid(s) && !s.contains(' '))?;
    // „.“ und „?“ wären Windows-Gerätepfade, keine Computer.
    if server == "." || !parts.all(valid) {
        return None;
    }
    Some(format!(r"\\{rest}"))
}

/// Freigabe `\\server\name` am Anfang eines Pfads.
fn share_of(path: &Path) -> Option<String> {
    match path.components().next()? {
        Component::Prefix(p) => match p.kind() {
            Prefix::UNC(s, n) if !s.is_empty() && !n.is_empty() => {
                let text = |t: &OsStr| t.to_string_lossy().into_owned();
                Some(format!(r"\\{}\{}", text(s), text(n)))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Prüft, ob sich ein Netzwerkordner öffnen lässt, und meldet sich bei Bedarf an.
pub fn connect(path: &Path) -> Result<PathBuf, String> {
    let open = || fs::read_dir(sys::long(path)).map(drop);
    let Err(first) = open() else { return Ok(path.to_path_buf()) };
    let refused = Refused::new(first.raw_os_error().unwrap_or(0) as u32);
    let Some(share) = share_of(path).filter(|_| refused.login) else {
        return Err(describe(&first));
    };
    sign_in(&share).map_err(|code| Refused::new(code).message)?;
    open().map(|()| path.to_path_buf()).map_err(|e| describe(&e))
}
