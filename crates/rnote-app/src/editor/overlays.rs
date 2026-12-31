//! The elements that lie over the text: tables, images, equations and buttons.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, CursorStyle, Entity, MouseButton, Pixels, Point, SharedString,
    Window, canvas, div, point, px, size,
};
use rnote_core::Board;

use super::custom_blocks::{BlockStyle, RenderedBlock};
use super::grid::{self, Change};
use super::pdf_embed::HighlightEmbed;
use super::style::EditorStyle;
use super::{
    EMBED_BOARD_H, EMBED_IMAGE_H, EMBED_NOTE_ROW, EditorEvent, EditorView, FOLD_GAP, FOLD_W,
    FrameLine, blocks, custom_blocks, markdown_edit, math_render, pdf_embed,
};

use crate::theme::{self, Skin};

/// The inset of an embedded note and its bar, and of the label of a board, in px.
const EMBED_NOTE_INSET: f32 = 10.0;
const EMBED_NOTE_BAR: f32 = 2.0;
const EMBED_BOARD_LABEL: f32 = 8.0;
/// The gap between a folded heading's text and its `...`, in px.
const FOLD_DOTS_GAP: f32 = 6.0;
/// The gap between the language tag and `Copy` over a code block, in px.
const CODE_TAG_GAP: f32 = 10.0;

/// What an embed line shows under its text.
#[derive(Debug, Clone)]
pub(super) enum EmbedBlock {
    Image(PathBuf),
    Note {
        target: String,
        lines: Rc<[String]>,
    },
    Board {
        target: String,
        board: Rc<Board>,
    },
    /// `None` when the vault has no such PDF or highlight.
    Highlight {
        found: Option<Rc<HighlightEmbed>>,
    },
}

/// A control or block drawn over the text, placed from the frame.
#[derive(Debug, Clone)]
pub(super) enum Overlay {
    Part {
        at: usize,
        y: Pixels,
    },
    Make {
        y: Pixels,
    },
    /// The opening fence of a code block: the language tag and `Copy`.
    Code {
        fence: usize,
        y: Pixels,
        row_h: Pixels,
        lang: Option<SharedString>,
    },
    /// A heading or a list item with lines under it: the fold button at `x`, and when folded a
    /// `...` or the count of `items` under it after its text.
    Fold {
        line: usize,
        x: Pixels,
        items: Option<usize>,
        y: Pixels,
        row_h: Pixels,
        folded: bool,
        end: Point<Pixels>,
    },
    /// An embedded image or note, from `y` to the end of its room.
    Embed {
        y: Pixels,
        block: EmbedBlock,
    },
    /// The rendered block of the fence that opens on line `fence_start`, from `y` to the
    /// end of its room.
    CustomBlock {
        y: Pixels,
        block: RenderedBlock,
        fence_start: usize,
    },
    /// The buttons at the edges of the table that starts at line `line`.
    Grid {
        line: usize,
        rows: usize,
        columns: usize,
        top: Pixels,
        bottom: Pixels,
        /// The last row is in view, so there is room for a button under it.
        has_end: bool,
    },
    /// The equation of a `$$` block, from `y` to the end of its room. A click puts the
    /// caret on byte `edit_at`, in its source.
    Math {
        y: Pixels,
        latex: String,
        edit_at: usize,
    },
}

/// Builds and places the elements of `overlays` for a text area at `o`, `text_w` wide.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_overlays(
    view: &Entity<EditorView>,
    overlays: Vec<Overlay>,
    o: Point<Pixels>,
    text_w: Pixels,
    style: &EditorStyle,
    p: Skin,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let line = size(AvailableSpace::MinContent, AvailableSpace::MinContent);
    let block = size(AvailableSpace::Definite(text_w), AvailableSpace::MinContent);
    let small = |row_h: Pixels| {
        div()
            .flex()
            .items_center()
            .h(row_h)
            .font_family(style.ui_family.clone())
            .text_size(px(p.sizes.small()))
            .text_color(theme::fill(p.muted))
    };
    view.update(cx, |this, _| this.previews.next_frame());
    let is_quiet = style.hides_folds && !view.read(cx).pointer_in;
    let mut out = Vec::new();
    for (n, ov) in overlays.into_iter().enumerate() {
        let figure = match &ov {
            Overlay::Embed {
                block: EmbedBlock::Highlight { found: Some(found) },
                ..
            } => pdf_embed::figure_of(view, found, cx),
            _ => None,
        };
        let table = match &ov {
            Overlay::CustomBlock {
                block: b @ (RenderedBlock::Table { .. } | RenderedBlock::Lanes(_)),
                fence_start,
                y,
                ..
            } => {
                let this = view.read(cx);
                let editing = this.tables.open_cell(*fence_start);
                let naming = this.tables.naming(*fence_start);
                let shown = f32::from(-*y)..f32::from(this.frame.bounds.size.height - *y);
                let previews = match custom_blocks::rows_with_previews(b, &shown) {
                    [] => HashMap::new(),
                    rows => view.update(cx, |this, cx| this.previews(rows, cx)),
                };
                Some((editing, naming, shown, previews))
            }
            _ => None,
        };
        if let Overlay::Make { y } = &ov
            && let Some((_, _, draw)) = view.read(cx).make_line.clone()
        {
            let mut el = draw(window, cx);
            el.layout_as_root(block, window, cx);
            el.prepaint_at(point(o.x, o.y + *y), window, cx);
            out.push(el);
            continue;
        }
        let part = if let Overlay::Part { at, .. } = &ov {
            view.read(cx)
                .part_host
                .as_ref()
                .and_then(|w| w.upgrade())
                .map(|host| host.update(cx, |w, cx| w.part_row(view.clone(), *at, p, cx)))
        } else {
            None
        };
        type Draw<'a> = (&'a mut Window, &'a mut App);
        let mut place =
            |(window, cx): Draw, mut el: AnyElement, at: Point<Pixels>, space, right| {
                let sz = el.layout_as_root(space, window, cx);
                let x = if right {
                    at.x + text_w - sz.width
                } else {
                    at.x
                };
                el.prepaint_at(point(x, at.y), window, cx);
                out.push(el);
            };
        match ov {
            Overlay::Make { .. } => {}
            Overlay::Part { y, .. } => {
                if let Some(el) = part {
                    place((window, cx), el, point(o.x, o.y + y), block, false);
                } else {
                    place(
                        (window, cx),
                        small(px(38.)).child("Secret").into_any_element(),
                        point(o.x, o.y + y),
                        block,
                        false,
                    );
                }
            }
            Overlay::Code {
                fence,
                y,
                row_h,
                lang,
            } => {
                let v = view.clone();
                let copy = div()
                    .id(("rnote-code-copy", fence))
                    .cursor(CursorStyle::PointingHand)
                    .child("Copy")
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        v.update(cx, |this, cx| this.copy_code(fence, cx));
                        cx.stop_propagation();
                    });
                let row = small(row_h)
                    .gap(px(CODE_TAG_GAP))
                    .pr(style.code.indent)
                    .children(lang)
                    .child(copy);
                place(
                    (window, cx),
                    row.into_any_element(),
                    point(o.x, o.y + y),
                    line,
                    true,
                );
            }
            Overlay::Fold {
                line: ix,
                x,
                items,
                y,
                row_h,
                folded,
                end,
            } => {
                let toggle = |el: gpui_kit::Stateful<gpui_kit::Div>| {
                    let v = view.clone();
                    el.cursor(CursorStyle::PointingHand).on_mouse_down(
                        MouseButton::Left,
                        move |_, _, cx| {
                            v.update(cx, |this, cx| this.toggle_fold(ix, cx));
                            cx.stop_propagation();
                        },
                    )
                };
                let is_near = view.read(cx).hover_line == Some(ix);
                let glyph = if folded { "\u{25b8}" } else { "\u{25be}" };
                let button = small(row_h)
                    .id(("rnote-fold", ix))
                    .w(px(FOLD_W))
                    .justify_center()
                    .when((is_quiet || items.is_some() && !is_near) && !folded, |d| {
                        d.opacity(0.0).hover(|d| d.opacity(1.0))
                    })
                    .child(glyph);
                let button = toggle(button);
                let at = point(o.x + x, o.y + y);
                place((window, cx), button.into_any_element(), at, line, false);
                if folded {
                    let dots = small(row_h).id(("rnote-fold-dots", ix)).child(match items {
                        Some(count) => format!("+{count}"),
                        None => "\u{2026}".to_string(),
                    });
                    let dots = toggle(dots);
                    let at = point(o.x + end.x + px(FOLD_DOTS_GAP), o.y + end.y);
                    place((window, cx), dots.into_any_element(), at, line, false);
                }
            }
            Overlay::CustomBlock {
                y,
                block: b,
                fence_start,
            } => {
                let (v_open, v_edit) = (view.clone(), view.clone());
                let open: custom_blocks::OpenRow = Rc::new(move |target, split, cx| {
                    v_open.update(cx, |_, cx| cx.emit(EditorEvent::OpenLink { target, split }));
                });
                let edit: custom_blocks::EditSource = Rc::new(move |_, window, cx| {
                    v_edit.update(cx, |this, cx| {
                        window.focus(&this.focus, cx);
                        this.go_to_line(fence_start + 1, cx);
                    });
                });
                let st = BlockStyle {
                    id: n,
                    width: text_w,
                    height: None,
                    zoom: 1.0,
                    ui: style.ui_family.clone(),
                    mono: style.mono_family.clone(),
                    p,
                };
                let table = table.map(|(editing, naming, shown, previews)| {
                    let v = view.clone();
                    custom_blocks::TableUi {
                        id: (view.entity_id(), fence_start),
                        act: Rc::new(move |action, window, cx| {
                            v.update(cx, |this, cx| {
                                this.table_action(fence_start, action, window, cx);
                            });
                        }),
                        editing,
                        naming,
                        view: shown,
                        previews,
                    }
                });
                let el = custom_blocks::element(&b, &st, table, open, edit, window, cx);
                place((window, cx), el, point(o.x, o.y + y), block, false);
            }
            Overlay::Grid {
                line: start,
                rows,
                columns,
                top,
                bottom,
                has_end,
            } => {
                let button = |id: &'static str, w, h, change, to| {
                    let v = view.clone();
                    small(h)
                        .id((id, start))
                        .debug_selector(move || id.into())
                        .w(w)
                        .justify_center()
                        .text_size(style.body_size)
                        .rounded(grid::ROUND)
                        .cursor(CursorStyle::PointingHand)
                        .hover(|d| {
                            let back = theme::tint(p.text, 0.07);
                            d.bg(back).text_color(theme::fill(p.text))
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            v.update(cx, |this, cx| {
                                window.focus(&this.focus, cx);
                                this.run_change(start, change, to, cx);
                            });
                            cx.stop_propagation();
                        })
                        .child("+")
                        .into_any_element()
                };
                let to = (0, columns);
                let change = Change::AddColumn(columns);
                let el = button("table-add-column", grid::SIDE, bottom - top, change, to);
                let at = point(o.x + text_w, o.y + top);
                place((window, cx), el, at, line, false);
                if has_end {
                    let to = (rows, 0);
                    let change = Change::AddRow(rows);
                    let el = button("table-add-row", text_w, grid::ROOM, change, to);
                    let at = point(o.x, o.y + bottom);
                    place((window, cx), el, at, line, false);
                }
            }
            Overlay::Math { y, latex, edit_at } => {
                let v = view.clone();
                let el = div()
                    .id(("rnote-math", n))
                    .debug_selector(|| "math-block".into())
                    .w(text_w)
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        v.update(cx, |this, cx| {
                            window.focus(&this.focus, cx);
                            this.go_to_byte(this.snap(edit_at), cx);
                        });
                        cx.stop_propagation();
                    })
                    .child(math_render::render_math_block(&latex, style));
                place(
                    (window, cx),
                    el.into_any_element(),
                    point(o.x, o.y + y),
                    block,
                    false,
                );
            }
            Overlay::Embed { y, block: b } => {
                let at = point(o.x, o.y + y);
                match b {
                    EmbedBlock::Image(path) => {
                        let el = div().w(text_w).h(px(EMBED_IMAGE_H)).child(
                            super::previews::vault_image(path)
                                .max_w(text_w)
                                .max_h(px(EMBED_IMAGE_H)),
                        );
                        place((window, cx), el.into_any_element(), at, block, false);
                    }
                    EmbedBlock::Note { target, lines } => {
                        let v = view.clone();
                        let el = div()
                            .id(("rnote-embed-note", n))
                            .w(text_w)
                            .h(px(lines.len() as f32 * EMBED_NOTE_ROW))
                            .pl(px(EMBED_NOTE_INSET))
                            .border_l(px(EMBED_NOTE_BAR))
                            .border_color(theme::fill(p.line))
                            .font_family(style.ui_family.clone())
                            .text_size(px(p.sizes.ui_size))
                            .text_color(theme::fill(p.muted))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                let target = target.clone();
                                v.update(cx, |_, cx| {
                                    cx.emit(EditorEvent::OpenLink {
                                        target,
                                        split: false,
                                    })
                                });
                                cx.stop_propagation();
                            })
                            .children(lines.iter().map(|l| {
                                div()
                                    .h(px(EMBED_NOTE_ROW))
                                    .line_height(px(EMBED_NOTE_ROW))
                                    .flex()
                                    .items_center()
                                    .truncate()
                                    .child(l.clone())
                            }));
                        place((window, cx), el.into_any_element(), at, block, false);
                    }
                    EmbedBlock::Board { target, board } => {
                        let v = view.clone();
                        let name = target.split(['|', '#']).next().unwrap_or("").to_string();
                        let el = div()
                            .id(("rnote-embed-board", n))
                            .relative()
                            .w(text_w)
                            .h(px(EMBED_BOARD_H))
                            .border_1()
                            .border_color(theme::fill(p.line))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                                let target = target.clone();
                                let split = e.modifiers.secondary(cx);
                                v.update(cx, |_, cx| {
                                    cx.emit(EditorEvent::OpenLink { target, split })
                                });
                                cx.stop_propagation();
                            })
                            .child(
                                canvas(
                                    |_, _, _| (),
                                    move |bounds, (), window, _| {
                                        crate::board_view::paint_miniature(
                                            &board, bounds, p, window,
                                        );
                                    },
                                )
                                .absolute()
                                .size_full(),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(EMBED_BOARD_LABEL))
                                    .left(px(EMBED_BOARD_LABEL))
                                    .font_family(style.ui_family.clone())
                                    .text_size(px(p.sizes.small()))
                                    .text_color(theme::fill(p.muted))
                                    .child(name),
                            );
                        place((window, cx), el.into_any_element(), at, block, false);
                    }
                    EmbedBlock::Highlight { found } => {
                        let el = pdf_embed::element(view, n, found, figure, text_w, style, p);
                        place((window, cx), el, at, block, false);
                    }
                }
            }
        }
    }
    out
}

impl EditorView {
    /// The controls and blocks over the lines in view: the code block tags, the fold
    /// buttons and the embedded images and notes.
    pub(super) fn overlays_for(&mut self, lines: &[FrameLine]) -> Vec<Overlay> {
        let count = self.editor.buffer().line_count();
        let mut out = Vec::new();
        out.extend(self.grid_overlay(lines));
        for l in lines {
            if self.make_height(l.ix) > px(0.) {
                out.push(Overlay::Make {
                    y: l.y + l.laid.height(),
                });
            }
            let text = self.line_text(l.ix);
            if let Some(r) = self.verbatim_range(l.ix) {
                if let Some(at) = self.part_lines.get(&r.start).map(|p| p.start) {
                    if l.ix + 1 == r.end {
                        out.push(Overlay::Part { at, y: l.y });
                    }
                    continue;
                }
                if r.start == l.ix
                    && !self.reveals(l.start..l.start + text.len())
                    && self.item_fence(&r).is_none()
                    && let Some(lang) = self.code_fence(&r)
                    && self.block_close(&r, lang.as_deref()).is_none()
                {
                    out.push(Overlay::Code {
                        fence: l.ix,
                        y: l.y + l.laid.pad_top,
                        row_h: l.laid.row_h,
                        lang,
                    });
                }
                if l.ix + 1 == r.end
                    && l.laid.extra > px(0.0)
                    && let Some(lang) = self.code_fence(&r)
                    && let Some((block, _)) = self.custom_block(&r, lang.as_deref())
                {
                    out.push(Overlay::CustomBlock {
                        y: l.y + l.laid.height() - l.laid.extra,
                        block,
                        fence_start: r.start,
                    });
                }
                continue;
            }
            if let Some(r) = self.math_range(l.ix, &text)
                && self.draws_math(&r)
            {
                if l.laid.extra > px(0.0) {
                    let (latex, edit_at) = self.math_source(&r);
                    out.push(Overlay::Math {
                        y: l.y + l.laid.height() - l.laid.extra,
                        latex,
                        edit_at,
                    });
                }
                continue;
            }
            if l.laid.extra > px(0.0)
                && let Some(block) = self.embed_block(&text)
            {
                out.push(Overlay::Embed {
                    y: l.y + l.laid.height() - l.laid.extra,
                    block,
                });
            }
            if !self.reveals(l.start..l.start + text.len())
                && let Some(r) = self.block_under(l.ix)
                && self.is_verbatim(r.start)
                && let Some(lang) = self.code_fence(&r)
            {
                out.push(Overlay::Code {
                    fence: r.start,
                    y: l.y + l.laid.pad_top,
                    row_h: l.laid.row_h,
                    lang,
                });
            }
            if self.is_zoomed_item(l.ix) {
                continue;
            }
            let folded = self.is_folded(l.ix);
            let mut items = None;
            let foldable = if let Some(level) = blocks::heading_level(&text) {
                folded
                    || (l.ix + 1 < count && {
                        let next = self.line_text(l.ix + 1);
                        self.is_verbatim(l.ix + 1)
                            || blocks::heading_level(&next).is_none_or(|n| n > level)
                    })
            } else if !self.source_mode && markdown_edit::is_list_line(&text) {
                let list = self.list_of(l.ix);
                items = list.map(|(first, list)| list.count_under(l.ix - first));
                self.lines_under(l.ix).is_some()
            } else {
                false
            };
            if foldable {
                let end = l.laid.position_at(l.laid.len(), false);
                out.push(Overlay::Fold {
                    line: l.ix,
                    x: l.laid.left - px(FOLD_W + FOLD_GAP),
                    items,
                    y: l.y + l.laid.pad_top,
                    row_h: l.laid.row_h,
                    folded,
                    end: point(end.x, l.y + end.y),
                });
            }
        }
        out
    }
}
