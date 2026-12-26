//! SVG pictures. `usvg` follows links and nested parts on the stack, so a check runs first.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use gpui_kit::{ImageCacheError, SvgRenderer};
use image::ImageReader;
use resvg::usvg::{self, roxmltree};
use roxmltree::{Document, Node, NodeId};

use super::previews::{Picture, SIDE, check_canvas, too_large};

const SVG_BYTES: u64 = 16 << 20;
/// Room for `MAX_DEPTH` parts in each of the nested SVGs.
const STACK: usize = 256 << 20;
/// How many SVGs may be open inside the first one.
const MAX_NESTED: usize = 2;
/// How deep the parts of an SVG may nest, as `usvg` allows for elements.
const MAX_DEPTH: usize = 1024;
const MAX_STEPS: usize = 1 << 24;
/// `usvg` reads these from the nearest parent that has one.
const PAINTS: [&str; 2] = ["fill", "stroke"];

/// The parts whose `href` names another part that they draw.
const HREFS: [&str; 9] = [
    "use",
    "feImage",
    "textPath",
    "tref",
    "pattern",
    "filter",
    "linearGradient",
    "radialGradient",
    "mask",
];
/// Markers that draw markers grow fast.
const MAX_MARKERS: usize = 4;

/// Drops each picture file that `svg` names, since the renderer would open any path.
fn without_outside_pictures<'a>(svg: &'a str, doc: &Document) -> Cow<'a, str> {
    let ids: HashSet<&str> = doc
        .descendants()
        .filter_map(|n| n.attribute("id"))
        .collect();
    // Only a filter draws a part by its id. The renderer takes any other id for a path.
    let is_part = |tag: &str, href: &str| {
        let id = href
            .strip_prefix('#')
            .filter(|id| !id.contains(['/', '\\']));
        tag == "feImage" && id.is_some_and(|id| ids.contains(id))
    };
    // An entity used twice gives the same place twice.
    let mut places = BTreeMap::new();
    for n in doc.descendants() {
        let tag = n.tag_name().name();
        if !matches!(tag, "image" | "feImage") {
            continue;
        }
        for a in n.attributes().filter(|a| a.name() == "href") {
            if !is_data(a.value()) && !is_part(tag, a.value()) {
                places.insert(a.range_value().start, a.range_value().end);
            }
        }
    }
    if places.is_empty() {
        return Cow::Borrowed(svg);
    }
    let mut out = String::with_capacity(svg.len());
    let mut from = 0;
    for (start, end) in places {
        out.push_str(&svg[from..start]);
        out.push_str("data:,");
        from = end;
    }
    out.push_str(&svg[from..]);
    Cow::Owned(out)
}

/// True for picture data as `usvg` reads it.
fn is_data(href: &str) -> bool {
    let head = href.split('#').next().unwrap_or_default();
    let head = head.trim_start_matches(|c| c <= ' ');
    head.contains(',')
        && head
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
}

fn xml(svg: &str) -> Result<Document<'_>, ImageCacheError> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    Ok(Document::parse_with_options(svg, options).map_err(usvg::Error::ParsingFailed)?)
}

struct Part<'a, 'input: 'a>(Node<'a, 'input>);

impl simplecss::Element for Part<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Part)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Part)
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, op: simplecss::AttributeOperator) -> bool {
        self.0.attribute(name).is_some_and(|v| op.matches(v))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass) -> bool {
        matches!(class, simplecss::PseudoClass::FirstChild)
            && self.0.prev_sibling_element().is_none()
    }
}

/// Each `#id` that `value` names in a `url(..)`.
fn linked(value: &str) -> impl Iterator<Item = &str> {
    value.split("url").skip(1).filter_map(|s| {
        let s = s.trim_start().strip_prefix('(')?.trim_start();
        let quote = s.chars().next().filter(|c| matches!(c, '"' | '\''));
        let s = s
            .trim_start_matches(['"', '\''])
            .trim_start()
            .strip_prefix('#')?;
        Some(s.split(quote.unwrap_or(')')).next()?.trim_end())
    })
}

/// What `usvg` follows from one part of an SVG to the next.
struct Links<'a, 'input> {
    ids: HashMap<&'a str, Vec<Node<'a, 'input>>>,
    css: simplecss::StyleSheet<'a>,
    /// Some part gives a linked paint to the parts in it.
    paints: bool,
    steps: usize,
}

impl<'a, 'input> Links<'a, 'input> {
    fn new(doc: &'a Document<'input>) -> Self {
        let mut links = Self {
            ids: HashMap::new(),
            css: simplecss::StyleSheet::new(),
            paints: false,
            steps: 0,
        };
        for n in doc.descendants().filter(Node::is_element) {
            for id in n.attributes().filter(|a| a.name() == "id") {
                links.ids.entry(id.value()).or_default().push(n);
            }
            if n.tag_name().name() == "style" {
                links.css.parse_more(n.text().unwrap_or_default());
            }
        }
        let paints = |n: Node| {
            let styles = links.styles(n);
            styles
                .iter()
                .any(|(k, v)| PAINTS.contains(k) && linked(v).next().is_some())
        };
        links.paints = doc
            .descendants()
            .any(|n| !draws(n) && n.has_children() && paints(n));
        links
    }

    /// The attributes and styles of `n` itself.
    fn styles(&self, n: Node<'a, 'input>) -> Vec<(&'a str, &'a str)> {
        let mut all: Vec<_> = n.attributes().map(|a| (a.name(), a.value())).collect();
        let own = simplecss::DeclarationTokenizer::from(n.attribute("style").unwrap_or_default());
        all.extend(own.map(|d| (d.name, d.value)));
        for rule in &self.css.rules {
            if rule.selector.matches(&Part(n)) {
                all.extend(rule.declarations.iter().map(|d| (d.name, d.value)));
            }
        }
        all
    }

    /// The parts that `n` draws: its links and its children.
    fn next(&mut self, n: Node<'a, 'input>) -> Result<Vec<NodeId>, ImageCacheError> {
        let tag = n.tag_name().name();
        let mut to = Vec::new();
        let styles = self.styles(n);
        let mut left = Vec::new();
        for (name, value) in &styles {
            match *name {
                "href" if HREFS.contains(&tag) => to.extend(value.trim().strip_prefix('#')),
                "href" => {}
                _ if value.trim() == "inherit" => left.push(*name),
                _ => to.extend(linked(value)),
            }
        }
        if self.paints && draws(n) {
            left.extend(PAINTS.iter().filter(|p| styles.iter().all(|s| s.0 != **p)));
        }
        for parent in n.ancestors().skip(1) {
            if left.is_empty() {
                break;
            }
            let styles = self.styles(parent);
            let given = |name: &&str| {
                let mut same = styles.iter().filter(|s| s.0 == *name);
                same.any(|s| s.1.trim() != "inherit")
            };
            let given: Vec<_> = left.extract_if(.., |name| given(&&**name)).collect();
            let paints = styles.iter().filter(|s| given.contains(&s.0));
            to.extend(paints.flat_map(|s| linked(s.1)));
            self.steps += 1 + self.css.rules.len();
        }
        // These draw only where something links to them.
        let drawn = n.children().filter(|n| {
            n.is_element()
                && !matches!(
                    n.tag_name().name(),
                    "defs" | "symbol" | "clipPath" | "mask" | "pattern" | "marker" | "filter"
                )
        });
        let linked = to
            .iter()
            .filter_map(|id| self.ids.get(id))
            .flatten()
            .copied();
        let next: Vec<_> = linked.chain(drawn).map(|n| n.id()).collect();
        self.steps += 1 + next.len() + self.css.rules.len();
        if self.steps > MAX_STEPS {
            return Err(too_large());
        }
        Ok(next)
    }
}

/// Shapes, and `use`, which hands its paint to the part it draws.
fn draws(n: Node) -> bool {
    matches!(
        n.tag_name().name(),
        "path"
            | "rect"
            | "circle"
            | "ellipse"
            | "line"
            | "polyline"
            | "polygon"
            | "text"
            | "tspan"
            | "textPath"
            | "use"
    )
}

/// Refuses parts that draw each other in a ring or too deep, which would end the app.
fn check_depth(doc: &Document) -> Result<(), ImageCacheError> {
    let mut links = Links::new(doc);
    // The depth below each finished part. A part that is still open has none.
    let mut depths: HashMap<NodeId, Option<usize>> = HashMap::new();
    let is_marker = |id| {
        let node = doc.get_node(id);
        node.is_some_and(|n| n.tag_name().name() == "marker")
    };
    let root = doc.root_element();
    depths.insert(root.id(), None);
    let mut open = vec![(root.id(), links.next(root)?, 0)];
    while let Some((id, rest, below)) = open.last_mut() {
        let Some(to) = rest.pop() else {
            let (id, depth) = (*id, *below + 1);
            open.pop();
            depths.insert(id, Some(depth));
            if let Some((_, _, below)) = open.last_mut() {
                *below = depth.max(*below);
            }
            continue;
        };
        match depths.get(&to) {
            Some(Some(depth)) => *below = (*depth).max(*below),
            // `usvg` does not draw a marker in itself.
            Some(None) if is_marker(to) => {}
            Some(None) => return Err(too_large()),
            None => {
                depths.insert(to, None);
                let node = doc.get_node(to).ok_or_else(too_large)?;
                open.push((to, links.next(node)?, 0));
            }
        }
        let markers = open.iter().filter(|o| is_marker(o.0)).count();
        if markers > MAX_MARKERS || open.len() + open.last().map_or(0, |o| o.2) > MAX_DEPTH {
            return Err(too_large());
        }
    }
    Ok(())
}

/// The parts of an SVG nest on the stack, and a worker thread has only 512 KB of it.
pub(super) fn svg_frame(
    reader: impl Read + Send,
    renderer: &SvgRenderer,
    limit: u64,
    small: bool,
) -> Picture {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn_scoped(s, || draw_svg(reader, renderer, limit, small))?
            .join()
            .unwrap_or_else(|_| Err(ImageCacheError::Asset("Cannot draw this SVG".into())))
    })
}

fn draw_svg(reader: impl Read, renderer: &SvgRenderer, limit: u64, small: bool) -> Picture {
    static FONTS: std::sync::LazyLock<Arc<usvg::fontdb::Database>> =
        std::sync::LazyLock::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_system_fonts();
            Arc::new(db)
        });
    let mut source = String::new();
    reader.take(SVG_BYTES + 1).read_to_string(&mut source)?;
    if source.len() as u64 > SVG_BYTES {
        return Err(too_large());
    }
    let resolve = usvg::ImageHrefResolver::default_data_resolver();
    // One picture drawn many times counts each time.
    let left = std::sync::Mutex::new(SVG_BYTES * 4);
    let over = AtomicBool::new(false);
    let nested = AtomicUsize::new(0);
    let refuse = || over.store(true, Ordering::Relaxed);
    let mut options = usvg::Options {
        fontdb: FONTS.clone(),
        ..Default::default()
    };
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let select = usvg::FontResolver::default_font_selector();
    options.font_resolver.select_font =
        Box::new(move |font, db| select(font, db).or_else(|| db.faces().next().map(|f| f.id)));
    options.image_href_resolver.resolve_data = Box::new(|mime, data, opts| {
        let reader = ImageReader::new(Cursor::new(data.as_slice()))
            .with_guessed_format()
            .ok()?;
        let is_svg = reader.format().is_none();
        {
            let mut left = left.lock().ok()?;
            if !is_svg {
                let size = reader.into_dimensions().ok()?;
                check_canvas(size, limit).inspect_err(|_| refuse()).ok()?;
            } else if data.starts_with(&[0x1f, 0x8b]) {
                refuse();
                return None;
            } else if let Ok(text) = std::str::from_utf8(&data)
                && let Ok(doc) = xml(text)
            {
                check_depth(&doc).inspect_err(|_| refuse()).ok()?;
            }
            *left = left.checked_sub(data.len() as u64).or_else(|| {
                refuse();
                None
            })?;
        }
        if !is_svg {
            return resolve(mime, data, opts);
        }
        let open = nested.fetch_add(1, Ordering::Relaxed);
        let image = if open < MAX_NESTED {
            resolve(mime, data, opts)
        } else {
            refuse();
            None
        };
        nested.fetch_sub(1, Ordering::Relaxed);
        image
    });
    let doc = xml(&source)?;
    check_depth(&doc)?;
    let tree = usvg::Tree::from_xmltree(&doc, &options)?;
    drop(options);
    if over.into_inner() {
        return Err(too_large());
    }
    let size = tree.size();
    drop(tree);
    let clean = without_outside_pictures(&source, &doc);
    drop(doc);
    let parsed = renderer.parse_svg(clean.as_bytes())?;
    drop(clean);
    drop(source);
    if small {
        let scale = SIDE as f32 / size.width().max(size.height());
        let side = |n: f32| gpui_kit::DevicePixels((n * scale).round().max(1.) as i32);
        let pixels = gpui_kit::size(side(size.width()), side(size.height()));
        return Ok(renderer.render_parsed(&parsed, gpui_kit::SvgSize::ExactSize(pixels))?);
    }
    Ok(renderer.render_parsed(&parsed, 1.)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DECODE_BYTES: u64 = 256 << 20;
    const RED: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='2' height='2'%3E%3Crect width='2' height='2' fill='red'/%3E%3C/svg%3E";

    #[test]
    fn svg_keeps_transformed_text_in_a_clip() {
        let text = br##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40">
        <clipPath id="letters"><text transform="translate(2 22)" font-size="20">Hi</text></clipPath>
        <rect width="60" height="40" clip-path="url(#letters)"/></svg>"##;
        let renderer = SvgRenderer::new(Arc::new(()));
        let expected = renderer.render_single_frame(text, 1.).unwrap();
        assert!(expected.as_bytes(0).unwrap().iter().any(|&b| b != 0));
        let image = svg_frame(&text[..], &renderer, DECODE_BYTES, false).unwrap();
        assert!(image.as_bytes(0) == expected.as_bytes(0));
    }

    #[test]
    fn svg_thumbnail_keeps_the_short_side() {
        let text = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10000" height="50"/>"#;
        let renderer = SvgRenderer::new(Arc::new(()));
        let image = svg_frame(&text[..], &renderer, DECODE_BYTES, true).unwrap();
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (96, 1));
    }

    #[test]
    fn svg_keeps_grouped_clip_text_beside_a_picture() {
        let text = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40">
        <clipPath id="letters"><text transform="translate(2 22)" font-size="20">Hi</text></clipPath>
        <image width="2" height="2" href="{RED}"/>
        <rect width="60" height="40" clip-path="url(#letters)"/></svg>"##
        );
        let renderer = SvgRenderer::new(Arc::new(()));
        let expected = renderer.render_single_frame(text.as_bytes(), 1.).unwrap();
        let image = svg_frame(text.as_bytes(), &renderer, DECODE_BYTES, false).unwrap();
        assert!(image.as_bytes(0) == expected.as_bytes(0));
    }

    #[test]
    fn svg_filters_draw_a_part_of_the_same_picture() {
        let text = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8">
        <defs><rect id="part" width="8" height="8" fill="red"/>
        <filter id="f"><feImage href="#part"/></filter></defs>
        <rect width="8" height="8" filter="url(#f)"/></svg>"##;
        let renderer = SvgRenderer::new(Arc::new(()));
        let expected = renderer.render_single_frame(text, 1.).unwrap();
        assert!(expected.as_bytes(0).unwrap()[3] != 0);
        let image = svg_frame(&text[..], &renderer, DECODE_BYTES, false).unwrap();
        assert!(image.as_bytes(0) == expected.as_bytes(0));
    }

    /// True when the SVG with these parts is drawn.
    fn drawn(inner: &str) -> bool {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{inner}</svg>"##
        );
        let renderer = SvgRenderer::new(Arc::new(()));
        svg_frame(svg.as_bytes(), &renderer, DECODE_BYTES, false).is_ok()
    }

    #[test]
    fn svg_refuses_rings_and_draws_deep_parts() {
        let mask = |id: &str, with: &str| {
            format!(r##"<mask id="{id}" {with}><rect width="9" height="9" fill="#fff"/></mask>"##)
        };
        let ring = |a: &str, b: &str, c: &str| mask("a", a) + &mask("b", b) + &mask("c", c);
        let last = r##"<rect width="9" height="9" mask="url(#a)"/>"##;
        let (b, c) = (r#"mask="url(#b)""#, r#"style="mask: url( '#c' )""#);
        assert!(drawn(&(ring(b, c, "") + last)));
        assert!(!drawn(&(ring(b, c, r#"mask="url(#a)""#) + last)));
        let style = "<style>.x, svg .far { mask: url(#a) }</style>";
        assert!(!drawn(&(ring(b, c, r#"class="far""#) + style + last)));
        assert!(drawn(&(ring(b, c, r#"class="near""#) + style + last)));

        let deep = |n: usize| "<g opacity='.9'>".repeat(n) + last + &"</g>".repeat(n);
        assert!(drawn(&(ring(b, c, "") + &deep(900))));
        assert!(!drawn(&deep(1100)));
        let chain = |n: usize| {
            let part = |i| {
                format!(
                    r##"<pattern id="p{i}" width="3" height="3"><rect width="9" height="9" fill="url(#p{})"/></pattern>"##,
                    i + 1
                )
            };
            (0..n).map(part).collect::<String>()
                + r##"<rect width="9" height="9" fill="url(#p0)"/>"##
        };
        assert!(drawn(&chain(100)));
        assert!(!drawn(&chain(600)));
        // A part that draws its own group is no ring while nothing in the group uses it.
        assert!(drawn(
            r##"<g id="g"><mask id="m"><use href="#g"/></mask><a href="#g"/></g>"##
        ));
    }

    #[test]
    fn svg_drops_only_outside_pictures_also_from_an_entity() {
        let svg = |a: &str, b: &str| {
            format!(
                r##"<!DOCTYPE svg [<!ENTITY far "/tmp/a.png"><!ENTITY img "<image href='{a}'/>">]>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="http://www.w3.org/1999/xlink">&img;&img;
<image href="{b}"/><feImage x:href='{a}'/><image href="{RED}"/><a href="/tmp/a.png" id="part"/></svg>"##
            )
        };
        let clean = |s: &str| without_outside_pictures(s, &xml(s).unwrap()).into_owned();
        assert_eq!(clean(&svg("/tmp/a.png", "&far;")), svg("data:,", "data:,"));
        let odd = [
            "data:image/png",
            "data:#,",
            "#/../a.png",
            "",
            "é.png",
            " a,b",
            "\u{a0}data:,a",
        ];
        assert!(odd.iter().all(|h| !is_data(h)));
        assert!(is_data(" DATA:image/png;base64,AA=="));
        assert_eq!(clean(&svg("data:,a", RED)), svg("data:,a", RED));
        let filter = |a: &str, b: &str| {
            format!(
                r##"<svg id="part"><image href="{b}"/><feImage href="#part"/><feImage href="{a}"/></svg>"##
            )
        };
        assert_eq!(clean(&filter("#none", "#part")), filter("data:,", "data:,"));
    }

    #[test]
    fn svg_refuses_each_way_to_write_a_ring() {
        let rings = [
            r##"<style>[id="a"]{mask:url(#b)} /* } */ #b{/* } */mask:url(#c)} #c:first-child{} #c{mask:url(#a)}</style><mask id="a"><rect width="9" height="9"/></mask><mask id="b"><rect width="9" height="9"/></mask><mask id="c"><rect width="9" height="9"/></mask><rect width="9" height="9" mask="url(#a)"/>"##,
            r##"<mask id="a"/><mask id="a" mask="url(#b)"><rect width="9" height="9"/></mask><mask id="b" mask="url(#a)"><rect width="9" height="9"/></mask><rect width="9" height="9" mask="url(#a)"/>"##,
            r##"<filter id="f"><feImage href="#s"/></filter><filter id="g"><feImage href="#t"/></filter><rect width="9" height="9" id="s" filter="url(#g)"/><rect width="9" height="9" id="t" filter="url(#f)"/>"##,
            r##"<g mask="url(#a)"><rect id="s" width="9" height="9" mask="inherit"/></g><filter id="f"><feImage href="#s"/></filter><mask id="a"><rect width="9" height="9" filter="url(#f)"/></mask>"##,
            r##"<g fill="url(#p)"><defs><pattern id="p" width="3" height="3"><rect width="9" height="9"/></pattern></defs><rect width="9" height="9"/></g>"##,
            r##"<g fill="url(#p)"><defs><pattern id="p" width="3" height="3"><use href="#s"/></pattern></defs><rect width="9" height="9"/></g><defs><rect width="9" height="9" id="s"/></defs>"##,
            r##"<mask id="x"/><mask id="a)" mask="url(#b)"><rect width="9" height="9"/></mask><mask id="b" mask="url(#c)"><rect width="9" height="9"/></mask><mask id="c" mask='url("#a)")'><rect width="9" height="9"/></mask><rect width="9" height="9" mask="url(#b)"/>"##,
            r##"<filter id="f"><feImage href=" #s"/></filter><filter id="g"><feImage href="#t "/></filter><rect width="9" height="9" id="s" filter="url (#g)"/><rect width="9" height="9" id="t" filter="url(#f)"/>"##,
        ];
        for ring in rings {
            assert!(!drawn(ring), "{ring}");
        }
        let fine = [
            r##"<g id="spin"><rect width="9" height="9"/><animateTransform href="#spin"/></g>"##,
            r##"<style>g.card rect{mask:url(#m)}</style><mask id="m"><rect width="9" height="9" fill="#fff"/></mask><g class="card"><rect width="9" height="9"/></g>"##,
            r##"<g fill="url(#p)"><defs><pattern id="p" width="3" height="3"><rect width="9" height="9" fill="red"/></pattern></defs><rect width="9" height="9"/></g>"##,
            r##"<style>path{marker-end:url(#m)}</style><marker id="m"><path d="M0 0L9 9"/></marker><path d="M0 0L9 9" stroke="red"/>"##,
            r##"<g marker-start="url(#m)"><marker id="m"><path d="M0 0L9 9"/></marker><path d="M0 0L9 9" stroke="red"/></g>"##,
        ];
        for parts in fine {
            assert!(drawn(parts), "{parts}");
        }
    }

    #[test]
    fn svg_draws_only_a_few_nested_pictures() {
        let nest = |parts: &str, times: usize| {
            (0..times).fold(parts.to_string(), |inner, _| {
                let svg = format!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{inner}</svg>"##
                );
                let data: String = svg.bytes().map(|b| format!("%{b:02X}")).collect();
                format!(r##"<image width="9" height="9" href="data:image/svg+xml,{data}"/>"##)
            })
        };
        let square = r##"<rect width="9" height="9"/>"##;
        let row = nest(square, 1).repeat(5);
        assert!(drawn(&nest(square, 2)) && drawn(&row));
        assert!(!drawn(&nest(square, 3)));
        let deep = "<g opacity='.9'>".repeat(1000) + square + &"</g>".repeat(1000);
        assert!(drawn(&nest(&deep, 2)));
    }
}
