//! sqlite. calls block, so use spawn_blocking from async code
use std::fs::{DirBuilder, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Ms;
use crate::docker::LogLine;
use crate::model::{Incident, Kind, Minute, Settings, Usual};

const INSERT_MINUTE: &str =
    "INSERT OR REPLACE INTO minutes (project, at, mem, cpu, ms, slow) VALUES (?, ?, ?, ?, ?, ?)";
const DAY: Ms = 24 * 60 * 60_000;
const KEEP_MINUTES: Ms = 7 * DAY;
const KEEP_INCIDENTS: Ms = 14 * DAY;
/// per project, so one crash loop doesn't push out the rest
const MAX_INCIDENTS: u32 = 50;
pub const SESSION_LIFE: Ms = 30 * DAY;
pub const COLORS: u8 = 5;

pub type Result<T> = std::result::Result<T, StoreError>;
pub type StoreError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone)]
pub struct Store(Arc<Inner>);

struct Inner {
    dir: PathBuf,
    db: Mutex<Connection>,
    read_only: AtomicBool,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        let dir = dir.to_path_buf();
        match Self::open_connection_rw(&dir) {
            Ok(db) => Ok(Self(Arc::new(Inner { dir, db: Mutex::new(db), read_only: AtomicBool::new(false) }))),
            Err(error) if no_room(&error) => {
                let db = Self::open_connection_ro(&dir.join("blups.db")).map_err(|_| error)?;
                eprintln!("blups: the disk is full or can't be written. retrying until space is available.");
                Ok(Self(Arc::new(Inner { dir, db: Mutex::new(db), read_only: AtomicBool::new(true) })))
            }
            Err(error) => Err(error),
        }
    }

    pub fn is_read_only(&self) -> bool {
        self.0.read_only.load(Ordering::Acquire)
    }

    /// retries opening read-write and probes a real page write before swapping
    pub fn try_reopen_writable(&self) -> bool {
        if !self.is_read_only() {
            return false;
        }
        let Ok(new_db) = Self::open_connection_rw(&self.0.dir) else { return false };
        let version: i64 = match new_db.pragma_query_value(None, "user_version", |row| row.get(0)) {
            Ok(v) => v,
            Err(_) => return false,
        };
        if new_db.pragma_update(None, "user_version", version).is_err() {
            return false;
        }
        if end_left_open_in(&new_db).is_err() {
            return false;
        }
        let mut db = self.db();
        if !self.is_read_only() {
            return false;
        }
        *db = new_db;
        self.0.read_only.store(false, Ordering::Release);
        true
    }

    /// immutable, a normal open needs space for the journal
    fn open_connection_ro(path: &Path) -> Result<Connection> {
        let path = path.to_str().ok_or("the folder's name is not text")?;
        let path = path.replace('%', "%25").replace('?', "%3f").replace('#', "%23");
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        let db = Connection::open_with_flags(format!("file:{path}?immutable=1"), flags)?;
        db.pragma_update(None, "temp_store", "MEMORY")?;
        db.query_row("SELECT count(*) FROM projects", [], |_| Ok(()))?;
        Ok(db)
    }

    fn open_connection_rw(dir: &Path) -> Result<Connection> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        let path = dir.join("blups.db");
        // sqlite copies this mode to its journal files
        let file = OpenOptions::new().create(true).append(true).mode(0o600).open(&path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;

        let db = Connection::open(path)?;
        db.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.pragma_update(None, "cache_size", -512)?;
        db.pragma_update(None, "temp_store", "MEMORY")?;
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version == 0 {
            db.execute_batch(SCHEMA)?;
        }
        if version < 2 {
            db.execute_batch(ADD_READ)?;
        }
        if version < 3 {
            db.execute_batch(ADD_MINUTES_MS_INDEX)?;
        }
        Ok(db)
    }

    /// incidents still open from the last run. use the last saved minute as the end
    pub fn end_left_open(&self) -> Result<()> {
        end_left_open_in(&self.db())
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.0.db.lock().unwrap()
    }

    pub fn add_minutes(&self, minutes: &[(String, Minute)]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        {
            let mut insert = tx.prepare_cached(INSERT_MINUTE)?;
            for (project, m) in minutes {
                insert.execute(params![project, m.at, m.mem as i64, m.cpu, m.ms, m.slow])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn minutes(&self, project: &str, since: Ms) -> Result<Vec<Minute>> {
        let db = self.db();
        let mut query =
            db.prepare_cached("SELECT at, mem, cpu, ms, slow FROM minutes WHERE project = ? AND at >= ? ORDER BY at")?;
        let rows = query.query_map(params![project, since], |row| {
            Ok(Minute {
                at: row.get(0)?,
                mem: row.get::<_, i64>(1)? as u64,
                cpu: row.get(2)?,
                ms: row.get(3)?,
                slow: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// one minute = two checks
    pub fn usual(&self, project: &str) -> Result<Usual> {
        let db = self.db();
        let minutes: u32 = db
            .prepare_cached("SELECT count(*) FROM minutes WHERE project = ? AND ms IS NOT NULL")?
            .query_row([project], |row| row.get(0))?;
        let ms = db
            .prepare_cached("SELECT ms FROM minutes WHERE project = ? AND ms IS NOT NULL ORDER BY ms LIMIT 1 OFFSET ?")?
            .query_row(params![project, minutes / 2], |row| row.get(0))
            .optional()?;
        Ok(Usual { ms, checks: minutes * 2 })
    }

    /// after a url change
    pub fn forget_speed(&self, project: &str) -> Result<()> {
        self.db().execute("UPDATE minutes SET ms = NULL, slow = 0 WHERE project = ? AND ms IS NOT NULL", [project])?;
        Ok(())
    }

    pub fn settings(&self, project: &str) -> Result<Settings> {
        let found = self
            .db()
            .prepare_cached("SELECT name, url, color, hidden FROM projects WHERE key = ?")?
            .query_row([project], |row| {
                Ok(Settings { name: row.get(0)?, url: row.get(1)?, color: row.get(2)?, hidden: row.get(3)? })
            })
            .optional()?;
        Ok(found.unwrap_or_default())
    }

    pub fn set_settings(&self, project: &str, s: &Settings) -> Result<()> {
        self.update_settings(project, |old| *old = s.clone())?;
        Ok(())
    }

    /// read-modify-write inside one transaction; returns `(old, new, palette)`
    pub fn update_settings(&self, project: &str, edit: impl FnOnce(&mut Settings)) -> Result<(Settings, Settings, u8)> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let palette = palette_in(&tx, project)?;
        let old = tx
            .prepare_cached("SELECT name, url, color, hidden FROM projects WHERE key = ?")?
            .query_row([project], |row| {
                Ok(Settings { name: row.get(0)?, url: row.get(1)?, color: row.get(2)?, hidden: row.get(3)? })
            })
            .optional()?
            .unwrap_or_default();
        let mut new = old.clone();
        edit(&mut new);
        tx.execute(
            "UPDATE projects SET name = ?, url = ?, color = ?, hidden = ? WHERE key = ?",
            params![new.name, new.url, new.color, new.hidden, project],
        )?;
        tx.commit()?;
        Ok((old, new, palette))
    }

    pub fn hidden(&self) -> Result<Vec<String>> {
        self.names("SELECT key FROM projects WHERE hidden ORDER BY key")
    }

    /// new projects get the least used color
    pub fn palette(&self, project: &str) -> Result<u8> {
        palette_in(&self.db(), project)
    }

    pub fn save_incident(&self, i: &Incident) -> Result<()> {
        let lines = if i.lines.is_empty() { None } else { Some(cbor(&i.lines)?) };
        self.db().execute(
            "INSERT INTO incidents (id, project, kind, start, end, count, container, exit_code, oom, lines)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET end = excluded.end, count = excluded.count,
                container = excluded.container, exit_code = excluded.exit_code, oom = excluded.oom,
                lines = coalesce(excluded.lines, lines)",
            params![i.id, i.project, i.kind as u8, i.start, i.end, i.count, i.container, i.exit_code, i.oom, lines],
        )?;
        Ok(())
    }

    pub fn set_lines(&self, id: i64, lines: &[LogLine]) -> Result<()> {
        self.db().execute("UPDATE incidents SET lines = ? WHERE id = ?", params![cbor(&lines)?, id])?;
        Ok(())
    }

    pub fn mark_read(&self, id: i64) -> Result<()> {
        self.db().execute("UPDATE incidents SET read = 1 WHERE id = ?", [id])?;
        Ok(())
    }

    pub fn end_incident(&self, id: i64, at: Ms) -> Result<()> {
        self.db().execute("UPDATE incidents SET end = ? WHERE id = ?", params![at, id])?;
        Ok(())
    }

    pub fn incidents(&self, project: &str) -> Result<Vec<Incident>> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "SELECT id, project, kind, start, end, count, container, exit_code, oom, read, NULL
             FROM incidents WHERE project = ? ORDER BY start DESC, id DESC",
        )?;
        let mut rows = query.query([project])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(incident(row)?);
        }
        Ok(found)
    }

    pub fn incident(&self, id: i64) -> Result<Option<Incident>> {
        let db = self.db();
        let mut query = db.prepare_cached(
            "SELECT id, project, kind, start, end, count, container, exit_code, oom, read, lines
             FROM incidents WHERE id = ?",
        )?;
        let mut rows = query.query([id])?;
        rows.next()?.map(incident).transpose()
    }

    pub fn last_incident(&self) -> Result<i64> {
        Ok(self.db().query_row("SELECT coalesce(max(id), 0) FROM incidents", [], |row| row.get(0))?)
    }

    pub fn projects_with_incidents(&self) -> Result<Vec<String>> {
        self.names("SELECT DISTINCT project FROM incidents ORDER BY project")
    }

    fn names(&self, sql: &str) -> Result<Vec<String>> {
        let db = self.db();
        let mut query = db.prepare_cached(sql)?;
        Ok(query.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn secret(&self, name: &str) -> Result<Option<String>> {
        Ok(self.db().query_row("SELECT value FROM secrets WHERE name = ?", [name], |row| row.get(0)).optional()?)
    }

    pub fn set_secret(&self, name: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(value) => {
                self.db().execute("INSERT OR REPLACE INTO secrets (name, value) VALUES (?, ?)", [name, value])?
            }
            None => self.db().execute("DELETE FROM secrets WHERE name = ?", [name])?,
        };
        Ok(())
    }

    pub fn set_secrets(&self, pairs: &[(&str, Option<&str>)]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        {
            let mut put = tx.prepare_cached("INSERT OR REPLACE INTO secrets (name, value) VALUES (?, ?)")?;
            let mut del = tx.prepare_cached("DELETE FROM secrets WHERE name = ?")?;
            for (name, value) in pairs {
                match value {
                    Some(value) => put.execute([*name, *value])?,
                    None => del.execute([*name])?,
                };
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn add_session(&self, hash: &[u8], now: Ms) -> Result<()> {
        self.db().execute("INSERT OR IGNORE INTO sessions (hash, created) VALUES (?, ?)", params![hash, now])?;
        Ok(())
    }

    pub fn has_session(&self, hash: &[u8], now: Ms) -> Result<bool> {
        Ok(self
            .db()
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM sessions WHERE hash = ? AND created > ?)")?
            .query_row(params![hash, now - SESSION_LIFE], |row| row.get(0))?)
    }

    pub fn remove_session(&self, hash: &[u8]) -> Result<()> {
        self.db().execute("DELETE FROM sessions WHERE hash = ?", [hash])?;
        Ok(())
    }

    pub fn remove_other_sessions(&self, hash: &[u8]) -> Result<()> {
        self.db().execute("DELETE FROM sessions WHERE hash != ?", [hash])?;
        Ok(())
    }

    pub fn clear_sessions(&self) -> Result<()> {
        self.db().execute("DELETE FROM sessions", [])?;
        Ok(())
    }

    pub fn tidy(&self, now: Ms) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM minutes WHERE at < ?", [now - KEEP_MINUTES])?;
        tx.execute(
            "DELETE FROM incidents WHERE start < ?
                OR id IN (SELECT id FROM (SELECT id, row_number() OVER
                    (PARTITION BY project ORDER BY start DESC, id DESC) AS place FROM incidents) WHERE place > ?)",
            params![now - KEEP_INCIDENTS, MAX_INCIDENTS],
        )?;
        tx.execute("DELETE FROM sessions WHERE created <= ?", [now - SESSION_LIFE])?;
        tx.execute(
            "DELETE FROM projects WHERE coalesce(name, url, color, hidden) IS NULL
                AND key NOT IN (SELECT project FROM minutes) AND key NOT IN (SELECT project FROM incidents)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }
}

const SCHEMA: &str = "
BEGIN;
CREATE TABLE minutes (
    project TEXT NOT NULL, at INTEGER NOT NULL, mem INTEGER NOT NULL, cpu REAL NOT NULL, ms INTEGER,
    slow INTEGER NOT NULL, PRIMARY KEY (project, at)
) WITHOUT ROWID;
CREATE TABLE projects (
    key TEXT PRIMARY KEY, palette INTEGER NOT NULL, name TEXT, url TEXT, color INTEGER, hidden INTEGER
) WITHOUT ROWID;
CREATE TABLE incidents (
    id INTEGER PRIMARY KEY, project TEXT NOT NULL, kind INTEGER NOT NULL, start INTEGER NOT NULL, end INTEGER,
    count INTEGER NOT NULL, container TEXT, exit_code INTEGER, oom INTEGER NOT NULL, lines BLOB
);
CREATE INDEX incidents_by_project ON incidents (project, start);
CREATE TABLE secrets (name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE sessions (hash BLOB PRIMARY KEY, created INTEGER NOT NULL) WITHOUT ROWID;
PRAGMA user_version = 1;
COMMIT;";

/// new files run this too, they start at version 1
const ADD_READ: &str = "
BEGIN;
ALTER TABLE incidents ADD COLUMN read INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version = 2;
COMMIT;";

const ADD_MINUTES_MS_INDEX: &str = "
BEGIN;
CREATE INDEX IF NOT EXISTS minutes_ms ON minutes (project, ms) WHERE ms IS NOT NULL;
PRAGMA user_version = 3;
COMMIT;";

fn end_left_open_in(db: &Connection) -> Result<()> {
    db.execute(
        "UPDATE incidents SET end = max(start, coalesce(
            (SELECT max(at) FROM minutes WHERE minutes.project = incidents.project), 0)) WHERE end IS NULL",
        [],
    )?;
    Ok(())
}

fn palette_in(db: &Connection, project: &str) -> Result<u8> {
    let find = || {
        db.prepare_cached("SELECT palette FROM projects WHERE key = ?")?
            .query_row([project], |row| row.get(0))
            .optional()
    };
    if let Some(color) = find()? {
        return Ok(color);
    }
    let mut used = [0u32; COLORS as usize];
    let mut query = db.prepare_cached("SELECT palette, count(*) FROM projects GROUP BY palette")?;
    for row in query.query_map([], |row| Ok((row.get::<_, u8>(0)?, row.get(1)?)))? {
        let (color, count) = row?;
        if let Some(slot) = used.get_mut(color as usize) {
            *slot = count;
        }
    }
    let color = (0..COLORS).min_by_key(|color| used[*color as usize]).unwrap_or(0);
    db.execute("INSERT INTO projects (key, palette) VALUES (?, ?)", params![project, color])?;
    Ok(color)
}

fn no_room(error: &StoreError) -> bool {
    use ErrorCode::{CannotOpen, DiskFull, ReadOnly, SystemIoFailure};
    use std::io::ErrorKind::{PermissionDenied, ReadOnlyFilesystem, StorageFull};
    let sqlite = error.downcast_ref::<rusqlite::Error>().and_then(rusqlite::Error::sqlite_error_code);
    let io = error.downcast_ref::<std::io::Error>().map(std::io::Error::kind);
    matches!(sqlite, Some(CannotOpen | DiskFull | ReadOnly | SystemIoFailure))
        || matches!(io, Some(PermissionDenied | ReadOnlyFilesystem | StorageFull))
}

fn incident(row: &Row) -> Result<Incident> {
    Ok(Incident {
        id: row.get(0)?,
        project: row.get(1)?,
        kind: match row.get::<_, u8>(2)? {
            0 => Kind::Crash,
            1 => Kind::NotAnswering,
            2 => Kind::Slow,
            _ => Kind::RamJump,
        },
        start: row.get(3)?,
        end: row.get(4)?,
        count: row.get(5)?,
        container: row.get(6)?,
        exit_code: row.get(7)?,
        oom: row.get(8)?,
        read: row.get(9)?,
        lines: from_cbor(row.get(10)?)?,
    })
}

fn cbor(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out)?;
    Ok(out)
}

fn from_cbor<T: DeserializeOwned + Default>(bytes: Option<Vec<u8>>) -> Result<T> {
    Ok(match bytes {
        Some(bytes) => ciborium::from_reader(bytes.as_slice())?,
        None => T::default(),
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const NOW: Ms = 1_800_000_000_000;

    fn open() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("data")).unwrap();
        (dir, store)
    }

    fn add_minute(store: &Store, project: &str, m: Minute) -> Result<()> {
        store.add_minutes(&[(project.to_string(), m)])
    }

    fn minute(at: Ms, ms: Option<u32>) -> Minute {
        Minute { at, mem: 540_000_000, cpu: 12.5, ms, slow: ms.is_some_and(|ms| ms > 500) }
    }

    fn incident(id: i64, start: Ms) -> Incident {
        Incident {
            id,
            project: "my forum/über 🫙".into(),
            kind: Kind::Crash,
            start,
            end: None,
            count: 1,
            container: Some("web".into()),
            exit_code: Some(137),
            oom: true,
            read: false,
            lines: vec![LogLine { at: start, container: "web".into(), err: true, text: "oh nö".into(), cut: false }],
        }
    }

    #[test]
    fn incident_round_trip() {
        let (_dir, store) = open();
        let saved = incident(NOW, NOW);
        store.save_incident(&saved).unwrap();
        assert_eq!(store.incident(NOW).unwrap(), Some(saved.clone()));
        assert_eq!(store.incident(1).unwrap(), None);
        let short = Incident { lines: vec![], ..saved.clone() };
        assert_eq!(store.incidents(&saved.project).unwrap(), [short]);
        assert_eq!(store.projects_with_incidents().unwrap(), [saved.project]);
    }

    #[test]
    fn a_repeated_crash_keeps_the_first_lines() {
        let (_dir, store) = open();
        let mut again = incident(NOW, NOW);
        store.save_incident(&Incident { lines: vec![], ..again.clone() }).unwrap();
        store.set_lines(NOW, &again.lines).unwrap();
        store.save_incident(&Incident { count: 20, exit_code: Some(1), lines: vec![], ..again.clone() }).unwrap();
        store.end_incident(NOW, NOW + 5).unwrap();
        (again.count, again.exit_code, again.end) = (20, Some(1), Some(NOW + 5));
        assert_eq!(store.incident(NOW).unwrap(), Some(again));
        assert_eq!(store.projects_with_incidents().unwrap().len(), 1);
    }

    #[test]
    fn a_read_incident_stays_read() {
        let (dir, store) = open();
        for id in [NOW, NOW + 1] {
            store.save_incident(&incident(id, id)).unwrap();
        }
        store.mark_read(NOW).unwrap();
        // a crash loop saves the same incident again
        store.save_incident(&Incident { count: 2, ..incident(NOW, NOW) }).unwrap();
        drop(store);
        let store = Store::open(&dir.path().join("data")).unwrap();
        let read: Vec<_> = store.incidents(&incident(1, 1).project).unwrap().iter().map(|i| (i.id, i.read)).collect();
        assert_eq!(read, [(NOW + 1, false), (NOW, true)]);
        assert!(store.incident(NOW).unwrap().unwrap().read);
    }

    #[test]
    fn a_file_from_before_read_incidents_is_brought_up_to_date() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("blups.db")).unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute("INSERT INTO incidents (id, project, kind, start, count, oom) VALUES (7, 'gitea', 0, 1, 1, 0)", [])
            .unwrap();
        drop(db);
        for _ in 0..2 {
            let store = Store::open(dir.path()).unwrap();
            let found = store.incidents("gitea").unwrap();
            assert_eq!((found.len(), found[0].id, found[0].read), (1, 7, false));
        }
    }

    #[test]
    fn incidents_left_open_are_closed_on_the_next_start() {
        let (dir, store) = open();
        store.save_incident(&incident(NOW, NOW)).unwrap();
        add_minute(&store, &incident(1, 1).project, minute(NOW + 60_000, None)).unwrap();
        drop(store);
        let store = Store::open(&dir.path().join("data")).unwrap();
        // no cleanup in open, `blups set-password` runs next to a live blups
        assert_eq!(store.incident(NOW).unwrap().unwrap().end, None);
        store.end_left_open().unwrap();
        assert_eq!(store.incident(NOW).unwrap().unwrap().end, Some(NOW + 60_000));
    }

    #[test]
    fn tidy() {
        let (_dir, store) = open();
        const DAY: Ms = 24 * 60 * 60_000;
        for days in [6, 8] {
            add_minute(&store, "gitea", minute(NOW - days * DAY, None)).unwrap();
        }
        store.save_incident(&incident(1, NOW - 15 * DAY)).unwrap();
        store.save_incident(&incident(2, NOW - 13 * DAY)).unwrap();
        store.tidy(NOW).unwrap();
        assert_eq!(store.minutes("gitea", 0).unwrap(), [minute(NOW - 6 * DAY, None)]);
        assert_eq!((store.incident(1).unwrap(), store.incident(2).unwrap().is_some()), (None, true));

        store.save_incident(&Incident { project: "quiet".into(), ..incident(3, NOW - 13 * DAY) }).unwrap();
        for n in 0..205 {
            store.save_incident(&incident(1000 + n, NOW - 1000 + n)).unwrap();
        }
        store.tidy(NOW).unwrap();
        let kept = store.incidents(&incident(1, 1).project).unwrap();
        assert_eq!((kept.len(), kept[0].id, kept[49].id), (50, 1204, 1155));
        assert_eq!(
            store.incidents("quiet").unwrap().len(),
            1,
            "a project that keeps crashing takes nothing from others"
        );
    }

    #[test]
    fn usual() {
        let (_dir, store) = open();
        assert_eq!(store.usual("gitea").unwrap(), Usual { ms: None, checks: 0 });
        for (n, ms) in [Some(100), None, Some(900), Some(80)].into_iter().enumerate() {
            add_minute(&store, "gitea", minute(NOW + n as Ms, ms)).unwrap();
        }
        add_minute(&store, "other", minute(NOW, Some(5))).unwrap();
        assert_eq!(store.usual("gitea").unwrap(), Usual { ms: Some(100), checks: 6 }, "two checks a minute");
    }

    #[test]
    fn forget_speed() {
        let (_dir, store) = open();
        add_minute(&store, "gitea", minute(NOW, Some(900))).unwrap();
        add_minute(&store, "discourse", minute(NOW, Some(900))).unwrap();
        store.forget_speed("gitea").unwrap();
        assert_eq!(store.minutes("gitea", 0).unwrap(), [minute(NOW, None)]);
        assert_eq!(store.minutes("discourse", 0).unwrap(), [minute(NOW, Some(900))]);
    }

    #[test]
    fn palette_is_stable() {
        let (dir, store) = open();
        let names = ["a", "b", "c", "d", "e", "f"];
        let given = names.map(|name| store.palette(name).unwrap());
        assert_eq!(given, [0, 1, 2, 3, 4, 0]);
        drop(store);
        let store = Store::open(&dir.path().join("data")).unwrap();
        assert_eq!(names.map(|name| store.palette(name).unwrap()), given);
        assert_eq!(store.palette("g").unwrap(), 1);
    }

    #[test]
    fn settings_round_trip() {
        let (_dir, store) = open();
        assert_eq!(store.settings("gitea").unwrap(), Settings::default());
        let own = Settings { name: Some("Gitea".into()), url: None, color: Some(3), hidden: Some(true) };
        store.set_settings("gitea", &own).unwrap();
        assert_eq!(store.settings("gitea").unwrap(), own);
        assert_eq!(store.hidden().unwrap(), ["gitea"]);
        // settings survive the project, empty rows don't
        store.palette("gone").unwrap();
        store.tidy(NOW).unwrap();
        assert_eq!(store.settings("gitea").unwrap(), own);
        assert_eq!(store.palette("new").unwrap(), 1);
    }

    #[test]
    fn secrets_and_sessions() {
        let (_dir, store) = open();
        assert_eq!(store.secret("password").unwrap(), None);
        store.set_secret("password", Some("one")).unwrap();
        store.set_secret("password", Some("two")).unwrap();
        assert_eq!(store.secret("password").unwrap().as_deref(), Some("two"));
        store.set_secret("password", None).unwrap();
        assert_eq!(store.secret("password").unwrap(), None);

        store.add_session(b"hash", NOW).unwrap();
        assert!(store.has_session(b"hash", NOW + SESSION_LIFE - 1).unwrap());
        assert!(!store.has_session(b"hash", NOW + SESSION_LIFE).unwrap());
        assert!(!store.has_session(b"other", NOW).unwrap());
        store.clear_sessions().unwrap();
        assert!(!store.has_session(b"hash", NOW).unwrap());
    }

    #[test]
    fn files_are_private() {
        let (dir, store) = open();
        store.palette("gitea").unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let data = dir.path().join("data");
        assert_eq!(mode(&data), 0o700);
        let files: Vec<_> = std::fs::read_dir(&data).unwrap().map(|f| f.unwrap().path()).collect();
        assert!(files.len() >= 2, "expected the database and its journal: {files:?}");
        assert!(files.iter().all(|file| mode(file) == 0o600));
    }

    #[test]
    fn write_failure_is_an_error_not_a_panic() {
        let (_dir, store) = open();
        store.save_incident(&incident(NOW, NOW)).unwrap();
        {
            let db = store.db();
            let pages: i64 = db.query_row("PRAGMA page_count", [], |row| row.get(0)).unwrap();
            db.query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(())).unwrap();
        }
        let failed = (0..10_000).find_map(|n| add_minute(&store, "gitea", minute(NOW + n, None)).err());
        assert!(failed.is_some());
        assert_eq!(store.incidents(&incident(1, 1).project).unwrap().len(), 1);
    }

    #[test]
    fn no_room_recognises_io_errors() {
        use std::io::ErrorKind;
        for kind in [ErrorKind::ReadOnlyFilesystem, ErrorKind::PermissionDenied, ErrorKind::StorageFull] {
            let error: StoreError = Box::new(std::io::Error::new(kind, "no"));
            assert!(no_room(&error), "{kind:?}");
        }
        let other: StoreError = Box::new(std::io::Error::new(ErrorKind::NotFound, "missing"));
        assert!(!no_room(&other));
    }

    #[test]
    fn read_only_data_dir_opens_for_reading() {
        let (dir, store) = open();
        store.save_incident(&incident(NOW, NOW)).unwrap();
        drop(store);

        let data = dir.path().join("data");
        let db = data.join("blups.db");
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o400)).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500)).unwrap();

        let opened = Store::open(&data);
        let read = opened.as_ref().ok().and_then(|s| s.incident(NOW).ok().flatten());
        let write_err = opened.as_ref().ok().and_then(|s| add_minute(s, "gitea", minute(NOW, None)).err());

        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();

        assert!(read.is_some(), "existing data can still be read");
        if is_root() {
            return;
        }
        assert!(write_err.is_some(), "writes fail in read-only fallback");
    }

    fn is_root() -> bool {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|text| {
                text.lines().find(|line| line.starts_with("Uid:"))?.split_whitespace().nth(1).map(|u| u == "0")
            })
            .unwrap_or(false)
    }

    #[test]
    fn add_minutes_batches_in_one_transaction() {
        let (_dir, store) = open();
        let batch = vec![
            ("gitea".to_string(), minute(NOW, Some(40))),
            ("gitea".to_string(), minute(NOW + 60_000, Some(50))),
            ("discourse".to_string(), minute(NOW, Some(90))),
        ];
        store.add_minutes(&batch).unwrap();
        assert_eq!(store.minutes("gitea", 0).unwrap(), [batch[0].1, batch[1].1]);
        assert_eq!(store.minutes("discourse", 0).unwrap(), [batch[2].1]);
    }

    #[test]
    fn temp_store_is_memory() {
        let (dir, store) = open();
        let writable: i64 = store.db().pragma_query_value(None, "temp_store", |row| row.get(0)).unwrap();
        assert_eq!(writable, 2);
        drop(store);
        let ro = Store::open_connection_ro(&dir.path().join("data").join("blups.db")).unwrap();
        let readonly: i64 = ro.pragma_query_value(None, "temp_store", |row| row.get(0)).unwrap();
        assert_eq!(readonly, 2);
    }

    #[test]
    fn usual_uses_partial_index() {
        let (_dir, store) = open();
        let db = store.db();
        let plan = |sql: &str| {
            let mut query = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let details: Vec<String> =
                query.query_map([], |row| row.get(3)).unwrap().map(std::result::Result::unwrap).collect();
            details.join(" | ")
        };
        let count_plan = plan("SELECT count(*) FROM minutes WHERE project = 'gitea' AND ms IS NOT NULL");
        let median_plan =
            plan("SELECT ms FROM minutes WHERE project = 'gitea' AND ms IS NOT NULL ORDER BY ms LIMIT 1 OFFSET 5");
        assert!(count_plan.contains("minutes_ms"), "{count_plan}");
        assert!(median_plan.contains("minutes_ms"), "{median_plan}");
        assert!(!median_plan.contains("USE TEMP B-TREE"), "{median_plan}");
    }

    #[test]
    fn v2_database_upgrades_to_v3() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("blups.db")).unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(ADD_READ).unwrap();
        drop(db);
        let store = Store::open(dir.path()).unwrap();
        let db = store.db();
        let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap();
        let exists: bool = db
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'minutes_ms')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!((version, exists), (3, true));
    }

    #[test]
    fn update_settings_merges_atomically() {
        let (_dir, store) = open();
        let first =
            Settings { name: Some("Gitea".into()), url: Some("http://gitea".into()), color: Some(2), hidden: None };
        store.set_settings("gitea", &first).unwrap();
        let (old, new, palette) = store
            .update_settings("gitea", |s| {
                s.hidden = Some(true);
            })
            .unwrap();
        assert_eq!(old, first);
        assert_eq!(new, Settings { hidden: Some(true), ..first });
        assert_eq!(palette, 0);
        assert_eq!(store.settings("gitea").unwrap(), new);
    }

    #[test]
    fn read_only_store_recovers_when_writable_again() {
        if is_root() {
            return;
        }
        let (dir, store) = open();
        store.save_incident(&incident(NOW, NOW)).unwrap();
        add_minute(&store, "gitea", minute(NOW + 60_000, None)).unwrap();
        store.set_secret("password", Some("hash")).unwrap();
        drop(store);

        let data = dir.path().join("data");
        let db = data.join("blups.db");
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o400)).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500)).unwrap();

        let store = Store::open(&data).unwrap();
        assert!(store.is_read_only());
        assert!(!store.try_reopen_writable());

        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();

        assert!(store.try_reopen_writable());
        assert!(!store.is_read_only());
        assert!(!store.try_reopen_writable(), "already writable");
        assert!(store.incident(NOW).unwrap().unwrap().end.is_some());
        add_minute(&store, "gitea", minute(NOW + 120_000, None)).unwrap();
        assert_eq!(store.minutes("gitea", 0).unwrap().len(), 2);
    }
}
