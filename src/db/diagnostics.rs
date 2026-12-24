//! Snapshot and its associated changes are committed together.
use super::{put_setting, setting, Db};
use crate::diagnostics::{Change, Config, Snapshot};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{Map, Value};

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

// Called inside the node creation transaction, for both registration paths.
pub(super) fn join(conn: &Connection, id: i64) -> Result<()> {
    let raw = setting(conn, "diagnostics")?;
    let mut cfg = raw.as_deref().map(serde_json::from_str::<Config>).transpose()?.unwrap_or_default();
    cfg.join(id);
    put_setting(conn, "diagnostics", &serde_json::to_string(&cfg)?)
}

// Also runs when a backup from the previous version is restored. Only the
// selected theme inherits the old global presentation preferences.
pub(super) fn migrate_display(conn: &Connection) -> Result<()> {
    let Some(raw) = setting(conn, "diagnostics")? else { return Ok(()) };
    let mut data: Map<String, Value> = serde_json::from_str(&raw)?;
    let mut display = Map::new();
    for key in ["home", "display", "show_region"] {
        if let Some(value) = data.remove(key) {
            display.insert(key.into(), value);
        }
    }
    if display.is_empty() {
        return Ok(());
    }
    let short = setting(conn, "theme")?
        .filter(|s| crate::frontend::valid_short(s))
        .unwrap_or_else(|| "default".into());
    let key = crate::api::theme_config_key(&short);
    let saved = setting(conn, &key)?;
    let mut values: Map<String, Value> = serde_json::from_str(saved.as_deref().unwrap_or("{}"))?;
    values.entry("networkChecks").or_insert(Value::Object(display));
    put_setting(conn, &key, &serde_json::to_string(&values)?)?;
    let cfg: Config = serde_json::from_value(Value::Object(data))?;
    put_setting(conn, "diagnostics", &serde_json::to_string(&cfg)?)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn presentation_migrates_once_and_only_into_the_selected_theme() {
        let db = Db::open(":memory:").unwrap();
        db.set("theme", "demo").unwrap();
        db.set("theme_config:demo", r#"{"title":"Example"}"#).unwrap();
        db.set("diagnostics", r#"{"revision":8,"home":["youtube","netflix"],"display":"both","show_region":true,"nodes":{"42":{"media":true}}}"#).unwrap();
        let conn = db.conn();
        migrate_display(&conn).unwrap();
        let raw = setting(&conn, "diagnostics").unwrap().unwrap();
        let cfg: Config = serde_json::from_str(&raw).unwrap();
        assert_eq!(serde_json::to_string(&cfg).unwrap(), raw);
        let stored = serde_json::to_value(cfg).unwrap();
        assert_eq!(stored["revision"], 8);
        assert_eq!(stored["nodes"]["42"]["media"], true);
        assert_eq!(stored["new_nodes"]["quality"], true);
        assert!(stored.get("home").is_none());
        let theme = setting(&conn, "theme_config:demo").unwrap().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&theme).unwrap(),
            json!({"title":"Example","networkChecks":{"home":["youtube","netflix"],"display":"both","show_region":true}})
        );
        put_setting(&conn, "theme", "default").unwrap();
        migrate_display(&conn).unwrap();
        assert!(setting(&conn, "theme_config:default").unwrap().is_none());
    }
}
