//! iPhone katmanı. Her sekme ayrı bir WKWebView'dur; INHO arayüzü bunlardan bağımsız bir
//! WKWebView'da çalışır. Rust komutlarına yalnızca arayüz erişebilir, web sayfaları erişemez.
#![allow(deprecated)]
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use block2::{DynBlock, RcBlock};
use inho_core::{store::safe_name, Browser, Effect};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::*;
use objc2_ui_kit::*;
use objc2_web_kit::*;
use serde_json::{json, Value};

const UI: &str = include_str!("../../ui/index.html");
const UA_DESKTOP: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15";
const ICON_JS: &str = "(()=>{const q=s=>document.querySelector(s);const l=q('link[rel=\"apple-touch-icon\"]')||q('link[rel~=\"icon\"]');return l&&l.href||location.origin+'/favicon.ico'})()";

struct Download { row: i64, item: Retained<WKDownload>, path: String, name: String, private: bool, bytes: i64, seen: Instant, speed: f64 }

struct App {
    mtm: MainThreadMarker,
    core: RefCell<Browser>,
    delegate: Retained<Delegate>,
    vc: Retained<UIViewController>,
    root: Retained<UIView>,
    window: Retained<UIWindow>,
    cover: Retained<UIView>,
    chrome: Retained<WKWebView>,
    views: RefCell<HashMap<u32, Retained<WKWebView>>>,
    private_store: RefCell<Option<Retained<WKWebsiteDataStore>>>,
    downloads: RefCell<Vec<Download>>,
    paused: RefCell<HashMap<i64, (Retained<NSData>, String, String, bool)>>,
    crashes: RefCell<HashMap<u32, Instant>>,
    overlay: Cell<bool>,
    insets: Cell<(f64, f64)>,
    last_state: RefCell<String>,
    db_failed: bool,
}

thread_local!(static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) });
fn app() -> Option<Rc<App>> { APP.with(|a| a.borrow().clone()) }

fn now() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0) }
fn ns(s: &str) -> Retained<NSString> { NSString::from_str(s) }
fn nsurl(s: &str) -> Option<Retained<NSURL>> { NSURL::URLWithString(&ns(s)) }
fn url_of(v: &WKWebView) -> Option<String> { unsafe { v.URL() }.and_then(|u| u.absoluteString()).map(|s| s.to_string()) }
fn scheme(u: &str) -> &str { u.split(':').next().unwrap_or("") }
fn docs() -> String { format!("{}/Documents", std::env::var("HOME").unwrap_or_default()) }

/// Google gibi siteler gömülü görünümde girişi reddediyor; motor sürümü gerçek iOS sürümüdür.
fn ua_suffix(mtm: MainThreadMarker) -> String {
    let v = UIDevice::currentDevice(mtm).systemVersion().to_string();
    let v: Vec<&str> = v.split('.').take(2).collect();
    format!("Version/{} Mobile/15E148 Safari/604.1", v.join("."))
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("ana iş parçacığı");
    // sınıf adı Info.plist içinde geçiyor; açılıştan önce kaydedilmeli
    let _ = SceneDelegate::class();
    UIApplication::main(None, Some(&NSString::from_class(AppDelegate::class())), mtm);
}

define_class!(
    #[unsafe(super(UIResponder))]
    #[thread_kind = MainThreadOnly]
    #[name = "InhoAppDelegate"]
    struct AppDelegate;
    unsafe impl NSObjectProtocol for AppDelegate {}
    unsafe impl UIApplicationDelegate for AppDelegate {}
);

define_class!(
    #[unsafe(super(UIResponder))]
    #[thread_kind = MainThreadOnly]
    #[name = "InhoSceneDelegate"]
    struct SceneDelegate;
    unsafe impl NSObjectProtocol for SceneDelegate {}
    unsafe impl UISceneDelegate for SceneDelegate {
        #[unsafe(method(scene:willConnectToSession:options:))]
        fn scene_will_connect(&self, scene: &UIScene, _s: &UISceneSession, _o: &UISceneConnectionOptions) {
            if let Some(ws) = scene.downcast_ref::<UIWindowScene>() { start(ws, self.mtm()) }
        }
        // Uygulama değiştiricide gizli sekmenin içeriği görünmesin
        #[unsafe(method(sceneWillResignActive:))]
        fn resign(&self, _s: &UIScene) {
            if let Some(a) = app() {
                let private = { let c = a.core.borrow(); c.get(c.active).is_some_and(|t| t.private) };
                if private { a.root.bringSubviewToFront(&a.cover); a.cover.setHidden(false) }
            }
        }
        #[unsafe(method(sceneDidBecomeActive:))]
        fn active(&self, _s: &UIScene) { if let Some(a) = app() { a.cover.setHidden(true) } }
        #[unsafe(method(sceneDidEnterBackground:))]
        fn background(&self, _s: &UIScene) { if let Some(a) = app() { a.core.borrow_mut().save_session() } }
    }
    unsafe impl UIWindowSceneDelegate for SceneDelegate {}
);

fn start(scene: &UIWindowScene, mtm: MainThreadMarker) {
    let window = UIWindow::initWithWindowScene(UIWindow::alloc(mtm), scene);
    let vc = UIViewController::new(mtm);
    window.setRootViewController(Some(&vc));
    let root = vc.view().expect("kök görünüm");
    root.setBackgroundColor(Some(&UIColor::systemBackgroundColor()));
    let cover = UIView::initWithFrame(UIView::alloc(mtm), root.bounds());
    cover.setBackgroundColor(Some(&UIColor::blackColor()));
    cover.setHidden(true);

    let dir = format!("{}/Library/Application Support/INHO", std::env::var("HOME").unwrap_or_default());
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::create_dir_all(docs());
    let (core, db_failed) = match Browser::new(Some(&format!("{dir}/inho.db"))) {
        Ok(c) => (c, false),
        Err(e) => { eprintln!("inho: veritabanı açılamadı: {e}"); (Browser::new(None).expect("bellek veritabanı"), true) }
    };

    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(mtm), init] };
    let flex = UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight;
    let chrome = unsafe {
        let cfg = WKWebViewConfiguration::new(mtm);
        cfg.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
        cfg.userContentController().addScriptMessageHandler_name(ProtocolObject::from_ref(&*delegate), &ns("inho"));
        let v = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), root.bounds(), &cfg);
        v.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        v.setOpaque(false);
        v.setBackgroundColor(Some(&UIColor::clearColor()));
        let sv: Retained<UIScrollView> = msg_send![&v, scrollView];
        sv.setScrollEnabled(false);
        sv.setContentInsetAdjustmentBehavior(UIScrollViewContentInsetAdjustmentBehavior::Never);
        v
    };
    chrome.setAutoresizingMask(flex);
    cover.setAutoresizingMask(flex);
    root.addSubview(&chrome);
    root.addSubview(&cover);
    let a = Rc::new(App {
        mtm, core: RefCell::new(core), delegate: delegate.clone(), vc, root, window: window.clone(), cover, chrome,
        views: Default::default(), private_store: Default::default(), downloads: Default::default(), paused: Default::default(),
        crashes: Default::default(), overlay: Cell::new(false), insets: Cell::new((0.0, 0.0)), last_state: Default::default(), db_failed,
    });
    APP.with(|x| *x.borrow_mut() = Some(a.clone()));
    a.load_chrome();
    window.makeKeyAndVisible();
    let active = a.core.borrow().active;
    let mut fx = vec![Effect::Activate(active)];
    // otomatik simülatör denemesi açılacak adresi buradan verir
    if let Ok(u) = std::env::var("INHO_URL") { let _ = a.core.borrow_mut().dispatch("nav", &json!({"input": u}), now(), &mut fx); }
    a.apply(fx);
    unsafe {
        let t = NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(0.3, &delegate, sel!(tick:), None, true);
        t.setTolerance(0.1);
        // yalnızca deneme derlemesinde: otomatik senaryo (ci/senaryo.js)
        #[cfg(debug_assertions)]
        NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(4.0, &delegate, sel!(scenario:), None, false);
    }
}

impl App {
    fn load_chrome(&self) { unsafe { self.chrome.loadHTMLString_baseURL(&ns(UI), None); } }
    fn js(&self, code: &str) { unsafe { self.chrome.evaluateJavaScript_completionHandler(&ns(code), None) } }
    fn toast(&self, m: &str) { self.js(&format!("INHO.toast({})", json!(m))) }
    fn reply(&self, n: i64, r: Result<Value, String>) {
        let (ok, v) = match r { Ok(v) => (true, v), Err(e) => (false, json!(e)) };
        self.js(&format!("INHO.reply({n},{ok},{v})"));
    }
    fn push(&self) {
        let s = self.core.borrow().state().to_string();
        if *self.last_state.borrow() != s {
            self.js(&format!("INHO.state({s})"));
            *self.last_state.borrow_mut() = s;
        }
        self.style();
        self.arrange();
    }
    fn style(&self) {
        let c = self.core.borrow();
        let private = c.get(c.active).is_some_and(|t| t.private);
        let st = match c.setting("theme").as_str() {
            _ if private => UIUserInterfaceStyle::Dark,
            "dark" => UIUserInterfaceStyle::Dark,
            "light" => UIUserInterfaceStyle::Light,
            _ => UIUserInterfaceStyle::Unspecified,
        };
        drop(c);
        if self.window.overrideUserInterfaceStyle() != st { self.window.setOverrideUserInterfaceStyle(st) }
    }
    fn id_of(&self, v: &WKWebView) -> Option<u32> {
        self.views.borrow().iter().find(|(_, x)| std::ptr::eq(&***x, v)).map(|(i, _)| *i)
    }
    fn active_view(&self) -> Option<Retained<WKWebView>> {
        let id = self.core.borrow().active;
        self.views.borrow().get(&id).cloned()
    }

    /// Etkin sayfayı üst ve alt çubukların arasına yerleştirir.
    fn arrange(&self) {
        let (active, blocked) = {
            let c = self.core.borrow();
            (c.active, c.get(c.active).is_none_or(|t| t.error.is_some() || t.url.is_empty()))
        };
        let b = self.root.bounds();
        let (top, bottom) = self.insets.get();
        let f = CGRect { origin: CGPoint { x: 0.0, y: top }, size: CGSize { width: b.size.width, height: (b.size.height - top - bottom).max(0.0) } };
        let views: Vec<_> = self.views.borrow().iter().map(|(i, v)| (*i, v.clone())).collect();
        for (id, v) in views {
            let show = id == active && !blocked && top > 0.0;
            if v.isHidden() == show { v.setHidden(!show) }
            if show && v.frame() != f { v.setFrame(f) }
        }
        // alt görünümlerin sırası: açık panel varken arayüz üstte, yoksa sayfa üstte
        let front = if self.overlay.get() { Some(Retained::into_super(self.chrome.clone())) } else { self.active_view().map(Retained::into_super) };
        if let Some(v) = front {
            let on_top = self.root.subviews().lastObject().is_some_and(|x| std::ptr::eq(&*x, &*v));
            if self.cover.isHidden() && !on_top { self.root.bringSubviewToFront(&v) }
        }
    }

    fn make_view(&self, id: u32, given: Option<&WKWebViewConfiguration>) -> Retained<WKWebView> {
        let (private, desktop, zoom) = self.core.borrow().get(id).map(|t| (t.private, t.desktop, t.zoom)).unwrap_or((false, false, 1.0));
        let mtm = self.mtm;
        let v = unsafe {
            let own;
            let cfg = match given {
                Some(c) => c,
                None => {
                    own = WKWebViewConfiguration::new(mtm);
                    let store = if private {
                        self.private_store.borrow_mut().get_or_insert_with(|| WKWebsiteDataStore::nonPersistentDataStore(mtm)).clone()
                    } else { WKWebsiteDataStore::defaultDataStore(mtm) };
                    own.setWebsiteDataStore(&store);
                    own.setApplicationNameForUserAgent(Some(&ns(&ua_suffix(mtm))));
                    own.preferences().setElementFullscreenEnabled(true);
                    let _: () = msg_send![&own, setAllowsInlineMediaPlayback: true];
                    &own
                }
            };
            let v = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), self.root.bounds(), cfg);
            v.setNavigationDelegate(Some(ProtocolObject::from_ref(&*self.delegate)));
            v.setUIDelegate(Some(ProtocolObject::from_ref(&*self.delegate)));
            v.setAllowsBackForwardNavigationGestures(true);
            let _: () = msg_send![&v, setFindInteractionEnabled: true];
            if desktop { v.setCustomUserAgent(Some(&ns(UA_DESKTOP))) }
            if zoom != 1.0 { v.setPageZoom(zoom) }
            let sv: Retained<UIScrollView> = msg_send![&v, scrollView];
            sv.setContentInsetAdjustmentBehavior(UIScrollViewContentInsetAdjustmentBehavior::Never);
            let rc = UIRefreshControl::new(mtm);
            rc.addTarget_action_forControlEvents(Some(&self.delegate), sel!(pulled:), UIControlEvents::ValueChanged);
            sv.setRefreshControl(Some(&rc));
            v
        };
        v.setHidden(true);
        self.root.insertSubview_atIndex(&v, 0);
        self.views.borrow_mut().insert(id, v.clone());
        v
    }
    fn drop_view(&self, id: u32) {
        let v = self.views.borrow_mut().remove(&id);
        if let Some(v) = v {
            unsafe { v.stopLoading(); v.setNavigationDelegate(None); v.setUIDelegate(None) }
            v.removeFromSuperview();
        }
    }
    fn load(&self, id: u32, url: &str) {
        let have = self.views.borrow().get(&id).cloned();
        let v = have.unwrap_or_else(|| self.make_view(id, None));
        match nsurl(url) {
            Some(u) => unsafe { v.loadRequest(&NSURLRequest::requestWithURL(&u)); },
            None => self.fail(id, "bad", "", Some(url)),
        }
    }
    fn apply(&self, fx: Vec<Effect>) {
        for f in fx {
            match f {
                Effect::Load(id, url) => self.load(id, &url),
                Effect::Activate(id) => {
                    let missing = !self.views.borrow().contains_key(&id);
                    let url = self.core.borrow().get(id).filter(|t| !t.url.is_empty() && t.error.is_none()).map(|t| t.url.clone());
                    if let (true, Some(u)) = (missing, url) { self.load(id, &u) }
                }
                Effect::Close(id) => { self.drop_view(id); self.crashes.borrow_mut().remove(&id); }
                Effect::PrivateEnded => { *self.private_store.borrow_mut() = None; }
                Effect::Reload(id) => {
                    let v = self.views.borrow().get(&id).cloned();
                    if let Some(v) = v { unsafe { v.reload(); } }
                }
                Effect::Stop(id) => { let v = self.views.borrow().get(&id).cloned(); if let Some(v) = v { unsafe { v.stopLoading() } } }
                Effect::Back(id) => {
                    let Some(v) = self.views.borrow().get(&id).cloned() else { continue };
                    // hata ekranındayken geri, altta duran son sayfaya döner
                    let had = { let mut c = self.core.borrow_mut(); c.tab(id).is_some_and(|t| t.error.take().is_some()) };
                    if had {
                        let u = unsafe { v.backForwardList().currentItem().map(|i| i.URL()) }.and_then(|u| u.absoluteString());
                        if let Some(t) = self.core.borrow_mut().tab(id) { t.url = u.map(|s| s.to_string()).unwrap_or_default() }
                    } else { unsafe { v.goBack(); } }
                }
                Effect::Forward(id) => { let v = self.views.borrow().get(&id).cloned(); if let Some(v) = v { unsafe { v.goForward(); } } }
            }
        }
        self.push();
    }
    fn fail(&self, id: u32, kind: &str, detail: &str, url: Option<&str>) {
        if let Some(t) = self.core.borrow_mut().tab(id) {
            if let Some(u) = url { t.url = u.into() }
            t.loading = false;
            t.error = Some(json!({"kind": kind, "detail": detail}));
        }
        self.push();
    }

    fn poll(&self) {
        let views: Vec<_> = self.views.borrow().iter().map(|(i, v)| (*i, v.clone())).collect();
        let mut changed = false;
        for (id, v) in views {
            let (title, url, back, fwd, prog, loading) = unsafe {
                (v.title().map(|t| t.to_string()).unwrap_or_default(), url_of(&v), v.canGoBack(), v.canGoForward(), v.estimatedProgress(), v.isLoading())
            };
            let mut c = self.core.borrow_mut();
            let Some(t) = c.tab(id) else { continue };
            if t.error.is_some() { if t.loading { t.loading = false; changed = true } continue }
            if (t.back, t.forward, t.loading) != (back, fwd, loading) || (loading && (t.progress - prog).abs() > 0.01) {
                t.back = back; t.forward = fwd; t.loading = loading; t.progress = prog;
                changed = true;
            }
            if loading { continue }
            // tek sayfalık uygulamalar (YouTube gibi) adresi sayfa yüklemeden değiştirir
            if let Some(u) = url.filter(|u| *u != t.url && !u.is_empty()) { c.committed(id, &u, now()); changed = true }
            let t = c.tab(id).unwrap();
            if !title.is_empty() && t.title != title {
                let icon = t.icon.clone();
                c.finished(id, &title, icon.as_deref());
                changed = true;
            }
        }
        if changed { self.push() }
        self.poll_downloads();
    }

    // ---- indirmeler
    fn poll_downloads(&self) {
        let mut list = vec![];
        for d in self.downloads.borrow_mut().iter_mut().filter(|d| d.row != 0) {
            let p: Retained<NSProgress> = unsafe { msg_send![&d.item, progress] };
            let (done, total) = (p.completedUnitCount(), p.totalUnitCount());
            let dt = d.seen.elapsed().as_secs_f64();
            if dt >= 0.9 {
                d.speed = ((done - d.bytes).max(0) as f64) / dt;
                d.bytes = done;
                d.seen = Instant::now();
            }
            list.push(json!({"id": d.row, "done": done, "total": total.max(0), "speed": d.speed}));
        }
        if !list.is_empty() { self.js(&format!("INHO.progress({})", json!(list))) }
    }
    fn track(&self, d: &WKDownload, private: bool) {
        unsafe { d.setDelegate(Some(ProtocolObject::from_ref(&*self.delegate))) }
        self.downloads.borrow_mut().push(Download { row: 0, item: objc2::Message::retain(d), path: String::new(), name: String::new(), private, bytes: 0, seen: Instant::now(), speed: 0.0 });
    }
    fn end_download(&self, d: &WKDownload, status: &str) {
        let pos = self.downloads.borrow().iter().position(|x| std::ptr::eq(&*x.item, d));
        let Some(p) = pos else { return };
        let x = self.downloads.borrow_mut().remove(p);
        if x.row == 0 { if status == "failed" { self.toast("İndirme başlatılamadı.") } return }
        let size = std::fs::metadata(&x.path).map(|m| m.len() as i64).unwrap_or(x.bytes);
        let _ = self.core.borrow().store.download_update(x.row, size, if status == "done" { size } else { 0 }, status);
        if status == "failed" { let _ = std::fs::remove_file(&x.path); }
        self.toast(&if status == "done" { format!("{} indirildi", x.name) } else { format!("{} indirilemedi", x.name) });
        self.js("INHO.downloads()");
    }
    fn pause_download(&self, row: i64, keep: bool) {
        let pos = self.downloads.borrow().iter().position(|x| x.row == row);
        let Some(p) = pos else {
            if !keep { self.paused.borrow_mut().remove(&row); self.set_download(row, "canceled") }
            return;
        };
        let x = self.downloads.borrow_mut().remove(p);
        let (path, name, private, bytes) = (x.path.clone(), x.name.clone(), x.private, x.bytes);
        let block = RcBlock::new(move |data: *mut NSData| {
            let Some(a) = app() else { return };
            let data = unsafe { Retained::retain(data) };
            let st = match data {
                Some(d) if keep => { a.paused.borrow_mut().insert(row, (d, path.clone(), name.clone(), private)); "paused" }
                _ => { let _ = std::fs::remove_file(&path); if keep { a.toast("Bu sunucu devam ettirmeyi desteklemiyor.") } if keep { "failed" } else { "canceled" } }
            };
            let _ = a.core.borrow().store.download_update(row, bytes, 0, st);
            a.js("INHO.downloads()");
        });
        unsafe { x.item.setDelegate(None); x.item.cancel(Some(&block)) }
    }
    fn set_download(&self, row: i64, st: &str) {
        let _ = self.core.borrow().store.download_update(row, 0, 0, st);
        self.js("INHO.downloads()");
    }
    fn resume_download(&self, row: i64) {
        let Some((data, path, name, private)) = self.paused.borrow_mut().remove(&row) else { return };
        let block = RcBlock::new(move |d: NonNull<WKDownload>| {
            let Some(a) = app() else { return };
            let d = unsafe { d.as_ref() };
            a.track(d, private);
            if let Some(x) = a.downloads.borrow_mut().last_mut() { x.row = row; x.path = path.clone(); x.name = name.clone() }
            a.set_download(row, "active");
        });
        let v = self.active_view().unwrap_or_else(|| self.chrome.clone());
        unsafe { v.resumeDownloadFromResumeData_completionHandler(&data, &block) }
    }

    // ---- iPhone pencereleri
    fn share(&self, item: &AnyObject) {
        let items = NSArray::from_slice(&[item]);
        let vc = unsafe { UIActivityViewController::initWithActivityItems_applicationActivities(UIActivityViewController::alloc(self.mtm), &items, None) };
        self.present(&vc);
    }
    fn share_file(&self, path: &str) {
        if std::path::Path::new(path).exists() { self.share(&NSURL::fileURLWithPath(&ns(path))) } else { self.toast("Dosya bulunamadı.") }
    }
    fn present(&self, vc: &UIViewController) {
        if self.vc.presentedViewController().is_none() { self.vc.presentViewController_animated_completion(vc, true, None) }
    }
    /// `cb` tam olarak bir kez çağrılır: iptalde None, onayda yazılan metin.
    fn ask(&self, title: &str, msg: &str, input: Option<&str>, ok: &str, cancel: bool, cb: impl Fn(Option<String>) + 'static) {
        if self.vc.presentedViewController().is_some() { return cb(None) }
        let a = UIAlertController::alertControllerWithTitle_message_preferredStyle(Some(&ns(title)), Some(&ns(msg)), UIAlertControllerStyle::Alert, self.mtm);
        if let Some(d) = input {
            let d = ns(d);
            a.addTextFieldWithConfigurationHandler(Some(&RcBlock::new(move |f: NonNull<UITextField>| unsafe { f.as_ref() }.setText(Some(&d)))));
        }
        let cb = Rc::new(cb);
        if cancel {
            let c = cb.clone();
            a.addAction(&UIAlertAction::actionWithTitle_style_handler(Some(&ns("Vazgeç")), UIAlertActionStyle::Cancel, Some(&RcBlock::new(move |_: NonNull<UIAlertAction>| c(None))), self.mtm));
        }
        let field = a.textFields().and_then(|f| f.firstObject());
        a.addAction(&UIAlertAction::actionWithTitle_style_handler(Some(&ns(ok)), UIAlertActionStyle::Default, Some(&RcBlock::new(move |_: NonNull<UIAlertAction>| {
            cb(Some(field.as_ref().and_then(|f| f.text()).map(|t| t.to_string()).unwrap_or_default()))
        })), self.mtm));
        self.present(&a);
    }
    fn open_external(&self, url: &str) {
        if let Some(u) = nsurl(url) { unsafe { UIApplication::sharedApplication(self.mtm).openURL_options_completionHandler(&u, &NSDictionary::new(), None) } }
    }

    fn command(&self, n: i64, cmd: &str, a: &Value) {
        let str = |k: &str| a[k].as_str().unwrap_or("").to_string();
        let row = a["id"].as_i64().unwrap_or(0);
        let ok = Ok(Value::Null);
        let r = match cmd {
            "layout" => {
                self.insets.set((a["top"].as_f64().unwrap_or(0.0), a["bottom"].as_f64().unwrap_or(0.0)));
                self.overlay.set(a["overlay"] == true);
                if a["overlay"] == true { if let Some(v) = self.active_view() { v.endEditing(true); } }
                self.arrange();
                ok
            }
            "state" => {
                self.last_state.borrow_mut().clear();
                self.push();
                if self.db_failed { self.toast("Kayıtlar açılamadı. Bu oturumdaki değişiklikler saklanmayacak.") }
                ok
            }
            "snapshot" => { self.snapshot(); ok }
            "share" => { if let Some(u) = self.active_view().and_then(|v| unsafe { v.URL() }) { self.share(&u) } ok }
            "copy" => { unsafe { UIPasteboard::generalPasteboard().setString(Some(&ns(&str("text")))) } ok }
            "print" => {
                if let Some(v) = self.active_view() {
                    let p = UIPrintInteractionController::sharedPrintController(self.mtm);
                    p.setPrintFormatter(Some(&v.viewPrintFormatter()));
                    unsafe { p.presentAnimated_completionHandler(true, std::ptr::null_mut()); }
                }
                ok
            }
            "find" => {
                if let Some(v) = self.active_view() {
                    let f: Option<Retained<AnyObject>> = unsafe { msg_send![&v, findInteraction] };
                    if let Some(f) = f { let _: () = unsafe { msg_send![&f, presentFindNavigatorShowingReplace: false] }; }
                }
                ok
            }
            "zoom" => {
                let z = a["value"].as_f64().unwrap_or(1.0).clamp(0.5, 3.0);
                let id = self.core.borrow().active;
                if let Some(t) = self.core.borrow_mut().tab(id) { t.zoom = z }
                if let Some(v) = self.active_view() { unsafe { v.setPageZoom(z) } }
                self.push();
                ok
            }
            "desktop" => {
                let id = self.core.borrow().active;
                let d = { let mut c = self.core.borrow_mut(); c.tab(id).map(|t| { t.desktop = !t.desktop; t.desktop }).unwrap_or(false) };
                let ua = d.then(|| ns(UA_DESKTOP));
                if let Some(v) = self.active_view() {
                    unsafe { v.setCustomUserAgent(ua.as_deref()); v.reload(); }
                }
                self.push();
                ok
            }
            "dlPause" => { self.pause_download(row, true); ok }
            "dlCancel" => { self.pause_download(row, false); ok }
            "dlResume" => { self.resume_download(row); ok }
            "dlOpen" => { let p = self.core.borrow().store.download_path(row); if let Some(p) = p { self.share_file(&p) } ok }
            "dlRemove" => {
                let p = self.core.borrow().store.download_path(row);
                if let (true, Some(p)) = (a["file"] == true, p) { let _ = std::fs::remove_file(p); }
                self.core.borrow().store.download_delete(row).map(|_| Value::Null).map_err(|_| "Silinemedi.".to_string())
            }
            "bmShare" => {
                let html = self.core.borrow().store.export();
                let path = format!("{}INHO yer imleri.html", NSTemporaryDirectory());
                match html.ok().and_then(|h| std::fs::write(&path, h).ok()) { Some(_) => { self.share_file(&path); ok } None => Err("Dosya oluşturulamadı.".into()) }
            }
            "clearData" => { self.clear_data(n, &str("what")); return }
            "siteList" => { self.sites(n, None); return }
            "siteDelete" => { self.sites(n, Some(str("name"))); return }
            "iosSettings" => { self.open_external("app-settings:"); ok }
            "about" => Ok(json!({"version": env!("CARGO_PKG_VERSION"), "ios": UIDevice::currentDevice(self.mtm).systemVersion().to_string()})),
            _ => {
                let mut fx = vec![];
                let r = self.core.borrow_mut().dispatch(cmd, a, now(), &mut fx);
                self.apply(fx);
                r
            }
        };
        self.reply(n, r);
    }

    fn snapshot(&self) {
        let Some(v) = self.active_view() else { return };
        let id = self.core.borrow().active;
        unsafe {
            let c = WKSnapshotConfiguration::new(self.mtm);
            c.setSnapshotWidth(Some(&NSNumber::new_f64(200.0)));
            v.takeSnapshotWithConfiguration_completionHandler(Some(&c), &RcBlock::new(move |img: *mut UIImage, _e: *mut NSError| {
                let (Some(a), Some(img)) = (app(), img.as_ref()) else { return };
                if let Some(d) = UIImageJPEGRepresentation(img, 0.6) {
                    let b = d.base64EncodedStringWithOptions(NSDataBase64EncodingOptions(0));
                    a.js(&format!("INHO.thumb({id},{})", json!(format!("data:image/jpeg;base64,{b}"))));
                }
            }));
        }
    }

    fn clear_data(&self, n: i64, what: &str) {
        unsafe {
            let types = match what {
                "cookies" => NSSet::from_retained_slice(&[ns("WKWebsiteDataTypeCookies")]),
                "cache" => NSSet::from_retained_slice(&[ns("WKWebsiteDataTypeDiskCache"), ns("WKWebsiteDataTypeMemoryCache"), ns("WKWebsiteDataTypeFetchCache")]),
                _ => WKWebsiteDataStore::allWebsiteDataTypes(self.mtm),
            };
            WKWebsiteDataStore::defaultDataStore(self.mtm).removeDataOfTypes_modifiedSince_completionHandler(
                &types, &NSDate::dateWithTimeIntervalSince1970(0.0),
                &RcBlock::new(move || { if let Some(a) = app() { a.reply(n, Ok(Value::Null)) } }));
        }
    }
    fn sites(&self, n: i64, delete: Option<String>) {
        unsafe {
            let store = WKWebsiteDataStore::defaultDataStore(self.mtm);
            let types = WKWebsiteDataStore::allWebsiteDataTypes(self.mtm);
            let (s2, t2) = (store.clone(), types.clone());
            store.fetchDataRecordsOfTypes_completionHandler(&types, &RcBlock::new(move |r: NonNull<NSArray<WKWebsiteDataRecord>>| {
                let all = r.as_ref().to_vec();
                match &delete {
                    None => {
                        let mut names: Vec<String> = all.iter().map(|x| x.displayName().to_string()).collect();
                        names.sort();
                        if let Some(a) = app() { a.reply(n, Ok(json!(names))) }
                    }
                    Some(d) => {
                        let hit: Vec<_> = all.into_iter().filter(|x| x.displayName().to_string() == *d).collect();
                        s2.removeDataOfTypes_forDataRecords_completionHandler(&t2, &NSArray::from_retained_slice(&hit),
                            &RcBlock::new(move || { if let Some(a) = app() { a.reply(n, Ok(Value::Null)) } }));
                    }
                }
            }));
        }
    }
    fn is_active(&self, v: &WKWebView) -> bool { self.id_of(v) == Some(self.core.borrow().active) }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "InhoDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    impl Delegate {
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Option<Retained<Self>> {
            let this = this.set_ivars(());
            unsafe { msg_send![super(this), init] }
        }
        #[unsafe(method(tick:))]
        fn tick(&self, _t: &NSTimer) { if let Some(a) = app() { a.poll() } }
        #[cfg(debug_assertions)]
        #[unsafe(method(scenario:))]
        fn scenario(&self, _t: &NSTimer) { if let (Some(a), Ok(js)) = (app(), std::env::var("INHO_JS")) { a.js(&js) } }
        #[unsafe(method(pulled:))]
        fn pulled(&self, c: &UIRefreshControl) {
            c.endRefreshing();
            if let Some(v) = app().and_then(|a| a.active_view()) { unsafe { v.reload(); } }
        }
        // Bağlantıya veya görsele basılı tutunca açılan menü
        #[unsafe(method(webView:contextMenuConfigurationForElement:completionHandler:))]
        fn context_menu(&self, _v: &WKWebView, el: &AnyObject, done: &DynBlock<dyn Fn(*mut UIContextMenuConfiguration)>) {
            let link: Option<Retained<NSURL>> = unsafe { msg_send![el, linkURL] };
            let link = link.and_then(|u| u.absoluteString()).map(|s| s.to_string());
            let mtm = self.mtm();
            let provider = RcBlock::new(move |suggested: NonNull<NSArray<UIMenuElement>>| -> *mut UIMenu {
                let mut items: Vec<Retained<UIMenuElement>> = vec![];
                if let Some(u) = &link {
                    for (title, kind) in [("Yeni sekmede aç", 0), ("Arka planda aç", 1), ("Gizli sekmede aç", 2), ("Bağlantıyı kopyala", 3)] {
                        let u = u.clone();
                        let h = RcBlock::new(move |_: NonNull<UIAction>| {
                            let Some(a) = app() else { return };
                            if kind == 3 { return unsafe { UIPasteboard::generalPasteboard().setString(Some(&ns(&u))) } }
                            let mut fx = vec![];
                            {
                                let mut c = a.core.borrow_mut();
                                let private = kind == 2 || c.get(c.active).is_some_and(|t| t.private);
                                c.open(&u, private, kind == 1, &mut fx);
                                c.save_session();
                            }
                            a.apply(fx);
                            if kind == 1 { a.toast("Sekme arka planda açıldı") }
                        });
                        let act = unsafe { UIAction::actionWithTitle_image_identifier_handler(&ns(title), None, None, RcBlock::as_ptr(&h), mtm) };
                        items.push(Retained::into_super(act));
                    }
                }
                // Görseli kaydet, kopyala, paylaş gibi işlemleri iOS sağlar
                for e in unsafe { suggested.as_ref() }.to_vec() {
                    let id = e.downcast_ref::<UIAction>().map(|x| x.identifier().to_string()).unwrap_or_default();
                    if link.is_none() || id.contains("Image") || id.contains("Share") { items.push(e) }
                }
                Retained::autorelease_ptr(UIMenu::menuWithTitle_children(&ns(""), &NSArray::from_retained_slice(&items), mtm))
            });
            let c = unsafe { UIContextMenuConfiguration::configurationWithIdentifier_previewProvider_actionProvider(None, std::ptr::null_mut(), RcBlock::as_ptr(&provider), mtm) };
            done.call((Retained::as_ptr(&c) as *mut _,));
        }
    }

    unsafe impl WKScriptMessageHandler for Delegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn message(&self, _c: &WKUserContentController, m: &WKScriptMessage) {
            let body = unsafe { m.body() };
            let (Some(a), Some(s)) = (app(), body.downcast_ref::<NSString>()) else { return };
            let v: Value = serde_json::from_str(&s.to_string()).unwrap_or_default();
            a.command(v["n"].as_i64().unwrap_or(0), v["cmd"].as_str().unwrap_or(""), &v["args"]);
        }
    }

    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:preferences:decisionHandler:))]
        fn policy(&self, v: &WKWebView, act: &WKNavigationAction, prefs: &WKWebpagePreferences, done: &DynBlock<dyn Fn(WKNavigationActionPolicy, NonNull<WKWebpagePreferences>)>) {
            let p = NonNull::from(prefs);
            let Some(a) = app() else { return done.call((WKNavigationActionPolicy::Cancel, p)) };
            let url = unsafe { act.request() }.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
            let sch = scheme(&url).to_ascii_lowercase();
            if std::ptr::eq(v, &*a.chrome) {
                // arayüz hiçbir zaman başka bir sayfaya gidemez
                return done.call((if sch == "about" { WKNavigationActionPolicy::Allow } else { WKNavigationActionPolicy::Cancel }, p));
            }
            let id = a.id_of(v);
            if id.and_then(|i| a.core.borrow().get(i).map(|t| t.desktop)).unwrap_or(false) { unsafe { prefs.setPreferredContentMode(WKContentMode::Desktop) } }
            if matches!(sch.as_str(), "http" | "https" | "about" | "blob" | "data") {
                let main = unsafe { act.targetFrame() }.is_some_and(|f| unsafe { f.isMainFrame() });
                if let (true, Some(i)) = (main, id) { if let Some(t) = a.core.borrow_mut().tab(i) { t.error = None } }
                let pol = if unsafe { act.shouldPerformDownload() } { WKNavigationActionPolicy::Download } else { WKNavigationActionPolicy::Allow };
                return done.call((pol, p));
            }
            done.call((WKNavigationActionPolicy::Cancel, p));
            if a.is_active(v) && !matches!(sch.as_str(), "javascript" | "file" | "app-settings" | "") {
                let u = url.clone();
                a.ask("Başka bir uygulama açılsın mı?", &format!("Bu site \"{sch}\" bağlantısıyla başka bir uygulama açmak istiyor."), None, "Aç", true,
                    move |r| if r.is_some() { if let Some(a) = app() { a.open_external(&u) } });
            }
        }
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn response(&self, _v: &WKWebView, r: &WKNavigationResponse, done: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            let resp = unsafe { r.response() };
            let attach = resp.downcast_ref::<NSHTTPURLResponse>().and_then(|h| h.valueForHTTPHeaderField(&ns("Content-Disposition")))
                .is_some_and(|d| d.to_string().trim_start().to_ascii_lowercase().starts_with("attachment"));
            let show = unsafe { r.canShowMIMEType() } && !(attach && unsafe { r.isForMainFrame() });
            done.call((if show { WKNavigationResponsePolicy::Allow } else { WKNavigationResponsePolicy::Download },));
        }
        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn dl_action(&self, v: &WKWebView, _a: &WKNavigationAction, d: &WKDownload) { became(v, d) }
        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn dl_response(&self, v: &WKWebView, _r: &WKNavigationResponse, d: &WKDownload) { became(v, d) }
        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, v: &WKWebView, _n: Option<&WKNavigation>) {
            let Some(a) = app() else { return };
            if let (Some(id), Some(u)) = (a.id_of(v), url_of(v)) { a.core.borrow_mut().committed(id, &u, now()); a.push() }
        }
        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, v: &WKWebView, _n: Option<&WKNavigation>) {
            let Some(a) = app() else { return };
            let Some(id) = a.id_of(v) else { return };
            let title = unsafe { v.title() }.map(|t| t.to_string()).unwrap_or_default();
            unsafe {
                v.evaluateJavaScript_completionHandler(&ns(ICON_JS), Some(&RcBlock::new(move |r: *mut AnyObject, _e: *mut NSError| {
                    let icon = r.as_ref().and_then(|r| r.downcast_ref::<NSString>()).map(|s| s.to_string()).filter(|s| s.starts_with("https://") && s.len() < 2000);
                    if let Some(a) = app() { a.core.borrow_mut().finished(id, &title, icon.as_deref()); a.push() }
                })))
            }
        }
        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed_early(&self, v: &WKWebView, _n: Option<&WKNavigation>, e: &NSError) { failed(v, e) }
        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed_late(&self, v: &WKWebView, _n: Option<&WKNavigation>, e: &NSError) { if e.code() != -999 { eprintln!("inho: yükleme yarıda kaldı ({})", e.code()) } let _ = v; }
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn crashed(&self, v: &WKWebView) {
            let Some(a) = app() else { return };
            if std::ptr::eq(v, &*a.chrome) { return a.load_chrome() }
            let Some(id) = a.id_of(v) else { return };
            // arka plandaki sekme, seçildiğinde yeniden yüklenir
            if !a.is_active(v) { return a.drop_view(id) }
            let again = a.crashes.borrow_mut().insert(id, Instant::now()).is_some_and(|t| t.elapsed().as_secs() < 15);
            if again { a.fail(id, "crash", "", None) } else { unsafe { v.reload(); } }
        }
    }

    unsafe impl WKDownloadDelegate for Delegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn destination(&self, d: &WKDownload, r: &NSURLResponse, name: &NSString, done: &DynBlock<dyn Fn(*mut NSURL)>) {
            let Some(a) = app() else { return done.call((std::ptr::null_mut(),)) };
            let name = safe_name(&name.to_string(), |n| std::path::Path::new(&docs()).join(n).exists());
            let path = format!("{}/{name}", docs());
            {
                let mut l = a.downloads.borrow_mut();
                let Some(x) = l.iter_mut().find(|x| std::ptr::eq(&*x.item, d)) else { return done.call((std::ptr::null_mut(),)) };
                let url = if x.private { String::new() } else { r.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default() };
                if x.row == 0 { x.row = a.core.borrow().store.download_add(&name, &url, &path, now()).unwrap_or(-now()) }
                x.path = path.clone();
                x.name = name.clone();
            }
            let u = NSURL::fileURLWithPath(&ns(&path));
            done.call((Retained::as_ptr(&u) as *mut _,));
            a.toast(&format!("{name} indiriliyor"));
            a.js("INHO.downloads()");
        }
        #[unsafe(method(downloadDidFinish:))]
        fn dl_done(&self, d: &WKDownload) { if let Some(a) = app() { a.end_download(d, "done") } }
        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn dl_failed(&self, d: &WKDownload, _e: &NSError, _r: Option<&NSData>) { if let Some(a) = app() { a.end_download(d, "failed") } }
    }

    unsafe impl WKUIDelegate for Delegate {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn popup(&self, v: &WKWebView, cfg: &WKWebViewConfiguration, _a: &WKNavigationAction, _f: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            open_popup(v, cfg)
        }
        #[unsafe(method(webViewDidClose:))]
        fn did_close(&self, v: &WKWebView) {
            let Some(a) = app() else { return };
            if let Some(id) = a.id_of(v) { let mut fx = vec![]; a.core.borrow_mut().close(id, now(), &mut fx); a.apply(fx) }
        }
        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(&self, v: &WKWebView, m: &NSString, _f: &WKFrameInfo, done: &DynBlock<dyn Fn()>) {
            let d = done.copy();
            dialog(v, m, None, false, move |_| d.call(()));
        }
        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(&self, v: &WKWebView, m: &NSString, _f: &WKFrameInfo, done: &DynBlock<dyn Fn(Bool)>) {
            let d = done.copy();
            dialog(v, m, None, true, move |r| d.call((Bool::new(r.is_some()),)));
        }
        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(&self, v: &WKWebView, m: &NSString, def: Option<&NSString>, _f: &WKFrameInfo, done: &DynBlock<dyn Fn(*mut NSString)>) {
            let d = done.copy();
            let def = def.map(|s| s.to_string()).unwrap_or_default();
            dialog(v, m, Some(&def), true, move |r| match r {
                Some(t) => { let t = ns(&t); d.call((Retained::as_ptr(&t) as *mut _,)) }
                None => d.call((std::ptr::null_mut(),)),
            });
        }
    }
);

fn open_popup(v: &WKWebView, cfg: &WKWebViewConfiguration) -> Option<Retained<WKWebView>> {
    let a = app()?;
    let from = a.id_of(v)?;
    let id = {
        let mut c = a.core.borrow_mut();
        let private = c.get(from)?.private;
        let id = c.add("about:blank", private, Some(from));
        c.active = id;
        id
    };
    let n = a.make_view(id, Some(cfg));
    a.push();
    Some(n)
}
fn dialog(v: &WKWebView, m: &NSString, input: Option<&str>, cancel: bool, cb: impl Fn(Option<String>) + 'static) {
    match app() {
        Some(a) if a.is_active(v) => {
            let host = url_of(v).map(|u| inho_core::omnibox::host(&u)).unwrap_or_default();
            a.ask(&host, &m.to_string(), input, "Tamam", cancel, cb)
        }
        _ => cb(None),
    }
}
fn became(v: &WKWebView, d: &WKDownload) {
    let Some(a) = app() else { return };
    let id = a.id_of(v);
    let private = id.and_then(|i| a.core.borrow().get(i).map(|t| t.private)).unwrap_or(false);
    a.track(d, private);
    // yalnızca indirme için açılmış boş sekmeyi kapat
    let empty = id.filter(|i| a.core.borrow().get(*i).is_some_and(|t| t.url == "about:blank"));
    if let Some(i) = empty { let mut fx = vec![]; a.core.borrow_mut().close(i, now(), &mut fx); a.apply(fx) }
}
fn failed(v: &WKWebView, e: &NSError) {
    let Some(a) = app() else { return };
    let Some(id) = a.id_of(v) else { return };
    let code = e.code();
    if code == -999 || (e.domain().to_string() == "WebKitErrorDomain" && code == 102) {
        // iptal edildi ya da indirmeye dönüştü: önceki sayfa ekranda kalır
        let cur = unsafe { v.backForwardList().currentItem() }.and_then(|i| unsafe { i.URL() }.absoluteString()).map(|s| s.to_string());
        if unsafe { !v.isLoading() } { if let Some(t) = a.core.borrow_mut().tab(id) { t.loading = false; t.url = cur.unwrap_or_default() } }
        return a.push();
    }
    let url = e.userInfo().objectForKey(&ns("NSErrorFailingURLStringKey")).and_then(|o| o.downcast_ref::<NSString>().map(|s| s.to_string()));
    let kind = match code {
        -1009 | -1020 => "offline",
        -1003 | -1006 => "dns",
        -1001 => "timeout",
        -1206..=-1200 => "cert",
        _ => "load",
    };
    a.fail(id, kind, &code.to_string(), url.as_deref());
}
