//! The small pictures of the `preview` column of query tables: an image, or the first page
//! of a PDF. A worker makes each one, so a frame never reads a file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::{App, Context, RenderImage};
use rnote_core::{FileKind, QueryFile, QueryRow};
use rnote_pdf::{PdfService, TintMode};

use super::EditorView;
use super::blocks::resolve_vault_image;
use crate::board_view::card_tint;
use crate::pdf_view::render_image;
use crate::workspace::resolve_vault_pdf;

/// The longest side of a picture in image pixels, two for each point of its row.
const SIDE: u32 = 96;
/// The scale of a PDF page: the smallest that the PDF workers draw.
const PAGE_SCALE: f32 = 0.25;
/// The most bytes a decoder may take, so a huge image cannot fill the memory.
const DECODE_BYTES: u64 = 256 << 20;
/// More pictures than one screen holds.
const MAX_PREVIEWS: usize = 64;
/// The most pictures that are made at a time.
const MAX_BUSY: usize = 2;

#[derive(Clone)]
pub enum Preview {
    Loading,
    Shown(Arc<RenderImage>),
    /// An SVG file, which has no pixels to make small.
    Vector(PathBuf),
    /// The file has no picture, or it cannot be read.
    None,
}

/// A file by its path, and by its size and date, so a changed file is drawn again.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    path: String,
    size: u64,
    modified_ns: u128,
    tint: TintMode,
}

#[derive(Default)]
pub(super) struct Previews {
    /// The pictures with the frame that last drew each.
    made: HashMap<Key, (Preview, u64)>,
    frame: u64,
    busy: usize,
}

impl Previews {
    pub fn next_frame(&mut self) {
        self.frame += 1;
    }

    /// Drops the picture that was in view longest ago when the cache is full. False when
    /// this frame draws each one.
    fn make_room(&mut self, cx: &mut App) -> bool {
        if self.made.len() < MAX_PREVIEWS {
            return true;
        }
        let old = self.made.iter().filter(|(_, (_, used))| *used < self.frame);
        let Some(key) = old
            .min_by_key(|(_, (_, used))| *used)
            .map(|(k, _)| k.clone())
        else {
            return false;
        };
        if let Some((Preview::Shown(image), _)) = self.made.remove(&key) {
            cx.drop_image(image, None);
        }
        true
    }

    /// Drops every picture, from the GPU as well.
    pub fn release(&mut self, cx: &mut App) {
        for (_, (preview, _)) in self.made.drain() {
            if let Preview::Shown(image) = preview {
                cx.drop_image(image, None);
            }
        }
    }
}

fn image_preview(file: &Path) -> Result<Arc<RenderImage>, String> {
    let mut reader = image::ImageReader::open(file)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(DECODE_BYTES);
    reader.limits(limits);
    let small = reader
        .decode()
        .map_err(|e| e.to_string())?
        .thumbnail(SIDE, SIDE);
    let mut pixels = small.into_rgba8();
    // `RenderImage` keeps BGRA in a buffer that is named RGBA.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

fn make(
    root: &Path,
    path: &str,
    kind: FileKind,
    pdf: Option<&PdfService>,
    tint: TintMode,
) -> Option<Preview> {
    let image = match kind {
        FileKind::Image => {
            let file = resolve_vault_image(root, "", path)?;
            if file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
            {
                return Some(Preview::Vector(file));
            }
            image_preview(&file)
        }
        FileKind::Pdf => {
            let file = resolve_vault_pdf(root, path).ok()?;
            let page = pdf?.render_page(&file, 1, PAGE_SCALE, tint).ok()?;
            render_image(&page)
        }
        _ => return None,
    };
    image.ok().map(Preview::Shown)
}

impl EditorView {
    /// The pictures of `rows`, by path. A new one is asked for and draws when it is ready.
    pub(super) fn previews(
        &mut self,
        rows: &[QueryRow],
        cx: &mut Context<Self>,
    ) -> HashMap<String, Preview> {
        let Some(root) = self.embed.root.clone() else {
            return HashMap::new();
        };
        let tint = card_tint(cx);
        let mut out = HashMap::new();
        for row in rows {
            let Some(file) = &row.file else {
                continue;
            };
            let preview = self.preview(&root, &row.path, file, tint, cx);
            out.insert(row.path.clone(), preview);
        }
        out
    }

    fn preview(
        &mut self,
        root: &Path,
        path: &str,
        file: &QueryFile,
        tint: TintMode,
        cx: &mut Context<Self>,
    ) -> Preview {
        if !matches!(file.kind, FileKind::Image | FileKind::Pdf) {
            return Preview::None;
        }
        let key = Key {
            path: path.to_string(),
            size: file.size,
            modified_ns: file.modified_ns,
            tint,
        };
        let frame = self.previews.frame;
        if let Some((preview, used)) = self.previews.made.get_mut(&key) {
            *used = frame;
            return preview.clone();
        }
        // The end of one draws a frame, which asks for the next.
        if self.previews.busy >= MAX_BUSY || !self.previews.make_room(cx) {
            return Preview::Loading;
        }
        self.previews.busy += 1;
        self.previews
            .made
            .insert(key.clone(), (Preview::Loading, frame));
        let pdf = self.pdf.as_ref().map(|(service, _)| service.clone());
        let (root, kind): (PathBuf, FileKind) = (root.into(), file.kind);
        cx.spawn(async move |this, cx| {
            let path = key.path.clone();
            let made = cx
                .background_executor()
                .spawn(async move { make(&root, &path, kind, pdf.as_ref(), key.tint) })
                .await;
            this.update(cx, |this, cx| {
                this.previews.busy -= 1;
                if let Some((slot, _)) = this.previews.made.get_mut(&key) {
                    *slot = made.unwrap_or(Preview::None);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Preview::Loading
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_small_and_a_broken_or_outside_file_has_none() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        image::RgbaImage::from_pixel(400, 200, image::Rgba([255, 0, 0, 255]))
            .save(root.join("wide.png"))
            .unwrap();
        std::fs::write(root.join("broken.png"), "not a picture").unwrap();
        std::fs::write(root.join("line.svg"), "<svg/>").unwrap();
        let get = |path: &str| make(root, path, FileKind::Image, None, TintMode::Paper);
        let Some(Preview::Shown(shown)) = get("wide.png") else {
            panic!("no picture");
        };
        let size = shown.size(0);
        assert_eq!((size.width.0, size.height.0), (96, 48));
        assert_eq!(&shown.as_bytes(0).unwrap()[..4], [0, 0, 255, 255]);
        assert!(matches!(get("line.svg"), Some(Preview::Vector(_))));
        assert!(get("broken.png").is_none());
        assert!(get("../wide.png").is_none());
        assert!(make(root, "a.pdf", FileKind::Pdf, None, TintMode::Paper).is_none());
    }

    #[gpui_kit::test]
    fn a_full_cache_drops_the_oldest_picture_and_none_of_this_frame(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let key = |n: usize| Key {
            path: n.to_string(),
            size: 0,
            modified_ns: 0,
            tint: TintMode::Paper,
        };
        let mut previews = Previews::default();
        for n in 0..MAX_PREVIEWS {
            previews.next_frame();
            previews
                .made
                .insert(key(n), (Preview::None, previews.frame));
        }
        assert!(cx.update(|cx| previews.make_room(cx)));
        assert!(!previews.made.contains_key(&key(0)) && previews.made.contains_key(&key(1)));
        let frame = previews.frame;
        previews.made.insert(key(0), (Preview::None, frame));
        for (_, used) in previews.made.values_mut() {
            *used = frame;
        }
        assert!(!cx.update(|cx| previews.make_room(cx)));
        assert_eq!(previews.made.len(), MAX_PREVIEWS);
    }
}
