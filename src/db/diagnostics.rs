//! Snapshot and its associated changes are committed together.
use super::{put_setting, setting, Db};
use crate::diagnostics::{Change, Snapshot};
use anyhow::Result;
use rusqlite::{params, OptionalExtension};

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS diagnostic (
 node_id INTEGER PRIMARY KEY REFERENCES node(id) ON DELETE CASCADE,
 snapshot TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS diagnostic_change (
 node_id INTEGER NOT NULL REFERENCES node(id) ON DELETE CASCADE,
 ts INTEGER NOT NULL,
 change TEXT NOT NULL,
 PRIMARY KEY(node_id,ts,change)
) WITHOUT ROWID;
";

impl Db {
    pub fn save_diagnostic_config(
        &self,
        expected: Option<&str>,
        config: &str,
        keys: &[(String, String)],
    ) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if setting(&tx, "diagnostics")?.as_deref() != expected {
            return Ok(false);
        }
        put_setting(&tx, "diagnostics", config)?;
        for (k, v) in keys {
            put_setting(&tx, k, v)?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn diagnostic(&self, id: i64) -> Result<Snapshot> {
        let raw: Option<String> = self
            .current()
            .query_row("SELECT snapshot FROM diagnostic WHERE node_id=?1", [id], |r| r.get(0))
            .optional()?;
        Ok(match raw {
            Some(raw) => serde_json::from_str(&raw)?,
            None => Snapshot::default(),
        })
    }

    pub fn save_diagnostic(
        &self,
        id: i64,
        expected: &str,
        snapshot: &Snapshot,
        changes: &[Change],
    ) -> Result<bool> {
        let value = serde_json::to_string(snapshot)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if setting(&tx, "diagnostics")?.as_deref() != Some(expected) {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO diagnostic(node_id,snapshot) VALUES(?1,?2)
                    ON CONFLICT(node_id) DO UPDATE SET snapshot=excluded.snapshot",
            params![id, value],
        )?;
        for change in changes {
            tx.execute(
                "INSERT INTO diagnostic_change(node_id,ts,change) VALUES(?1,?2,?3)",
                params![id, change.ts, serde_json::to_string(change)?],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn diagnostic_changes(&self, id: i64, after: i64) -> Result<Vec<Change>> {
        let conn = self.current();
        let mut stmt = conn.prepare_cached(
            "SELECT change FROM diagnostic_change WHERE node_id=?1 AND ts>=?2 ORDER BY ts DESC LIMIT 200",
        )?;
        let rows = stmt.query_map(params![id, after], |row| row.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }

    pub fn prune_diagnostics(&self, before: i64) -> Result<()> {
        self.conn().execute("DELETE FROM diagnostic_change WHERE ts<?1", [before])?;
        Ok(())
    }
}
