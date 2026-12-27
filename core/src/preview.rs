//! Vorschau für Bilder, PDF und Text. Bilder und PDF übernimmt Windows
//! selbst, dafür ist keine zusätzliche DLL nötig.

use crate::error::describe;
use crate::viewer::{self, Document};
use crate::{archive, format, sys};
use std::fs;
use std::path::Path;
use windows::core::{Error, Result as WinResult};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};

/// Größere Bilder und PDFs würden zu viel Speicher belegen.
const LIMIT: u64 = 256 << 20;

pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// RGBA, je 8 Bit, Deckkraft nicht eingerechnet.
    pub pixels: Vec<u8>,
}

pub enum Preview {
    Image {
        picture: Picture,
        /// Maße des Originals, die Vorschau ist oft kleiner.
        original: (u32, u32),
    },
    Pdf {
        picture: Picture,
        page: u32,
        pages: u32,
    },
    Text(Document),
    Folder,
}

/// Bildformate, die Windows lesen kann. Groß- und Kleinschreibung ist egal.
pub fn is_image(ext: &str) -> bool {
    const KNOWN: [&str; 14] = [
        "jpg", "jpeg", "jfif", "png", "gif", "bmp", "ico", "tif", "tiff", "webp", "heic", "heif", "avif", "jxr",
    ];
    KNOWN.iter().any(|k| ext.eq_ignore_ascii_case(k))
}

/// `page` zählt ab 0 und gilt nur für PDF. `max` ist die längste Seite in Pixeln.
pub fn load(path: &Path, page: u32, max: u32) -> Result<Preview, String> {
    match fs::metadata(sys::long(path)) {
        Ok(m) if m.is_dir() => return Ok(Preview::Folder),
        Ok(m) if sys::is_cloud_only(&m) => {
            return Err("Die Datei liegt nur in der Cloud. Enter öffnet sie und lädt sie dabei herunter.".into())
        }
        _ => {}
    }
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let image = is_image(&ext);
    if !image && ext != "pdf" {
        return viewer::load(path).map(Preview::Text);
    }
    let (bytes, size) = archive::read_start(path, LIMIT).map_err(|e| describe(&e))?;
    if size > LIMIT {
        return Err(format!("Die Datei ist mit {} zu groß für die Vorschau.", format::size(size)));
    }
    if image {
        image_preview(&bytes, max).map_err(|e| {
            format!("Windows kann dieses Bild nicht anzeigen. Es ist beschädigt, oder der passende Codec fehlt.\n\n{}", e.message())
        })
    } else {
        pdf_preview(&bytes, page, max).map_err(|e| {
            // Falsches oder fehlendes Passwort.
            if e.code().0 as u32 == 0x8007_052B {
                "Das PDF ist mit einem Passwort geschützt.".into()
            } else {
                format!("Windows kann dieses PDF nicht anzeigen. Vermutlich ist es beschädigt.\n\n{}", e.message())
            }
        })
    }
}

fn stream_of(bytes: &[u8]) -> WinResult<InMemoryRandomAccessStream> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    for chunk in bytes.chunks(1 << 24) {
        writer.WriteBytes(chunk)?;
        writer.StoreAsync()?.join()?;
    }
    writer.DetachStream()?;
    stream.Seek(0)?;
    Ok(stream)
}

fn decode(stream: &InMemoryRandomAccessStream, max: u32) -> WinResult<(Picture, (u32, u32))> {
    let decoder = BitmapDecoder::CreateAsync(stream)?.join()?;
    let (w, h) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
    let original = (decoder.OrientedPixelWidth()?, decoder.OrientedPixelHeight()?);
    let scale = (f64::from(max) / f64::from(w.max(h).max(1))).min(1.0);
    let scaled = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(scaled(w))?;
    transform.SetScaledHeight(scaled(h))?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::ColorManageToSRgb,
        )?
        .join()?
        .DetachPixelData()?
        .to_vec();
    // Hochkant fotografierte Bilder sind jetzt gedreht.
    let turned = original.0 != w;
    let (width, height) = if turned { (scaled(h), scaled(w)) } else { (scaled(w), scaled(h)) };
    if pixels.len() != width as usize * height as usize * 4 {
        return Err(Error::empty());
    }
    Ok((Picture { width, height, pixels }, original))
}

fn image_preview(bytes: &[u8], max: u32) -> WinResult<Preview> {
    let (picture, original) = decode(&stream_of(bytes)?, max)?;
    Ok(Preview::Image { picture, original })
}

fn pdf_preview(bytes: &[u8], page: u32, max: u32) -> WinResult<Preview> {
    let document = PdfDocument::LoadFromStreamAsync(&stream_of(bytes)?)?.join()?;
    let pages = document.PageCount()?;
    let page = page.min(pages.saturating_sub(1));
    let sheet = document.GetPage(page)?;
    let size = sheet.Size()?;
    let options = PdfPageRenderOptions::new()?;
    if size.Width >= size.Height {
        options.SetDestinationWidth(max)?;
    } else {
        options.SetDestinationHeight(max)?;
    }
    let out = InMemoryRandomAccessStream::new()?;
    sheet.RenderWithOptionsToStreamAsync(&out, &options)?.join()?;
    out.Seek(0)?;
    let (picture, _) = decode(&out, max)?;
    Ok(Preview::Pdf { picture, page, pages })
}
