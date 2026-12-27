//! ZIP-Dateien: wie Ordner auflisten, entpacken und neu erstellen.
//!
//! Ein Pfad wie `C:\a.zip\bilder\x.png` meint einen Eintrag im ZIP. Vorhandene
//! ZIPs werden nie verändert.
//!
//! Namen aus einem ZIP gelten als feindlich: Jeder Teil muss ein gültiger
//! Windows-Name sein. `..`, absolute Pfade, Laufwerke und Datenströme fallen
//! damit heraus, bevor irgendein Pfad gebildet wird (Zip Slip).

use crate::error::{describe, is_disk_full, Problem};
use crate::listing::Entry;
use crate::transfer::{already_exists, Answer, Ask, Choice, Conflict, Control, Phase, Report, Side, TempFile};
use crate::{clouds, format, names, sys};
// Nur eingebunden, um die reine Rust-Variante der Kompression zu wählen.
use flate2 as _;
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const BLOCK: usize = 1 << 17;

pub fn is_zip_name(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// Zerlegt einen Pfad in ZIP-Datei und Pfad darin. `None`, wenn er nicht in
/// ein ZIP führt.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    // Ohne passenden Namen gar nicht erst auf die Platte zugreifen.
    if !path.ancestors().any(is_zip_name) {
        return None;
    }
    for candidate in path.ancestors() {
        let Ok(meta) = fs::metadata(sys::long(candidate)) else {
            continue;
        };
        if !meta.is_file() || !is_zip_name(candidate) {
            return None;
        }
        let inner: Vec<String> = path
            .strip_prefix(candidate)
            .ok()?
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        return Some((candidate.to_path_buf(), inner.join("/")));
    }
    None
}

fn zip_error(e: ZipError) -> io::Error {
    let text = match e {
        ZipError::Io(e) => return e,
        ZipError::InvalidArchive(_) => "Das ist keine gültige ZIP-Datei, oder sie ist beschädigt.",
        ZipError::InvalidPassword => "Der Eintrag ist mit einem Passwort geschützt. Das unterstützt DuoCommander nicht.",
        ZipError::CompressionMethodNotSupported(_) | ZipError::UnsupportedArchive(_) => {
            "Diese Art der Kompression oder Verschlüsselung unterstützt DuoCommander nicht."
        }
        ZipError::FileNotFound => "Der Eintrag ist nicht mehr im ZIP.",
        e => return io::Error::other(format!("Die ZIP-Datei lässt sich nicht verarbeiten: {e}")),
    };
    io::Error::other(text)
}

struct Item {
    index: usize,
    parts: Vec<String>,
    dir: bool,
    link: bool,
    encrypted: bool,
    size: u64,
    modified: Option<SystemTime>,
}

struct Opened {
    zip: ZipArchive<BufReader<File>>,
    items: Vec<Item>,
    /// Namen, die nicht entpackt werden dürfen.
    blocked: Vec<String>,
}

/// Teile eines Namens, sofern alle ungefährlich sind.
fn safe_parts(raw: &str) -> Option<Vec<String>> {
    let raw = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for part in raw.strip_suffix('/').unwrap_or(&raw).split('/') {
        if part == "." {
            continue;
        }
        names::validate(part).ok()?;
        parts.push(part.to_owned());
    }
    (!parts.is_empty()).then_some(parts)
}

fn open(path: &Path) -> io::Result<Opened> {
    clouds::make_readable(path, &|| false)?;
    let file = File::open(sys::long(path))?;
    let mut zip = ZipArchive::new(BufReader::new(file)).map_err(zip_error)?;
    let (mut items, mut blocked) = (Vec::new(), Vec::new());
    for index in 0..zip.len() {
        let entry = zip.by_index_raw(index).map_err(zip_error)?;
        let name = match entry.name() {
            Ok(n) => n.into_owned(),
            Err(_) => String::from_utf8_lossy(entry.name_raw()).into_owned(),
        };
        if name == "./" {
            continue;
        }
        let Some(parts) = safe_parts(&name) else {
            blocked.push(name);
            continue;
        };
        items.push(Item {
            index,
            parts,
            dir: entry.is_dir() || name.ends_with('\\'),
            link: entry.is_symlink(),
            encrypted: entry.encrypted(),
            size: entry.size(),
            modified: entry.last_modified().and_then(|t| {
                format::from_local([
                    t.year(),
                    t.month().into(),
                    t.day().into(),
                    t.hour().into(),
                    t.minute().into(),
                    t.second().into(),
                ])
            }),
        });
    }
    Ok(Opened { zip, items, blocked })
}

fn inner_parts(inner: &str) -> Vec<String> {
    inner.split('/').filter(|p| !p.is_empty()).map(str::to_owned).collect()
}

fn inside(parts: &[String], base: &[String]) -> bool {
    parts.len() >= base.len() && parts.iter().zip(base).all(|(a, b)| a.to_lowercase() == b.to_lowercase())
}

/// Inhalt eines Ordners im ZIP. `inner` ist leer für die oberste Ebene.
pub fn list(zip: &Path, inner: &str) -> Result<Vec<Entry>, String> {
    let opened = open(zip).map_err(|e| describe(&e))?;
    let base = inner_parts(inner);
    let mut found = base.is_empty();
    let mut out: BTreeMap<String, Entry> = BTreeMap::new();
    for item in opened.items.iter().filter(|i| inside(&i.parts, &base)) {
        let Some(name) = item.parts.get(base.len()) else {
            found |= item.dir;
            continue;
        };
        found = true;
        let direct = item.parts.len() == base.len() + 1;
        let is_dir = item.dir || !direct;
        let entry = Entry::new(
            OsString::from(name),
            is_dir,
            item.link,
            false,
            if is_dir { 0 } else { item.size },
            item.modified.filter(|_| direct),
        );
        // Der eigene Eintrag eines Ordners kennt das Datum, sein Inhalt nicht.
        let key = name.to_lowercase();
        if direct || !out.contains_key(&key) {
            out.insert(key, entry);
        }
    }
    if found {
        Ok(out.into_values().collect())
    } else {
        Err("Diesen Ordner gibt es im ZIP nicht.".into())
    }
}

/// Liest den Anfang einer Datei, auch wenn sie in einem ZIP steckt. Liefert
/// außerdem die ganze Größe.
pub fn read_start(path: &Path, limit: u64) -> io::Result<(Vec<u8>, u64)> {
    let mut bytes = Vec::new();
    match File::open(sys::long(path)) {
        Ok(file) => {
            let size = file.metadata()?.len();
            file.take(limit).read_to_end(&mut bytes)?;
            Ok((bytes, size))
        }
        Err(e) => {
            let Some((zip, inner)) = split(path) else { return Err(e) };
            let mut opened = open(&zip)?;
            let wanted = inner_parts(&inner);
            let item = opened
                .items
                .iter()
                .find(|i| !i.dir && i.parts.len() == wanted.len() && inside(&i.parts, &wanted))
                .ok_or(e)?;
            check_readable(item)?;
            let (index, size) = (item.index, item.size);
            let entry = opened.zip.by_index(index).map_err(zip_error)?;
            entry.take(limit).read_to_end(&mut bytes)?;
            Ok((bytes, size))
        }
    }
}

fn check_readable(item: &Item) -> io::Result<()> {
    if item.link {
        return Err(io::Error::other("Links aus ZIP-Dateien werden aus Sicherheitsgründen nicht entpackt."));
    }
    if item.encrypted {
        return Err(zip_error(ZipError::InvalidPassword));
    }
    Ok(())
}

// ---- Entpacken ----

#[derive(Debug, Clone)]
pub struct Extract {
    pub zip: PathBuf,
    /// Ordner im ZIP, relativ zu dem entpackt wird.
    pub base: String,
    /// Namen direkt in `base`; leer bedeutet alles.
    pub names: Vec<String>,
    pub dest: PathBuf,
}

enum Stop {
    Cancelled,
    Fatal(Problem),
}

pub fn extract(request: &Extract, ctl: &Control, ask: &mut Ask<'_>) -> Report {
    let mut job = Extraction {
        ctl,
        ask,
        file_policy: None,
        clash_policy: None,
        ready: HashSet::new(),
        report: Report::default(),
    };
    match job.run(request) {
        Ok(()) => {}
        Err(Stop::Cancelled) => job.report.cancelled = true,
        Err(Stop::Fatal(p)) => job.report.problems.push(p),
    }
    job.report
}

struct Extraction<'a, 'b> {
    ctl: &'a Control,
    ask: &'a mut Ask<'b>,
    file_policy: Option<Choice>,
    clash_policy: Option<Choice>,
    /// Ordner, die sicher echte Ordner sind.
    ready: HashSet<PathBuf>,
    report: Report,
}

impl Extraction<'_, '_> {
    fn run(&mut self, r: &Extract) -> Result<(), Stop> {
        let fatal = |path: &Path, e: &io::Error| Stop::Fatal(Problem::io(path, e));
        self.ctl.set_state(Phase::Counting, &r.zip);
        if split(&r.dest).is_some() {
            return Err(Stop::Fatal(Problem::new(&r.dest, INTO_ZIP)));
        }
        let opened = open(&r.zip).map_err(|e| fatal(&r.zip, &e))?;
        let mut zip = opened.zip;
        let base = inner_parts(&r.base);
        let items: Vec<Item> = opened
            .items
            .into_iter()
            .filter(|i| {
                inside(&i.parts, &base)
                    && i.parts
                        .get(base.len())
                        .is_some_and(|n| r.names.is_empty() || r.names.contains(n))
            })
            .collect();
        if base.is_empty() && r.names.is_empty() {
            for name in opened.blocked {
                self.report.problems.push(Problem::new(
                    &r.zip,
                    format!("Blockiert: „{name}“. Der Name ist unter Windows ungültig oder führt aus dem Zielordner heraus."),
                ));
            }
        }
        self.ctl.items_total.store(items.len() as u64, Relaxed);
        self.ctl.bytes_total.store(items.iter().map(|i| i.size).fold(0, u64::saturating_add), Relaxed);

        fs::create_dir_all(sys::long(&r.dest)).map_err(|e| fatal(&r.dest, &e))?;
        // Aus dem Internet geladene ZIPs tragen eine Markierung. Sie geht auf
        // den Inhalt über, damit Windows vor Programmen daraus warnen kann.
        let zone = fs::read(sys::long(&with_stream(&r.zip))).ok();
        let mut folder_times = Vec::new();
        for item in &items {
            if self.ctl.is_cancelled() {
                return Err(Stop::Cancelled);
            }
            let rel = &item.parts[base.len()..];
            let target = rel.iter().fold(r.dest.clone(), |p, n| p.join(n));
            self.ctl.set_state(Phase::Working, &target);
            let before = self.ctl.bytes_done.load(Relaxed);
            let result = if item.dir {
                folder_times.push((target.clone(), item.modified));
                self.folders(&r.dest, rel)
            } else {
                match self.folders(&r.dest, &rel[..rel.len() - 1]) {
                    Ok(()) => self.file(&mut zip, item, &r.zip, &target, zone.as_deref())?,
                    Err(e) => Err(e),
                }
            };
            self.ctl.bytes_done.store(before.saturating_add(item.size), Relaxed);
            self.ctl.items_done.fetch_add(1, Relaxed);
            match result {
                Ok(()) => {}
                Err(_) if self.ctl.is_cancelled() => return Err(Stop::Cancelled),
                Err(e) if is_disk_full(&e) => return Err(fatal(&target, &e)),
                Err(e) => self.report.problems.push(Problem::io(&target, &e)),
            }
        }
        // Erst zum Schluss, denn neue Dateien ändern das Ordnerdatum.
        for (path, time) in folder_times {
            if let Some(t) = time.filter(|_| self.ready.contains(&path)) {
                let _ = sys::open_dir_for_times(&path).and_then(|f| f.set_times(FileTimes::new().set_modified(t)));
            }
        }
        Ok(())
    }

    /// Legt die Ordnerkette an. Vorhandene Links darin werden nicht verfolgt.
    fn folders(&mut self, dest: &Path, parts: &[String]) -> io::Result<()> {
        let mut path = dest.to_path_buf();
        for part in parts {
            path.push(part);
            if self.ready.contains(&path) {
                continue;
            }
            match sys::meta(&path) {
                Ok(m) if m.is_dir() && !sys::is_link(&m) => {}
                Ok(_) => {
                    return Err(io::Error::other(format!(
                        "„{part}“ ist am Ziel schon eine Datei oder ein Link. Darum wurde das nicht entpackt."
                    )))
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(sys::long(&path))?;
                    self.report.done += 1;
                }
                Err(e) => return Err(e),
            }
            self.ready.insert(path.clone());
        }
        Ok(())
    }

    fn file(
        &mut self,
        zip: &mut ZipArchive<BufReader<File>>,
        item: &Item,
        source: &Path,
        target: &Path,
        zone: Option<&[u8]>,
    ) -> Result<io::Result<()>, Stop> {
        if let Err(e) = check_readable(item) {
            return Ok(Err(e));
        }
        loop {
            let (target, replace) = match self.plan(item, source, target)? {
                Ok(Some(p)) => p,
                Ok(None) => {
                    self.report.skipped += 1;
                    return Ok(Ok(()));
                }
                Err(e) => return Ok(Err(e)),
            };
            return Ok(match self.unpack(zip, item, &target, replace, zone) {
                Ok(()) => {
                    self.report.done += 1;
                    Ok(())
                }
                // Das Ziel ist eben erst entstanden: neu fragen.
                Err(e) if !replace && already_exists(&e) => continue,
                Err(e) => Err(e),
            });
        }
    }

    /// Ziel und „darf ersetzen“, oder `None` für Überspringen.
    fn plan(&mut self, item: &Item, source: &Path, target: &Path) -> Result<io::Result<Option<(PathBuf, bool)>>, Stop> {
        let existing = match sys::meta(target) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Ok(Some((target.to_path_buf(), false)))),
            Err(e) => return Ok(Err(e)),
        };
        let type_clash = sys::is_dir_like(&existing) || sys::is_link(&existing);
        let policy = if type_clash { &mut self.clash_policy } else { &mut self.file_policy };
        let choice = match *policy {
            Some(c) => c,
            None => {
                let conflict = Conflict {
                    source: Side {
                        path: item.parts.iter().fold(source.to_path_buf(), |p, n| p.join(n)),
                        is_dir: false,
                        size: item.size,
                        modified: item.modified,
                    },
                    target: Side::new(target, &existing),
                    type_clash,
                };
                let Answer { choice, for_all } = (self.ask)(&conflict).ok_or(Stop::Cancelled)?;
                if for_all {
                    *policy = Some(choice);
                }
                choice
            }
        };
        let newer = || {
            item.modified
                .zip(existing.modified().ok())
                // ZIP-Zeiten sind nur auf zwei Sekunden genau.
                .is_some_and(|(new, old)| new > old + Duration::from_secs(2))
        };
        Ok(match choice {
            Choice::KeepBoth => names::free_name(target, false).map(|p| Some((p, false))),
            Choice::Overwrite if !type_clash => Ok(Some((target.to_path_buf(), true))),
            Choice::NewerOnly if !type_clash && newer() => Ok(Some((target.to_path_buf(), true))),
            _ => Ok(None),
        })
    }

    fn unpack(
        &self,
        zip: &mut ZipArchive<BufReader<File>>,
        item: &Item,
        target: &Path,
        replace: bool,
        zone: Option<&[u8]>,
    ) -> io::Result<()> {
        let temp = TempFile::beside(target)?;
        let mut out = OpenOptions::new().write(true).create_new(true).open(sys::long(&temp.path))?;
        // Der Leser prüft am Ende die Prüfsumme.
        let mut entry = zip.by_index(item.index).map_err(zip_error)?;
        let written = pump(&mut entry, &mut out, item.size, self.ctl).map_err(|e| match e.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof => damaged(),
            _ => e,
        })?;
        if written != item.size {
            return Err(damaged());
        }
        if let Some(t) = item.modified {
            let _ = out.set_times(FileTimes::new().set_modified(t));
        }
        drop(out);
        if let Some(zone) = zone {
            // Auf Laufwerken ohne NTFS gibt es keine Datenströme.
            let _ = fs::write(sys::long(&with_stream(&temp.path)), zone);
            if let Some(t) = item.modified {
                let _ = OpenOptions::new()
                    .write(true)
                    .open(sys::long(&temp.path))
                    .and_then(|f| f.set_times(FileTimes::new().set_modified(t)));
            }
        }
        sys::rename(&temp.path, target, replace)?;
        temp.keep();
        Ok(())
    }
}

pub const INTO_ZIP: &str = "In eine vorhandene ZIP-Datei lässt sich nichts einfügen. Alt+F5 erstellt eine neue.";

fn damaged() -> io::Error {
    io::Error::other("Dieser Eintrag ist im ZIP beschädigt und wurde nicht entpackt.")
}

fn with_stream(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    PathBuf::from(name)
}

/// Kopiert mit Fortschritt und Abbruch; bricht ab, wenn mehr als `limit` kommt.
fn pump(from: &mut dyn Read, to: &mut dyn Write, limit: u64, ctl: &Control) -> io::Result<u64> {
    let mut buffer = vec![0u8; BLOCK];
    let mut sum = 0u64;
    loop {
        if ctl.is_cancelled() {
            return Err(io::Error::from_raw_os_error(1235));
        }
        let n = match from.read(&mut buffer) {
            Ok(0) => return Ok(sum),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        sum += n as u64;
        if sum > limit {
            return Err(damaged());
        }
        to.write_all(&buffer[..n])?;
        ctl.bytes_done.fetch_add(n as u64, Relaxed);
    }
}

// ---- Zum Öffnen auspacken ----

fn temp_root() -> PathBuf {
    std::env::temp_dir().join("DuoCommander-Zip")
}

/// Packt eine einzelne Datei in einen Temp-Ordner aus, damit ein Programm sie
/// öffnen kann. Sie ist schreibgeschützt, weil Änderungen nicht ins ZIP
/// zurückfließen würden.
pub fn extract_to_open(path: &Path) -> Result<PathBuf, String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let (zip, inner) = split(path).ok_or("Die Datei gibt es nicht mehr.")?;
    let (base, name) = inner.rsplit_once('/').unwrap_or(("", &inner));
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let dest = temp_root().join(format!("{stamp}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Relaxed)));
    let request = Extract {
        zip,
        base: base.to_owned(),
        names: vec![name.to_owned()],
        dest: dest.clone(),
    };
    let report = extract(&request, &Control::default(), &mut |_| None);
    if let Some(p) = report.problems.first() {
        let _ = fs::remove_dir(&dest);
        return Err(p.message.clone());
    }
    let file = dest.join(name);
    if !sys::exists(&file).unwrap_or(false) {
        let _ = fs::remove_dir(&dest);
        return Err("Der Eintrag ist nicht mehr im ZIP.".into());
    }
    let _ = sys::set_attributes(&file, sys::ATTR_READONLY);
    Ok(file)
}

/// Räumt ausgepackte Dateien weg, die älter als ein Tag sind. Was noch
/// geöffnet ist, bleibt bis zum nächsten Mal.
pub fn clean_temp() {
    let old = |p: &Path| {
        fs::metadata(p)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > Duration::from_secs(86_400)))
    };
    for dir in fs::read_dir(temp_root()).into_iter().flatten().flatten() {
        let dir = dir.path();
        if !old(&dir) {
            continue;
        }
        for file in fs::read_dir(&dir).into_iter().flatten().flatten() {
            if let Ok(meta) = sys::meta(&file.path()) {
                let _ = sys::remove_entry(&file.path(), &meta);
            }
        }
        let _ = fs::remove_dir(&dir);
    }
}

// ---- Erstellen ----

struct Source {
    path: PathBuf,
    name: String,
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

/// Packt `sources` in ein neues ZIP. Überschreibt nie.
pub fn create(sources: &[PathBuf], target: &Path, ctl: &Control) -> Report {
    let mut report = Report::default();
    if let Err(e) = create_inner(sources, target, ctl, &mut report) {
        if ctl.is_cancelled() {
            report.cancelled = true;
        } else {
            report.problems.push(Problem::io(target, &e));
        }
    } else if !report.problems.is_empty() {
        report.problems.push(Problem::new(
            target,
            "Das ZIP wurde erstellt, enthält die oben genannten Einträge aber nicht.",
        ));
    }
    report
}

fn create_inner(sources: &[PathBuf], target: &Path, ctl: &Control, report: &mut Report) -> io::Result<()> {
    let taken = || io::Error::from_raw_os_error(183);
    if sys::exists(target)? {
        return Err(taken());
    }
    // Erst sammeln, dann das ZIP anlegen: So packt es sich nie selbst ein.
    let mut list = Vec::new();
    for source in sources {
        let name = source.file_name().unwrap_or_default().to_os_string();
        gather(source, &name, "", &mut list, ctl, report)?;
    }
    if list.is_empty() {
        return Err(io::Error::other("Es gibt nichts zu packen. Es wurde kein ZIP erstellt."));
    }
    ctl.items_total.store(list.len() as u64, Relaxed);
    ctl.bytes_total.store(list.iter().map(|s| s.size).sum(), Relaxed);

    if let Some(parent) = target.parent() {
        fs::create_dir_all(sys::long(parent))?;
    }
    let temp = TempFile::beside(target)?;
    let file = OpenOptions::new().write(true).read(true).create_new(true).open(sys::long(&temp.path))?;
    let mut zip = ZipWriter::new(BufWriter::with_capacity(BLOCK, file));
    let mut files = 0;
    for s in &list {
        if ctl.is_cancelled() {
            return Err(io::Error::from_raw_os_error(1235));
        }
        ctl.set_state(Phase::Working, &s.path);
        let before = ctl.bytes_done.load(Relaxed);
        let mut options = SimpleFileOptions::default()
            .large_file(s.size > 0xF000_0000)
            .compression_method(if packed_already(&s.name) {
                CompressionMethod::Stored
            } else {
                CompressionMethod::Deflated
            });
        if let Some(t) = s.modified.and_then(zip_time) {
            options = options.last_modified_time(t);
        }
        if s.dir {
            zip.add_directory(s.name.as_str(), options).map_err(zip_error)?;
        } else {
            // Erst öffnen: Eine gesperrte Datei hinterlässt so keinen leeren Eintrag.
            match clouds::make_readable(&s.path, &|| ctl.is_cancelled()).and_then(|()| File::open(sys::long(&s.path))) {
                Ok(mut from) => {
                    zip.start_file(s.name.as_str(), options).map_err(zip_error)?;
                    let limit = if s.size > 0xF000_0000 { u64::MAX } else { 0xFFFF_0000 };
                    let mut reader = Tracked { inner: &mut from, failed: false };
                    if let Err(e) = pump(&mut reader, &mut zip, limit, ctl) {
                        // Schreibfehler betreffen das ganze ZIP, Lesefehler nur diese Datei.
                        if !reader.failed || ctl.is_cancelled() {
                            return Err(e);
                        }
                        zip.abort_file().map_err(zip_error)?;
                        report.problems.push(Problem::io(&s.path, &e));
                    } else {
                        files += 1;
                    }
                }
                Err(e) => report.problems.push(Problem::io(&s.path, &e)),
            }
        }
        ctl.bytes_done.store(before + s.size, Relaxed);
        ctl.items_done.fetch_add(1, Relaxed);
    }
    if files == 0 && list.iter().any(|s| !s.dir) {
        return Err(io::Error::other("Keine der Dateien ließ sich lesen. Es wurde kein ZIP erstellt."));
    }
    let writer = zip.finish().map_err(zip_error)?;
    writer.into_inner().map_err(io::IntoInnerError::into_error)?.sync_all()?;
    sys::rename(&temp.path, target, false)?;
    temp.keep();
    report.done = list.len() as u64;
    Ok(())
}

/// Merkt sich, ob ein Fehler beim Lesen entstanden ist.
struct Tracked<'a> {
    inner: &'a mut File,
    failed: bool,
}

impl Read for Tracked<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buffer).inspect_err(|_| self.failed = true)
    }
}

fn gather(
    path: &Path,
    name: &std::ffi::OsStr,
    prefix: &str,
    list: &mut Vec<Source>,
    ctl: &Control,
    report: &mut Report,
) -> io::Result<()> {
    if ctl.is_cancelled() {
        return Err(io::Error::from_raw_os_error(1235));
    }
    ctl.set_state(Phase::Counting, path);
    let mut fail = |message: String| report.problems.push(Problem::new(path, message));
    let Some(name) = name.to_str().filter(|n| !n.is_empty()) else {
        fail("Der Name lässt sich nicht in ein ZIP übernehmen.".into());
        return Ok(());
    };
    let meta = match sys::meta(path) {
        Ok(m) => m,
        Err(e) => {
            fail(describe(&e));
            return Ok(());
        }
    };
    if sys::is_link(&meta) {
        fail("Links werden nicht verfolgt und nicht eingepackt.".into());
        return Ok(());
    }
    let full = format!("{prefix}{name}");
    let dir = meta.is_dir();
    list.push(Source {
        path: path.to_path_buf(),
        name: full.clone(),
        dir,
        size: if dir { 0 } else { meta.len() },
        modified: meta.modified().ok(),
    });
    if dir {
        let children = fs::read_dir(sys::long(path))
            .and_then(|d| d.map(|c| c.map(|c| c.file_name())).collect::<io::Result<Vec<_>>>());
        match children {
            Ok(children) => {
                for child in children {
                    gather(&path.join(&child), &child, &format!("{full}/"), list, ctl, report)?;
                }
            }
            Err(e) => fail(describe(&e)),
        }
    }
    Ok(())
}

/// Erneutes Komprimieren bringt hier nichts und kostet nur Zeit.
fn packed_already(name: &str) -> bool {
    const PACKED: [&str; 24] = [
        "zip", "7z", "rar", "gz", "xz", "bz2", "zst", "cab", "jpg", "jpeg", "png", "gif", "webp", "heic", "avif",
        "mp3", "m4a", "aac", "ogg", "flac", "mp4", "mkv", "mov", "webm",
    ];
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| PACKED.iter().any(|p| ext.eq_ignore_ascii_case(p)))
}

fn zip_time(time: SystemTime) -> Option<zip::DateTime> {
    let [y, mo, d, h, mi, s] = format::to_local(time)?;
    zip::DateTime::from_date_and_time(y, mo as u8, d as u8, h as u8, mi as u8, s as u8).ok()
}
