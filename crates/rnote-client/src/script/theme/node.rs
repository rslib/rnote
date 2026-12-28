//! What the function of a skin draws: a tree of boxes, words and native parts.

use std::path::PathBuf;

use super::*;

/// The most nodes in one tree.
const MAX_NODES: usize = 512;
const MAX_DEPTH: usize = 32;
/// The letters of a label, and those with room between them in one tree.
const MAX_LETTERS: usize = 2000;

/// A part that the function of a skin draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DrawnPart {
    Window,
    Note,
    File,
    Tab,
    Settings,
    SettingsPage,
    Popup,
}

impl DrawnPart {
    pub const ALL: [DrawnPart; 7] = [
        DrawnPart::Window,
        DrawnPart::Note,
        DrawnPart::File,
        DrawnPart::Tab,
        DrawnPart::Settings,
        DrawnPart::SettingsPage,
        DrawnPart::Popup,
    ];

    pub fn name(self) -> &'static str {
        match self {
            DrawnPart::Window => "window",
            DrawnPart::Note => "note",
            DrawnPart::File => "file",
            DrawnPart::Tab => "tab",
            DrawnPart::Settings => "settings",
            DrawnPart::SettingsPage => "settingsPage",
            DrawnPart::Popup => "popup",
        }
    }

    /// The native parts that its tree can hold.
    fn pieces(self) -> &'static [&'static str] {
        match self {
            DrawnPart::Window => &[
                "search",
                "lists",
                "files",
                "newNote",
                "openSettings",
                "tabs",
                "note",
            ],
            DrawnPart::Note => &["body", "scroll"],
            DrawnPart::File | DrawnPart::SettingsPage => &[],
            DrawnPart::Settings => &["pages", "page", "search", "scopes", "back"],
            DrawnPart::Popup => &["body"],
            DrawnPart::Tab => &["close"],
        }
    }

    /// The native part that its tree must hold, and how a skin writes it.
    fn must_hold(self) -> Option<(&'static str, &'static str)> {
        match self {
            DrawnPart::Window => Some(("note", "w.note")),
            DrawnPart::Note => Some(("body", "note.body")),
            DrawnPart::Settings => Some(("page", "settings.page")),
            DrawnPart::Popup => Some(("body", "popup.body")),
            DrawnPart::File | DrawnPart::Tab | DrawnPart::SettingsPage => None,
        }
    }

    /// The tree that a function gave for this part, or what is wrong in it.
    pub fn read(self, tree: &Value) -> Result<SkinNode, String> {
        let tree = SkinNode::read(tree, self.pieces())?;
        let holds = |name| tree.has_piece(name) || tree.has_piece("before");
        match self.must_hold() {
            Some((name, said)) if !holds(name) => {
                Err(format!("ui.{} must hold {said}", self.name()))
            }
            _ => Ok(tree),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SkinNodeKind {
    /// Side by side.
    Row,
    /// One below the other.
    Col,
    /// On top of each other.
    Box,
    Label(String),
    /// A part that rnote draws, by its name.
    Piece(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkinNode {
    pub kind: SkinNodeKind,
    pub style: Box<NodeStyle>,
    pub children: Vec<SkinNode>,
}

/// Where the things of a box go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Start,
    Center,
    End,
    /// The first and the last at the edges. Only along the box.
    Between,
    /// As high or as wide as the box. Only across the box.
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Fills the box and loses what does not fit.
    Cover,
    Contain,
    Stretch,
    /// Repeats at its own size.
    Tile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub path: PathBuf,
    /// Another one when the file changes.
    pub stamp: String,
    pub fit: Fit,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeStyle {
    pub look: StyleLook,
    /// What changes while the mouse is over the whole part.
    pub hover: Option<StyleLook>,
    pub picture: Option<Picture>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// Takes the room that the others leave.
    pub grow: bool,
    /// The room at the top, right, bottom and left inside the box.
    pub pad: [f32; 4],
    pub gap: f32,
    /// Across the box.
    pub align: Option<Place>,
    /// Along the box.
    pub spread: Option<Place>,
    /// The place from the top, right, bottom and left of the box around it, out of the row.
    pub at: Option<[Option<f32>; 4]>,
    /// The room between the letters of a label.
    pub spacing: f32,
}

const NODE_NAMES: [&str; 10] = [
    "width", "height", "grow", "pad", "gap", "align", "spread", "at", "spacing", "hover",
];
const SPACE: (f32, f32) = (0.0, 2000.0);
const EDGES: [&str; 4] = ["top", "right", "bottom", "left"];

/// What a tree may still hold.
struct Left {
    nodes: usize,
    spaced: usize,
}

impl SkinNode {
    /// Reads a tree as the function gave it. `pieces` are the native parts that it may hold.
    pub fn read(value: &Value, pieces: &[&str]) -> Result<SkinNode, String> {
        if let Some(why) = value["error"].as_str() {
            return Err(why.into());
        }
        let mut left = Left {
            nodes: MAX_NODES,
            spaced: MAX_LETTERS,
        };
        Self::read_in(value, pieces, MAX_DEPTH, &mut left)
    }

    fn read_in(
        value: &Value,
        pieces: &[&str],
        depth: usize,
        left: &mut Left,
    ) -> Result<SkinNode, String> {
        if left.nodes == 0 || depth == 0 {
            return Err(format!(
                "a skin draws at most {MAX_NODES} boxes in one part, {MAX_DEPTH} deep"
            ));
        }
        left.nodes -= 1;
        let text = || value["text"].as_str().unwrap_or_default().to_string();
        let name = value["kind"].as_str().unwrap_or_default();
        let kind = match name {
            "row" => SkinNodeKind::Row,
            "col" => SkinNodeKind::Col,
            "box" => SkinNodeKind::Box,
            "label" => {
                let text = value["text"].as_str().unwrap_or_default();
                SkinNodeKind::Label(text.chars().take(MAX_LETTERS).collect())
            }
            "piece" if value["text"] == "before" || pieces.iter().any(|p| value["text"] == *p) => {
                SkinNodeKind::Piece(text())
            }
            _ => return Err(format!("a skin cannot draw {}", show(value))),
        };
        let style = NodeStyle::read(name, &value["style"])?;
        if let SkinNodeKind::Label(text) = &kind
            && style.spacing > 0.0
        {
            // Each of these letters is a box on the screen.
            let spaced = left.spaced.checked_sub(text.chars().count());
            left.spaced = spaced.ok_or_else(|| {
                format!("a skin spaces at most {MAX_LETTERS} letters in one part")
            })?;
        }
        let children = value["children"].as_array().map_or(&[][..], Vec::as_slice);
        let children = children
            .iter()
            .map(|child| Self::read_in(child, pieces, depth - 1, left));
        Ok(SkinNode {
            kind,
            style: Box::new(style),
            children: children.collect::<Result<_, _>>()?,
        })
    }

    /// True when the tree holds the native part `name`.
    pub fn has_piece(&self, name: &str) -> bool {
        matches!(&self.kind, SkinNodeKind::Piece(piece) if piece == name)
            || self.children.iter().any(|child| child.has_piece(name))
    }

    /// The paths of the pictures in the tree.
    pub fn pictures(&self, out: &mut Vec<PathBuf>) {
        out.extend(
            self.style
                .picture
                .iter()
                .map(|picture| picture.path.clone()),
        );
        self.children.iter().for_each(|child| child.pictures(out));
    }
}

impl NodeStyle {
    fn read(what: &str, values: &Value) -> Result<NodeStyle, String> {
        let mut out = NodeStyle::default();
        let mut problem = None;
        let mut no = |why: String| {
            problem.get_or_insert(why);
        };
        let Some(values) = values.as_object() else {
            return Err(format!(
                "{what} needs an object as its style, not {}",
                show(values)
            ));
        };
        for (name, value) in values {
            let need = |need: &str| wrong(what, name, need, value);
            match name.as_str() {
                "fill" if value.is_object() => match read_picture(value) {
                    Some(picture) => out.picture = Some(picture),
                    None => no(need("a color or image(...)")),
                },
                "width" | "height" | "gap" => match number(value, SPACE) {
                    Some(n) if name == "width" => out.width = Some(n),
                    Some(n) if name == "height" => out.height = Some(n),
                    Some(n) => out.gap = n,
                    None => no(need(&between(SPACE))),
                },
                "spacing" => match number(value, (0.0, 20.0)) {
                    Some(n) => out.spacing = n,
                    None => no(need(&between((0.0, 20.0)))),
                },
                "grow" => match value.as_bool() {
                    Some(grow) => out.grow = grow,
                    None => no(need("true or false")),
                },
                "pad" => match pad(value) {
                    Some(pad) => out.pad = pad,
                    None => no(need(
                        "a number, [up and down, sides] or [top, right, bottom, left]",
                    )),
                },
                "align" | "spread" => {
                    let along = name == "spread";
                    match place(value, along) {
                        Some(place) if along => out.spread = Some(place),
                        Some(place) => out.align = Some(place),
                        None if along => {
                            no(need("\"start\", \"center\", \"end\" or \"between\""));
                        }
                        None => no(need("\"start\", \"center\", \"end\" or \"stretch\"")),
                    }
                }
                "at" => match at(value) {
                    Some(at) => out.at = Some(at),
                    None => no(need("an object with top, right, bottom or left")),
                },
                "hover" => match value.as_object() {
                    Some(look) => {
                        let hover = out.hover.get_or_insert_default();
                        for (name, value) in look {
                            let names = STYLE_NAMES.iter().copied();
                            hover.take(&format!("{what} hover"), name, value, names, &mut no);
                        }
                    }
                    None => no(need("an object")),
                },
                _ => {
                    let names = STYLE_NAMES.iter().chain(&NODE_NAMES).copied();
                    out.look.take(what, name, value, names, &mut no);
                }
            }
        }
        problem.map_or(Ok(out), Err)
    }
}

fn read_picture(value: &Value) -> Option<Picture> {
    let fit = match value["fit"].as_str()? {
        "cover" => Fit::Cover,
        "contain" => Fit::Contain,
        "stretch" => Fit::Stretch,
        "tile" => Fit::Tile,
        _ => return None,
    };
    let path = value["image"].as_str()?.into();
    let stamp = value["stamp"].as_str().unwrap_or_default().into();
    Some(Picture { path, stamp, fit })
}

fn pad(value: &Value) -> Option<[f32; 4]> {
    if let Some(all) = number(value, SPACE) {
        return Some([all; 4]);
    }
    let some: Option<Vec<f32>> = value.as_array()?.iter().map(|v| number(v, SPACE)).collect();
    match some?[..] {
        [y, x] => Some([y, x, y, x]),
        [top, right, bottom, left] => Some([top, right, bottom, left]),
        _ => None,
    }
}

fn place(value: &Value, along: bool) -> Option<Place> {
    match value.as_str()? {
        "start" => Some(Place::Start),
        "center" => Some(Place::Center),
        "end" => Some(Place::End),
        "between" if along => Some(Place::Between),
        "stretch" if !along => Some(Place::Stretch),
        _ => None,
    }
}

fn at(value: &Value) -> Option<[Option<f32>; 4]> {
    let edges = value.as_object()?;
    let mut out = [None; 4];
    for (name, value) in edges {
        let edge = EDGES.iter().position(|edge| edge == name)?;
        out[edge] = Some(number(value, (-SPACE.1, SPACE.1))?);
    }
    (!edges.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(value: Value) -> Result<SkinNode, String> {
        SkinNode::read(&value, &["files"])
    }

    #[test]
    fn a_tree_keeps_its_boxes_words_and_native_parts() {
        let tree = read(json!({
            "kind": "row",
            "style": {
                "gap": 8, "pad": [1, 2], "align": "stretch", "spread": "between",
                "at": { "top": 4, "left": -2 }, "fill": "#accent",
                "hover": { "color": "#accent" },
            },
            "children": [
                { "kind": "label", "style": { "spacing": 1.5 }, "text": "Sea" },
                { "kind": "piece", "style": { "grow": true }, "text": "files" },
                { "kind": "box", "children": [], "style": {
                    "fill": { "image": "/a/b.png", "stamp": "1", "fit": "tile" },
                } },
            ],
        }));
        let tree = tree.unwrap();
        assert_eq!(tree.style.pad, [1.0, 2.0, 1.0, 2.0]);
        assert_eq!(tree.style.at, Some([Some(4.0), None, None, Some(-2.0)]));
        assert_eq!(tree.style.align, Some(Place::Stretch));
        assert_eq!(tree.style.spread, Some(Place::Between));
        assert!(tree.style.look.fill.is_some() && tree.style.hover.is_some());
        assert_eq!(tree.children[0].style.spacing, 1.5);
        assert!(tree.children[1].style.grow && tree.has_piece("files"));
        let picture = tree.children[2].style.picture.as_ref().unwrap();
        assert_eq!((picture.fit, picture.stamp.as_str()), (Fit::Tile, "1"));
    }

    #[test]
    fn a_wrong_tree_says_why() {
        let styled = |style: Value| json!({ "kind": "box", "style": style, "children": [] });
        for (value, why) in [
            (json!({ "error": "skin.ts:3: no" }), "skin.ts:3: no"),
            (json!({ "kind": "video", "style": {} }), "cannot draw"),
            (
                json!({ "kind": "piece", "style": {}, "text": "note" }),
                "cannot draw",
            ),
            (styled(json!([])), "needs an object as its style"),
            (styled(json!({ "widht": 3 })), "width"),
            (styled(json!({ "align": "between" })), "\"stretch\""),
            (styled(json!({ "pad": [1, 2, 3] })), "[up and down, sides]"),
            (styled(json!({ "at": { "middle": 3 } })), "top, right"),
            (styled(json!({ "fill": { "image": 3 } })), "image(...)"),
        ] {
            let error = read(value).unwrap_err();
            assert!(error.contains(why), "{why}: {error}");
        }
        let deep = (0..40).fold(
            styled(json!({})),
            |tree, _| json!({ "kind": "box", "style": {}, "children": [tree] }),
        );
        assert!(read(deep).unwrap_err().contains("32 deep"));
        let long = json!({ "kind": "label", "style": {}, "text": "x".repeat(3000) });
        let SkinNodeKind::Label(text) = read(long).unwrap().kind else {
            panic!("no label");
        };
        assert_eq!(text.len(), MAX_LETTERS);
        let spaced =
            json!({ "kind": "label", "style": { "spacing": 1 }, "text": "x".repeat(1500) });
        let two = json!({ "kind": "row", "style": {}, "children": [spaced.clone(), spaced] });
        assert!(read(two).unwrap_err().contains("at most 2000 letters"));
        let wide = vec![styled(json!({})); 600];
        let wide = json!({ "kind": "row", "style": {}, "children": wide });
        assert!(read(wide).unwrap_err().contains("at most 512"));
    }
}
