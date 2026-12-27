//! Führt lange Aktionen in Hintergrund-Threads aus.

use crate::archive::{self, Extract};
use crate::sync::{self, Row};
use crate::{batch, delete};
use crate::error::Problem;
use crate::transfer::{self, Answer, Conflict, Control, Kind, Report, Request};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum Task {
    Transfer(Request),
    Recycle(Vec<PathBuf>),
    DeleteForever(Vec<PathBuf>),
    Extract(Extract),
    Zip { sources: Vec<PathBuf>, target: PathBuf },
    Rename(Vec<(PathBuf, String)>),
    Sync(Vec<Row>),
}

impl Task {
    pub fn title(&self) -> &'static str {
        match self {
            Task::Transfer(r) if r.kind == Kind::Copy => "Kopieren",
            Task::Transfer(_) => "Verschieben",
            Task::Recycle(_) => "In den Papierkorb",
            Task::DeleteForever(_) => "Endgültig löschen",
            Task::Extract(_) => "Entpacken",
            Task::Zip { .. } => "ZIP erstellen",
            Task::Rename(_) => "Umbenennen",
            Task::Sync(_) => "Abgleichen",
        }
    }

    /// Einträge, die der Auftrag verschieben, umbenennen oder löschen könnte.
    pub fn touched(&self) -> Vec<PathBuf> {
        match self {
            Task::Transfer(r) if r.kind == Kind::Move => r.sources.clone(),
            Task::Recycle(p) | Task::DeleteForever(p) => p.clone(),
            Task::Rename(jobs) => jobs.iter().map(|(p, _)| p.clone()).collect(),
            Task::Sync(rows) => rows.iter().filter_map(|r| r.subject()).map(|i| i.path.clone()).collect(),
            Task::Transfer(_) | Task::Extract(_) | Task::Zip { .. } => Vec::new(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub report: Report,
    /// Nur beim Papierkorb: hier muss der Benutzer entscheiden.
    pub not_recyclable: Vec<Problem>,
}

/// Ein laufender Auftrag, aus Sicht der Oberfläche.
pub struct Job {
    pub title: &'static str,
    pub control: Arc<Control>,
    pub conflicts: Receiver<Conflict>,
    /// `None` als Antwort bricht ab.
    pub answers: Sender<Option<Answer>>,
    pub outcome: Receiver<Outcome>,
}

/// `wake` wird gerufen, sobald eine Frage oder das Ergebnis bereitliegt.
pub fn start(task: Task, wake: impl Fn() + Send + 'static) -> Job {
    let control = Arc::new(Control::default());
    let (conflict_tx, conflicts) = channel();
    let (answers, answer_rx) = channel::<Option<Answer>>();
    let (outcome_tx, outcome) = channel();
    let title = task.title();
    let ctl = control.clone();
    std::thread::spawn(move || {
        let plain = |report| Outcome {
            report,
            not_recyclable: Vec::new(),
        };
        let mut ask = |conflict: &Conflict| {
            conflict_tx.send(conflict.clone()).ok()?;
            wake();
            answer_rx.recv().ok().flatten()
        };
        let work = || match task {
            Task::Transfer(request) => plain(transfer::run(&request, &ctl, &mut ask)),
            Task::Extract(request) => plain(archive::extract(&request, &ctl, &mut ask)),
            Task::Zip { sources, target } => plain(archive::create(&sources, &target, &ctl)),
            Task::Rename(jobs) => plain(batch::run(&jobs, &ctl)),
            Task::Sync(rows) => {
                let (report, not_recyclable) = sync::apply(&rows, &ctl);
                Outcome { report, not_recyclable }
            }
            Task::Recycle(paths) => {
                let r = delete::recycle(&paths, &ctl);
                Outcome {
                    report: r.report,
                    not_recyclable: r.not_recyclable,
                }
            }
            Task::DeleteForever(paths) => plain(delete::delete_forever(&paths, &ctl)),

        };
        let result = catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Outcome {
            report: Report {
                problems: vec![Problem::new(
                    PathBuf::new(),
                    "Interner Fehler. Der Vorgang wurde angehalten, bitte das Ergebnis prüfen.",
                )],
                ..Report::default()
            },
            not_recyclable: Vec::new(),
        });
        let _ = outcome_tx.send(result);
        wake();
    });
    Job {
        title,
        control,
        conflicts,
        answers,
        outcome,
    }
}
