//! Mehrere Einträge eines Ordners auf einmal umbenennen.
//!
//! [`plan`] berechnet nur die Vorschau, [`run`] führt sie aus. Überschrieben
//! wird nie, auch nicht, wenn sich der Ordner dazwischen ändert.

use crate::error::{describe, Problem};
use crate::transfer::{Control, Phase, Report};
use crate::{format, names, sys};
use regex::{NoExpand, RegexBuilder};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Case {
    #[default]
    Keep,
    Lower,
    Upper,
    /// Jedes Wort beginnt groß.
    Words,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub search: String,
    pub replace: String,
    pub regex: bool,
    pub match_case: bool,
    /// Vorlage mit `{name}`, `{nr}`, `{datum}` und `{zeit}`.
    pub template: String,
    pub start: u32,
    pub step: u32,
    pub digits: usize,
    pub case: Case,
    /// Die Endung mitbearbeiten statt sie unverändert zu lassen.
    pub with_extension: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            search: String::new(),
            replace: String::new(),
            regex: false,
            match_case: false,
            template: "{name}".into(),
            start: 1,
            step: 1,
            digits: 2,
            case: Case::Keep,
            with_extension: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Item {
    pub name: String,
    pub is_dir: bool,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub new: String,
    pub error: Option<String>,
}

/// Neue Namen für alle Einträge. `others` sind die übrigen Namen im Ordner.
/// Ein ungültiges Suchmuster verhindert die ganze Vorschau.
pub fn plan(items: &[Item], others: &[String], rules: &Rules) -> Result<Vec<Row>, String> {
    let pattern = if rules.search.is_empty() {
        None
    } else {
        let source = if rules.regex {
            rules.search.clone()
        } else {
            regex::escape(&rules.search)
        };
        let built = RegexBuilder::new(&source).case_insensitive(!rules.match_case).build();
        Some(built.map_err(|_| "Das Suchmuster ist kein gültiger regulärer Ausdruck.".to_owned())?)
    };
    let mut rows: Vec<Row> = items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let (stem, ext) = match item.name.rfind('.') {
                Some(dot) if dot > 0 && !item.is_dir && !rules.with_extension => item.name.split_at(dot),
                _ => (item.name.as_str(), ""),
            };
            let name = match &pattern {
                None => stem.to_owned(),
                Some(p) if rules.regex => p.replace_all(stem, rules.replace.as_str()).into_owned(),
                Some(p) => p.replace_all(stem, NoExpand(&rules.replace)).into_owned(),
            };
            let number = u64::from(rules.start) + i as u64 * u64::from(rules.step);
            let new = change_case(&fill(&rules.template, &name, number, rules.digits, item.modified), rules.case);
            let new = new + ext;
            Row {
                error: if new == item.name { None } else { names::validate(&new).err() },
                new,
            }
        })
        .collect();

    // Windows unterscheidet nicht nach Groß- und Kleinschreibung.
    let mut count: HashMap<String, u32> = HashMap::new();
    for row in &rows {
        *count.entry(row.new.to_lowercase()).or_default() += 1;
    }
    let others: HashSet<String> = others.iter().map(|n| n.to_lowercase()).collect();
    for (row, item) in rows.iter_mut().zip(items) {
        let key = row.new.to_lowercase();
        if row.error.is_some() {
            continue;
        }
        if count[&key] > 1 {
            row.error = Some("Diesen Namen bekämen mehrere Einträge.".into());
        } else if others.contains(&key) && row.new != item.name {
            row.error = Some("Diesen Namen gibt es im Ordner schon.".into());
        }
    }
    Ok(rows)
}

/// Setzt die Platzhalter ein. Eingesetzter Text wird nicht noch einmal
/// durchsucht, ein `{nr}` im alten Namen bleibt also stehen.
fn fill(template: &str, name: &str, number: u64, digits: usize, modified: Option<SystemTime>) -> String {
    let local = modified.and_then(format::to_local);
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('}') else { break };
        match &rest[..=end] {
            "{name}" => out.push_str(name),
            "{nr}" => out.push_str(&format!("{number:0digits$}")),
            "{datum}" => {
                if let Some([y, m, d, ..]) = local {
                    out.push_str(&format!("{y:04}-{m:02}-{d:02}"));
                }
            }
            "{zeit}" => {
                if let Some([.., h, m, s]) = local {
                    out.push_str(&format!("{h:02}-{m:02}-{s:02}"));
                }
            }
            other => out.push_str(other),
        }
        rest = &rest[end + 1..];
    }
    out + rest
}

fn change_case(text: &str, case: Case) -> String {
    match case {
        Case::Keep => text.to_owned(),
        Case::Lower => text.to_lowercase(),
        // Das große ẞ, damit aus „Straße“ nicht „STRASSE“ wird.
        Case::Upper => text
            .chars()
            .flat_map(|c| if c == 'ß' { vec!['ẞ'] } else { c.to_uppercase().collect() })
            .collect(),
        Case::Words => {
            let mut inside = false;
            text.chars()
                .flat_map(|c| {
                    let first = !inside;
                    inside = c.is_alphanumeric() || (inside && matches!(c, '\'' | '’'));
                    if first {
                        c.to_uppercase().collect::<Vec<_>>()
                    } else {
                        c.to_lowercase().collect()
                    }
                })
                .collect()
        }
    }
}

/// Führt die Umbenennungen aus. Ketten und Ringtausch (a→b, b→a) gehen, weil
/// jeder Name erst frei gemacht wird, bevor ein anderer ihn bekommt.
pub fn run(jobs: &[(PathBuf, String)], ctl: &Control) -> Report {
    let mut report = Report::default();
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let targets: Vec<PathBuf> = jobs.iter().map(|(p, n)| p.with_file_name(n)).collect();
    // Wo jeder Eintrag gerade liegt; im Ringtausch vorübergehend woanders.
    let mut current: Vec<PathBuf> = jobs.iter().map(|(p, _)| p.clone()).collect();
    let by_source: HashMap<String, usize> = jobs.iter().enumerate().map(|(i, (p, _))| (key(p), i)).collect();
    let mut done = vec![false; jobs.len()];
    ctl.items_total.store(jobs.len() as u64, Relaxed);

    for start in 0..jobs.len() {
        // Wer belegt meinen Namen? Der muss zuerst weg.
        let mut chain = Vec::new();
        let mut next = Some(start);
        while let Some(i) = next.filter(|i| !done[*i]) {
            if ctl.is_cancelled() {
                report.cancelled = true;
                return report;
            }
            if chain.contains(&i) {
                // Ring: diesen Eintrag kurz beiseitelegen. Der Name bleibt
                // sichtbar und erkennbar, falls das Programm jetzt endet.
                match names::free_name(&current[i], true).and_then(|side| {
                    sys::rename(&current[i], &side, false)?;
                    Ok(side)
                }) {
                    Ok(side) => current[i] = side,
                    Err(e) => report.problems.push(Problem::io(&current[i], &e)),
                }
                break;
            }
            chain.push(i);
            next = by_source.get(&key(&targets[i])).copied().filter(|j| *j != i);
        }
        for i in chain.into_iter().rev() {
            done[i] = true;
            ctl.set_state(Phase::Working, &jobs[i].0);
            ctl.items_done.fetch_add(1, Relaxed);
            let result = names::validate(&jobs[i].1)
                .and_then(|()| sys::rename(&current[i], &targets[i], false).map_err(|e| describe(&e)));
            match result {
                Ok(()) => report.done += 1,
                Err(mut message) => {
                    if current[i] != jobs[i].0 && sys::rename(&current[i], &jobs[i].0, false).is_err() {
                        message += &format!(
                            " Der Eintrag heißt jetzt „{}“.",
                            current[i].file_name().unwrap_or_default().to_string_lossy()
                        );
                    }
                    report.problems.push(Problem::new(&jobs[i].0, message));
                }
            }
        }
    }
    report
}
