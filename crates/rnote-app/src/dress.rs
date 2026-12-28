//! Puts the styles of a skin on the parts of a window.

use std::sync::Arc;

use gpui_kit::component::text::Text;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, App, Background, FontWeight, Hsla, Styled, Window, linear_color_stop, linear_gradient,
    px, transparent_black,
};
use rnote_client::script::theme::{Fade, PartState, SkinPart, Style, StyleLook, Styles};

use crate::theme::{Color, Look, Skin, fill, tint};

/// How strong the icons and counts of a row are in the color of a skin.
const FADED: f32 = 0.7;
/// How strong the mark of a row in an open list is when the skin has none.
const MARKED: u8 = 9;

/// The style that the skin in use gives one part, for one frame.
#[derive(Clone)]
pub struct Dress {
    styles: Arc<Styles>,
    part: SkinPart,
    skin: Skin,
}

/// The roundest corner of a box in slices, so the ends of a group with one low row do not meet.
pub const MOST_SLICE_ROUND: f32 = 14.;

impl Dress {
    pub fn new(part: SkinPart, cx: &App) -> Dress {
        let look = cx.try_global::<Look>();
        Dress {
            styles: look.map_or_else(Arc::default, |look| look.styles.clone()),
            part,
            skin: look.map_or_else(Skin::default, Look::skin),
        }
    }

    /// A part that no skin may change.
    pub fn none(part: SkinPart, cx: &App) -> Dress {
        Dress {
            styles: Arc::default(),
            ..Dress::new(part, cx)
        }
    }

    pub fn is_none(&self) -> bool {
        *self.styles.of(self.part) == Style::default()
    }

    pub fn style(&self) -> &Style {
        self.styles.of(self.part)
    }

    pub fn has_size(&self) -> bool {
        self.styles.of(self.part).biggest_text().is_some()
    }

    /// The part in no state. `color` is for the words when the skin has none.
    pub fn plain<E: Styled>(&self, el: E, color: Color) -> E {
        let style = self.styles.of(self.part);
        let mut el = el.text_color(fill(color));
        if let Some(room) = style.border_room() {
            el = sides(el.border_color(transparent_black()), room);
        }
        self.wear(el, &style.plain)
    }

    /// The part in no state, over what `el` has.
    pub fn again_plain<E: Styled>(&self, el: E) -> E {
        self.wear(el, &self.style().plain)
    }

    /// A slice of a box that is `first` or `last` in it, so only the ends have a line and corners.
    pub fn slice<E: Styled>(&self, el: E, first: bool, last: bool) -> E {
        let mut look = self.style().plain.clone();
        let ends = |[top, right, bottom, left]: [f32; 4], [a, b, c, d]: [bool; 4]| {
            let keep = |size, is_kept| if is_kept { size } else { 0. };
            [keep(top, a), keep(right, b), keep(bottom, c), keep(left, d)]
        };
        let thin = look.border.map(|_| [1.; 4]);
        look.sides = look
            .sides
            .or(thin)
            .map(|s| ends(s, [first, true, last, true]));
        let round = look.round.map(|r| r.map(|r| r.min(MOST_SLICE_ROUND)));
        look.round = round.map(|r| ends(r, [first, first, last, last]));
        self.wear(el, &look)
    }

    /// The box of an open list or of a hint, over what `el` has.
    pub fn frame<E: Styled>(&self, el: E) -> E {
        let look = &self.style().plain;
        let el = match look.border.is_some() && look.sides.is_none() {
            true => el.border_1(),
            false => el,
        };
        self.wear(el, look)
    }

    /// The colors for what is in an open list or a hint, or on its marked row.
    pub fn inside(&self, is_marked: bool) -> Skin {
        let mut skin = self.skin;
        let to = &mut skin.palette;
        let style = self.style();
        let marked = is_marked.then(|| style.state(PartState::Selected));
        let looks = || marked.into_iter().chain([&style.plain]);
        if let Some(ink) = looks().find_map(|look| look.fill) {
            (to.page, to.popup) = (self.skin.ink(ink), self.skin.ink(ink));
        }
        if let Some(ink) = looks().find_map(|look| look.color) {
            to.text = self.skin.ink(ink);
            to.muted = to.text.over(to.page, (FADED * 100.) as u8);
        }
        if let Some(ink) = style.plain.border {
            to.line = self.skin.ink(ink);
        }
        if let Some(size) = looks().find_map(|look| look.size) {
            skin.sizes.ui_size = size;
        }
        skin
    }

    /// The fill, for a thing that paints itself.
    pub fn ground(&self) -> Option<Background> {
        let look = &self.style().plain;
        let fade = look.fade.as_ref().map(|fade| gradient(fade, self.skin));
        fade.or_else(|| Some(fill(self.skin.ink(look.fill?)).into()))
    }

    /// A row of an open list, with room for the border of the marked one.
    pub fn row<E: Styled>(&self, el: E) -> E {
        let look = self.style().state(PartState::Selected);
        let el = match look.border {
            Some(_) => sides(
                el.border_color(transparent_black()),
                look.sides.unwrap_or([1.; 4]),
            ),
            None => el,
        };
        self.wear(
            el,
            &StyleLook {
                round: look.round,
                ..StyleLook::default()
            },
        )
    }

    /// The marked row of an open list. `own` is its fill when the skin has none for the list.
    pub fn lit<E: Styled>(&self, el: E, own: Hsla) -> E {
        let own = match self.style().plain.fill {
            Some(_) => {
                let p = self.inside(false);
                fill(p.text.over(p.page, MARKED))
            }
            None => own,
        };
        self.again(el.bg(own), PartState::Selected)
    }

    /// Only the corners of the part, for a thing that fills it.
    pub fn corners<E: Styled>(&self, el: E) -> E {
        let round = self.style().plain.round;
        self.wear(
            el,
            &StyleLook {
                round,
                ..StyleLook::default()
            },
        )
    }

    /// Shows that the keyboard is here, also when the skin gives the part no border.
    pub fn ring<E: Styled>(&self, el: E) -> E {
        let el = el.border_color(fill(self.skin.text));
        let sides = self.style().plain.sides;
        match sides == Some([0.; 4]) {
            true => el.border_1(),
            false => el,
        }
    }

    /// The part in `state`. `fades` is the strength of the fill when the skin has none, over
    /// the fill of the state `on` that the part is in too.
    pub fn state<E: Styled>(
        &self,
        el: E,
        state: PartState,
        fades: f32,
        on: Option<PartState>,
    ) -> E {
        self.again(el.bg(self.fades(fades, on)), state)
    }

    /// What the skin itself says about `state`, over another state.
    pub fn again<E: Styled>(&self, el: E, state: PartState) -> E {
        self.wear(el, self.styles.of(self.part).state(state))
    }

    /// Puts the looks of the states that the part is in over the one of the mouse.
    pub fn keep<E: Styled>(&self, el: E, states: impl IntoIterator<Item = Option<PartState>>) -> E {
        let states = states.into_iter().flatten();
        states.fold(el, |el, state| self.again(el, state))
    }

    /// The text color at strength `a`, over the fill of `on` or of the part in no state.
    fn fades(&self, a: f32, on: Option<PartState>) -> Hsla {
        let style = self.styles.of(self.part);
        let on = on.and_then(|state| style.state(state).fill);
        match on.or(style.plain.fill) {
            Some(under) => {
                let pct = (a * 100.0).round() as u8;
                fill(self.skin.text.over(self.skin.ink(under), pct))
            }
            None => tint(self.skin.text, a),
        }
    }

    pub fn has(&self, state: PartState) -> bool {
        self.styles.of(self.part).has(state)
    }

    /// An icon or a count beside the words.
    pub fn quiet<E: Styled>(&self, el: E) -> E {
        if self.has_color() {
            el.opacity(FADED)
        } else {
            el.text_color(fill(self.skin.muted))
        }
    }

    /// True when the skin sets the color of the words, which the icons then take too.
    pub fn has_color(&self) -> bool {
        self.styles.of(self.part).has_color()
    }

    /// True when the skin says if the words are bold.
    pub fn has_weight(&self) -> bool {
        self.styles.of(self.part).plain.bold.is_some()
    }

    pub fn has_border(&self) -> bool {
        self.styles.of(self.part).has_border()
    }

    /// True when the part looks as a box, so its words need room at the sides.
    pub fn is_box(&self) -> bool {
        self.has_border() || self.styles.of(self.part).has_fill()
    }

    /// The height of the part, never lower than its words. `height` is the one of the theme.
    pub fn height(&self, height: f32) -> f32 {
        let style = self.styles.of(self.part);
        let text = self.skin.sizes.ui_size;
        let words = style.biggest_text().map_or(text, |size| size.max(text));
        let words = crate::theme::line_of(words);
        style.height.unwrap_or(height).max(words)
    }

    fn wear<E: Styled>(&self, el: E, look: &StyleLook) -> E {
        wear(el, look, self.skin)
    }
}

/// The hint with `text` that shows while the mouse rests on a thing.
pub fn hint(text: impl Into<Text>, window: &mut Window, cx: &mut App) -> AnyView {
    let dress = Dress::new(SkinPart::Tip, cx);
    dress.frame(Tooltip::new(text)).build(window, cx)
}

/// Puts a look on `el`.
pub fn wear<E: Styled>(mut el: E, look: &StyleLook, skin: Skin) -> E {
    match (&look.fade, look.fill) {
        (Some(fade), _) => el = el.bg(gradient(fade, skin)),
        (None, Some(ink)) => el = el.bg(fill(skin.ink(ink))),
        (None, None) => {}
    }
    if let Some(ink) = look.color {
        el = el.text_color(fill(skin.ink(ink)));
    }
    if let Some(ink) = look.border {
        el = el.border_color(fill(skin.ink(ink)));
    }
    if let Some(widths) = look.sides {
        el = sides(el, widths);
    }
    if let Some(round) = look.round {
        let [top_left, top_right, bottom_right, bottom_left] = round.map(px);
        el = el
            .rounded_tl(top_left)
            .rounded_tr(top_right)
            .rounded_br(bottom_right)
            .rounded_bl(bottom_left);
    }
    if let Some(opacity) = look.opacity {
        el = el.opacity(opacity);
    }
    if let Some(font) = &look.font {
        el = el.font_family(crate::theme::family(font));
    }
    if let Some(size) = look.size {
        el = el.text_size(px(size));
    }
    if let Some(bold) = look.bold {
        el = el.font_weight(if bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        });
    }
    match look.italic {
        Some(true) => el.italic(),
        Some(false) => el.not_italic(),
        None => el,
    }
}

/// The first two colors of `fade`, which are all that the GPU takes.
fn gradient(fade: &Fade, skin: Skin) -> Background {
    let angle = if fade.is_across { 90.0 } else { 180.0 };
    let stop = |i: usize| {
        let (ink, at) = fade.stops[i];
        linear_color_stop(fill(skin.ink(ink)), at)
    };
    linear_gradient(angle, stop(0), stop(1))
}

fn sides<E: Styled>(el: E, [top, right, bottom, left]: [f32; 4]) -> E {
    el.border_t(px(top))
        .border_r(px(right))
        .border_b(px(bottom))
        .border_l(px(left))
}

#[cfg(test)]
pub mod tests;
