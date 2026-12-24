//! The native view of one extension surface: a panel, pane or status item.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, Div, Entity, EventEmitter,
    FocusHandle, Focusable, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PathBuilder, Pixels, Point, RenderImage, SharedString, Subscription, TextAlign,
    TextRun, Window, canvas, div, font, img, point, px, quad, size, transparent_black,
};
use rnote_client::script::{CanvasShape, PointerEvent, SurfaceKind, UiNode};
use rnote_pdf::HighlightColor;
use serde_json::Value;

use crate::pdf_view::swatch;
use crate::style::{MEDIUM, RADIUS, SMALL_PX, UI_PX};
use crate::theme::{Color, Look, Palette, fill, tint};

/// The start of the tab path of a `pane`.
pub const EXT_PANE_PREFIX: &str = "ext-pane:";

const BADGE_LINE: f32 = 0.4;
const BADGE_GROUND: f32 = 0.1;
const CELL_PAD: f32 = 4.0;
const INPUT_W: f32 = 220.0;
const INPUT_LINE: f32 = 1.4;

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
    Pointer(PointerEvent),
}

/// The field of one `input` node.
struct Field {
    state: Entity<InputState>,
    /// The `value` and `placeholder` of the tree when it was last applied.
    value: String,
    placeholder: String,
    submit_action: String,
    _sub: Subscription,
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
    /// The pane listens with `onPointer`.
    pub has_pointer: bool,
    inputs: HashMap<String, Field>,
    /// The canvas index and button currently pressed during a drag.
    pressed: Option<(usize, MouseButton)>,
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
            has_pointer: false,
            inputs: HashMap::new(),
            pressed: None,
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

    /// One of the fields of this surface has the keyboard.
    pub fn input_focused(&self, window: &Window, cx: &App) -> bool {
        self.inputs
            .values()
            .any(|f| f.state.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Makes, updates and drops the fields so they match the `input` nodes of the tree.
    fn sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
        if let Some(node) = &self.node {
            inputs_of(node, &mut wanted);
        }
        self.inputs
            .retain(|id, _| wanted.iter().any(|w| w.id == id.as_str()));
        for spec in wanted {
            let placeholder = spec.placeholder.unwrap_or_default();
            if let Some(field) = self.inputs.get_mut(spec.id) {
                field.submit_action = spec.submit_action.to_string();
                if field.value != spec.value {
                    field.value = spec.value.to_string();
                    let value = field.value.clone();
                    field
                        .state
                        .update(cx, |i, cx| i.set_value(value, window, cx));
                }
                if field.placeholder != placeholder {
                    field.placeholder = placeholder.to_string();
                    let text = field.placeholder.clone();
                    field
                        .state
                        .update(cx, |i, cx| i.set_placeholder(text, window, cx));
                }
                continue;
            }
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(spec.value.to_string())
                    .placeholder(placeholder.to_string())
            });
            let id = spec.id.to_string();
            let key = id.clone();
            let _sub = cx.subscribe(&state, move |this, state, ev: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = ev
                    && let Some(field) = this.inputs.get(&key)
                {
                    cx.emit(ExtSurfaceEvent::Action {
                        action: field.submit_action.clone(),
                        payload: Value::String(state.read(cx).value().to_string()),
                    });
                }
            });
            let field = Field {
                state,
                value: spec.value.to_string(),
                placeholder: placeholder.to_string(),
                submit_action: spec.submit_action.to_string(),
                _sub,
            };
            self.inputs.insert(id, field);
        }
    }

    fn pointer(
        &mut self,
        kind: &str,
        at: Point<Pixels>,
        button: MouseButton,
        canvas: &CanvasArea,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = canvas.bounds.get() else {
            return;
        };
        let (x, y) = local_point(at, bounds, canvas.width, canvas.height);
        cx.emit(ExtSurfaceEvent::Pointer(PointerEvent {
            kind: kind.to_string(),
            x,
            y,
            button: button_code(button),
        }));
    }

    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &ev.keystroke;
        if key.modifiers.platform || self.input_focused(window, cx) {
            return;
        }
        cx.emit(ExtSurfaceEvent::Key(key.key.clone()));
    }
}

/// What an `input` node of a tree asks for.
struct InputSpec<'a> {
    id: &'a str,
    value: &'a str,
    placeholder: Option<&'a str>,
    submit_action: &'a str,
}

fn inputs_of<'a>(node: &'a UiNode, out: &mut Vec<InputSpec<'a>>) {
    match node {
        UiNode::Row { children, .. } | UiNode::Col { children, .. } => {
            children.iter().for_each(|c| inputs_of(c, out))
        }
        UiNode::Input {
            id,
            value,
            placeholder,
            submit_action,
        } => out.push(InputSpec {
            id,
            value,
            placeholder: placeholder.as_deref(),
            submit_action,
        }),
        _ => {}
    }
}

/// A canvas that takes the pointer; `bounds` is where it last painted.
#[derive(Clone)]
struct CanvasArea {
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    width: u32,
    height: u32,
}

/// `at` in the coordinates of a canvas painted at `bounds`, kept inside it.
fn local_point(at: Point<Pixels>, bounds: Bounds<Pixels>, width: u32, height: u32) -> (f32, f32) {
    let local = at - bounds.origin;
    (
        f32::from(local.x).clamp(0.0, width as f32),
        f32::from(local.y).clamp(0.0, height as f32),
    )
}

/// The `button` of a DOM mouse event.
fn button_code(button: MouseButton) -> u8 {
    match button {
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        _ => 0,
    }
}

/// The state of one walk of a tree.
struct Draw<'a> {
    p: Palette,
    mono: SharedString,
    images: std::slice::Iter<'a, Arc<RenderImage>>,
    inputs: &'a HashMap<String, Field>,
    has_pointer: bool,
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
            UiNode::Input { id, .. } => match self.inputs.get(id) {
                Some(field) => {
                    let name = id.clone();
                    let input = Styled::h(
                        Input::new(&field.state)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .p_0()
                            .text_size(px(UI_PX))
                            .text_color(fill(p.ink))
                            .w_full(),
                        px(UI_PX * INPUT_LINE),
                    );
                    div()
                        .debug_selector(move || format!("ext-input-{name}"))
                        .flex_none()
                        .w(px(INPUT_W))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(RADIUS))
                        .border_1()
                        .border_color(fill(p.hairline))
                        .child(input)
                        .into_any_element()
                }
                None => div().into_any_element(),
            },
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
                let canvas_id = self.clicks;
                self.clicks += 1;
                let area = self.has_pointer.then(|| CanvasArea {
                    bounds: Rc::default(),
                    width: *width,
                    height: *height,
                });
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
                    .when_some(area, |d, area| listen(d, canvas_id, area, cx))
                    .into_any_element()
            }
        }
    }
}

/// Sends the presses, drags and releases on the canvas `d` to the extension.
fn listen(mut d: Div, canvas_id: usize, area: CanvasArea, cx: &mut Context<ExtSurfaceView>) -> Div {
    let seen = area.bounds.clone();
    d = d.debug_selector(|| "ext-canvas".to_string()).child(
        canvas(move |bounds, _, _| seen.set(Some(bounds)), |_, (), _, _| ())
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
    );
    for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
        let down = area.clone();
        let up = area.clone();
        let out = area.clone();
        d = d
            .on_mouse_down(
                button,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.pressed = Some((canvas_id, ev.button));
                    this.pointer("down", ev.position, ev.button, &down, cx);
                }),
            )
            .on_mouse_up(
                button,
                cx.listener(move |this, ev: &MouseUpEvent, _, cx| {
                    if this.pressed == Some((canvas_id, ev.button)) {
                        this.pressed = None;
                        this.pointer("up", ev.position, ev.button, &up, cx);
                    }
                }),
            )
            // A drag that ends outside the canvas still gets its release.
            .on_mouse_up_out(
                button,
                cx.listener(move |this, ev: &MouseUpEvent, _, cx| {
                    if this.pressed == Some((canvas_id, ev.button)) {
                        this.pressed = None;
                        this.pointer("up", ev.position, ev.button, &out, cx);
                    }
                }),
            );
    }
    d.on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
        if let Some(button) = ev.pressed_button
            && this.pressed == Some((canvas_id, button))
        {
            this.pointer("move", ev.position, button, &area, cx);
        }
    }))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_inputs(window, cx);
        let look = cx.global::<Look>();
        let mut draw = Draw {
            p: look.palette,
            mono: crate::note_view::editor_style(look).mono_family,
            images: self.gpu_images.iter(),
            inputs: &self.inputs,
            has_pointer: self.has_pointer,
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
            // In the capture phase, so a field under the pointer takes the keyboard after.
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if ev.button == MouseButton::Left {
                    window.focus(&this.focus_handle, cx);
                }
            }))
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

    fn field(id: &str, value: &str) -> UiNode {
        UiNode::Input {
            id: id.into(),
            value: value.into(),
            placeholder: Some("type".into()),
            submit_action: format!("send-{id}"),
        }
    }

    fn fields(children: Vec<UiNode>) -> UiNode {
        UiNode::Col { gap: 4.0, children }
    }

    #[gpui_kit::test]
    fn inputs_follow_the_tree_and_enter_submits(cx: &mut TestAppContext) {
        init(cx);
        let (view, vcx) = cx.add_window_view(|_, cx| {
            ExtSurfaceView::new(SurfaceKind::Panel, "p".into(), "P".into(), cx)
        });
        let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = events.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&view, move |_, e: &ExtSurfaceEvent, _| {
                sink.borrow_mut().push(e.clone())
            })
            .detach();
        });
        let show = |tree: UiNode, vcx: &mut gpui_kit::VisualTestContext| {
            view.update(vcx, |v, cx| v.set_node(Ok(tree), cx));
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let values = |vcx: &mut gpui_kit::VisualTestContext| {
            view.read_with(vcx, |v, cx| {
                let mut out: Vec<(String, String)> = v
                    .inputs
                    .iter()
                    .map(|(id, f)| (id.clone(), f.state.read(cx).value().to_string()))
                    .collect();
                out.sort();
                out
            })
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());

        show(fields(vec![field("a", "x"), field("b", "")]), vcx);
        assert_eq!(values(vcx), [pair("a", "x"), pair("b", "")]);

        let at = vcx.debug_bounds("ext-input-b").expect("an input").center();
        vcx.simulate_click(at, gpui_kit::Modifiers::default());
        vcx.simulate_input("hi");
        vcx.simulate_keystrokes("enter");
        assert_eq!(
            *events.borrow(),
            [ExtSurfaceEvent::Action {
                action: "send-b".into(),
                payload: Value::String("hi".into()),
            }],
            "typed keys stay in the field"
        );

        show(fields(vec![field("b", "")]), vcx);
        assert_eq!(
            values(vcx),
            [pair("b", "hi")],
            "the same value keeps the text"
        );
        show(fields(vec![field("b", "z")]), vcx);
        assert_eq!(
            values(vcx),
            [pair("b", "z")],
            "a new value replaces the text"
        );
    }

    #[test]
    fn a_pointer_position_is_local_to_the_canvas_and_stays_inside_it() {
        let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(100.0), px(50.0)));
        let at = |x: f32, y: f32| local_point(point(px(x), px(y)), bounds, 100, 50);
        assert_eq!(at(15.0, 22.0), (5.0, 2.0));
        assert_eq!(at(0.0, 0.0), (0.0, 0.0));
        assert_eq!(at(500.0, 500.0), (100.0, 50.0));
    }
}
