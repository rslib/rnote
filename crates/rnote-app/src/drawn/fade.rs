//! Boxes whose colors run into each other through more than the two colors of a GPU gradient.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, Corners, Global, RenderImage, canvas, point, px, size};
use rnote_client::script::theme::Fade;

use crate::theme::Skin;

/// The steps from the first to the last color, with one more at each end for the GPU.
const LONG: u32 = 128;
const THICK: u32 = 4;
const MOST: usize = 256;

type Stops = Vec<(u32, u32)>;

#[derive(Default)]
struct Fades(HashMap<(bool, Stops), Arc<RenderImage>>);

impl Global for Fades {}

/// All of a box in the colors of `fade`, inside corners of `round`.
pub fn layer(fade: &Fade, round: [f32; 4], skin: Skin, cx: &mut App) -> impl IntoElement + use<> {
    let is_across = fade.is_across;
    let stops: Vec<(u32, f32)> = fade
        .stops
        .iter()
        .map(|(ink, at)| (skin.ink(*ink).0, *at))
        .collect();
    let key = stops.iter().map(|(color, at)| (*color, at.to_bits()));
    let key = (is_across, key.collect());
    let fades = cx.default_global::<Fades>();
    let mut old = Vec::new();
    if fades.0.len() >= MOST && !fades.0.contains_key(&key) {
        old.extend(fades.0.drain().map(|(_, image)| image));
    }
    let image = fades.0.entry(key);
    let image = image.or_insert_with(|| paint(&stops, is_across)).clone();
    for image in old {
        cx.drop_image(image, None);
    }
    let canvas = canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            // The steps at the ends and the sides stay out of sight, so no edge is soft.
            let (w, h) = (bounds.size.width, bounds.size.height);
            let out = match is_across {
                true => point(w / LONG as f32, h / 2.0),
                false => point(w / 2.0, h / LONG as f32),
            };
            let all = Bounds::new(bounds.origin - out, size(w + out.x * 2.0, h + out.y * 2.0));
            let [top_left, top_right, bottom_right, bottom_left] = round.map(px);
            let round = Corners {
                top_left,
                top_right,
                bottom_right,
                bottom_left,
            };
            // A picture that the GPU refuses leaves the first color.
            let _ = window.paint_image(bounds, all, round, image.clone(), 0, false);
        },
    );
    canvas.size_full()
}

fn paint(stops: &[(u32, f32)], is_across: bool) -> Arc<RenderImage> {
    let long = LONG + 2;
    let line: Vec<_> = (0..long)
        .map(|step| (step as f32 - 0.5) / LONG as f32)
        .map(|at| image::Rgba(color_at(stops, at.clamp(0.0, 1.0))))
        .collect();
    let (w, h) = match is_across {
        true => (long, THICK),
        false => (THICK, long),
    };
    let image =
        image::RgbaImage::from_fn(w, h, |x, y| line[if is_across { x } else { y } as usize]);
    Arc::new(RenderImage::new(vec![image::Frame::new(image)]))
}

/// Blue, green, red and alpha, as the GPU takes them.
fn color_at(stops: &[(u32, f32)], at: f32) -> [u8; 4] {
    let next = stops.partition_point(|stop| stop.1 <= at);
    let to = stops[next.min(stops.len() - 1)];
    let from = stops[next.saturating_sub(1)];
    let room = to.1 - from.1;
    let part = if room > 0.0 {
        (at - from.1) / room
    } else {
        0.0
    };
    let [_, red, green, blue] = std::array::from_fn(|i| {
        let of = |color: u32| f32::from(color.to_be_bytes()[i]);
        (of(from.0) + (of(to.0) - of(from.0)) * part).round() as u8
    });
    [blue, green, red, 255]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fade_goes_through_its_colors() {
        let stops = [
            (0xff0000, 0.2),
            (0x00ff00, 0.5),
            (0x0000ff, 0.5),
            (0xffffff, 1.0),
        ];
        assert_eq!(color_at(&stops, 0.0), [0, 0, 255, 255]);
        assert_eq!(color_at(&stops, 0.4), [0, 170, 85, 255]);
        assert_eq!(color_at(&stops, 0.5), [255, 0, 0, 255]);
        assert_eq!(color_at(&stops, 1.0), [255, 255, 255, 255]);
    }
}
