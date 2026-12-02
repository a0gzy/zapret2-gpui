//! Screenshot tour: `zapret2-egui --screenshot-tour <dir>` walks every page,
//! saves a PNG of each and exits. Used for README screenshots and visual
//! review; it never starts the bypass or any probe.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;

use super::pages::Page;

pub struct Tour {
    dir: PathBuf,
    index: usize,
    since: Instant,
    requested: bool,
}

impl Tour {
    pub fn from_args(args: &[String]) -> Option<Tour> {
        let pos = args.iter().position(|a| a == "--screenshot-tour")?;
        let dir = PathBuf::from(args.get(pos + 1)?);
        let _ = std::fs::create_dir_all(&dir);
        Some(Tour {
            dir,
            index: 0,
            since: Instant::now(),
            requested: false,
        })
    }

    pub fn page(&self) -> Page {
        Page::ALL.get(self.index).copied().unwrap_or(Page::Diagnostics)
    }

    /// The last step shows the classifier confirmation dialog (no network:
    /// the check itself starts only on its button).
    pub fn wants_dialog(&self) -> bool {
        self.index == Page::ALL.len()
    }

    /// The very last step shows the auto-tune window with sample data.
    pub fn wants_tune_demo(&self) -> bool {
        self.index == Page::ALL.len() + 1
    }

    /// How long a page gets to load before its screenshot: the DNS page
    /// waits for the adapter query, which goes through PowerShell.
    fn settle_time(&self) -> Duration {
        match self.page() {
            Page::Network if !self.wants_dialog() && !self.wants_tune_demo() => Duration::from_secs(9),
            _ => Duration::from_millis(2500),
        }
    }

    /// Drives the tour; returns the page to show this frame.
    pub fn step(&mut self, ctx: &egui::Context) -> Page {
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = shot {
            let name = format!("{:02}-{:?}.png", self.index + 1, self.page()).to_lowercase();
            let _ = save_png(&self.dir.join(name), &image);
            self.index += 1;
            self.requested = false;
            self.since = Instant::now();
            if self.index > Page::ALL.len() + 1 {
                std::process::exit(0);
            }
        } else if !self.requested && self.since.elapsed() > self.settle_time() {
            self.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        self.page()
    }
}

fn save_png(path: &Path, image: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = image.size;
    let mut raw = Vec::with_capacity((w * 4 + 1) * h);
    for row in image.pixels.chunks(w) {
        raw.push(0);
        for px in row {
            raw.extend_from_slice(&[px.r(), px.g(), px.b(), 255]);
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib_stored(&raw));
    chunk(&mut out, b"IEND", &[]);
    std::fs::File::create(path)?.write_all(&out)
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// zlib stream with uncompressed (stored) deflate blocks.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut blocks = data.chunks(65_535).peekable();
    if blocks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    while let Some(block) = blocks.next() {
        out.push(u8::from(blocks.peek().is_none()));
        let len = block.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}
