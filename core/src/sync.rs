//! Zwei Ordner vergleichen und abgleichen.
//!
//! [`compare`] liest nur. [`propose`] schlägt für jede Zeile eine Aktion vor.
//! Erst [`apply`] ändert etwas, und zwar genau das, was in den Zeilen steht:
//! Was sich seit dem Vergleich geändert hat, wird übersprungen.

use crate::error::{describe, Problem};
use crate::transfer::{self, Answer, Choice, Control, Kind, Phase, Report, Request, TEMP_PREFIX};
use crate::{delete, sys};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Neuere Dateien gewinnen, Fehlendes wird ergänzt.
    Both,
    /// Rechts soll werden wie links.
    ToRight,
    ToLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Same,
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    /// Verschieden, aber mit gleichem Datum.
    Differs,
    /// Ordner auf der einen, Datei auf der anderen Seite.
    Clash,
    Link,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Nothing,
    CopyRight,
    CopyLeft,
    RecycleLeft,
    RecycleRight,
}

#[derive(Debug, Clone)]
pub struct Info {
    pub path: PathBuf,
    pub is_dir: bool,
    /// Bei Ordnern die Summe des Inhalts.
    pub size: u64,
    /// Zahl der Dateien darin; 1 bei einer Datei.
    pub files: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone)]
pub struct Row {
    /// Pfad relativ zu den verglichenen Ordnern, zum Anzeigen.
    pub name: String,
    pub left: Option<Info>,
    pub right: Option<Info>,
    /// Ordner, in denen der Eintrag links und rechts liegt oder liegen würde.
    left_dir: PathBuf,
    right_dir: PathBuf,
    pub relation: Relation,
    pub note: Option<String>,
    pub action: Action,
}

impl Row {
    /// Alle Aktionen, die der Benutzer für diese Zeile wählen darf.
    pub fn allowed(&self) -> &'static [Action] {
        use Action::{CopyLeft, CopyRight, Nothing, RecycleLeft, RecycleRight};
        match self.relation {
            Relation::OnlyLeft => &[CopyRight, RecycleLeft, Nothing],
            Relation::OnlyRight => &[CopyLeft, RecycleRight, Nothing],
            Relation::LeftNewer | Relation::RightNewer | Relation::Differs => &[CopyRight, CopyLeft, Nothing],
            _ => &[Nothing],
        }
    }

    /// Ersetzt die Aktion eine neuere Datei durch eine ältere?
    pub fn replaces_newer(&self) -> bool {
        matches!(
            (self.action, self.relation),
            (Action::CopyRight, Relation::RightNewer) | (Action::CopyLeft, Relation::LeftNewer)
        )
    }

    /// Eintrag, der kopiert oder gelöscht wird.
    pub fn subject(&self) -> Option<&Info> {
        match self.action {
            Action::Nothing => None,
            Action::CopyRight | Action::RecycleLeft => self.left.as_ref(),
            Action::CopyLeft | Action::RecycleRight => self.right.as_ref(),
        }
    }
}

/// Vergleicht nach Größe und Datum oder, mit `by_content`, Byte für Byte.
pub fn compare(left: &Path, right: &Path, by_content: bool, ctl: &Control) -> Result<Vec<Row>, String> {
    for (a, b) in [(left, right), (right, left)] {
        if sys::is_same_or_inside(a, b).map_err(|e| format!("{}\n\n{}", b.display(), describe(&e)))? {
            return Err("Beide Seiten zeigen denselben Ordner, oder einer liegt im anderen.".into());
        }
    }
    let mut c = Comparison {
        by_content,
        ctl,
        rows: Vec::new(),
    };
    // Lässt sich schon der oberste Ordner nicht lesen, gibt es nichts zu zeigen.
    for dir in [left, right] {
        read(dir).map_err(|e| format!("{}\n\n{}", dir.display(), describe(&e)))?;
    }
    c.level(left, right, "");
    if ctl.is_cancelled() {
        return Err("Abgebrochen.".into());
    }
    Ok(c.rows)
}

type Children = BTreeMap<String, (OsString, Metadata)>;

fn read(dir: &Path) -> io::Result<Children> {
    let mut out = Children::new();
    for entry in fs::read_dir(sys::long(dir))? {
        let entry = entry?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if !text.starts_with(TEMP_PREFIX) {
            out.insert(text.to_lowercase(), (name.clone(), entry.metadata()?));
        }
    }
    Ok(out)
}

struct Comparison<'a> {
    by_content: bool,
    ctl: &'a Control,
    rows: Vec<Row>,
}

impl Comparison<'_> {
    fn level(&mut self, left: &Path, right: &Path, prefix: &str) {
        if self.ctl.is_cancelled() {
            return;
        }
        self.ctl.set_state(Phase::Working, left);
        let (mut ls, mut rs) = match (read(left), read(right)) {
            (Ok(l), Ok(r)) => (l, r),
            // Ein unlesbarer Ordner darf nie als leer gelten, sonst sähe die
            // andere Seite überzählig aus.
            (l, r) => {
                let (dir, e) = match (l, r) {
                    (Err(e), _) => (left, e),
                    (_, Err(e)) => (right, e),
                    _ => return,
                };
                let note = format!("{} ({})", describe(&e), dir.display());
                self.push(prefix.trim_end_matches('\\').to_owned(), left, right, None, None, Relation::Unreadable, Some(note));
                return;
            }
        };
        let mut keys: Vec<String> = ls.keys().chain(rs.keys()).cloned().collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            if self.ctl.is_cancelled() {
                return;
            }
            self.ctl.items_done.fetch_add(1, Relaxed);
            let (l, r) = (ls.remove(&key), rs.remove(&key));
            let Some(shown) = l.as_ref().or(r.as_ref()).map(|(n, _)| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let name = format!("{prefix}{shown}");
            let real_dir = |x: &Option<(OsString, Metadata)>| {
                x.as_ref().is_some_and(|(_, m)| m.is_dir() && !sys::is_link(m))
            };
            if real_dir(&l) && real_dir(&r) {
                if let (Some((ln, _)), Some((rn, _))) = (&l, &r) {
                    self.level(&left.join(ln), &right.join(rn), &format!("{name}\\"));
                }
                continue;
            }
            let link = [&l, &r].into_iter().flatten().any(|(_, m)| sys::is_link(m));
            let li = l.map(|(n, m)| self.info(left.join(n), &m));
            let ri = r.map(|(n, m)| self.info(right.join(n), &m));
            let (relation, note) = if link {
                (Relation::Link, None)
            } else {
                match (&li, &ri) {
                    (Some(a), Some(b)) if a.is_dir != b.is_dir => (Relation::Clash, None),
                    (Some(a), Some(b)) => self.files(a, b),
                    (Some(_), None) => (Relation::OnlyLeft, None),
                    _ => (Relation::OnlyRight, None),
                }
            };
            self.push(name, left, right, li, ri, relation, note);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        name: String,
        left_dir: &Path,
        right_dir: &Path,
        left: Option<Info>,
        right: Option<Info>,
        relation: Relation,
        note: Option<String>,
    ) {
        self.rows.push(Row {
            name,
            left,
            right,
            left_dir: left_dir.to_path_buf(),
            right_dir: right_dir.to_path_buf(),
            relation,
            note,
            action: Action::Nothing,
        });
    }

    fn info(&self, path: PathBuf, meta: &Metadata) -> Info {
        let is_dir = sys::is_dir_like(meta);
        let (mut size, mut files) = (meta.len(), 1);
        if is_dir {
            (size, files) = (0, 0);
            if !sys::is_link(meta) {
                self.tally(&path, &mut size, &mut files);
            }
        }
        Info {
            path,
            is_dir,
            size,
            files,
            modified: meta.modified().ok(),
        }
    }

    fn tally(&self, dir: &Path, size: &mut u64, files: &mut u64) {
        for entry in fs::read_dir(sys::long(dir)).into_iter().flatten().flatten() {
            if self.ctl.is_cancelled() {
                return;
            }
            match entry.metadata() {
                Ok(m) if m.is_dir() && !sys::is_link(&m) => self.tally(&dir.join(entry.file_name()), size, files),
                Ok(m) => {
                    *size += m.len();
                    *files += 1;
                }
                Err(_) => {}
            }
        }
    }

    fn files(&self, a: &Info, b: &Info) -> (Relation, Option<String>) {
        // FAT-Datenträger speichern Zeiten nur auf zwei Sekunden genau.
        const TOLERANCE: Duration = Duration::from_secs(2);
        let by_time = match (a.modified, b.modified) {
            (Some(x), Some(y)) if x > y + TOLERANCE => Relation::LeftNewer,
            (Some(x), Some(y)) if y > x + TOLERANCE => Relation::RightNewer,
            _ => Relation::Differs,
        };
        if a.size != b.size {
            return (by_time, None);
        }
        if !self.by_content {
            return (if by_time == Relation::Differs { Relation::Same } else { by_time }, None);
        }
        for path in [&a.path, &b.path] {
            if sys::meta(path).is_ok_and(|m| sys::is_cloud_only(&m)) {
                return (
                    Relation::Unreadable,
                    Some("Die Datei liegt nur in der Cloud und wurde nicht verglichen.".into()),
                );
            }
        }
        self.ctl.set_state(Phase::Verifying, &a.path);
        match transfer::same_content(&a.path, &b.path, self.ctl) {
            Ok(true) => (Relation::Same, None),
            Ok(false) => (by_time, None),
            Err(e) => (Relation::Unreadable, Some(describe(&e))),
        }
    }
}

/// Schlägt für jede Zeile eine Aktion vor. Gelöscht wird nur mit
/// `delete_extra`, und auch dann nur auf der Zielseite.
pub fn propose(rows: &mut [Row], direction: Direction, delete_extra: bool) {
    use Relation::{Differs, LeftNewer, OnlyLeft, OnlyRight, RightNewer};
    for row in rows {
        row.action = match (direction, row.relation) {
            (Direction::Both, OnlyLeft | LeftNewer) => Action::CopyRight,
            (Direction::Both, OnlyRight | RightNewer) => Action::CopyLeft,
            (Direction::ToRight, OnlyLeft | LeftNewer | RightNewer | Differs) => Action::CopyRight,
            (Direction::ToLeft, OnlyRight | LeftNewer | RightNewer | Differs) => Action::CopyLeft,
            (Direction::ToRight, OnlyRight) if delete_extra => Action::RecycleRight,
            (Direction::ToLeft, OnlyLeft) if delete_extra => Action::RecycleLeft,
            _ => Action::Nothing,
        };
    }
}

/// Führt die Aktionen aus. Liefert auch, was nicht in den Papierkorb passt.
pub fn apply(rows: &[Row], ctl: &Control) -> (Report, Vec<Problem>) {
    let mut report = Report::default();
    let planned = || rows.iter().filter(|r| r.action != Action::Nothing);
    let copies = || planned().filter(|r| matches!(r.action, Action::CopyLeft | Action::CopyRight));
    ctl.items_total.store(copies().count() as u64, Relaxed);
    ctl.bytes_total.store(copies().filter_map(Row::subject).map(|i| i.size).sum(), Relaxed);

    let mut finished = 0;
    for row in copies() {
        if ctl.is_cancelled() {
            break;
        }
        let Some(source) = row.subject() else { continue };
        let (dest, target) = if row.action == Action::CopyRight {
            (&row.right_dir, &row.right)
        } else {
            (&row.left_dir, &row.left)
        };
        let before = ctl.bytes_done.load(Relaxed);
        if still_as_seen(row) {
            let request = Request {
                kind: Kind::Copy,
                sources: vec![source.path.clone()],
                dest_dir: dest.clone(),
                always_copy: false,
            };
            let mut unexpected = false;
            // Ersetzen darf er nur die Datei, die in der Liste stand.
            let mut ask = |c: &transfer::Conflict| {
                let planned = target.as_ref().is_some_and(|t| {
                    c.source.path == source.path && c.target.size == t.size && c.target.modified == t.modified
                });
                unexpected |= !planned;
                Some(Answer {
                    choice: if planned { Choice::Overwrite } else { Choice::Skip },
                    for_all: false,
                })
            };
            let one = transfer::run_uncounted(&request, ctl, &mut ask);
            report.done += one.done;
            report.problems.extend(one.problems);
            if unexpected {
                report.problems.push(changed(&source.path));
            }
        } else {
            report.skipped += 1;
            report.problems.push(changed(&source.path));
        }
        finished += 1;
        ctl.bytes_done.store(before + source.size, Relaxed);
        ctl.items_done.store(finished, Relaxed);
    }
    report.cancelled = ctl.is_cancelled();
    if report.cancelled {
        return (report, Vec::new());
    }

    let mut unwanted = Vec::new();
    for row in planned().filter(|r| matches!(r.action, Action::RecycleLeft | Action::RecycleRight)) {
        let Some(info) = row.subject() else { continue };
        if still_as_seen(row) {
            unwanted.push(info.path.clone());
        } else {
            report.skipped += 1;
            report.problems.push(changed(&info.path));
        }
    }
    if unwanted.is_empty() {
        return (report, Vec::new());
    }
    ctl.bytes_total.store(0, Relaxed);
    ctl.items_done.store(0, Relaxed);
    let bin = delete::recycle(&unwanted, ctl);
    report.done += bin.report.done;
    report.problems.extend(bin.report.problems);
    report.cancelled = bin.report.cancelled;
    (report, bin.not_recyclable)
}

fn changed(path: &Path) -> Problem {
    Problem::new(path, "Hat sich seit dem Vergleich geändert und wurde darum übersprungen.")
}

/// Sind beide Seiten noch so wie beim Vergleich?
fn still_as_seen(row: &Row) -> bool {
    let name = row
        .left
        .as_ref()
        .or(row.right.as_ref())
        .and_then(|i| i.path.file_name())
        .unwrap_or_default();
    [(&row.left, &row.left_dir), (&row.right, &row.right_dir)]
        .into_iter()
        .all(|(info, dir)| match info {
            None => matches!(sys::exists(&dir.join(name)), Ok(false)),
            Some(i) => sys::meta(&i.path).is_ok_and(|m| {
                sys::is_dir_like(&m) == i.is_dir
                    && !sys::is_link(&m)
                    && (i.is_dir || (m.len() == i.size && m.modified().ok() == i.modified))
            }),
        })
}
