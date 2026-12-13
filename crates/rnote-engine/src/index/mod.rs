//! The index: files, links, tags, headings, block IDs and full text in SQLite,
//! and the resolved link graph in memory.

mod graph;
mod search;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, RwLock};

use rnote_core::{Hash, Note, Resolution, Subpath};
use rusqlite::{Connection, OptionalExtension, params};

pub use graph::Graph;
pub use search::{Hit, parse_query};

use crate::Result;
use crate::vault::{FileMeta, LARGE_FILE, is_note};

/// Reader connections for queries, so a long index pass never blocks a reply.
const READERS: usize = 3;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS files(
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    name_key TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    hash BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS files_name ON files(name_key);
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
CREATE TABLE IF NOT EXISTS headings(
    file INTEGER NOT NULL, ord INTEGER NOT NULL, level INTEGER NOT NULL, text TEXT NOT NULL, start INTEGER NOT NULL,
    PRIMARY KEY(file, ord)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS block_ids(
    file INTEGER NOT NULL, id TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL,
    PRIMARY KEY(file, id)
) WITHOUT ROWID;
CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(
    title, body, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2'
);
";

fn configure(c: &Connection) -> rusqlite::Result<()> {
    // Four connections at 2 MB each keep the total page cache at the 8 MB cap; no mmap.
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

    pub fn prepare(path: &str, meta: FileMeta, bytes: &[u8]) -> Update {
        let note = is_note(path).then(|| {
            let text = String::from_utf8_lossy(bytes);
            Parsed {
                note: rnote_core::parse(&text),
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
    readers: Mutex<Vec<Connection>>,
    reader_free: Condvar,
    graph: RwLock<Graph>,
    db: PathBuf,
}

fn hash_of(blob: Vec<u8>) -> Hash {
    let mut h = [0u8; 32];
    let n = blob.len().min(32);
    h[..n].copy_from_slice(&blob[..n]);
    Hash(h)
}

fn row_of(r: &rusqlite::Row) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(0)?,
        path: r.get(1)?,
        size: r.get::<_, i64>(2)? as u64,
        mtime_ns: r.get(3)?,
        hash: hash_of(r.get(4)?),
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
        configure(&writer)?;
        writer.execute_batch(SCHEMA)?;
        let mut graph = Graph::default();
        {
            let mut st =
                writer.prepare("SELECT src, dst FROM links WHERE dst IS NOT NULL ORDER BY src")?;
            let mut rows = st.query([])?;
            let mut cur: Option<(u32, Vec<u32>)> = None;
            while let Some(r) = rows.next()? {
                let (src, dst): (u32, u32) = (r.get(0)?, r.get(1)?);
                match &mut cur {
                    Some((s, v)) if *s == src => v.push(dst),
                    _ => {
                        if let Some((s, v)) = cur.take() {
                            graph.set_out(s, v);
                        }
                        cur = Some((src, vec![dst]));
                    }
                }
            }
            if let Some((s, v)) = cur {
                graph.set_out(s, v);
            }
        }
        Ok(Index {
            writer: Mutex::new(writer),
            readers: Mutex::new(Vec::new()),
            reader_free: Condvar::new(),
            graph: RwLock::new(graph),
            db: db.to_path_buf(),
        })
    }

    /// Runs `f` on a reader connection, waiting for a free one when all are busy.
    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = {
            let mut pool = self.readers.lock().unwrap();
            loop {
                if let Some(c) = pool.pop() {
                    break Some(c);
                }
                if pool.capacity() < READERS {
                    pool.reserve_exact(1);
                    break None;
                }
                pool = self.reader_free.wait(pool).unwrap();
            }
        };
        let conn = match conn {
            Some(c) => c,
            None => {
                let c = Connection::open(&self.db)?;
                configure(&c)?;
                c
            }
        };
        let out = f(&conn);
        self.readers.lock().unwrap().push(conn);
        self.reader_free.notify_one();
        out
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
        let mut touched = HashSet::new();
        for u in &updates {
            let key = rnote_core::note_key(&u.path);
            let name = rnote_core::name_key(&key).to_string();
            let existed: Option<u32> = tx
                .query_row("SELECT id FROM files WHERE path = ?1", [&u.path], |r| {
                    r.get(0)
                })
                .optional()?;
            let id: u32 = tx.query_row(
                "INSERT INTO files(path, name_key, size, mtime_ns, hash) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(path) DO UPDATE SET size = excluded.size, mtime_ns = excluded.mtime_ns, hash = excluded.hash
                 RETURNING id",
                params![u.path, name, u.meta.size as i64, u.meta.mtime_ns, &u.hash.0[..]],
                |r| r.get(0),
            )?;
            if existed.is_none() {
                new_names.insert(name);
            }
            if let Some(p) = &u.note {
                write_note(&tx, id, &u.path, p)?;
                touched.insert(id);
            }
        }
        touched.extend(reresolve(&tx, &new_names)?);
        let outs = out_edges(&tx, &touched)?;
        tx.commit()?;
        let mut g = self.graph.write().unwrap();
        for (src, dsts) in outs {
            g.set_out(src, dsts);
        }
        Ok(())
    }

    /// Drops files from the index; links that pointed at them resolve again.
    pub fn remove(&self, paths: &[String]) -> Result<()> {
        let mut w = self.writer.lock().unwrap();
        let tx = w.transaction()?;
        let mut names = BTreeSet::new();
        let mut gone = Vec::new();
        for p in paths {
            let Some(id): Option<u32> = tx
                .query_row("SELECT id FROM files WHERE path = ?1", [p], |r| r.get(0))
                .optional()?
            else {
                continue;
            };
            clear_note(&tx, id)?;
            tx.execute("DELETE FROM files WHERE id = ?1", [id])?;
            names.insert(rnote_core::name_key(&rnote_core::note_key(p)).to_string());
            gone.push(id);
        }
        let touched = reresolve(&tx, &names)?;
        let outs = out_edges(&tx, &touched)?;
        tx.commit()?;
        let mut g = self.graph.write().unwrap();
        for id in gone {
            g.set_out(id, Vec::new());
        }
        for (src, dsts) in outs {
            g.set_out(src, dsts);
        }
        Ok(())
    }

    pub fn resolve(&self, target: &str) -> Result<Resolution> {
        self.read(|c| Ok(resolve_in(c, target)?.map_or(Resolution::Missing, |(_, r)| r)))
    }

    fn id_of(&self, c: &Connection, path: &str) -> Result<u32> {
        c.query_row("SELECT id FROM files WHERE path = ?1", [path], |r| r.get(0))
            .optional()?
            .ok_or_else(|| crate::Error::NotFound(path.to_string()))
    }

    /// Links in other notes that resolve to `path`.
    pub fn backlinks(&self, path: &str) -> Result<Vec<LinkRow>> {
        self.read(|c| {
            let id = self.id_of(c, path)?;
            links_where(c, "l.dst = ?1", id)
        })
    }

    /// Links that `path` holds, resolved or not.
    pub fn outlinks(&self, path: &str) -> Result<Vec<LinkRow>> {
        self.read(|c| {
            let id = self.id_of(c, path)?;
            links_where(c, "l.src = ?1", id)
        })
    }

    /// Files within `depth` link steps of `path`, either way.
    pub fn nearby(&self, path: &str, depth: usize) -> Result<Vec<String>> {
        self.read(|c| {
            let id = self.id_of(c, path)?;
            let ids = self.graph.read().unwrap().nearby(id, depth);
            let mut st = c.prepare_cached("SELECT path FROM files WHERE id = ?1")?;
            let mut out = Vec::with_capacity(ids.len());
            for i in ids {
                if let Some(p) = st.query_row([i], |r| r.get(0)).optional()? {
                    out.push(p);
                }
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
        self.read(|c| {
            let mut st = c.prepare(
                "SELECT id, path, size, mtime_ns, hash FROM files
                 WHERE ?1 = '' OR substr(path, 1, length(?1) + 1) = ?1 || '/' ORDER BY path",
            )?;
            let rows = st.query_map([prefix], row_of)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn search(&self, root: &Path, query: &str, limit: usize) -> Result<Vec<Hit>> {
        let q = parse_query(query);
        self.read(|c| search::run(c, root, &q, limit))
    }
}

fn clear_note(tx: &Connection, id: u32) -> rusqlite::Result<()> {
    for sql in [
        "DELETE FROM links WHERE src = ?1",
        "DELETE FROM tags WHERE file = ?1",
        "DELETE FROM headings WHERE file = ?1",
        "DELETE FROM block_ids WHERE file = ?1",
        "DELETE FROM fts WHERE rowid = ?1",
    ] {
        tx.execute(sql, [id])?;
    }
    Ok(())
}

fn write_note(tx: &Connection, id: u32, path: &str, p: &Parsed) -> rusqlite::Result<()> {
    clear_note(tx, id)?;
    let n = &p.note;
    for (ord, l) in n.links.iter().enumerate() {
        let dst = if l.target.is_empty() {
            None
        } else {
            resolve_in(tx, &l.target)?.map(|(d, _)| d)
        };
        let key = rnote_core::link_key(&l.target);
        tx.execute(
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
    for t in &n.tags {
        tx.execute(
            "INSERT OR IGNORE INTO tags(tag, file) VALUES (?1, ?2)",
            params![t.to_lowercase(), id],
        )?;
    }
    for (ord, h) in n.headings.iter().enumerate() {
        tx.execute(
            "INSERT INTO headings(file, ord, level, text, start) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, ord as i64, h.level, h.text, h.range.start as i64],
        )?;
    }
    for (bid, i) in &n.block_ids {
        let r = &n.blocks[*i].range;
        tx.execute(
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
        tx.execute(
            "INSERT INTO fts(rowid, title, body) VALUES (?1, ?2, ?3)",
            params![id, title, body],
        )?;
    }
    Ok(())
}

/// Resolves again every link whose target name is in `names`; returns the notes whose edges changed.
fn reresolve(tx: &Connection, names: &BTreeSet<String>) -> rusqlite::Result<HashSet<u32>> {
    let mut changed = HashSet::new();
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
                changed.insert(src);
            }
        }
    }
    Ok(changed)
}

fn out_edges(tx: &Connection, srcs: &HashSet<u32>) -> rusqlite::Result<Vec<(u32, Vec<u32>)>> {
    let mut st = tx.prepare_cached("SELECT dst FROM links WHERE src = ?1 AND dst IS NOT NULL")?;
    srcs.iter()
        .map(|&s| {
            let d = st
                .query_map([s], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok((s, d))
        })
        .collect()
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
