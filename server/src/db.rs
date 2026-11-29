use std::sync::Mutex;

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::models::{
    Bucket, Check, CheckResult, Incident, Kind, Monitor, MonitorPatch, NewMonitor, DEFAULT_INTERVAL,
    DEFAULT_TIMEOUT,
};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS monitors (
    id              INTEGER PRIMARY KEY,
    name            TEXT    NOT NULL,
    kind            TEXT    NOT NULL,
    target          TEXT    NOT NULL,
    interval_secs   INTEGER NOT NULL,
    timeout_ms      INTEGER NOT NULL,
    expected_status INTEGER,
    keyword         TEXT,
    paused          INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS checks (
    id          INTEGER PRIMARY KEY,
    monitor_id  INTEGER NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    ts          INTEGER NOT NULL,
    ok          INTEGER NOT NULL,
    latency_ms  INTEGER,
    status_code INTEGER,
    error       TEXT
);
CREATE INDEX IF NOT EXISTS checks_monitor_ts ON checks(monitor_id, ts);

CREATE TABLE IF NOT EXISTS incidents (
    id          INTEGER PRIMARY KEY,
    monitor_id  INTEGER NOT NULL REFERENCES monitors(id) ON DELETE CASCADE,
    started_at  INTEGER NOT NULL,
    ended_at    INTEGER,
    reason      TEXT    NOT NULL
);
CREATE INDEX IF NOT EXISTS incidents_monitor ON incidents(monitor_id, ended_at);
"#;

const MONITOR_COLS: &str =
    "id, name, kind, target, interval_secs, timeout_ms, expected_status, keyword, paused, created_at";

pub struct Db {
    conn: Mutex<Connection>,
}

fn monitor_from_row(row: &Row) -> rusqlite::Result<Monitor> {
    let kind: String = row.get(2)?;
    Ok(Monitor {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: Kind::parse(&kind).unwrap_or(Kind::Http),
        target: row.get(3)?,
        interval_secs: row.get(4)?,
        timeout_ms: row.get(5)?,
        expected_status: row.get(6)?,
        keyword: row.get(7)?,
        paused: row.get(8)?,
        created_at: row.get(9)?,
    })
}

fn incident_from_row(row: &Row) -> rusqlite::Result<Incident> {
    Ok(Incident {
        id: row.get(0)?,
        monitor_id: row.get(1)?,
        monitor_name: row.get(2)?,
        started_at: row.get(3)?,
        ended_at: row.get(4)?,
        reason: row.get(5)?,
    })
}

impl Db {
    pub fn open(path: &str) -> Result<Db> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn in_memory() -> Result<Db> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Db> {
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Db { conn: Mutex::new(conn) })
    }

    fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        // A poisoned lock only means another thread panicked mid-query; the
        // connection itself is still usable.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn list_monitors(&self) -> Result<Vec<Monitor>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!("SELECT {MONITOR_COLS} FROM monitors ORDER BY id"))?;
        let rows = stmt.query_map([], monitor_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_monitor(&self, id: i64) -> Result<Option<Monitor>> {
        let conn = self.conn();
        Ok(conn
            .query_row(
                &format!("SELECT {MONITOR_COLS} FROM monitors WHERE id = ?1"),
                [id],
                monitor_from_row,
            )
            .optional()?)
    }

    pub fn insert_monitor(&self, m: &NewMonitor, now: i64) -> Result<i64> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO monitors (name, kind, target, interval_secs, timeout_ms, expected_status, keyword, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                m.name.trim(),
                m.kind.as_str(),
                m.target.trim(),
                m.interval_secs.unwrap_or(DEFAULT_INTERVAL),
                m.timeout_ms.unwrap_or(DEFAULT_TIMEOUT),
                m.expected_status,
                m.keyword.as_deref().filter(|k| !k.is_empty()),
                now
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Returns false when the monitor doesn't exist.
    pub fn update_monitor(&self, id: i64, patch: &MonitorPatch) -> Result<bool> {
        let conn = self.conn();
        let changed = conn.execute(
            "UPDATE monitors SET
                name          = COALESCE(?2, name),
                interval_secs = COALESCE(?3, interval_secs),
                timeout_ms    = COALESCE(?4, timeout_ms),
                paused        = COALESCE(?5, paused)
             WHERE id = ?1",
            params![id, patch.name.as_deref().map(str::trim), patch.interval_secs, patch.timeout_ms, patch.paused],
        )?;
        Ok(changed > 0)
    }

    pub fn delete_monitor(&self, id: i64) -> Result<bool> {
        Ok(self.conn().execute("DELETE FROM monitors WHERE id = ?1", [id])? > 0)
    }

    pub fn insert_check(&self, monitor_id: i64, ts: i64, r: &CheckResult) -> Result<()> {
        self.conn().execute(
            "INSERT INTO checks (monitor_id, ts, ok, latency_ms, status_code, error) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![monitor_id, ts, r.ok, r.latency_ms, r.status_code, r.error],
        )?;
        Ok(())
    }

    pub fn recent_checks(&self, monitor_id: i64, limit: u32) -> Result<Vec<Check>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, monitor_id, ts, ok, latency_ms, status_code, error
             FROM checks WHERE monitor_id = ?1 ORDER BY ts DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![monitor_id, limit], |row| {
            Ok(Check {
                id: row.get(0)?,
                monitor_id: row.get(1)?,
                ts: row.get(2)?,
                ok: row.get(3)?,
                latency_ms: row.get(4)?,
                status_code: row.get(5)?,
                error: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Share of successful checks since `since` (0.0 - 100.0), None without data.
    pub fn uptime(&self, monitor_id: i64, since: i64) -> Result<Option<f64>> {
        let conn = self.conn();
        let (total, ok): (u32, u32) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(ok), 0) FROM checks WHERE monitor_id = ?1 AND ts >= ?2",
            params![monitor_id, since],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok((total > 0).then(|| ok as f64 * 100.0 / total as f64))
    }

    pub fn history(&self, monitor_id: i64, since: i64, bucket_secs: i64, buckets: usize) -> Result<Vec<Bucket>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT (ts - ?2) / ?3 AS b, COUNT(*), SUM(ok), AVG(latency_ms)
             FROM checks WHERE monitor_id = ?1 AND ts >= ?2
             GROUP BY b",
        )?;
        let mut out: Vec<Bucket> = (0..buckets)
            .map(|i| Bucket { start: since + i as i64 * bucket_secs, total: 0, ok: 0, avg_latency_ms: None })
            .collect();
        let rows = stmt.query_map(params![monitor_id, since, bucket_secs], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, u32>(1)?, row.get::<_, u32>(2)?, row.get::<_, Option<f64>>(3)?))
        })?;
        for row in rows {
            let (b, total, ok, avg) = row?;
            if let Some(bucket) = usize::try_from(b).ok().and_then(|b| out.get_mut(b)) {
                bucket.total = total;
                bucket.ok = ok;
                bucket.avg_latency_ms = avg;
            }
        }
        Ok(out)
    }

    pub fn open_incident(&self, monitor_id: i64) -> Result<Option<Incident>> {
        let conn = self.conn();
        Ok(conn
            .query_row(
                "SELECT i.id, i.monitor_id, m.name, i.started_at, i.ended_at, i.reason
                 FROM incidents i JOIN monitors m ON m.id = i.monitor_id
                 WHERE i.monitor_id = ?1 AND i.ended_at IS NULL",
                [monitor_id],
                incident_from_row,
            )
            .optional()?)
    }

    pub fn start_incident(&self, monitor_id: i64, started_at: i64, reason: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO incidents (monitor_id, started_at, reason) VALUES (?1, ?2, ?3)",
            params![monitor_id, started_at, reason],
        )?;
        Ok(())
    }

    pub fn end_incident(&self, incident_id: i64, ended_at: i64) -> Result<()> {
        self.conn()
            .execute("UPDATE incidents SET ended_at = ?2 WHERE id = ?1", params![incident_id, ended_at])?;
        Ok(())
    }

    pub fn list_incidents(&self, limit: u32) -> Result<Vec<Incident>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT i.id, i.monitor_id, m.name, i.started_at, i.ended_at, i.reason
             FROM incidents i JOIN monitors m ON m.id = i.monitor_id
             ORDER BY i.started_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], incident_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Deletes checks older than `before`. Returns the number of removed rows.
    pub fn prune_checks(&self, before: i64) -> Result<usize> {
        Ok(self.conn().execute("DELETE FROM checks WHERE ts < ?1", [before])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> NewMonitor {
        NewMonitor {
            name: "  site  ".into(),
            kind: Kind::Http,
            target: "https://example.com".into(),
            interval_secs: None,
            timeout_ms: None,
            expected_status: None,
            keyword: Some(String::new()),
        }
    }

    fn check(ok: bool) -> CheckResult {
        CheckResult { ok, latency_ms: Some(100), status_code: Some(200), error: None }
    }

    #[test]
    fn insert_applies_defaults_and_trims() {
        let db = Db::in_memory().unwrap();
        let id = db.insert_monitor(&site(), 1000).unwrap();
        let m = db.get_monitor(id).unwrap().unwrap();
        assert_eq!(m.name, "site");
        assert_eq!(m.interval_secs, DEFAULT_INTERVAL);
        assert_eq!(m.keyword, None, "empty keyword is stored as NULL");
    }

    #[test]
    fn uptime_counts_successful_checks() {
        let db = Db::in_memory().unwrap();
        let id = db.insert_monitor(&site(), 0).unwrap();
        assert_eq!(db.uptime(id, 0).unwrap(), None);
        for (ts, ok) in [(10, true), (20, true), (30, false), (40, true)] {
            db.insert_check(id, ts, &check(ok)).unwrap();
        }
        assert_eq!(db.uptime(id, 0).unwrap(), Some(75.0));
        assert_eq!(db.uptime(id, 25).unwrap(), Some(50.0));
    }

    #[test]
    fn history_fills_empty_buckets() {
        let db = Db::in_memory().unwrap();
        let id = db.insert_monitor(&site(), 0).unwrap();
        db.insert_check(id, 5, &check(true)).unwrap();
        db.insert_check(id, 25, &check(false)).unwrap();
        let h = db.history(id, 0, 10, 4).unwrap();
        assert_eq!(h.len(), 4);
        assert_eq!((h[0].total, h[0].ok), (1, 1));
        assert_eq!(h[1].total, 0);
        assert_eq!((h[2].total, h[2].ok), (1, 0));
    }

    #[test]
    fn deleting_a_monitor_removes_its_data() {
        let db = Db::in_memory().unwrap();
        let id = db.insert_monitor(&site(), 0).unwrap();
        db.insert_check(id, 1, &check(true)).unwrap();
        db.start_incident(id, 1, "timeout").unwrap();
        assert!(db.delete_monitor(id).unwrap());
        assert!(db.recent_checks(id, 10).unwrap().is_empty());
        assert!(db.list_incidents(10).unwrap().is_empty());
    }

    #[test]
    fn patch_only_changes_given_fields() {
        let db = Db::in_memory().unwrap();
        let id = db.insert_monitor(&site(), 0).unwrap();
        let patch = MonitorPatch { paused: Some(true), ..Default::default() };
        assert!(db.update_monitor(id, &patch).unwrap());
        let m = db.get_monitor(id).unwrap().unwrap();
        assert!(m.paused);
        assert_eq!(m.name, "site");
        assert!(!db.update_monitor(999, &patch).unwrap());
    }
}
