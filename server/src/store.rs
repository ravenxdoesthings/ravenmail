use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::{path::Path, sync::Mutex};

#[derive(Serialize, Clone, Debug)]
pub struct Summary {
    pub uid: u32,
    pub subject: String,
    pub from: String,
    pub date: i64,
    pub seen: bool,
}

pub struct Store(Mutex<Connection>);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS messages (
                uid INTEGER PRIMARY KEY,
                subject TEXT NOT NULL,
                from_addr TEXT NOT NULL,
                date INTEGER NOT NULL,
                seen INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS bodies (
                uid INTEGER PRIMARY KEY,
                text TEXT,
                html TEXT
             );
             CREATE TABLE IF NOT EXISTS sessions (
                token TEXT PRIMARY KEY,
                expires INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS push_subscriptions (
                endpoint TEXT PRIMARY KEY,
                json TEXT NOT NULL
             );",
        )?;
        Ok(Self(Mutex::new(conn)))
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let c = self.0.lock().unwrap();
        Ok(c.query_row("SELECT v FROM meta WHERE k = ?", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_meta(&self, key: &str, val: &str) -> Result<()> {
        let c = self.0.lock().unwrap();
        c.execute("INSERT OR REPLACE INTO meta (k, v) VALUES (?, ?)", [key, val])?;
        Ok(())
    }

    pub fn reset(&self) -> Result<()> {
        let c = self.0.lock().unwrap();
        c.execute_batch("DELETE FROM messages; DELETE FROM bodies; DELETE FROM meta WHERE k IN ('last_uid', 'uid_validity');")?;
        Ok(())
    }

    pub fn insert(&self, m: &Summary) -> Result<()> {
        let c = self.0.lock().unwrap();
        c.execute(
            "INSERT OR REPLACE INTO messages (uid, subject, from_addr, date, seen) VALUES (?,?,?,?,?)",
            params![m.uid, m.subject, m.from, m.date, m.seen],
        )?;
        Ok(())
    }

    pub fn list(&self, limit: u32) -> Result<Vec<Summary>> {
        let c = self.0.lock().unwrap();
        let mut st = c.prepare(
            "SELECT uid, subject, from_addr, date, seen FROM messages ORDER BY uid DESC LIMIT ?",
        )?;
        let rows = st.query_map([limit], |r| {
            Ok(Summary { uid: r.get(0)?, subject: r.get(1)?, from: r.get(2)?, date: r.get(3)?, seen: r.get(4)? })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn summary(&self, uid: u32) -> Result<Option<Summary>> {
        let c = self.0.lock().unwrap();
        Ok(c.query_row(
            "SELECT uid, subject, from_addr, date, seen FROM messages WHERE uid = ?",
            [uid],
            |r| Ok(Summary { uid: r.get(0)?, subject: r.get(1)?, from: r.get(2)?, date: r.get(3)?, seen: r.get(4)? }),
        )
        .optional()?)
    }

    pub fn body(&self, uid: u32) -> Result<Option<(Option<String>, Option<String>)>> {
        let c = self.0.lock().unwrap();
        Ok(c.query_row("SELECT text, html FROM bodies WHERE uid = ?", [uid], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }

    pub fn put_body(&self, uid: u32, text: Option<&str>, html: Option<&str>) -> Result<()> {
        let c = self.0.lock().unwrap();
        c.execute("INSERT OR REPLACE INTO bodies (uid, text, html) VALUES (?,?,?)", params![uid, text, html])?;
        Ok(())
    }

    pub fn add_subscription(&self, endpoint: &str, json: &str) -> Result<()> {
        let c = self.0.lock().unwrap();
        c.execute("INSERT OR REPLACE INTO push_subscriptions (endpoint, json) VALUES (?, ?)", [endpoint, json])?;
        Ok(())
    }

    pub fn remove_subscription(&self, endpoint: &str) -> Result<()> {
        let c = self.0.lock().unwrap();
        c.execute("DELETE FROM push_subscriptions WHERE endpoint = ?", [endpoint])?;
        Ok(())
    }

    pub fn subscriptions(&self) -> Result<Vec<(String, String)>> {
        let c = self.0.lock().unwrap();
        let mut st = c.prepare("SELECT endpoint, json FROM push_subscriptions")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn create_session(&self, token: &str, expires: i64) -> Result<()> {
        let c = self.0.lock().unwrap();
        c.execute("DELETE FROM sessions WHERE expires < ?", [now()])?;
        c.execute("INSERT INTO sessions (token, expires) VALUES (?, ?)", params![token, expires])?;
        Ok(())
    }

    pub fn session_valid(&self, token: &str) -> Result<bool> {
        let c = self.0.lock().unwrap();
        let exp: Option<i64> =
            c.query_row("SELECT expires FROM sessions WHERE token = ?", [token], |r| r.get(0)).optional()?;
        Ok(exp.is_some_and(|e| e > now()))
    }

    pub fn delete_session(&self, token: &str) -> Result<()> {
        let c = self.0.lock().unwrap();
        c.execute("DELETE FROM sessions WHERE token = ?", [token])?;
        Ok(())
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
