//! Desktop, Downloads und Dokumente des Benutzers.

use std::path::PathBuf;
use windows::core::GUID;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub name: &'static str,
    pub path: PathBuf,
}

/// Fragt Windows, denn die Ordner können verschoben sein, zum Beispiel auf ein
/// anderes Laufwerk oder in eine Cloud. Fehlende fallen weg.
pub fn list() -> Vec<Folder> {
    [
        ("Desktop", FOLDERID_Desktop),
        ("Downloads", FOLDERID_Downloads),
        ("Dokumente", FOLDERID_Documents),
    ]
    .into_iter()
    .filter_map(|(name, id)| Some(Folder { name, path: locate(&id).filter(|p| p.is_dir())? }))
    .collect()
}

fn locate(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0.cast()));
        path
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn folders_exist_and_have_an_icon() {
        for f in super::list() {
            assert!(f.path.is_absolute() && f.path.is_dir(), "{}", f.name);
            assert!(crate::thumbnail::place_icon(&f.path).is_some(), "{}", f.name);
        }
        assert!(crate::thumbnail::network_icon().is_some());
    }
}
