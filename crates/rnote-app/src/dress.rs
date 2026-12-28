//! Puts the styles of a skin on the parts of a window.

use std::sync::Arc;

use gpui_kit::{App, FontWeight, Hsla, Styled, px, transparent_black};
use rnote_client::script::theme::{Ink, PartState, SkinPart, StyleLook, Styles};

use crate::theme::{Color, Look, Skin, fill, tint};

/// How strong the icons and counts of a row are in the color of a skin.
const FADED: f32 = 0.7;

/// The style that the skin in use gives one part, for one frame.
#[derive(Clone)]
pub struct Dress {
    styles: Arc<Styles>,
    part: SkinPart,
    skin: Skin,
}

impl Dress {
    pub fn new(part: SkinPart, cx: &App) -> Dress {
        let look = cx.global::<Look>();
        Dress {
            styles: look.styles.clone(),
            part,
            skin: look.skin(),
        }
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
                fill(self.skin.text.over(self.color(under), pct))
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

    fn wear<E: Styled>(&self, mut el: E, look: &StyleLook) -> E {
        if let Some(ink) = look.fill {
            el = el.bg(fill(self.color(ink)));
        }
        if let Some(ink) = look.color {
            el = el.text_color(fill(self.color(ink)));
        }
        if let Some(ink) = look.border {
            el = el.border_color(fill(self.color(ink)));
        }
        if let Some(widths) = look.sides {
            el = sides(el, widths);
        }
        if let Some(round) = look.round {
            el = el.rounded(px(round));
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

    fn color(&self, ink: Ink) -> Color {
        match ink {
            Ink::Own(color) => color,
            Ink::Theme(name) => self.skin.palette.of(name),
        }
    }
}

fn sides<E: Styled>(el: E, [top, right, bottom, left]: [f32; 4]) -> E {
    el.border_t(px(top))
        .border_r(px(right))
        .border_b(px(bottom))
        .border_l(px(left))
}

#[cfg(test)]
pub mod tests;
