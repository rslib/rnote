//! The `.pdf` pane: a toolbar over a continuous column of pages on flat paper. Pages
//! near the current one render on the PDF service's workers, so a long file stays light.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, CursorStyle, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    ObjectFit, RenderImage, ScrollEvent, ScrollHandle, SharedString, Stateful, Window, div, img,
    point, px, transparent_black,
};
use rnote_pdf::{OutlineEntry, PdfMeta, PdfService, RenderedPage, TintMode, scale_bucket};

use crate::fonts::UI;
use crate::style::{SMALL_PX, UI_PX};
use crate::theme::{Look, Palette, fill};

pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 3.0;
const ZOOM_STEP: f32 = 1.25;
const TOOLBAR_H: f32 = 36.0;
const TOOLBAR_GAP: f32 = 16.0;
const PAGE_GAP: f32 = 12.0;
const FIT_MARGIN: f32 = 24.0;
/// Pages that render at once, nearest the current page first.
const RENDER_WINDOW: usize = 5;
/// Decoded pages kept for the GPU; the service keeps its own byte-capped cache.
const MAX_IMAGES: usize = 12;
/// The viewport height to assume before the first frame measured it.
const DEFAULT_VIEW_H: f32 = 800.0;

type PageKey = (usize, u16, TintMode);

pub struct PdfView {
    service: PdfService,
    abs_path: PathBuf,
    rel_path: String,
    meta: Option<PdfMeta>,
    error: Option<String>,
    zoom: f32,
    tint: TintMode,
    tint_chosen: bool,
    current_page: usize,
    pending_page: Option<usize>,
    images: HashMap<PageKey, Arc<RenderImage>>,
    failed_pages: HashMap<PageKey, String>,
    inflight: HashSet<PageKey>,
    scroll_handle: ScrollHandle,
    focus: FocusHandle,
    tops: Vec<f32>,
    follow_scroll: bool,
    dpr: f32,
}

impl Focusable for PdfView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The y of each page's top in the column, for pages of `sizes` points at `zoom`.
fn page_tops(sizes: &[[f32; 2]], zoom: f32) -> Vec<f32> {
    let mut y = PAGE_GAP;
    sizes
        .iter()
        .map(|[_, h]| {
            let top = y;
            y += h * zoom + PAGE_GAP;
            top
        })
        .collect()
}

/// The 0-based page that the column position `y` falls in or just above.
fn page_at(tops: &[f32], y: f32) -> usize {
    tops.partition_point(|&t| t <= y).saturating_sub(1)
}

fn tint_for_theme(dark: bool) -> TintMode {
    if dark {
        TintMode::Tint
    } else {
        TintMode::Paper
    }
}

fn is_dark(cx: &App) -> bool {
    cx.try_global::<Look>().is_some_and(Look::is_dark)
}

/// BGRA pixels are the order that `RenderImage` keeps, though the buffer type says RGBA.
fn render_image(page: &RenderedPage) -> Result<Arc<RenderImage>, String> {
    let buf = image::RgbaImage::from_raw(page.width, page.height, page.bgra.clone())
        .ok_or_else(|| "rendered page has the wrong size".to_string())?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

impl PdfView {
    /// A view of `abs_path`; the file opens on a worker, so the pane shows at once.
    pub fn new(
        service: PdfService,
        abs_path: PathBuf,
        rel_path: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = PdfView {
            service,
            abs_path,
            rel_path,
            meta: None,
            error: None,
            zoom: 1.0,
            tint: tint_for_theme(is_dark(cx)),
            tint_chosen: false,
            current_page: 1,
            pending_page: None,
            images: HashMap::new(),
            failed_pages: HashMap::new(),
            inflight: HashSet::new(),
            scroll_handle: ScrollHandle::new(),
            focus: cx.focus_handle(),
            tops: Vec::new(),
            follow_scroll: false,
            dpr: 1.0,
        };
        view.load_meta(cx);
        view
    }

    /// Shows an error page without opening any file (used when vault path checks fail).
    pub fn with_error(
        service: PdfService,
        rel_path: String,
        message: String,
        cx: &mut Context<Self>,
    ) -> Self {
        PdfView {
            service,
            abs_path: PathBuf::new(),
            rel_path,
            meta: None,
            error: Some(message),
            zoom: 1.0,
            tint: tint_for_theme(is_dark(cx)),
            tint_chosen: false,
            current_page: 1,
            pending_page: None,
            images: HashMap::new(),
            failed_pages: HashMap::new(),
            inflight: HashSet::new(),
            scroll_handle: ScrollHandle::new(),
            focus: cx.focus_handle(),
            tops: Vec::new(),
            follow_scroll: false,
            dpr: 1.0,
        }
    }

    /// Drops every cached GPU page texture when this view is closed or removed.
    pub fn release_images(&mut self, cx: &mut Context<Self>) {
        for (_, img) in self.images.drain() {
            cx.drop_image(img, None);
        }
        self.failed_pages.clear();
        self.inflight.clear();
    }

    pub fn outline(&self) -> &[OutlineEntry] {
        self.meta.as_ref().map_or(&[], |m| &m.outline)
    }

    pub fn current_page(&self) -> usize {
        self.current_page
    }

    pub fn page_count(&self) -> usize {
        self.meta.as_ref().map_or(0, |m| m.page_count)
    }

    #[cfg(test)]
    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    #[cfg(test)]
    pub fn tint(&self) -> TintMode {
        self.tint
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[cfg(test)]
    pub fn has_page_image(&self, page: usize) -> bool {
        self.image_for(page).is_some()
    }

    fn load_meta(&mut self, cx: &mut Context<Self>) {
        let service = self.service.clone();
        let path = self.abs_path.clone();
        cx.spawn(async move |this, cx| {
            let meta = cx
                .background_executor()
                .spawn(async move { service.meta(&path) })
                .await;
            this.update(cx, |this, cx| this.meta_ready(meta, cx)).ok();
        })
        .detach();
    }

    fn meta_ready(&mut self, meta: Result<PdfMeta, String>, cx: &mut Context<Self>) {
        match meta {
            Ok(m) if m.page_count == 0 => self.error = Some("This PDF has no pages.".into()),
            Ok(m) => {
                self.tops = page_tops(&m.page_sizes, self.zoom);
                self.meta = Some(m);
                let page = self.pending_page.take().unwrap_or(1);
                self.jump_to_page(page, cx);
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    /// Scrolls to `page` (1-based, clamped to the file). Before the file has opened the
    /// jump waits and happens as soon as it has.
    pub fn jump_to_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let count = self.page_count();
        if count == 0 {
            if self.error.is_none() {
                self.pending_page = Some(page);
            }
            return;
        }
        let page = page.clamp(1, count);
        self.current_page = page;
        self.follow_scroll = false;
        let y = (self.tops[page - 1] - PAGE_GAP).max(0.0);
        let x = self.scroll_handle.offset().x;
        self.scroll_handle.set_offset(point(x, px(-y)));
        self.ensure_pages(cx);
        cx.notify();
    }

    fn step_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        let page = self.current_page.saturating_add_signed(delta).max(1);
        self.jump_to_page(page, cx);
    }

    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        if (zoom - self.zoom).abs() < f32::EPSILON {
            return;
        }
        let ratio = zoom / self.zoom;
        self.zoom = zoom;
        if let Some(m) = &self.meta {
            self.tops = page_tops(&m.page_sizes, zoom);
        }
        let off = self.scroll_handle.offset();
        self.scroll_handle.set_offset(point(off.x, off.y * ratio));
        self.ensure_pages(cx);
        cx.notify();
    }

    fn fit_width(&mut self, cx: &mut Context<Self>) {
        let Some(m) = &self.meta else {
            return;
        };
        let widest = m.page_sizes.iter().map(|s| s[0]).fold(1.0_f32, f32::max);
        let avail = self.scroll_handle.bounds().size.width.as_f32() - 2.0 * FIT_MARGIN;
        if avail > 0.0 {
            self.set_zoom(avail / widest, cx);
        }
    }

    pub fn set_tint(&mut self, tint: TintMode, cx: &mut Context<Self>) {
        self.tint_chosen = true;
        self.apply_tint(tint, cx);
    }

    fn apply_tint(&mut self, tint: TintMode, cx: &mut Context<Self>) {
        if tint == self.tint {
            return;
        }
        self.tint = tint;
        self.evict(cx);
        self.ensure_pages(cx);
        cx.notify();
    }

    fn key(&self, page: usize) -> PageKey {
        (page, scale_bucket(self.zoom * self.dpr), self.tint)
    }

    /// The image to show for `page`: the exact one, else the same page at another zoom
    /// until the sharp one lands. Another tint never stands in.
    fn image_for(&self, page: usize) -> Option<&Arc<RenderImage>> {
        self.images.get(&self.key(page)).or_else(|| {
            self.images
                .iter()
                .find(|((p, _, t), _)| *p == page && *t == self.tint)
                .map(|(_, v)| v)
        })
    }

    /// The pages in view, widened by one on each side.
    fn shown_range(&self) -> std::ops::RangeInclusive<usize> {
        let n = self.tops.len();
        let top = -self.scroll_handle.offset().y.as_f32();
        let h = self.scroll_handle.bounds().size.height.as_f32();
        let h = if h > 0.0 { h } else { DEFAULT_VIEW_H };
        let first = page_at(&self.tops, top);
        let last = page_at(&self.tops, top + h);
        first.saturating_sub(1)..=(last + 1).min(n.saturating_sub(1))
    }

    /// 1-based pages to keep rendered: the ones in view and the current one's
    /// neighbors, the nearest `RENDER_WINDOW`.
    fn wanted_pages(&self) -> Vec<usize> {
        let n = self.page_count();
        if n == 0 {
            return Vec::new();
        }
        let cur = self.current_page;
        let mut pages: Vec<usize> = self.shown_range().map(|i| i + 1).collect();
        pages.extend([cur.saturating_sub(1).max(1), cur, (cur + 1).min(n)]);
        pages.sort_unstable();
        pages.dedup();
        pages.sort_by_key(|p| p.abs_diff(cur));
        pages.truncate(RENDER_WINDOW);
        pages
    }

    fn ensure_pages(&mut self, cx: &mut Context<Self>) {
        for page in self.wanted_pages() {
            let key = self.key(page);
            if self.images.contains_key(&key) || !self.inflight.insert(key) {
                continue;
            }
            let service = self.service.clone();
            let path = self.abs_path.clone();
            let (_, bucket, tint) = key;
            cx.spawn(async move |this, cx| {
                let image = cx
                    .background_executor()
                    .spawn(async move {
                        let rendered =
                            service.render_page(&path, page, f32::from(bucket) / 100.0, tint)?;
                        render_image(&rendered)
                    })
                    .await;
                this.update(cx, |this, cx| this.page_ready(key, image, cx))
                    .ok();
            })
            .detach();
        }
    }

    fn page_ready(
        &mut self,
        key: PageKey,
        image: Result<Arc<RenderImage>, String>,
        cx: &mut Context<Self>,
    ) {
        self.inflight.remove(&key);
        let current = key.1 == self.key(key.0).1 && key.2 == self.tint;
        match image {
            Ok(image) if current => {
                self.failed_pages.remove(&key);
                let stale: Vec<PageKey> = self
                    .images
                    .keys()
                    .filter(|k| k.0 == key.0 && **k != key)
                    .copied()
                    .collect();
                for k in stale {
                    if let Some(old) = self.images.remove(&k) {
                        cx.drop_image(old, None);
                    }
                }
                self.images.insert(key, image);
                self.evict(cx);
            }
            Ok(_) => {}
            Err(e) if current => {
                self.failed_pages.insert(key, e);
            }
            Err(_) => {}
        }
        cx.notify();
    }

    /// Drops images of another tint, then the ones farthest from the current page past
    /// `MAX_IMAGES`, from the GPU as well.
    fn evict(&mut self, cx: &mut Context<Self>) {
        let tint = self.tint;
        let mut gone: Vec<PageKey> = self
            .images
            .keys()
            .filter(|k| k.2 != tint)
            .copied()
            .collect();
        let mut kept: Vec<PageKey> = self
            .images
            .keys()
            .filter(|k| k.2 == tint)
            .copied()
            .collect();
        kept.sort_by_key(|k| k.0.abs_diff(self.current_page));
        gone.extend(kept.into_iter().skip(MAX_IMAGES));
        for k in gone {
            if let Some(old) = self.images.remove(&k) {
                cx.drop_image(old, None);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn image_count(&self) -> usize {
        self.images.len()
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
            return;
        }
        match k.key.as_str() {
            "+" | "=" => self.set_zoom(self.zoom * ZOOM_STEP, cx),
            "-" => self.set_zoom(self.zoom / ZOOM_STEP, cx),
            "0" => self.set_zoom(1.0, cx),
            "pagedown" | "right" => self.step_page(1, cx),
            "pageup" | "left" => self.step_page(-1, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.modifiers.platform {
            let dy = e.delta.pixel_delta(px(UI_PX * 1.5)).y.as_f32();
            self.set_zoom(self.zoom * (-dy / 200.0).exp(), cx);
            cx.stop_propagation();
        } else {
            self.follow_scroll = true;
            cx.notify();
        }
    }

    fn button(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        active: bool,
        p: Palette,
    ) -> Stateful<gpui_kit::Div> {
        let (color, line) = if active {
            (fill(p.ink), fill(p.ink))
        } else {
            (fill(p.muted), transparent_black())
        };
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .h_full()
            .flex()
            .items_center()
            .cursor(CursorStyle::PointingHand)
            .text_color(color)
            .border_b(px(1.5))
            .border_color(line)
            .hover(move |s| s.text_color(fill(p.ink)))
            .child(label.into())
    }

    fn act(
        &self,
        button: Stateful<gpui_kit::Div>,
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        button.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                f(this, cx);
                cx.stop_propagation();
            }),
        )
    }

    fn toolbar(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let sep = || div().w(px(1.0)).h(px(14.0)).bg(fill(p.hairline));
        let pages = format!("Page {} / {}", self.current_page(), self.page_count());
        let pct = format!("{}%", (self.zoom * 100.0).round() as i32);
        let mut row = h_flex()
            .h(px(TOOLBAR_H))
            .flex_none()
            .px(px(TOOLBAR_GAP))
            .gap(px(TOOLBAR_GAP))
            .items_center()
            .border_b_1()
            .border_color(fill(p.hairline))
            .text_size(px(UI_PX))
            .child(self.act(
                self.button("pdf-prev", "Prev", false, p),
                |t, cx| t.step_page(-1, cx),
                cx,
            ))
            .child(div().text_color(fill(p.muted)).child(pages))
            .child(self.act(
                self.button("pdf-next", "Next", false, p),
                |t, cx| t.step_page(1, cx),
                cx,
            ))
            .child(sep())
            .child(self.act(
                self.button("pdf-fit", "Fit", false, p),
                |t, cx| t.fit_width(cx),
                cx,
            ))
            .child(self.act(
                self.button("pdf-zoom-out", "-", false, p),
                |t, cx| t.set_zoom(t.zoom / ZOOM_STEP, cx),
                cx,
            ))
            .child(div().text_color(fill(p.muted)).child(pct))
            .child(self.act(
                self.button("pdf-zoom-in", "+", false, p),
                |t, cx| t.set_zoom(t.zoom * ZOOM_STEP, cx),
                cx,
            ))
            .child(sep());
        for (id, label, mode) in [
            ("pdf-paper", "Paper", TintMode::Paper),
            ("pdf-tint", "Tint", TintMode::Tint),
            ("pdf-invert", "Invert", TintMode::Invert),
        ] {
            row = row.child(self.act(
                self.button(id, label, self.tint == mode, p),
                move |t, cx| t.set_tint(mode, cx),
                cx,
            ));
        }
        row.into_any_element()
    }

    fn page_el(&self, i: usize, p: Palette) -> AnyElement {
        let [w, h] = self.meta.as_ref().map_or([0.0; 2], |m| m.page_sizes[i]);
        let (w, h) = (w * self.zoom, h * self.zoom);
        let page = i + 1;
        let el = div()
            .id(("pdf-page", i))
            .debug_selector(move || format!("pdf-page-{page}"))
            .relative()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .mb(px(PAGE_GAP))
            .bg(fill(p.paper))
            .border_1()
            .border_color(fill(p.hairline));
        match self.image_for(page) {
            Some(image) => el.child(img(image.clone()).size_full().object_fit(ObjectFit::Fill)),
            None => {
                let msg = match self.failed_pages.get(&self.key(page)) {
                    Some(err) => format!("Could not render page {page}: {err}"),
                    None => format!("Loading page {page}..."),
                };
                el.flex()
                    .items_center()
                    .justify_center()
                    .px(px(16.0))
                    .text_size(px(SMALL_PX))
                    .text_color(fill(p.muted))
                    .child(msg)
            }
        }
        .into_any_element()
    }

    fn pages(&self, p: Palette) -> AnyElement {
        let n = self.tops.len();
        let shown = self.shown_range();
        let (first, last) = (*shown.start(), *shown.end());
        let h_of = |i: usize| {
            self.meta
                .as_ref()
                .map_or(0.0, |m| m.page_sizes[i][1] * self.zoom)
        };
        let above = self.tops[first];
        let below = self.tops[n - 1] + h_of(n - 1) - (self.tops[last] + h_of(last));
        v_flex()
            .w_full()
            .items_center()
            .child(div().h(px(above)).flex_none())
            .children(shown.map(|i| self.page_el(i, p)))
            .child(div().h(px(below)).flex_none())
            .into_any_element()
    }

    fn error_page(&self, message: String, p: Palette) -> AnyElement {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p(px(TOOLBAR_GAP * 2.0))
            .text_color(fill(p.muted))
            .child(format!("{} cannot be shown: {message}", self.rel_path))
            .into_any_element()
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx
            .try_global::<Look>()
            .map_or(Palette::LIGHT, |l| l.palette);
        self.dpr = window.scale_factor();
        if !self.tint_chosen {
            self.apply_tint(tint_for_theme(is_dark(cx)), cx);
        }
        let root = v_flex()
            .id("rnote-pdf")
            .size_full()
            .bg(fill(p.paper))
            .track_focus(&self.focus)
            .key_context("Pdf")
            .on_key_down(cx.listener(Self::on_key))
            .font_family(UI)
            .text_size(px(UI_PX))
            .text_color(fill(p.ink))
            .child(self.toolbar(p, cx));
        if let Some(e) = self.error.clone() {
            return root.child(self.error_page(e, p));
        }
        if self.tops.is_empty() {
            return root.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_color(fill(p.muted))
                    .child("Opening PDF..."),
            );
        }
        if self.follow_scroll {
            let y = -self.scroll_handle.offset().y.as_f32();
            let page = page_at(
                &self.tops,
                y + 0.25 * self.scroll_handle.bounds().size.height.as_f32(),
            );
            self.current_page = page + 1;
        }
        self.ensure_pages(cx);
        root.child(
            div()
                .id("pdf-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll_handle)
                .on_scroll(cx.listener(Self::on_scroll))
                .child(self.pages(p)),
        )
    }
}

#[cfg(test)]
pub(crate) mod testing {
    /// A two-page PDF with the outline `Intro` (page 1) and `Results` (page 2).
    pub fn sample_pdf() -> Vec<u8> {
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = [0usize; 11];
        let mut obj = |id: usize, body: &str| {
            offsets[id] = out.len();
            out.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
        };
        obj(1, "<< /Type /Catalog /Pages 2 0 R /Outlines 8 0 R >>");
        obj(2, "<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 >>");
        obj(3, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");
        for (page, content, text) in [(4, 5, "One"), (6, 7, "Two")] {
            obj(
                page,
                &format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] \
                     /Resources << /Font << /F1 3 0 R >> >> /Contents {content} 0 R >>"
                ),
            );
            let stream = format!("BT /F1 18 Tf 20 200 Td ({text}) Tj ET");
            obj(
                content,
                &format!(
                    "<< /Length {} >>\nstream\n{stream}\nendstream",
                    stream.len()
                ),
            );
        }
        obj(
            8,
            "<< /Type /Outlines /First 9 0 R /Last 10 0 R /Count 2 >>",
        );
        obj(
            9,
            "<< /Title (Intro) /Parent 8 0 R /Next 10 0 R /Dest [4 0 R /Fit] >>",
        );
        obj(
            10,
            "<< /Title (Results) /Parent 8 0 R /Prev 9 0 R /Dest [6 0 R /Fit] >>",
        );
        let xref = out.len();
        out.extend_from_slice(b"xref\n0 11\n0000000000 65535 f \n");
        for off in &offsets[1..] {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 11 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::{Entity, Modifiers, ScrollDelta, TestAppContext, VisualTestContext};

    use super::*;

    fn pdf_on_disk() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paper.pdf");
        std::fs::write(&path, testing::sample_pdf()).unwrap();
        (dir, path)
    }

    fn open_at(
        path: PathBuf,
        cx: &mut TestAppContext,
    ) -> (Entity<PdfView>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        cx.executor().allow_parking();
        let (view, cx) = cx
            .add_window_view(|_, cx| PdfView::new(PdfService::new(), path, "paper.pdf".into(), cx));
        cx.update(|window, cx| {
            let f = view.read(cx).focus.clone();
            window.focus(&f, cx);
        });
        (view, cx)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn until(view: &Entity<PdfView>, cx: &mut VisualTestContext, done: impl Fn(&PdfView) -> bool) {
        for _ in 0..200 {
            draw(cx);
            if view.read_with(cx, |v, _| done(v)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the view never reached the state");
    }

    fn click(id: &'static str, cx: &mut VisualTestContext) {
        let b = cx.debug_bounds(id).unwrap_or_else(|| panic!("no {id}"));
        cx.simulate_click(b.center(), Modifiers::default());
    }

    #[test]
    fn tops_stack_pages_with_a_gap_and_page_at_finds_them() {
        let tops = page_tops(&[[100.0, 200.0], [100.0, 100.0], [100.0, 50.0]], 2.0);
        assert_eq!(tops, [12.0, 424.0, 636.0]);
        assert_eq!(page_at(&tops, 0.0), 0);
        assert_eq!(page_at(&tops, 423.9), 0);
        assert_eq!(page_at(&tops, 424.0), 1);
        assert_eq!(page_at(&tops, 9999.0), 2);
    }

    #[test]
    fn the_theme_picks_the_tint_until_the_user_does() {
        assert_eq!(tint_for_theme(false), TintMode::Paper);
        assert_eq!(tint_for_theme(true), TintMode::Tint);
    }

    #[test]
    fn a_rendered_page_of_the_wrong_size_is_an_error() {
        let page = RenderedPage {
            width: 2,
            height: 2,
            bgra: vec![0; 4],
        };
        assert!(render_image(&page).is_err());
    }

    #[gpui_kit::test]
    fn a_pdf_loads_renders_jumps_and_zooms(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, cx) = open_at(path, cx);
        until(&view, cx, |v| v.page_count() == 2 && v.has_page_image(1));
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 1);
        assert_eq!(view.read_with(cx, |v, _| v.outline().len()), 2);
        assert!(cx.debug_bounds("pdf-page-1").is_some());

        view.update(cx, |v, cx| v.jump_to_page(2, cx));
        until(&view, cx, |v| v.has_page_image(2));
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 2);
        view.update(cx, |v, cx| v.jump_to_page(99, cx));
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 2, "clamped");
        view.update(cx, |v, cx| v.jump_to_page(0, cx));
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 1, "clamped");

        for (key, mode) in [
            ("pdf-tint", TintMode::Tint),
            ("pdf-invert", TintMode::Invert),
        ] {
            click(key, cx);
            assert_eq!(view.read_with(cx, |v, _| v.tint()), mode);
            until(&view, cx, |v| v.has_page_image(1));
        }
        click("pdf-paper", cx);
        assert_eq!(view.read_with(cx, |v, _| v.tint()), TintMode::Paper);

        cx.simulate_keystrokes("=");
        let z = view.read_with(cx, |v, _| v.zoom());
        assert!(z > 1.0);
        cx.simulate_keystrokes("-");
        cx.simulate_keystrokes("-");
        assert!(view.read_with(cx, |v, _| v.zoom()) < 1.0);
        cx.simulate_keystrokes("0");
        assert_eq!(view.read_with(cx, |v, _| v.zoom()), 1.0);
        for _ in 0..20 {
            cx.simulate_keystrokes("=");
        }
        assert_eq!(view.read_with(cx, |v, _| v.zoom()), ZOOM_MAX);

        cx.simulate_keystrokes("pagedown");
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 2);
        cx.simulate_keystrokes("pageup");
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 1);
        click("pdf-next", cx);
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 2);
        click("pdf-prev", cx);
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 1);
    }

    #[gpui_kit::test]
    fn cmd_scroll_zooms(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, cx) = open_at(path, cx);
        until(&view, cx, |v| v.page_count() == 2);
        let b = cx.debug_bounds("pdf-page-1").unwrap();
        cx.simulate_event(ScrollEvent {
            position: b.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(-100.0))),
            modifiers: Modifiers::command(),
            ..Default::default()
        });
        assert!(view.read_with(cx, |v, _| v.zoom()) > 1.0);
    }

    #[gpui_kit::test]
    fn a_jump_before_the_file_opens_waits_for_it(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, cx) = open_at(path, cx);
        until(&view, cx, |v| v.page_count() == 2);
        let meta = view.update(cx, |v, _| v.meta.take().unwrap());
        view.update(cx, |v, cx| {
            v.tops.clear();
            v.current_page = 1;
            v.jump_to_page(2, cx);
            assert_eq!(v.pending_page, Some(2));
            v.meta_ready(Ok(meta), cx);
        });
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 2);
        assert_eq!(view.read_with(cx, |v, _| v.pending_page), None);
    }

    #[gpui_kit::test]
    fn a_missing_or_corrupt_file_shows_an_error(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.pdf");
        std::fs::write(&bad, b"not a pdf").unwrap();
        for path in [dir.path().join("gone.pdf"), bad] {
            let (view, cx) = open_at(path, cx);
            until(&view, cx, |v| v.error().is_some());
            assert_eq!(view.read_with(cx, |v, _| v.page_count()), 0);
        }
    }

    #[gpui_kit::test]
    fn the_images_kept_stay_bounded_and_far_pages_go_first(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, cx) = open_at(path, cx);
        until(&view, cx, |v| v.has_page_image(1));
        view.update(cx, |v, cx| {
            let img = v.images.values().next().unwrap().clone();
            for page in 100..130 {
                v.images.insert((page, 100, v.tint), img.clone());
            }
            v.evict(cx);
        });
        assert_eq!(view.read_with(cx, |v, _| v.image_count()), MAX_IMAGES);
        assert!(view.read_with(cx, |v, _| v.has_page_image(1)));
    }
}
