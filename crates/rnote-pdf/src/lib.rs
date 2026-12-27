pub mod cache;
pub mod highlights;
pub mod tint;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::UNIX_EPOCH;

use mupdf::pdf::{PdfDocument, PdfObject};
use mupdf::text_page::{SearchHitResponse, TextBlockType};
use mupdf::{Colorspace, Device, Document, IRect, Matrix, Pixmap, Rect, TextPageFlags};

pub use cache::{DEFAULT_CACHE_BYTES, PdfCacheKey, PdfPageCache};
pub use highlights::{
    HighlightColor, HighlightKind, PdfHighlight, export_highlights_markdown, is_highlights_sidecar,
    next_highlight_id, parse_highlights, parse_highlights_strict, pdf_of_sidecar,
    select_text_in_drag, serialize_highlights, sidecar_path,
};
pub use tint::{TintMode, apply_tint};

const WORKER_COUNT: usize = 2;
const WORKER_QUEUE_CAP: usize = 64;
const WORKER_DOC_CACHE_CAP: usize = 4;
const MAX_RENDER_SIDE: u32 = 4096;
const SCALE_BUCKETS: [u16; 9] = [25, 50, 75, 100, 125, 150, 200, 250, 300];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfTarget {
    Page(usize),
    Highlight(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    pub title: String,
    pub page: Option<usize>,
    pub depth: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfMeta {
    pub page_count: usize,
    pub page_sizes: Vec<[f32; 2]>,
    pub outline: Vec<OutlineEntry>,
    pub mtime_ns: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedPage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl RenderedPage {
    pub fn byte_len(&self) -> usize {
        self.bgra.len()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextCharBox {
    pub ch: char,
    pub rect: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageText {
    pub text: String,
    pub chars: Vec<TextCharBox>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub page: usize,
    pub rects: Vec<[f32; 4]>,
    pub snippet: String,
}

pub fn is_pdf_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

pub fn parse_pdf_subpath(subpath: &str) -> Option<PdfTarget> {
    let trimmed = subpath.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix('^') {
        let id = rest.trim();
        return (!id.is_empty()).then(|| PdfTarget::Highlight(id.to_string()));
    }

    let fragment = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if let Some(rest) = fragment
        .strip_prefix("page=")
        .or_else(|| fragment.strip_prefix("p="))
    {
        let value = rest.split('&').next().unwrap_or(rest);
        let page = value.parse::<usize>().ok()?;
        return (page >= 1).then_some(PdfTarget::Page(page));
    }

    if let Some(rest) = fragment.strip_prefix("hl=") {
        let id = rest.split('&').next().unwrap_or(rest);
        return (!id.is_empty()).then(|| PdfTarget::Highlight(id.to_string()));
    }

    if fragment.starts_with("hl-") && fragment.len() > 3 {
        let id = fragment.split('&').next().unwrap_or(fragment);
        return Some(PdfTarget::Highlight(id.to_string()));
    }

    None
}

pub fn scale_bucket(scale: f32) -> u16 {
    if !scale.is_finite() {
        return 100;
    }
    let pct = (scale * 100.0).clamp(25.0, 300.0);
    let mut best = SCALE_BUCKETS[0];
    let mut best_diff = (best as f32 - pct).abs();
    for &bucket in &SCALE_BUCKETS[1..] {
        let diff = (bucket as f32 - pct).abs();
        if diff < best_diff {
            best = bucket;
            best_diff = diff;
        }
    }
    best
}

enum WorkerRequest {
    Meta {
        path: PathBuf,
        reply: mpsc::SyncSender<Result<PdfMeta, String>>,
    },
    RenderPage {
        path: PathBuf,
        page: usize,
        scale: f32,
        tint: TintMode,
        reply: mpsc::SyncSender<Result<(i64, RenderedPage), String>>,
    },
    RenderCrop {
        path: PathBuf,
        page: usize,
        norm_rect: [f32; 4],
        scale: f32,
        tint: TintMode,
        reply: mpsc::SyncSender<Result<RenderedPage, String>>,
    },
    PageText {
        path: PathBuf,
        page: usize,
        reply: mpsc::SyncSender<Result<PageText, String>>,
    },
    Search {
        path: PathBuf,
        query: String,
        max_hits: usize,
        reply: mpsc::SyncSender<Result<Vec<SearchHit>, String>>,
    },
}

struct WorkerPool {
    senders: Option<[mpsc::SyncSender<WorkerRequest>; WORKER_COUNT]>,
    next_worker: AtomicUsize,
    handles: [Option<JoinHandle<()>>; WORKER_COUNT],
}

impl WorkerPool {
    fn spawn() -> Self {
        let (tx0, rx0) = mpsc::sync_channel::<WorkerRequest>(WORKER_QUEUE_CAP);
        let (tx1, rx1) = mpsc::sync_channel::<WorkerRequest>(WORKER_QUEUE_CAP);

        let h0 = thread::Builder::new()
            .name("rnote-pdf-0".into())
            .spawn(move || worker_loop(rx0))
            .expect("failed to spawn rnote-pdf worker 0");
        let h1 = thread::Builder::new()
            .name("rnote-pdf-1".into())
            .spawn(move || worker_loop(rx1))
            .expect("failed to spawn rnote-pdf worker 1");

        Self {
            senders: Some([tx0, tx1]),
            next_worker: AtomicUsize::new(0),
            handles: [Some(h0), Some(h1)],
        }
    }

    fn send(&self, req: WorkerRequest) -> Result<(), String> {
        let senders = self
            .senders
            .as_ref()
            .ok_or_else(|| "PDF worker pool is shutting down".to_string())?;
        let idx = self.next_worker.fetch_add(1, Ordering::Relaxed) % WORKER_COUNT;
        senders[idx]
            .send(req)
            .map_err(|_| "PDF worker thread terminated unexpectedly".to_string())
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        self.senders.take();
        for handle in &mut self.handles {
            if let Some(h) = handle.take() {
                let _ = h.join();
            }
        }
    }
}

struct PdfServiceInner {
    workers: OnceLock<WorkerPool>,
    cache: Mutex<PdfPageCache>,
}

/// Thread-safe handle to the PDF rendering, text, and search service.
#[derive(Clone)]
pub struct PdfService {
    inner: Arc<PdfServiceInner>,
}

impl Default for PdfService {
    fn default() -> Self {
        Self::new()
    }
}

impl PdfService {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(PdfServiceInner {
                workers: OnceLock::new(),
                cache: Mutex::new(PdfPageCache::new(DEFAULT_CACHE_BYTES)),
            }),
        }
    }

    fn pool(&self) -> &WorkerPool {
        self.inner.workers.get_or_init(WorkerPool::spawn)
    }

    pub fn meta(&self, path: &Path) -> Result<PdfMeta, String> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.pool().send(WorkerRequest::Meta {
            path: path.to_path_buf(),
            reply: reply_tx,
        })?;
        reply_rx
            .recv()
            .map_err(|_| "PDF worker dropped reply channel".to_string())?
    }

    pub fn render_page(
        &self,
        path: &Path,
        page: usize,
        scale: f32,
        tint: TintMode,
    ) -> Result<Arc<RenderedPage>, String> {
        if page == 0 {
            return Err("page number must be >= 1".to_string());
        }
        let mtime_ns = stat_pdf(path)?;
        let bucket = scale_bucket(scale);
        let key: PdfCacheKey = (path.to_path_buf(), mtime_ns, page - 1, bucket, tint);

        if let Some(cached) = self
            .inner
            .cache
            .lock()
            .map_err(|_| "PDF cache lock poisoned".to_string())?
            .get(&key)
        {
            return Ok(cached);
        }

        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.pool().send(WorkerRequest::RenderPage {
            path: path.to_path_buf(),
            page,
            scale: bucket as f32 / 100.0,
            tint,
            reply: reply_tx,
        })?;
        let (rendered_mtime, rendered) = reply_rx
            .recv()
            .map_err(|_| "PDF worker dropped reply channel".to_string())??;

        let arc = Arc::new(rendered);
        let insert_key: PdfCacheKey = (path.to_path_buf(), rendered_mtime, page - 1, bucket, tint);
        if let Ok(mut cache) = self.inner.cache.lock() {
            cache.insert(insert_key, Arc::clone(&arc));
        }
        Ok(arc)
    }

    pub fn render_crop(
        &self,
        path: &Path,
        page: usize,
        norm_rect: [f32; 4],
        scale: f32,
        tint: TintMode,
    ) -> Result<RenderedPage, String> {
        if page == 0 {
            return Err("page number must be >= 1".to_string());
        }
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.pool().send(WorkerRequest::RenderCrop {
            path: path.to_path_buf(),
            page,
            norm_rect,
            scale,
            tint,
            reply: reply_tx,
        })?;
        reply_rx
            .recv()
            .map_err(|_| "PDF worker dropped reply channel".to_string())?
    }

    pub fn page_text(&self, path: &Path, page: usize) -> Result<PageText, String> {
        if page == 0 {
            return Err("page number must be >= 1".to_string());
        }
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.pool().send(WorkerRequest::PageText {
            path: path.to_path_buf(),
            page,
            reply: reply_tx,
        })?;
        reply_rx
            .recv()
            .map_err(|_| "PDF worker dropped reply channel".to_string())?
    }

    pub fn search(
        &self,
        path: &Path,
        query: &str,
        max_hits: usize,
    ) -> Result<Vec<SearchHit>, String> {
        if query.trim().is_empty() || max_hits == 0 {
            let _ = stat_pdf(path)?;
            return Ok(Vec::new());
        }
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.pool().send(WorkerRequest::Search {
            path: path.to_path_buf(),
            query: query.to_string(),
            max_hits,
            reply: reply_tx,
        })?;
        reply_rx
            .recv()
            .map_err(|_| "PDF worker dropped reply channel".to_string())?
    }
}

struct CachedDoc {
    path: PathBuf,
    mtime_ns: i64,
    doc: Document,
}

fn worker_loop(rx: mpsc::Receiver<WorkerRequest>) {
    let mut docs: Vec<CachedDoc> = Vec::with_capacity(WORKER_DOC_CACHE_CAP);

    while let Ok(req) = rx.recv() {
        match req {
            WorkerRequest::Meta { path, reply } => {
                let res = handle_meta(&mut docs, &path);
                let _ = reply.send(res);
            }
            WorkerRequest::RenderPage {
                path,
                page,
                scale,
                tint,
                reply,
            } => {
                let res = handle_render_page(&mut docs, &path, page, scale, tint);
                let _ = reply.send(res);
            }
            WorkerRequest::RenderCrop {
                path,
                page,
                norm_rect,
                scale,
                tint,
                reply,
            } => {
                let res = handle_render_crop(&mut docs, &path, page, norm_rect, scale, tint);
                let _ = reply.send(res);
            }
            WorkerRequest::PageText { path, page, reply } => {
                let res = handle_page_text(&mut docs, &path, page);
                let _ = reply.send(res);
            }
            WorkerRequest::Search {
                path,
                query,
                max_hits,
                reply,
            } => {
                let res = handle_search(&mut docs, &path, &query, max_hits);
                let _ = reply.send(res);
            }
        }
    }
}

fn stat_pdf(path: &Path) -> Result<i64, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot access {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    if meta.len() == 0 {
        return Err(format!("PDF file {} is empty", path.display()));
    }
    let mtime = meta
        .modified()
        .map_err(|e| format!("cannot read mtime for {}: {e}", path.display()))?;
    let mtime_ns = match mtime.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos().min(i64::MAX as u128) as i64,
        Err(e) => -(e.duration().as_nanos().min(i64::MAX as u128) as i64),
    };
    Ok(mtime_ns)
}

fn get_or_open_doc<'a>(
    docs: &'a mut Vec<CachedDoc>,
    path: &Path,
) -> Result<(i64, &'a Document), String> {
    let mtime_ns = stat_pdf(path)?;

    if let Some(pos) = docs.iter().position(|d| d.path == path) {
        if docs[pos].mtime_ns == mtime_ns {
            let entry = docs.remove(pos);
            docs.push(entry);
            let last = docs.last().expect("just pushed");
            return Ok((mtime_ns, &last.doc));
        }
        docs.remove(pos);
    }

    let doc =
        Document::open(path).map_err(|e| format!("failed to open PDF {}: {e}", path.display()))?;
    if !doc.is_pdf() {
        return Err(format!("{} is not a valid PDF document", path.display()));
    }
    if doc
        .needs_password()
        .map_err(|e| format!("failed to inspect PDF encryption {}: {e}", path.display()))?
    {
        return Err(format!("PDF {} requires a password", path.display()));
    }
    let count = doc
        .page_count()
        .map_err(|e| format!("failed to count PDF pages {}: {e}", path.display()))?;
    if count <= 0 {
        return Err(format!("PDF {} has no pages", path.display()));
    }

    if docs.len() >= WORKER_DOC_CACHE_CAP {
        docs.remove(0);
    }
    docs.push(CachedDoc {
        path: path.to_path_buf(),
        mtime_ns,
        doc,
    });
    let last = docs.last().expect("just pushed");
    Ok((mtime_ns, &last.doc))
}

fn open_pdf_bytes(bytes: &[u8]) -> Result<Document, String> {
    if bytes.is_empty() {
        return Err("PDF is empty".to_string());
    }
    let doc = Document::from_bytes(bytes, "application/pdf")
        .map_err(|e| format!("failed to open PDF from bytes: {e}"))?;
    if !doc.is_pdf() {
        return Err("file is not a valid PDF".to_string());
    }
    if doc.needs_password().unwrap_or(false) {
        return Err("PDF requires a password".to_string());
    }
    let count = doc
        .page_count()
        .map_err(|e| format!("failed to count PDF pages: {e}"))?;
    if count <= 0 {
        return Err("PDF has no pages".to_string());
    }
    Ok(doc)
}

/// Extracts plain text for each non-empty page of an in-memory PDF, stopping early
/// if `stop` is set. Opens the document directly from `bytes` so callers avoid path
/// races and drop all MuPDF state as soon as this returns.
pub fn extract_pages_from_bytes(
    bytes: &[u8],
    max_pages: usize,
    max_page_bytes: usize,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<(Vec<(usize, String)>, bool), String> {
    let doc = open_pdf_bytes(bytes)?;
    let count = doc
        .page_count()
        .map_err(|e| format!("failed to count PDF pages: {e}"))?;
    let page_limit = (count as usize).min(max_pages);
    let mut pages = Vec::new();
    let mut had_error = false;
    for page_num in 1..=page_limit {
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return Err("stopped".to_string());
        }
        match doc
            .load_page((page_num - 1) as i32)
            .and_then(|p| p.to_text_page(TextPageFlags::empty()))
        {
            Ok(tp) => {
                let mut text = String::new();
                for block in tp.blocks() {
                    if block.r#type() != TextBlockType::Text {
                        continue;
                    }
                    let mut wrote_block = false;
                    for line in block.lines() {
                        let mut wrote_line = false;
                        for tc in line.chars() {
                            if let Some(ch) = tc.char() {
                                text.push(ch);
                                wrote_line = true;
                            }
                        }
                        if wrote_line {
                            text.push('\n');
                            wrote_block = true;
                        }
                    }
                    if wrote_block && !text.ends_with("\n\n") {
                        text.push('\n');
                    }
                    if text.len() >= max_page_bytes {
                        break;
                    }
                }
                if text.trim().is_empty() {
                    continue;
                }
                if text.len() > max_page_bytes {
                    text.truncate(text.floor_char_boundary(max_page_bytes));
                }
                pages.push((page_num, text));
            }
            Err(_) => had_error = true,
        }
    }
    Ok((pages, had_error))
}

fn load_page_1based(doc: &Document, page: usize) -> Result<mupdf::Page, String> {
    if page == 0 {
        return Err("page number must be >= 1".to_string());
    }
    let count = doc
        .page_count()
        .map_err(|e| format!("failed to get page count: {e}"))?;
    let page_idx =
        i32::try_from(page - 1).map_err(|_| format!("page index out of range: {page}"))?;
    if page_idx >= count {
        return Err(format!("page {page} out of range (1..={count})"));
    }
    doc.load_page(page_idx)
        .map_err(|e| format!("failed to load page {page}: {e}"))
}

// MuPDF stops at a legacy Dests dictionary even when the key is only in Names.
fn tree_place(doc: &PdfDocument, name: &[u8]) -> Option<PdfObject> {
    let root = doc.catalog().ok()?;
    root.get_dict("Dests").ok()??;
    let mut node = root.get_dict("Names").ok()??.get_dict("Dests").ok()??;
    for _ in 0..64 {
        if let Some(names) = node.get_dict("Names").ok()? {
            for i in (0..i32::try_from(names.len().ok()?).ok()?).step_by(2) {
                if names.get_array(i).ok()??.as_string().ok()?.as_bytes() == name {
                    return names.get_array(i + 1).ok()?;
                }
            }
            return None;
        }
        let kids = node.get_dict("Kids").ok()??;
        node = kids.array_iter().ok()?.find_map(|kid| {
            let kid = kid.ok()?;
            let bounds = kid.get_dict("Limits").ok()??;
            let first = bounds.get_array(0).ok()??.as_string().ok()?;
            let last = bounds.get_array(1).ok()??.as_string().ok()?;
            (first.as_bytes() <= name && name <= last.as_bytes()).then_some(kid)
        })?;
    }
    None
}

fn outline_page(doc: &PdfDocument, item: &PdfObject) -> Option<usize> {
    let dest = item.get_dict("Dest").ok()?.or_else(|| {
        let action = item.get_dict("A").ok()??;
        if action.get_dict("S").ok()??.as_name().ok()? != b"GoTo" {
            return None;
        }
        action.get_dict("D").ok()?
    })?;
    // MuPDF converts URI targets to text, which changes raw names in a Dests dictionary.
    let dest = if dest.is_name().ok()?
        && let Some(places) = doc.catalog().ok()?.get_dict("Dests").ok()?
        && let Some(place) = places.get_dict(dest.try_clone().ok()?).ok()?
    {
        place
    } else {
        dest
    };
    let dest = if dest.is_name().ok()? || dest.is_string().ok()? {
        let name = if dest.is_name().ok()? {
            dest.as_name().ok()?
        } else {
            dest.as_string().ok()?.into_bytes()
        };
        let mut escaped = String::new();
        for &byte in &name {
            if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                escaped.push(char::from(byte));
            } else {
                use std::fmt::Write as _;
                write!(escaped, "%{byte:02X}").ok()?;
            }
        }
        if let Some(link) = doc
            .resolve_link(&format!("#nameddest={escaped}"))
            .ok()
            .flatten()
        {
            return usize::try_from(link.loc.page_number).ok()?.checked_add(1);
        }
        tree_place(doc, &name)?
    } else {
        dest
    };
    let dest = if dest.is_dict().ok()? {
        dest.get_dict("D").ok()??
    } else {
        dest
    };
    let page = dest.get_array(0).ok()??;
    let page = if page.is_int().ok()? {
        page.as_int().ok()?
    } else {
        doc.lookup_page_number(&page).ok()?
    };
    usize::try_from(page).ok()?.checked_add(1)
}

fn read_outline(doc: &Document, page_count: usize) -> Vec<OutlineEntry> {
    const MAX_LEVELS: usize = 64;
    const MAX_ENTRIES: usize = 20_000;
    let mut out = Vec::new();
    let Ok(pdf) = PdfDocument::try_from(doc.clone()) else {
        return out;
    };
    let mut first = pdf.trailer().ok();
    for key in ["Root", "Outlines", "First"] {
        first = first.and_then(|obj| obj.get_dict(key).ok().flatten());
    }
    let mut pending = Vec::new();
    if let Some(first) = first {
        pending.push((first, 0));
    }
    let mut seen = std::collections::HashSet::new();
    while let Some((item, depth)) = pending.pop() {
        if !item.is_dict().unwrap_or(false) {
            continue;
        }
        if let Ok(id) = item.as_indirect()
            && id > 0
            && !seen.insert(id)
        {
            continue;
        }
        let title = item
            .get_dict("Title")
            .ok()
            .flatten()
            .and_then(|obj| obj.as_string().ok())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Untitled".into());
        let page = outline_page(&pdf, &item).filter(|&n| n <= page_count);
        out.push(OutlineEntry { title, page, depth });
        if out.len() == MAX_ENTRIES {
            break;
        }
        if let Ok(Some(next)) = item.get_dict("Next") {
            pending.push((next, depth));
        }
        if depth + 1 < MAX_LEVELS
            && let Ok(Some(child)) = item.get_dict("First")
        {
            pending.push((child, depth + 1));
        }
    }
    out
}

fn meta_of_doc(doc: &Document, mtime_ns: i64) -> Result<PdfMeta, String> {
    let count = doc
        .page_count()
        .map_err(|e| format!("failed to get page count: {e}"))?;
    if count <= 0 {
        return Err("PDF has no pages".to_string());
    }
    let count = count as usize;

    let mut page_sizes = Vec::with_capacity(count);
    for idx in 0..count {
        let page = doc
            .load_page(idx as i32)
            .map_err(|e| format!("failed to load page {}: {e}", idx + 1))?;
        let bounds = page
            .bounds()
            .map_err(|e| format!("failed to bound page {}: {e}", idx + 1))?;
        page_sizes.push([bounds.width().max(0.0), bounds.height().max(0.0)]);
    }

    let outline = read_outline(doc, count);

    Ok(PdfMeta {
        page_count: count,
        page_sizes,
        outline,
        mtime_ns,
    })
}

/// Reads PDF page count, sizes and outline directly from in-memory bytes.
pub fn meta_from_bytes(bytes: &[u8]) -> Result<PdfMeta, String> {
    let doc = open_pdf_bytes(bytes)?;
    meta_of_doc(&doc, 0)
}

/// Reads plain text for 1-based inclusive page range `from_page..=to_page` from
/// in-memory PDF bytes, capping each page at `max_page_bytes`.
pub fn read_pages_from_bytes(
    bytes: &[u8],
    from_page: usize,
    to_page: usize,
    max_page_bytes: usize,
) -> Result<(usize, Vec<(usize, String)>), String> {
    if from_page == 0 || to_page < from_page {
        return Err("from_page must be >= 1 and to_page must be >= from_page".to_string());
    }
    let doc = open_pdf_bytes(bytes)?;
    let count = doc
        .page_count()
        .map_err(|e| format!("failed to count PDF pages: {e}"))?;
    let page_count = count as usize;
    if to_page > page_count {
        return Err(format!(
            "page range {from_page}..={to_page} out of bounds (1..={page_count})"
        ));
    }
    let mut pages = Vec::with_capacity(to_page - from_page + 1);
    for page_num in from_page..=to_page {
        let pdf_page = load_page_1based(&doc, page_num)?;
        let text_page = pdf_page
            .to_text_page(TextPageFlags::empty())
            .map_err(|e| format!("failed to extract text on page {page_num}: {e}"))?;
        let mut text = String::new();
        for block in text_page.blocks() {
            if block.r#type() != TextBlockType::Text {
                continue;
            }
            let mut wrote_block = false;
            for line in block.lines() {
                let mut wrote_line = false;
                for tc in line.chars() {
                    if let Some(ch) = tc.char() {
                        text.push(ch);
                        wrote_line = true;
                    }
                }
                if wrote_line {
                    text.push('\n');
                    wrote_block = true;
                }
            }
            if wrote_block && !text.ends_with("\n\n") {
                text.push('\n');
            }
            if text.len() >= max_page_bytes {
                break;
            }
        }
        if text.len() > max_page_bytes {
            text.truncate(text.floor_char_boundary(max_page_bytes));
        }
        pages.push((page_num, text));
    }
    Ok((page_count, pages))
}

/// Searches in-memory PDF bytes for `query`, returning at most `max_hits` matches.
pub fn search_from_bytes(
    bytes: &[u8],
    query: &str,
    max_hits: usize,
) -> Result<Vec<SearchHit>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() || max_hits == 0 {
        return Ok(Vec::new());
    }
    let doc = open_pdf_bytes(bytes)?;
    search_doc(&doc, trimmed, max_hits)
}

fn handle_meta(docs: &mut Vec<CachedDoc>, path: &Path) -> Result<PdfMeta, String> {
    let (mtime_ns, doc) = get_or_open_doc(docs, path)?;
    meta_of_doc(doc, mtime_ns)
}

fn render_region(
    pdf_page: &mupdf::Page,
    region: Rect,
    requested_scale: f32,
    tint: TintMode,
) -> Result<RenderedPage, String> {
    if !region.is_valid() || region.is_empty() {
        return Err("PDF render region is empty".to_string());
    }
    let scale = if requested_scale.is_finite() && requested_scale > 0.0 {
        requested_scale
    } else {
        1.0
    };
    let raw_w = region.width() * scale;
    let raw_h = region.height() * scale;
    let max_dim = raw_w.max(raw_h);
    let effective_scale = if max_dim > MAX_RENDER_SIDE as f32 {
        scale * (MAX_RENDER_SIDE as f32 / max_dim)
    } else {
        scale
    };

    let ctm = Matrix::new_scale(effective_scale, effective_scale);
    let mut bbox: IRect = region.transform(&ctm).round();
    if bbox.x1 <= bbox.x0 {
        bbox.x1 = bbox.x0 + 1;
    }
    if bbox.y1 <= bbox.y0 {
        bbox.y1 = bbox.y0 + 1;
    }
    if bbox.width() > MAX_RENDER_SIDE as i32 {
        bbox.x1 = bbox.x0 + MAX_RENDER_SIDE as i32;
    }
    if bbox.height() > MAX_RENDER_SIDE as i32 {
        bbox.y1 = bbox.y0 + MAX_RENDER_SIDE as i32;
    }

    let mut pixmap = Pixmap::new_with_rect(&Colorspace::device_bgr(), bbox, true)
        .map_err(|e| format!("failed to allocate pixmap: {e}"))?;
    pixmap
        .clear_with(255)
        .map_err(|e| format!("failed to clear pixmap: {e}"))?;

    {
        let device = Device::from_pixmap_with_clip(&pixmap, bbox)
            .map_err(|e| format!("failed to create draw device: {e}"))?;
        pdf_page
            .run(&device, &ctm)
            .map_err(|e| format!("failed to render PDF page: {e}"))?;
    }

    let width = pixmap.width();
    let height = pixmap.height();
    let row_bytes = (width as usize) * 4;
    let stride = pixmap.stride();
    let samples = pixmap.samples();

    let mut bgra = if stride == row_bytes as isize {
        samples.to_vec()
    } else {
        let mut buf = Vec::with_capacity(row_bytes * height as usize);
        let stride_u = usize::try_from(stride).map_err(|_| "invalid negative pixmap stride")?;
        for row in 0..height as usize {
            let start = row * stride_u;
            buf.extend_from_slice(&samples[start..start + row_bytes]);
        }
        buf
    };

    apply_tint(&mut bgra, tint);
    Ok(RenderedPage {
        width,
        height,
        bgra,
    })
}

/// Draws one page, from 1, of a PDF that is in memory.
pub fn render_from_bytes(
    bytes: &[u8],
    page: usize,
    scale: f32,
    tint: TintMode,
) -> Result<RenderedPage, String> {
    let doc = open_pdf_bytes(bytes)?;
    let pdf_page = load_page_1based(&doc, page)?;
    let bounds = pdf_page
        .bounds()
        .map_err(|e| format!("failed to bound page {page}: {e}"))?;
    render_region(&pdf_page, bounds, scale, tint)
}

/// Turns pages of a PDF that is in memory, from 1, a quarter to the right.
pub fn turn_pages(bytes: &[u8], pages: &[usize]) -> Result<Vec<u8>, String> {
    let turn = || -> Result<Vec<u8>, mupdf::Error> {
        let doc = PdfDocument::from_bytes(bytes)?;
        for &page in pages {
            // No document has the page -1.
            let page = i32::try_from(page).unwrap_or(i32::MAX) - 1;
            doc.load_pdf_page(page)?.set_rotation(90)?;
        }
        let mut out = Vec::with_capacity(bytes.len());
        doc.write_to(&mut out)?;
        Ok(out)
    };
    turn().map_err(|e| format!("failed to turn a page: {e}"))
}

fn handle_render_page(
    docs: &mut Vec<CachedDoc>,
    path: &Path,
    page: usize,
    scale: f32,
    tint: TintMode,
) -> Result<(i64, RenderedPage), String> {
    let (mtime_ns, doc) = get_or_open_doc(docs, path)?;
    let pdf_page = load_page_1based(doc, page)?;
    let bounds = pdf_page
        .bounds()
        .map_err(|e| format!("failed to bound page {page}: {e}"))?;
    let rendered = render_region(&pdf_page, bounds, scale, tint)?;
    Ok((mtime_ns, rendered))
}

fn handle_render_crop(
    docs: &mut Vec<CachedDoc>,
    path: &Path,
    page: usize,
    norm_rect: [f32; 4],
    scale: f32,
    tint: TintMode,
) -> Result<RenderedPage, String> {
    if norm_rect.iter().any(|v| !v.is_finite()) || norm_rect[2] <= 0.0 || norm_rect[3] <= 0.0 {
        return Err("crop rectangle must be finite with positive width and height".to_string());
    }
    let x0 = norm_rect[0].clamp(0.0, 1.0);
    let y0 = norm_rect[1].clamp(0.0, 1.0);
    let x1 = (norm_rect[0] + norm_rect[2]).clamp(0.0, 1.0);
    let y1 = (norm_rect[1] + norm_rect[3]).clamp(0.0, 1.0);
    if x1 <= x0 || y1 <= y0 {
        return Err("crop rectangle is empty after clamping".to_string());
    }

    let (_, doc) = get_or_open_doc(docs, path)?;
    let pdf_page = load_page_1based(doc, page)?;
    let bounds = pdf_page
        .bounds()
        .map_err(|e| format!("failed to bound page {page}: {e}"))?;
    if !bounds.is_valid() || bounds.is_empty() {
        return Err(format!("page {page} has empty bounds"));
    }

    let crop = Rect::new(
        bounds.x0 + x0 * bounds.width(),
        bounds.y0 + y0 * bounds.height(),
        bounds.x0 + x1 * bounds.width(),
        bounds.y0 + y1 * bounds.height(),
    );
    render_region(&pdf_page, crop, scale, tint)
}

fn normalize_rect(rect: Rect, bounds: Rect) -> [f32; 4] {
    let pw = bounds.width().max(1e-6);
    let ph = bounds.height().max(1e-6);
    let x0 = ((rect.x0 - bounds.x0) / pw).clamp(0.0, 1.0);
    let y0 = ((rect.y0 - bounds.y0) / ph).clamp(0.0, 1.0);
    let x1 = ((rect.x1 - bounds.x0) / pw).clamp(0.0, 1.0);
    let y1 = ((rect.y1 - bounds.y0) / ph).clamp(0.0, 1.0);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

fn extract_text_and_chars(
    text_page: &mupdf::TextPage,
    bounds: Rect,
) -> (String, Vec<TextCharBox>, Vec<Rect>) {
    let mut text = String::new();
    let mut chars = Vec::new();
    let mut raw_rects = Vec::new();

    for block in text_page.blocks() {
        if block.r#type() != TextBlockType::Text {
            continue;
        }
        let mut wrote_block = false;
        for line in block.lines() {
            let mut wrote_line = false;
            for tc in line.chars() {
                let Some(ch) = tc.char() else {
                    continue;
                };
                let raw_rect = Rect::from(tc.quad());
                text.push(ch);
                chars.push(TextCharBox {
                    ch,
                    rect: normalize_rect(raw_rect, bounds),
                });
                raw_rects.push(raw_rect);
                wrote_line = true;
            }
            if wrote_line {
                text.push('\n');
                wrote_block = true;
            }
        }
        if wrote_block && !text.ends_with("\n\n") {
            text.push('\n');
        }
    }

    (text, chars, raw_rects)
}

fn handle_page_text(
    docs: &mut Vec<CachedDoc>,
    path: &Path,
    page: usize,
) -> Result<PageText, String> {
    let (_, doc) = get_or_open_doc(docs, path)?;
    let pdf_page = load_page_1based(doc, page)?;
    let bounds = pdf_page
        .bounds()
        .map_err(|e| format!("failed to bound page {page}: {e}"))?;
    let text_page = pdf_page
        .to_text_page(TextPageFlags::empty())
        .map_err(|e| format!("failed to extract text on page {page}: {e}"))?;
    let (text, chars, _) = extract_text_and_chars(&text_page, bounds);
    Ok(PageText { text, chars })
}

fn build_snippet(
    chars: &[TextCharBox],
    raw_rects: &[Rect],
    first_hit: Rect,
    fallback: &str,
) -> String {
    if chars.is_empty() {
        return fallback.to_string();
    }
    let hit_cx = (first_hit.x0 + first_hit.x1) * 0.5;
    let hit_cy = (first_hit.y0 + first_hit.y1) * 0.5;

    let mut best_idx = None;
    let mut best_dist = f32::INFINITY;
    for (i, r) in raw_rects.iter().enumerate() {
        if !first_hit.intersect(r).is_empty() {
            best_idx = Some(i);
            break;
        }
        let cx = (r.x0 + r.x1) * 0.5;
        let cy = (r.y0 + r.y1) * 0.5;
        let d = (cx - hit_cx).powi(2) + (cy - hit_cy).powi(2);
        if d < best_dist {
            best_dist = d;
            best_idx = Some(i);
        }
    }

    let Some(idx) = best_idx else {
        return fallback.to_string();
    };
    let start = idx.saturating_sub(28);
    let end = (idx + 52).min(chars.len());
    let raw: String = chars[start..end].iter().map(|c| c.ch).collect();
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        fallback.to_string()
    } else {
        collapsed
    }
}

fn search_doc(doc: &Document, query: &str, max_hits: usize) -> Result<Vec<SearchHit>, String> {
    let count = doc
        .page_count()
        .map_err(|e| format!("failed to get page count: {e}"))? as usize;

    let mut results = Vec::new();
    for page_idx in 0..count {
        if results.len() >= max_hits {
            break;
        }
        let pdf_page = doc
            .load_page(page_idx as i32)
            .map_err(|e| format!("failed to load page {}: {e}", page_idx + 1))?;
        let bounds = pdf_page
            .bounds()
            .map_err(|e| format!("failed to bound page {}: {e}", page_idx + 1))?;
        let text_page = pdf_page
            .to_text_page(TextPageFlags::DEHYPHENATE)
            .map_err(|e| format!("failed to build text page {}: {e}", page_idx + 1))?;

        let remaining = max_hits - results.len();
        let mut page_quads: Vec<Vec<mupdf::Quad>> = Vec::new();
        text_page
            .search_cb(query, &mut page_quads, |acc, quads| {
                acc.push(quads.to_vec());
                if acc.len() >= remaining {
                    SearchHitResponse::AbortSearch
                } else {
                    SearchHitResponse::ContinueSearch
                }
            })
            .map_err(|e| format!("failed to search page {}: {e}", page_idx + 1))?;

        if page_quads.is_empty() {
            continue;
        }

        let (_, chars, raw_rects) = extract_text_and_chars(&text_page, bounds);
        for quads in page_quads {
            let first_rect = quads
                .first()
                .map(|q| Rect::from(q.clone()))
                .unwrap_or_default();
            let rects: Vec<[f32; 4]> = quads
                .into_iter()
                .map(|q| normalize_rect(Rect::from(q), bounds))
                .collect();
            let snippet = build_snippet(&chars, &raw_rects, first_rect, query);
            results.push(SearchHit {
                page: page_idx + 1,
                rects,
                snippet,
            });
        }
    }

    Ok(results)
}

fn handle_search(
    docs: &mut Vec<CachedDoc>,
    path: &Path,
    query: &str,
    max_hits: usize,
) -> Result<Vec<SearchHit>, String> {
    let (_, doc) = get_or_open_doc(docs, path)?;
    search_doc(doc, query, max_hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    struct TestPageSpec<'a> {
        text: &'a str,
        rotate: Option<i32>,
    }

    fn build_test_pdf(pages: &[TestPageSpec<'_>]) -> Vec<u8> {
        build_pdf_with_outline(pages, &[])
    }

    #[test]
    fn a_pdf_in_memory_is_drawn() {
        let page = |text| TestPageSpec { text, rotate: None };
        let pdf = build_pdf_with_outline(&[page("a"), page("b")], &[]);
        let drawn = |page| render_from_bytes(&pdf, page, 2.0, TintMode::Paper);
        let one = drawn(1).unwrap();
        assert!(one.bgra.chunks(4).any(|px| px[0] < 128), "it has text");
        assert_ne!(one.bgra, drawn(2).unwrap().bgra);
        assert!(drawn(3).is_err());
    }

    #[test]
    fn a_page_in_memory_turns_to_the_right() {
        let page = |text| TestPageSpec { text, rotate: None };
        let pdf = build_test_pdf(&[page("a"), page("b")]);
        let turned = turn_pages(&pdf, &[2]).unwrap();
        let drawn = |pdf: &[u8], page| render_from_bytes(pdf, page, 1.0, TintMode::Paper).unwrap();
        assert_eq!(drawn(&turned, 1), drawn(&pdf, 1));
        let (old, new) = (drawn(&pdf, 2), drawn(&turned, 2));
        assert_eq!((new.width, new.height), (old.height, old.width));
        let is_dark =
            |p: &RenderedPage, x: u32, y: u32| p.bgra[((y * p.width + x) * 4) as usize] < 128;
        let dark = (0..old.height).flat_map(|y| (0..old.width).map(move |x| (x, y)));
        let (x, y) = dark
            .into_iter()
            .find(|&(x, y)| is_dark(&old, x, y))
            .unwrap();
        assert!(is_dark(&new, old.height - 1 - y, x));
        assert!(turn_pages(&pdf, &[0]).is_err() && turn_pages(&pdf, &[3]).is_err());
    }

    #[test]
    fn outline_keeps_a_page_when_the_title_is_missing() {
        let pdf = build_pdf_with_outline(
            &[TestPageSpec {
                text: "a",
                rotate: None,
            }],
            &[
                "/Dest [4 0 R /Fit] /Next 8 0 R".into(),
                "/Title (Second) /A << /S /GoTo /D [4 0 R /Fit] >>".into(),
            ],
        );
        let entries = meta_from_bytes(&pdf).unwrap().outline;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].page, Some(1));
        assert_eq!(entries[0].title, "Untitled");
        assert_eq!(entries[1].title, "Second");
        assert_eq!(entries[1].page, Some(1));
    }

    #[test]
    fn outline_keeps_the_first_64_levels_and_later_siblings() {
        let mut items: Vec<_> = (7..=72)
            .map(|id| format!("/Title (Item) /First {} 0 R", id + 1))
            .collect();
        items[0].push_str(" /Next 74 0 R");
        items.push("/Title (Last child)".into());
        items.push("/Title (Sibling)".into());
        let pdf = build_pdf_with_outline(
            &[TestPageSpec {
                text: "a",
                rotate: None,
            }],
            &items,
        );
        let entries = meta_from_bytes(&pdf).unwrap().outline;
        assert_eq!(entries.len(), 65);
        assert_eq!(entries[63].depth, 63);
        assert_eq!(entries[64].title, "Sibling");
        assert_eq!(entries[64].depth, 0);
    }

    #[test]
    fn outline_skips_non_dictionary_entries_and_reads_utf16() {
        let pdf = build_pdf_with_outline(
            &[TestPageSpec {
                text: "a",
                rotate: None,
            }],
            &["/Title <FEFF004100DF> /First 42 /Next null".into()],
        );
        let entries = meta_from_bytes(&pdf).unwrap().outline;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "A\u{df}");
    }

    #[test]
    fn outline_resolves_named_places_as_bytes_not_query_parameters() {
        let pdf = build_pdf_with_outline(
            &[TestPageSpec {
                text: "a",
                rotate: None,
            }],
            &[
                "/Title (Place) /Dest (named) /Next 8 0 R".into(),
                "/Title (Place) /Dest (page=2) /Next 9 0 R".into(),
                "/Title (Place) /Dest /raw#FF /Next 10 0 R".into(),
                "/Title (Tree) /Dest /tree".into(),
            ],
        );
        let entries = meta_from_bytes(&pdf).unwrap().outline;
        assert_eq!(
            entries.iter().map(|e| e.page).collect::<Vec<_>>(),
            [Some(1); 4]
        );
    }

    #[test]
    fn outline_stops_at_20000_entries() {
        let mut items: Vec<_> = (7..20007)
            .map(|id| format!("/Title (Item) /Next {} 0 R", id + 1))
            .collect();
        items.push("/Title (Last)".into());
        let pdf = build_pdf_with_outline(
            &[TestPageSpec {
                text: "a",
                rotate: None,
            }],
            &items,
        );
        assert_eq!(meta_from_bytes(&pdf).unwrap().outline.len(), 20000);
    }

    fn build_pdf_with_outline(pages: &[TestPageSpec<'_>], items: &[String]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"%PDF-1.4\n");

        let mut offsets = vec![0usize];
        let mut push_obj = |id: usize, body: &str| {
            offsets.resize(offsets.len().max(id + 1), 0);
            offsets[id] = out.len();
            let s = format!("{id} 0 obj\n{body}\nendobj\n");
            out.extend_from_slice(s.as_bytes());
        };

        let page_count = pages.len();
        let mut kids = String::new();
        for i in 0..page_count {
            let page_id = 4 + i * 2;
            if i > 0 {
                kids.push(' ');
            }
            kids.push_str(&format!("{page_id} 0 R"));
        }

        if items.is_empty() {
            push_obj(1, "<< /Type /Catalog /Pages 2 0 R >>");
        } else {
            assert_eq!(page_count, 1);
            push_obj(
                1,
                "<< /Type /Catalog /Pages 2 0 R /Outlines 6 0 R /Dests << /named [4 0 R /Fit] /page#3D2 [4 0 R /Fit] /raw#FF [4 0 R /Fit] >> /Names << /Dests << /Names [(tree) [4 0 R /Fit]] >> >> >>",
            );
            push_obj(6, "<< /Type /Outlines /First 7 0 R >>");
            for (index, item) in items.iter().enumerate() {
                push_obj(7 + index, &format!("<< {item} >>"));
            }
        }
        push_obj(
            2,
            &format!("<< /Type /Pages /Kids [{kids}] /Count {page_count} >>"),
        );
        push_obj(3, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");

        for (i, spec) in pages.iter().enumerate() {
            let page_id = 4 + i * 2;
            let content_id = page_id + 1;
            let escaped = spec
                .text
                .replace('\\', "\\\\")
                .replace('(', "\\(")
                .replace(')', "\\)");
            let stream = format!("BT /F1 18 Tf 72 700 Td ({escaped}) Tj ET");
            let rot = spec
                .rotate
                .map(|r| format!(" /Rotate {r}"))
                .unwrap_or_default();
            push_obj(
                page_id,
                &format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792]{rot} \
                     /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>"
                ),
            );
            push_obj(
                content_id,
                &format!(
                    "<< /Length {} >>\nstream\n{stream}\nendstream",
                    stream.len()
                ),
            );
        }

        let xref_offset = out.len();
        let total_objs = offsets.len();
        out.extend_from_slice(format!("xref\n0 {total_objs}\n").as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for off in offsets.iter().skip(1) {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {total_objs} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n"
            )
            .as_bytes(),
        );
        out
    }

    fn write_sample_pdf(rotated_second_page: bool) -> NamedTempFile {
        let pages = vec![
            TestPageSpec {
                text: "Hello rnote PDF",
                rotate: None,
            },
            TestPageSpec {
                text: "Second Page with rnote",
                rotate: rotated_second_page.then_some(90),
            },
        ];
        let bytes = build_test_pdf(&pages);
        let mut f = NamedTempFile::new().unwrap();
        f.write_all(&bytes).unwrap();
        f.flush().unwrap();
        f
    }

    #[test]
    fn path_and_subpath_helpers() {
        assert!(is_pdf_path("paper.pdf"));
        assert!(is_pdf_path("/tmp/PAPER.PDF"));
        assert!(!is_pdf_path("paper.md"));
        assert!(!is_pdf_path(".pdf"));

        assert_eq!(parse_pdf_subpath("#page=3"), Some(PdfTarget::Page(3)));
        assert_eq!(parse_pdf_subpath("page=3"), Some(PdfTarget::Page(3)));
        assert_eq!(parse_pdf_subpath("#p=3"), Some(PdfTarget::Page(3)));
        assert_eq!(parse_pdf_subpath("#page=0"), None);
        assert_eq!(parse_pdf_subpath("#p=0"), None);
        assert_eq!(parse_pdf_subpath("#page=abc"), None);
        assert_eq!(
            parse_pdf_subpath("#hl-1"),
            Some(PdfTarget::Highlight("hl-1".into()))
        );
        assert_eq!(
            parse_pdf_subpath("^hl-1"),
            Some(PdfTarget::Highlight("hl-1".into()))
        );
        assert_eq!(
            parse_pdf_subpath("#hl=hl-1"),
            Some(PdfTarget::Highlight("hl-1".into()))
        );
        assert_eq!(parse_pdf_subpath("#hl="), None);
        assert_eq!(parse_pdf_subpath("^"), None);
    }

    #[test]
    fn scale_buckets_quantize_cleanly() {
        assert_eq!(scale_bucket(1.0), 100);
        assert_eq!(scale_bucket(1.03), 100);
        assert_eq!(scale_bucket(0.2), 25);
        assert_eq!(scale_bucket(1.5), 150);
        assert_eq!(scale_bucket(3.5), 300);
        assert_eq!(scale_bucket(f32::NAN), 100);
    }

    #[test]
    fn apply_tint_modes() {
        let original = vec![
            255, 255, 255, 255, // white
            0, 0, 0, 255, // black
            0, 0, 255, 255, // saturated red
        ];

        let mut paper = original.clone();
        apply_tint(&mut paper, TintMode::Paper);
        assert_eq!(paper, original);

        let mut inv = original.clone();
        apply_tint(&mut inv, TintMode::Invert);
        assert_eq!(
            inv,
            vec![
                0, 0, 0, 255, // inverted white
                255, 255, 255, 255, // inverted black
                255, 255, 0, 255, // inverted red
            ]
        );

        let mut tinted = original.clone();
        apply_tint(&mut tinted, TintMode::Tint);
        assert_eq!(&tinted[0..4], &[30, 30, 30, 255]);
        assert_eq!(&tinted[4..8], &[228, 228, 228, 255]);
        assert_eq!(&tinted[8..12], &[0, 0, 255, 255]);
    }

    #[test]
    fn cache_evicts_lru_and_handles_oversized_entry() {
        let mut cache = PdfPageCache::new(16);
        let mk_page = |bytes: usize| {
            Arc::new(RenderedPage {
                width: 1,
                height: (bytes / 4) as u32,
                bgra: vec![255; bytes],
            })
        };
        let key = |p: usize| (PathBuf::from("a.pdf"), 1, p, 100, TintMode::Paper);

        cache.insert(key(0), mk_page(8));
        cache.insert(key(1), mk_page(8));
        assert_eq!(cache.total_bytes(), 16);

        assert!(cache.get(&key(0)).is_some());

        cache.insert(key(2), mk_page(8));
        assert_eq!(cache.total_bytes(), 16);
        assert!(cache.get(&key(0)).is_some());
        assert!(cache.get(&key(1)).is_none());
        assert!(cache.get(&key(2)).is_some());

        cache.insert(key(3), mk_page(64));
        assert!(cache.total_bytes() <= 16);
    }

    #[test]
    fn meta_render_text_and_search_work_end_to_end() {
        let file = write_sample_pdf(true);
        let service = PdfService::new();

        let meta = service.meta(file.path()).unwrap();
        assert_eq!(meta.page_count, 2);
        assert_eq!(meta.page_sizes.len(), 2);
        for [w, h] in &meta.page_sizes {
            assert!(w.is_finite() && *w > 0.0);
            assert!(h.is_finite() && *h > 0.0);
        }
        assert!((meta.page_sizes[0][0] - meta.page_sizes[1][1]).abs() < 1.0);
        assert!((meta.page_sizes[0][1] - meta.page_sizes[1][0]).abs() < 1.0);

        let p1 = service
            .render_page(file.path(), 1, 1.0, TintMode::Paper)
            .unwrap();
        assert!(p1.width > 0 && p1.height > 0);
        assert_eq!((p1.width * p1.height * 4) as usize, p1.bgra.len());
        assert!(p1.bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
        assert!(p1.bgra.as_chunks::<4>().0.contains(&[255, 255, 255, 255]));
        assert!(p1.bgra.as_chunks::<4>().0.iter().any(|px| px[0] < 128));

        let p1_cached = service
            .render_page(file.path(), 1, 1.02, TintMode::Paper)
            .unwrap();
        assert!(Arc::ptr_eq(&p1, &p1_cached));

        let p1_tint = service
            .render_page(file.path(), 1, 1.0, TintMode::Tint)
            .unwrap();
        assert!(p1_tint.bgra.as_chunks::<4>().0.contains(&[30, 30, 30, 255]));

        let crop = service
            .render_crop(file.path(), 1, [0.05, 0.05, 0.5, 0.25], 1.0, TintMode::Tint)
            .unwrap();
        assert!(crop.width > 0 && crop.height > 0);
        assert_eq!((crop.width * crop.height * 4) as usize, crop.bgra.len());

        let page_text = service.page_text(file.path(), 1).unwrap();
        assert!(
            page_text.text.contains("Hello rnote PDF"),
            "got text: {:?}",
            page_text.text
        );
        assert!(!page_text.chars.is_empty());
        for ch in &page_text.chars {
            assert!(ch.rect[0] >= 0.0 && ch.rect[0] <= 1.0);
            assert!(ch.rect[1] >= 0.0 && ch.rect[1] <= 1.0);
            assert!(ch.rect[2] >= 0.0 && ch.rect[0] + ch.rect[2] <= 1.0001);
            assert!(ch.rect[3] >= 0.0 && ch.rect[1] + ch.rect[3] <= 1.0001);
        }

        let hits = service.search(file.path(), "RNOTE", 10).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].page, 1);
        assert_eq!(hits[1].page, 2);
        assert!(!hits[0].snippet.is_empty());
        for hit in &hits {
            assert!(!hit.rects.is_empty());
            for r in &hit.rects {
                assert!(r[0] >= 0.0 && r[0] <= 1.0);
                assert!(r[1] >= 0.0 && r[1] <= 1.0);
                assert!(r[2] > 0.0 && r[3] > 0.0);
            }
        }

        let limited = service.search(file.path(), "rnote", 1).unwrap();
        assert_eq!(limited.len(), 1);
    }

    #[test]
    fn broken_missing_empty_pdfs_return_err() {
        let service = PdfService::new();

        assert!(service.meta(Path::new("/nonexistent/missing.pdf")).is_err());

        let empty = NamedTempFile::new().unwrap();
        assert!(service.meta(empty.path()).is_err());

        let mut corrupt = NamedTempFile::new().unwrap();
        corrupt.write_all(b"not a pdf at all").unwrap();
        corrupt.flush().unwrap();
        assert!(service.meta(corrupt.path()).is_err());
        assert!(
            service
                .render_page(corrupt.path(), 1, 1.0, TintMode::Paper)
                .is_err()
        );
        assert!(
            service
                .render_page(corrupt.path(), 0, 1.0, TintMode::Paper)
                .is_err()
        );
        assert!(service.page_text(corrupt.path(), 1).is_err());
        assert!(service.search(corrupt.path(), "a", 5).is_err());
    }

    #[test]
    fn service_is_send_sync_and_invalidates_on_mtime_change() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<PdfService>();

        let mut file = write_sample_pdf(false);
        let service = PdfService::new();
        let before = service
            .render_page(file.path(), 1, 1.0, TintMode::Paper)
            .unwrap();
        let meta_before = service.meta(file.path()).unwrap();
        assert_eq!(meta_before.page_count, 2);

        std::thread::sleep(std::time::Duration::from_millis(20));
        let new_bytes = build_test_pdf(&[TestPageSpec {
            text: "Updated single page",
            rotate: None,
        }]);
        file.as_file_mut().set_len(0).unwrap();
        use std::io::Seek;
        file.as_file_mut()
            .seek(std::io::SeekFrom::Start(0))
            .unwrap();
        file.write_all(&new_bytes).unwrap();
        file.flush().unwrap();

        let meta_after = service.meta(file.path()).unwrap();
        assert_eq!(meta_after.page_count, 1);
        let after = service
            .render_page(file.path(), 1, 1.0, TintMode::Paper)
            .unwrap();
        assert!(!Arc::ptr_eq(&before, &after));
        let text_after = service.page_text(file.path(), 1).unwrap();
        assert!(text_after.text.contains("Updated single page"));
    }
}
