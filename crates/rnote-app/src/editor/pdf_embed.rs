//! The block under a `![[file.pdf#hl-x]]` line: the quote of a text highlight or the
//! figure of an area highlight, with a link into the PDF.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, CursorStyle, Entity, MouseButton, Pixels, RenderImage, div, img, px,
};
use rnote_pdf::{HighlightKind, PdfHighlight, PdfService, TintMode};

use super::{EditorEvent, EditorStyle, EditorView};
use crate::board_view::{PDF_CROP_SCALE, card_tint, crop_around};
use crate::pdf_view::{render_image, swatch};

use crate::theme::{self, Skin};

const BAR: f32 = 3.0;
const INSET: f32 = 10.0;
const ROW: f32 = 20.0;
const FIGURE_H: f32 = 200.0;
const QUOTE_ROWS: usize = 3;
/// The width of an average character of the UI font, as a part of its size. It is
/// generous, so a quote gets at least the rows it wraps to.
const CHAR_W: f32 = 0.55;
/// More figures than one screen holds, so the ones in view never push each other out.
const MAX_FIGURES: usize = 32;

/// A highlight that a `![[file.pdf#hl-x]]` line names.
#[derive(Debug, Clone, PartialEq)]
pub struct HighlightEmbed {
    /// The vault path of the PDF.
    pub pdf: String,
    /// The PDF on disk.
    pub file: PathBuf,
    pub modified: Option<SystemTime>,
    pub highlight: PdfHighlight,
}

/// Gives the highlight that the inside of a `![[...]]` names, when the vault has it.
pub type PeekHighlight = Rc<dyn Fn(&str) -> Option<HighlightEmbed>>;

type FigureKey = (PathBuf, String);
type Crop = (Option<SystemTime>, usize, [u32; 4], TintMode);

#[derive(Clone)]
pub(super) enum Figure {
    Loading,
    Shown(Arc<RenderImage>),
    Failed,
}

/// The rendered figures of one editor's area highlight embeds.
#[derive(Default)]
pub(super) struct Figures(HashMap<FigureKey, (Crop, Figure)>);

impl Figures {
    /// Drops every figure, from the GPU as well.
    pub(super) fn release(&mut self, cx: &mut App) {
        for (_, (_, figure)) in self.0.drain() {
            if let Figure::Shown(image) = figure {
                cx.drop_image(image, None);
            }
        }
    }
}

impl EditorView {
    /// The figure of the area highlight `found`, rendered on a worker the first time.
    fn figure(
        &mut self,
        service: PdfService,
        found: &HighlightEmbed,
        cx: &mut Context<Self>,
    ) -> Figure {
        let Some(rect) = crop_around(&found.highlight.rects) else {
            return Figure::Failed;
        };
        let (file, page, tint) = (found.file.clone(), found.highlight.page, card_tint(cx));
        let key = (file.clone(), found.highlight.id.clone());
        let crop = (found.modified, page, rect.map(f32::to_bits), tint);
        if let Some((old, figure)) = self.figures.0.get(&key)
            && *old == crop
        {
            return figure.clone();
        }
        let previous = self.figures.0.remove(&key);
        if self.figures.0.len() >= MAX_FIGURES {
            self.figures.release(cx);
        }
        let shown = match previous {
            Some((_, Figure::Shown(image))) => Figure::Shown(image),
            _ => Figure::Loading,
        };
        self.figures.0.insert(key.clone(), (crop, shown.clone()));
        cx.spawn(async move |this, cx| {
            let image = cx
                .background_executor()
                .spawn(async move {
                    let page = service.render_crop(&file, page, rect, PDF_CROP_SCALE, tint)?;
                    render_image(&page)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some((current, slot)) = this.figures.0.get_mut(&key)
                    && *current == crop
                {
                    if let Figure::Shown(old) = slot {
                        cx.drop_image(old.clone(), None);
                    }
                    *slot = image.map_or(Figure::Failed, Figure::Shown);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        shown
    }
}

/// The quote on one line of text, or what stands for an area with none.
fn quote_text(highlight: &PdfHighlight) -> String {
    highlight
        .quote
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_rows(quote: &str, width: Pixels, style: &EditorStyle) -> usize {
    let per_row = ((width.as_f32() - BAR - INSET) / (style.ui_size.as_f32() * CHAR_W)).max(1.0);
    ((quote.chars().count() as f32 / per_row).ceil() as usize).clamp(1, QUOTE_ROWS)
}

/// The px of room the block takes in a column `width` wide.
pub(super) fn height(found: Option<&HighlightEmbed>, width: Pixels, style: &EditorStyle) -> f32 {
    let Some(found) = found else {
        return ROW;
    };
    let hl = &found.highlight;
    let body = match hl.kind {
        HighlightKind::Text => quote_rows(&quote_text(hl), width, style) as f32 * ROW,
        HighlightKind::Area => FIGURE_H,
    };
    let comment = if hl.comment.is_some() { ROW } else { 0.0 };
    body + comment + ROW
}

/// The figure that the block of `found` shows, when it is an area highlight.
pub(super) fn figure_of(
    view: &Entity<EditorView>,
    found: &HighlightEmbed,
    cx: &mut App,
) -> Option<Figure> {
    if found.highlight.kind != HighlightKind::Area {
        return None;
    }
    let service = view.read(cx).pdf.as_ref().map(|(s, _)| s.clone())?;
    Some(view.update(cx, |this, cx| this.figure(service, found, cx)))
}

/// The block for the `n`th overlay of a frame, `width` wide.
pub(super) fn element(
    view: &Entity<EditorView>,
    n: usize,
    found: Option<Rc<HighlightEmbed>>,
    figure: Option<Figure>,
    width: Pixels,
    style: &EditorStyle,
    p: Skin,
) -> AnyElement {
    let block = v_flex()
        .id(("rnote-embed-highlight", n))
        .w(width)
        .h(px(height(found.as_deref(), width, style)))
        .pl(px(INSET))
        .border_l(px(BAR))
        .overflow_hidden()
        .line_height(px(ROW))
        .font_family(style.ui_family.clone())
        .text_size(style.ui_size)
        .text_color(theme::fill(p.text));
    let Some(found) = found else {
        return block
            .debug_selector(|| "embed-highlight-missing".into())
            .border_color(theme::fill(p.line))
            .text_color(theme::fill(p.muted))
            .child("PDF highlight not found")
            .into_any_element();
    };
    let hl = &found.highlight;
    let body = match hl.kind {
        HighlightKind::Text => {
            let quote = quote_text(hl);
            let rows = quote_rows(&quote, width, style);
            div()
                .debug_selector(|| "embed-highlight-quote".into())
                .h(px(rows as f32 * ROW))
                .line_clamp(rows)
                .child(quote)
        }
        HighlightKind::Area => {
            let room = div().h(px(FIGURE_H)).text_color(theme::fill(p.muted));
            match figure.unwrap_or(Figure::Failed) {
                Figure::Shown(image) => room
                    .debug_selector(|| "embed-highlight-figure".into())
                    .child(
                        img(image)
                            .max_w(width - px(BAR + INSET))
                            .max_h(px(FIGURE_H)),
                    ),
                Figure::Loading => room.child("Loading figure..."),
                Figure::Failed => room
                    .debug_selector(|| "embed-highlight-unavailable".into())
                    .child("Figure unavailable"),
            }
        }
    };
    let comment = hl.comment.as_ref().map(|c| {
        div()
            .h(px(ROW))
            .truncate()
            .italic()
            .text_color(theme::fill(p.muted))
            .child(c.split_whitespace().collect::<Vec<_>>().join(" "))
    });
    let name = found.pdf.rsplit('/').next().unwrap_or(&found.pdf);
    let target = format!("{}#{}", found.pdf, hl.id);
    let view = view.clone();
    let link = div()
        .id(("rnote-embed-highlight-link", n))
        .debug_selector(|| "embed-highlight-link".into())
        .h(px(ROW))
        .flex()
        .items_center()
        .cursor(CursorStyle::PointingHand)
        .text_size(px(p.sizes.small()))
        .text_color(theme::fill(p.muted))
        .hover(move |d| d.text_color(theme::fill(p.text)).underline())
        .child(format!("{name} \u{b7} p. {}", hl.page))
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            let (target, split) = (target.clone(), e.modifiers.secondary(cx));
            view.update(cx, |_, cx| cx.emit(EditorEvent::OpenLink { target, split }));
            cx.stop_propagation();
        });
    block
        .border_color(theme::fill(swatch(hl.color)))
        .child(body)
        .children(comment)
        .child(div().flex().child(link))
        .into_any_element()
}
