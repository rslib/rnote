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

use gpui_kit::{DevicePixels, ImageCacheError, ParsedSvg, Size, SvgRenderer, SvgSize, size};
use resvg::usvg::{self, roxmltree};
use roxmltree::Document;

use super::previews::{Picture, SIDE, too_large};

/// The argument that starts the app as the helper.
pub const HELPER: &str = "svg-helper";
const SVG_BYTES: u64 = 16 << 20;
/// Parts nest on the stack. The app has twice as much of it as the helper.
const STACK: usize = 64 << 20;
/// Processor time, so a busy computer refuses no good picture.
const MAX_TIME: Duration = Duration::from_secs(5);
/// How long the app waits for a helper.
const MAX_WAIT: Duration = Duration::from_secs(30);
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

fn parse(source: &str, renderer: &SvgRenderer) -> Result<ParsedSvg, ImageCacheError> {
    let svg = without_outside_pictures(source, &xml(source)?);
    Ok(renderer.parse_svg(svg.as_bytes())?)
}

/// Draws `source` at each size that the app can ask for. Gives the pixels of the largest one.
fn try_sizes(source: &str, renderer: &SvgRenderer) -> Result<Size<DevicePixels>, ImageCacheError> {
    let svg = parse(source, renderer)?;
    let full = renderer.render_parsed(&svg, 1.)?.size(0);
    let side = full.width.0.max(full.height.0);
    if side >= SIDE as i32 {
        return Ok(full);
    }
    // A small picture of a tiny SVG has more pixels than the SVG itself.
    Ok(renderer
        .render_parsed(&svg, SIDE as f32 / side as f32)?
        .size(0))
}

pub(super) fn svg_frame(reader: impl Read, renderer: &SvgRenderer, small: bool) -> Picture {
    let mut source = String::new();
    reader.take(SVG_BYTES + 1).read_to_string(&mut source)?;
    if source.len() as u64 > SVG_BYTES {
        return Err(too_large());
    }
    let full = ask_helper(&source)?;
    let scale = SIDE as f32 / full.width.0.max(full.height.0) as f32;
    let side = |n: DevicePixels| DevicePixels((n.0 as f32 * scale).round().max(1.) as i32);
    let pixels = if small {
        SvgSize::ExactSize(size(side(full.width), side(full.height)))
    } else {
        SvgSize::ScaleFactor(1.)
    };
    thread::scope(|s| {
        let work = || Ok(renderer.render_parsed(&parse(&source, renderer)?, pixels)?);
        let drawn = thread::Builder::new()
            .stack_size(2 * STACK)
            .spawn_scoped(s, work)?;
        drawn.join().unwrap_or_else(|_| Err(refused()))
    })
}

fn refused() -> ImageCacheError {
    ImageCacheError::Asset("Cannot draw this SVG".into())
}

/// Draws `svg` in a helper process. Gives the pixels of its largest picture.
fn ask_helper(svg: &str) -> Result<Size<DevicePixels>, ImageCacheError> {
    let helpers = || HELPERS.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let kept = helpers().pop();
        let is_new = kept.is_none();
        let mut helper = kept.map_or_else(start_helper, Ok)?;
        let sent = helper
            .write_all(&(svg.len() as u64).to_le_bytes())
            .and_then(|()| helper.write_all(svg.as_bytes()))
            .and_then(|()| helper.read_exact(&mut [0]));
        match sent {
            // It can have ended for lack of work just before.
            Err(_) if !is_new => continue,
            sent => sent?,
        }
        let mut answer = [0; 8];
        helper.read_exact(&mut answer).map_err(|_| refused())?;
        helpers().push(helper);
        let [w0, w1, w2, w3, h0, h1, h2, h3] = answer;
        let side = |bytes| DevicePixels(i32::from_le_bytes(bytes));
        let pixels = size(side([w0, w1, w2, w3]), side([h0, h1, h2, h3]));
        return if pixels == Size::default() {
            Err(refused())
        } else {
            Ok(pixels)
        };
    }
}

fn start_helper() -> io::Result<UnixStream> {
    let (ours, theirs) = UnixStream::pair()?;
    ours.set_read_timeout(Some(MAX_WAIT))?;
    ours.set_write_timeout(Some(MAX_WAIT))?;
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

fn usage() -> libc::rusage {
    // SAFETY: zeros are a valid `rusage`, which the call fills in.
    unsafe {
        let mut usage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    }
}

/// The processor time that this process used.
fn busy() -> Duration {
    let usage = usage();
    [usage.ru_utime, usage.ru_stime]
        .iter()
        .map(|t| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000))
        .sum()
}

/// The memory that this process holds, or the most that it held.
fn memory() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let pages = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
        let held = pages.split(' ').nth(1).and_then(|n| n.parse::<u64>().ok());
        // SAFETY: `sysconf` only reads a setting.
        held.unwrap_or(0) * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64
    }
    #[cfg(not(target_os = "linux"))]
    {
        usage().ru_maxrss as u64
    }
}

/// The helper process: draws each SVG from the socket on stdin and tells its pixels.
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
    let renderer = SvgRenderer::new(Arc::new(gpui_kit::assets::Assets));
    // The fonts load here, so no SVG pays for them with its time.
    let text = r#"<svg xmlns="http://www.w3.org/2000/svg"><text>a</text></svg>"#;
    try_sizes(text, &renderer).ok();
    while let Ok(svg) = read_job(&mut socket) {
        // From here on the SVG is to blame, and the app does not try it again.
        if socket.write_all(&[1]).is_err() {
            return;
        }
        let (send, drawn) = mpsc::channel();
        let renderer = renderer.clone();
        let work = move || send.send(try_sizes(&svg, &renderer).unwrap_or_default());
        let thread = thread::Builder::new().stack_size(STACK);
        if thread.spawn(work).is_err() {
            return;
        }
        let (start, clock) = (busy(), Instant::now());
        let pixels = loop {
            match drawn.recv_timeout(Duration::from_millis(20)) {
                Ok(pixels) if memory() < MAX_MEMORY => break pixels,
                Err(mpsc::RecvTimeoutError::Disconnected) => break Size::default(),
                Err(mpsc::RecvTimeoutError::Timeout)
                    if busy().saturating_sub(start) < MAX_TIME
                        && clock.elapsed() < MAX_WAIT
                        && memory() < MAX_MEMORY => {}
                _ => quit(0),
            }
        };
        let mut answer = [0; 8];
        answer[..4].copy_from_slice(&pixels.width.0.to_le_bytes());
        answer[4..].copy_from_slice(&pixels.height.0.to_le_bytes());
        // A helper that held a lot would refuse the next SVG for it.
        if socket.write_all(&answer).is_err() || memory() > MAX_MEMORY / 2 {
            return;
        }
    }
}

fn read_job(socket: &mut UnixStream) -> io::Result<String> {
    let mut len = [0; 8];
    socket.read_exact(&mut len)?;
    let mut svg = String::new();
    socket
        .take(u64::from_le_bytes(len))
        .read_to_string(&mut svg)?;
    Ok(svg)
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

    #[test]
    fn svg_that_names_a_pipe_does_not_open_it() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("a.png");
        let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
        assert!(made.success());
        let start = Instant::now();
        assert!(drawn(&format!(
            r##"<image width="9" height="9" href="{}"/>"##,
            pipe.display()
        )));
        assert!(start.elapsed() < MAX_WAIT);
    }

    #[test]
    fn svg_with_no_size_keeps_the_shape_of_its_text() {
        let text = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="4" height="4"/><text y="9">A long line of text beside a small square</text></svg>"#;
        let renderer = SvgRenderer::new(Arc::new(()));
        let image = svg_frame(&text[..], &renderer, true).unwrap();
        assert_eq!(image.size(0).width.0, 96);
        assert!(image.size(0).height.0 < 24);
    }

    #[test]
    fn svg_that_is_slow_only_at_the_small_size_is_refused() {
        let part = r##"<feTurbulence baseFrequency=".5" numOctaves="20"/>"##;
        let picture = |parts: &str| {
            let text = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1">
        <filter id="f">{parts}</filter><rect width="1" height="1" filter="url(#f)"/></svg>"##
            );
            svg_frame(text.as_bytes(), &SvgRenderer::new(Arc::new(())), true)
        };
        assert!(picture(part).is_ok());
        let start = Instant::now();
        assert!(picture(&part.repeat(8000)).is_err());
        assert!(start.elapsed() > MAX_TIME / 2, "the time limit ended it");
    }

    #[test]
    fn svg_of_one_pixel_keeps_its_shape() {
        let text = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 .6"/>"#;
        let renderer = SvgRenderer::new(Arc::new(()));
        let image = svg_frame(&text[..], &renderer, true).unwrap();
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (96, 57));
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
