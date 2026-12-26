//! Vault pictures and query table previews. Workers read and draw the files.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, ImageCacheError, Img, RenderImage, StyledImage, Window, div, img};
use image::{AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader};
use resvg::{tiny_skia, usvg};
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
    Missing(String),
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

type Picture = Result<Arc<RenderImage>, ImageCacheError>;

pub(crate) fn vault_image(path: PathBuf) -> Img {
    let path: Arc<Path> = path.into();
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    img(move |window: &mut Window, cx: &mut App| {
        let state =
            window.use_keyed_state(path.clone(), cx, |_, cx: &mut Context<Option<Picture>>| {
                cx.on_release(|state, cx| {
                    if let Some(Ok(image)) = state.take() {
                        cx.drop_image(image, None);
                    }
                })
                .detach();
                let path = path.clone();
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move { image_preview(&path, DECODE_BYTES, false) })
                        .await;
                    this.update(cx, |state, cx| {
                        *state = Some(result);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
                None
            });
        state.read(cx).clone()
    })
    .with_fallback(move || div().truncate().child(name.clone()).into_any_element())
}

fn too_large() -> ImageCacheError {
    ImageCacheError::Asset("Picture exceeds the decode limit".into())
}

fn check_canvas((width, height): (u32, u32), limit: u64) -> Result<(), ImageCacheError> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > limit / 4 {
        return Err(too_large());
    }
    Ok(())
}

fn svg_frame(reader: impl Read, limit: u64) -> Result<Frame, ImageCacheError> {
    static FONTS: std::sync::LazyLock<Arc<usvg::fontdb::Database>> =
        std::sync::LazyLock::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        });
    let mut source = String::new();
    reader.take(DECODE_BYTES + 1).read_to_string(&mut source)?;
    if source.len() as u64 > DECODE_BYTES {
        return Err(too_large());
    }
    let mut options = usvg::Options {
        fontdb: FONTS.clone(),
        ..Default::default()
    };
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_str(&source, &options)?;
    let size = tree.size().to_int_size();
    let (w, h) = (size.width(), size.height());
    check_canvas((w, h), limit)?;
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or_else(too_large)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    let pixels = image::RgbaImage::from_raw(w, h, pixmap.take()).ok_or_else(too_large)?;
    Ok(Frame::new(pixels))
}

fn animation<'a>(
    mut decoder: impl ImageDecoder + AnimationDecoder<'a>,
    mut limits: image::Limits,
    small: bool,
) -> Result<Vec<Frame>, ImageCacheError> {
    check_canvas(
        decoder.dimensions(),
        limits.max_alloc.unwrap_or(DECODE_BYTES),
    )?;
    decoder.set_limits(limits.clone())?;
    let mut frames = Vec::new();
    for frame in decoder.into_frames() {
        let frame = frame?;
        limits.reserve(frame.buffer().len() as u64)?;
        if !small || frames.is_empty() {
            frames.push(frame);
        }
    }
    if frames.is_empty() {
        return Err(ImageCacheError::Asset("No picture frames".into()));
    }
    Ok(frames)
}

fn image_preview(file: &Path, limit: u64, small: bool) -> Picture {
    let mut reader = ImageReader::open(file)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(limit);
    reader.limits(limits.clone());
    let svg = reader.format().is_none()
        && file
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    let mut frames = match reader.format() {
        Some(ImageFormat::Gif) => {
            let decoder = image::codecs::gif::GifDecoder::new(reader.into_inner())?;
            animation(decoder, limits, small)?
        }
        Some(ImageFormat::WebP) => {
            let decoder = image::codecs::webp::WebPDecoder::new(reader.into_inner())?;
            if decoder.has_animation() {
                animation(decoder, limits, small)?
            } else {
                vec![still_frame(decoder, limit)?]
            }
        }
        None if svg => vec![svg_frame(reader.into_inner(), limit)?],
        _ => vec![still_frame(reader.into_decoder()?, limit)?],
    };
    for frame in &mut frames {
        if small {
            let pixels = std::mem::take(frame.buffer_mut());
            *frame = Frame::new(
                DynamicImage::ImageRgba8(pixels)
                    .thumbnail(SIDE, SIDE)
                    .into_rgba8(),
            );
        }
        for pixel in frame.buffer_mut().pixels_mut() {
            if svg {
                gpui_kit::swap_rgba_pa_to_bgra(&mut pixel.0);
            } else {
                pixel.0.swap(0, 2);
            }
        }
    }
    Ok(Arc::new(RenderImage::new(frames)))
}

fn still_frame(mut decoder: impl ImageDecoder, limit: u64) -> Result<Frame, ImageCacheError> {
    check_canvas(decoder.dimensions(), limit)?;
    if decoder.total_bytes() > limit {
        return Err(too_large());
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(Frame::new(image.into_rgba8()))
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
            image_preview(&file, DECODE_BYTES, true).ok()?
        }
        FileKind::Pdf => {
            let file = resolve_vault_pdf(root, path).ok()?;
            let page = pdf?.render_page(&file, 1, PAGE_SCALE, tint).ok()?;
            render_image(&page).ok()?
        }
        _ => return None,
    };
    Some(Preview::Shown(image))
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
                    *slot = made.unwrap_or_else(|| match kind {
                        FileKind::Image => {
                            Preview::Missing(key.path.rsplit('/').next().unwrap_or_default().into())
                        }
                        _ => Preview::None,
                    });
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
    fn svg_uses_its_own_drawing_and_ignores_external_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let external = root.join("outside.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]))
            .save(&external)
            .unwrap();
        std::fs::write(root.join("line.svg"), format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="2">
            <rect width="2" height="2" fill="blue"/>
            <image width="2" height="2" xlink:href="{}"/>
        </svg>"#, external.display())).unwrap();
        let Some(Preview::Shown(shown)) =
            make(root, "line.svg", FileKind::Image, None, TintMode::Paper)
        else {
            panic!("SVG was not drawn on the worker");
        };
        assert_eq!(&shown.as_bytes(0).unwrap()[..4], [255, 0, 0, 255]);
    }

    #[test]
    fn animation_counts_all_frames_against_one_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("small.gif");
        let mut gif = image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
        for _ in 0..4 {
            gif.encode_frame(image::Frame::new(image::RgbaImage::new(8, 8)))
                .unwrap();
        }
        drop(gif);
        assert_eq!(image_preview(&path, 1024, false).unwrap().frame_count(), 4);
        assert!(image_preview(&path, 1023, false).is_err());
        assert!(image_preview(&path, 1023, true).is_err());
    }

    #[test]
    fn webp_counts_the_full_canvas_for_each_frame() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("small.webp");
        let mut still = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut still)
            .encode(&[0; 12], 2, 2, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0\x07\0\0\x07\0\0".to_vec();
        webp.extend_from_slice(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
        for _ in 0..2 {
            webp.extend_from_slice(b"ANMF");
            webp.extend_from_slice(&((still.len() + 4) as u32).to_le_bytes());
            webp.extend_from_slice(b"\0\0\0\0\0\0\x01\0\0\x01\0\0\x10\0\0\0");
            webp.extend_from_slice(&still[12..]);
        }
        let size = (webp.len() - 8) as u32;
        webp[4..8].copy_from_slice(&size.to_le_bytes());
        std::fs::write(&path, webp).unwrap();
        assert_eq!(image_preview(&path, 512, false).unwrap().frame_count(), 2);
        assert!(image_preview(&path, 511, false).is_err());
        assert!(image_preview(&path, 511, true).is_err());
    }

    #[test]
    fn a_picture_is_small_and_a_broken_or_outside_file_has_none() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        image::RgbaImage::from_pixel(400, 200, image::Rgba([255, 0, 0, 255]))
            .save(root.join("wide.png"))
            .unwrap();
        std::fs::write(root.join("broken.png"), "not a picture").unwrap();
        std::fs::write(
            root.join("line.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#,
        )
        .unwrap();
        let get = |path: &str| make(root, path, FileKind::Image, None, TintMode::Paper);
        let Some(Preview::Shown(shown)) = get("wide.png") else {
            panic!("no picture");
        };
        let size = shown.size(0);
        assert_eq!((size.width.0, size.height.0), (96, 48));
        assert_eq!(&shown.as_bytes(0).unwrap()[..4], [0, 0, 255, 255]);
        assert!(matches!(get("line.svg"), Some(Preview::Shown(_))));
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
