//! Side-by-side PDF script viewer backed by Windows' built-in WinRT
//! `Windows.Data.Pdf.PdfDocument` renderer (`#[cfg(target_os = "windows")]`),
//! requiring zero external DLLs or C++ runtimes.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

struct RenderedPage {
    path: PathBuf,
    page_1based: u32,
    total_pages: u32,
    zoom_pct: u16,
    image: ColorImage,
}

enum PdfOutcome {
    Ready(RenderedPage),
    Error(String),
}

pub struct PdfViewerState {
    pub path: Option<PathBuf>,
    pub page: u32,
    pub total_pages: u32,
    pub zoom_pct: u16,
    pub loading: bool,
    pub error: Option<String>,
    pub texture: Option<TextureHandle>,
    rendered_key: Option<(PathBuf, u32, u16)>,
    rx: Option<Receiver<PdfOutcome>>,
}

impl Default for PdfViewerState {
    fn default() -> Self {
        Self {
            path: None,
            page: 1,
            total_pages: 0,
            zoom_pct: 110,
            loading: false,
            error: None,
            texture: None,
            rendered_key: None,
            rx: None,
        }
    }
}

impl PdfViewerState {
    pub fn open_file(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.path = Some(path);
        self.page = 1;
        self.total_pages = 0;
        self.error = None;
        self.rendered_key = None;
        self.request_render(ctx);
    }

    pub fn goto_page(&mut self, page: u32, ctx: &egui::Context) {
        let clamped = if self.total_pages > 0 {
            page.clamp(1, self.total_pages)
        } else {
            page.max(1)
        };
        if self.page != clamped {
            self.page = clamped;
            self.request_render(ctx);
        } else if self.path.is_some() && self.rendered_key.is_none() {
            self.request_render(ctx);
        }
    }

    pub fn set_zoom(&mut self, zoom_pct: u16, ctx: &egui::Context) {
        let clamped = zoom_pct.clamp(60, 220);
        if self.zoom_pct != clamped {
            self.zoom_pct = clamped;
            self.request_render(ctx);
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else {
            return;
        };
        while let Ok(outcome) = rx.try_recv() {
            self.loading = false;
            match outcome {
                PdfOutcome::Ready(page) => {
                    self.total_pages = page.total_pages.max(1);
                    if self.page > self.total_pages {
                        self.page = self.total_pages;
                    }
                    self.error = None;
                    self.rendered_key = Some((page.path, page.page_1based, page.zoom_pct));
                    let handle =
                        ctx.load_texture("soundy_pdf_page", page.image, TextureOptions::LINEAR);
                    self.texture = Some(handle);
                }
                PdfOutcome::Error(err) => {
                    self.error = Some(err);
                }
            }
        }
    }

    fn request_render(&mut self, ctx: &egui::Context) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let key = (path.clone(), self.page.max(1), self.zoom_pct);
        if self.rendered_key.as_ref() == Some(&key) {
            return;
        }
        let page_num = self.page.max(1);
        let zoom = self.zoom_pct;
        let ctx_c = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.loading = true;

        std::thread::Builder::new()
            .name("soundy-pdf-render".to_string())
            .spawn(move || {
                let res = render_pdf_page(&path, page_num, zoom);
                let _ = tx.send(match res {
                    Ok((total_pages, image)) => PdfOutcome::Ready(RenderedPage {
                        path,
                        page_1based: page_num,
                        total_pages,
                        zoom_pct: zoom,
                        image,
                    }),
                    Err(err) => PdfOutcome::Error(err),
                });
                ctx_c.request_repaint();
            })
            .ok();
    }
}

#[cfg(target_os = "windows")]
fn render_pdf_page(path: &Path, page_1based: u32, zoom_pct: u16) -> Result<(u32, ColorImage), String> {
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };

    let pdf_bytes = std::fs::read(path)
        .map_err(|e| format!("Could not read PDF {}: {e}", path.display()))?;
    let stream = InMemoryRandomAccessStream::new()
        .map_err(|e| format!("PDF stream init failed: {e}"))?;
    {
        let out = stream
            .GetOutputStreamAt(0)
            .map_err(|e| format!("PDF output stream failed: {e}"))?;
        let writer = DataWriter::CreateDataWriter(&out)
            .map_err(|e| format!("PDF writer failed: {e}"))?;
        writer
            .WriteBytes(&pdf_bytes)
            .map_err(|e| format!("PDF write failed: {e}"))?;
        writer
            .StoreAsync()
            .map_err(|e| format!("PDF store failed: {e}"))?
            .join()
            .map_err(|e| format!("PDF flush failed: {e}"))?;
        stream.Seek(0).map_err(|e| format!("PDF seek failed: {e}"))?;
    }

    let doc = PdfDocument::LoadFromStreamAsync(&stream)
        .map_err(|e| format!("Could not open PDF: {e}"))?
        .join()
        .map_err(|e| format!("Invalid or encrypted PDF: {e}"))?;

    let total_pages = doc
        .PageCount()
        .map_err(|e| format!("Could not read page count: {e}"))?;
    if total_pages == 0 {
        return Err("PDF contains 0 pages".to_string());
    }
    let idx = page_1based.saturating_sub(1).min(total_pages - 1);
    let page = doc
        .GetPage(idx)
        .map_err(|e| format!("Could not open page {}: {e}", idx + 1))?;

    let target_w = ((920u32).saturating_mul(zoom_pct as u32) / 100).clamp(480, 2200);
    let opts = PdfPageRenderOptions::new().map_err(|e| format!("PDF options failed: {e}"))?;
    let _ = opts.SetDestinationWidth(target_w);

    let img_stream = InMemoryRandomAccessStream::new()
        .map_err(|e| format!("Image buffer failed: {e}"))?;
    page.RenderWithOptionsToStreamAsync(&img_stream, &opts)
        .map_err(|e| format!("PDF render start failed: {e}"))?
        .join()
        .map_err(|e| format!("PDF page render failed: {e}"))?;

    let size = img_stream
        .Size()
        .map_err(|e| format!("Rendered stream size error: {e}"))?;
    let len = size.min(64 * 1024 * 1024) as u32;
    let mut png_bytes = vec![0u8; len as usize];
    {
        let input = img_stream
            .GetInputStreamAt(0)
            .map_err(|e| format!("Rendered read stream error: {e}"))?;
        let reader = DataReader::CreateDataReader(&input)
            .map_err(|e| format!("DataReader failed: {e}"))?;
        reader
            .LoadAsync(len)
            .map_err(|e| format!("DataReader load failed: {e}"))?
            .join()
            .map_err(|e| format!("DataReader join failed: {e}"))?;
        reader
            .ReadBytes(&mut png_bytes)
            .map_err(|e| format!("ReadBytes failed: {e}"))?;
    }

    let mut decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("PNG decode header failed: {e}"))?;
    let mut raw = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader
        .next_frame(&mut raw)
        .map_err(|e| format!("PNG decode frame failed: {e}"))?;
    let rgba_slice = &raw[..info.buffer_size()];
    let image = match info.color_type {
        png::ColorType::Rgba => {
            ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], rgba_slice)
        }
        png::ColorType::Rgb => {
            ColorImage::from_rgb([info.width as usize, info.height as usize], rgba_slice)
        }
        png::ColorType::GrayscaleAlpha => {
            let mut rgba = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in rgba_slice.chunks_exact(2) {
                rgba.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &rgba)
        }
        png::ColorType::Grayscale => {
            let mut rgba = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in rgba_slice {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
            ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &rgba)
        }
        _ => return Err("Unsupported PNG pixel layout from PDF renderer".to_string()),
    };
    Ok((total_pages, image))
}

#[cfg(not(target_os = "windows"))]
fn render_pdf_page(_path: &Path, _page_1based: u32, _zoom_pct: u16) -> Result<(u32, ColorImage), String> {
    Err("Side-by-side PDF rendering uses Windows native WinRT PDF support on Windows.".to_string())
}
