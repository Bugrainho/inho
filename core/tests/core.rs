use inho_core::{html, omnibox::*, store::safe_name, Browser, Effect};
use serde_json::{json, Value};

fn run(b: &mut Browser, c: &str, a: Value) -> (Value, Vec<Effect>) {
    let mut fx = vec![];
    let v = b.dispatch(c, &a, 1000, &mut fx).unwrap();
    (v, fx)
}

#[test]
fn adres_ve_arama() {
    let r = |s: &str| resolve(s, "google").unwrap();
    assert_eq!(r("google.com"), "https://google.com/");
    assert_eq!(r("https://github.com"), "https://github.com/");
    assert_eq!(r("youtube"), "https://www.google.com/search?q=youtube");
    assert!(r("en iyi rust kitapları").starts_with("https://www.google.com/search?q=en+iyi+rust"));
    assert_eq!(r("türkiye.com.tr/a?b=1"), "https://xn--trkiye-3ya.com.tr/a?b=1");
    assert_eq!(r("192.168.1.1:8080/x"), "http://192.168.1.1:8080/x");
    assert_eq!(r("localhost:3000"), "http://localhost:3000/");
    for q in ["3.14", "javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", "a@b.com", "ne?", "node.js nedir", "..", "http://"] {
        assert!(r(q).starts_with("https://www.google.com/search?q="), "{q}");
    }
    assert!(resolve("x y", "duckduckgo").unwrap().starts_with("https://duckduckgo.com/?q="));
    assert!(resolve("  ", "google").is_none());
}

#[test]
fn dosya_adi_guvenli() {
    assert_eq!(safe_name("../../etc/passwd", |_| false), "passwd");
    assert_eq!(safe_name("..", |_| false), "indirme");
    assert_eq!(safe_name("a.pdf", |n| n == "a.pdf" || n == "a (1).pdf"), "a (2).pdf");
}

#[test]
fn sekmeler() {
    let mut b = Browser::new(None).unwrap();
    let first = b.active;
    for i in 0..11 { run(&mut b, "tabNew", json!({"url": format!("https://s{i}.com")})); }
    assert_eq!(b.tabs.len(), 12);
    let last = b.active;
    let (_, fx) = run(&mut b, "nav", json!({"input": "ornek.com"}));
    assert_eq!(fx, vec![Effect::Load(last, "https://ornek.com/".into())]);
    assert_eq!(b.tabs.iter().filter(|t| t.url == "https://ornek.com/").count(), 1); // diğer sekmeler etkilenmez
    run(&mut b, "tabClose", json!({"id": last}));
    assert_eq!(b.tabs.len(), 11);
    assert_ne!(b.active, last);
    run(&mut b, "tabReopen", json!({}));
    assert_eq!(b.get(b.active).unwrap().url, "https://ornek.com/");
    let a = b.active;
    run(&mut b, "tabPin", json!({"id": a}));
    assert!(b.tabs[0].pinned && b.tabs[0].id == a);
    run(&mut b, "tabCloseOthers", json!({"id": first}));
    assert_eq!(b.tabs.len(), 2);
    assert_eq!(b.active, first);
    run(&mut b, "tabPin", json!({"id": a}));
    run(&mut b, "tabCloseAll", json!({}));
    assert_eq!(b.tabs.len(), 1);
    assert_eq!(b.tabs[0].url, "");
}

#[test]
fn oturum_ve_gizli_mod() {
    let f = std::env::temp_dir().join(format!("inho-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&f);
    let p = f.to_str().unwrap();
    {
        let mut b = Browser::new(Some(p)).unwrap();
        let t = b.active;
        run(&mut b, "nav", json!({"input": "normal.com"}));
        b.committed(t, "https://normal.com/", 5);
        b.finished(t, "Normal", None);
        let g = run(&mut b, "tabNew", json!({"private": true, "url": "gizli.com"})).0.as_u64().unwrap() as u32;
        b.committed(g, "https://gizli.com/", 6);
        b.finished(g, "Gizli", Some("https://gizli.com/i.png"));
        assert_eq!(run(&mut b, "histList", json!({})).0.as_array().unwrap().len(), 1);
        let (_, fx) = run(&mut b, "tabClose", json!({"id": g}));
        assert!(fx.contains(&Effect::PrivateEnded));
        run(&mut b, "tabNew", json!({"private": true, "url": "gizli.com"}));
        run(&mut b, "set", json!({"key": "theme", "value": "dark"}));
    }
    let mut b = Browser::new(Some(p)).unwrap();
    assert_eq!(b.tabs.len(), 1);
    assert_eq!((b.tabs[0].url.as_str(), b.tabs[0].title.as_str()), ("https://normal.com/", "Normal"));
    assert_eq!(b.setting("theme"), "dark");
    run(&mut b, "tabReopen", json!({}));
    assert!(b.tabs.iter().all(|t| !t.url.contains("gizli")));
    let bytes = std::fs::read(p).unwrap();
    assert!(!bytes.windows(5).any(|w| w == b"gizli"), "gizli adres diske yazılmış");
    let _ = std::fs::remove_file(f);
}

#[test]
fn yer_imi_gecmis_oneri() {
    let mut b = Browser::new(None).unwrap();
    let f = run(&mut b, "folderSave", json!({"name": "İş & <Okul>"})).0;
    let x = run(&mut b, "bmSave", json!({"title": "Rust \"Kitabı\"", "url": "doc.rust-lang.org/book/?a=1&b=2", "folder": f})).0;
    let y = run(&mut b, "bmSave", json!({"title": "Yeni ad", "url": "https://doc.rust-lang.org/book/?a=1&b=2", "folder": f})).0;
    assert_eq!(x, y);
    run(&mut b, "bmSave", json!({"title": "Kök", "url": "kok.com"}));
    let h = run(&mut b, "bmExport", json!({})).0;
    let mut c = Browser::new(None).unwrap();
    assert_eq!(run(&mut c, "bmImport", json!({"html": h})).0, json!(2));
    assert_eq!(run(&mut c, "bmImport", json!({"html": h})).0, json!(0));
    let l = run(&mut c, "bmList", json!({})).0;
    assert_eq!(l["folders"][0]["name"], "İş & <Okul>");
    assert_eq!(html::parse(h.as_str().unwrap()).iter().filter(|i| i.folder.is_none()).count(), 1);
    assert_eq!(run(&mut b, "bmSearch", json!({"q": "KOK"})).0.as_array().unwrap().len(), 1);
    run(&mut b, "folderDelete", json!({"id": f}));
    assert_eq!(run(&mut b, "bmList", json!({})).0["items"].as_array().unwrap().len(), 1);

    let t = b.active;
    for (i, u) in ["https://www.haber.com/", "https://x.com/haber_1", "https://www.haber.com/"].iter().enumerate() {
        b.committed(t, u, 100 + i as i64);
        b.finished(t, "Güncel Haberler", None);
    }
    let l = run(&mut b, "histList", json!({"q": "guncel"})).0;
    assert_eq!(l[0]["count"], 2);
    assert_eq!(run(&mut b, "histList", json!({"q": "%"})).0, json!([]));
    let sg = run(&mut b, "suggest", json!({"q": "hab"})).0;
    assert_eq!(sg["items"][0]["url"], "https://www.haber.com/");
    run(&mut b, "histClear", json!({"since": 102}));
    assert_eq!(run(&mut b, "histList", json!({})).0.as_array().unwrap().len(), 1);
    assert!(b.dispatch("set", &json!({"key": "kotu", "value": "1"}), 0, &mut vec![]).is_err());
    assert!(b.dispatch("bmSave", &json!({"url": "javascript:alert(1)"}), 0, &mut vec![]).is_err());
}
