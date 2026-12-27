//! Kopieren und Verschieben.
//!
//! Grundregeln:
//! * Kopien entstehen in einer temporären Datei im Zielordner und werden erst
//!   nach Erfolg umbenannt. Ein Abbruch hinterlässt nie halbe Dateien.
//! * Beim Verschieben zwischen Laufwerken wird jede Kopie mit dem Original
//!   verglichen. Die Quelle eines Auftrags-Eintrags wird erst gelöscht, wenn
//!   der ganze Eintrag (auch ein ganzer Ordner) fehlerfrei angekommen ist.
//! * Links und Junctions werden als Link übertragen, nie verfolgt.

use crate::error::{describe, from_win, is_disk_full, Problem};
use crate::{archive, clouds, names, sys};
use std::ffi::c_void;
use std::fs::{self, File, FileTimes, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::{FileTimesExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::SystemTime;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    CopyFileExW, COPYPROGRESSROUTINE_PROGRESS, COPY_FILE_FAIL_IF_EXISTS,
    LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL, PROGRESS_CONTINUE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Copy,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Counting,
    Working,
    Verifying,
    RemovingSource,
}

/// Fortschritt und Abbruchsignal, von mehreren Threads gemeinsam genutzt.
#[derive(Debug)]
pub struct Control {
    cancel: AtomicBool,
    pub bytes_done: AtomicU64,
    /// 0 bedeutet: Gesamtmenge unbekannt.
    pub bytes_total: AtomicU64,
    pub items_done: AtomicU64,
    pub items_total: AtomicU64,
    state: Mutex<(Phase, PathBuf)>,
}

impl Default for Control {
    fn default() -> Self {
        Self {
            cancel: AtomicBool::new(false),
            bytes_done: AtomicU64::new(0),
            bytes_total: AtomicU64::new(0),
            items_done: AtomicU64::new(0),
            items_total: AtomicU64::new(0),
            state: Mutex::new((Phase::Counting, PathBuf::new())),
        }
    }
}

impl Control {
    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }
    pub fn set_state(&self, phase: Phase, path: &Path) {
        if let Ok(mut s) = self.state.lock() {
            *s = (phase, path.to_path_buf());
        }
    }
    pub fn state(&self) -> (Phase, PathBuf) {
        self.state
            .lock()
            .map(|s| s.clone())
            .unwrap_or((Phase::Working, PathBuf::new()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Overwrite,
    Skip,
    KeepBoth,
    NewerOnly,
}

#[derive(Debug, Clone, Copy)]
pub struct Answer {
    pub choice: Choice,
    pub for_all: bool,
}

#[derive(Debug, Clone)]
pub struct Side {
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Side {
    pub(crate) fn new(path: &Path, meta: &Metadata) -> Self {
        Self {
            path: path.to_path_buf(),
            is_dir: sys::is_dir_like(meta),
            size: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Conflict {
    pub source: Side,
    pub target: Side,
    /// Ordner trifft auf Datei oder Link. Überschreiben ist dann nicht
    /// möglich, nur Überspringen oder Beide behalten.
    pub type_clash: bool,
}

/// Fragt den Benutzer. `None` bricht den ganzen Auftrag ab.
pub type Ask<'a> = dyn FnMut(&Conflict) -> Option<Answer> + 'a;

#[derive(Debug, Clone)]
pub struct Request {
    pub kind: Kind,
    pub sources: Vec<PathBuf>,
    pub dest_dir: PathBuf,
    /// Beim Verschieben immer kopieren, prüfen und dann löschen, auch auf
    /// demselben Laufwerk. Damit testen die Tests den Laufwerkswechsel.
    pub always_copy: bool,
}

#[derive(Debug, Default)]
pub struct Report {
    pub done: u64,
    pub skipped: u64,
    pub problems: Vec<Problem>,
    pub cancelled: bool,
}

enum Stop {
    Cancelled,
    Fatal(Problem),
}
type Flow = Result<(), Stop>;

/// Was am Ende eines laufwerksübergreifenden Verschiebens zu löschen ist.
struct Pending {
    path: PathBuf,
    /// Größe und Datum zum Zeitpunkt der Kopie; nur bei Dateien.
    stamp: Option<(u64, Option<SystemTime>)>,
}

enum Plan {
    /// Ziel frei, oder Ersetzen ist bestätigt.
    Go { target: PathBuf, replace: bool },
    /// Beide sind echte Ordner: Inhalte zusammenführen.
    Merge,
    Skip,
}

struct Engine<'a, 'b> {
    kind: Kind,
    ctl: &'a Control,
    ask: &'a mut Ask<'b>,
    file_policy: Option<Choice>,
    clash_policy: Option<Choice>,
    /// Umbenennen geht nicht, es muss kopiert und danach gelöscht werden.
    cross_volume: bool,
    pending: Vec<Pending>,
    report: Report,
}

pub fn run(request: &Request, ctl: &Control, ask: &mut Ask<'_>) -> Report {
    execute(request, ctl, ask, true)
}

/// Wie [`run`], aber die Gesamtmenge hat der Aufrufer schon eingetragen.
pub(crate) fn run_uncounted(request: &Request, ctl: &Control, ask: &mut Ask<'_>) -> Report {
    execute(request, ctl, ask, false)
}

fn execute(request: &Request, ctl: &Control, ask: &mut Ask<'_>, count: bool) -> Report {
    let mut engine = Engine {
        kind: request.kind,
        ctl,
        ask,
        file_policy: None,
        clash_policy: None,
        cross_volume: false,
        pending: Vec::new(),
        report: Report::default(),
    };
    match engine.run(request, count) {
        Ok(()) => {}
        Err(Stop::Cancelled) => engine.report.cancelled = true,
        Err(Stop::Fatal(p)) => engine.report.problems.push(p),
    }
    engine.report
}

impl Engine<'_, '_> {
    fn run(&mut self, request: &Request, count: bool) -> Flow {
        let dest = &request.dest_dir;
        if archive::split(dest).is_some() {
            return Err(Stop::Fatal(Problem::new(dest, archive::INTO_ZIP)));
        }

        // Zuerst prüfen, dann erst irgendetwas anlegen.
        let mut sources = Vec::new();
        for source in &request.sources {
            match self.check_source(source, dest) {
                Ok(()) => sources.push(source.clone()),
                Err(message) => self.report.problems.push(Problem::new(source, message)),
            }
        }
        if sources.is_empty() {
            return Ok(());
        }
        fs::create_dir_all(sys::long(dest)).map_err(|e| Stop::Fatal(Problem::io(dest, &e)))?;

        let dest_volume = sys::identity(dest).ok().map(|i| i.volume);
        let only_rename = self.kind == Kind::Move
            && !request.always_copy
            && dest_volume.is_some()
            && sources
                .iter()
                .all(|s| s.parent().and_then(|p| sys::identity(p).ok()).map(|i| i.volume) == dest_volume);
        if count && !only_rename {
            for source in &sources {
                self.count(source)?;
            }
        }

        for source in &sources {
            self.pending.clear();
            self.cross_volume = request.always_copy;
            let problems_before = self.report.problems.len();
            let name = source.file_name().unwrap_or_default();
            self.entry(source, &dest.join(name))?;
            if self.pending.is_empty() {
                continue;
            }
            if self.report.problems.len() > problems_before {
                self.report.problems.push(Problem::new(
                    source,
                    "Wegen der gemeldeten Fehler wurde die Quelle nicht gelöscht. Es gibt sie jetzt an beiden Orten.",
                ));
            } else {
                self.remove_sources();
            }
        }
        Ok(())
    }

    fn check_source(&self, source: &Path, dest: &Path) -> Result<(), String> {
        if source.file_name().is_none() {
            return Err("Ein ganzes Laufwerk lässt sich so nicht übertragen.".into());
        }
        let meta = sys::meta(source).map_err(|e| describe(&e))?;
        if meta.is_dir() && !sys::is_link(&meta) {
            let inside = sys::is_same_or_inside(dest, source).map_err(|e| describe(&e))?;
            if inside {
                return Err(match self.kind {
                    Kind::Copy => "Ein Ordner kann nicht in sich selbst kopiert werden.",
                    Kind::Move => "Ein Ordner kann nicht in sich selbst verschoben werden.",
                }
                .into());
            }
        }
        Ok(())
    }

    /// Zählt für die Fortschrittsanzeige. Fehler meldet erst das Kopieren.
    fn count(&mut self, path: &Path) -> Flow {
        self.check_cancel()?;
        let Ok(meta) = sys::meta(path) else {
            return Ok(());
        };
        if meta.is_dir() && !sys::is_link(&meta) {
            self.ctl.set_state(Phase::Counting, path);
            if let Ok(children) = fs::read_dir(sys::long(path)) {
                for child in children.flatten() {
                    // Dateigrößen liefert Windows beim Auflisten gleich mit.
                    match child.metadata() {
                        Ok(m) if m.is_dir() => self.count(&path.join(child.file_name()))?,
                        Ok(m) => self.add_total(m.len()),
                        Err(_) => {}
                    }
                }
            }
        } else {
            self.add_total(meta.len());
        }
        Ok(())
    }

    fn add_total(&self, bytes: u64) {
        self.ctl.bytes_total.fetch_add(bytes, Relaxed);
        self.ctl.items_total.fetch_add(1, Relaxed);
    }

    fn check_cancel(&self) -> Flow {
        if self.ctl.is_cancelled() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Fehler an einem Eintrag: merken und weitermachen, außer bei vollem
    /// Datenträger, dann hat Weitermachen keinen Sinn.
    fn problem(&mut self, path: &Path, error: &io::Error) -> Flow {
        let problem = Problem::io(path, error);
        if is_disk_full(error) {
            return Err(Stop::Fatal(problem));
        }
        self.report.problems.push(problem);
        Ok(())
    }

    fn finished(&mut self) {
        self.report.done += 1;
        self.ctl.items_done.fetch_add(1, Relaxed);
    }

    fn skipped(&mut self, bytes: u64) {
        self.report.skipped += 1;
        self.ctl.items_done.fetch_add(1, Relaxed);
        self.ctl.bytes_done.fetch_add(bytes, Relaxed);
    }

    fn entry(&mut self, source: &Path, target: &Path) -> Flow {
        self.check_cancel()?;
        self.ctl.set_state(Phase::Working, source);
        let meta = match sys::meta(source) {
            Ok(m) => m,
            Err(e) => return self.problem(source, &e),
        };
        // Taucht das Ziel zwischen Frage und Umbenennen neu auf, wird erneut
        // geprüft und gefragt statt überschrieben.
        loop {
            let plan = match self.plan(source, &meta, target)? {
                Ok(p) => p,
                Err(e) => return self.problem(source, &e),
            };
            let result = match plan {
                Plan::Skip => {
                    self.skipped(meta.len());
                    return Ok(());
                }
                Plan::Merge => return self.folder(source, &meta, target, false),
                Plan::Go { target, replace } => {
                    if self.kind == Kind::Move && !self.cross_volume {
                        match sys::rename(source, &target, replace) {
                            Ok(()) => {
                                self.ctl.bytes_done.fetch_add(meta.len(), Relaxed);
                                self.finished();
                                return Ok(());
                            }
                            Err(e) if e.raw_os_error() == Some(17) => self.cross_volume = true,
                            Err(e) if !replace && already_exists(&e) => continue,
                            Err(e) => return self.problem(source, &e),
                        }
                    }
                    if sys::is_link(&meta) {
                        self.link(source, &target, replace)
                    } else if meta.is_dir() {
                        return self.folder(source, &meta, &target, true);
                    } else {
                        let base = self.ctl.bytes_done.load(Relaxed);
                        let result = self.file(source, &meta, &target, replace, base);
                        // Auch nach Fehlern weiterzählen, sonst hängt der Balken.
                        self.ctl.bytes_done.store(base + meta.len(), Relaxed);
                        result
                    }
                }
            };
            return match result {
                Ok(()) => {
                    self.finished();
                    Ok(())
                }
                Err(e) if already_exists(&e) => continue,
                Err(_) if self.ctl.is_cancelled() => Err(Stop::Cancelled),
                Err(e) => self.problem(source, &e),
            };
        }
    }

    /// Entscheidet, was mit einem vorhandenen Ziel geschieht.
    fn plan(
        &mut self,
        source: &Path,
        meta: &Metadata,
        target: &Path,
    ) -> Result<io::Result<Plan>, Stop> {
        let existing = match sys::meta(target) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Ok(Plan::Go {
                    target: target.to_path_buf(),
                    replace: false,
                }))
            }
            Err(e) => return Ok(Err(e)),
        };
        let keep_both = || {
            names::free_name(target, sys::is_dir_like(meta)).map(|target| Plan::Go {
                target,
                replace: false,
            })
        };

        // Dasselbe Objekt, z. B. Kopieren in den eigenen Ordner.
        let same = !sys::is_link(meta)
            && !sys::is_link(&existing)
            && match (sys::identity(source), sys::identity(target)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            };
        if same {
            return match self.kind {
                Kind::Copy => Ok(keep_both()),
                Kind::Move => {
                    self.report.problems.push(Problem::new(
                        source,
                        "Quelle und Ziel sind derselbe Eintrag. Es wurde nichts verschoben.",
                    ));
                    Ok(Ok(Plan::Skip))
                }
            };
        }

        let real_dir = |m: &Metadata| m.is_dir() && !sys::is_link(m);
        if real_dir(meta) && real_dir(&existing) {
            return Ok(Ok(Plan::Merge));
        }

        let type_clash = sys::is_dir_like(meta) || sys::is_dir_like(&existing);
        let policy = if type_clash {
            self.clash_policy
        } else {
            self.file_policy
        };
        let choice = match policy {
            Some(c) => c,
            None => {
                let conflict = Conflict {
                    source: Side::new(source, meta),
                    target: Side::new(target, &existing),
                    type_clash,
                };
                let answer = (self.ask)(&conflict).ok_or(Stop::Cancelled)?;
                self.check_cancel()?;
                if answer.for_all {
                    if type_clash {
                        self.clash_policy = Some(answer.choice);
                    } else {
                        self.file_policy = Some(answer.choice);
                    }
                }
                answer.choice
            }
        };
        let overwrite = Plan::Go {
            target: target.to_path_buf(),
            replace: true,
        };
        Ok(match choice {
            Choice::KeepBoth => keep_both(),
            Choice::Overwrite if !type_clash => Ok(overwrite),
            Choice::NewerOnly if !type_clash => {
                let newer = match (meta.modified(), existing.modified()) {
                    (Ok(s), Ok(t)) => s > t,
                    _ => false,
                };
                Ok(if newer { overwrite } else { Plan::Skip })
            }
            _ => Ok(Plan::Skip),
        })
    }

    fn folder(&mut self, source: &Path, meta: &Metadata, target: &Path, create: bool) -> Flow {
        // Erst vollständig einlesen, damit neue Einträge keine Schleife bilden.
        let children: io::Result<Vec<_>> = fs::read_dir(sys::long(source))
            .and_then(|dir| dir.map(|c| c.map(|c| c.file_name())).collect());
        let children = match children {
            Ok(c) => c,
            Err(e) => return self.problem(source, &e),
        };
        if create {
            if let Err(e) = fs::create_dir(sys::long(target)) {
                return self.problem(source, &e);
            }
        }
        for name in children {
            self.entry(&source.join(&name), &target.join(&name))?;
        }
        if create {
            // Datum und Attribute sind Beiwerk; ein Fehler hier kostet keine Daten.
            let _ = sys::open_dir_for_times(target).and_then(|f| f.set_times(times_of(meta)));
            let _ = sys::set_attributes(target, meta.file_attributes());
        }
        if self.kind == Kind::Move {
            if self.cross_volume {
                self.pending.push(Pending {
                    path: source.to_path_buf(),
                    stamp: None,
                });
            } else if let Err(e) = sys::remove_entry(source, meta) {
                // Nicht leer: darin liegt noch Übersprungenes, das ist richtig so.
                if e.raw_os_error() != Some(145) {
                    return self.problem(source, &e);
                }
            }
        }
        Ok(())
    }

    fn link(&mut self, source: &Path, target: &Path, replace: bool) -> io::Result<()> {
        let temp = TempFile::beside(target)?;
        sys::copy_link(source, &temp.path)?;
        sys::rename(&temp.path, target, replace)?;
        temp.keep();
        self.note_pending(source, None);
        Ok(())
    }

    fn file(
        &mut self,
        source: &Path,
        meta: &Metadata,
        target: &Path,
        replace: bool,
        base: u64,
    ) -> io::Result<()> {
        clouds::make_readable(source, &|| self.ctl.is_cancelled())?;
        let temp = TempFile::beside(target)?;
        copy_file(source, &temp.path, self.ctl, base, meta.len())?;

        let copied = sys::meta(&temp.path)?;
        if copied.len() != meta.len() {
            return Err(io::Error::other(
                "Die Kopie ist unvollständig. Vermutlich wurde die Datei gerade verändert.",
            ));
        }
        if self.kind == Kind::Move {
            self.ctl.set_state(Phase::Verifying, source);
            sys::clear_readonly(&temp.path, &copied)?;
            let file = OpenOptions::new().write(true).open(sys::long(&temp.path))?;
            let _ = file.set_times(times_of(meta));
            // Erst auf den Datenträger schreiben, dann vergleichen.
            file.sync_all()?;
            drop(file);
            if !same_content(source, &temp.path, self.ctl)? {
                return Err(io::Error::other(
                    "Die Kopie stimmt nicht mit dem Original überein. Die Quelle bleibt erhalten.",
                ));
            }
            sys::set_attributes(&temp.path, copied.file_attributes())?;
        }
        if self.ctl.is_cancelled() {
            return Err(io::Error::from_raw_os_error(1235));
        }
        sys::rename(&temp.path, target, replace)?;
        temp.keep();
        self.note_pending(source, Some((meta.len(), meta.modified().ok())));
        Ok(())
    }

    fn note_pending(&mut self, source: &Path, stamp: Option<(u64, Option<SystemTime>)>) {
        if self.kind == Kind::Move {
            self.pending.push(Pending {
                path: source.to_path_buf(),
                stamp,
            });
        }
    }

    /// Alle Kopien dieses Eintrags sind geprüft: jetzt die Quelle löschen.
    /// Ordner stehen hinter ihrem Inhalt und verschwinden nur, wenn sie leer sind.
    fn remove_sources(&mut self) {
        for item in std::mem::take(&mut self.pending) {
            self.ctl.set_state(Phase::RemovingSource, &item.path);
            let meta = match sys::meta(&item.path) {
                Ok(m) => m,
                Err(e) => {
                    self.report.problems.push(Problem::io(&item.path, &e));
                    continue;
                }
            };
            if let Some((len, modified)) = item.stamp {
                if meta.len() != len || meta.modified().ok() != modified {
                    self.report.problems.push(Problem::new(
                        &item.path,
                        "Die Datei wurde während des Verschiebens geändert. Das Original bleibt erhalten.",
                    ));
                    continue;
                }
            }
            if let Err(e) = sys::remove_entry(&item.path, &meta) {
                if e.raw_os_error() != Some(145) {
                    self.report.problems.push(Problem::new(
                        &item.path,
                        format!("Kopiert, aber das Original ließ sich nicht löschen. {}", describe(&e)),
                    ));
                }
            }
        }
    }
}

pub(crate) fn already_exists(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(80 | 183))
}

fn times_of(meta: &Metadata) -> FileTimes {
    let mut times = FileTimes::new();
    if let Ok(t) = meta.modified() {
        times = times.set_modified(t);
    }
    if let Ok(t) = meta.created() {
        times = times.set_created(t);
    }
    times
}

/// Temporärer Name neben dem Ziel. Räumt beim Verlassen auf, außer nach `keep`.
pub(crate) struct TempFile {
    pub path: PathBuf,
    keep: bool,
}

pub const TEMP_PREFIX: &str = ".~duo-";

impl TempFile {
    pub fn beside(target: &Path) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = COUNTER.fetch_add(1, Relaxed);
            let path = target.with_file_name(format!("{TEMP_PREFIX}{}-{n}.tmp", std::process::id()));
            if !sys::exists(&path)? {
                return Ok(Self { path, keep: false });
            }
        }
    }

    pub fn keep(mut self) {
        self.keep = true;
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.keep {
            if let Ok(meta) = sys::meta(&self.path) {
                let _ = sys::remove_entry(&self.path, &meta);
            }
        }
    }
}

struct CopyState<'a> {
    ctl: &'a Control,
    base: u64,
    size: u64,
}

unsafe extern "system" fn on_progress(
    _total: i64,
    transferred: i64,
    _stream_size: i64,
    _stream_transferred: i64,
    _stream: u32,
    _reason: LPPROGRESS_ROUTINE_CALLBACK_REASON,
    _source: HANDLE,
    _target: HANDLE,
    data: *const c_void,
) -> COPYPROGRESSROUTINE_PROGRESS {
    // Zeigt auf das `CopyState` in `copy_file`, das den Aufruf überlebt.
    let state = unsafe { &*data.cast::<CopyState>() };
    let done = u64::try_from(transferred).unwrap_or(0).min(state.size);
    state.ctl.bytes_done.store(state.base + done, Relaxed);
    if state.ctl.is_cancelled() {
        PROGRESS_CANCEL
    } else {
        PROGRESS_CONTINUE
    }
}

/// Kopiert mit Windows-Bordmitteln: Datum, Attribute und Zusatzdatenströme
/// bleiben erhalten.
fn copy_file(from: &Path, to: &Path, ctl: &Control, base: u64, size: u64) -> io::Result<()> {
    let state = CopyState { ctl, base, size };
    unsafe {
        CopyFileExW(
            &sys::hs(&sys::long(from)),
            &sys::hs(&sys::long(to)),
            Some(on_progress),
            Some((&raw const state).cast::<c_void>()),
            None,
            COPY_FILE_FAIL_IF_EXISTS,
        )
    }
    .map_err(from_win)
}

/// Vergleicht zwei Dateien Byte für Byte.
pub fn same_content(a: &Path, b: &Path, ctl: &Control) -> io::Result<bool> {
    const BLOCK: usize = 1 << 20;
    let (mut fa, mut fb) = (File::open(sys::long(a))?, File::open(sys::long(b))?);
    let (mut ba, mut bb) = (vec![0u8; BLOCK], vec![0u8; BLOCK]);
    loop {
        if ctl.is_cancelled() {
            return Err(io::Error::from_raw_os_error(1235));
        }
        let (na, nb) = (fill(&mut fa, &mut ba)?, fill(&mut fb, &mut bb)?);
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

fn fill(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}
