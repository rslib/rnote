//! Vault pictures and query table previews. Workers read and draw the files.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Asset, Context, ImageCacheError, Img, RenderImage, StyledImage, SvgRenderer, Window, div,
    img,
};
use image::{DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader};
use resvg::usvg::{self, roxmltree};
use rnote_core::{FileKind, QueryFile, QueryRow};
use rnote_pdf::{PdfService, TintMode};
use roxmltree::{Document, Node, NodeId};

use super::EditorView;
use super::blocks::resolve_vault_image;
use crate::board_view::card_tint;
use crate::pdf_view::render_image;
use crate::workspace::resolve_vault_pdf;

/// The longest side of a picture in image pixels, two for each point of its row.
const SIDE: u32 = 96;
/// The scale of a PDF page: the smallest that the PDF workers draw.
const PAGE_SCALE: f32 = 0.25;
/// The largest canvas of an animation or image embedded in an SVG.
const DECODE_BYTES: u64 = 256 << 20;
const SVG_BYTES: u64 = 16 << 20;
/// How deep the parts of an SVG may nest, as `usvg` allows for elements.
const MAX_DEPTH: usize = 1024;
const MAX_LINKS: usize = 1 << 20;
const SVG_STACK: usize = 64 << 20;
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

struct VaultImage;

impl Asset for VaultImage {
    type Source = PathBuf;
    type Output = Picture;

    fn load(path: PathBuf, cx: &mut App) -> impl Future<Output = Picture> + Send + 'static {
        static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(MAX_BUSY);
        let renderer = cx.svg_renderer();
        async move {
            let _slot = SLOTS.acquire().await.unwrap();
            image_preview(&path, &renderer, DECODE_BYTES, false)
        }
    }
}

pub(crate) fn vault_image(path: PathBuf) -> Img {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    img(move |window: &mut Window, cx: &mut App| window.use_asset::<VaultImage>(&path, cx))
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

/// Drops each picture file that `svg` names, since the renderer would open any path.
fn without_outside_pictures<'a>(svg: &'a str, doc: &Document) -> Cow<'a, str> {
    // An entity used twice gives the same place twice.
    let places: BTreeMap<usize, usize> = doc
        .descendants()
        .filter(|n| matches!(n.tag_name().name(), "image" | "feImage"))
        .flat_map(|n| n.attributes())
        .filter(|a| a.name() == "href" && !is_inside(a.value()))
        .map(|a| (a.range_value().start, a.range_value().end))
        .collect();
    if places.is_empty() {
        return Cow::Borrowed(svg);
    }
    let mut out = String::with_capacity(svg.len());
    let mut from = 0;
    for (start, end) in places {
        out.push_str(&svg[from..start]);
        out.push_str("data:,");
        from = end;
    }
    out.push_str(&svg[from..]);
    Cow::Owned(out)
}

/// True for picture data as `usvg` reads it, and for the id of a part that a filter draws.
fn is_inside(href: &str) -> bool {
    if href.starts_with('#') {
        return !href.contains(['/', '\\']);
    }
    let head = href.split('#').next().unwrap_or_default();
    let head = head.trim_start_matches(|c| c <= ' ');
    head.contains(',')
        && head
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}

fn xml(svg: &str) -> Result<Document<'_>, ImageCacheError> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    Ok(Document::parse_with_options(svg, options).map_err(usvg::Error::ParsingFailed)?)
}

/// Each `#id` that `value` names in a `url(..)`.
fn linked(value: &str) -> impl Iterator<Item = &str> {
    value.split("url(").skip(1).filter_map(|s| {
        let s = s.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
        let s = s.strip_prefix('#')?;
        Some(
            s.split([')', '"', '\''])
                .next()
                .unwrap_or_default()
                .trim_end(),
        )
    })
}

/// Refuses parts that draw each other in a ring or too deep, which would end the app.
fn check_depth(doc: &Document) -> Result<(), ImageCacheError> {
    let mut ids = HashMap::new();
    let mut styles: HashMap<&str, Vec<&str>> = HashMap::new();
    for n in doc.descendants() {
        if let Some(id) = n.attribute("id") {
            ids.entry(id).or_insert(n);
        }
        if n.tag_name().name() != "style" {
            continue;
        }
        for rule in n
            .descendants()
            .filter_map(|n| n.text())
            .flat_map(|t| t.split('}'))
        {
            let (names, body) = rule.rsplit_once('{').unwrap_or_default();
            for id in linked(body) {
                for name in names.split(|c: char| c.is_whitespace() || ",>+~:[".contains(c)) {
                    let at = name.rfind(['.', '#']).unwrap_or(0);
                    styles.entry(&name[at..]).or_default().push(id);
                }
            }
        }
    }
    let mut links = 0;
    let mut next = |n: Node<'_, '_>| -> Result<Vec<_>, ImageCacheError> {
        let tag = n.tag_name().name();
        let mut to = Vec::new();
        for a in n.attributes() {
            match a.name() {
                "href" if !matches!(tag, "a" | "image") => to.extend(a.value().strip_prefix('#')),
                "href" => {}
                _ => to.extend(linked(a.value())),
            }
        }
        if !styles.is_empty() {
            let id = n.attribute("id").map(|id| format!("#{id}"));
            let classes = n.attribute("class").unwrap_or_default().split_whitespace();
            let names = classes.map(|c| format!(".{c}")).chain(id);
            for name in names.chain([tag.to_string(), "*".into()]) {
                to.extend(styles.get(name.as_str()).into_iter().flatten().copied());
            }
        }
        links += to.len();
        if links > MAX_LINKS {
            return Err(too_large());
        }
        let linked = to.iter().filter_map(|id| ids.get(id).copied());
        // These draw only where something links to them.
        let drawn = n.children().filter(|n| {
            n.is_element()
                && !matches!(
                    n.tag_name().name(),
                    "defs" | "symbol" | "clipPath" | "mask" | "pattern" | "marker" | "filter"
                )
        });
        Ok(linked.chain(drawn).map(|n| n.id()).collect())
    };
    // The depth below each finished part. A part that is still open has none.
    let mut depths: HashMap<NodeId, Option<usize>> = HashMap::new();
    let root = doc.root_element();
    depths.insert(root.id(), None);
    let mut open = vec![(root.id(), next(root)?, 0)];
    while let Some((id, rest, below)) = open.last_mut() {
        let Some(to) = rest.pop() else {
            let (id, depth) = (*id, *below + 1);
            open.pop();
            depths.insert(id, Some(depth));
            if let Some((_, _, below)) = open.last_mut() {
                *below = depth.max(*below);
            }
            continue;
        };
        match depths.get(&to) {
            Some(Some(depth)) => *below = (*depth).max(*below),
            Some(None) => return Err(too_large()),
            None => {
                depths.insert(to, None);
                let node = doc.get_node(to).ok_or_else(too_large)?;
                open.push((to, next(node)?, 0));
            }
        }
        if open.len() + open.last().map_or(0, |o| o.2) > MAX_DEPTH {
            return Err(too_large());
        }
    }
    Ok(())
}

/// The parts of an SVG nest on the stack, and a worker thread has only 512 KB of it.
fn svg_frame(reader: impl Read + Send, renderer: &SvgRenderer, limit: u64, small: bool) -> Picture {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(SVG_STACK)
            .spawn_scoped(s, || draw_svg(reader, renderer, limit, small))?
            .join()
            .unwrap_or_else(|_| Err(ImageCacheError::Asset("Cannot draw this SVG".into())))
    })
}

fn draw_svg(reader: impl Read, renderer: &SvgRenderer, limit: u64, small: bool) -> Picture {
    static FONTS: std::sync::LazyLock<Arc<usvg::fontdb::Database>> =
        std::sync::LazyLock::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        });
    let mut source = String::new();
    reader.take(SVG_BYTES + 1).read_to_string(&mut source)?;
    if source.len() as u64 > SVG_BYTES {
        return Err(too_large());
    }
    let resolve = usvg::ImageHrefResolver::default_data_resolver();
    // One picture drawn many times counts each time.
    let left = std::sync::Mutex::new(SVG_BYTES * 4);
    let over = AtomicBool::new(false);
    let refuse = || over.store(true, Ordering::Relaxed);
    let mut options = usvg::Options {
        fontdb: FONTS.clone(),
        ..Default::default()
    };
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let select = usvg::FontResolver::default_font_selector();
    options.font_resolver.select_font =
        Box::new(move |font, db| select(font, db).or_else(|| db.faces().next().map(|f| f.id)));
    options.image_href_resolver.resolve_data = Box::new(|mime, data, opts| {
        let reader = ImageReader::new(Cursor::new(data.as_slice()))
            .with_guessed_format()
            .ok()?;
        {
            let mut left = left.lock().ok()?;
            if reader.format().is_some() {
                let size = reader.into_dimensions().ok()?;
                check_canvas(size, limit).inspect_err(|_| refuse()).ok()?;
            } else if data.starts_with(&[0x1f, 0x8b]) {
                refuse();
                return None;
            } else if let Ok(text) = std::str::from_utf8(&data)
                && let Ok(doc) = xml(text)
            {
                check_depth(&doc).inspect_err(|_| refuse()).ok()?;
            }
            *left = left.checked_sub(data.len() as u64).or_else(|| {
                refuse();
                None
            })?;
        }
        resolve(mime, data, opts)
    });
    let doc = xml(&source)?;
    check_depth(&doc)?;
    let tree = usvg::Tree::from_xmltree(&doc, &options)?;
    drop(options);
    if over.into_inner() {
        return Err(too_large());
    }
    let size = tree.size();
    drop(tree);
    let clean = without_outside_pictures(&source, &doc);
    drop(doc);
    let parsed = renderer.parse_svg(clean.as_bytes())?;
    drop(clean);
    drop(source);
    if small {
        let scale = SIDE as f32 / size.width().max(size.height());
        let side = |n: f32| gpui_kit::DevicePixels((n * scale).round().max(1.) as i32);
        let pixels = gpui_kit::size(side(size.width()), side(size.height()));
        return Ok(renderer.render_parsed(&parsed, gpui_kit::SvgSize::ExactSize(pixels))?);
    }
    Ok(renderer.render_parsed(&parsed, 1.)?)
}

fn image_preview(file: &Path, renderer: &SvgRenderer, limit: u64, small: bool) -> Picture {
    let reader = BufReader::new(std::fs::File::open(file)?);
    let mut reader = ImageReader::new(reader).with_guessed_format()?;
    let Some(format) = reader.format() else {
        return svg_frame(reader.into_inner(), renderer, limit, small);
    };
    let still = image::Limits::default().max_alloc.unwrap_or(u64::MAX);
    match format {
        ImageFormat::WebP => {
            let decoder = image::codecs::webp::WebPDecoder::new(reader.into_inner())?;
            let budget = if decoder.has_animation() {
                limit
            } else {
                still
            };
            still_frame(decoder, budget, small)
        }
        ImageFormat::Gif => {
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(limit);
            reader.limits(limits);
            still_frame(reader.into_decoder()?, limit, small)
        }
        _ => still_frame(reader.into_decoder()?, still, small),
    }
}

fn still_frame(mut decoder: impl ImageDecoder, budget: u64, small: bool) -> Picture {
    check_canvas(decoder.dimensions(), budget)?;
    if decoder.total_bytes() > budget {
        return Err(too_large());
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    if small {
        image = image.thumbnail(SIDE, SIDE);
    }
    let mut pixels = image.into_rgba8();
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

fn make(
    renderer: &SvgRenderer,
    root: &Path,
    path: &str,
    kind: FileKind,
    pdf: Option<&PdfService>,
    tint: TintMode,
) -> Option<Preview> {
    let image = match kind {
        FileKind::Image => {
            let file = resolve_vault_image(root, "", path)?;
            image_preview(&file, renderer, DECODE_BYTES, true).ok()?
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
        let renderer = cx.svg_renderer();
        let (root, kind): (PathBuf, FileKind) = (root.into(), file.kind);
        cx.spawn(async move |this, cx| {
            let path = key.path.clone();
            let made = cx
                .background_executor()
                .spawn(async move { make(&renderer, &root, &path, kind, pdf.as_ref(), key.tint) })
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

    fn image_preview(file: &Path, limit: u64, small: bool) -> Picture {
        super::image_preview(file, &SvgRenderer::new(Arc::new(())), limit, small)
    }

    const SQUARE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><rect width="2" height="2" fill="blue"/></svg>"#;

    #[gpui_kit::test]
    fn windows_share_a_loaded_picture_by_path(cx: &mut gpui_kit::TestAppContext) {
        struct Pane(PathBuf);
        impl Render for Pane {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .flex()
                    .items_start()
                    .child(vault_image(self.0.clone()).debug_selector(|| "picture".into()))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("blue.png");
        image::RgbaImage::new(21, 17).save(&file).unwrap();
        for _ in 0..2 {
            let (_, window) = cx.add_window_view(|_, _| Pane(file.clone()));
            window.run_until_parked();
            window.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(
                window.debug_bounds("picture").unwrap().size.width,
                gpui_kit::px(21.)
            );
            image::RgbaImage::new(11, 17).save(&file).unwrap();
        }
    }

    #[gpui_kit::test]
    fn svg_draws_double_the_pixels_at_its_own_size(cx: &mut gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("square.svg");
        std::fs::write(&file, SQUARE).unwrap();
        let shown = image_preview(&file, DECODE_BYTES, false).unwrap();
        let pixels = shown.size(0);
        assert_eq!((pixels.width.0, pixels.height.0), (4, 4));
        let space = gpui_kit::AvailableSpace::min_size();
        cx.add_empty_window()
            .draw(Default::default(), space, |window, cx| {
                let size = img(shown)
                    .into_any_element()
                    .layout_as_root(space, window, cx);
                assert_eq!(
                    (size.width, size.height),
                    (gpui_kit::px(2.), gpui_kit::px(2.))
                );
                div()
            });
    }

    #[test]
    fn svg_keeps_the_renderer_size_cap_and_font_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("text.svg");
        let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="6000" height="32"><text x="1" y="21" font-family="system-ui">Note &#x1f340;</text></svg>"#;
        std::fs::write(&file, text).unwrap();
        let renderer = SvgRenderer::new(Arc::new(()));
        let expected = renderer.render_single_frame(text.as_bytes(), 1.).unwrap();
        let shown = super::image_preview(&file, &renderer, DECODE_BYTES, false).unwrap();
        assert_eq!(shown.size(0).width.0, 8192);
        assert!(shown.as_bytes(0) == expected.as_bytes(0));
    }

    #[test]
    fn svg_uses_the_contents_even_with_the_wrong_extension() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("square.png");
        std::fs::write(&file, SQUARE).unwrap();
        assert!(image_preview(&file, DECODE_BYTES, false).is_ok());
    }

    #[test]
    fn svg_refuses_over_16_mib_of_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("square.svg");
        std::fs::write(&file, format!("{SQUARE}{}", " ".repeat(16 << 20))).unwrap();
        assert!(image_preview(&file, DECODE_BYTES, false).is_err());
    }

    #[test]
    fn svg_keeps_transformed_text_in_a_clip() {
        let text = br##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40">
        <clipPath id="letters"><text transform="translate(2 22)" font-size="20">Hi</text></clipPath>
        <rect width="60" height="40" clip-path="url(#letters)"/></svg>"##;
        let renderer = SvgRenderer::new(Arc::new(()));
        let expected = renderer.render_single_frame(text, 1.).unwrap();
        assert!(expected.as_bytes(0).unwrap().iter().any(|&b| b != 0));
        let image = svg_frame(&text[..], &renderer, DECODE_BYTES, false).unwrap();
        assert!(image.as_bytes(0) == expected.as_bytes(0));
    }

    #[test]
    fn svg_thumbnail_keeps_the_short_side() {
        let text = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10000" height="50"/>"#;
        let renderer = SvgRenderer::new(Arc::new(()));
        let image = svg_frame(&text[..], &renderer, DECODE_BYTES, true).unwrap();
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (96, 1));
    }

    const RED: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='2' height='2'%3E%3Crect width='2' height='2' fill='red'/%3E%3C/svg%3E";

    #[test]
    fn svg_keeps_grouped_clip_text_beside_a_picture() {
        let text = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40">
        <clipPath id="letters"><text transform="translate(2 22)" font-size="20">Hi</text></clipPath>
        <image width="2" height="2" href="{RED}"/>
        <rect width="60" height="40" clip-path="url(#letters)"/></svg>"##
        );
        let renderer = SvgRenderer::new(Arc::new(()));
        let expected = renderer.render_single_frame(text.as_bytes(), 1.).unwrap();
        let image = svg_frame(text.as_bytes(), &renderer, DECODE_BYTES, false).unwrap();
        assert!(image.as_bytes(0) == expected.as_bytes(0));
    }

    #[test]
    fn svg_filters_draw_a_part_of_the_same_picture() {
        let text = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
        <defs><rect id="part" width="8" height="8" fill="red"/>
        <filter id="f"><feImage href="#part"/></filter></defs>
        <rect width="8" height="8" filter="url(#f)"/></svg>"##;
        let renderer = SvgRenderer::new(Arc::new(()));
        let expected = renderer.render_single_frame(text, 1.).unwrap();
        assert!(expected.as_bytes(0).unwrap()[3] != 0);
        let image = svg_frame(&text[..], &renderer, DECODE_BYTES, false).unwrap();
        assert!(image.as_bytes(0) == expected.as_bytes(0));
    }

    #[test]
    fn svg_refuses_rings_and_draws_deep_parts() {
        let renderer = SvgRenderer::new(Arc::new(()));
        let drawn = |inner: &str| {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{inner}</svg>"##
            );
            svg_frame(svg.as_bytes(), &renderer, DECODE_BYTES, false).is_ok()
        };
        let mask = |id: &str, with: &str| {
            format!(r##"<mask id="{id}" {with}><rect width="9" height="9" fill="#fff"/></mask>"##)
        };
        let ring = |a: &str, b: &str, c: &str| mask("a", a) + &mask("b", b) + &mask("c", c);
        let last = r##"<rect width="9" height="9" mask="url(#a)"/>"##;
        let (b, c) = (r#"mask="url(#b)""#, r#"style="mask: url( '#c' )""#);
        assert!(drawn(&(ring(b, c, "") + last)));
        assert!(!drawn(&(ring(b, c, r#"mask="url(#a)""#) + last)));
        let style = "<style>.x, g .far { mask: url(#a) }</style>";
        assert!(!drawn(&(ring(b, c, r#"class="far""#) + style + last)));
        assert!(drawn(&(ring(b, c, r#"class="near""#) + style + last)));

        let deep = |n: usize| "<g opacity='.9'>".repeat(n) + last + &"</g>".repeat(n);
        assert!(drawn(&(ring(b, c, "") + &deep(900))));
        assert!(!drawn(&deep(1100)));
        let chain = |n: usize| {
            let part = |i| {
                format!(
                    r##"<pattern id="p{i}" width="3" height="3"><rect width="9" height="9" fill="url(#p{})"/></pattern>"##,
                    i + 1
                )
            };
            (0..n).map(part).collect::<String>()
                + r##"<rect width="9" height="9" fill="url(#p0)"/>"##
        };
        assert!(drawn(&chain(100)));
        assert!(!drawn(&chain(600)));
        // A part that draws its own group is no ring while nothing in the group uses it.
        assert!(drawn(
            r##"<g id="g"><mask id="m"><use href="#g"/></mask><a href="#g"/></g>"##
        ));
    }

    #[test]
    fn svg_drops_only_outside_pictures_also_from_an_entity() {
        let svg = |a: &str, b: &str| {
            format!(
                r##"<!DOCTYPE svg [<!ENTITY far "/tmp/a.png"><!ENTITY img "<image href='{a}'/>">]>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="http://www.w3.org/1999/xlink">&img;&img;
<image href="{b}"/><feImage x:href='{a}'/><image href="{RED}"/><a href="/tmp/a.png"/></svg>"##
            )
        };
        let clean = |s: &str| without_outside_pictures(s, &xml(s).unwrap()).into_owned();
        assert_eq!(clean(&svg("/tmp/a.png", "&far;")), svg("data:,", "data:,"));
        let odd = [
            "data:image/png",
            "data:#,",
            "#/../a.png",
            "",
            "é.png",
            " a,b",
            "\u{a0}data:,a",
        ];
        assert!(odd.iter().all(|h| !is_inside(h)));
        assert!(is_inside(" DATA:image/png;base64,AA==") && is_inside("#part"));
        assert_eq!(clean(&svg("data:,a", RED)), svg("data:,a", RED));
    }

    #[test]
    fn svg_refuses_an_embedded_picture_over_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("image.svg");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let data: String = png
            .into_inner()
            .iter()
            .map(|b| format!("%{b:02X}"))
            .collect();
        std::fs::write(&file, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="2" height="2">
            <image width="2" height="2" xlink:href="data:image/png,{data}"/>
        </svg>"#)).unwrap();
        let shown = image_preview(&file, 64, false).unwrap();
        assert_eq!(shown.as_bytes(0).unwrap()[3], 255);
        assert!(image_preview(&file, 63, false).is_err());
        std::fs::write(&file, format!(r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="4" height="2">
            <defs><image id="i" width="2" height="2" xlink:href="data:image/png,{data}"/></defs>
            <use xlink:href="#i"/><use xlink:href="#i" x="2"/>
        </svg>"##)).unwrap();
        let shown = image_preview(&file, 64, false).unwrap();
        assert_eq!(shown.as_bytes(0).unwrap()[31], 255);
    }

    #[test]
    fn still_photos_keep_the_decoder_default_limit() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["photo.jpg", "still.webp"] {
            let file = dir.path().join(name);
            image::RgbImage::new(8, 8).save(&file).unwrap();
            assert!(image_preview(&file, 255, false).is_ok(), "{name}");
        }
    }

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
        let Some(Preview::Shown(shown)) = make(
            &SvgRenderer::new(Arc::new(())),
            root,
            "line.svg",
            FileKind::Image,
            None,
            TintMode::Paper,
        ) else {
            panic!("SVG was not drawn on the worker");
        };
        assert_eq!(&shown.as_bytes(0).unwrap()[..4], [255, 0, 0, 255]);
    }

    #[test]
    fn gif_reads_only_the_first_frame_within_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("small.gif");
        let mut gif = image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
        for _ in 0..4 {
            gif.encode_frame(image::Frame::new(image::RgbaImage::new(8, 8)))
                .unwrap();
        }
        drop(gif);
        for small in [false, true] {
            assert_eq!(image_preview(&path, 1023, small).unwrap().frame_count(), 1);
            assert!(image_preview(&path, 255, small).is_err());
        }
    }

    #[test]
    fn webp_reads_only_the_first_frame_within_the_limit() {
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
        for small in [false, true] {
            assert_eq!(image_preview(&path, 511, small).unwrap().frame_count(), 1);
            assert!(image_preview(&path, 255, small).is_err());
        }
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
        let get = |path: &str| {
            make(
                &SvgRenderer::new(Arc::new(())),
                root,
                path,
                FileKind::Image,
                None,
                TintMode::Paper,
            )
        };
        let Some(Preview::Shown(shown)) = get("wide.png") else {
            panic!("no picture");
        };
        let size = shown.size(0);
        assert_eq!((size.width.0, size.height.0), (96, 48));
        assert_eq!(&shown.as_bytes(0).unwrap()[..4], [0, 0, 255, 255]);
        assert!(matches!(get("line.svg"), Some(Preview::Shown(_))));
        assert!(get("broken.png").is_none());
        assert!(get("../wide.png").is_none());
        assert!(
            make(
                &SvgRenderer::new(Arc::new(())),
                root,
                "a.pdf",
                FileKind::Pdf,
                None,
                TintMode::Paper
            )
            .is_none()
        );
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
