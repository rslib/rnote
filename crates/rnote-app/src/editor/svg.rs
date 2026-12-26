//! SVG pictures. A crafted SVG can make `usvg` end the process, take all memory or never
//! return. So a helper process draws each SVG first, and this one draws only what it could.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::{DevicePixels, ImageCacheError, Size, SvgRenderer, SvgSize, size};
use resvg::usvg::{self, roxmltree};
use roxmltree::Document;

use super::previews::{Picture, SIDE, too_large};

/// The argument that starts the app as the helper.
pub const HELPER: &str = "svg-helper";
const SVG_BYTES: u64 = 16 << 20;
/// Parts nest on the stack. The app has twice as much of it as the helper.
const STACK: usize = 64 << 20;
const MAX_TIME: Duration = Duration::from_secs(5);
const MAX_MEMORY: u64 = 1 << 30;
/// A helper with no work ends after this time.
const IDLE: Duration = Duration::from_secs(10);

static HELPERS: Mutex<Vec<UnixStream>> = Mutex::new(Vec::new());

/// Drops each picture file that `svg` names, since the renderer would open any path.
fn without_outside_pictures<'a>(svg: &'a str, doc: &Document) -> Cow<'a, str> {
    let ids: HashSet<&str> = doc
        .descendants()
        .filter_map(|n| n.attribute("id"))
        .collect();
    // Only a filter draws a part by its id. The renderer takes any other id for a path.
    let is_part = |tag: &str, href: &str| {
        let id = href
            .trim()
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

fn draw(source: &str, renderer: &SvgRenderer, small: Option<Size<DevicePixels>>) -> Picture {
    let svg = without_outside_pictures(source, &xml(source)?);
    let parsed = renderer.parse_svg(svg.as_bytes())?;
    let size = small.map_or(SvgSize::ScaleFactor(1.), SvgSize::ExactSize);
    Ok(renderer.render_parsed(&parsed, size)?)
}

pub(super) fn svg_frame(reader: impl Read, renderer: &SvgRenderer, small: bool) -> Picture {
    let mut source = String::new();
    reader.take(SVG_BYTES + 1).read_to_string(&mut source)?;
    if source.len() as u64 > SVG_BYTES {
        return Err(too_large());
    }
    let small = ask_helper(&source, small)?;
    thread::scope(|s| {
        let work = || draw(&source, renderer, small);
        let drawn = thread::Builder::new()
            .stack_size(2 * STACK)
            .spawn_scoped(s, work)?;
        drawn.join().unwrap_or_else(|_| Err(refused()))
    })
}

fn refused() -> ImageCacheError {
    ImageCacheError::Asset("Cannot draw this SVG".into())
}

/// Draws `svg` in a helper process. Gives the pixels of the small picture when `small`.
fn ask_helper(svg: &str, small: bool) -> Result<Option<Size<DevicePixels>>, ImageCacheError> {
    let helpers = || HELPERS.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let kept = helpers().pop();
        let is_new = kept.is_none();
        let mut helper = kept.map_or_else(start_helper, Ok)?;
        let mut answer = [0; 9];
        let sent = helper
            .write_all(&[u8::from(small)])
            .and_then(|()| helper.write_all(&(svg.len() as u64).to_le_bytes()))
            .and_then(|()| helper.write_all(svg.as_bytes()))
            .and_then(|()| helper.read_exact(&mut answer));
        match sent {
            Ok(()) => helpers().push(helper),
            // It can have ended for lack of work just before.
            Err(_) if !is_new => continue,
            Err(_) => return Err(refused()),
        }
        let [is_drawn, w0, w1, w2, w3, h0, h1, h2, h3] = answer;
        if is_drawn == 0 {
            return Err(refused());
        }
        let side = |bytes| DevicePixels(i32::from_le_bytes(bytes));
        let pixels = size(side([w0, w1, w2, w3]), side([h0, h1, h2, h3]));
        return Ok(small.then_some(pixels));
    }
}

fn start_helper() -> io::Result<UnixStream> {
    let (ours, theirs) = UnixStream::pair()?;
    ours.set_read_timeout(Some(2 * MAX_TIME))?;
    // This one still works after an update took the file away.
    #[cfg(target_os = "linux")]
    let mut command = Command::new("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    let mut command = Command::new(std::env::current_exe()?);
    #[cfg(not(test))]
    command.arg(HELPER);
    #[cfg(test)]
    command
        .args(["--exact", "editor::svg::tests::helper"])
        .env(HELPER, "");
    let mut child = command
        .current_dir("/")
        .stdin(OwnedFd::from(theirs))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || child.wait());
    Ok(ours)
}

/// Ends the helper at once, with no crash report.
extern "C" fn quit(_: libc::c_int) {
    // SAFETY: `_exit` is signal safe.
    unsafe { libc::_exit(1) }
}

/// The memory that this process holds, or the most that it held.
fn memory() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let pages = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
        let held = pages.split(' ').nth(1).and_then(|n| n.parse::<u64>().ok());
        held.unwrap_or(0) * 4096
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: zeros are a valid `rusage`, which the call fills in.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        usage.ru_maxrss as u64
    }
}

/// The helper process: reads each SVG from the socket on stdin and says if it could draw it.
pub fn run_helper() {
    // SAFETY: zeros are a valid `sigaction`, and `quit` is signal safe.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = quit as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_ONSTACK;
        for signal in [libc::SIGSEGV, libc::SIGBUS, libc::SIGABRT, libc::SIGILL] {
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
    let Ok(socket) = io::stdin().as_fd().try_clone_to_owned() else {
        return;
    };
    let mut socket = UnixStream::from(socket);
    socket.set_read_timeout(Some(IDLE)).ok();
    let renderer = SvgRenderer::new(Arc::new(()));
    while let Ok((svg, small)) = read_job(&mut socket) {
        let (send, drawn) = mpsc::channel();
        let renderer = renderer.clone();
        let work = move || send.send(try_draw(&svg, &renderer, small));
        if thread::Builder::new()
            .stack_size(STACK)
            .spawn(work)
            .is_err()
        {
            return;
        }
        let start = Instant::now();
        let pixels = loop {
            match drawn.recv_timeout(Duration::from_millis(20)) {
                Ok(pixels) => break pixels,
                Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                Err(_) if start.elapsed() > MAX_TIME || memory() > MAX_MEMORY => quit(0),
                Err(_) => (),
            }
        };
        let mut answer = [0; 9];
        if let Some(pixels) = pixels {
            answer[0] = 1;
            answer[1..5].copy_from_slice(&pixels.width.0.to_le_bytes());
            answer[5..].copy_from_slice(&pixels.height.0.to_le_bytes());
        }
        if socket.write_all(&answer).is_err() {
            return;
        }
    }
}

fn read_job(socket: &mut UnixStream) -> io::Result<(String, bool)> {
    let (mut small, mut len) = ([0], [0; 8]);
    socket.read_exact(&mut small)?;
    socket.read_exact(&mut len)?;
    let mut svg = String::new();
    socket
        .take(u64::from_le_bytes(len))
        .read_to_string(&mut svg)?;
    Ok((svg, small == [1]))
}

/// Draws `svg` as the app does. Gives the pixels of its small picture.
fn try_draw(svg: &str, renderer: &SvgRenderer, small: bool) -> Option<Size<DevicePixels>> {
    let full = usvg::Tree::from_str(svg, &usvg::Options::default())
        .ok()?
        .size();
    let scale = SIDE as f32 / full.width().max(full.height());
    let side = |n: f32| DevicePixels((n * scale).round().max(1.) as i32);
    let pixels = size(side(full.width()), side(full.height()));
    draw(svg, renderer, small.then_some(pixels)).ok()?;
    Some(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The helper process of the other tests.
    #[test]
    fn helper() {
        if std::env::var_os(HELPER).is_some() {
            run_helper();
        }
    }

    const RED: &str = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='2' height='2'%3E%3Crect width='2' height='2' fill='red'/%3E%3C/svg%3E";

    #[test]
    fn svg_keeps_transformed_text_in_a_clip() {
        let text = br##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="40">
        <clipPath id="letters"><text transform="translate(2 22)" font-size="20">Hi</text></clipPath>
        <rect width="60" height="40" clip-path="url(#letters)"/></svg>"##;
        let renderer = SvgRenderer::new(Arc::new(()));
        let expected = renderer.render_single_frame(text, 1.).unwrap();
        assert!(expected.as_bytes(0).unwrap().iter().any(|&b| b != 0));
        let image = svg_frame(&text[..], &renderer, false).unwrap();
        assert!(image.as_bytes(0) == expected.as_bytes(0));
    }

    #[test]
    fn svg_thumbnail_keeps_the_short_side() {
        let text = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10000" height="50"/>"#;
        let renderer = SvgRenderer::new(Arc::new(()));
        let image = svg_frame(&text[..], &renderer, true).unwrap();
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
        let image = svg_frame(text.as_bytes(), &renderer, false).unwrap();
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
        let image = svg_frame(&text[..], &renderer, false).unwrap();
        assert!(image.as_bytes(0) == expected.as_bytes(0));
    }

    /// True when the SVG with these parts is drawn.
    fn drawn(inner: &str) -> bool {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{inner}</svg>"##
        );
        let renderer = SvgRenderer::new(Arc::new(()));
        svg_frame(svg.as_bytes(), &renderer, false).is_ok()
    }

    #[test]
    fn svg_that_ends_its_helper_is_refused_and_the_next_one_is_drawn() {
        let square = r##"<rect width="9" height="9"/>"##;
        let mask = |id: &str, next: &str| {
            format!(r##"<mask id="{id}" mask="url(#{next})">{square}</mask>"##)
        };
        let ring = mask("a", "b") + &mask("b", "c") + &mask("c", "a");
        assert!(!drawn(
            &(ring + r##"<rect width="9" height="9" mask="url(#a)"/>"##)
        ));
        let pattern = |i, fill| {
            format!(
                r##"<pattern id="p{i}" width="3" height="3"><rect width="9" height="9" {fill}/></pattern>"##
            )
        };
        let paints = format!(r##"<g fill="url(#p0)">{}{square}</g>"##, pattern(0, ""));
        assert!(!drawn(&paints));

        let deep = |n: usize| "<g opacity='.9'>".repeat(n) + square + &"</g>".repeat(n);
        assert!(drawn(&deep(1000)));
        assert!(!drawn(&deep(1100)) && !drawn(&deep(200_000)));
        let nested = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{}</svg>"##,
            deep(1000)
        );
        let data: String = nested.bytes().map(|b| format!("%{b:02X}")).collect();
        assert!(drawn(&format!(
            r##"<image width="9" height="9" href="data:image/svg+xml,{data}"/>"##
        )));
    }

    #[test]
    fn svg_that_never_ends_is_refused() {
        let mask = |i| {
            let part = format!(r##"<rect width="9" height="9" mask="url(#m{})"/>"##, i + 1);
            format!(r##"<mask id="m{i}">{part}{part}</mask>"##)
        };
        let masks: String = (0..40).map(mask).collect();
        let last = r##"<mask id="m40"><rect width="9" height="9"/></mask><rect width="9" height="9" mask="url(#m0)"/>"##;
        assert!(!drawn(&(masks + last)));
    }

    #[test]
    fn svg_is_drawn_after_a_kept_helper_ended() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        drop(theirs);
        HELPERS.lock().unwrap().push(ours);
        assert!(drawn(""));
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
}
