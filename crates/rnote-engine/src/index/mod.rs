//! The index: files, links, tags, headings, block IDs and full text in SQLite.
//! The link graph is the `links` table with its indexes, so it costs no memory.

mod search;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

use rnote_core::{Hash, Note, Resolution, Subpath};
use rusqlite::{Connection, OptionalExtension, params};

pub use search::{Hit, parse_query};

use crate::Result;
use crate::vault::{FileMeta, LARGE_FILE, is_note};

/// Reader connections for queries, so a long index pass never blocks a reply.
const READERS: usize = 3;

/// Bump on any schema change; an index with another version is dropped and built again.
const SCHEMA_VERSION: i64 = 1;

const DROP: &str = "
DROP TABLE IF EXISTS files; DROP TABLE IF EXISTS links; DROP TABLE IF EXISTS tags;
DROP TABLE IF EXISTS properties; DROP TABLE IF EXISTS task_items; DROP TABLE IF EXISTS headings;
DROP TABLE IF EXISTS block_ids; DROP TABLE IF EXISTS cites; DROP TABLE IF EXISTS fts;
DROP TABLE IF EXISTS pdf_files; DROP TABLE IF EXISTS pdf_pages; DROP TABLE IF EXISTS pdf_fts;
";

// In byte order '0' is the first byte after '/'.
const LIST_FOLDER: &str = "SELECT id, path, size, mtime_ns, hash FROM files
    WHERE path >= ?1 || '/' AND path < ?1 || '0' ORDER BY path";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS files(
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    name_key TEXT NOT NULL,
    path_fold TEXT NOT NULL,
    name_fold TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    hash BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS files_name ON files(name_key);
CREATE INDEX IF NOT EXISTS files_hash ON files(hash);
CREATE TABLE IF NOT EXISTS links(
    src INTEGER NOT NULL,
    ord INTEGER NOT NULL,
    target TEXT NOT NULL,
    target_name TEXT NOT NULL,
    subpath TEXT,
    embed INTEGER NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    target_start INTEGER NOT NULL,
    target_end INTEGER NOT NULL,
    dst INTEGER,
    PRIMARY KEY(src, ord)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS links_name ON links(target_name);
CREATE INDEX IF NOT EXISTS links_dst ON links(dst);
CREATE TABLE IF NOT EXISTS tags(tag TEXT NOT NULL, file INTEGER NOT NULL, PRIMARY KEY(tag, file)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS tags_file ON tags(file);
CREATE TABLE IF NOT EXISTS properties(
    file INTEGER NOT NULL,
    ord INTEGER NOT NULL,
    key TEXT NOT NULL,
    val TEXT NOT NULL,
    PRIMARY KEY(file, ord, val)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS properties_key_val ON properties(key, val);
CREATE TABLE IF NOT EXISTS task_items(
    file INTEGER NOT NULL,
    line INTEGER NOT NULL,
    done INTEGER NOT NULL,
    text TEXT NOT NULL,
    scheduled TEXT,
    deadline TEXT,
    PRIMARY KEY(file, line)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS headings(
    file INTEGER NOT NULL, ord INTEGER NOT NULL, level INTEGER NOT NULL, text TEXT NOT NULL, start INTEGER NOT NULL,
    PRIMARY KEY(file, ord)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS block_ids(
    file INTEGER NOT NULL, id TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL,
    PRIMARY KEY(file, id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS cites(
    file INTEGER NOT NULL, ord INTEGER NOT NULL, key TEXT NOT NULL, key_fold TEXT NOT NULL,
    start INTEGER NOT NULL, end INTEGER NOT NULL, key_start INTEGER NOT NULL, key_end INTEGER NOT NULL,
    PRIMARY KEY(file, ord)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS cites_key ON cites(key_fold);
CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(
    title, body, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2'
);
CREATE TABLE IF NOT EXISTS pdf_files(
    file INTEGER PRIMARY KEY,
    size INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    status TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS pdf_pages(
    id INTEGER PRIMARY KEY,
    file INTEGER NOT NULL,
    page INTEGER NOT NULL,
    text TEXT NOT NULL,
    UNIQUE(file, page)
);
CREATE INDEX IF NOT EXISTS pdf_pages_file ON pdf_pages(file);
CREATE VIRTUAL TABLE IF NOT EXISTS pdf_fts USING fts5(
    text, content='pdf_pages', content_rowid='id', tokenize='unicode61 remove_diacritics 2'
);
";

fn configure(c: &Connection) -> rusqlite::Result<()> {
    // Four connections at 2 MB each keep this vault's page cache at the 8 MB cap; no mmap.
    c.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-2048;
         PRAGMA mmap_size=0; PRAGMA temp_store=MEMORY;",
    )
}

/// A file as the index last saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub id: u32,
    pub path: String,
    pub size: u64,
    pub mtime_ns: i64,
    pub hash: Hash,
}

/// One file's new state, prepared off the writer (parsing is the slow part).
#[derive(Debug)]
pub struct Update {
    pub path: String,
    pub meta: FileMeta,
    pub hash: Hash,
    note: Option<Parsed>,
}

#[derive(Debug)]
struct Parsed {
    note: Note,
    /// Full text for search; `None` for a note over `LARGE_FILE`.
    body: Option<String>,
}

impl Update {
    /// An attachment (PDF, image) is indexed by path only, so it needs no bytes and gets no hash.
    pub fn attachment(path: &str, meta: FileMeta) -> Update {
        Update {
            path: path.to_string(),
            meta,
            hash: Hash([0; 32]),
            note: None,
        }
    }

    /// Parses a note. Text that is not valid UTF-8 is read with U+FFFD in place
    /// of bad bytes, and its ranges are mapped back to offsets in `bytes`.
    pub fn prepare(path: &str, meta: FileMeta, bytes: &[u8]) -> Update {
        let note = is_note(path).then(|| {
            let text = String::from_utf8_lossy(bytes);
            let mut note = rnote_core::parse(&text);
            if let std::borrow::Cow::Owned(_) = text {
                remap(&mut note, &LossyMap::new(bytes));
            }
            Parsed {
                note,
                body: (meta.size <= LARGE_FILE).then(|| text.into_owned()),
            }
        });
        Update {
            path: path.to_string(),
            meta,
            hash: rnote_core::hash(bytes),
            note,
        }
    }
}

/// Offset pairs (in lossy text, in source bytes) after each replaced byte run.
struct LossyMap(Vec<(usize, usize)>);

impl LossyMap {
    fn new(bytes: &[u8]) -> Self {
        let mut v = vec![(0, 0)];
        let (mut lossy, mut orig) = (0, 0);
        for chunk in bytes.utf8_chunks() {
            lossy += chunk.valid().len();
            orig += chunk.valid().len();
            if !chunk.invalid().is_empty() {
                lossy += char::REPLACEMENT_CHARACTER.len_utf8();
                orig += chunk.invalid().len();
                v.push((lossy, orig));
            }
        }
        LossyMap(v)
    }

    fn map(&self, at: usize) -> usize {
        let i = self.0.partition_point(|&(l, _)| l <= at) - 1;
        let (l, o) = self.0[i];
        o + (at - l)
    }

    fn range(&self, r: &mut Range<usize>) {
        *r = self.map(r.start)..self.map(r.end);
    }
}

fn remap(n: &mut Note, m: &LossyMap) {
    for l in &mut n.links {
        m.range(&mut l.range);
        m.range(&mut l.target_range);
    }
    for c in &mut n.citations {
        m.range(&mut c.range);
        m.range(&mut c.key_range);
        m.range(&mut c.group);
    }
    for h in &mut n.headings {
        m.range(&mut h.range);
    }
    for b in &mut n.blocks {
        m.range(&mut b.range);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LinkRow {
    /// The note that holds the link.
    pub src: String,
    pub target: String,
    pub subpath: Option<String>,
    pub embed: bool,
    pub resolved: Option<String>,
    /// Byte range of the whole link in `src`.
    pub start: usize,
    pub end: usize,
    /// Byte range of the target text in `src`, which a rename rewrites.
    pub target_start: usize,
    pub target_end: usize,
}

pub struct Index {
    writer: Mutex<Connection>,
    readers: Mutex<Pool>,
    reader_free: Condvar,
    db: PathBuf,
}

#[derive(Default)]
struct Pool {
    idle: Vec<Connection>,
    /// Connections that exist or are being opened, idle or not.
    open: usize,
}

/// A reader on loan; it goes back to the pool on drop, panics included.
struct Lease<'a> {
    index: &'a Index,
    conn: Option<Connection>,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            self.index.readers.lock().unwrap().idle.push(c);
            self.index.reader_free.notify_one();
        }
    }
}

fn row_of(r: &rusqlite::Row) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(0)?,
        path: r.get(1)?,
        size: r.get::<_, i64>(2)? as u64,
        mtime_ns: r.get(3)?,
        hash: Hash(r.get(4)?),
    })
}

fn subpath_text(s: &Subpath) -> String {
    match s {
        Subpath::Heading(h) => h.clone(),
        Subpath::Block(b) => format!("^{b}"),
    }
}

/// Resolves `target` with the rule in rnote-core, looking candidates up by name.
fn resolve_in(c: &Connection, target: &str) -> rusqlite::Result<Option<(u32, Resolution)>> {
    let key = rnote_core::link_key(target);
    if key.is_empty() {
        return Ok(None);
    }
    let mut st =
        c.prepare_cached("SELECT id, path FROM files WHERE name_key = ?1 ORDER BY path")?;
    let rows: Vec<(u32, String)> = st
        .query_map([rnote_core::name_key(&key)], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let found: Vec<&str> = rows
        .iter()
        .map(|(_, p)| p.as_str())
        .filter(|p| rnote_core::link_matches(&key, p))
        .collect();
    let res = rnote_core::pick(target, &found);
    let id = match &res {
        Resolution::Found(p) | Resolution::Ambiguous { path: p, .. } => {
            rows.iter().find(|(_, q)| q == p).map(|(id, _)| *id)
        }
        Resolution::Missing => None,
    };
    Ok(id.map(|id| (id, res)))
}

impl Index {
    pub fn open(db: &Path) -> Result<Index> {
        if let Some(dir) = db.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let writer = Connection::open(db)?;
        writer.set_prepared_statement_cache_capacity(WRITER_STATEMENTS);
        configure(&writer)?;
        let version: i64 = writer.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        // An index from before citations has notes whose citations were never read.
        let has_cites = writer.table_exists(None, "cites")?;
        if version != SCHEMA_VERSION || !has_cites {
            writer.execute_batch(DROP)?;
            writer.execute_batch(SCHEMA)?;
            writer.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
        Ok(Index {
            writer: Mutex::new(writer),
            readers: Mutex::new(Pool::default()),
            reader_free: Condvar::new(),
            db: db.to_path_buf(),
        })
    }

    fn lease(&self) -> Result<Lease<'_>> {
        let mut pool = self.readers.lock().unwrap();
        loop {
            if let Some(c) = pool.idle.pop() {
                return Ok(Lease {
                    index: self,
                    conn: Some(c),
                });
            }
            if pool.open < READERS {
                pool.open += 1;
                drop(pool);
                let made = Connection::open(&self.db).and_then(|c| configure(&c).map(|_| c));
                return match made {
                    Ok(c) => Ok(Lease {
                        index: self,
                        conn: Some(c),
                    }),
                    Err(e) => {
                        self.readers.lock().unwrap().open -= 1;
                        self.reader_free.notify_one();
                        Err(e.into())
                    }
                };
            }
            pool = self.reader_free.wait(pool).unwrap();
        }
    }

    /// Runs `f` on a reader connection inside one read transaction, so every
    /// statement in `f` sees the same snapshot. Waits when all readers are busy.
    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let lease = self.lease()?;
        let tx = lease
            .conn
            .as_ref()
            .expect("a lease holds a connection")
            .unchecked_transaction()?;
        f(&tx)
    }

    /// Frees the page caches of the readers that nobody uses. A pass over all files fills one
    /// with rows that no request wants.
    pub fn shrink_memory(&self) {
        for c in &self.readers.lock().unwrap().idle {
            let _ = c.execute_batch("PRAGMA shrink_memory;");
        }
    }

    pub fn files(&self) -> Result<HashMap<String, FileRow>> {
        self.read(|c| {
            let mut st = c.prepare("SELECT id, path, size, mtime_ns, hash FROM files")?;
            let rows = st.query_map([], row_of)?;
            let mut out = HashMap::new();
            for r in rows {
                let r = r?;
                out.insert(r.path.clone(), r);
            }
            Ok(out)
        })
    }

    /// Up to `n` indexed files whose paths sort after `after`, in byte order.
    pub fn files_after(&self, after: &str, n: usize) -> Result<Vec<FileRow>> {
        self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT id, path, size, mtime_ns, hash FROM files WHERE path > ?1 ORDER BY path LIMIT ?2",
            )?;
            let rows = st.query_map(rusqlite::params![after, n as i64], row_of)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Calls `f` with each indexed file in byte order of its path.
    pub fn each_file_by_path(&self, mut f: impl FnMut(FileRow)) -> Result<()> {
        self.read(|c| {
            let mut st =
                c.prepare("SELECT id, path, size, mtime_ns, hash FROM files ORDER BY path")?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                f(row_of(r)?);
            }
            Ok(())
        })
    }

    pub fn is_empty(&self) -> Result<bool> {
        self.read(|c| Ok(c.query_row("SELECT NOT EXISTS (SELECT 1 FROM files)", [], |r| r.get(0))?))
    }

    pub fn file(&self, path: &str) -> Result<Option<FileRow>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT id, path, size, mtime_ns, hash FROM files WHERE path = ?1",
                [path],
                row_of,
            )
            .optional()?)
        })
    }

    /// Writes the new state of each file in one transaction and updates the graph.
    pub fn apply(&self, updates: Vec<Update>) -> Result<()> {
        if updates.is_empty() {
            return Ok(());
        }
        let mut w = self.writer.lock().unwrap();
        let tx = w.transaction()?;
        let mut new_names = BTreeSet::new();
        for u in &updates {
            let key = rnote_core::note_key(&u.path);
            let name = rnote_core::name_key(&key).to_string();
            let path_fold = u.path.to_lowercase();
            let name_fold = path_fold
                .rsplit('/')
                .next()
                .unwrap_or(&path_fold)
                .to_string();
            let existed: Option<u32> = tx
                .prepare_cached("SELECT id FROM files WHERE path = ?1")?
                .query_row([&u.path], |r| r.get(0))
                .optional()?;
            let id: u32 = tx.prepare_cached(
                "INSERT INTO files(path, name_key, path_fold, name_fold, size, mtime_ns, hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(path) DO UPDATE SET size = excluded.size, mtime_ns = excluded.mtime_ns, hash = excluded.hash
                 RETURNING id",
            )?.query_row(
                params![u.path, name, path_fold, name_fold, u.meta.size as i64, u.meta.mtime_ns, &u.hash.0[..]],
                |r| r.get(0),
            )?;
            if existed.is_none() {
                new_names.insert(name);
            }
            if let Some(p) = &u.note {
                write_note(&tx, id, &u.path, p)?;
            } else if existed.is_some() && is_note(&u.path) {
                clear_note(&tx, id)?;
            }
        }
        reresolve(&tx, &new_names)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn scrub(&self) -> Result<()> {
        self.optimize()?;
        crate::history::scrub_db(&self.writer.lock().unwrap())
    }

    /// Merges the full-text index into one segment. A bulk index leaves many,
    /// and each query then reads and holds a doclist from every one.
    pub fn optimize(&self) -> Result<()> {
        let w = self.writer.lock().unwrap();
        w.execute("INSERT INTO fts(fts) VALUES('optimize')", [])?;
        w.execute("INSERT INTO pdf_fts(pdf_fts) VALUES('optimize')", [])?;
        Ok(())
    }

    /// Indexed `.pdf` files whose `(size, mtime_ns)` does not match `pdf_files`.
    pub fn pdfs_needing_index(&self) -> Result<Vec<FileRow>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT f.id, f.path, f.size, f.mtime_ns, f.hash
                 FROM files f
                 LEFT JOIN pdf_files pf ON pf.file = f.id
                 WHERE lower(substr(f.path, -4)) = '.pdf'
                   AND (pf.file IS NULL OR pf.size != f.size OR pf.mtime_ns != f.mtime_ns)
                 ORDER BY f.path",
            )?;
            let rows = st.query_map([], row_of)?;
            let mut out = Vec::new();
            for r in rows {
                let r = r?;
                if rnote_pdf::is_pdf_path(&r.path) {
                    out.push(r);
                }
            }
            Ok(out)
        })
    }

    /// Atomically replaces a PDF's status, pages, and full-text rows.
    /// Does nothing if `(file_id, path, size, mtime_ns)` no longer matches `files`.
    pub fn put_pdf_pages(
        &self,
        file_id: u32,
        path: &str,
        size: u64,
        mtime_ns: i64,
        status: &str,
        pages: &[(usize, String)],
    ) -> Result<()> {
        let mut w = self.writer.lock().unwrap();
        let tx = w.transaction()?;
        let exists: Option<u32> = tx
            .query_row(
                "SELECT id FROM files WHERE id = ?1 AND path = ?2 AND size = ?3 AND mtime_ns = ?4",
                params![file_id, path, size as i64, mtime_ns],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(());
        }
        clear_pdf(&tx, file_id)?;
        tx.execute(
            "INSERT INTO pdf_files(file, size, mtime_ns, status) VALUES (?1, ?2, ?3, ?4)",
            params![file_id, size as i64, mtime_ns, status],
        )?;
        {
            let mut ins_page = tx.prepare_cached(
                "INSERT INTO pdf_pages(file, page, text) VALUES (?1, ?2, ?3) RETURNING id",
            )?;
            let mut ins_fts =
                tx.prepare_cached("INSERT INTO pdf_fts(rowid, text) VALUES (?1, ?2)")?;
            for (page, text) in pages {
                let row_id: i64 =
                    ins_page.query_row(params![file_id, *page as i64, text], |r| r.get(0))?;
                ins_fts.execute(params![row_id, text])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops files from the index; links that pointed at them resolve again.
    pub fn remove(&self, paths: &[String]) -> Result<()> {
        let mut w = self.writer.lock().unwrap();
        let tx = w.transaction()?;
        let mut names = BTreeSet::new();
        for p in paths {
            let Some(id): Option<u32> = tx
                .query_row("SELECT id FROM files WHERE path = ?1", [p], |r| r.get(0))
                .optional()?
            else {
                continue;
            };
            clear_note(&tx, id)?;
            clear_pdf(&tx, id)?;
            tx.execute("DELETE FROM files WHERE id = ?1", [id])?;
            names.insert(rnote_core::name_key(&rnote_core::note_key(p)).to_string());
        }
        reresolve(&tx, &names)?;
        tx.commit()?;
        Ok(())
    }

    /// Files whose last name segment, case-folded and without `.md`, is `name`.
    pub fn named(&self, name: &str) -> Result<Vec<String>> {
        self.read(|c| {
            let mut st =
                c.prepare_cached("SELECT path FROM files WHERE name_key = ?1 ORDER BY path")?;
            let rows = st.query_map([name], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Notes with a link by name that resolves to `path`, `path` itself included.
    pub fn linking_notes(&self, path: &str) -> Result<Vec<String>> {
        self.read(|c| {
            let id = Self::id_of(c, path)?;
            let mut st = c.prepare_cached(
                "SELECT DISTINCT s.path FROM links l JOIN files s ON s.id = l.src
                 WHERE l.dst = ?1 AND l.target != '' ORDER BY s.path",
            )?;
            let rows = st.query_map([id], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// True when some file's current text has hash `h`.
    pub fn has_hash(&self, h: &Hash) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM files WHERE hash = ?1)",
                [&h.0[..]],
                |r| r.get(0),
            )?)
        })
    }

    pub fn resolve(&self, target: &str) -> Result<Resolution> {
        self.read(|c| Ok(resolve_in(c, target)?.map_or(Resolution::Missing, |(_, r)| r)))
    }

    fn id_of(c: &Connection, path: &str) -> Result<u32> {
        c.query_row("SELECT id FROM files WHERE path = ?1", [path], |r| r.get(0))
            .optional()?
            .ok_or_else(|| crate::Error::NotFound(path.to_string()))
    }

    /// Links in other notes that resolve to `path`, and citations there of the paper that
    /// its `citekey` property names.
    pub fn backlinks(&self, path: &str) -> Result<Vec<LinkRow>> {
        self.read(|c| {
            let id = Self::id_of(c, path)?;
            let mut rows = links_where(c, "l.dst = ?1 AND l.src != ?1", id)?;
            let mut st =
                c.prepare_cached("SELECT val FROM properties WHERE file = ?1 AND key = 'citekey'")?;
            let keys: Vec<String> = st
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for key in keys.iter().filter(|k| !k.is_empty()) {
                let cites = cites_of(c, key)?.into_iter().filter(|r| r.src != path);
                rows.extend(cites.map(|r| LinkRow {
                    resolved: Some(path.to_string()),
                    ..r
                }));
            }
            rows.sort_by(|a, b| (&a.src, a.start).cmp(&(&b.src, b.start)));
            Ok(rows)
        })
    }

    /// Every citation of the paper `key`, compared without case.
    pub fn cited_by(&self, key: &str) -> Result<Vec<LinkRow>> {
        self.read(|c| cites_of(c, &key.to_lowercase()))
    }

    /// Each note with a `citekey` property, as (lowercase key, path), by path.
    pub fn citekey_notes(&self) -> Result<Vec<(String, String)>> {
        self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT p.val, f.path FROM properties p JOIN files f ON f.id = p.file
                 WHERE p.key = 'citekey' AND p.val != '' ORDER BY f.path",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn bib_files(&self) -> Result<Vec<FileRow>> {
        self.read(|c| {
            let mut st = c.prepare_cached(
                "SELECT id, path, size, mtime_ns, hash FROM files
                 WHERE path LIKE '%.bib' ORDER BY path",
            )?;
            let rows = st.query_map([], row_of)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Links that `path` holds, resolved or not.
    pub fn outlinks(&self, path: &str) -> Result<Vec<LinkRow>> {
        self.read(|c| {
            let id = Self::id_of(c, path)?;
            links_where(c, "l.src = ?1", id)
        })
    }

    /// Files within `depth` link steps of `path`, either way.
    pub fn nearby(&self, path: &str, depth: usize) -> Result<Vec<String>> {
        self.nearby_where(path, depth, None)
    }

    /// `nearby` that steps only onto files `keep` accepts, so a hidden note is
    /// neither returned nor walked through.
    pub fn nearby_where(
        &self,
        path: &str,
        depth: usize,
        keep: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<Vec<String>> {
        self.read(|c| {
            let id = Self::id_of(c, path)?;
            let mut out_st =
                c.prepare_cached("SELECT dst FROM links WHERE src = ?1 AND dst IS NOT NULL")?;
            let mut back_st = c.prepare_cached("SELECT src FROM links WHERE dst = ?1")?;
            let mut path_st = c.prepare_cached("SELECT path FROM files WHERE id = ?1")?;
            let mut seen = HashSet::from([id]);
            let mut out = Vec::new();
            let mut ring = vec![id];
            for _ in 0..depth {
                let mut next = Vec::new();
                for &n in &ring {
                    for st in [&mut out_st, &mut back_st] {
                        for m in st.query_map([n], |r| r.get::<_, u32>(0))? {
                            let m = m?;
                            if !seen.insert(m) {
                                continue;
                            }
                            let Some(p) = path_st
                                .query_row([m], |r| r.get::<_, String>(0))
                                .optional()?
                            else {
                                continue;
                            };
                            if keep.is_none_or(|k| k(&p)) {
                                out.push(p);
                                next.push(m);
                            }
                        }
                    }
                }
                if next.is_empty() {
                    break;
                }
                ring = next;
            }
            Ok(out)
        })
    }

    /// Every tag with its note count, sorted by tag.
    pub fn tags(&self) -> Result<Vec<(String, u32)>> {
        self.read(|c| {
            let mut st = c.prepare("SELECT tag, count(*) FROM tags GROUP BY tag ORDER BY tag")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Files under `folder` (the whole vault for an empty string), sorted by path.
    pub fn list(&self, folder: &str) -> Result<Vec<FileRow>> {
        let prefix = folder.trim_matches('/');
        if prefix.is_empty() {
            let mut files = Vec::new();
            self.each_file_by_path(|row| files.push(row))?;
            return Ok(files);
        }
        self.read(|c| {
            let mut st = c.prepare(LIST_FOLDER)?;
            let rows = st.query_map([prefix], row_of)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn search(&self, root: &Path, query: &str, limit: usize) -> Result<Vec<Hit>> {
        self.search_where(root, query, limit, None)
    }

    /// `search` with only the paths `keep` accepts counted toward `limit`.
    pub fn search_where(
        &self,
        root: &Path,
        query: &str,
        limit: usize,
        keep: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<Vec<Hit>> {
        let q = parse_query(query);
        self.read(|c| search::run(c, root, &q, limit, keep))
    }

    /// Each tag with each path that holds it, for counts with hidden files left out.
    pub fn tag_paths(&self) -> Result<Vec<(String, String)>> {
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT t.tag, f.path FROM tags t JOIN files f ON f.id = t.file ORDER BY t.tag",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Every task note (notes with a `status` front matter property) and every inline
    /// dated checkbox, filtered by `keep` when given.
    pub fn tasks(
        &self,
        keep: Option<&dyn Fn(&str) -> bool>,
    ) -> Result<rnote_client::proto::TasksReply> {
        use rnote_client::proto::{TaskItemRow, TaskNote, TasksReply};
        use std::collections::BTreeMap;

        self.read(|c| {
            let mut by_file: BTreeMap<String, TaskNote> = BTreeMap::new();
            {
                let mut st = c.prepare(
                    "SELECT f.path, p.key, p.val
                     FROM properties p
                     JOIN files f ON f.id = p.file
                     WHERE p.file IN (SELECT file FROM properties WHERE key = 'status')
                     ORDER BY f.path, p.ord",
                )?;
                let rows = st.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?;
                for row in rows {
                    let (path, key, val) = row?;
                    if keep.is_some_and(|k| !k(&path)) {
                        continue;
                    }
                    let entry = by_file.entry(path.clone()).or_insert_with(|| TaskNote {
                        path,
                        status: String::new(),
                        priority: None,
                        scheduled: None,
                        deadline: None,
                        closed: None,
                        repeat: None,
                        assignee: None,
                        effort: None,
                        tags: Vec::new(),
                        blocked_by: Vec::new(),
                    });
                    let non_empty = || (!val.is_empty()).then(|| val.clone());
                    match key.as_str() {
                        "status" => entry.status = val,
                        "priority" => entry.priority = non_empty(),
                        "scheduled" => entry.scheduled = rnote_core::normalize_ymd(&val),
                        "deadline" | "due" => {
                            if entry.deadline.is_none() || key == "deadline" {
                                entry.deadline = rnote_core::normalize_ymd(&val);
                            }
                        }
                        "closed" => entry.closed = rnote_core::normalize_ymd(&val),
                        "repeat" => entry.repeat = non_empty(),
                        "assignee" => entry.assignee = non_empty(),
                        "effort" => entry.effort = non_empty(),
                        "tags" | "tag" | "labels" | "label" => {
                            if !val.is_empty() && !entry.tags.contains(&val) {
                                entry.tags.push(val);
                            }
                        }
                        "blocked_by" if !val.is_empty() && !entry.blocked_by.contains(&val) => {
                            entry.blocked_by.push(val);
                        }
                        _ => {}
                    }
                }
            }
            let notes: Vec<TaskNote> = by_file
                .into_values()
                .filter(|n| rnote_core::TaskStatus::parse(&n.status).is_some())
                .collect();
            let mut items = Vec::new();
            {
                let mut st = c.prepare(
                    "SELECT f.path, t.line, t.done, t.text, t.scheduled, t.deadline
                     FROM task_items t
                     JOIN files f ON f.id = t.file
                     ORDER BY f.path, t.line",
                )?;
                let rows = st.query_map([], |r| {
                    Ok(TaskItemRow {
                        path: r.get(0)?,
                        line: r.get::<_, i64>(1)? as usize,
                        done: r.get::<_, i64>(2)? != 0,
                        text: r.get(3)?,
                        scheduled: r.get(4)?,
                        deadline: r.get(5)?,
                    })
                })?;
                for row in rows {
                    let item = row?;
                    if keep.is_some_and(|k| !k(&item.path)) {
                        continue;
                    }
                    items.push(item);
                }
            }
            Ok(TasksReply { notes, items })
        })
    }
}

/// More than the statements that the writes below use, so none is compiled again.
const WRITER_STATEMENTS: usize = 32;

/// Runs `sql` with the compiled statement that the connection keeps, as each note runs
/// the same ones for each of its rows.
fn run(tx: &Connection, sql: &str, p: impl rusqlite::Params) -> rusqlite::Result<usize> {
    tx.prepare_cached(sql)?.execute(p)
}

fn clear_note(tx: &Connection, id: u32) -> rusqlite::Result<()> {
    for sql in [
        "DELETE FROM links WHERE src = ?1",
        "DELETE FROM cites WHERE file = ?1",
        "DELETE FROM tags WHERE file = ?1",
        "DELETE FROM properties WHERE file = ?1",
        "DELETE FROM task_items WHERE file = ?1",
        "DELETE FROM headings WHERE file = ?1",
        "DELETE FROM block_ids WHERE file = ?1",
        "DELETE FROM fts WHERE rowid = ?1",
    ] {
        run(tx, sql, [id])?;
    }
    Ok(())
}

fn clear_pdf(tx: &Connection, id: u32) -> rusqlite::Result<()> {
    // Remove tokens from the external-content FTS index before deleting backing rows.
    run(
        tx,
        "INSERT INTO pdf_fts(pdf_fts, rowid, text)
         SELECT 'delete', id, text FROM pdf_pages WHERE file = ?1",
        [id],
    )?;
    run(tx, "DELETE FROM pdf_pages WHERE file = ?1", [id])?;
    run(tx, "DELETE FROM pdf_files WHERE file = ?1", [id])?;
    Ok(())
}

fn write_note(tx: &Connection, id: u32, path: &str, p: &Parsed) -> rusqlite::Result<()> {
    clear_note(tx, id)?;
    let n = &p.note;
    for (ord, l) in n.links.iter().enumerate() {
        let dst = if l.target.is_empty() {
            Some(id)
        } else {
            resolve_in(tx, &l.target)?.map(|(d, _)| d)
        };
        let key = rnote_core::link_key(&l.target);
        run(tx,
            "INSERT INTO links(src, ord, target, target_name, subpath, embed, start, end, target_start, target_end, dst)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                id,
                ord as i64,
                l.target,
                rnote_core::name_key(&key),
                l.subpath.as_ref().map(subpath_text),
                l.embed,
                l.range.start as i64,
                l.range.end as i64,
                l.target_range.start as i64,
                l.target_range.end as i64,
                dst
            ],
        )?;
    }
    for (ord, c) in n.citations.iter().enumerate() {
        run(
            tx,
            "INSERT INTO cites(file, ord, key, key_fold, start, end, key_start, key_end)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                id,
                ord as i64,
                c.key,
                c.key.to_lowercase(),
                c.range.start as i64,
                c.range.end as i64,
                c.key_range.start as i64,
                c.key_range.end as i64
            ],
        )?;
    }
    for t in &n.tags {
        run(
            tx,
            "INSERT OR IGNORE INTO tags(tag, file) VALUES (?1, ?2)",
            params![t.to_lowercase(), id],
        )?;
    }
    for (ord, prop) in n.properties.iter().enumerate() {
        let key = prop.key.to_lowercase();
        let insert_prop = |val: String| -> rusqlite::Result<()> {
            run(
                tx,
                "INSERT OR IGNORE INTO properties(file, ord, key, val) VALUES (?1, ?2, ?3, ?4)",
                params![id, ord as i64, &key, val],
            )?;
            Ok(())
        };
        match &prop.value {
            rnote_core::PropValue::Text(s) | rnote_core::PropValue::Number(s) => {
                insert_prop(s.to_lowercase())?;
            }
            rnote_core::PropValue::Bool(b) => {
                insert_prop(if *b { "true" } else { "false" }.to_string())?;
            }
            rnote_core::PropValue::List(items) => {
                if items.is_empty() {
                    insert_prop(String::new())?;
                } else {
                    for item in items {
                        insert_prop(item.to_lowercase())?;
                    }
                }
            }
            rnote_core::PropValue::Null => {
                insert_prop(String::new())?;
            }
        }
    }
    for item in &n.task_items {
        run(
            tx,
            "INSERT OR REPLACE INTO task_items(file, line, done, text, scheduled, deadline)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                item.line as i64,
                i64::from(item.done),
                &item.text,
                item.scheduled.as_deref(),
                item.deadline.as_deref(),
            ],
        )?;
    }
    for (ord, h) in n.headings.iter().enumerate() {
        run(
            tx,
            "INSERT INTO headings(file, ord, level, text, start) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, ord as i64, h.level, h.text, h.range.start as i64],
        )?;
    }
    for (bid, i) in &n.block_ids {
        let r = &n.blocks[*i].range;
        run(
            tx,
            "INSERT OR REPLACE INTO block_ids(file, id, start, end) VALUES (?1, ?2, ?3, ?4)",
            params![id, bid, r.start as i64, r.end as i64],
        )?;
    }
    if let Some(body) = &p.body {
        let title = path
            .rsplit('/')
            .next()
            .unwrap_or(path)
            .trim_end_matches(".md");
        run(
            tx,
            "INSERT INTO fts(rowid, title, body) VALUES (?1, ?2, ?3)",
            params![id, title, rnote_core::without_secret_parts(body).as_ref()],
        )?;
    }
    Ok(())
}

/// Resolves again every link whose target name is in `names`.
fn reresolve(tx: &Connection, names: &BTreeSet<String>) -> rusqlite::Result<()> {
    let mut st =
        tx.prepare_cached("SELECT src, ord, target, dst FROM links WHERE target_name = ?1")?;
    let mut up = tx.prepare_cached("UPDATE links SET dst = ?3 WHERE src = ?1 AND ord = ?2")?;
    for name in names {
        let rows: Vec<(u32, i64, String, Option<u32>)> = st
            .query_map([name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (src, ord, target, old) in rows {
            let new = resolve_in(tx, &target)?.map(|(d, _)| d);
            if new != old {
                up.execute(params![src, ord, new])?;
            }
        }
    }
    Ok(())
}

fn cites_of(c: &Connection, key_fold: &str) -> Result<Vec<LinkRow>> {
    let mut st = c.prepare_cached(
        "SELECT f.path, c.key, c.start, c.end, c.key_start, c.key_end
         FROM cites c JOIN files f ON f.id = c.file
         WHERE c.key_fold = ?1 ORDER BY f.path, c.ord",
    )?;
    let rows = st.query_map([key_fold], |r| {
        Ok(LinkRow {
            src: r.get(0)?,
            target: format!("@{}", r.get::<_, String>(1)?),
            subpath: None,
            embed: false,
            resolved: None,
            start: r.get::<_, i64>(2)? as usize,
            end: r.get::<_, i64>(3)? as usize,
            target_start: r.get::<_, i64>(4)? as usize,
            target_end: r.get::<_, i64>(5)? as usize,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn links_where(c: &Connection, cond: &str, id: u32) -> Result<Vec<LinkRow>> {
    let sql = format!(
        "SELECT s.path, l.target, l.subpath, l.embed, d.path, l.start, l.end, l.target_start, l.target_end
         FROM links l JOIN files s ON s.id = l.src LEFT JOIN files d ON d.id = l.dst
         WHERE {cond} ORDER BY s.path, l.ord"
    );
    let mut st = c.prepare(&sql)?;
    let rows = st.query_map([id], |r| {
        Ok(LinkRow {
            src: r.get(0)?,
            target: r.get(1)?,
            subpath: r.get(2)?,
            embed: r.get(3)?,
            resolved: r.get(4)?,
            start: r.get::<_, i64>(5)? as usize,
            end: r.get::<_, i64>(6)? as usize,
            target_start: r.get::<_, i64>(7)? as usize,
            target_end: r.get::<_, i64>(8)? as usize,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests;
