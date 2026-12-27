//! A board on white paper: its lines as pictures and its cards as boxes for the pages.

use std::path::Path;
use std::sync::Arc;

use gpui_kit::{Hsla, Rgba};
use rnote_core::plot::{Form, Paint, Scene, Shape};
use rnote_core::svg::scene_svg;
use rnote_core::{Board, BoardNode, BoardNodeKind, ShapeKind, board_bounds};
use rnote_pages::Card;
use rnote_pdf::{PdfService, RenderedPage, TintMode};

use super::geometry::{edge_geometry, is_line, norm, shape_of};
use super::paint::{
    Surface, card_fill, card_pen, draw_miniature, draw_over, draw_under, faded, hatch_color,
    hatch_lines, miniature_view,
};
use super::{
    ARROW_HEAD, CORNER_RADIUS, HATCH_FILL_ALPHA, HATCH_PX, NODE_PAD, NODE_TEXT_PX, PDF_CROP_SCALE,
    PDF_PAGE_SCALE, pdf_caption, pdf_card, plan_shot,
};
use crate::theme::{Skin, fill};

/// Around the board, so its outer lines are whole.
const MARGIN: f32 = 4.0;
/// An edge label is no wider.
const LABEL_W: f32 = 200.0;
const LABEL_H: f32 = 160.0;
/// The px of a letter of a label, at most.
const LETTER_W: f32 = 9.0;
/// A line this close to white, from 0 to 1, does not show on paper.
const NEAR_WHITE: f32 = 0.85;

/// The part of a board that shows: x, y, width and height.
pub type Area = [f32; 4];

fn paint(color: Hsla) -> Paint {
    let c = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    Paint {
        rgb: byte(c.r) << 16 | byte(c.g) << 8 | byte(c.b),
        alpha: c.a,
    }
}

/// The color of a line. One from a dark page can be as light as the paper.
fn line_paint(color: Hsla, p: Skin) -> Paint {
    let c = Rgba::from(color);
    let light = 0.299 * c.r + 0.587 * c.g + 0.114 * c.b;
    let is_own = Hsla { a: 1.0, ..color } == fill(p.line);
    let is_lost = light > NEAR_WHITE && !is_own;
    paint(if is_lost {
        faded(fill(p.text), Some(color.a))
    } else {
        color
    })
}

/// A picture of a part of a board.
struct Sketch {
    scene: Scene,
    p: Skin,
    pan: [f32; 2],
    zoom: f32,
}

impl Sketch {
    fn new([w, h]: [f32; 2], p: Skin, pan: [f32; 2], zoom: f32) -> Sketch {
        let mut scene = Scene::default();
        (scene.width, scene.height) = (w, h);
        Sketch {
            scene,
            p,
            pan,
            zoom,
        }
    }

    fn of([x, y, w, h]: Area, p: Skin) -> Sketch {
        Sketch::new([w, h], p, [-x, -y], 1.0)
    }

    fn places(&self, points: &[[f32; 2]]) -> Vec<[f32; 2]> {
        let place = |&w| super::world_to_screen(self.pan, self.zoom, w);
        points.iter().map(place).collect()
    }

    fn push(&mut self, form: Form, fill: Option<Paint>, stroke: Option<Paint>) {
        self.scene.shapes.push(Shape {
            form,
            fill,
            fade: None,
            stroke,
            width: 0.0,
            round: 0.0,
            hatch: None,
        });
    }

    fn svg(self) -> Vec<u8> {
        scene_svg(&self.scene, "sans-serif").into()
    }
}

impl Surface for Sketch {
    fn line(&mut self, line: &[[f32; 2]], width: f32, color: Hsla) {
        let points = self.places(line);
        if points.len() > 1 {
            let stroke = line_paint(color, self.p);
            self.push(Form::Line { points, width }, None, Some(stroke));
        }
    }

    fn fill(&mut self, polygon: &[[f32; 2]], color: Hsla) {
        let points = self.places(polygon);
        self.push(Form::Area(points), Some(paint(color)), None);
    }
}

/// Where all that shows on `board` is. `None` when nothing does.
pub fn area(board: &Board) -> Option<Area> {
    let (mut x0, mut y0, mut x1, mut y1) = board_bounds(board)?;
    let mut hold = |[x, y]: [f32; 2], w: f32, h: f32| {
        (x0, y0) = (x0.min(x - w), y0.min(y - h));
        (x1, y1) = (x1.max(x + w), y1.max(y + h));
    };
    for e in &board.edges {
        let Some(g) = edge_geometry(board, e, ARROW_HEAD) else {
            continue;
        };
        for &point in g.route.iter().chain(g.heads.iter().flatten()) {
            hold(point, 0.0, 0.0);
        }
        if let Some(label) = &e.label {
            let wide = (label.chars().count() as f32 * LETTER_W).min(LABEL_W);
            hold(g.mid, wide / 2.0, NODE_TEXT_PX);
        }
    }
    for line in &board.strokes {
        let half = line.style.stroke_width.unwrap_or(line.width) / 2.0;
        for &point in &line.points {
            hold(point, half, half);
        }
    }
    let m = MARGIN;
    Some([x0 - m, y0 - m, x1 - x0 + 2.0 * m, y1 - y0 + 2.0 * m])
}

/// The lines under the cards and the lines over them.
pub fn lines(board: &Board, area: Area, p: Skin) -> [Vec<u8>; 2] {
    let mut board = board.clone();
    // The box of a text with no words only helps to find it on the screen. Its arrows show.
    for n in &mut board.nodes {
        if let BoardNodeKind::Shape { shape, label } = &mut n.kind
            && *shape == ShapeKind::Text
        {
            label.get_or_insert_default();
        }
    }
    let (mut under, mut over) = (Sketch::of(area, p), Sketch::of(area, p));
    draw_under(&board, None, p, 1.0, &mut under);
    draw_over(&board, None, p, 1.0, &mut over);
    [under.svg(), over.svg()]
}

/// The box of a node with nothing in it. The outline of a shape is in [`lines`].
pub fn card(n: &BoardNode, [left, top, ..]: Area, p: Skin) -> Card {
    let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
    let card = Card {
        at: [x0 - left, y0 - top, x1 - x0, y1 - y0],
        pad: NODE_PAD,
        ..Card::default()
    };
    if shape_of(n).is_some() {
        return Card {
            is_centered: true,
            ..card
        };
    }
    let pen = card_pen(n, false, p, 1.0);
    let hatch = hatch_color(n).filter(|_| x1 > x0 && y1 > y0);
    let back = hatch.map(|color| {
        let mut back = Sketch::of([x0, y0, x1 - x0, y1 - y0], p);
        let color = faded(color, Some(HATCH_FILL_ALPHA));
        back.lines(&hatch_lines(n), HATCH_PX, color);
        back.svg()
    });
    Card {
        fill: card_fill(n, p).map(paint),
        border: (!pen.is_custom()).then(|| (line_paint(pen.color, p), pen.px)),
        round: if n.style.rounded { CORNER_RADIUS } else { 0.0 },
        back,
        ..card
    }
}

/// The words in a shape, and whether lines are under them.
pub fn shape_label(n: &BoardNode) -> Option<(&str, bool)> {
    match &n.kind {
        BoardNodeKind::Shape {
            shape,
            label: Some(label),
        } if !is_line(*shape) => Some((label, hatch_color(n).is_some())),
        _ => None,
    }
}

/// The words of each edge and the box that has them in its middle.
pub fn edge_labels(board: &Board, [left, top, ..]: Area) -> Vec<(&str, [f32; 4])> {
    let labels = board.edges.iter().filter_map(|e| {
        let [x, y] = edge_geometry(board, e, ARROW_HEAD)?.mid;
        let at = [x - left - LABEL_W / 2.0, y - top - LABEL_H / 2.0];
        Some((e.label.as_deref()?, [at[0], at[1], LABEL_W, LABEL_H]))
    });
    labels.collect()
}

/// The groups with their names, from the top left of the area.
pub fn groups(board: &Board, [left, top, ..]: Area) -> Vec<(String, [f32; 4])> {
    let groups = board.nodes.iter().filter_map(|n| {
        let BoardNodeKind::Group { label } = &n.kind else {
            return None;
        };
        let (x0, y0, x1, y1) = norm(n.x, n.y, n.w, n.h);
        Some((label.clone(), [x0 - left, y0 - top, x1 - x0, y1 - y0]))
    });
    groups.collect()
}

/// A small picture of all of `board` with no words.
pub fn miniature(board: &Board, size: [f32; 2], p: Skin) -> Option<Vec<u8>> {
    let (pan, zoom) = miniature_view(board, size)?;
    let mut sketch = Sketch::new(size, p, pan, zoom);
    draw_miniature(board, p, zoom, &mut sketch);
    Some(sketch.svg())
}

/// What a file node of a PDF shows and its caption. `None` when it is not of a PDF.
pub fn pdf(
    service: &PdfService,
    root: &Path,
    path: &str,
) -> Option<(Option<RenderedPage>, String)> {
    let (base, sub) = pdf_card(path)?;
    let shot = plan_shot(root, path).ok();
    let is_missing = shot.as_ref().is_some_and(|shot| shot.missing);
    let page = shot.and_then(|shot| {
        let paper = TintMode::Paper;
        match shot.crop {
            Some(rect) => service.render_crop(&shot.file, shot.page, rect, PDF_CROP_SCALE, paper),
            None => service
                .render_page(&shot.file, shot.page, PDF_PAGE_SCALE, paper)
                .map(Arc::unwrap_or_clone),
        }
        .ok()
    });
    Some((page, pdf_caption(base, sub, is_missing)))
}
