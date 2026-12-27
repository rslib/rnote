//! What a citation style must not do, as the program that uses it has no limit.

use std::collections::HashMap;

use roxmltree::{Document, Node, ParsingOptions};

/// How deep the parts of a style and the macros they use can go.
const MAX_DEPTH: usize = 200;
/// The most parts of a style, those of a macro counted each time. Chicago has about 25,000.
const MAX_PARTS: usize = 200_000;

/// True when a macro of `csl` uses itself, when the style goes too deep and when it is no XML.
pub fn is_endless(csl: &[u8]) -> bool {
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    let text = str::from_utf8(csl).ok();
    let Some(style) = text.and_then(|t| Document::parse_with_options(t, options).ok()) else {
        // The program reads some files that are no XML, such as one with a loop.
        return true;
    };
    let mut macros: HashMap<&str, Vec<Node>> = HashMap::new();
    for node in style.root_element().children() {
        if node.tag_name().name() == "macro"
            && let Some(name) = node.attribute("name")
        {
            macros.entry(name).or_default().push(node);
        }
    }
    let mut known = HashMap::new();
    parts(style.root_element(), &macros, &mut known, 0).is_none()
}

/// How many parts `node` has and how deep it goes, or `None` when that is too much.
fn parts<'a>(
    node: Node<'a, 'a>,
    macros: &HashMap<&'a str, Vec<Node<'a, 'a>>>,
    known: &mut HashMap<&'a str, (usize, usize)>,
    depth: usize,
) -> Option<(usize, usize)> {
    if depth > MAX_DEPTH {
        return None;
    }
    let (mut count, mut height) = (1, 0);
    // Only one part of a choice shows.
    let is_choice = node.tag_name().name() == "choose";
    let mut add = |(parts, high): (usize, usize)| {
        count = if is_choice {
            count.max(parts)
        } else {
            count + parts
        };
        height = height.max(high + 1);
        (count <= MAX_PARTS && height <= MAX_DEPTH).then_some(())
    };
    if let Some(name) = node.attribute("macro") {
        let of = match known.get(name) {
            Some(of) => *of,
            None => {
                let mut of = (0, 0);
                for made in macros.get(name).into_iter().flatten() {
                    let (inside, high) = parts(*made, macros, known, depth + 1)?;
                    of = (of.0 + inside, of.1.max(high));
                }
                known.insert(name, of);
                of
            }
        };
        add(of)?;
    }
    for child in node.children().filter(Node::is_element) {
        add(parts(child, macros, known, depth + 1)?)?;
    }
    Some((count, height))
}
