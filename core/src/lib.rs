//! INHO çekirdeği: platformdan bağımsız tarayıcı mantığı.
//! Web motoruna doğrudan dokunmaz; yapılacak işi `Effect` olarak motor katmanına bildirir.
pub mod html;
pub mod omnibox;
pub mod store;

use serde::Serialize;
use serde_json::{json, Value};
use store::Store;

#[derive(Debug, Clone, PartialEq)]
pub enum Effect { Load(u32, String), Reload(u32), Stop(u32), Back(u32), Forward(u32), Close(u32), Activate(u32), PrivateEnded }

#[derive(Debug, Clone, Default, Serialize)]
pub struct Tab {
    pub id: u32, pub url: String, pub title: String, pub icon: Option<String>,
    pub loading: bool, pub progress: f64, pub back: bool, pub forward: bool,
    pub private: bool, pub pinned: bool, pub desktop: bool, pub zoom: f64,
    pub error: Option<Value>,
}

pub struct Browser { pub store: Store, pub tabs: Vec<Tab>, pub active: u32, next: u32 }

const DEFAULTS: &[(&str, &str)] = &[("engine", "google"), ("theme", "system"), ("restore", "1"), ("bar", "0"), ("home", ""),
    ("accent", ""), ("bg", "default"), ("bgColor", "#2B3A55"), ("bgImage", "")];

type Res = Result<Value, String>;
fn db<T>(r: rusqlite::Result<T>) -> Result<T, String> { r.map_err(|e| { eprintln!("inho veritabanı: {e}"); "Veritabanına yazılamadı.".into() }) }
fn s<'a>(a: &'a Value, k: &str) -> &'a str { a[k].as_str().unwrap_or("") }
fn ids(a: &Value) -> Vec<i64> { a["ids"].as_array().map(|v| v.iter().filter_map(Value::as_i64).collect()).unwrap_or_default() }

impl Browser {
    pub fn new(path: Option<&str>) -> Result<Self, String> {
        let store = Store::open(path).map_err(|e| e.to_string())?;
        let mut b = Browser { store, tabs: vec![], active: 0, next: 1 };
        if b.setting("restore") == "1" {
            let rows: Vec<(String, String, bool, bool)> = {
                let mut st = b.store.db.prepare("SELECT url,title,pinned,active FROM session_tabs ORDER BY position").map_err(|e| e.to_string())?;
                let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(|e| e.to_string())?;
                r.flatten().collect()
            };
            for (url, title, pinned, active) in rows {
                let id = b.add(&url, false, None);
                let t = b.tab(id).unwrap();
                t.title = title; t.pinned = pinned;
                if active { b.active = id }
            }
        }
        if b.tabs.is_empty() { b.active = b.add("", false, None) }
        if b.active == 0 { b.active = b.tabs[0].id }
        Ok(b)
    }
    pub fn setting(&self, k: &str) -> String {
        self.store.get(k).unwrap_or_else(|| DEFAULTS.iter().find(|d| d.0 == k).map(|d| d.1).unwrap_or("").into())
    }
    pub fn tab(&mut self, id: u32) -> Option<&mut Tab> { self.tabs.iter_mut().find(|t| t.id == id) }
    pub fn get(&self, id: u32) -> Option<&Tab> { self.tabs.iter().find(|t| t.id == id) }
    fn pos(&self, id: u32) -> Option<usize> { self.tabs.iter().position(|t| t.id == id) }

    pub fn add(&mut self, url: &str, private: bool, after: Option<u32>) -> u32 {
        let id = self.next;
        self.next += 1;
        let mut at = after.and_then(|a| self.pos(a)).map(|p| p + 1).unwrap_or(self.tabs.len());
        at = at.max(self.tabs.iter().filter(|t| t.pinned).count());
        self.tabs.insert(at, Tab { id, url: url.into(), private, zoom: 1.0, ..Default::default() });
        id
    }
    pub fn save_session(&mut self) {
        let active = self.active;
        let rows: Vec<_> = self.tabs.iter().filter(|t| !t.private && (t.url.is_empty() || t.url.starts_with("http"))).map(|t| (t.url.clone(), t.title.clone(), t.pinned, t.id == active)).collect();
        let r = (|| {
            let tx = self.store.db.transaction()?;
            tx.execute("DELETE FROM session_tabs", [])?;
            for (i, r) in rows.iter().enumerate() {
                tx.execute("INSERT INTO session_tabs VALUES(?,?,?,?,?)", rusqlite::params![i as i64, r.0, r.1, r.2, r.3])?;
            }
            tx.commit()
        })();
        let _ = db(r);
    }
    pub fn close(&mut self, id: u32, now: i64, fx: &mut Vec<Effect>) {
        let Some(p) = self.pos(id) else { return };
        let t = self.tabs.remove(p);
        fx.push(Effect::Close(id));
        if !t.private && !t.url.is_empty() {
            let _ = db(self.store.db.execute("INSERT INTO closed_tabs(url,title,closed_at) VALUES(?,?,?)", rusqlite::params![t.url, t.title, now]));
            let _ = db(self.store.db.execute("DELETE FROM closed_tabs WHERE id NOT IN (SELECT id FROM closed_tabs ORDER BY id DESC LIMIT 25)", []));
        }
        if t.private && !self.tabs.iter().any(|x| x.private) { fx.push(Effect::PrivateEnded) }
        if self.active == id {
            // önce aynı türden komşu sekme, yoksa herhangi bir normal sekme
            let next = self.tabs[p.min(self.tabs.len())..].iter().chain(self.tabs[..p.min(self.tabs.len())].iter().rev())
                .find(|x| x.private == t.private).or(self.tabs.first()).map(|x| x.id);
            let next = next.unwrap_or_else(|| self.add("", false, None));
            self.active = next;
            fx.push(Effect::Activate(next));
        }
    }
    fn go(&mut self, id: u32, url: String, fx: &mut Vec<Effect>) {
        if let Some(t) = self.tab(id) {
            t.url = url.clone(); t.title.clear(); t.icon = None; t.error = None; t.loading = true; t.progress = 0.05;
            fx.push(Effect::Load(id, url));
        }
    }
    pub fn open(&mut self, url: &str, private: bool, background: bool, fx: &mut Vec<Effect>) -> u32 {
        let id = self.add(url, private, Some(self.active));
        if !url.is_empty() { self.go(id, url.into(), fx) }
        if !background { self.active = id; fx.push(Effect::Activate(id)) }
        id
    }
    /// Sayfa gerçekten açıldığında motor katmanı çağırır.
    pub fn committed(&mut self, id: u32, url: &str, now: i64) {
        let Some(t) = self.tab(id) else { return };
        if omnibox::host(&t.url) != omnibox::host(url) { t.icon = None }
        t.url = url.into(); t.error = None;
        if !t.private && url.starts_with("http") { let _ = db(self.store.visit(url, "", now)); }
        self.save_session();
    }
    pub fn finished(&mut self, id: u32, title: &str, icon: Option<&str>) {
        let Some(t) = self.tab(id) else { return };
        t.title = title.into();
        if !t.private { t.icon = icon.map(Into::into) }
        let (url, private) = (t.url.clone(), t.private);
        if !private { let _ = db(self.store.update_visit(&url, title, icon)); self.save_session() }
    }

    pub fn state(&self) -> Value {
        // arka plan görseli büyük olduğu için ayrı komutla istenir
        let set: serde_json::Map<String, Value> = DEFAULTS.iter().filter(|d| d.0 != "bgImage").map(|d| (d.0.to_string(), Value::String(self.setting(d.0)))).collect();
        let bm = self.get(self.active).and_then(|t| self.store.bookmark_for(&t.url));
        let closed: i64 = self.store.db.query_row("SELECT COUNT(*) FROM closed_tabs", [], |r| r.get(0)).unwrap_or(0);
        json!({"tabs": self.tabs, "active": self.active, "settings": set, "bookmark": bm, "closed": closed})
    }

    pub fn dispatch(&mut self, cmd: &str, a: &Value, now: i64, fx: &mut Vec<Effect>) -> Res {
        let id = a["id"].as_u64().map(|x| x as u32).unwrap_or(self.active);
        let rid = a["id"].as_i64();
        let mut session = false;
        let out = match cmd {
            "state" => self.state(),
            "nav" => {
                let engine = self.setting("engine");
                if let Some(u) = omnibox::resolve(s(a, "input"), &engine) { self.go(self.active, u, fx) }
                Value::Null
            }
            "home" => {
                let h = self.setting("home");
                match omnibox::as_url(&h) {
                    Some(u) => self.go(self.active, u, fx),
                    None => { self.open("", self.get(self.active).is_some_and(|t| t.private), false, fx); }
                }
                session = true; Value::Null
            }
            "reload" => {
                match self.get(id).cloned() {
                    Some(t) if t.error.is_some() => self.go(id, t.url, fx),
                    Some(t) if !t.url.is_empty() => fx.push(Effect::Reload(id)),
                    _ => {}
                }
                Value::Null
            }
            "stop" => { fx.push(Effect::Stop(id)); Value::Null }
            "back" => { fx.push(Effect::Back(id)); Value::Null }
            "forward" => { fx.push(Effect::Forward(id)); Value::Null }
            "tabNew" => {
                let url = omnibox::as_url(s(a, "url")).unwrap_or_default();
                let n = self.open(&url, a["private"] == true, a["bg"] == true, fx);
                session = true; json!(n)
            }
            "tabSelect" => { if self.get(id).is_some() { self.active = id; fx.push(Effect::Activate(id)); session = true } Value::Null }
            "tabClose" => { self.close(id, now, fx); session = true; Value::Null }
            "tabCloseOthers" => {
                let p = self.get(id).is_some_and(|t| t.private);
                let v: Vec<u32> = self.tabs.iter().filter(|t| t.id != id && !t.pinned && t.private == p).map(|t| t.id).collect();
                if self.get(id).is_some() && self.active != id { self.active = id; fx.push(Effect::Activate(id)) }
                for i in v { self.close(i, now, fx) }
                session = true; Value::Null
            }
            "tabCloseAll" => {
                let p = a["private"] == true;
                let v: Vec<u32> = self.tabs.iter().filter(|t| !t.pinned && t.private == p).map(|t| t.id).collect();
                for i in v { self.close(i, now, fx) }
                session = true; Value::Null
            }
            "tabPin" => {
                if let Some(p) = self.pos(id) {
                    let mut t = self.tabs.remove(p);
                    t.pinned = !t.pinned;
                    let n = self.tabs.iter().filter(|t| t.pinned).count();
                    self.tabs.insert(n, t);
                    session = true;
                }
                Value::Null
            }
            "tabDuplicate" => {
                if let Some(t) = self.get(id).cloned() {
                    self.open(&t.url, t.private, false, fx);
                    session = true;
                }
                Value::Null
            }
            "tabOrder" => {
                let order = ids(a);
                self.tabs.sort_by_key(|t| (!t.pinned, order.iter().position(|x| *x == t.id as i64).unwrap_or(usize::MAX)));
                session = true; Value::Null
            }
            "tabReopen" => {
                let r: Option<(i64, String, String)> = self.store.db.query_row("SELECT id,url,title FROM closed_tabs ORDER BY id DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
                if let Some((cid, url, _)) = r {
                    db(self.store.db.execute("DELETE FROM closed_tabs WHERE id=?", [cid]))?;
                    self.open(&url, false, false, fx);
                    session = true;
                }
                Value::Null
            }
            "suggest" => {
                let q = s(a, "q");
                let mut v = db(self.store.suggest(q))?;
                let f = omnibox::fold(q);
                for t in self.tabs.iter().filter(|t| t.id != self.active && !t.private && !t.url.is_empty()) {
                    if !f.trim().is_empty() && omnibox::fold(&format!("{} {}", t.title, t.url)).contains(f.trim()) {
                        v.retain(|x| x["url"] != t.url);
                        v.insert(0, json!({"kind": "tab", "id": t.id, "title": t.title, "url": t.url}));
                        break;
                    }
                }
                json!({"direct": omnibox::as_url(q.trim()), "items": v})
            }
            "bmList" => db(self.store.bookmarks())?,
            "bmSearch" => json!(db(self.store.bookmark_search(s(a, "q")))?),
            "bmSave" => {
                let url = omnibox::as_url(s(a, "url").trim()).ok_or("Geçerli bir adres yaz.")?;
                let title = Some(s(a, "title").trim()).filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| omnibox::host(&url));
                json!(db(self.store.bookmark_save(rid, &title, &url, a["folder"].as_i64(), now))?)
            }
            "bmDelete" => { db(self.store.bookmark_delete(rid.ok_or("Kayıt yok.")?))?; Value::Null }
            "bmOrder" => { db(self.store.reorder("bookmarks", &ids(a)))?; Value::Null }
            "folderSave" => {
                let n = s(a, "name").trim();
                if n.is_empty() { return Err("Klasör adı boş olamaz.".into()) }
                json!(db(self.store.folder_save(rid, n))?)
            }
            "folderDelete" => { db(self.store.folder_delete(rid.ok_or("Klasör yok.")?))?; Value::Null }
            "bmImport" => json!(db(self.store.import(s(a, "html"), now))?),
            "bmExport" => json!(db(self.store.export())?),
            "histList" => json!(db(self.store.history(s(a, "q"), a["offset"].as_i64().unwrap_or(0)))?),
            "histDelete" => { db(self.store.history_delete(&ids(a)))?; Value::Null }
            "histClear" => { db(self.store.history_clear(a["since"].as_i64().ok_or("Süre seç.")?))?; Value::Null }
            "scList" => json!(db(self.store.shortcuts())?),
            "scSave" => {
                let url = omnibox::as_url(s(a, "url").trim()).ok_or("Geçerli bir adres yaz.")?;
                let t = Some(s(a, "title").trim()).filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| omnibox::host(&url));
                db(self.store.shortcut_save(rid, &t, &url))?; Value::Null
            }
            "scDelete" => { db(self.store.shortcut_delete(rid.ok_or("Kısayol yok.")?))?; Value::Null }
            "scOrder" => { db(self.store.reorder("shortcuts", &ids(a)))?; Value::Null }
            "set" => {
                let k = s(a, "key");
                if !DEFAULTS.iter().any(|d| d.0 == k) { return Err("Bilinmeyen ayar.".into()) }
                db(self.store.set(k, s(a, "value")))?; Value::Null
            }
            "bgImage" => json!(self.setting("bgImage")),
            "dlList" => json!(db(self.store.downloads())?),
            _ => return Err(format!("Bilinmeyen komut: {cmd}")),
        };
        if session { self.save_session() }
        Ok(out)
    }
}
