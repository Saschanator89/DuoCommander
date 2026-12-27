//! Übersetzt Windows-Fehler in verständliche deutsche Meldungen.

use std::io;
use std::path::PathBuf;

/// Ein Problem mit genau einem Eintrag.
#[derive(Debug, Clone)]
pub struct Problem {
    pub path: PathBuf,
    pub message: String,
}

impl Problem {
    pub fn new(path: impl Into<PathBuf>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }

    pub fn io(path: impl Into<PathBuf>, error: &io::Error) -> Self {
        Self::new(path, describe(error))
    }
}

/// ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING
pub const CLOUD_NOT_RUNNING: i32 = 362;

pub fn describe(error: &io::Error) -> String {
    let text = match error.raw_os_error() {
        // Eigene Meldungen sind bereits verständlich.
        None => return error.to_string(),
        Some(2 | 3) => "Nicht gefunden. Der Eintrag wurde inzwischen gelöscht oder verschoben.",
        Some(5) => "Zugriff verweigert. Dir fehlen die nötigen Rechte.",
        Some(17) => "Quelle und Ziel liegen auf verschiedenen Laufwerken.",
        Some(19) => "Der Datenträger ist schreibgeschützt.",
        Some(21) => "Das Laufwerk ist nicht bereit.",
        Some(32 | 33) => "Die Datei ist gerade in einem anderen Programm geöffnet.",
        Some(39 | 112) => "Auf dem Ziellaufwerk ist nicht genug Platz.",
        Some(51 | 53 | 55 | 59 | 64 | 67 | 121 | 1231) => {
            "Das Netzlaufwerk ist nicht erreichbar."
        }
        Some(80 | 183) => "Ein Eintrag mit diesem Namen existiert bereits.",
        Some(111 | 206) => "Der Pfad ist zu lang.",
        Some(123 | 161) => "Der Name oder Pfad ist ungültig.",
        Some(145) => "Der Ordner ist nicht leer.",
        Some(223) => "Die Datei ist zu groß für das Dateisystem des Ziellaufwerks.",
        Some(225 | 226) => "Windows hat die Datei wegen eines Virenfunds blockiert.",
        Some(267) => "Das ist kein Ordner.",
        Some(CLOUD_NOT_RUNNING) => {
            "Die Datei liegt nur in der Cloud, und das Cloud-Programm (z. B. iCloud oder OneDrive) läuft nicht. Starte es und versuch es dann noch einmal."
        }
        Some(1155) => "Für diesen Dateityp ist kein Programm festgelegt.",
        Some(1223 | 1235) => "Abgebrochen.",
        Some(1219) => {
            "Mit diesem Computer besteht schon eine Verbindung unter einem anderen Benutzernamen."
        }
        Some(1272) => {
            "Windows blockiert Freigaben, die kein Passwort verlangen. Richte auf dem Gerät einen Benutzer mit Passwort ein."
        }
        Some(86 | 1326 | 1327 | 1331) => "Die Anmeldung wurde abgelehnt. Benutzername oder Passwort stimmen nicht.",
        Some(1314) => {
            "Windows erlaubt das Anlegen symbolischer Links nur mit Adminrechten oder im Entwicklermodus."
        }
        _ => return format!("Windows meldet: {error}"),
    };
    text.to_owned()
}

/// Macht aus einem Fehler des `windows`-Crates einen `io::Error` mit dem
/// ursprünglichen Win32-Code, damit `describe` ihn erkennt.
pub fn from_win(error: windows::core::Error) -> io::Error {
    let code = error.code().0 as u32;
    if code & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        io::Error::from_raw_os_error(code as i32)
    }
}

pub fn is_disk_full(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(39 | 112))
}
