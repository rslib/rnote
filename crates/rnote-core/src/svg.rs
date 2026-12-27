//! Diagrams and plots as SVG, for paper. The text has no font family, so the page gives it.

use std::fmt::Write;

use crate::mermaid::{DiagramNode, EdgeStyle, MermaidLayout, NodeShape};
use crate::plot::{Anchor, Form, Paint, Scene, Shape};

const LABEL_SIZE: f32 = 12.0;
/// The mean width of a letter, in parts of the text size.
const LETTER: f32 = 0.52;
const ROUND: f32 = 6.0;
const ARROW: f32 = 8.0;
const ARROW_SPREAD: f32 = 0.45;
/// From the middle of a line of text down to its base, in parts of the text size.
const BASE: f32 = 0.35;

/// The colors of a diagram.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagramInk {
    pub page: u32,
    pub text: u32,
    pub muted: u32,
    pub line: u32,
}

fn start(width: f32, height: f32, fonts: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"0 0 {width} {height}\" font-family=\"{}\">",
        escape(fonts)
    )
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // XML has no other control characters.
            c if c < ' ' && !"\t\n\r".contains(c) => {}
            '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

fn points(out: &mut String, list: &[[f32; 2]]) {
    out.push_str(" points=\"");
    for [x, y] in list {
        let _ = write!(out, "{x},{y} ");
    }
    out.push('"');
}

fn solid(rgb: u32) -> Paint {
    Paint { rgb, alpha: 1.0 }
}

fn paint(out: &mut String, name: &str, paint: Paint) {
    let _ = write!(out, " {name}=\"#{:06x}\"", paint.rgb & 0xff_ffff);
    if paint.alpha < 1.0 {
        let _ = write!(out, " {name}-opacity=\"{}\"", paint.alpha);
    }
}

fn text(out: &mut String, [x, y]: [f32; 2], size: f32, anchor: Anchor, ink: Paint, words: &str) {
    let anchor = match anchor {
        Anchor::Start => "start",
        Anchor::Middle => "middle",
        Anchor::End => "end",
    };
    let y = y + size * BASE;
    let _ = write!(
        out,
        "<text x=\"{x}\" y=\"{y}\" font-size=\"{size}\" text-anchor=\"{anchor}\""
    );
    paint(out, "fill", ink);
    let _ = write!(out, ">{}</text>", escape(words));
}

/// The picture of a plot with no part that its script still must draw. `fonts` is a list of
/// family names, as in CSS.
pub fn scene_svg(scene: &Scene, fonts: &str) -> String {
    let mut out = start(scene.width, scene.height, fonts);
    for (i, shape) in scene.shapes.iter().enumerate() {
        write_shape(&mut out, shape, i);
    }
    out.push_str("</svg>");
    out
}

fn write_shape(out: &mut String, shape: &Shape, number: usize) {
    if let Form::Text {
        x,
        y,
        text: words,
        anchor,
        size,
    } = &shape.form
    {
        if let Some(fill) = shape.fill {
            text(out, [*x, *y], *size, *anchor, fill, words);
        }
        return;
    }
    let fade = shape.fade.zip(shape.fill).zip(bounds(&shape.form));
    if let Some(((fade, fill), [x, y, w, h])) = fade {
        let (sin, cos) = fade.angle.to_radians().sin_cos();
        let half = (w * sin.abs() + h * cos.abs()) / 2.0;
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let _ = write!(
            out,
            "<linearGradient id=\"f{number}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" \
             y1=\"{}\" x2=\"{}\" y2=\"{}\">",
            cx - sin * half,
            cy + cos * half,
            cx + sin * half,
            cy - cos * half,
        );
        for (at, rgb) in [(0, fill.rgb), (1, fade.rgb)] {
            let _ = write!(
                out,
                "<stop offset=\"{at}\" stop-color=\"#{:06x}\" stop-opacity=\"{}\"/>",
                rgb & 0xff_ffff,
                fill.alpha
            );
        }
        out.push_str("</linearGradient>");
    }
    let mut stroke_width = shape.width;
    match &shape.form {
        Form::Rect { x, y, w, h } => {
            let _ = write!(
                out,
                "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{}\"",
                shape.round
            );
        }
        Form::Dot { x, y, r } => {
            let _ = write!(out, "<circle cx=\"{x}\" cy=\"{y}\" r=\"{r}\"");
        }
        Form::Area(list) => {
            out.push_str("<polygon");
            points(out, list);
        }
        Form::Line {
            points: list,
            width,
        } => {
            stroke_width = *width;
            out.push_str("<polyline");
            points(out, list);
        }
        Form::Text { .. } => {}
    }
    match (shape.fill, &shape.form) {
        (_, Form::Line { .. }) | (None, _) => out.push_str(" fill=\"none\""),
        (Some(_), _) if fade.is_some() => {
            let _ = write!(out, " fill=\"url(#f{number})\"");
        }
        (Some(fill), _) => paint(out, "fill", fill),
    }
    if let Some(stroke) = shape.stroke {
        paint(out, "stroke", stroke);
        let _ = write!(out, " stroke-width=\"{stroke_width}\"");
    }
    out.push_str("/>");
}

/// The box around a form as x, y, width and height.
fn bounds(form: &Form) -> Option<[f32; 4]> {
    match form {
        Form::Rect { x, y, w, h } => Some([*x, *y, *w, *h]),
        Form::Dot { x, y, r } => Some([x - r, y - r, 2.0 * r, 2.0 * r]),
        Form::Area(list) => {
            let [first, rest @ ..] = list.as_slice() else {
                return None;
            };
            let (mut lo, mut hi) = (*first, *first);
            for p in rest {
                lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            }
            Some([lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]])
        }
        Form::Line { .. } | Form::Text { .. } => None,
    }
}

/// The picture of a Mermaid diagram. `fonts` is a list of family names, as in CSS.
pub fn mermaid_svg(layout: &MermaidLayout, ink: DiagramInk, fonts: &str) -> String {
    let mut out = start(layout.width.max(1.0), layout.height.max(1.0), fonts);
    for l in &layout.lifelines {
        let _ = write!(
            out,
            "<line x1=\"{0}\" x2=\"{0}\" y1=\"{1}\" y2=\"{2}\" stroke=\"#{3:06x}\" \
             stroke-dasharray=\"4 3\"/>",
            l.x, l.y_start, l.y_end, ink.line
        );
    }
    for e in &layout.edges {
        let list: Vec<[f32; 2]> = e.points.iter().map(|&(x, y)| [x, y]).collect();
        let [.., from, tip] = list.as_slice() else {
            continue;
        };
        let stroke = |out: &mut String, list: &[[f32; 2]], more: &str| {
            out.push_str("<polyline fill=\"none\"");
            points(out, list);
            let _ = write!(out, " stroke=\"#{:06x}\"{more}/>", ink.muted);
        };
        let more = match e.style {
            EdgeStyle::Thick => " stroke-width=\"2\"",
            EdgeStyle::Dashed => " stroke-dasharray=\"4 3\"",
            EdgeStyle::Solid => "",
        };
        stroke(&mut out, &list, more);
        if e.directed && from != tip {
            let back = (from[1] - tip[1]).atan2(from[0] - tip[0]);
            let barb = |a: f32| {
                let (sin, cos) = (back + a).sin_cos();
                [tip[0] + ARROW * cos, tip[1] + ARROW * sin]
            };
            stroke(
                &mut out,
                &[barb(ARROW_SPREAD), *tip, barb(-ARROW_SPREAD)],
                "",
            );
        }
    }
    for n in &layout.nodes {
        node(&mut out, n, ink);
    }
    for e in &layout.edges {
        let at = e.points.len().saturating_sub(1) / 2;
        let (Some(label), Some([a, b])) = (&e.label, e.points.get(at..at + 2)) else {
            continue;
        };
        let (x, y) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        let width = letters(label) + 6.0;
        let _ = write!(
            out,
            "<rect x=\"{}\" y=\"{}\" width=\"{width}\" height=\"{}\" fill=\"#{:06x}\"/>",
            x - width / 2.0,
            y - LABEL_SIZE * 0.65,
            LABEL_SIZE * 1.3,
            ink.page
        );
        text(
            &mut out,
            [x, y],
            LABEL_SIZE,
            Anchor::Middle,
            solid(ink.muted),
            label,
        );
    }
    out.push_str("</svg>");
    out
}

fn letters(label: &str) -> f32 {
    label.chars().count() as f32 * LABEL_SIZE * LETTER
}

fn node(out: &mut String, n: &DiagramNode, ink: DiagramInk) {
    let (cx, cy) = (n.x + n.width / 2.0, n.y + n.height / 2.0);
    match n.shape {
        NodeShape::Rect | NodeShape::Rounded => {
            let round = if n.shape == NodeShape::Rounded {
                ROUND
            } else {
                0.0
            };
            let _ = write!(
                out,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{round}\"",
                n.x, n.y, n.width, n.height
            );
        }
        NodeShape::Diamond => {
            out.push_str("<polygon");
            let (right, low) = (n.x + n.width, n.y + n.height);
            points(out, &[[cx, n.y], [right, cy], [cx, low], [n.x, cy]]);
        }
        NodeShape::Circle => {
            let _ = write!(
                out,
                "<ellipse cx=\"{cx}\" cy=\"{cy}\" rx=\"{}\" ry=\"{}\"",
                n.width / 2.0,
                n.height / 2.0
            );
        }
    }
    let _ = write!(
        out,
        " fill=\"#{:06x}\" stroke=\"#{:06x}\"/>",
        ink.page, ink.muted
    );
    // A label that is too long gets smaller, since paper has no tip that shows all of it.
    let room = n.width - 8.0;
    let size = LABEL_SIZE * (room / letters(&n.label).max(1.0)).clamp(0.5, 1.0);
    text(
        out,
        [cx, cy],
        size,
        Anchor::Middle,
        solid(ink.text),
        &n.label,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout_mermaid;
    use crate::plot::Fade;

    const INK: DiagramInk = DiagramInk {
        page: 0xffffff,
        text: 0x222222,
        muted: 0x6f6f72,
        line: 0xdcdcde,
    };

    #[test]
    fn a_diagram_has_each_node_and_label_as_text() {
        let layout =
            layout_mermaid("flowchart TD\n  A[Start <b>] -->|yes & no| B{End}\n  A -.-> C((x))")
                .unwrap();
        let svg = mermaid_svg(&layout, INK, "Some \"Font\"");
        assert!(svg.contains("Start &lt;b&gt;</text>"), "{svg}");
        assert!(svg.contains(">yes &amp; no</text>"));
        assert!(svg.contains("font-family=\"Some &quot;Font&quot;\""));
        assert_eq!(svg.matches("<ellipse").count(), 1);
        assert_eq!(svg.matches("<polygon").count(), 1);
        assert_eq!(svg.matches("stroke-dasharray").count(), 1);
        assert_eq!(svg.matches("<polyline").count(), 4, "two edges, two arrows");
        let calls = layout_mermaid("sequenceDiagram\n  A->>B: hello").unwrap();
        assert_eq!(mermaid_svg(&calls, INK, "x").matches("<line ").count(), 2);
    }

    #[test]
    fn each_shape_of_a_plot_is_in_the_picture() {
        let paint = |rgb, alpha| Some(Paint { rgb, alpha });
        let shape = |form, fill, stroke| Shape {
            form,
            fill,
            fade: None,
            stroke,
            width: 2.0,
            round: 0.0,
            hatch: None,
        };
        let rect = Form::Rect {
            x: 1.0,
            y: 2.0,
            w: 10.0,
            h: 20.0,
        };
        let line = Form::Line {
            points: vec![[0.0, 0.0], [5.0, 5.0]],
            width: 3.0,
        };
        let words = Form::Text {
            x: 5.0,
            y: 10.0,
            text: "a\u{1}<b".into(),
            anchor: Anchor::End,
            size: 10.0,
        };
        let mut scene = Scene::default();
        (scene.width, scene.height) = (100.0, 50.0);
        scene.shapes = vec![
            Shape {
                fade: Some(Fade {
                    rgb: 0xff,
                    angle: 0.0,
                }),
                ..shape(rect, paint(0xff0000, 0.5), None)
            },
            shape(line, paint(0xff, 1.0), paint(0xff00, 1.0)),
            shape(words, paint(0x222222, 1.0), None),
        ];
        let svg = scene_svg(&scene, "x");
        assert!(
            svg.contains("x1=\"6\" y1=\"22\" x2=\"6\" y2=\"2\""),
            "{svg}"
        );
        assert!(svg.contains("stop-opacity=\"0.5\""));
        assert!(svg.contains("fill=\"url(#f0)\""));
        assert!(svg.contains("fill=\"none\" stroke=\"#00ff00\" stroke-width=\"3\""));
        assert!(svg.contains("text-anchor=\"end\" fill=\"#222222\">a&lt;b</text>"));
    }
}
