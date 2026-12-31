//! The icons that rnote draws, and the ring of a countdown in the look of an icon.

use std::borrow::Cow;

use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{
    AssetSource, Hsla, LineCap, PathBuilder, PathStyle, Result, SharedString, StrokeOptions,
    canvas, point, px,
};

use crate::style::TOGGLE_ICON;

icon_assets!(Own, [CircleArrowUp]);

/// The icons of the components and the few more of rnote.
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match Own.load(path)? {
            None => Assets.load(path),
            own => Ok(own),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut all = Assets.list(path)?;
        all.extend(Own.list(path)?);
        Ok(all)
    }
}

/// An arrow up in a circle.
pub fn update_icon() -> impl IntoElement {
    Icon::empty()
        .path("icons/circle-arrow-up.svg")
        .size(px(TOGGLE_ICON))
}

/// The icons lie on a grid of this many units, and their lines are 2 wide.
const GRID: f32 = 24.0;

/// A cross in a circle that empties from the top, clockwise. `left` goes from 1 to 0.
pub fn countdown_ring(left: f32, empty: Hsla) -> impl IntoElement {
    let paint = move |bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
                      (),
                      window: &mut gpui_kit::Window,
                      _: &mut gpui_kit::App| {
        let unit = bounds.size.width / GRID;
        let color = window.text_style().color;
        let mut line = |places: &[[f32; 2]], color| {
            let mut line = PathBuilder::stroke(unit * 2.0);
            line = line.with_style(PathStyle::Stroke(StrokeOptions {
                line_width: (unit * 2.0).into(),
                line_cap: LineCap::Round,
                ..Default::default()
            }));
            for (i, [x, y]) in places.iter().enumerate() {
                let at = bounds.origin + point(unit * *x, unit * *y);
                match i {
                    0 => line.move_to(at),
                    _ => line.line_to(at),
                }
            }
            if let Ok(line) = line.build() {
                window.paint_path(line, color);
            }
        };
        line(&arc(0.0, 1.0), empty);
        if left > 0.0 {
            line(&arc(1.0 - left, 1.0), color);
        }
        line(&[[9.0, 9.0], [15.0, 15.0]], color);
        line(&[[15.0, 9.0], [9.0, 15.0]], color);
    };
    canvas(|_, _, _| (), paint).size(px(TOGGLE_ICON))
}

/// The part of the circle between two turns, which start at the top.
fn arc(from: f32, to: f32) -> Vec<[f32; 2]> {
    const STEPS: usize = 72;
    let steps = ((to - from) * STEPS as f32).ceil().max(1.0) as usize;
    (0..=steps)
        .map(|i| {
            let turn = from + (to - from) * i as f32 / steps as f32;
            let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
            [12.0 + 10.0 * sin, 12.0 - 10.0 * cos]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icons_of_rnote_are_there() {
        for path in ["icons/circle-arrow-up.svg", "icons/settings.svg"] {
            assert!(Icons.load(path).unwrap().is_some(), "{path}");
            assert!(Icons.list("icons/").unwrap().contains(&path.into()));
        }
        assert!(!matches!(Icons.load("icons/no.svg"), Ok(Some(_))));
    }

    #[test]
    fn the_ring_ends_at_the_top() {
        for from in [0.0, 0.4, 0.999] {
            let arc = arc(from, 1.0);
            let [x, y] = arc[arc.len() - 1];
            assert!((x - 12.0).abs() < 0.001 && (y - 2.0).abs() < 0.001);
        }
    }
}
