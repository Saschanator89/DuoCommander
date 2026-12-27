# DuoCommander

## [⬇ DuoCommander.exe herunterladen](../../releases/latest/download/DuoCommander.exe)

Zwei-Fenster-Dateimanager für Windows 10 und 11, auf Deutsch. Eine einzige Datei, keine Installation: laden und starten.

Die Datei ist nicht signiert. Windows kann deshalb beim ersten Start warnen.

## Was es kann

- Zwei Seiten nebeneinander mit Tabs
- Kopieren, Verschieben, Umbenennen und Löschen in den Papierkorb
- ZIP-Dateien erstellen, ansehen und entpacken
- Vorschau, Suche und Ordnerabgleich
- Helles und dunkles Design

Die Taste F1 zeigt die Hilfe mit allen Tasten.

## Der Code

Geschrieben in Rust mit egui.

- `core/`: Dateilogik, ohne Oberfläche
- `app/`: die Oberfläche

Selbst bauen, mit installiertem Rust:

```powershell
cargo build --release -p duocommander --features weitergabe
```

Die Exe liegt danach in `target\release\duocommander.exe`. Mit `--features weitergabe` zeigt das Programm keine Knöpfe
für iCloud, so ist auch die Exe zum Herunterladen gebaut. Ohne den Zusatz erscheinen sie, wenn iCloud eingerichtet ist.

Tests:

```powershell
cargo test --workspace
```
