//! The `.pdf` pane: a toolbar over a continuous column of pages on flat paper. Pages
//! near the current one render on the PDF service's workers, so a long file stays light.
//! Highlights are drawn over the pages; the owner reads and writes their hidden sidecar.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, Search};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Entity, EventEmitter,
    FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, RenderImage, ScrollEvent, ScrollHandle, SharedString,
    Stateful, Subscription, Window, canvas, deferred, div, img, point, px, relative,
    transparent_black,
};
use rnote_pdf::{
    HighlightColor, HighlightKind, OutlineEntry, PageText, PdfHighlight, PdfMeta, PdfService,
    RenderedPage, SearchHit, TintMode, export_highlights_markdown, next_highlight_id, scale_bucket,
    select_text_in_drag, serialize_highlights, sidecar_path,
};

use crate::finder::SEARCH_PAUSE;

use crate::style::SCROLL_LINE;
use crate::theme::{Color, Look, Skin, fill, tint, window_font};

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
/// Pages whose text stays cached for drags.
const MAX_TEXTS: usize = 16;
/// The least width and height of an area highlight, as parts of the page.
const MIN_AREA: f32 = 0.015;
/// A press that moves less than this many px is a click.
const DRAG_SLOP: f32 = 3.0;
const TEXT_ALPHA: f32 = 0.35;
const AREA_ALPHA: f32 = 0.22;
const PREVIEW_ALPHA: f32 = 0.6;
const POPUP_W: f32 = 280.0;
const POPUP_GAP: f32 = 6.0;
const SWATCH: f32 = 18.0;
/// The most matches one find lists, so a short query in a long file stays light.
const MAX_FIND_HITS: usize = 1000;
const FIND_INPUT_W: f32 = 180.0;
/// Room for "999 / 999", so the buttons hold still while the count changes.
const FIND_COUNT_W: f32 = 64.0;
const FIND_PAD: f32 = 10.0;
/// Where down the viewport a match or highlight lands that the top of its page does not show.
const REVEAL: f32 = 0.5;
const COLORS: [(&str, HighlightColor); 4] = [
    ("pdf-color-yellow", HighlightColor::Yellow),
    ("pdf-color-green", HighlightColor::Green),
    ("pdf-color-blue", HighlightColor::Blue),
    ("pdf-color-red", HighlightColor::Red),
];

type PageKey = (usize, u16, TintMode);

/// What the view asks of its owner, which holds the vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfViewEvent {
    /// The highlights changed: `content` is the whole new sidecar.
    SaveHighlights {
        sidecar_path: String,
        revision: u64,
        content: String,
    },
}

/// A press on a page that may become a highlight. Points are parts of the page.
struct Drag {
    page: usize,
    kind: HighlightKind,
    start: [f32; 2],
    end: [f32; 2],
    down: Point<Pixels>,
    moved: bool,
    /// The button is up and the page text is still on its way.
    released: bool,
}

/// A selection that waits for a color.
struct Selection {
    page: usize,
    kind: HighlightKind,
    quote: String,
    rects: Vec<[f32; 4]>,
}

enum PopupTarget {
    New(Selection),
    /// The index and id of a highlight that exists.
    Saved {
        idx: usize,
        id: String,
    },
}

struct CommentInput {
    state: Entity<InputState>,
    /// The field's first text. A comment is rewritten only when the text differs from
    /// it, so a comment of many lines survives a recolor.
    initial: String,
    _events: Subscription,
}

struct Popup {
    target: PopupTarget,
    /// Made by the first frame, which has the window.
    input: Option<CommentInput>,
}

struct FindBar {
    input: Entity<InputState>,
    _events: Subscription,
}

/// Where the search for the find bar's query stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchStatus {
    Idle,
    Searching,
    Done,
    Failed,
}

pub(crate) fn swatch(color: HighlightColor) -> Color {
    Color::parse(color.hex()).expect("each highlight color is #RRGGBB")
}

/// `at` as parts of the page at `bounds`, kept on the page.
fn page_point(bounds: Bounds<Pixels>, at: Point<Pixels>) -> [f32; 2] {
    let part = |v: Pixels, from: Pixels, len: Pixels| {
        ((v - from).as_f32() / len.as_f32().max(1.0)).clamp(0.0, 1.0)
    };
    [
        part(at.x, bounds.origin.x, bounds.size.width),
        part(at.y, bounds.origin.y, bounds.size.height),
    ]
}

/// The rect with corners `a` and `b`.
fn corners(a: [f32; 2], b: [f32; 2]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        (a[0] - b[0]).abs(),
        (a[1] - b[1]).abs(),
    ]
}

/// A box over the part `rect` of a page.
fn rect_el([x, y, w, h]: [f32; 4]) -> gpui_kit::Div {
    div()
        .absolute()
        .left(relative(x))
        .top(relative(y))
        .w(relative(w))
        .h(relative(h))
}

/// A text button of the highlight popover.
fn action(id: &'static str, label: &'static str, p: Skin) -> Stateful<gpui_kit::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .cursor(CursorStyle::PointingHand)
        .text_color(fill(p.muted))
        .hover(move |s| s.text_color(fill(p.text)))
        .child(label)
}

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
    mode: HighlightKind,
    highlights: Vec<PdfHighlight>,
    /// Zero until the owner gives this view a list.
    pub(crate) highlight_rev: u64,
    pending_highlight: Option<String>,
    active_highlight: Option<String>,
    page_texts: HashMap<usize, PageText>,
    text_inflight: HashSet<usize>,
    /// Where each page was painted last, to turn mouse points into page parts.
    page_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    drag: Option<Drag>,
    popup: Option<Popup>,
    /// The settings are over the page, so the popover waits.
    is_covered: bool,
    /// The comment field had the keyboard when they came.
    had_keyboard: bool,
    find: Option<FindBar>,
    search_hits: Vec<SearchHit>,
    search_active: usize,
    search_status: SearchStatus,
    /// The reply of an older search no longer counts.
    search_gen: u64,
}

impl EventEmitter<PdfViewEvent> for PdfView {}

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
pub(crate) fn render_image(page: &RenderedPage) -> Result<Arc<RenderImage>, String> {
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
        let mut view = PdfView::empty(service, abs_path, rel_path, cx);
        view.load_meta(cx);
        view
    }

    fn empty(
        service: PdfService,
        abs_path: PathBuf,
        rel_path: String,
        cx: &mut Context<Self>,
    ) -> Self {
        PdfView {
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
            mode: HighlightKind::Text,
            highlights: Vec::new(),
            highlight_rev: 0,
            pending_highlight: None,
            active_highlight: None,
            page_texts: HashMap::new(),
            text_inflight: HashSet::new(),
            page_bounds: Rc::default(),
            drag: None,
            popup: None,
            is_covered: false,
            had_keyboard: false,
            find: None,
            search_hits: Vec::new(),
            search_active: 0,
            search_status: SearchStatus::Idle,
            search_gen: 0,
        }
    }

    /// Shows an error page without opening any file (used when vault path checks fail).
    pub fn with_error(
        service: PdfService,
        rel_path: String,
        message: String,
        cx: &mut Context<Self>,
    ) -> Self {
        PdfView {
            error: Some(message),
            ..PdfView::empty(service, PathBuf::new(), rel_path, cx)
        }
    }

    /// Drops every cached GPU page texture when this view is closed or removed.
    pub fn release_images(&mut self, cx: &mut Context<Self>) {
        for (_, img) in self.images.drain() {
            cx.drop_image(img, None);
        }
        self.failed_pages.clear();
        self.inflight.clear();
        self.page_texts.clear();
        self.text_inflight.clear();
        self.page_bounds.borrow_mut().clear();
        self.drag = None;
        self.popup = None;
        self.find = None;
        self.clear_search();
    }

    pub fn highlights(&self) -> &[PdfHighlight] {
        &self.highlights
    }

    /// Shows `highlights`, as read from the sidecar.
    pub fn set_highlights(&mut self, highlights: Vec<PdfHighlight>, cx: &mut Context<Self>) {
        let prev_open = match &self.popup {
            Some(Popup {
                target: PopupTarget::Saved { idx, .. },
                ..
            }) => self
                .highlights
                .get(*idx)
                .map(|h| (h.id.clone(), h.page, h.rects.clone())),
            _ => None,
        };
        self.highlights = highlights;
        self.highlight_rev += 1;
        let gone = |id: &String| !self.highlights.iter().any(|h| h.id == *id);
        if self.active_highlight.as_ref().is_some_and(gone) {
            self.active_highlight = None;
        }
        if let Some(Popup {
            target: PopupTarget::Saved { idx, id },
            ..
        }) = &self.popup
            && self.highlights.get(*idx).is_none_or(|h| {
                h.id != *id
                    || prev_open.as_ref().is_some_and(|(pid, page, rects)| {
                        h.id != *pid || h.page != *page || h.rects != *rects
                    })
            })
        {
            self.popup = None;
        }
        if let Some(id) = self.pending_highlight.take() {
            self.jump_to_highlight(&id, cx);
        }
        cx.notify();
    }

    /// Scrolls to the page of highlight `id` and marks it. Before the highlights have
    /// loaded the jump waits for them.
    pub fn jump_to_highlight(&mut self, id: &str, cx: &mut Context<Self>) {
        let found = self.highlights.iter().find(|h| h.id == id);
        match found.map(|h| (h.page, h.rects.first().map_or(0.0, |r| r[1]))) {
            Some((page, top)) => {
                self.active_highlight = Some(id.to_string());
                self.reveal(page, top, cx);
            }
            None if self.highlight_rev == 0 => self.pending_highlight = Some(id.to_string()),
            None => {}
        }
    }

    /// The wiki link to highlight `id` of this file.
    pub fn highlight_link(&self, id: &str) -> String {
        format!("[[{}#{id}]]", self.rel_path)
    }

    /// The highlights as plain Markdown, for the clipboard.
    pub fn highlights_markdown(&self) -> String {
        export_highlights_markdown(&self.rel_path, &self.highlights)
    }

    /// Removes highlight `id` and saves. A typed comment of an open one is saved first.
    pub fn delete_highlight(&mut self, id: &str, cx: &mut Context<Self>) {
        if matches!(&self.popup, Some(p) if matches!(p.target, PopupTarget::Saved { .. })) {
            self.close_popup(cx);
        }
        let Some(idx) = self.highlights.iter().position(|h| h.id == id) else {
            return;
        };
        self.highlights.remove(idx);
        if self.active_highlight.as_deref() == Some(id) {
            self.active_highlight = None;
        }
        self.save(cx);
        cx.notify();
    }

    /// Sets the comment of highlight `id` and saves when that changes it. An open
    /// popover on it closes, so its field does not write the old text back.
    pub fn set_highlight_comment(
        &mut self,
        id: &str,
        comment: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if matches!(&self.popup, Some(Popup { target: PopupTarget::Saved { id: open, .. }, .. }) if open == id)
        {
            self.close_popup(cx);
        }
        let Some(hl) = self.highlights.iter_mut().find(|h| h.id == id) else {
            return;
        };
        if hl.comment == comment {
            return;
        }
        hl.comment = comment;
        self.save(cx);
        cx.notify();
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

    #[cfg(test)]
    pub fn active_highlight(&self) -> Option<&str> {
        self.active_highlight.as_deref()
    }

    #[cfg(test)]
    pub fn has_page_text(&self, page: usize) -> bool {
        self.page_texts.contains_key(&page)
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

    fn ensure_text(&mut self, page: usize, cx: &mut Context<Self>) {
        if page == 0
            || page > self.page_count()
            || self.page_texts.contains_key(&page)
            || !self.text_inflight.insert(page)
        {
            return;
        }
        let service = self.service.clone();
        let path = self.abs_path.clone();
        cx.spawn(async move |this, cx| {
            let text = cx
                .background_executor()
                .spawn(async move { service.page_text(&path, page) })
                .await;
            this.update(cx, |this, cx| this.text_ready(page, text, cx))
                .ok();
        })
        .detach();
    }

    fn text_ready(&mut self, page: usize, text: Result<PageText, String>, cx: &mut Context<Self>) {
        if !self.text_inflight.remove(&page) {
            return;
        }
        // A page with no readable text is kept as empty, so no frame asks for it again.
        let text = text.unwrap_or_else(|_| PageText {
            text: String::new(),
            chars: Vec::new(),
        });
        self.page_texts.insert(page, text);
        while self.page_texts.len() > MAX_TEXTS {
            let far = self
                .page_texts
                .keys()
                .copied()
                .filter(|&p| p != page)
                .max_by_key(|p| p.abs_diff(self.current_page));
            let Some(far) = far else {
                break;
            };
            self.page_texts.remove(&far);
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|d| d.released && d.page == page)
        {
            self.finish_drag(cx);
        }
        cx.notify();
    }

    fn page_down(
        &mut self,
        page: usize,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.page_bounds.borrow().get(&page).copied() else {
            return;
        };
        self.close_popup(cx);
        window.focus(&self.focus, cx);
        let start = page_point(bounds, e.position);
        self.drag = Some(Drag {
            page,
            kind: self.mode,
            start,
            end: start,
            down: e.position,
            moved: false,
            released: false,
        });
        if self.mode == HighlightKind::Text {
            self.ensure_text(page, cx);
        }
        cx.notify();
    }

    fn drag_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut().filter(|d| !d.released) else {
            return;
        };
        // The button came up where no element heard it, such as outside the window.
        if e.pressed_button != Some(MouseButton::Left) {
            self.finish_drag(cx);
            return;
        }
        if let Some(bounds) = self.page_bounds.borrow().get(&drag.page) {
            drag.end = page_point(*bounds, e.position);
            let d = e.position - drag.down;
            drag.moved |= d.x.as_f32().hypot(d.y.as_f32()) >= DRAG_SLOP;
            cx.notify();
        }
    }

    fn drag_up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.as_mut().filter(|d| !d.released) {
            if let Some(bounds) = self.page_bounds.borrow().get(&drag.page) {
                drag.end = page_point(*bounds, e.position);
                let d = e.position - drag.down;
                drag.moved |= d.x.as_f32().hypot(d.y.as_f32()) >= DRAG_SLOP;
            }
            self.finish_drag(cx);
        }
    }

    fn selection(&self, d: &Drag) -> Option<Selection> {
        let (quote, rects) = match d.kind {
            HighlightKind::Text => {
                select_text_in_drag(&self.page_texts.get(&d.page)?.chars, d.start, d.end)?
            }
            HighlightKind::Area => {
                let rect = corners(d.start, d.end);
                if rect[2] < MIN_AREA || rect[3] < MIN_AREA {
                    return None;
                }
                (String::new(), vec![rect])
            }
        };
        Some(Selection {
            page: d.page,
            kind: d.kind,
            quote,
            rects,
        })
    }

    /// The topmost highlight of `page` under the point `at`.
    fn highlight_at(&self, page: usize, at: [f32; 2]) -> Option<(usize, &PdfHighlight)> {
        self.highlights.iter().enumerate().rev().find(|(_, h)| {
            h.page == page
                && h.rects.iter().any(|&[x, y, w, h]| {
                    (x..=x + w).contains(&at[0]) && (y..=y + h).contains(&at[1])
                })
        })
    }

    /// Ends the press: a click picks the highlight under it, a drag makes a selection.
    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        if !drag.moved {
            let hit = self
                .highlight_at(drag.page, drag.start)
                .map(|(idx, h)| (idx, h.id.clone()));
            self.active_highlight = hit.as_ref().map(|(_, id)| id.clone());
            self.popup = hit.map(|(idx, id)| Popup {
                target: PopupTarget::Saved { idx, id },
                input: None,
            });
        } else if drag.kind == HighlightKind::Text && self.text_inflight.contains(&drag.page) {
            drag.released = true;
            self.drag = Some(drag);
        } else {
            self.popup = self.selection(&drag).map(|s| Popup {
                target: PopupTarget::New(s),
                input: None,
            });
        }
        cx.notify();
    }

    pub(crate) fn comment_focused(&self, window: &Window, cx: &App) -> bool {
        self.popup
            .as_ref()
            .and_then(|p| p.input.as_ref())
            .is_some_and(|i| i.state.focus_handle(cx).is_focused(window))
    }

    fn ensure_comment_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(popup) = self.popup.as_ref().filter(|p| p.input.is_none()) else {
            return;
        };
        let comment = match &popup.target {
            PopupTarget::New(_) => None,
            PopupTarget::Saved { idx, .. } => {
                self.highlights.get(*idx).and_then(|h| h.comment.clone())
            }
        };
        let state = cx.new(|cx| InputState::new(window, cx).placeholder("Add comment..."));
        if let Some(c) = comment {
            state.update(cx, |s, cx| s.set_value(c, window, cx));
        }
        let initial = state.read(cx).value().to_string();
        let events = cx.subscribe_in(&state, window, |this, _, ev: &InputEvent, window, cx| {
            match ev {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                // The keyboard went elsewhere, such as to another pane.
                InputEvent::Blur => this.commit_comment(cx),
                _ => {}
            }
        });
        if let Some(popup) = self.popup.as_mut() {
            popup.input = Some(CommentInput {
                state,
                initial,
                _events: events,
            });
        }
    }

    /// The comment the field holds, when the user changed it.
    fn typed_comment(input: Option<&CommentInput>, cx: &App) -> Option<Option<String>> {
        let input = input?;
        let value = input.state.read(cx).value();
        (value.as_ref() != input.initial).then(|| {
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_string())
        })
    }

    /// Writes `color` and the typed comment into highlight at `idx`, and saves when either
    /// changed it.
    fn edit(&mut self, idx: usize, color: Option<HighlightColor>, cx: &mut Context<Self>) {
        let comment = match &mut self.popup {
            Some(Popup {
                target: PopupTarget::Saved { idx: open, .. },
                input: Some(input),
            }) if *open == idx => {
                let typed = Self::typed_comment(Some(input), cx);
                input.initial = input.state.read(cx).value().to_string();
                typed
            }
            _ => None,
        };
        let Some(hl) = self.highlights.get_mut(idx) else {
            return;
        };
        let color = color.unwrap_or(hl.color);
        let comment = comment.unwrap_or_else(|| hl.comment.clone());
        if color == hl.color && comment == hl.comment {
            return;
        }
        hl.color = color;
        hl.comment = comment;
        self.save(cx);
        cx.notify();
    }

    /// Makes the selection a highlight of `color`.
    fn create(&mut self, color: HighlightColor, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Popup {
            target: PopupTarget::New(sel),
            input,
        }) = self.popup.take()
        else {
            return;
        };
        self.highlights.push(PdfHighlight {
            id: next_highlight_id(&self.highlights),
            page: sel.page,
            kind: sel.kind,
            color,
            rects: sel.rects,
            quote: sel.quote,
            comment: Self::typed_comment(input.as_ref(), cx).flatten(),
        });
        window.focus(&self.focus, cx);
        self.save(cx);
        cx.notify();
    }

    fn pick_color(&mut self, color: HighlightColor, window: &mut Window, cx: &mut Context<Self>) {
        match self.popup.as_ref().map(|p| &p.target) {
            Some(PopupTarget::New(_)) => self.create(color, window, cx),
            Some(PopupTarget::Saved { idx, .. }) => {
                let idx = *idx;
                self.edit(idx, Some(color), cx);
            }
            None => {}
        }
    }

    /// Enter in the comment field.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.popup.as_ref().map(|p| &p.target) {
            Some(PopupTarget::New(_)) => self.create(HighlightColor::default(), window, cx),
            Some(PopupTarget::Saved { .. }) => {
                self.close_popup(cx);
                window.focus(&self.focus, cx);
            }
            None => {}
        }
    }

    /// Saves the typed comment of an existing highlight.
    fn commit_comment(&mut self, cx: &mut Context<Self>) {
        if let Some(Popup {
            target: PopupTarget::Saved { idx, .. },
            ..
        }) = &self.popup
        {
            let idx = *idx;
            self.edit(idx, None, cx);
        }
    }

    /// Closes the popover; a typed comment of an existing highlight is kept.
    fn close_popup(&mut self, cx: &mut Context<Self>) {
        self.commit_comment(cx);
        self.popup = None;
        cx.notify();
    }

    pub(crate) fn cover(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.is_covered = true;
        self.had_keyboard = self.comment_focused(window, cx);
        if self.popup.is_some() {
            cx.notify();
        }
    }

    /// Returns what takes the keyboard when the field that had it is gone.
    pub(crate) fn uncover(&mut self, cx: &mut Context<Self>) -> Option<FocusHandle> {
        self.is_covered = false;
        if self.popup.is_some() {
            cx.notify();
            return None;
        }
        std::mem::take(&mut self.had_keyboard).then(|| self.focus.clone())
    }

    /// Shows the popover of the first highlight, or of a new area, with a typed comment, and
    /// gives it the keyboard.
    #[cfg(test)]
    pub(crate) fn type_comment(
        &mut self,
        is_new: bool,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match is_new {
            true => PopupTarget::New(Selection {
                page: 1,
                kind: HighlightKind::Area,
                quote: String::new(),
                rects: vec![[0.2, 0.3, 0.4, 0.2]],
            }),
            false => PopupTarget::Saved {
                idx: 0,
                id: self.highlights[0].id.clone(),
            },
        };
        self.popup = Some(Popup {
            target,
            input: None,
        });
        self.ensure_comment_input(window, cx);
        let input = self.popup.as_ref().and_then(|p| p.input.as_ref()).unwrap();
        input.state.update(cx, |input, cx| {
            input.replace_all(text.to_string(), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// Escape or Cancel: the popover goes, and what was typed with it.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.drag = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn delete(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_highlight(id, cx);
        self.active_highlight = None;
        self.dismiss(window, cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        cx.emit(PdfViewEvent::SaveHighlights {
            sidecar_path: sidecar_path(&self.rel_path),
            revision: self.highlight_rev,
            content: serialize_highlights(&self.highlights),
        });
    }

    fn set_mode(&mut self, mode: HighlightKind, cx: &mut Context<Self>) {
        self.close_popup(cx);
        self.drag = None;
        self.mode = mode;
    }

    /// What the find bar shows after the query ("2 / 5"), or `None` while it is closed.
    pub fn find_label(&self) -> Option<String> {
        self.find.as_ref()?;
        let n = self.search_hits.len();
        Some(match self.search_status {
            SearchStatus::Idle | SearchStatus::Searching => String::new(),
            SearchStatus::Failed => "Search failed".to_string(),
            SearchStatus::Done if n == 0 => "0 / 0".to_string(),
            SearchStatus::Done => {
                let more = if n >= MAX_FIND_HITS { "+" } else { "" };
                format!("{} / {n}{more}", self.search_active + 1)
            }
        })
    }

    /// Opens the find bar, or goes back to its field, with the query selected.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.error.is_some() {
            return;
        }
        let input = match &self.find {
            Some(find) => find.input.clone(),
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in PDF..."));
                let events = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| match ev {
                    InputEvent::Change => {
                        let query = input.read(cx).value().to_string();
                        this.find_typed(query, cx);
                    }
                    InputEvent::PressEnter { shift, .. } => this.step_match(!shift, cx),
                    _ => {}
                });
                self.find = Some(FindBar {
                    input: input.clone(),
                    _events: events,
                });
                input
            }
        };
        input.update(cx, |s, cx| {
            s.select_all(window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.clear_search();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn clear_search(&mut self) {
        self.search_gen = self.search_gen.wrapping_add(1);
        self.search_hits.clear();
        self.search_active = 0;
        self.search_status = SearchStatus::Idle;
    }

    /// Searches the file for `query` on a worker, after a pause in typing.
    fn find_typed(&mut self, query: String, cx: &mut Context<Self>) {
        self.clear_search();
        cx.notify();
        if query.trim().is_empty() {
            return;
        }
        self.search_status = SearchStatus::Searching;
        let generation = self.search_gen;
        let service = self.service.clone();
        let path = self.abs_path.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_PAUSE).await;
            let wanted = this.read_with(cx, |this, _| this.search_gen == generation);
            if !wanted.unwrap_or(false) {
                return;
            }
            let hits = cx
                .background_executor()
                .spawn(async move { service.search(&path, &query, MAX_FIND_HITS) })
                .await;
            this.update(cx, |this, cx| this.hits_ready(generation, hits, cx))
                .ok();
        })
        .detach();
    }

    /// Takes the matches of search `generation` and shows the first one from the
    /// current page on.
    fn hits_ready(
        &mut self,
        generation: u64,
        hits: Result<Vec<SearchHit>, String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.search_gen {
            return;
        }
        match hits {
            Ok(mut hits) => {
                let max_page = self.page_count();
                if max_page > 0 {
                    hits.retain(|h| h.page >= 1 && h.page <= max_page);
                }
                self.search_status = SearchStatus::Done;
                self.search_active = hits
                    .iter()
                    .position(|h| h.page >= self.current_page)
                    .unwrap_or(0);
                self.search_hits = hits;
                self.show_match(cx);
            }
            Err(_) => self.search_status = SearchStatus::Failed,
        }
        cx.notify();
    }

    /// Goes to the next or previous match, wrapping at the ends.
    fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let n = self.search_hits.len();
        if n == 0 {
            return;
        }
        let step = if forward { 1 } else { n - 1 };
        self.search_active = (self.search_active + step) % n;
        self.show_match(cx);
    }

    fn show_match(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.search_hits.get(self.search_active) else {
            return;
        };
        let (page, top) = (hit.page, hit.rects.first().map_or(0.0, |r| r[1]));
        self.reveal(page, top, cx);
    }

    /// Goes to `page`, then scrolls down until the part `top` of it is in view.
    fn reveal(&mut self, page: usize, top: f32, cx: &mut Context<Self>) {
        self.jump_to_page(page, cx);
        let view_h = self.scroll_handle.bounds().size.height.as_f32();
        let Some(m) = &self.meta else {
            return;
        };
        let Some(size) = page.checked_sub(1).and_then(|i| m.page_sizes.get(i)) else {
            return;
        };
        let down = PAGE_GAP + top * size[1] * self.zoom;
        if view_h > 0.0 && down > view_h * REVEAL {
            let off = self.scroll_handle.offset();
            self.scroll_handle
                .set_offset(point(off.x, off.y - px(down - view_h * REVEAL)));
            self.ensure_pages(cx);
        }
    }

    fn find_focused(&self, window: &Window, cx: &App) -> bool {
        self.find
            .as_ref()
            .is_some_and(|f| f.input.focus_handle(cx).is_focused(window))
    }

    fn ensure_pages(&mut self, cx: &mut Context<Self>) {
        self.ensure_text(self.current_page, cx);
        for page in self.wanted_pages() {
            let key = self.key(page);
            if self.images.contains_key(&key)
                || self.failed_pages.contains_key(&key)
                || !self.inflight.insert(key)
            {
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

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        if m.secondary(cx) && !(m.platform && m.control) && !m.alt && !m.shift && k.key == "f" {
            self.open_find(window, cx);
            cx.stop_propagation();
            return;
        }
        if m.platform || m.control || m.alt {
            return;
        }
        // The comment field and the find field take their own keys.
        if self.comment_focused(window, cx) || self.find_focused(window, cx) {
            return;
        }
        match k.key.as_str() {
            "escape" if self.popup.is_some() || self.drag.is_some() => self.dismiss(window, cx),
            "escape" if self.find.is_some() => self.close_find(window, cx),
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
        if e.modifiers.secondary(cx) {
            let dy = e.delta.pixel_delta(px(SCROLL_LINE)).y.as_f32();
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
        p: Skin,
    ) -> Stateful<gpui_kit::Div> {
        let (color, line) = if active {
            (fill(p.text), fill(p.text))
        } else {
            (fill(p.muted), transparent_black())
        };
        div()
            .id(id)
            .debug_selector(move || id.to_string())
            .h(px(TOOLBAR_H))
            .flex()
            .items_center()
            .cursor(CursorStyle::PointingHand)
            .text_color(color)
            .border_b(px(1.5))
            .border_color(line)
            .hover(move |s| s.text_color(fill(p.text)))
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

    fn toolbar(&self, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let sep = || div().w(px(1.0)).h(px(14.0)).bg(fill(p.line));
        let pages = format!("Page {} / {}", self.current_page(), self.page_count());
        let pct = format!("{}%", (self.zoom * 100.0).round() as i32);
        let mut row = h_flex()
            .min_h(px(TOOLBAR_H))
            .flex_wrap()
            .flex_none()
            .px(px(TOOLBAR_GAP))
            .gap(px(TOOLBAR_GAP))
            .items_center()
            .border_b_1()
            .border_color(fill(p.line))
            .text_size(px(p.sizes.ui_size))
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
        row = row.child(sep());
        for (id, label, mode) in [
            ("pdf-text", "Text", HighlightKind::Text),
            ("pdf-area", "Area", HighlightKind::Area),
        ] {
            row = row.child(self.act(
                self.button(id, label, self.mode == mode, p),
                move |t, cx| t.set_mode(mode, cx),
                cx,
            ));
        }
        row.child(self.act(
            self.button("pdf-copy-markdown", "Copy Markdown", false, p),
            |t, cx| {
                t.close_popup(cx);
                cx.write_to_clipboard(ClipboardItem::new_string(t.highlights_markdown()));
            },
            cx,
        ))
        .into_any_element()
    }

    /// The highlights of `page` and the preview of a selection on it.
    fn marks(&self, page: usize, p: Skin) -> Vec<AnyElement> {
        let mut marks = Vec::new();
        let mut matches = Vec::new();
        for (idx, hit) in self.search_hits.iter().enumerate() {
            if hit.page != page {
                continue;
            }
            let active = idx == self.search_active;
            for (i, &rect) in hit.rects.iter().enumerate() {
                let el = rect_el(rect)
                    .bg(tint(p.highlight, PREVIEW_ALPHA))
                    .when(active, |d| d.border(px(1.5)).border_color(fill(p.text)));
                matches.push(if i > 0 {
                    el.into_any_element()
                } else if active {
                    el.debug_selector(|| "pdf-find-active".to_string())
                        .into_any_element()
                } else {
                    el.debug_selector(move || format!("pdf-find-hit-{idx}"))
                        .into_any_element()
                });
            }
        }
        for hl in self.highlights.iter().filter(|h| h.page == page) {
            let color = swatch(hl.color);
            let active = self.active_highlight.as_deref() == Some(hl.id.as_str());
            for (i, &rect) in hl.rects.iter().enumerate() {
                let el = rect_el(rect);
                let el = match hl.kind {
                    HighlightKind::Text => el.bg(tint(color, TEXT_ALPHA)),
                    HighlightKind::Area => el
                        .bg(tint(color, AREA_ALPHA))
                        .border(px(1.5))
                        .border_color(fill(color)),
                };
                let el = el.when(active, |d| d.border_2().border_color(fill(p.text)));
                let id = hl.id.clone();
                marks.push(if i == 0 {
                    el.debug_selector(move || format!("pdf-hl-{id}"))
                        .into_any_element()
                } else {
                    el.into_any_element()
                });
            }
        }
        if let Some(d) = self.drag.as_ref().filter(|d| d.page == page && d.moved) {
            match d.kind {
                HighlightKind::Text => {
                    if let Some(s) = self.selection(d) {
                        marks.extend(Self::preview(s.kind, &s.rects, p));
                    }
                }
                HighlightKind::Area => {
                    marks.extend(Self::preview(d.kind, &[corners(d.start, d.end)], p))
                }
            }
        }
        if let Some(Popup {
            target: PopupTarget::New(s),
            ..
        }) = &self.popup
            && s.page == page
        {
            marks.extend(Self::preview(s.kind, &s.rects, p));
        }
        // Over the highlights, so a match inside one stays visible.
        marks.extend(matches);
        marks
    }

    fn preview(kind: HighlightKind, rects: &[[f32; 4]], p: Skin) -> Vec<AnyElement> {
        rects
            .iter()
            .map(|&rect| {
                let el = rect_el(rect);
                match kind {
                    HighlightKind::Text => el.bg(tint(p.highlight, PREVIEW_ALPHA)),
                    HighlightKind::Area => {
                        el.border_1().border_dashed().border_color(fill(p.muted))
                    }
                }
                .into_any_element()
            })
            .collect()
    }

    /// The popover, when it belongs to `page`, which is `w` by `h` px.
    fn popup_el(
        &self,
        page: usize,
        (w, h): (f32, f32),
        p: Skin,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.popup.as_ref().filter(|_| !self.is_covered)?;
        let (rects, quote, saved) = match &popup.target {
            PopupTarget::New(s) if s.page == page => (&s.rects, None, None),
            PopupTarget::New(_) => return None,
            PopupTarget::Saved { idx, id } => {
                let hl = self.highlights.get(*idx).filter(|h| h.page == page)?;
                let quote = match hl.kind {
                    HighlightKind::Area if hl.quote.is_empty() => "Area highlight".to_string(),
                    _ => hl.quote.clone(),
                };
                (&hl.rects, Some(quote), Some(id.clone()))
            }
        };
        let left = rects.iter().map(|r| r[0]).fold(1.0_f32, f32::min);
        let top = rects.iter().map(|r| r[1]).fold(1.0_f32, f32::min);
        let bottom = rects.iter().map(|r| r[1] + r[3]).fold(0.0_f32, f32::max);

        let mut colors = h_flex().gap(px(8.0));
        for (id, color) in COLORS {
            let square = div()
                .id(id)
                .debug_selector(move || id.to_string())
                .size(px(SWATCH))
                .rounded(px(p.sizes.radius))
                .border_1()
                .border_color(fill(p.muted))
                .bg(fill(swatch(color)))
                .cursor(CursorStyle::PointingHand);
            colors = colors.child(Self::pop_act(
                square,
                move |this, window, cx| this.pick_color(color, window, cx),
                cx,
            ));
        }
        let actions = h_flex().gap(px(TOOLBAR_GAP));
        let actions = match saved {
            None => actions
                .child(Self::pop_act(
                    action("pdf-save", "Save", p),
                    |this, window, cx| this.create(HighlightColor::default(), window, cx),
                    cx,
                ))
                .child(Self::pop_act(
                    action("pdf-cancel", "Cancel", p),
                    Self::dismiss,
                    cx,
                )),
            Some(id) => {
                let link = self.highlight_link(&id);
                actions
                    .child(Self::pop_act(
                        action("pdf-copy-link", "Copy link", p),
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                        },
                        cx,
                    ))
                    .child(Self::pop_act(
                        action("pdf-delete", "Delete", p),
                        move |this, window, cx| this.delete(&id, window, cx),
                        cx,
                    ))
            }
        };
        let field = popup.input.as_ref().map(|i| {
            div()
                .id("pdf-comment")
                .debug_selector(|| "pdf-comment".to_string())
                .border_b_1()
                .border_color(fill(p.line))
                .child(
                    Input::new(&i.state)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .p_0()
                        .text_size(px(p.sizes.small()))
                        .text_color(fill(p.text)),
                )
        });
        let card = v_flex()
            .id("pdf-popup")
            .debug_selector(|| "pdf-popup".into())
            .absolute()
            .left(px((left * w).min(w - POPUP_W).max(0.0)))
            // Above the selection in the lower part of the page, else below it.
            .map(|d| {
                if bottom < 0.6 {
                    d.top(px(bottom * h + POPUP_GAP))
                } else {
                    d.bottom(px((1.0 - top) * h + POPUP_GAP))
                }
            })
            .w(px(POPUP_W))
            .p(px(10.0))
            .gap(px(8.0))
            .bg(fill(p.page))
            .border_1()
            .border_color(fill(p.line))
            .rounded(px(p.sizes.radius))
            .text_size(px(p.sizes.small()))
            .cursor(CursorStyle::Arrow)
            .occlude()
            // A press on the card must not start a drag on the page under it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.dismiss(window, cx)))
            .children(quote.map(|q| div().line_clamp(3).text_color(fill(p.muted)).child(q)))
            .child(colors)
            .children(field)
            .child(actions);
        Some(deferred(card).into_any_element())
    }

    /// The find bar, over the top right of the pages.
    fn find_el(&self, p: Skin, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let bar = h_flex()
            .id("pdf-find")
            .debug_selector(|| "pdf-find".to_string())
            .absolute()
            .top_0()
            .right(px(TOOLBAR_GAP))
            .h(px(TOOLBAR_H))
            .px(px(FIND_PAD))
            .gap(px(FIND_PAD))
            .items_center()
            .bg(fill(p.page))
            .border_b_1()
            .border_l_1()
            .border_r_1()
            .border_color(fill(p.line))
            .rounded_b(px(p.sizes.radius))
            .text_size(px(p.sizes.small()))
            .cursor(CursorStyle::Arrow)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // The field passes Enter on, and the platform would then type it.
            .on_action(cx.listener(|_, _: &Enter, _, _| {}))
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.close_find(window, cx)))
            .child(
                div().w(px(FIND_INPUT_W)).child(
                    Input::new(&find.input)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .p_0()
                        .text_size(px(p.sizes.small()))
                        .text_color(fill(p.text)),
                ),
            )
            .child(
                div()
                    .min_w(px(FIND_COUNT_W))
                    .text_color(fill(p.muted))
                    .children(self.find_label()),
            )
            .child(Self::pop_act(
                action("pdf-find-prev", "Prev", p),
                |this, _, cx| this.step_match(false, cx),
                cx,
            ))
            .child(Self::pop_act(
                action("pdf-find-next", "Next", p),
                |this, _, cx| this.step_match(true, cx),
                cx,
            ))
            .child(Self::pop_act(
                action("pdf-find-close", "\u{d7}", p),
                Self::close_find,
                cx,
            ));
        Some(bar.into_any_element())
    }

    /// A button of the popover or the find bar. The press stops there, so it neither
    /// moves the focus nor reaches the page.
    fn pop_act(
        button: Stateful<gpui_kit::Div>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        button.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                f(this, window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }),
        )
    }

    fn page_el(&self, i: usize, p: Skin, cx: &mut Context<Self>) -> AnyElement {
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
            .bg(fill(p.page))
            .border_1()
            .border_color(fill(p.line))
            .cursor(match self.mode {
                HighlightKind::Text => CursorStyle::IBeam,
                HighlightKind::Area => CursorStyle::Crosshair,
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e, window, cx| this.page_down(page, e, window, cx)),
            );
        let bounds = self.page_bounds.clone();
        let measure = canvas(
            move |b, _, _| {
                bounds.borrow_mut().insert(page, b);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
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
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(p.muted))
                    .child(msg)
            }
        }
        .child(measure)
        .children(self.marks(page, p))
        .children(self.popup_el(page, (w, h), p, cx))
        .into_any_element()
    }

    fn pages(&self, p: Skin, cx: &mut Context<Self>) -> AnyElement {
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
            .children(shown.map(|i| self.page_el(i, p, cx)))
            .child(div().h(px(below)).flex_none())
            .into_any_element()
    }

    fn error_page(&self, message: String, p: Skin) -> AnyElement {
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
            .map_or_else(Skin::default, Look::skin);
        self.dpr = window.scale_factor();
        if !self.tint_chosen {
            self.apply_tint(tint_for_theme(is_dark(cx)), cx);
        }
        let root = v_flex()
            .id("rnote-pdf")
            .size_full()
            .bg(fill(p.page))
            .map(|d| crate::frame::round_page(d, cx))
            .track_focus(&self.focus)
            .key_context("Pdf")
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|this, _: &Search, window, cx| this.open_find(window, cx)))
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui_size))
            .text_color(fill(p.text))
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
        let find = self.find_el(p, cx);
        if self.follow_scroll {
            let y = -self.scroll_handle.offset().y.as_f32();
            let page = page_at(
                &self.tops,
                y + 0.25 * self.scroll_handle.bounds().size.height.as_f32(),
            );
            self.current_page = page + 1;
        }
        self.ensure_pages(cx);
        self.ensure_comment_input(window, cx);
        root.on_mouse_move(cx.listener(Self::drag_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::drag_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::drag_up))
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("pdf-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll_handle)
                            .on_scroll(cx.listener(Self::on_scroll))
                            .child(self.pages(p, cx)),
                    )
                    .children(find),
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
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::{
        Entity, Modifiers, Pixels, Point, ScrollDelta, TestAppContext, VisualTestContext,
    };
    use rnote_pdf::parse_highlights;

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
            modifiers: crate::main_modifiers(),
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

    type Events = Rc<RefCell<Vec<PdfViewEvent>>>;

    fn open_logged(
        path: PathBuf,
        cx: &mut TestAppContext,
    ) -> (Entity<PdfView>, Events, &mut VisualTestContext) {
        let (view, cx) = open_at(path, cx);
        let log = Events::default();
        let seen = log.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, ev: &PdfViewEvent, _| {
                seen.borrow_mut().push(ev.clone())
            })
            .detach();
        });
        until(&view, cx, |v| v.page_count() == 2 && v.has_page_text(1));
        (view, log, cx)
    }

    /// The window point at `[x, y]` of page 1, each a part of the page.
    fn on_page(x: f32, y: f32, cx: &mut VisualTestContext) -> Point<Pixels> {
        let b = cx.debug_bounds("pdf-page-1").expect("page 1");
        b.origin + point(b.size.width * x, b.size.height * y)
    }

    fn drag(from: [f32; 2], to: [f32; 2], cx: &mut VisualTestContext) {
        let (a, b) = (on_page(from[0], from[1], cx), on_page(to[0], to[1], cx));
        let none = Modifiers::default();
        cx.simulate_mouse_down(a, MouseButton::Left, none);
        cx.simulate_mouse_move(b, Some(MouseButton::Left), none);
        cx.simulate_mouse_up(b, MouseButton::Left, none);
        draw(cx);
    }

    fn press(id: &'static str, cx: &mut VisualTestContext) {
        click(id, cx);
        draw(cx);
    }

    fn highlights(view: &Entity<PdfView>, cx: &mut VisualTestContext) -> Vec<PdfHighlight> {
        view.read_with(cx, |v, _| v.highlights().to_vec())
    }

    /// The content of the last save, checked to name the sidecar and to parse back to
    /// what the view holds.
    fn saved(view: &Entity<PdfView>, log: &Events, cx: &mut VisualTestContext) -> String {
        let Some(PdfViewEvent::SaveHighlights {
            sidecar_path,
            content,
            ..
        }) = log.borrow().last().cloned()
        else {
            panic!("no save: {:?}", log.borrow());
        };
        assert_eq!(sidecar_path, ".paper.pdf.highlights.json");
        let held = highlights(view, cx);
        let parsed = parse_highlights(&content);
        assert_eq!(parsed.len(), held.len(), "{content}");
        for (a, b) in parsed.iter().zip(&held) {
            assert_eq!(
                (&a.id, a.page, a.kind, a.color, &a.quote, &a.comment),
                (&b.id, b.page, b.kind, b.color, &b.quote, &b.comment)
            );
        }
        content
    }

    fn area_on_page_1(id: &str) -> PdfHighlight {
        PdfHighlight {
            id: id.into(),
            page: 1,
            kind: HighlightKind::Area,
            color: HighlightColor::Yellow,
            rects: vec![[0.2, 0.5, 0.4, 0.2]],
            quote: String::new(),
            comment: Some("first".into()),
        }
    }

    #[gpui_kit::test]
    fn dragging_across_text_makes_a_highlight_with_its_quote(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, log, cx) = open_logged(path, cx);
        drag([0.1, 0.31], [0.28, 0.31], cx);
        assert!(highlights(&view, cx).is_empty(), "not before Save");
        press("pdf-save", cx);

        let held = highlights(&view, cx);
        assert_eq!(held.len(), 1);
        let id = held[0].id.clone();
        assert!(id.starts_with("hl-") && id.len() == 9, "{id}");
        assert_eq!(held[0].quote, "One");
        assert_eq!(held[0].kind, HighlightKind::Text);
        assert_eq!(held[0].color, HighlightColor::Yellow);
        assert_eq!(held[0].comment, None);
        let [x, y, w, h] = held[0].rects[0];
        assert!(
            x > 0.05 && y > 0.2 && x + w < 0.4 && y + h < 0.45,
            "{held:?}"
        );
        assert!(saved(&view, &log, cx).contains("\"quote\": \"One\""));
        assert!(cx.debug_bounds("pdf-save").is_none(), "the popover closed");
        let mark: &'static str = Box::leak(format!("pdf-hl-{id}").into_boxed_str());
        assert!(cx.debug_bounds(mark).is_some(), "drawn on the page");
    }

    #[gpui_kit::test]
    fn a_drag_in_area_mode_needs_a_size_and_takes_a_color_and_comment(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, log, cx) = open_logged(path, cx);
        press("pdf-area", cx);
        drag([0.2, 0.5], [0.21, 0.7], cx);
        assert!(cx.debug_bounds("pdf-save").is_none(), "too narrow");

        drag([0.6, 0.7], [0.2, 0.5], cx);
        press("pdf-comment", cx);
        let zoom = view.read_with(cx, |v, _| v.zoom());
        cx.simulate_input("a-0 fig");
        cx.simulate_keystrokes("left right pagedown");
        draw(cx);
        assert_eq!(
            view.read_with(cx, |v, _| v.zoom()),
            zoom,
            "the field keeps the keys"
        );
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 1);
        press("pdf-color-green", cx);

        let held = highlights(&view, cx);
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].kind, HighlightKind::Area);
        assert_eq!(held[0].color, HighlightColor::Green);
        assert_eq!(held[0].quote, "");
        assert_eq!(held[0].comment.as_deref(), Some("a-0 fig"));
        for (got, want) in held[0].rects[0].iter().zip([0.2, 0.5, 0.4, 0.2]) {
            assert!((got - want).abs() < 0.02, "{:?}", held[0].rects);
        }
        saved(&view, &log, cx);
    }

    #[gpui_kit::test]
    fn a_click_on_a_highlight_recolors_edits_copies_and_deletes_it(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, log, cx) = open_logged(path, cx);
        view.update(cx, |v, cx| {
            v.set_highlights(vec![area_on_page_1("hl-1")], cx)
        });
        draw(cx);
        assert!(log.borrow().is_empty(), "loading saves nothing");
        let at = on_page(0.4, 0.6, cx);

        cx.simulate_click(at, Modifiers::default());
        draw(cx);
        press("pdf-copy-link", cx);
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
        assert_eq!(copied.as_deref(), Some("[[paper.pdf#hl-1]]"));
        press("pdf-color-red", cx);
        assert_eq!(highlights(&view, cx)[0].color, HighlightColor::Red);
        assert_eq!(highlights(&view, cx)[0].comment.as_deref(), Some("first"));
        saved(&view, &log, cx);

        press("pdf-comment", cx);
        cx.simulate_input(" second");
        cx.simulate_keystrokes("enter");
        draw(cx);
        let comment = highlights(&view, cx)[0].comment.clone().unwrap();
        assert!(comment.contains("second"), "{comment}");
        saved(&view, &log, cx);

        cx.update(|window, _| window.activate_window());
        cx.simulate_click(at, Modifiers::default());
        draw(cx);
        press("pdf-comment", cx);
        cx.simulate_input(" third");
        cx.update(|window, cx| {
            let elsewhere = view.read(cx).focus.clone();
            window.focus(&elsewhere, cx);
        });
        draw(cx);
        let comment = highlights(&view, cx)[0].comment.clone().unwrap();
        assert!(comment.contains("third"), "kept on blur: {comment}");
        saved(&view, &log, cx);

        press("pdf-delete", cx);
        assert!(highlights(&view, cx).is_empty());
        assert!(parse_highlights(&saved(&view, &log, cx)).is_empty());
    }

    #[gpui_kit::test]
    fn a_comment_set_from_outside_saves_once_and_closes_its_popover(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, log, cx) = open_logged(path, cx);
        view.update(cx, |v, cx| {
            v.set_highlights(vec![area_on_page_1("hl-1")], cx)
        });
        draw(cx);
        let at = on_page(0.4, 0.6, cx);
        cx.simulate_click(at, Modifiers::default());
        draw(cx);
        assert!(cx.debug_bounds("pdf-comment").is_some());

        view.update(cx, |v, cx| {
            v.set_highlight_comment("hl-1", Some("from the panel".into()), cx)
        });
        draw(cx);
        assert!(cx.debug_bounds("pdf-comment").is_none(), "no stale field");
        let held = highlights(&view, cx);
        assert_eq!(held[0].comment.as_deref(), Some("from the panel"));
        saved(&view, &log, cx);

        let count = log.borrow().len();
        view.update(cx, |v, cx| {
            v.set_highlight_comment("hl-1", Some("from the panel".into()), cx);
            v.set_highlight_comment("hl-gone", Some("nothing".into()), cx);
        });
        draw(cx);
        assert_eq!(log.borrow().len(), count);
    }

    #[gpui_kit::test]
    fn escape_drops_a_new_selection(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, log, cx) = open_logged(path, cx);
        drag([0.1, 0.31], [0.28, 0.31], cx);
        cx.simulate_keystrokes("escape");
        draw(cx);
        assert!(cx.debug_bounds("pdf-save").is_none());

        drag([0.1, 0.31], [0.28, 0.31], cx);
        press("pdf-comment", cx);
        cx.simulate_keystrokes("escape");
        draw(cx);
        assert!(cx.debug_bounds("pdf-save").is_none(), "from the field too");
        assert!(highlights(&view, cx).is_empty());
        assert!(log.borrow().is_empty());
    }

    #[gpui_kit::test]
    fn a_jump_to_a_highlight_waits_for_the_highlights(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, log, cx) = open_logged(path, cx);
        view.update(cx, |v, cx| v.jump_to_highlight("hl-2", cx));
        assert_eq!(
            view.read_with(cx, |v, _| v.active_highlight().map(str::to_string)),
            None
        );
        let second = PdfHighlight {
            page: 2,
            ..area_on_page_1("hl-2")
        };
        view.update(cx, |v, cx| v.set_highlights(vec![second], cx));
        view.read_with(cx, |v, _| {
            assert_eq!(v.current_page(), 2);
            assert_eq!(v.active_highlight(), Some("hl-2"));
        });
        assert!(log.borrow().is_empty(), "a jump saves nothing");
    }

    #[gpui_kit::test]
    fn copy_markdown_copies_clean_markdown_and_delete_by_id_saves(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, log, cx) = open_logged(path, cx);
        view.update(cx, |v, cx| {
            v.set_highlights(vec![area_on_page_1("hl-1")], cx)
        });
        draw(cx);
        press("pdf-copy-markdown", cx);
        let copied = cx
            .update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
            .unwrap();
        assert_eq!(
            copied,
            "# paper\n\n> [Area highlight] \u{2014} [[paper.pdf#hl-1|p. 1]]\n\nfirst\n"
        );
        assert!(!copied.contains("<!--"));
        assert!(log.borrow().is_empty(), "a copy saves nothing");

        view.update(cx, |v, cx| v.delete_highlight("hl-gone", cx));
        assert!(log.borrow().is_empty());
        view.update(cx, |v, cx| v.delete_highlight("hl-1", cx));
        assert!(highlights(&view, cx).is_empty());
        assert!(parse_highlights(&saved(&view, &log, cx)).is_empty());
    }

    #[gpui_kit::test]
    fn a_page_that_failed_to_render_is_not_asked_for_again(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        view.update(cx, |v, cx| {
            v.release_images(cx);
            let key = v.key(1);
            v.page_ready(key, Err("broken".into()), cx);
            v.ensure_pages(cx);
            assert!(!v.inflight.contains(&key));
        });
    }

    #[gpui_kit::test]
    fn the_page_texts_kept_stay_bounded_and_go_with_the_images(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        view.update(cx, |v, cx| {
            for page in 100..130 {
                v.text_inflight.insert(page);
                v.text_ready(page, Err("no page".into()), cx);
            }
            assert_eq!(v.page_texts.len(), MAX_TEXTS);
            assert!(v.page_texts.contains_key(&1), "the near page stays");
            v.release_images(cx);
            assert!(v.page_texts.is_empty());
        });
    }

    fn find_label(view: &Entity<PdfView>, cx: &mut VisualTestContext) -> Option<String> {
        view.read_with(cx, |v, _| v.find_label())
    }

    fn active_match(view: &Entity<PdfView>, cx: &mut VisualTestContext) -> (usize, usize) {
        view.read_with(cx, |v, _| (v.search_active, v.current_page()))
    }

    /// Lets the pause after a typed key pass, then waits for the reply.
    fn searched(view: &Entity<PdfView>, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(SEARCH_PAUSE);
        until(view, cx, |v| v.search_status != SearchStatus::Searching);
        draw(cx);
    }

    fn view_focused(view: &Entity<PdfView>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| view.read(cx).focus.is_focused(window))
    }

    fn keys(keys: &str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(keys);
        draw(cx);
    }

    #[gpui_kit::test]
    fn the_edit_menu_finds_in_the_pdf(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        cx.dispatch_action(Search);
        draw(cx);
        assert_eq!(find_label(&view, cx).as_deref(), Some(""));
        assert!(!view_focused(&view, cx), "the find field has the keyboard");
    }

    #[gpui_kit::test]
    fn cmd_f_finds_in_the_pdf_and_steps_across_pages(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        assert_eq!(find_label(&view, cx), None);
        assert!(cx.debug_bounds("pdf-find").is_none());

        keys("secondary-f", cx);
        assert!(cx.debug_bounds("pdf-find").is_some());
        assert_eq!(find_label(&view, cx).as_deref(), Some(""));
        assert!(!view_focused(&view, cx), "the find field has the keyboard");
        cx.simulate_input("o");
        searched(&view, cx);
        assert_eq!(find_label(&view, cx).as_deref(), Some("1 / 2"));
        assert_eq!(active_match(&view, cx), (0, 1));
        assert!(cx.debug_bounds("pdf-find-active").is_some(), "marked");
        assert!(cx.debug_bounds("pdf-find-hit-1").is_some(), "page 2 too");

        keys("enter", cx);
        assert_eq!(find_label(&view, cx).as_deref(), Some("2 / 2"));
        assert_eq!(active_match(&view, cx), (1, 2));
        keys("enter", cx);
        assert_eq!(active_match(&view, cx), (0, 1), "wraps to the first");
        keys("shift-enter", cx);
        assert_eq!(active_match(&view, cx), (1, 2), "wraps to the last");
        press("pdf-find-next", cx);
        assert_eq!(active_match(&view, cx), (0, 1));
        press("pdf-find-prev", cx);
        assert_eq!(active_match(&view, cx), (1, 2));
        keys("enter", cx);
        assert_eq!(active_match(&view, cx), (0, 1), "a button keeps the field");

        keys("escape", cx);
        assert_eq!(find_label(&view, cx), None);
        assert!(cx.debug_bounds("pdf-find").is_none());
        assert!(cx.debug_bounds("pdf-find-active").is_none());
        assert!(view.read_with(cx, |v, _| v.search_hits.is_empty()));
        assert!(view_focused(&view, cx), "the pages have the keyboard again");
    }

    #[gpui_kit::test]
    fn a_search_starts_at_the_page_in_view(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        view.update(cx, |v, cx| v.jump_to_page(2, cx));
        keys("secondary-f", cx);
        cx.simulate_input("o");
        searched(&view, cx);
        assert_eq!(find_label(&view, cx).as_deref(), Some("2 / 2"));
        assert_eq!(active_match(&view, cx), (1, 2));
    }

    #[gpui_kit::test]
    fn the_find_field_keeps_its_keys(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        keys("secondary-f", cx);
        let zoom = view.read_with(cx, |v, _| v.zoom());
        keys("= - - 0 + j k left right pagedown", cx);
        assert_eq!(view.read_with(cx, |v, _| v.zoom()), zoom);
        assert_eq!(view.read_with(cx, |v, _| v.current_page()), 1);
    }

    #[gpui_kit::test]
    fn only_the_last_query_counts_and_no_match_says_so(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        keys("secondary-f", cx);
        cx.simulate_input("o");
        cx.simulate_input("qq");
        searched(&view, cx);
        assert_eq!(find_label(&view, cx).as_deref(), Some("0 / 0"));
        keys("enter", cx);
        assert_eq!(active_match(&view, cx), (0, 1));
        keys("backspace backspace backspace", cx);
        assert_eq!(find_label(&view, cx).as_deref(), Some(""));
        searched(&view, cx);
        assert_eq!(find_label(&view, cx).as_deref(), Some(""));
    }

    #[gpui_kit::test]
    fn escape_from_the_pages_and_the_close_button_end_the_find(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        keys("secondary-f", cx);
        cx.update(|window, cx| {
            let pages = view.read(cx).focus.clone();
            window.focus(&pages, cx);
        });
        keys("escape", cx);
        assert_eq!(find_label(&view, cx), None);

        keys("secondary-f", cx);
        cx.simulate_input("o");
        searched(&view, cx);
        press("pdf-find-close", cx);
        assert_eq!(find_label(&view, cx), None);
        assert!(view_focused(&view, cx));

        keys("secondary-f", cx);
        cx.simulate_input("o");
        view.update(cx, |v, cx| v.release_images(cx));
        cx.executor().advance_clock(SEARCH_PAUSE);
        cx.run_until_parked();
        assert_eq!(find_label(&view, cx), None);
        assert!(view.read_with(cx, |v, _| v.search_hits.is_empty()));
    }

    #[gpui_kit::test]
    fn a_match_low_on_a_tall_page_is_scrolled_into_view(cx: &mut TestAppContext) {
        let (_dir, path) = pdf_on_disk();
        let (view, _log, cx) = open_logged(path, cx);
        cx.simulate_resize(gpui_kit::size(px(800.0), px(200.0)));
        view.update(cx, |v, cx| v.set_zoom(ZOOM_MAX, cx));
        draw(cx);
        keys("secondary-f", cx);
        cx.simulate_input("o");
        searched(&view, cx);
        let at = cx.debug_bounds("pdf-find-active").expect("the match");
        assert!(at.origin.y < px(200.0), "{at:?}");
        assert!(at.origin.y > px(0.0), "{at:?}");
    }
}
