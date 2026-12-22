//! Kalici veriler: yer imleri, gecmis, ayarlar, indirmeler, kapatilan sekmeler.
//! Hepsi uygulama veri klasorundeki tek bir SQLite dosyasinda durur.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[derive(Serialize)]
pub struct Bookmark { pub id: i64, pub title: String, pub url: String, pub created_at: i64 }

#[derive(Serialize)]
pub struct HistoryEntry { pub id: i64, pub title: String, pub url: String, pub visited_at: i64 }

#[derive(Serialize, Clone)]
pub struct Download {
    pub id: i64,
    pub url: String,
    pub path: String,
    pub status: String, // "progress" | "done" | "failed"
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Serialize)]
pub struct ClosedTab { pub id: i64, pub title: String, pub url: String, pub closed_at: i64 }

pub struct Db { conn: Connection }

type R<T> = Result<T, String>;
fn e(err: rusqlite::Error) -> String { format!("Veritabanı hatası: {err}") }

impl Db {
    pub fn conn(&self) -> &Connection { &self.conn }
    pub fn open(path: &Path) -> R<Self> {
        let conn = Connection::open(path).map_err(e)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn memory() -> R<Self> { Self::init(Connection::open_in_memory().map_err(e)?) }

    fn init(conn: Connection) -> R<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS bookmarks (id INTEGER PRIMARY KEY, title TEXT NOT NULL, url TEXT NOT NULL UNIQUE, created_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS history (id INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, visited_at INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS history_time ON history(visited_at DESC);
             CREATE TABLE IF NOT EXISTS downloads (id INTEGER PRIMARY KEY, url TEXT NOT NULL, path TEXT NOT NULL, status TEXT NOT NULL, created_at INTEGER NOT NULL, finished_at INTEGER);
             CREATE TABLE IF NOT EXISTS closed_tabs (id INTEGER PRIMARY KEY, title TEXT NOT NULL, url TEXT NOT NULL, closed_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS hidden (id INTEGER PRIMARY KEY, origin TEXT NOT NULL, path TEXT NOT NULL, selector TEXT NOT NULL, UNIQUE(origin, path, selector));
             CREATE TABLE IF NOT EXISTS screen_time (day TEXT NOT NULL, host TEXT NOT NULL, secs INTEGER NOT NULL, PRIMARY KEY(day, host));
             DELETE FROM screen_time WHERE day < date('now', '-60 day');",
        ).map_err(e)?;
        // Uygulama kapanirken yarim kalan indirmeler basarisiz sayilir
        conn.execute("UPDATE downloads SET status='failed' WHERE status='progress'", []).map_err(e)?;
        crate::passwords::init(&conn)?;
        // Frost kapanirken yarim kalan indirmeler sonsuza dek "indiriliyor" gorunmesin
        conn.execute("UPDATE downloads SET status='failed' WHERE status='progress'", []).map_err(e)?;
        Ok(Self { conn })
    }

    // ---------- Ayarlar (JSON degerler) ----------
    pub fn settings_all(&self) -> R<serde_json::Map<String, serde_json::Value>> {
        let mut stmt = self.conn.prepare("SELECT key, value FROM settings").map_err(e)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(e)?;
        let mut map = serde_json::Map::new();
        for row in rows {
            let (k, v) = row.map_err(e)?;
            if let Ok(value) = serde_json::from_str(&v) { map.insert(k, value); }
        }
        Ok(map)
    }
    pub fn setting(&self, key: &str) -> Option<serde_json::Value> {
        self.conn.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get::<_, String>(0))
            .optional().ok().flatten().and_then(|v| serde_json::from_str(&v).ok())
    }
    pub fn setting_str(&self, key: &str) -> Option<String> {
        self.setting(key).and_then(|v| v.as_str().map(str::to_owned))
    }
    pub fn set_setting(&self, key: &str, value: &serde_json::Value) -> R<()> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value.to_string()],
        ).map_err(e)?;
        Ok(())
    }

    // ---------- Yer imleri ----------
    pub fn bookmarks(&self) -> R<Vec<Bookmark>> {
        let mut stmt = self.conn.prepare("SELECT id, title, url, created_at FROM bookmarks ORDER BY created_at DESC, id DESC").map_err(e)?;
        let rows = stmt.query_map([], |r| Ok(Bookmark { id: r.get(0)?, title: r.get(1)?, url: r.get(2)?, created_at: r.get(3)? })).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }
    pub fn bookmark_add(&self, title: &str, url: &str) -> R<()> {
        self.conn.execute(
            "INSERT INTO bookmarks(title, url, created_at) VALUES(?1, ?2, ?3) ON CONFLICT(url) DO UPDATE SET title=excluded.title",
            params![title, url, now_ms()],
        ).map_err(e)?;
        Ok(())
    }
    pub fn bookmark_update(&self, id: i64, title: &str, url: &str) -> R<()> {
        self.conn.execute("UPDATE bookmarks SET title=?1, url=?2 WHERE id=?3", params![title, url, id]).map_err(e)?;
        Ok(())
    }
    pub fn bookmark_remove(&self, id: i64) -> R<()> {
        self.conn.execute("DELETE FROM bookmarks WHERE id=?1", [id]).map_err(e)?;
        Ok(())
    }
    pub fn bookmark_remove_url(&self, url: &str) -> R<()> {
        self.conn.execute("DELETE FROM bookmarks WHERE url=?1", [url]).map_err(e)?;
        Ok(())
    }

    // ---------- Gecmis ----------
    pub fn history_add(&self, url: &str, title: &str) -> R<()> {
        // Ayni adres 30 saniye icinde tekrar gelirse yeni satir acma (yonlendirmeler, yenilemeler)
        let recent: Option<i64> = self.conn.query_row(
            "SELECT id FROM history WHERE url=?1 AND visited_at > ?2 ORDER BY visited_at DESC LIMIT 1",
            params![url, now_ms() - 30_000], |r| r.get(0),
        ).optional().map_err(e)?;
        match recent {
            Some(id) => { self.conn.execute("UPDATE history SET visited_at=?1 WHERE id=?2", params![now_ms(), id]).map_err(e)?; }
            None => { self.conn.execute("INSERT INTO history(url, title, visited_at) VALUES(?1, ?2, ?3)", params![url, title, now_ms()]).map_err(e)?; }
        }
        Ok(())
    }
    pub fn history_set_title(&self, url: &str, title: &str) -> R<()> {
        self.conn.execute(
            "UPDATE history SET title=?1 WHERE id=(SELECT id FROM history WHERE url=?2 ORDER BY visited_at DESC LIMIT 1)",
            params![title, url],
        ).map_err(e)?;
        Ok(())
    }
    pub fn history(&self, query: &str, limit: i64) -> R<Vec<HistoryEntry>> {
        let like = format!("%{}%", query.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let mut stmt = self.conn.prepare(
            "SELECT id, title, url, visited_at FROM history WHERE title LIKE ?1 ESCAPE '\\' OR url LIKE ?1 ESCAPE '\\' ORDER BY visited_at DESC LIMIT ?2",
        ).map_err(e)?;
        let rows = stmt.query_map(params![like, limit], |r| Ok(HistoryEntry { id: r.get(0)?, title: r.get(1)?, url: r.get(2)?, visited_at: r.get(3)? })).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }
    /// En cok ziyaret edilen siteler (baslangic sayfasi icin)
    pub fn top_sites(&self, limit: i64) -> R<Vec<HistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT MAX(id), title, url, MAX(visited_at) FROM history GROUP BY url ORDER BY COUNT(*) DESC, MAX(visited_at) DESC LIMIT ?1",
        ).map_err(e)?;
        let rows = stmt.query_map([limit], |r| Ok(HistoryEntry { id: r.get(0)?, title: r.get(1)?, url: r.get(2)?, visited_at: r.get(3)? })).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }
    /// Aktarilan gecmisi tek bir islemde ekler.
    pub fn history_import(&self, rows: &[(String, String, i64)]) -> R<usize> {
        let tx = self.conn.unchecked_transaction().map_err(e)?;
        {
            let mut stmt = tx.prepare("INSERT INTO history(url, title, visited_at) VALUES(?1, ?2, ?3)").map_err(e)?;
            for (url, title, at) in rows { stmt.execute(params![url, title, at]).map_err(e)?; }
        }
        tx.commit().map_err(e)?;
        Ok(rows.len())
    }
    pub fn history_remove(&self, id: i64) -> R<()> {
        self.conn.execute("DELETE FROM history WHERE id=?1", [id]).map_err(e)?;
        Ok(())
    }
    pub fn history_clear(&self) -> R<()> {
        self.conn.execute("DELETE FROM history", []).map_err(e)?;
        self.conn.execute("DELETE FROM closed_tabs", []).map_err(e)?;
        self.screen_clear()
    }

    // ---------- Gizlenen ogeler (path bos: sitenin her sayfasinda) ----------
    pub fn hidden_add(&self, origin: &str, path: &str, selector: &str) -> R<i64> {
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM hidden WHERE origin=?1", [origin], |r| r.get(0)).map_err(e)?;
        if n >= 200 { return Err("Bu sitede çok fazla gizlenmiş öğe var".into()); }
        self.conn.execute("INSERT OR IGNORE INTO hidden(origin, path, selector) VALUES(?1, ?2, ?3)", params![origin, path, selector]).map_err(e)?;
        self.conn.query_row("SELECT id FROM hidden WHERE origin=?1 AND path=?2 AND selector=?3", params![origin, path, selector], |r| r.get(0)).map_err(e)
    }
    pub fn hidden_for(&self, origin: &str) -> R<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare("SELECT path, selector FROM hidden WHERE origin=?1").map_err(e)?;
        let rows = stmt.query_map([origin], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }
    pub fn hidden_sites(&self) -> R<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare("SELECT origin, COUNT(*) FROM hidden GROUP BY origin ORDER BY origin").map_err(e)?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }
    /// Tek oge (geri al) ya da sitenin tamami (ayarlar)
    pub fn hidden_remove(&self, id: Option<i64>, origin: Option<&str>) -> R<()> {
        self.conn.execute("DELETE FROM hidden WHERE id=?1 OR origin=?2", params![id, origin]).map_err(e)?;
        Ok(())
    }

    // ---------- Ekran suresi ----------
    pub fn screen_add(&self, day: &str, host: &str, secs: i64) -> R<()> {
        self.conn.execute("INSERT INTO screen_time(day, host, secs) VALUES(?1, ?2, ?3) ON CONFLICT(day, host) DO UPDATE SET secs=secs+excluded.secs", params![day, host, secs]).map_err(e)?;
        Ok(())
    }
    pub fn screen_since(&self, day: &str) -> R<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare("SELECT host, SUM(secs) AS s FROM screen_time WHERE day>=?1 GROUP BY host ORDER BY s DESC, host LIMIT 200").map_err(e)?;
        let rows = stmt.query_map([day], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }
    pub fn screen_clear(&self) -> R<()> {
        self.conn.execute("DELETE FROM screen_time", []).map_err(e)?;
        Ok(())
    }

    // ---------- Indirmeler ----------
    pub fn download_start(&self, url: &str, path: &str) -> R<Download> {
        let created_at = now_ms();
        self.conn.execute(
            "INSERT INTO downloads(url, path, status, created_at) VALUES(?1, ?2, 'progress', ?3)",
            params![url, path, created_at],
        ).map_err(e)?;
        Ok(Download { id: self.conn.last_insert_rowid(), url: url.into(), path: path.into(), status: "progress".into(), created_at, finished_at: None })
    }
    pub fn download_finish(&self, url: &str, path: Option<&str>, success: bool) -> R<Option<Download>> {
        let id: Option<i64> = self.conn.query_row(
            "SELECT id FROM downloads WHERE url=?1 AND status='progress' ORDER BY id DESC LIMIT 1", [url], |r| r.get(0),
        ).optional().map_err(e)?;
        let Some(id) = id else { return Ok(None) };
        let status = if success { "done" } else { "failed" };
        self.conn.execute(
            "UPDATE downloads SET status=?1, finished_at=?2, path=COALESCE(?3, path) WHERE id=?4",
            params![status, now_ms(), path, id],
        ).map_err(e)?;
        self.download(id)
    }
    pub fn download(&self, id: i64) -> R<Option<Download>> {
        self.conn.query_row(
            "SELECT id, url, path, status, created_at, finished_at FROM downloads WHERE id=?1", [id],
            |r| Ok(Download { id: r.get(0)?, url: r.get(1)?, path: r.get(2)?, status: r.get(3)?, created_at: r.get(4)?, finished_at: r.get(5)? }),
        ).optional().map_err(e)
    }
    pub fn downloads(&self) -> R<Vec<Download>> {
        let mut stmt = self.conn.prepare("SELECT id, url, path, status, created_at, finished_at FROM downloads ORDER BY id DESC LIMIT 200").map_err(e)?;
        let rows = stmt.query_map([], |r| Ok(Download { id: r.get(0)?, url: r.get(1)?, path: r.get(2)?, status: r.get(3)?, created_at: r.get(4)?, finished_at: r.get(5)? })).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }
    pub fn downloads_clear(&self) -> R<()> {
        self.conn.execute("DELETE FROM downloads WHERE status != 'progress'", []).map_err(e)?;
        Ok(())
    }

    // ---------- Son kapatilan sekmeler ----------
    pub fn closed_push(&self, title: &str, url: &str) -> R<()> {
        self.conn.execute("INSERT INTO closed_tabs(title, url, closed_at) VALUES(?1, ?2, ?3)", params![title, url, now_ms()]).map_err(e)?;
        self.conn.execute("DELETE FROM closed_tabs WHERE id NOT IN (SELECT id FROM closed_tabs ORDER BY id DESC LIMIT 25)", []).map_err(e)?;
        Ok(())
    }
    pub fn closed_pop(&self) -> R<Option<ClosedTab>> {
        let tab = self.conn.query_row(
            "SELECT id, title, url, closed_at FROM closed_tabs ORDER BY id DESC LIMIT 1", [],
            |r| Ok(ClosedTab { id: r.get(0)?, title: r.get(1)?, url: r.get(2)?, closed_at: r.get(3)? }),
        ).optional().map_err(e)?;
        if let Some(t) = &tab { self.conn.execute("DELETE FROM closed_tabs WHERE id=?1", [t.id]).map_err(e)?; }
        Ok(tab)
    }
    pub fn closed_list(&self) -> R<Vec<ClosedTab>> {
        let mut stmt = self.conn.prepare("SELECT id, title, url, closed_at FROM closed_tabs ORDER BY id DESC LIMIT 25").map_err(e)?;
        let rows = stmt.query_map([], |r| Ok(ClosedTab { id: r.get(0)?, title: r.get(1)?, url: r.get(2)?, closed_at: r.get(3)? })).map_err(e)?;
        rows.collect::<Result<_, _>>().map_err(e)
    }
    pub fn closed_remove(&self, id: i64) -> R<()> {
        self.conn.execute("DELETE FROM closed_tabs WHERE id=?1", [id]).map_err(e)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let db = Db::memory().unwrap();
        db.set_setting("searchEngine", &serde_json::json!("bing")).unwrap();
        assert_eq!(db.setting_str("searchEngine").as_deref(), Some("bing"));

        db.bookmark_add("A", "https://a.com/").unwrap();
        db.bookmark_add("A2", "https://a.com/").unwrap();
        assert_eq!(db.bookmarks().unwrap().len(), 1);
        assert_eq!(db.bookmarks().unwrap()[0].title, "A2");

        db.history_add("https://a.com/", "").unwrap();
        db.history_add("https://a.com/", "").unwrap();
        db.history_set_title("https://a.com/", "Site A").unwrap();
        let h = db.history("site", 10).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].title, "Site A");
        assert_eq!(db.history("100%", 10).unwrap().len(), 0);

        let d = db.download_start("https://a.com/f.zip", "/tmp/f.zip").unwrap();
        let done = db.download_finish("https://a.com/f.zip", None, true).unwrap().unwrap();
        assert_eq!(done.id, d.id);
        assert_eq!(done.status, "done");

        for i in 0..30 { db.closed_push("t", &format!("https://x{i}.com/")).unwrap(); }
        assert_eq!(db.closed_list().unwrap().len(), 25);
        assert_eq!(db.closed_pop().unwrap().unwrap().url, "https://x29.com/");
    }

    #[test]
    fn hidden_and_screen_time() {
        let db = Db::memory().unwrap();
        let a = db.hidden_add("https://a.com", "", "div.ad").unwrap();
        assert_eq!(db.hidden_add("https://a.com", "", "div.ad").unwrap(), a);
        db.hidden_add("https://b.com", "/x", "p").unwrap();
        assert_eq!(db.hidden_sites().unwrap().len(), 2);
        db.hidden_remove(Some(a), None).unwrap();
        assert!(db.hidden_for("https://a.com").unwrap().is_empty());
        db.hidden_remove(None, Some("https://b.com")).unwrap();
        assert!(db.hidden_sites().unwrap().is_empty());

        db.screen_add("2026-12-21", "a.com", 30).unwrap();
        db.screen_add("2026-12-22", "a.com", 15).unwrap();
        db.screen_add("2026-12-22", "b.com", 20).unwrap();
        assert_eq!(db.screen_since("2026-12-22").unwrap(), vec![("b.com".to_string(), 20), ("a.com".to_string(), 15)]);
        assert_eq!(db.screen_since("2026-12-16").unwrap()[0], ("a.com".to_string(), 45));
        db.history_clear().unwrap();
        assert!(db.screen_since("2000-01-01").unwrap().is_empty());
    }
}
