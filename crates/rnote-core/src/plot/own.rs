//! The shapes that a script draws in place of those of a mark.

use serde::{Deserialize, Serialize};

use std::f64::consts::TAU;

use super::{ARC_STEP, Fade, Form, Paint, PlotLook, Scene, Shape, named, theme};

/// No shape needs to be further away than this many px, and huge ones upset the GPU.
const FAR: f32 = 1e5;

/// A part of the plot in px.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Region {
    Box {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    /// A circle, or the part of a ring. `from` and `to` are turns from the top, clockwise.
    Circle {
        x: f32,
        y: f32,
        r: f32,
        inner: f32,
        from: f32,
        to: f32,
    },
    Points(Vec<[f32; 2]>),
}

impl Region {
    pub(super) fn circle(x: f32, y: f32, r: f32) -> Self {
        Self::Circle {
            x,
            y,
            r,
            inner: 0.0,
            from: 0.0,
            to: 1.0,
        }
    }

    /// The closed form of the region, or `None` when it has no size.
    pub(super) fn form(&self) -> Option<Form> {
        match self {
            Self::Box { x, y, w, h } => {
                let [x, y, w, h] = [*x, *y, *w, *h];
                Some(Form::Rect { x, y, w, h })
            }
            Self::Points(points) => (points.len() > 1).then(|| Form::Area(points.clone())),
            Self::Circle {
                x,
                y,
                r,
                inner,
                from,
                to,
            } => {
                let part = f64::from(to - from).clamp(0.0, 1.0);
                if r.is_nan() || part.is_nan() || *r <= 0.0 || part <= 0.0 {
                    return None;
                }
                let inner = inner.clamp(0.0, *r);
                if part == 1.0 && inner == 0.0 {
                    return Some(Form::Dot {
                        x: *x,
                        y: *y,
                        r: *r,
                    });
                }
                let pieces = (part * TAU * f64::from(*r) / ARC_STEP).ceil();
                let pieces = pieces.clamp(1.0, 180.0) as usize;
                let at = |i: usize, r: f32| {
                    let turn = f64::from(*from) + part * i as f64 / pieces as f64;
                    let (sin, cos) = (turn * TAU).sin_cos();
                    [x + r * sin as f32, y - r * cos as f32]
                };
                let mut points: Vec<_> = (0..=pieces).map(|i| at(i, *r)).collect();
                if inner > 0.0 {
                    points.extend((0..=pieces).rev().map(|i| at(i, inner)));
                } else {
                    points.push([*x, *y]);
                }
                Some(Form::Area(points))
            }
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::Box { w, h, .. } => *w <= 0.0 || *h <= 0.0,
            Self::Circle { r, .. } => *r <= 0.0,
            Self::Points(points) => points.len() < 2,
        }
    }

    fn cut(mut self) -> Self {
        let cut = |v: &mut f32| *v = v.clamp(-FAR, FAR);
        match &mut self {
            Self::Box { x, y, w, h } => [x, y, w, h].into_iter().for_each(cut),
            Self::Circle {
                x,
                y,
                r,
                inner,
                from,
                to,
            } => [x, y, r, inner, from, to].into_iter().for_each(cut),
            Self::Points(points) => points.iter_mut().flatten().for_each(cut),
        }
        self
    }
}

/// The place of a shape that the script draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub mark: u32,
    /// One row, or all rows of a line.
    pub rows: Vec<u32>,
    pub region: Region,
    pub rgb: u32,
    /// The color of the edge.
    pub edge: Option<u32>,
    /// How many shapes of the scene paint before it.
    pub(super) at: usize,
}

/// One shape of a script. The colors are places in [`Drawing::colors`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnShape {
    pub slot: u32,
    pub region: Region,
    pub fill: Option<u32>,
    /// The second color of a gradient and its angle in degrees.
    pub fade: Option<(u32, f32)>,
    pub stroke: Option<u32>,
    pub width: f32,
    pub opacity: f32,
    pub round: f32,
}

/// What a script drew for the slots of a scene, in their order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Drawing {
    pub colors: Vec<String>,
    pub shapes: Vec<OwnShape>,
}

impl Scene {
    /// Puts the shapes of the script in the slots.
    pub fn fill(&mut self, drawing: Drawing, look: &PlotLook) -> Result<(), String> {
        let theme = theme(look);
        let colors = drawing.colors.iter().map(|c| named(&theme, c));
        let colors: Vec<u32> = colors.collect::<Result<_, _>>()?;
        let color = |at: u32| colors.get(at as usize).copied().unwrap_or(look.text);
        let mut drawn = drawing.shapes.into_iter().peekable();
        let mut plain = std::mem::take(&mut self.shapes).into_iter();
        let mut done = 0;
        for (i, slot) in std::mem::take(&mut self.slots).iter().enumerate() {
            self.shapes.extend(plain.by_ref().take(slot.at - done));
            done = slot.at;
            while let Some(own) = drawn.next_if(|s| s.slot as usize <= i) {
                self.shapes.extend(own.shape(color));
            }
        }
        self.shapes.extend(plain);
        Ok(())
    }
}

impl OwnShape {
    fn shape(self, color: impl Fn(u32) -> u32) -> Option<Shape> {
        if self.region.is_empty() {
            return None;
        }
        let alpha = self.opacity.clamp(0.0, 1.0);
        let paint = |at: u32| Paint {
            rgb: color(at),
            alpha,
        };
        let (fill, stroke) = (self.fill.map(paint), self.stroke.map(paint));
        let width = self.width.clamp(0.0, FAR);
        let form = match self.region.cut() {
            // With no fill, points are a line and not the edge of an area.
            Region::Points(points) if fill.is_none() => Form::Line { points, width },
            region => region.form()?,
        };
        Some(Shape {
            hatch: None,
            form,
            fill,
            fade: self.fade.map(|(to, angle)| Fade {
                rgb: color(to),
                angle,
            }),
            stroke: stroke.filter(|_| width > 0.0),
            width,
            round: self.round.clamp(0.0, FAR),
        })
    }
}
