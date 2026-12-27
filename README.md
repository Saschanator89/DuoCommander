# DuoCommander

**Portabler Zwei-Fenster-Dateimanager für Windows 10 und 11.**

DuoCommander zeigt zwei Ordner nebeneinander und macht Kopieren, Verschieben und Aufräumen schnell und übersichtlich. Das Programm ist in Rust geschrieben, besteht aus einer einzigen Datei von rund 7 MB und benötigt keine Installation. Die Oberfläche ist auf Deutsch.

### [⬇ DuoCommander.exe herunterladen](../../releases/latest/download/DuoCommander.exe)

Kein Konto, keine Werbung, keine Telemetrie.

![Hauptfenster mit zwei Ordnern nebeneinander](bilder/haupt.png)

## Bilder

**Helles Design mit Bildvorschau**

![Helles Design mit Vorschau eines Fotos](bilder/vorschau.png)

**Zwei Ordner abgleichen**

![Ordnerabgleich mit Liste der geplanten Aktionen](bilder/abgleich.png)

**Mehrere Dateien umbenennen**

![Mehrfach-Umbenennen mit Vorschau der neuen Namen](bilder/umbenennen.png)

## Funktionen

**Dateien verwalten**
- Zwei Seiten nebeneinander, jeweils mit eigenen Tabs
- Kopieren und Verschieben per Taste oder durch Ziehen mit der Maus auf die andere Seite
- Mehrere Dateien auf einmal umbenennen, mit Vorschau der neuen Namen
- Schnellzugriff auf Laufwerke, Desktop, Downloads, Dokumente und Netzwerk, dazu eigene Favoriten

**Suchen und vergleichen**
- Suche nach Dateinamen und Inhalt
- Zwei Ordner vergleichen und abgleichen, mit Kontrolle jeder Aktion vor dem Start
- Liste durch einfaches Tippen filtern

**Ansehen und packen**
- Vorschau für Bilder, PDF- und Textdateien
- Eingebauter Betrachter mit Text- und Hex-Ansicht
- ZIP-Dateien erstellen, entpacken und wie einen Ordner öffnen

**Bedienung**
- Vollständig mit der Tastatur bedienbar
- Helles und dunkles Design
- Lange Vorgänge laufen im Hintergrund, die Oberfläche bleibt bedienbar

## Sicherheit der Daten

- Gelöschtes landet im Papierkorb. Endgültiges Löschen erfordert `Umschalt+Entf` und eine eigene Bestätigung.
- Kopien entstehen zuerst als temporäre Datei und werden erst nach Erfolg umbenannt.
- Beim Verschieben zwischen Laufwerken wird das Original erst gelöscht, wenn die Kopie vollständig und geprüft ist.
- Beim Entpacken werden Einträge blockiert, die außerhalb des Zielordners landen würden.

## Installation

1. [DuoCommander.exe herunterladen](../../releases/latest/download/DuoCommander.exe)
2. In einen beliebigen Ordner legen und starten

Die Datei ist nicht digital signiert. Windows kann deshalb beim ersten Start eine Warnung anzeigen. Über „Weitere Informationen“ und „Trotzdem ausführen“ lässt sich das Programm starten.

Die Einstellungen liegen in `%APPDATA%\DuoCommander`. Zum Entfernen genügt es, die Exe und diesen Ordner zu löschen.

**Voraussetzungen:** Windows 10 oder 11 (64 Bit) und ein Grafiktreiber mit OpenGL.

## Wichtige Tasten

| Taste | Funktion |
|---|---|
| `F1` | Hilfe mit allen Tasten |
| `F2` | Umbenennen |
| `F3` / `F4` | Ansehen / Bearbeiten |
| `F5` / `F6` | Kopieren / Verschieben |
| `F7` | Neuer Ordner |
| `F8` | In den Papierkorb |
| `Tab` | Seite wechseln |
| `Strg+T` | Neuer Tab |
| `Strg+Q` | Vorschau |
| `Strg+S` | Ordner abgleichen |
| `Alt+F7` | Dateien suchen |
| `Alt+F5` / `Alt+F9` | ZIP erstellen / entpacken |

## Bekannte Einschränkungen

- Vorhandene ZIP-Dateien lassen sich nicht ändern, passwortgeschützte nicht öffnen.
- Beim Ordnerabgleich ersetzte Dateien landen nicht im Papierkorb.
- Dateien lassen sich nicht aus anderen Programmen hinein- oder dorthin hinausziehen.

## Aus dem Quellcode bauen

Benötigt wird eine aktuelle stabile Version von [Rust](https://www.rust-lang.org/tools/install) für Windows (MSVC).

```powershell
cargo build --release -p duocommander --features weitergabe
```

Die fertige Datei liegt danach unter `target\release\duocommander.exe`. Der Zusatz `--features weitergabe` blendet die Schnellzugriffe für iCloud aus und entspricht der Version zum Herunterladen.

Tests ausführen:

```powershell
cargo test --workspace
```

| Ordner | Inhalt |
|---|---|
| `core/` | Dateilogik, unabhängig von der Oberfläche, mit Tests |
| `app/` | Oberfläche auf Basis von [egui](https://github.com/emilk/egui) |

## Fehler melden

Fehler und Vorschläge gern unter [Issues](../../issues) eintragen, am besten mit Windows-Version und den Schritten bis zum Fehler.
