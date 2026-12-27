//! Kleine Bilder und Programmsymbole in der Dateiliste. Geladen wird nur, was gerade zu sehen ist.

use crate::app::Msg;
use duo_core::preview::Picture;
use duo_core::thumbnail;
use eframe::egui::{self, vec2, ColorImage, TextureHandle, TextureOptions, Vec2};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// Größte Fläche eines Bilds in der Zeile, in Punkten.
pub const SIZE: Vec2 = vec2(28.0, 21.0);
const WORKERS: usize = 3;
/// Mehr Bilder bleiben nicht im Speicher.
const KEEP: usize = 800;
/// Ohne Bild nach dieser Zeit noch einmal nachsehen: Eine Datei aus der Cloud
/// kann inzwischen da sein.
const RETRY: Duration = Duration::from_secs(20);

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// Verkleinertes Bild.
    Picture(File),
    /// Symbol für alle Dateien mit dieser Endung, kleingeschrieben.
    Type(String),
    /// Datei mit eigenem Symbol, zum Beispiel ein Programm.
    Own(File),
    /// Laufwerk oder Ordner in der Leiste oben.
    Place(PathBuf),
    Network,
}

/// Ändert sich die Datei, ändert sich auch das.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct File {
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

struct Slot {
    picture: Result<TextureHandle, Instant>,
    frame: u64,
}

#[derive(Default)]
struct Queue {
    wanted: Vec<Key>,
    busy: HashSet<Key>,
    pixels: (u32, u32),
    closed: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Thumbs {
    shared: Arc<Shared>,
    slots: HashMap<Key, Slot>,
    wanted: Vec<Key>,
    frame: u64,
    running: bool,
    tx: Sender<Msg>,
}

impl Thumbs {
    pub fn new(tx: Sender<Msg>) -> Self {
        Self {
            shared: Arc::default(),
            slots: HashMap::new(),
            wanted: Vec::new(),
            frame: 0,
            running: false,
            tx,
        }
    }

    /// Bild für eine sichtbare Zeile. Fehlt es noch, wird es vorgemerkt.
    pub fn get(&mut self, key: Key) -> Option<TextureHandle> {
        if let Some(slot) = self.slots.get_mut(&key) {
            slot.frame = self.frame;
            match &slot.picture {
                Ok(texture) => return Some(texture.clone()),
                Err(at) if at.elapsed() < RETRY => return None,
                Err(_) => {}
            }
        }
        self.wanted.push(key);
        None
    }

    /// Nach dem Zeichnen aufrufen: Weggescrolltes fällt aus der Warteschlange.
    pub fn end_frame(&mut self, ctx: &egui::Context) {
        if self.slots.len() > KEEP {
            let frame = self.frame;
            self.slots.retain(|_, s| s.frame == frame);
        }
        self.frame += 1;
        let mut wanted = std::mem::take(&mut self.wanted);
        if !self.running {
            if wanted.is_empty() {
                return;
            }
            self.running = true;
            for _ in 0..WORKERS {
                let (shared, tx, ctx) = (self.shared.clone(), self.tx.clone(), ctx.clone());
                std::thread::spawn(move || work(&shared, &tx, &ctx));
            }
        }
        // Die Threads nehmen von hinten, oben Stehendes soll zuerst kommen.
        wanted.reverse();
        let pixels = SIZE * ctx.pixels_per_point();
        let mut queue = self.shared.lock();
        wanted.retain(|k| !queue.busy.contains(k));
        queue.pixels = (pixels.x.ceil() as u32, pixels.y.ceil() as u32);
        queue.wanted = wanted;
        if !queue.wanted.is_empty() {
            self.shared.wake.notify_all();
        }
    }

    pub fn accept(&mut self, key: Key, picture: Option<Picture>, ctx: &egui::Context) {
        self.shared.lock().busy.remove(&key);
        let picture = picture
            .map(|p| {
                let image = ColorImage::from_rgba_unmultiplied([p.width as usize, p.height as usize], &p.pixels);
                ctx.load_texture("kleinbild", image, TextureOptions::LINEAR)
            })
            .ok_or_else(Instant::now);
        self.slots.insert(key, Slot { picture, frame: self.frame });
    }

    #[cfg(test)]
    pub fn loaded(&self, kind: impl Fn(&Key) -> bool) -> usize {
        self.slots.iter().filter(|(k, s)| kind(k) && s.picture.is_ok()).count()
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.wake.notify_all();
    }
}

fn work(shared: &Shared, tx: &Sender<Msg>, ctx: &egui::Context) {
    loop {
        let mut queue = shared.lock();
        let (key, (width, height)) = loop {
            if queue.closed {
                return;
            }
            if let Some(key) = queue.wanted.pop() {
                queue.busy.insert(key.clone());
                break (key, queue.pixels);
            }
            queue = shared.wake.wait(queue).unwrap_or_else(PoisonError::into_inner);
        };
        drop(queue);
        let picture = std::panic::catch_unwind(|| match &key {
            Key::Picture(file) => thumbnail::load(&file.path, width, height),
            Key::Type(ext) => thumbnail::type_icon(ext),
            Key::Own(file) => thumbnail::file_icon(&file.path),
            Key::Place(path) => thumbnail::place_icon(path),
            Key::Network => thumbnail::network_icon(),
        })
        .unwrap_or_default();
        if tx.send(Msg::Thumb(key, picture)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}