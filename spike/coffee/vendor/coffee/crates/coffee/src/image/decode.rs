//! Decoding image files and bytes with ImageIO at the pixel size they're drawn.

use super::Decoded;
use crate::sys::imageio::{ImageSource, PdfPage};
use std::borrow::Cow;

/// The pixel size of the image at `path`, EXIF orientation applied, read from its header
/// without decoding.
pub(crate) fn image_size(path: &str) -> Result<(u32, u32), String> {
    Ok(Input::Path(&checked_path(path)?).open(true)?.size())
}

/// `image_size` for encoded bytes in memory.
pub(super) fn bytes_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    Ok(Input::Bytes(bytes).open(false)?.size())
}

/// Decodes like `decode` and also returns the full-size pixel size (oriented).
pub(super) fn load_path(path: &str, max_pixel_size: u32, pixels: Vec<u8>) -> Result<(Decoded, (u32, u32)), String> {
    Input::Path(&checked_path(path)?).load(max_pixel_size, pixels)
}

/// `load_path` for bytes.
pub(super) fn load_bytes(bytes: &[u8], max_pixel_size: u32, pixels: Vec<u8>) -> Result<(Decoded, (u32, u32)), String> {
    Input::Bytes(bytes).load(max_pixel_size, pixels)
}

#[derive(Clone, Copy)]
enum Input<'a> {
    Path(&'a str),
    Bytes(&'a [u8]),
}

/// Keep the exact crop size until drawing: rounding to points is for layout only.
enum Header {
    Raster(ImageSource, (u32, u32)),
    Pdf(PdfPage, (f64, f64)),
}

impl Header {
    fn size(&self) -> (u32, u32) {
        match *self {
            Self::Raster(_, size) => size,
            Self::Pdf(_, (w, h)) => ((w.round() as u32).max(1), (h.round() as u32).max(1)),
        }
    }
}

impl Input<'_> {
    /// Only the header-only bytes API omits the ImageIO status on a bad header.
    fn open(self, report_status: bool) -> Result<Header, String> {
        let src = match self {
            Self::Path(p) if is_pdf_path(p) => return self.pdf(PdfPage::open(p)),
            Self::Bytes(b) if is_pdf_bytes(b) => return self.pdf(PdfPage::from_bytes(b)),
            Self::Path(p) => ImageSource::open(p),
            Self::Bytes(b) => ImageSource::from_bytes(b),
        }.ok_or_else(|| self.error(Failure::Open))?;
        let (w, h, orientation) = src.properties().ok_or_else(|| {
            self.error(Failure::Header(report_status.then(|| src.status())))
        })?;
        Ok(Header::Raster(src, if (5..=8).contains(&orientation) { (h, w) } else { (w, h) }))
    }

    fn pdf(self, page: Option<PdfPage>) -> Result<Header, String> {
        let page = page.ok_or_else(|| self.error(Failure::Pdf))?;
        let size = page.size().ok_or_else(|| self.error(Failure::NoSize))?;
        Ok(Header::Pdf(page, size))
    }

    fn load(self, long_edge: u32, pixels: Vec<u8>) -> Result<(Decoded, (u32, u32)), String> {
        let header = self.open(true)?;
        let size = header.size();
        let (width, height, pixels) = match header {
            Header::Raster(src, _) => {
                let image = src.thumbnail(long_edge).ok_or_else(|| self.error(Failure::Decode(src.status())))?;
                (image.width(), image.height(), image.to_bgra(pixels))
            }
            Header::Pdf(page, points @ (pw, ph)) => {
                let scale = if long_edge == 0 { 1.0 } else { long_edge as f64 / pw.max(ph) };
                let px = |n: f64| ((n * scale).round() as u32).clamp(1, super::MAX_PX);
                let (w, h) = (px(pw), px(ph));
                (w, h, page.render(w as usize, h as usize, points, pixels))
            }
        };
        let pixels = pixels.ok_or_else(|| self.error(Failure::Bitmap(width, height)))?;
        Ok((Decoded { width, height, pixels, texture: None }, size))
    }

    #[cold]
    fn error(self, mut failure: Failure) -> String {
        use std::fmt::Write;
        let mut msg = match self {
            Self::Path(path) => {
                if matches!(failure, Failure::Open | Failure::Header(_) | Failure::Pdf) && !std::path::Path::new(path).exists() {
                    PROBE_FIRST.set(true);
                    failure = Failure::Missing;
                }
                let extra = if matches!(failure, Failure::Missing) { ": no such file".len() } else { 80 };
                let mut msg = String::with_capacity(path.len() + extra);
                msg.push_str(path);
                msg
            }
            Self::Bytes(bytes) => {
                let mut msg = String::with_capacity(112);
                if is_pdf_bytes(bytes) {
                    msg.push_str("PDF data");
                } else {
                    write!(msg, "{} bytes of image data", bytes.len()).unwrap();
                }
                msg
            }
        };
        msg.push_str(": ");
        match failure {
            Failure::Missing => msg.push_str("no such file"),
            Failure::Open => msg.push_str(match self {
                Self::Path(_) => "ImageIO can't open it",
                Self::Bytes(_) => "ImageIO can't read them",
            }),
            Failure::Header(_) => msg.push_str("not an image ImageIO knows"),
            Failure::Decode(_) => msg.push_str("ImageIO couldn't decode it"),
            Failure::Pdf => msg.push_str("CoreGraphics can't read it as a PDF with a page"),
            Failure::NoSize => msg.push_str("its first page has no size"),
            Failure::Bitmap(w, h) => write!(msg, "CGBitmapContextCreate failed at {w}×{h}").unwrap(),
        }
        if let Failure::Header(Some(status)) | Failure::Decode(status) = failure {
            write!(msg, " (CGImageSourceGetStatus {status})").unwrap();
        }
        msg
    }
}

enum Failure {
    Missing,
    Open,
    Header(Option<i32>),
    Decode(i32),
    Pdf,
    NoSize,
    Bitmap(u32, u32),
}

thread_local! {
    static PROBE_FIRST: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

fn checked_path(path: &str) -> Result<Cow<'_, str>, String> {
    let full = if let Some(rest) = path.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        Cow::Owned(format!("{home}/{rest}"))
    } else {
        Cow::Borrowed(path)
    };
    if PROBE_FIRST.get() || full.ends_with('/') || full.ends_with("/.") || full.contains("/..") {
        let exists = std::path::Path::new(full.as_ref()).exists();
        PROBE_FIRST.set(!exists);
        if !exists {
            return Err(Input::Path(&full).error(Failure::Missing));
        }
    }
    Ok(full)
}

/// Whether `path` names a PDF, which draws at any size, rather than a raster that has one.
pub(crate) fn is_pdf_path(path: &str) -> bool {
    path.len() > 4 && path.as_bytes()[path.len() - 4..].eq_ignore_ascii_case(b".pdf")
}

/// Whether `bytes` are a PDF.
pub(crate) fn is_pdf_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(b"%PDF-")
}
