#[cfg(target_os = "ios")]
mod shell;

#[cfg(target_os = "ios")]
fn main() { shell::run() }

/// Bilgisayarda çalıştırılınca yalnızca arayüzü denemek için küçük bir yerel sunucu açar.
/// Web sayfası göstermez; çekirdek ve veritabanı gerçektir.
#[cfg(not(target_os = "ios"))]
fn main() {
    use inho_core::{Browser, Effect};
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Read, Write};
    let mut b = Browser::new(std::env::args().nth(1).as_deref()).expect("veritabanı");
    let l = std::net::TcpListener::bind("127.0.0.1:4173").expect("port 4173 dolu");
    println!("INHO arayüz önizlemesi: http://127.0.0.1:4173");
    for c in l.incoming().flatten() {
        let mut r = BufReader::new(&c);
        let (mut first, mut len) = (String::new(), 0usize);
        let _ = r.read_line(&mut first);
        loop {
            let mut h = String::new();
            if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" { break }
            if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") { len = v.trim().parse().unwrap_or(0) }
        }
        let mut body = vec![0; len];
        let _ = r.read_exact(&mut body);
        let (kind, out) = if first.starts_with("POST") {
            let m: Value = serde_json::from_slice(&body).unwrap_or_default();
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
            let mut fx = vec![];
            let res = b.dispatch(m["cmd"].as_str().unwrap_or(""), &m["args"], now, &mut fx);
            for f in fx {
                if let Effect::Load(id, url) = f {
                    if url.contains("hata") {
                        let t = b.tab(id).unwrap();
                        t.loading = false;
                        t.error = Some(json!({"kind": "offline", "detail": "önizleme"}));
                        continue;
                    }
                    b.committed(id, &url, now);
                    let h = inho_core::omnibox::host(&url);
                    b.finished(id, &h, None);
                    let t = b.tab(id).unwrap();
                    t.loading = false; t.progress = 1.0; t.back = true;
                }
            }
            let v = match res { Ok(v) => json!({"ok": v, "state": b.state()}), Err(e) => json!({"err": e, "state": b.state()}) };
            ("application/json", v.to_string())
        } else { ("text/html; charset=utf-8", include_str!("../../ui/index.html").to_string()) };
        let _ = write!(&c, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
    }
}
