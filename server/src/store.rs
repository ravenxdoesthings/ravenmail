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

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open(Path::new(":memory:")).unwrap()
    }

    fn msg(uid: u32, seen: bool) -> Summary {
        Summary { uid, subject: format!("s{uid}"), from: "f".into(), date: uid as i64, seen }
    }

    #[test]
    fn meta_roundtrip_and_overwrite() {
        let s = store();
        assert_eq!(s.get_meta("k").unwrap(), None);
        s.set_meta("k", "1").unwrap();
        s.set_meta("k", "2").unwrap();
        assert_eq!(s.get_meta("k").unwrap().as_deref(), Some("2"));
    }

    #[test]
    fn list_is_newest_uid_first_and_limited() {
        let s = store();
        for uid in [3, 1, 2, 5, 4] {
            s.insert(&msg(uid, false)).unwrap();
        }
        let uids: Vec<u32> = s.list(3).unwrap().iter().map(|m| m.uid).collect();
        assert_eq!(uids, vec![5, 4, 3]);
    }

    #[test]
    fn insert_replaces_existing_uid() {
        let s = store();
        s.insert(&msg(1, false)).unwrap();
        s.insert(&msg(1, true)).unwrap();
        assert_eq!(s.list(10).unwrap().len(), 1);
        assert!(s.summary(1).unwrap().unwrap().seen);
        assert!(s.summary(99).unwrap().is_none());
    }

    #[test]
    fn body_cache_roundtrip() {
        let s = store();
        assert!(s.body(1).unwrap().is_none());
        s.put_body(1, Some("t"), None).unwrap();
        assert_eq!(s.body(1).unwrap(), Some((Some("t".to_string()), None)));
    }

    #[test]
    fn reset_clears_mail_state_but_keeps_vapid_keys_and_subscriptions() {
        let s = store();
        s.insert(&msg(1, false)).unwrap();
        s.put_body(1, Some("t"), None).unwrap();
        s.set_meta("last_uid", "1").unwrap();
        s.set_meta("uid_validity", "9").unwrap();
        s.set_meta("vapid_private", "priv").unwrap();
        s.set_meta("vapid_public", "pub").unwrap();
        s.add_subscription("https://push/x", "{}").unwrap();

        s.reset().unwrap();

        assert!(s.list(10).unwrap().is_empty());
        assert!(s.body(1).unwrap().is_none());
        assert_eq!(s.get_meta("last_uid").unwrap(), None);
        assert_eq!(s.get_meta("uid_validity").unwrap(), None);
        assert_eq!(s.get_meta("vapid_private").unwrap().as_deref(), Some("priv"));
        assert_eq!(s.get_meta("vapid_public").unwrap().as_deref(), Some("pub"));
        assert_eq!(s.subscriptions().unwrap().len(), 1);
    }

    #[test]
    fn sessions_validity_expiry_and_deletion() {
        let s = store();
        assert!(!s.session_valid("nope").unwrap());
        s.create_session("live", now() + 100).unwrap();
        s.create_session("dead", now() - 100).unwrap();
        assert!(s.session_valid("live").unwrap());
        assert!(!s.session_valid("dead").unwrap());
        s.delete_session("live").unwrap();
        assert!(!s.session_valid("live").unwrap());
    }

    #[test]
    fn creating_a_session_prunes_expired_ones() {
        let s = store();
        s.create_session("old", now() - 100).unwrap();
        s.create_session("new", now() + 100).unwrap();
        let n: i64 = s.0.lock().unwrap().query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn subscriptions_upsert_and_remove() {
        let s = store();
        s.add_subscription("https://push/a", "{\"v\":1}").unwrap();
        s.add_subscription("https://push/a", "{\"v\":2}").unwrap();
        s.add_subscription("https://push/b", "{}").unwrap();
        let subs = s.subscriptions().unwrap();
        assert_eq!(subs.len(), 2);
        assert!(subs.contains(&("https://push/a".to_string(), "{\"v\":2}".to_string())));
        s.remove_subscription("https://push/a").unwrap();
        assert_eq!(s.subscriptions().unwrap().len(), 1);
    }
}
