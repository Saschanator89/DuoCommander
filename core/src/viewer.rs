//! Lädt Dateien für den eingebauten Betrachter (F3).

use crate::archive;
use crate::error::describe;
use std::path::Path;

/// Mehr wird nicht geladen; die Oberfläche weist darauf hin.
pub const LIMIT: u64 = 8 << 20;
/// Längere Zeilen werden umbrochen, sonst wird die Anzeige sehr langsam.
const MAX_LINE: usize = 300;
pub const HEX_WIDTH: usize = 16;

pub struct Document {
    pub bytes: Vec<u8>,
    pub size: u64,
    pub encoding: &'static str,
    pub lines: Vec<String>,
    /// Enthält die Datei Binärdaten? Dann ist Hex die bessere Ansicht.
    pub binary: bool,
}

impl Document {
    pub fn truncated(&self) -> bool {
        self.size > self.bytes.len() as u64
    }

    pub fn hex_rows(&self) -> usize {
        self.bytes.len().div_ceil(HEX_WIDTH)
    }

    pub fn hex_row(&self, row: usize) -> String {
        use std::fmt::Write;
        let start = row * HEX_WIDTH;
        let chunk = &self.bytes[start..(start + HEX_WIDTH).min(self.bytes.len())];
        let mut out = format!("{start:08X}  ");
        for i in 0..HEX_WIDTH {
            match chunk.get(i) {
                Some(b) => {
                    let _ = write!(out, "{b:02X} ");
                }
                None => out.push_str("   "),
            }
            if i == HEX_WIDTH / 2 - 1 {
                out.push(' ');
            }
        }
        out.push(' ');
        out.extend(chunk.iter().map(|&b| {
            if (0x20..0x7F).contains(&b) {
                char::from(b)
            } else {
                '.'
            }
        }));
        out
    }
}

pub fn load(path: &Path) -> Result<Document, String> {
    let (bytes, size) = archive::read_start(path, LIMIT).map_err(|e| describe(&e))?;

    let (text, encoding) = decode(&bytes);
    let binary = encoding != "UTF-16" && bytes.iter().take(65_536).any(|b| *b == 0);
    Ok(Document {
        lines: split_lines(&text),
        size: size.max(bytes.len() as u64),
        encoding,
        binary,
        bytes,
    })
}

fn decode(bytes: &[u8]) -> (String, &'static str) {
    let utf16 = |rest: &[u8], read: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| read(*c)).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return (utf16(rest, u16::from_le_bytes), "UTF-16");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return (utf16(rest, u16::from_be_bytes), "UTF-16");
    }
    let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(rest) {
        Ok(t) => (t.to_owned(), "UTF-8"),
        // Am Ladelimit kann ein Zeichen durchgeschnitten sein.
        Err(e) if e.error_len().is_none() => (
            String::from_utf8_lossy(&rest[..e.valid_up_to()]).into_owned(),
            "UTF-8",
        ),
        Err(_) => (rest.iter().map(|b| windows_1252(*b)).collect(), "Windows-1252"),
    }
}

pub(crate) fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

fn split_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let clean: Vec<char> = line
            .chars()
            .flat_map(|c| match c {
                '\t' => vec![' '; 4],
                c if c.is_control() => vec!['·'],
                c => vec![c],
            })
            .collect();
        if clean.is_empty() {
            out.push(String::new());
        }
        out.extend(clean.chunks(MAX_LINE).map(|c| c.iter().collect::<String>()));
    }
    out
}
