//! The native view of one extension surface: a panel, pane or status item.

use std::sync::Arc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, Div, EventEmitter, FocusHandle,
    Focusable, Hsla, KeyDownEvent, MouseButton, PathBuilder, Pixels, RenderImage, SharedString,
    TextAlign, TextRun, Window, canvas, div, font, img, point, px, quad, size, transparent_black,
};
use rnote_ext::{CanvasShape, SurfaceKind, UiNode};
use rnote_pdf::HighlightColor;
use serde_json::Value;

use crate::pdf_view::swatch;
use crate::style::{MEDIUM, RADIUS, SMALL_PX, UI_PX};
use crate::theme::{Color, Look, Palette, fill, tint};

/// The start of the tab path of an `app.pane`.
pub const EXT_PANE_PREFIX: &str = "ext-pane:";

const BADGE_LINE: f32 = 0.4;
const BADGE_GROUND: f32 = 0.1;
const CELL_PAD: f32 = 4.0;

/// The tab path of the pane `id`.
pub fn ext_pane_path(id: &str) -> String {
    format!("{EXT_PANE_PREFIX}{id}")
}

/// The pane id of the tab `path`, when it is an extension pane.
pub fn ext_pane_id(path: &str) -> Option<&str> {
    path.strip_prefix(EXT_PANE_PREFIX)
}

pub fn is_ext_pane_tab(path: &str) -> bool {
    ext_pane_id(path).is_some()
}

/// What the user did on a surface.
#[derive(Debug, Clone, PartialEq)]
pub enum ExtSurfaceEvent {
    Action { action: String, payload: Value },
    OpenNote { path: String, split: bool },
    Key(String),
}

pub struct ExtSurfaceView {
    kind: SurfaceKind,
    id: String,
    title: String,
    node: Option<UiNode>,
    error: Option<String>,
    /// One image per pixel canvas of `node`, in the order the tree draws them.
    gpu_images: Vec<Arc<RenderImage>>,
    focus_handle: FocusHandle,
    /// The newest render asked for; an older reply is dropped.
    asked: u64,
}

impl EventEmitter<ExtSurfaceEvent> for ExtSurfaceView {}

impl Focusable for ExtSurfaceView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The GPU image of RGBA pixels; `RenderImage` keeps BGRA.
fn rgba_image(width: u32, height: u32, rgba: &[u8]) -> Option<Arc<RenderImage>> {
    if width == 0 || height == 0 {
        return None;
    }
    let mut bgra = rgba.to_vec();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let buf = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

fn images_of(node: &UiNode, out: &mut Vec<Arc<RenderImage>>) -> Result<(), String> {
    match node {
        UiNode::Row { children, .. } | UiNode::Col { children, .. } => {
            children.iter().try_for_each(|c| images_of(c, out))
        }
        UiNode::Canvas {
            width,
            height,
            rgba: Some(rgba),
            ..
        } => {
            let image = rgba_image(*width, *height, rgba)
                .ok_or_else(|| format!("canvas pixels do not fill {width}x{height}"))?;
            out.push(image);
            Ok(())
        }
        _ => Ok(()),
    }
}

impl ExtSurfaceView {
    pub fn new(kind: SurfaceKind, id: String, title: String, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.release_images(cx)).detach();
        ExtSurfaceView {
            kind,
            id,
            title,
            node: None,
            error: None,
            gpu_images: Vec::new(),
            focus_handle: cx.focus_handle(),
            asked: 0,
        }
    }

    pub fn kind(&self) -> SurfaceKind {
        self.kind
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    #[cfg(test)]
    pub fn node(&self) -> Option<&UiNode> {
        self.node.as_ref()
    }

    /// Numbers a new render; pass it to [`Self::take_render`] with the reply.
    pub fn ask_render(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    /// Shows the reply of render `asked` unless a newer one was asked for.
    pub fn take_render(
        &mut self,
        asked: u64,
        node: Result<UiNode, String>,
        cx: &mut Context<Self>,
    ) {
        if asked == self.asked {
            self.set_node(node, cx);
        }
    }

    pub fn set_node(&mut self, node: Result<UiNode, String>, cx: &mut Context<Self>) {
        // An unchanged tree keeps its textures, so a tick does not upload them again.
        if matches!(&node, Ok(n) if self.node.as_ref() == Some(n)) && self.error.is_none() {
            return;
        }
        self.release_images(cx);
        self.node = None;
        self.error = None;
        match node {
            Ok(node) => match images_of(&node, &mut self.gpu_images) {
                Ok(()) => self.node = Some(node),
                Err(e) => {
                    self.release_images(cx);
                    self.error = Some(e);
                }
            },
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    /// Drops the canvas textures from the GPU.
    pub fn release_images(&mut self, cx: &mut App) {
        for image in self.gpu_images.drain(..) {
            cx.drop_image(image, None);
        }
    }

    fn key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &ev.keystroke;
        if key.modifiers.platform {
            return;
        }
        cx.emit(ExtSurfaceEvent::Key(key.key.clone()));
    }
}

/// The state of one walk of a tree.
struct Draw<'a> {
    p: Palette,
    mono: SharedString,
    images: std::slice::Iter<'a, Arc<RenderImage>>,
    /// Numbers the clickable elements, for their ids.
    clicks: usize,
}

impl Draw<'_> {
    fn click_id(&mut self, kind: &'static str) -> (&'static str, usize) {
        self.clicks += 1;
        (kind, self.clicks)
    }

    fn node(&mut self, node: &UiNode, cx: &mut Context<ExtSurfaceView>) -> AnyElement {
        let p = self.p;
        match node {
            UiNode::Text {
                text,
                muted,
                bold,
                mono,
            } => div()
                .min_w_0()
                .when(*muted, |d| d.text_color(fill(p.muted)))
                .when(*bold, |d| d.font_weight(MEDIUM))
                .when(*mono, |d| d.font_family(self.mono.clone()))
                .child(text.clone())
                .into_any_element(),
            UiNode::Badge { text, tone } => badge(text, tone.as_deref(), p).into_any_element(),
            UiNode::Divider => div()
                .h(px(1.0))
                .w_full()
                .flex_none()
                .bg(fill(p.hairline))
                .into_any_element(),
            UiNode::Button {
                label,
                action,
                payload,
            } => {
                let action = action.clone();
                let payload = payload.clone().unwrap_or(Value::Null);
                let name = label.clone();
                div()
                    .id(self.click_id("ext-button"))
                    .debug_selector(move || format!("ext-button-{name}"))
                    .flex_none()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(fill(p.hairline))
                    .cursor_pointer()
                    .hover(move |s| s.bg(fill(p.desk)))
                    .child(label.clone())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ExtSurfaceEvent::Action {
                            action: action.clone(),
                            payload: payload.clone(),
                        })
                    }))
                    .into_any_element()
            }
            UiNode::Link { label, path } => {
                let id = self.click_id("ext-link");
                link(id, path.clone(), p, cx)
                    .underline()
                    .child(label.clone())
                    .into_any_element()
            }
            UiNode::Kv { entries } => v_flex()
                .w_full()
                .gap(px(2.0))
                .children(entries.iter().map(|(k, v)| {
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap(px(8.0))
                        .child(div().text_color(fill(p.muted)).child(k.clone()))
                        .child(div().min_w_0().truncate().child(v.clone()))
                }))
                .into_any_element(),
            UiNode::List { items } => v_flex()
                .w_full()
                .gap(px(2.0))
                .children(items.iter().map(|item| div().child(item.clone())))
                .into_any_element(),
            UiNode::Table {
                columns,
                rows,
                links,
            } => {
                let cells = |cells: &[String]| {
                    h_flex().w_full().children(cells.iter().map(|c| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .px(px(CELL_PAD))
                            .child(c.clone())
                    }))
                };
                let head = cells(columns)
                    .border_b_1()
                    .border_color(fill(p.hairline))
                    .text_color(fill(p.muted));
                let body: Vec<AnyElement> = rows
                    .iter()
                    .enumerate()
                    .map(|(i, row)| match links.get(i).cloned().flatten() {
                        Some(path) => {
                            let id = self.click_id("ext-row");
                            link(id, path, p, cx).child(cells(row)).into_any_element()
                        }
                        None => cells(row).into_any_element(),
                    })
                    .collect();
                v_flex()
                    .w_full()
                    .child(head)
                    .children(body)
                    .into_any_element()
            }
            UiNode::Row { gap, children } => {
                let children: Vec<_> = children.iter().map(|c| self.node(c, cx)).collect();
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(*gap))
                    .children(children)
                    .into_any_element()
            }
            UiNode::Col { gap, children } => {
                let children: Vec<_> = children.iter().map(|c| self.node(c, cx)).collect();
                v_flex()
                    .items_start()
                    .gap(px(*gap))
                    .children(children)
                    .into_any_element()
            }
            UiNode::Canvas {
                width,
                height,
                shapes,
                rgba,
            } => {
                let image = rgba.as_ref().and_then(|_| self.images.next()).cloned();
                let (w, h) = (px(*width as f32), px(*height as f32));
                let shapes = shapes.clone();
                div()
                    .relative()
                    .flex_none()
                    .w(w)
                    .h(h)
                    .overflow_hidden()
                    .when_some(image, |d, image| {
                        d.child(img(image).absolute().top_0().left_0().w(w).h(h))
                    })
                    .when(!shapes.is_empty(), |d| {
                        d.child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, (), window, cx| {
                                    for shape in &shapes {
                                        paint(shape, bounds, p, window, cx);
                                    }
                                },
                            )
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}

fn badge(text: &str, tone: Option<&str>, p: Palette) -> Div {
    let tone = match tone {
        Some("accent") => fill(p.agent),
        Some("warn") => fill(swatch(HighlightColor::Yellow)),
        Some("error") => fill(p.rule),
        Some("ok") => fill(swatch(HighlightColor::Green)),
        _ => fill(p.muted),
    };
    let faded = |a: f32| Hsla { a, ..tone };
    div()
        .flex_none()
        .px(px(6.0))
        .rounded(px(RADIUS))
        .border_1()
        .border_color(faded(BADGE_LINE))
        .bg(faded(BADGE_GROUND))
        .text_size(px(SMALL_PX))
        .child(text.to_string())
}

/// A clickable element that opens the note `path`, in a split with Cmd.
fn link(
    id: (&'static str, usize),
    path: String,
    p: Palette,
    cx: &mut Context<ExtSurfaceView>,
) -> gpui_kit::Stateful<Div> {
    div()
        .id(id)
        .cursor_pointer()
        .hover(move |s| s.bg(tint(p.ink, 0.04)))
        .on_click(cx.listener(move |_, ev: &ClickEvent, _, cx| {
            cx.emit(ExtSurfaceEvent::OpenNote {
                path: path.clone(),
                split: ev.modifiers().platform,
            })
        }))
}

fn color_or(hex: Option<&str>, or: Color) -> Hsla {
    fill(hex.and_then(Color::parse).unwrap_or(or))
}

/// Paints one shape, in the canvas's own coordinates from the top left.
fn paint(
    shape: &CanvasShape,
    bounds: Bounds<Pixels>,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
    let mut boxed =
        |x, y, w, h, radius: f32, ground: &Option<String>, line: &Option<String>, lw| {
            let ground = ground
                .as_deref()
                .and_then(Color::parse)
                .map_or(transparent_black(), fill);
            let line = line.as_deref().and_then(Color::parse).map(fill);
            let width: Option<f32> = lw;
            window.paint_quad(quad(
                Bounds::new(at(x, y), size(px(w), px(h))),
                px(radius),
                ground,
                line.map_or(px(0.0), |_| px(width.unwrap_or(1.0))),
                line.unwrap_or_else(transparent_black),
                BorderStyle::Solid,
            ));
        };
    match shape {
        CanvasShape::Rect {
            x,
            y,
            w,
            h,
            fill,
            stroke,
            stroke_width,
        } => boxed(*x, *y, *w, *h, 0.0, fill, stroke, *stroke_width),
        CanvasShape::Circle {
            cx: x,
            cy: y,
            r,
            fill,
            stroke,
            stroke_width,
        } => boxed(
            x - r,
            y - r,
            2.0 * r,
            2.0 * r,
            *r,
            fill,
            stroke,
            *stroke_width,
        ),
        CanvasShape::Line {
            x1,
            y1,
            x2,
            y2,
            stroke,
            stroke_width,
        } => {
            let mut line = PathBuilder::stroke(px(stroke_width.unwrap_or(1.0)));
            line.move_to(at(*x1, *y1));
            line.line_to(at(*x2, *y2));
            // A path fails to build only for bad geometry; the other shapes still paint.
            if let Ok(path) = line.build() {
                window.paint_path(path, color_or(stroke.as_deref(), p.ink));
            }
        }
        CanvasShape::Text {
            x,
            y,
            text,
            color,
            size,
        } => {
            let size = size.unwrap_or(UI_PX);
            // A shaped line holds no newline.
            let text = SharedString::from(text.replace('\n', " "));
            let run = TextRun {
                len: text.len(),
                font: font(crate::fonts::UI),
                color: color_or(color.as_deref(), p.ink),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(text, px(size), &[run], None);
            let _ = line.paint(at(*x, *y), px(size), TextAlign::Left, None, window, cx);
        }
    }
}

impl Render for ExtSurfaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = cx.global::<Look>();
        let mut draw = Draw {
            p: look.palette,
            mono: crate::note_view::editor_style(look).mono_family,
            images: self.gpu_images.iter(),
            clicks: 0,
        };
        let p = draw.p;
        let body = self.node.as_ref().map(|n| draw.node(n, cx));
        let error = self.error.as_ref().map(|e| {
            div()
                .text_color(fill(p.muted))
                .child(format!("{}: {e}", self.title))
        });
        div()
            .id(("ext-surface", cx.entity_id()))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| window.focus(&this.focus_handle, cx)),
            )
            .min_w_0()
            .children(body)
            .children(error)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::theme::ThemeConfig;

    fn pixels() -> UiNode {
        UiNode::Canvas {
            width: 2,
            height: 2,
            shapes: vec![
                CanvasShape::Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 2.0,
                    h: 2.0,
                    fill: Some("#112233".into()),
                    stroke: Some("#ffffff".into()),
                    stroke_width: Some(1.0),
                },
                CanvasShape::Line {
                    x1: 0.0,
                    y1: 0.0,
                    x2: 2.0,
                    y2: 2.0,
                    stroke: None,
                    stroke_width: None,
                },
                CanvasShape::Circle {
                    cx: 1.0,
                    cy: 1.0,
                    r: 1.0,
                    fill: Some("#00ff00".into()),
                    stroke: None,
                    stroke_width: None,
                },
                CanvasShape::Text {
                    x: 0.0,
                    y: 0.0,
                    text: "a\nb".into(),
                    color: None,
                    size: None,
                },
            ],
            rgba: Some([255, 0, 0, 255].repeat(4)),
        }
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(Look {
                config: ThemeConfig::default(),
                dark_window: false,
                palette: Palette::LIGHT,
            });
        });
    }

    #[gpui_kit::test]
    fn an_rgba_canvas_holds_a_bgra_image_until_released(cx: &mut TestAppContext) {
        init(cx);
        let view = cx.update(|cx| {
            cx.new(|cx| ExtSurfaceView::new(SurfaceKind::Pane, "p".into(), "P".into(), cx))
        });
        view.update(cx, |v, cx| {
            v.set_node(Ok(pixels()), cx);
            assert_eq!(v.gpu_images.len(), 1);
            assert_eq!(&v.gpu_images[0].as_bytes(0).unwrap()[..4], [0, 0, 255, 255]);
            v.release_images(cx);
            assert!(v.gpu_images.is_empty());
        });
    }

    #[gpui_kit::test]
    fn a_tree_of_every_node_draws(cx: &mut TestAppContext) {
        init(cx);
        let (view, vcx) = cx.add_window_view(|_, cx| {
            ExtSurfaceView::new(SurfaceKind::Panel, "p".into(), "P".into(), cx)
        });
        let text = |t: &str| t.to_string();
        let tree = UiNode::Col {
            gap: 4.0,
            children: vec![
                UiNode::Row {
                    gap: 4.0,
                    children: vec![
                        UiNode::Text {
                            text: text("t"),
                            muted: true,
                            bold: true,
                            mono: true,
                        },
                        UiNode::Badge {
                            text: text("b"),
                            tone: Some(text("warn")),
                        },
                        UiNode::Button {
                            label: text("go"),
                            action: text("go"),
                            payload: None,
                        },
                    ],
                },
                UiNode::Divider,
                UiNode::Link {
                    label: text("l"),
                    path: text("A.md"),
                },
                UiNode::Kv {
                    entries: vec![(text("k"), text("v"))],
                },
                UiNode::List {
                    items: vec![text("i")],
                },
                UiNode::Table {
                    columns: vec![text("c")],
                    rows: vec![vec![text("1")], vec![text("2")]],
                    links: vec![Some(text("A.md"))],
                },
                pixels(),
            ],
        };
        view.update(vcx, |v, cx| v.set_node(Ok(tree), cx));
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(vcx.debug_bounds("ext-button-go").is_some());
        view.update(vcx, |v, cx| {
            v.set_node(Err("boom".into()), cx);
            assert!(v.gpu_images.is_empty() && v.node().is_none());
        });
    }
}
