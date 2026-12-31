//! Change records and the rename journal. Every commit here is fsynced, so a
//! record exists on disk before the file change it describes.

use std::path::Path;
use std::sync::{Mutex, RwLock, TryLockError};
use std::time::{SystemTime, UNIX_EPOCH};

use rnote_core::Hash;
use rusqlite::{Connection, OptionalExtension, params};

use crate::Result;

pub(crate) fn scrub_db(c: &Connection) -> Result<()> {
    c.execute_batch("PRAGMA secure_delete=ON; VACUUM;")?;
    let busy: i64 = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    if busy != 0 {
        return Err(std::io::Error::other("Checkpoint busy. Reopen to finish the purge.").into());
    }
    Ok(())
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS changes(
    id INTEGER PRIMARY KEY,
    grp INTEGER,
    kind TEXT NOT NULL,
    path TEXT NOT NULL,
    path2 TEXT,
    tmp TEXT,
    parent BLOB,
    new BLOB,
    writer TEXT NOT NULL,
    reason TEXT,
    time_ms INTEGER NOT NULL,
    state TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS changes_state ON changes(state);
CREATE INDEX IF NOT EXISTS changes_grp ON changes(grp);
CREATE INDEX IF NOT EXISTS changes_parent ON changes(parent);
CREATE INDEX IF NOT EXISTS changes_new ON changes(new);
CREATE TABLE IF NOT EXISTS groups(id INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS journal(
    grp INTEGER PRIMARY KEY,
    old TEXT NOT NULL,
    new TEXT NOT NULL,
    notes TEXT NOT NULL,
    state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value INTEGER NOT NULL);
";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Write,
    Create,
    Delete,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Pending,
    Done,
    /// Recovery could not tell what happened; the owner resolves it in the app.
    Kept,
    /// A cancelled change that has no effect on the vault.
    Aborted,
}

fn enum_text<T: serde::Serialize>(v: T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn enum_from<T: serde::de::DeserializeOwned>(s: String) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(s.clone()))
        .map_err(|_| rusqlite::Error::InvalidColumnType(0, s, rusqlite::types::Type::Text))
}

/// Who made a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Writer {
    App,
    Agent(String),
    Outside,
}

impl Writer {
    pub fn label(&self) -> String {
        match self {
            Writer::App => "app".into(),
            Writer::Agent(a) => format!("agent:{a}"),
            Writer::Outside => "outside".into(),
        }
    }

    pub fn from_label(s: &str) -> Writer {
        match s {
            "app" => Writer::App,
            "outside" => Writer::Outside,
            s => Writer::Agent(s.strip_prefix("agent:").unwrap_or(s).to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Record {
    pub id: i64,
    pub group: Option<i64>,
    pub kind: Kind,
    pub path: String,
    /// The new path of a move.
    pub path2: Option<String>,
    /// The temporary name recovery must check before it settles this change.
    pub tmp: Option<String>,
    pub parent: Option<Hash>,
    pub new: Option<Hash>,
    pub writer: String,
    pub reason: Option<String>,
    pub time_ms: i64,
    pub state: State,
    /// Set when the record is published, after the index matches; `history` with
    /// `after` reads by it. A record without one is pending or not yet published.
    pub seq: Option<i64>,
}

/// The fields of a record that the caller chooses.
#[derive(Debug, Clone)]
pub struct NewRecord<'a> {
    pub group: Option<i64>,
    pub kind: Kind,
    pub path: &'a str,
    pub path2: Option<&'a str>,
    pub parent: Option<Hash>,
    pub new: Option<Hash>,
    pub writer: &'a Writer,
    pub reason: Option<&'a str>,
}

/// One note whose links a rename rewrites, with its text hash before and after.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JournalNote {
    pub path: String,
    pub before: Hash,
    pub after: Hash,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct JournalMove {
    pub from: String,
    pub to: String,
    /// With a hash the file only moves while it still has it.
    pub hash: Option<Hash>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JournalState {
    Running,
    Done,
    Aborted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journal {
    pub group: i64,
    pub old: String,
    pub new: String,
    /// The files that move after `old`: the highlights of a PDF or the files in the folder of a
    /// note.
    pub also: Vec<JournalMove>,
    pub notes: Vec<JournalNote>,
    pub state: JournalState,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// One indexed lookup for `last_at`: the newest record with `col` = ?1 among
/// published records by `seq`, or among unpublished final ones by ID.
fn last_at_sql(col: &str, published: bool) -> String {
    let (seq, order) = if published {
        ("seq IS NOT NULL", "seq")
    } else {
        ("seq IS NULL AND state != 'pending'", "id")
    };
    format!(
        "SELECT {COLS} FROM changes WHERE {col} = ?1 AND {seq} AND state != 'aborted'
         ORDER BY {order} DESC LIMIT 1"
    )
}

fn hash_col(v: Option<Vec<u8>>) -> Option<Hash> {
    v.and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
        .map(Hash)
}

const COLS: &str =
    "id, grp, kind, path, path2, tmp, parent, new, writer, reason, time_ms, state, seq";

fn record(r: &rusqlite::Row) -> rusqlite::Result<Record> {
    Ok(Record {
        id: r.get(0)?,
        group: r.get(1)?,
        kind: enum_from(r.get(2)?)?,
        path: r.get(3)?,
        path2: r.get(4)?,
        tmp: r.get(5)?,
        parent: hash_col(r.get(6)?),
        new: hash_col(r.get(7)?),
        writer: r.get(8)?,
        reason: r.get(9)?,
        time_ms: r.get(10)?,
        state: enum_from(r.get(11)?)?,
        seq: r.get(12)?,
    })
}

/// The next value of a counter that never goes back, also when the row that held
/// the top value is deleted. `meta.<key>` keeps the high mark.
fn next(c: &Connection, key: &str, col: &str) -> rusqlite::Result<i64> {
    let n: i64 = c.query_row(
        &format!(
            "SELECT max(coalesce((SELECT value FROM meta WHERE key = ?1), 0),
                        coalesce((SELECT max({col}) FROM changes), 0)) + 1"
        ),
        [key],
        |r| r.get(0),
    )?;
    c.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, n],
    )?;
    Ok(n)
}

fn list_after(
    c: &Connection,
    path: Option<&str>,
    after: i64,
    limit: usize,
) -> rusqlite::Result<Vec<Record>> {
    c.prepare(&format!(
        "SELECT {COLS} FROM changes WHERE seq > ?1
         AND (?2 IS NULL OR path = ?2 OR path2 = ?2) ORDER BY seq LIMIT ?3"
    ))?
    .query_map(params![after, path, limit as i64], record)?
    .collect()
}

fn page_sql(filtered: bool, published: bool) -> String {
    let (range, order) = if published {
        ("seq < ?1", "seq DESC, id DESC")
    } else {
        ("seq IS NULL AND id <= ?1", "id DESC")
    };
    let select = format!("SELECT {COLS} FROM changes WHERE {range}");
    let rows = if filtered {
        format!("{select} AND path = ?2 UNION ALL {select} AND path2 = ?2 AND path != ?2")
    } else {
        select
    };
    format!("{rows} ORDER BY {order} LIMIT ?3")
}

fn list_before(
    c: &Connection,
    path: Option<&str>,
    before: Option<&Record>,
    limit: usize,
) -> rusqlite::Result<Vec<Record>> {
    let mut rows = Vec::new();
    let seq = before.map_or(Some(i64::MAX), |r| r.seq);
    let last_id = before
        .filter(|r| r.seq.is_none())
        .map_or(Some(i64::MAX), |r| r.id.checked_sub(1));
    for (published, cursor) in [(true, seq), (false, last_id)] {
        let Some(cursor) = cursor else { continue };
        if rows.len() == limit {
            break;
        }
        let mut stmt = c.prepare_cached(&page_sql(path.is_some(), published))?;
        for row in stmt.query_map(params![cursor, path, (limit - rows.len()) as i64], record)? {
            rows.push(row?);
        }
    }
    Ok(rows)
}

/// One read snapshot of the records, from `History::snapshot`.
pub struct Snapshot<'a>(&'a Connection);

impl Snapshot<'_> {
    /// `History::list_after` in this snapshot.
    pub fn list_after(&self, path: Option<&str>, after: i64, limit: usize) -> Result<Vec<Record>> {
        Ok(list_after(self.0, path, after, limit)?)
    }

    /// `History::list_before` in this snapshot.
    pub fn list_before(
        &self,
        path: Option<&str>,
        before: Option<&Record>,
        limit: usize,
    ) -> Result<Vec<Record>> {
        Ok(list_before(self.0, path, before, limit)?)
    }
}

/// Change records a slow subscriber may fall behind by before it is told to read the history.
const EVENTS: usize = 1024;

pub struct History {
    conn: Mutex<Connection>,
    batch: RwLock<()>,
    /// The ID of each record when it becomes final, for `subscribe`.
    events: tokio::sync::broadcast::Sender<i64>,
}

impl History {
    pub fn open(db: &Path) -> Result<History> {
        let c = Connection::open(db)?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA cache_size=-1024; PRAGMA mmap_size=0;",
        )?;
        c.execute_batch(SCHEMA)?;
        let has_seq: bool = c.query_row(
            "SELECT count(*) > 0 FROM pragma_table_info('changes') WHERE name = 'seq'",
            [],
            |r| r.get(0),
        )?;
        if !has_seq {
            c.execute_batch(
                "BEGIN;
                 ALTER TABLE changes ADD COLUMN seq INTEGER;
                 UPDATE changes SET seq = id WHERE state != 'pending';
                 COMMIT;",
            )?;
        }
        // `last_at` reads the newest record of a path through these two, and they
        // serve every lookup by path, so the older one-column indexes go.
        c.execute_batch(
            "CREATE INDEX IF NOT EXISTS changes_seq ON changes(seq);
             CREATE INDEX IF NOT EXISTS changes_path_seq ON changes(path, seq);
             CREATE INDEX IF NOT EXISTS changes_path2_seq ON changes(path2, seq);
             DROP INDEX IF EXISTS changes_path;
             DROP INDEX IF EXISTS changes_path2;",
        )?;
        // A crash between a final state and its publish leaves no seq: the change
        // landed, and the start passes reindex its files.
        let tx = c.unchecked_transaction()?;
        let unseen: Vec<i64> = tx
            .prepare("SELECT id FROM changes WHERE state != 'pending' AND seq IS NULL ORDER BY id")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in unseen {
            let seq = next(&tx, "last_seq", "seq")?;
            tx.execute(
                "UPDATE changes SET seq = ?2 WHERE id = ?1",
                params![id, seq],
            )?;
        }
        tx.commit()?;
        Ok(History {
            conn: Mutex::new(c),
            batch: RwLock::new(()),
            events: tokio::sync::broadcast::channel(EVENTS).0,
        })
    }

    /// The IDs of records from now on, each sent once when it is final (not pending).
    pub fn events(&self) -> tokio::sync::broadcast::Receiver<i64> {
        self.events.subscribe()
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        Ok(f(&self.conn.lock().unwrap())?)
    }

    pub fn new_group(&self) -> Result<i64> {
        self.with(|c| {
            c.execute("INSERT INTO groups DEFAULT VALUES", [])?;
            Ok(c.last_insert_rowid())
        })
    }

    /// Writes a pending record and returns its ID.
    pub fn begin(&self, r: &NewRecord) -> Result<i64> {
        self.insert(r, State::Pending)
    }

    /// Writes a finished record, for changes the engine only saw, such as outside writes.
    pub fn record_done(&self, r: &NewRecord) -> Result<i64> {
        let id = self.record_quiet(r)?;
        self.publish()?;
        Ok(id)
    }

    /// Like `record_done`, but the caller calls `publish` once the index matches.
    pub fn record_quiet(&self, r: &NewRecord) -> Result<i64> {
        self.insert(r, State::Done)
    }

    // A failed undo can still cancel every row. The vault writer serializes changes.
    pub(crate) fn defer_publish(&self) -> std::sync::RwLockWriteGuard<'_, ()> {
        self.batch.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Gives each final record without a `seq` its `seq`, in record order, and
    /// tells subscribers, so a reader of `history` sees a record only once the
    /// caller has updated the index. A record whose publish failed goes out with
    /// the next one, so `seq` never puts a later change first. Callers hold the
    /// vault's writer lock, so no other final record waits for its index.
    pub fn publish(&self) -> Result<()> {
        if matches!(self.batch.try_read(), Err(TryLockError::WouldBlock)) {
            return Ok(());
        }
        self.publish_now()
    }

    pub(crate) fn publish_now(&self) -> Result<()> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let ids: Vec<i64> = tx
                .prepare(
                    "SELECT id FROM changes WHERE state != 'pending' AND seq IS NULL ORDER BY id",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in &ids {
                let seq = next(&tx, "last_seq", "seq")?;
                tx.execute(
                    "UPDATE changes SET seq = ?2 WHERE id = ?1",
                    params![id, seq],
                )?;
            }
            tx.commit()?;
            // Still under the lock, so events go out in seq order.
            for id in ids {
                let _ = self.events.send(id);
            }
            Ok(())
        })
    }

    /// IDs only grow, so a client never sees one ID name two records.
    fn insert(&self, r: &NewRecord, state: State) -> Result<i64> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let id = next(&tx, "last_id", "id")?;
            tx.execute(
                "INSERT INTO changes(id, grp, kind, path, path2, parent, new, writer, reason, time_ms, state)
                 VALUES (?11, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    r.group,
                    enum_text(r.kind),
                    r.path,
                    r.path2,
                    r.parent.map(|h| h.0.to_vec()),
                    r.new.map(|h| h.0.to_vec()),
                    r.writer.label(),
                    r.reason,
                    now_ms(),
                    enum_text(state),
                    id
                ],
            )?;
            tx.commit()?;
            Ok(id)
        })
    }

    /// A final state also takes a new `seq`, so a client that replays with
    /// `after` sees a record that turned final after its cursor.
    pub fn set_state(&self, id: i64, s: State) -> Result<()> {
        self.set_state_quiet(id, s)?;
        if s != State::Pending {
            self.publish()?;
        }
        Ok(())
    }

    /// Like `set_state`, but the record stays out of `history` until the caller
    /// calls `publish` once the index matches.
    pub fn set_state_quiet(&self, id: i64, s: State) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE changes SET state = ?2, seq = NULL WHERE id = ?1",
                params![id, enum_text(s)],
            )
            .map(drop)
        })
    }

    pub fn set_tmp(&self, id: i64, tmp: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE changes SET tmp = ?2 WHERE id = ?1",
                params![id, tmp],
            )
            .map(drop)
        })
    }

    pub fn keep_sealed(&self, path: &str, sealed: Hash) -> Result<()> {
        self.insert(
            &NewRecord {
                group: None,
                kind: Kind::Write,
                path,
                path2: None,
                parent: None,
                new: Some(sealed),
                writer: &Writer::App,
                reason: None,
            },
            State::Kept,
        )?;
        self.publish()
    }

    /// Removes a record of a change that never landed.
    pub fn drop_record(&self, id: i64) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM changes WHERE id = ?1", [id])
                .map(drop)
        })
    }

    pub fn get(&self, id: i64) -> Result<Option<Record>> {
        self.with(|c| {
            c.query_row(
                &format!("SELECT {COLS} FROM changes WHERE id = ?1"),
                [id],
                record,
            )
            .optional()
        })
    }

    fn query(&self, sql: &str, p: impl rusqlite::Params) -> Result<Vec<Record>> {
        self.with(|c| c.prepare(sql)?.query_map(p, record)?.collect())
    }

    pub fn pending(&self) -> Result<Vec<Record>> {
        self.query(
            &format!("SELECT {COLS} FROM changes WHERE state = 'pending' ORDER BY id"),
            [],
        )
    }

    pub(crate) fn pdf_deletes(&self, path: Option<&str>) -> Result<Vec<Record>> {
        let op = if path.is_some() { "=" } else { "LIKE" };
        // A later delete without highlights also supersedes an earlier pair.
        self.query(
            &format!(
                "SELECT {COLS} FROM changes WHERE grp IS NOT NULL AND id IN (
                 SELECT max(id) FROM changes WHERE path {op} ?1 AND kind = 'delete'
                 AND state IN ('done', 'kept') GROUP BY path)"
            ),
            [path.unwrap_or("%.pdf")],
        )
    }

    pub fn group(&self, g: i64) -> Result<Vec<Record>> {
        self.query(
            &format!("SELECT {COLS} FROM changes WHERE grp = ?1 ORDER BY id"),
            [g],
        )
    }

    pub(crate) fn abort_group(&self, group: i64) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE changes SET state = 'aborted' WHERE grp = ?1 AND state = 'done'",
                [group],
            )
            .map(drop)
        })
    }

    /// Aborted changes and unverified deletes do not block rollback.
    pub fn touched_after(
        &self,
        paths: &[&str],
        seq: i64,
        except: Option<i64>,
    ) -> Result<Option<Record>> {
        for p in paths {
            let hit = self.query(
                &format!(
                    "SELECT {COLS} FROM changes WHERE seq > ?1 AND state != 'aborted'
                     AND NOT (kind = 'delete' AND state = 'kept')
                     AND (path = ?2 OR path2 = ?2) AND (?3 IS NULL OR grp IS NOT ?3)
                     ORDER BY seq LIMIT 1"
                ),
                params![seq, p, except],
            )?;
            if let Some(r) = hit.into_iter().next() {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    /// Records newest first by `seq`, for one path (as source or move target) or for
    /// the whole vault. Records without a `seq` (pending or not yet published) come
    /// last, so the first record holds the highest `seq` there is.
    pub fn list(&self, path: Option<&str>, limit: usize) -> Result<Vec<Record>> {
        self.list_before(path, None, limit)
    }

    /// The newest final, not aborted record that names `path`, as source or target.
    /// A record whose publish failed counts, and is newer than every published
    /// one, since `publish` gives it the next `seq`.
    pub fn last_at(&self, path: &str) -> Result<Option<Record>> {
        for published in [false, true] {
            let mut last: Option<Record> = None;
            for col in ["path", "path2"] {
                let hit = self.query(&last_at_sql(col, published), [path])?;
                if let Some(r) = hit.into_iter().next() {
                    let key = |r: &Record| if published { r.seq } else { Some(r.id) };
                    if last.as_ref().is_none_or(|l| key(&r) > key(l)) {
                        last = Some(r);
                    }
                }
            }
            if last.is_some() {
                return Ok(last);
            }
        }
        Ok(None)
    }

    /// Final records after record `after`, oldest first.
    pub fn list_after(&self, path: Option<&str>, after: i64, limit: usize) -> Result<Vec<Record>> {
        self.with(|c| list_after(c, path, after, limit))
    }

    /// Like `list`, starting after `before`, the last record of the page before.
    pub fn list_before(
        &self,
        path: Option<&str>,
        before: Option<&Record>,
        limit: usize,
    ) -> Result<Vec<Record>> {
        self.with(|c| list_before(c, path, before, limit))
    }

    /// Runs `f` on one read snapshot of the records, so the pages of one request
    /// neither skip nor repeat a record that is published meanwhile.
    pub fn snapshot<T>(&self, f: impl FnOnce(&Snapshot) -> Result<T>) -> Result<T> {
        let _read = self.batch.read().unwrap_or_else(|e| e.into_inner());
        let c = self.conn.lock().unwrap();
        let tx = c.unchecked_transaction()?;
        let out = f(&Snapshot(&tx))?;
        tx.commit()?;
        Ok(out)
    }

    /// Every before and after hash in a running rename journal.
    pub fn journal_hashes(&self) -> Result<std::collections::HashSet<Hash>> {
        self.journal_hashes_for(|_| true)
    }

    pub(crate) fn journal_hashes_for(
        &self,
        include: impl Fn(&JournalNote) -> bool,
    ) -> Result<std::collections::HashSet<Hash>> {
        Ok(self
            .journal_running()?
            .into_iter()
            .flat_map(|j| j.notes)
            .filter(include)
            .flat_map(|n| [n.before, n.after])
            .collect())
    }

    pub fn journal_begin(&self, j: &Journal) -> Result<()> {
        let notes = serde_json::to_string(&(&j.also, &j.notes)).map_err(std::io::Error::other)?;
        self.with(|c| {
            c.execute(
                "INSERT INTO journal(grp, old, new, notes, state) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![j.group, j.old, j.new, notes, enum_text(j.state)],
            )
            .map(drop)
        })
    }

    pub fn journal_set(&self, group: i64, s: JournalState) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE journal SET state = ?2 WHERE grp = ?1",
                params![group, enum_text(s)],
            )
            .map(drop)
        })
    }

    pub fn journal_running(&self) -> Result<Vec<Journal>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT grp, old, new, notes FROM journal WHERE state = 'running' ORDER BY grp",
            )?;
            let mut rows = stmt.query([])?;
            let mut running = Vec::new();
            let mut invalid = Vec::new();
            while let Some(row) = rows.next()? {
                let group = row.get(0)?;
                let data = row
                    .get_ref(3)?
                    .as_str()
                    .ok()
                    .and_then(|s| serde_json::from_str(s).ok());
                if let (Ok(old), Ok(new), Some((also, notes))) = (row.get(1), row.get(2), data) {
                    running.push(Journal {
                        group,
                        old,
                        new,
                        also,
                        notes,
                        state: JournalState::Running,
                    });
                } else {
                    invalid.push(group);
                }
            }
            for group in invalid {
                eprintln!("rnote-engine: unreadable rename journal for group {group}");
                c.execute(
                    "UPDATE journal SET state = 'aborted' WHERE grp = ?1",
                    [group],
                )?;
            }
            Ok(running)
        })
    }

    pub fn add_store_bytes(&self, n: i64) -> Result<()> {
        if n == 0 {
            return Ok(());
        }
        self.with(|c| {
            c.execute(
                "INSERT INTO meta(key, value) VALUES ('store_bytes', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = max(0, value + excluded.value)",
                [n],
            )
            .map(drop)
        })
    }

    pub fn store_bytes(&self) -> Result<i64> {
        self.with(|c| {
            Ok(c.query_row(
                "SELECT value FROM meta WHERE key = 'store_bytes'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0))
        })
    }

    /// Groups or single records older than `before_ms`, oldest first, as lists of record IDs.
    /// A group counts by its newest record, so a rename group goes only as a whole,
    /// and a group with a pending or kept record never goes.
    pub fn old_units(&self, before_ms: i64) -> Result<Vec<Vec<i64>>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT coalesce(grp, -id) AS unit, max(time_ms) AS t, group_concat(id) FROM changes
                 GROUP BY unit HAVING t < ?1 AND sum(state IN ('pending', 'kept')) = 0 ORDER BY t",
            )?;
            st.query_map([before_ms], |r| {
                let ids: String = r.get(2)?;
                Ok(ids.split(',').filter_map(|s| s.parse().ok()).collect())
            })?
            .collect()
        })
    }

    /// The ID of the newest record, 0 with none.
    pub(crate) fn last_id(&self) -> Result<i64> {
        self.with(|c| c.query_row("SELECT ifnull(max(id), 0) FROM changes", [], |r| r.get(0)))
    }

    pub(crate) fn scrub(&self) -> Result<()> {
        scrub_db(&self.conn.lock().unwrap())
    }

    pub fn delete_records(&self, ids: &[i64]) -> Result<()> {
        let mut c = self.conn.lock().unwrap();
        let tx = c.transaction()?;
        for id in ids {
            tx.execute("DELETE FROM changes WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_store_bytes(&self, n: i64) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO meta(key, value) VALUES ('store_bytes', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [n],
            )
            .map(drop)
        })
    }

    /// True when a record uses `h` as its parent or new text.
    pub fn uses(&self, h: &Hash) -> Result<bool> {
        let b = h.0.to_vec();
        self.with(|c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM changes WHERE parent = ?1) OR EXISTS(SELECT 1 FROM changes WHERE new = ?1)",
                [b],
                |r| r.get(0),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_that_turns_final_late_is_replayed() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Outside;
        let rec = NewRecord {
            group: None,
            kind: Kind::Write,
            path: "a.md",
            path2: None,
            parent: None,
            new: None,
            writer: &w,
            reason: None,
        };
        let slow = h.begin(&rec).unwrap();
        let fast = h.record_done(&rec).unwrap();
        let seen = h.list_after(None, 0, 10).unwrap();
        assert_eq!(seen.iter().map(|r| r.id).collect::<Vec<_>>(), [fast]);
        let cursor = seen[0].seq.unwrap();
        h.set_state(slow, State::Done).unwrap();
        let later = h.list_after(None, cursor, 10).unwrap();
        assert_eq!(later.iter().map(|r| r.id).collect::<Vec<_>>(), [slow]);
    }

    fn write_rec(w: &Writer) -> NewRecord<'_> {
        NewRecord {
            group: None,
            kind: Kind::Write,
            path: "a.md",
            path2: None,
            parent: None,
            new: None,
            writer: w,
            reason: None,
        }
    }

    #[test]
    fn history_pages_seek_both_move_paths_and_match_the_scan() {
        let h = History::open(Path::new(":memory:")).unwrap();
        let paths = ["a/0.md", "a0/.md", "é/文.md"];
        let mut seed = 14_u64;
        let mut pick = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            paths[(seed >> 32) as usize % paths.len()]
        };
        h.with(|db| {
            for id in 1..=257 {
                let seq = (id % 5 != 0).then_some((id * 17) % 257 + 1);
                let to = (id % 3 != 0).then(&mut pick);
                db.execute(
                    "INSERT INTO changes(kind,path,path2,writer,time_ms,state,seq)
                     VALUES(?1,?2,?3,'app',42,?4,?5)",
                    params![
                        if to.is_some() { "move" } else { "write" },
                        pick(),
                        to,
                        if seq.is_some() { "done" } else { "pending" },
                        seq
                    ],
                )?;
            }
            Ok(())
        })
        .unwrap();
        for path in [None, Some(paths[0]), Some(paths[2]), Some("missing")] {
            let expected = h
                .query(
                    &format!(
                        "SELECT {COLS} FROM changes
                         WHERE (CASE WHEN ?1 IS NULL THEN seq IS NULL AND id < ?2
                                ELSE seq < ?1 OR seq IS NULL END)
                         AND (?3 IS NULL OR path = ?3 OR path2 = ?3)
                         ORDER BY seq IS NULL, seq DESC, id DESC LIMIT ?4"
                    ),
                    params![i64::MAX, i64::MAX, path, 500],
                )
                .unwrap();
            let mut actual = Vec::new();
            loop {
                let page = h.list_before(path, actual.last(), 7).unwrap();
                if page.is_empty() {
                    break;
                }
                actual.extend(page);
                assert!(actual.len() <= expected.len());
            }
            assert_eq!(actual, expected);
            for published in [true, false] {
                let sql = page_sql(path.is_some(), published);
                let plan = h
                    .with(|db| {
                        db.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?
                            .query_map(params![100, path, 7], |r| r.get::<_, String>(3))?
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                    .unwrap();
                assert!(
                    plan.iter()
                        .all(|line| !line.contains("SCAN") && !line.contains("TEMP B-TREE")),
                    "{plan:?}"
                );
            }
        }
    }

    #[test]
    fn the_newest_record_is_the_one_with_the_highest_seq() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Outside;
        let slow = h.begin(&write_rec(&w)).unwrap();
        let fast = h.record_done(&write_rec(&w)).unwrap();
        h.set_state(slow, State::Done).unwrap();
        let open = h.begin(&write_rec(&w)).unwrap();
        let ids: Vec<i64> = h.list(None, 10).unwrap().iter().map(|r| r.id).collect();
        assert_eq!(ids, [slow, fast, open], "by seq, a pending record last");
        let top = h.list(None, 1).unwrap();
        assert_eq!(top[0].seq, h.get(slow).unwrap().unwrap().seq);
        let two: Vec<i64> = h
            .list_before(None, Some(&top[0]), 5)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(two, [fast, open], "a page goes on after its last row");
    }

    #[test]
    fn a_final_record_is_hidden_until_it_is_published() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Outside;
        let quiet = h.record_quiet(&write_rec(&w)).unwrap();
        let slow = h.begin(&write_rec(&w)).unwrap();
        h.set_state_quiet(slow, State::Done).unwrap();
        assert!(h.list_after(None, 0, 10).unwrap().is_empty());
        assert_eq!(h.list(None, 10).unwrap()[0].seq, None);
        h.publish().unwrap();
        let seen: Vec<i64> = h
            .list_after(None, 0, 10)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(seen, [quiet, slow], "in record order");
    }

    #[test]
    fn a_record_whose_publish_failed_goes_out_before_any_later_record() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Outside;
        let mut rx = h.events();
        // The publish after this record failed, as if the database refused it.
        let first = h.record_quiet(&write_rec(&w)).unwrap();
        let later = h.record_done(&write_rec(&w)).unwrap();
        let seen: Vec<i64> = h
            .list_after(None, 0, 10)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(seen, [first, later]);
        assert_eq!(
            (rx.try_recv().unwrap(), rx.try_recv().unwrap()),
            (first, later)
        );
        h.publish().unwrap();
        let seq = |id| h.get(id).unwrap().unwrap().seq.unwrap();
        assert!(seq(first) < seq(later), "a second publish changes nothing");
    }

    #[test]
    fn the_pages_of_one_snapshot_miss_no_record_published_between_them() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Outside;
        let quiet = h.record_quiet(&write_rec(&w)).unwrap();
        let old = h.record_done(&write_rec(&w)).unwrap();
        let pages = std::thread::scope(|s| {
            h.snapshot(|snap| {
                let first = snap.list_before(None, None, 1)?;
                // A write that lands between the pages waits for the snapshot.
                let late = s.spawn(|| h.record_done(&write_rec(&w)).unwrap());
                std::thread::sleep(std::time::Duration::from_millis(50));
                assert!(!late.is_finished());
                let second = snap.list_before(None, first.last(), 10)?;
                Ok([first, second].concat())
            })
            .unwrap()
        });
        let ids: Vec<i64> = pages.iter().map(|r| r.id).collect();
        assert_eq!(ids, [old, quiet], "as the database stood at the first page");
        assert_eq!(h.list(None, 10).unwrap().len(), 3);
    }

    #[test]
    fn a_record_left_unpublished_by_a_crash_turns_visible_at_open() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Outside;
        let done = h.record_done(&write_rec(&w)).unwrap();
        let quiet = h.record_quiet(&write_rec(&w)).unwrap();
        let open = h.begin(&write_rec(&w)).unwrap();
        drop(h);
        let h = History::open(&d.path().join("h.db")).unwrap();
        let seen: Vec<i64> = h
            .list_after(None, 0, 10)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(seen, [done, quiet]);
        assert_eq!(h.get(open).unwrap().unwrap().seq, None);
    }

    #[test]
    fn the_last_record_at_a_path_counts_one_whose_publish_failed() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Outside;
        let moved = NewRecord {
            kind: Kind::Move,
            path: "b.md",
            path2: Some("a.md"),
            ..write_rec(&w)
        };
        let done = h.record_done(&moved).unwrap();
        assert_eq!(h.last_at("a.md").unwrap().unwrap().id, done, "as a target");
        let quiet = h.record_quiet(&write_rec(&w)).unwrap();
        let open = h.begin(&write_rec(&w)).unwrap();
        let gone = h.begin(&write_rec(&w)).unwrap();
        h.set_state(gone, State::Aborted).unwrap();
        assert_eq!(h.last_at("a.md").unwrap().unwrap().id, quiet);
        h.set_state_quiet(open, State::Done).unwrap();
        assert_eq!(h.last_at("a.md").unwrap().unwrap().id, open);
        h.publish().unwrap();
        assert_eq!(h.last_at("a.md").unwrap().unwrap().id, open);
        assert!(h.last_at("c.md").unwrap().is_none());
    }

    #[test]
    fn the_last_record_at_a_path_is_read_through_an_index() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        for col in ["path", "path2"] {
            for published in [false, true] {
                let sql = last_at_sql(col, published);
                let plan: Vec<String> = h
                    .with(|c| {
                        c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?
                            .query_map(["a.md"], |r| r.get::<_, String>(3))?
                            .collect()
                    })
                    .unwrap();
                let want = format!("USING INDEX changes_{col}_seq ({col}=? AND seq");
                assert!(
                    plan.len() == 1 && plan[0].starts_with("SEARCH") && plan[0].contains(&want),
                    "{col} published={published}: {plan:?}"
                );
            }
        }
    }

    #[test]
    fn an_id_is_never_used_twice() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Outside;
        let rec = NewRecord {
            group: None,
            kind: Kind::Write,
            path: "a.md",
            path2: None,
            parent: None,
            new: None,
            writer: &w,
            reason: None,
        };
        let a = h.record_done(&rec).unwrap();
        let b = h.begin(&rec).unwrap();
        h.drop_record(b).unwrap();
        let c = h.record_done(&rec).unwrap();
        h.delete_records(&[a, c]).unwrap();
        drop(h);
        let h = History::open(&d.path().join("h.db")).unwrap();
        let e = h.record_done(&rec).unwrap();
        assert!(a < b && b < c && c < e, "{a} {b} {c} {e}");
    }

    #[test]
    fn records_and_journal_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let h = History::open(&d.path().join("h.db")).unwrap();
        let w = Writer::Agent("codex".into());
        let g = h.new_group().unwrap();
        let id = h
            .begin(&NewRecord {
                group: Some(g),
                kind: Kind::Move,
                path: "a.md",
                path2: Some("b.md"),
                parent: Some(rnote_core::hash(b"x")),
                new: None,
                writer: &w,
                reason: Some("tidy"),
            })
            .unwrap();
        assert_eq!(h.pending().unwrap().len(), 1);
        h.set_tmp(id, ".rnote-mv-1").unwrap();
        h.set_state(id, State::Done).unwrap();
        let r = h.get(id).unwrap().unwrap();
        assert_eq!(
            (r.kind, r.state, r.writer.as_str()),
            (Kind::Move, State::Done, "agent:codex")
        );
        assert_eq!(r.tmp.as_deref(), Some(".rnote-mv-1"));
        assert_eq!(h.list(Some("b.md"), 10).unwrap().len(), 1);
        let j = Journal {
            group: g,
            old: "a.md".into(),
            new: "b.md".into(),
            also: vec![JournalMove {
                from: "a/x.md".into(),
                to: "b/x.md".into(),
                hash: None,
            }],
            notes: vec![JournalNote {
                path: "c.md".into(),
                before: rnote_core::hash(b"1"),
                after: rnote_core::hash(b"2"),
            }],
            state: JournalState::Running,
        };
        h.journal_begin(&j).unwrap();
        assert_eq!(h.journal_running().unwrap(), [j]);
        h.journal_set(g, JournalState::Done).unwrap();
        assert!(h.journal_running().unwrap().is_empty());
        assert_eq!(h.old_units(i64::MAX).unwrap(), [vec![id]]);
    }
}
