//! SQLite deposu. Tüm sorgular parametrelidir.
use crate::{html, omnibox::{fold, host}};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};

pub type R<T> = rusqlite::Result<T>;
pub struct Store { pub db: Connection }

// Yeni sürümlerde yalnızca sona ekleme yapılır; eski adımlar değiştirilmez.
const MIGRATIONS: &[&str] = &["
CREATE TABLE bookmark_folders(id INTEGER PRIMARY KEY, name TEXT NOT NULL, parent_id INTEGER, sort_order INTEGER NOT NULL DEFAULT 0);
CREATE TABLE bookmarks(id INTEGER PRIMARY KEY, title TEXT NOT NULL, url TEXT NOT NULL UNIQUE,
  folder_id INTEGER REFERENCES bookmark_folders(id) ON DELETE CASCADE, favicon TEXT, created_at INTEGER NOT NULL, sort_order INTEGER NOT NULL DEFAULT 0, search TEXT NOT NULL);
CREATE TABLE history(id INTEGER PRIMARY KEY, title TEXT NOT NULL, url TEXT NOT NULL UNIQUE, visited_at INTEGER NOT NULL,
  visit_count INTEGER NOT NULL DEFAULT 1, favicon TEXT, search TEXT NOT NULL);
CREATE INDEX history_time ON history(visited_at DESC);
CREATE TABLE downloads(id INTEGER PRIMARY KEY, filename TEXT NOT NULL, url TEXT NOT NULL, file_path TEXT NOT NULL,
  total_size INTEGER NOT NULL DEFAULT 0, downloaded_size INTEGER NOT NULL DEFAULT 0, status TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE closed_tabs(id INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, closed_at INTEGER NOT NULL);
CREATE TABLE session_tabs(position INTEGER PRIMARY KEY, url TEXT NOT NULL, title TEXT NOT NULL, pinned INTEGER NOT NULL, active INTEGER NOT NULL);
CREATE TABLE shortcuts(id INTEGER PRIMARY KEY, title TEXT NOT NULL, url TEXT NOT NULL, sort_order INTEGER NOT NULL);
INSERT INTO shortcuts(title,url,sort_order) VALUES('Google','https://www.google.com/',0),('YouTube','https://m.youtube.com/',1),
  ('Vikipedi','https://tr.wikipedia.org/',2),('GitHub','https://github.com/',3);
"];

fn like(q: &str) -> String {
    let q = fold(q).replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{q}%")
}
fn hist(r: &Row) -> R<Value> {
    Ok(json!({"id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?,
        "at": r.get::<_, i64>(3)?, "count": r.get::<_, i64>(4)?, "icon": r.get::<_, Option<String>>(5)?}))
}

impl Store {
    pub fn open(path: Option<&str>) -> R<Self> {
        let mut db = match path { Some(p) => Connection::open(p)?, None => Connection::open_in_memory()? };
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;")?;
        let v: usize = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? as usize;
        for (i, m) in MIGRATIONS.iter().enumerate().skip(v) {
            let tx = db.transaction()?;
            tx.execute_batch(m)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        db.execute("UPDATE downloads SET status='failed' WHERE status IN ('active','paused')", [])?;
        Ok(Self { db })
    }
    fn list(&self, sql: &str, p: impl rusqlite::Params, f: fn(&Row) -> R<Value>) -> R<Vec<Value>> {
        let mut st = self.db.prepare_cached(sql)?;
        let v = st.query_map(p, f)?.collect();
        v
    }

    // ---- ayarlar
    pub fn get(&self, k: &str) -> Option<String> {
        self.db.query_row("SELECT value FROM settings WHERE key=?", [k], |r| r.get(0)).optional().ok().flatten()
    }
    pub fn set(&self, k: &str, v: &str) -> R<()> {
        self.db.execute("INSERT INTO settings VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [k, v]).map(drop)
    }

    // ---- geçmiş
    pub fn visit(&self, url: &str, title: &str, now: i64) -> R<()> {
        self.db.execute("INSERT INTO history(title,url,visited_at,search) VALUES(?1,?2,?3,?4)
            ON CONFLICT(url) DO UPDATE SET visited_at=?3, visit_count=visit_count+1", params![title, url, now, fold(&format!("{title} {url}"))]).map(drop)
    }
    pub fn update_visit(&self, url: &str, title: &str, icon: Option<&str>) -> R<()> {
        self.db.execute("UPDATE history SET title=CASE WHEN ?2='' THEN title ELSE ?2 END, favicon=COALESCE(?3,favicon), search=?4 WHERE url=?1",
            params![url, title, icon, fold(&format!("{title} {url}"))])?;
        self.db.execute("UPDATE bookmarks SET favicon=?2 WHERE url=?1 AND ?2 IS NOT NULL", params![url, icon]).map(drop)
    }
    pub fn history(&self, q: &str, offset: i64) -> R<Vec<Value>> {
        self.list("SELECT id,title,url,visited_at,visit_count,favicon FROM history WHERE search LIKE ?1 ESCAPE '\\' ORDER BY visited_at DESC, id DESC LIMIT 100 OFFSET ?2",
            params![like(q), offset], hist)
    }
    pub fn history_delete(&mut self, ids: &[i64]) -> R<()> {
        let tx = self.db.transaction()?;
        for i in ids { tx.execute("DELETE FROM history WHERE id=?", [i])?; }
        tx.commit()
    }
    pub fn history_clear(&self, since: i64) -> R<()> {
        self.db.execute("DELETE FROM history WHERE visited_at>=?", [since])?;
        self.db.execute("DELETE FROM closed_tabs WHERE closed_at>=?", [since]).map(drop)
    }

    // ---- öneriler
    pub fn suggest(&self, q: &str) -> R<Vec<Value>> {
        let f = fold(q.trim());
        if f.is_empty() { return Ok(vec![]) }
        let mut c = vec![];
        for (kind, sql) in [
            ("bookmark", "SELECT title,url,3,0 FROM bookmarks WHERE search LIKE ? ESCAPE '\\' LIMIT 50"),
            ("history", "SELECT title,url,visit_count,visited_at FROM history WHERE search LIKE ? ESCAPE '\\' ORDER BY visit_count DESC, visited_at DESC LIMIT 100"),
        ] {
            let mut st = self.db.prepare_cached(sql)?;
            let rows = st.query_map([like(q)], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?;
            for r in rows {
                let (t, u, n) = r?;
                if c.iter().any(|(_, _, _, x): &(i64, &str, String, String)| *x == u) { continue }
                let h = fold(&host(&u));
                let s = n.min(50) + if h.starts_with(&f) { 1000 } else if fold(&t).starts_with(&f) { 300 } else { 0 };
                c.push((s, kind, t, u));
            }
        }
        c.sort_by(|a, b| b.0.cmp(&a.0));
        Ok(c.into_iter().take(6).map(|(_, k, t, u)| json!({"kind": k, "title": t, "url": u})).collect())
    }

    // ---- yer imleri
    pub fn bookmarks(&self) -> R<Value> {
        let b = self.list("SELECT id,title,url,folder_id,favicon FROM bookmarks ORDER BY sort_order,id", [], |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "folder": r.get::<_, Option<i64>>(3)?, "icon": r.get::<_, Option<String>>(4)?}))
        })?;
        let f = self.list("SELECT id,name FROM bookmark_folders ORDER BY sort_order,id", [], |r| Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?})))?;
        Ok(json!({"items": b, "folders": f}))
    }
    pub fn bookmark_search(&self, q: &str) -> R<Vec<Value>> {
        self.list("SELECT id,title,url,folder_id,favicon FROM bookmarks WHERE search LIKE ? ESCAPE '\\' ORDER BY title LIMIT 200", [like(q)], |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "folder": r.get::<_, Option<i64>>(3)?, "icon": r.get::<_, Option<String>>(4)?}))
        })
    }
    pub fn bookmark_for(&self, url: &str) -> Option<i64> {
        self.db.query_row("SELECT id FROM bookmarks WHERE url=?", [url], |r| r.get(0)).optional().ok().flatten()
    }
    /// Aynı adres varsa yeni kayıt açmaz, mevcut kaydı günceller.
    pub fn bookmark_save(&self, id: Option<i64>, title: &str, url: &str, folder: Option<i64>, now: i64) -> R<i64> {
        let s = fold(&format!("{title} {url}"));
        if let Some(id) = id {
            self.db.execute("DELETE FROM bookmarks WHERE url=? AND id<>?", params![url, id])?;
            self.db.execute("UPDATE bookmarks SET title=?,url=?,folder_id=?,search=? WHERE id=?", params![title, url, folder, s, id])?;
            return Ok(id);
        }
        self.db.query_row("INSERT INTO bookmarks(title,url,folder_id,created_at,search,sort_order) VALUES(?1,?2,?3,?4,?5,(SELECT COALESCE(MAX(sort_order),0)+1 FROM bookmarks))
            ON CONFLICT(url) DO UPDATE SET title=?1,folder_id=?3,search=?5 RETURNING id", params![title, url, folder, now, s], |r| r.get(0))
    }
    pub fn bookmark_delete(&self, id: i64) -> R<()> { self.db.execute("DELETE FROM bookmarks WHERE id=?", [id]).map(drop) }
    pub fn folder_save(&self, id: Option<i64>, name: &str) -> R<i64> {
        if let Some(id) = id {
            self.db.execute("UPDATE bookmark_folders SET name=? WHERE id=?", params![name, id])?;
            return Ok(id);
        }
        self.db.execute("INSERT INTO bookmark_folders(name,sort_order) VALUES(?,(SELECT COALESCE(MAX(sort_order),0)+1 FROM bookmark_folders))", [name])?;
        Ok(self.db.last_insert_rowid())
    }
    pub fn folder_delete(&self, id: i64) -> R<()> { self.db.execute("DELETE FROM bookmark_folders WHERE id=?", [id]).map(drop) }
    pub fn reorder(&mut self, table: &str, ids: &[i64]) -> R<()> {
        let sql = match table {
            "bookmarks" => "UPDATE bookmarks SET sort_order=? WHERE id=?",
            _ => "UPDATE shortcuts SET sort_order=? WHERE id=?",
        };
        let tx = self.db.transaction()?;
        for (n, id) in ids.iter().enumerate() { tx.execute(sql, params![n as i64, id])?; }
        tx.commit()
    }
    pub fn import(&mut self, src: &str, now: i64) -> R<usize> {
        self.db.execute_batch("BEGIN")?;
        let r = (|| {
            let mut n = 0;
            for it in html::parse(src) {
                if self.bookmark_for(&it.url).is_some() { continue }
                let folder = match &it.folder {
                    None => None,
                    Some(name) => Some(match self.db.query_row("SELECT id FROM bookmark_folders WHERE name=?", [name], |r| r.get(0)).optional()? {
                        Some(id) => id,
                        None => self.folder_save(None, name)?,
                    }),
                };
                self.bookmark_save(None, &it.title, &it.url, folder, now)?;
                n += 1;
            }
            Ok(n)
        })();
        self.db.execute_batch(if r.is_ok() { "COMMIT" } else { "ROLLBACK" })?;
        r
    }
    pub fn export(&self) -> R<String> {
        let mut groups: Vec<(Option<i64>, Option<String>, Vec<(String, String)>)> = vec![];
        let mut st = self.db.prepare("SELECT b.title,b.url,b.folder_id,f.name FROM bookmarks b LEFT JOIN bookmark_folders f ON f.id=b.folder_id ORDER BY f.sort_order,f.id,b.sort_order,b.id")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let k: Option<i64> = r.get(2)?;
            if groups.last().map(|g| g.0 != k).unwrap_or(true) { groups.push((k, r.get(3)?, vec![])); }
            groups.last_mut().unwrap().2.push((r.get(0)?, r.get(1)?));
        }
        Ok(html::write(&groups.into_iter().map(|g| (g.1, g.2)).collect::<Vec<_>>()))
    }

    // ---- kısayollar
    pub fn shortcuts(&self) -> R<Vec<Value>> {
        self.list("SELECT s.id,s.title,s.url,(SELECT favicon FROM history h WHERE h.url=s.url) FROM shortcuts s ORDER BY sort_order,s.id", [], |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "icon": r.get::<_, Option<String>>(3)?}))
        })
    }
    pub fn shortcut_save(&self, id: Option<i64>, title: &str, url: &str) -> R<()> {
        match id {
            Some(i) => self.db.execute("UPDATE shortcuts SET title=?,url=? WHERE id=?", params![title, url, i]),
            None => self.db.execute("INSERT INTO shortcuts(title,url,sort_order) VALUES(?,?,(SELECT COALESCE(MAX(sort_order),0)+1 FROM shortcuts))", [title, url]),
        }.map(drop)
    }
    pub fn shortcut_delete(&self, id: i64) -> R<()> { self.db.execute("DELETE FROM shortcuts WHERE id=?", [id]).map(drop) }

    // ---- indirmeler
    pub fn download_add(&self, name: &str, url: &str, path: &str, now: i64) -> R<i64> {
        self.db.execute("INSERT INTO downloads(filename,url,file_path,status,created_at) VALUES(?,?,?,'active',?)", params![name, url, path, now])?;
        Ok(self.db.last_insert_rowid())
    }
    pub fn download_update(&self, id: i64, done: i64, total: i64, status: &str) -> R<()> {
        self.db.execute("UPDATE downloads SET downloaded_size=?,total_size=?,status=? WHERE id=?", params![done, total, status, id]).map(drop)
    }
    pub fn download_path(&self, id: i64) -> Option<String> {
        self.db.query_row("SELECT file_path FROM downloads WHERE id=?", [id], |r| r.get(0)).optional().ok().flatten()
    }
    pub fn download_delete(&self, id: i64) -> R<()> { self.db.execute("DELETE FROM downloads WHERE id=?", [id]).map(drop) }
    pub fn downloads(&self) -> R<Vec<Value>> {
        self.list("SELECT id,filename,url,total_size,downloaded_size,status,created_at FROM downloads ORDER BY id DESC LIMIT 300", [], |r| {
            Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?, "total": r.get::<_, i64>(3)?,
                "done": r.get::<_, i64>(4)?, "status": r.get::<_, String>(5)?, "at": r.get::<_, i64>(6)?}))
        })
    }
}

/// Uzak sunucunun önerdiği dosya adını güvenli hale getirir ve var olan dosyanın üzerine yazmaz.
pub fn safe_name(suggested: &str, exists: impl Fn(&str) -> bool) -> String {
    let base = suggested.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base.chars().filter(|c| !c.is_control() && !":*?\"<>|".contains(*c)).collect();
    let mut clean = clean.trim_matches([' ', '.']).to_string();
    if clean.is_empty() { clean = "indirme".into() }
    let (mut stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 12 => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    stem = stem.chars().take(80).collect();
    let mut name = format!("{stem}{ext}");
    let mut n = 1;
    while exists(&name) { name = format!("{stem} ({n}){ext}"); n += 1; }
    name
}
