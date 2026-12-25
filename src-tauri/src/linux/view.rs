//! Sekmelerin Linux tarafi (WebKitGTK): sayfa betikleri ve mesajlari, goruntu alma, gizli sekmeleri dondurma, bellek.
//! WebView nesneleri ana is parcaciginda yasar; komutlar with_webview ya da run_on_main_thread ile oraya gecer.

use super::{PageMsg, TabEvent};
use crate::{passwords, urls, webext, wins, AppState};
use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use tauri::{AppHandle, Manager, Url};
use webkit2gtk::*;
use webkit2gtk::SettingsExt as _;
use javascriptcore::ValueExt;

/// Frost'un betikleri bu JavaScript dunyasinda calisir: ayni sayfayi gorur ama site bu dunyayi goremez,
/// Frost'a mesaj yollayamaz ve betiklerin kullandigi islevleri degistiremez.
pub const WORLD: &str = "frost";
/// WebKitGTK'nin mesaj kapisi (betikler WebView2'ninkine gore yazildi)
const WIN_POST: &str = "window.chrome.webview.postMessage(";
const GTK_POST: &str = "window.webkit.messageHandlers.frost.postMessage(";

thread_local! {
    static VIEWS: RefCell<HashMap<String, WebView>> = RefCell::new(HashMap::new());
    /// Pencerelerdeki son kullanici hareketi (ekran suresi icin)
    static LAST_INPUT: Cell<i64> = const { Cell::new(0) };
}

/// Sayfa islemine yuklenen eklentinin klasoru (linux/frostweb.c)
pub fn extension_dir() -> PathBuf {
    let dev = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/gen/linux/web"));
    if cfg!(debug_assertions) && dev.is_dir() { return dev; }
    // /usr/bin/frost-browser -> /usr/lib/frost-browser/web
    std::env::current_exe().ok().and_then(|p| Some(p.parent()?.parent()?.join("lib/frost-browser/web")))
        .unwrap_or_else(|| "/usr/lib/frost-browser/web".into())
}

/// Sitenin kendi dunyasinda duran tek betik: window.open.
/// WebKitGTK acilan pencerenin istenen boyutunu bildirmez. Boyutu verilmis pencere (Google ile giris gibi) once bos acilir;
/// Rust bos pencereyi gercek pencere yapar, adres sonra yazilir ve window.opener bagi korunur.
pub fn window_open_script() -> String {
    let block = crate::adblock::POPUPS.load(std::sync::atomic::Ordering::Relaxed);
    r#"(() => {
  const open = window.open, block = BLOCK;
  window.open = function (url, name, features) {
    let to = null;
    try { to = url ? String(new URL(url, document.baseURI)) : null; } catch (_) {}
    if (block && navigator.userActivation && !navigator.userActivation.isActive) {
      if (to) document.dispatchEvent(new CustomEvent("frost-popup", { detail: to }));
      return null;
    }
    const f = String(features || "");
    if (to && /^https?:/.test(to) && /\b(width|height)\s*=/i.test(f) && !/\bno(opener|referrer)\b/i.test(f)) {
      const w = open.call(this, "about:blank", name, f);
      if (w) w.location.href = to;
      return w;
    }
    return open.apply(this, arguments);
  };
})();"#.replace("BLOCK", if block { "true" } else { "false" })
}

/// Yalnizca Linux: Ctrl+tik ve orta tik yeni sekme acar (WebView2 bunu kendisi yapar), engellenen pencere haberi
const LINUX_SCRIPT: &str = r#"
(() => {
  const post = (m) => { try { window.webkit.messageHandlers.frost.postMessage(JSON.stringify(m)); } catch (_) {} };
  document.addEventListener("frost-popup", (e) => { if (typeof e.detail === "string") post({ frost: "popup", url: e.detail }); });
  const tab = (e) => {
    if (e.defaultPrevented || !(e.button === 1 || (e.button === 0 && e.ctrlKey))) return;
    const a = e.composedPath().find((x) => x.localName === "a" && x.href);
    if (!a || !/^https?:/.test(a.href)) return;
    e.preventDefault();
    post({ frost: "tab", url: a.href });
  };
  addEventListener("click", tab);
  addEventListener("auxclick", tab);
})();
"#;

pub fn with(wv: &tauri::Webview, f: impl FnOnce(WebView) + Send + 'static) {
    let _ = wv.with_webview(move |pw| f(pw.inner()));
}

/// Ana is parcaciginda: etiketi bilinen sekme
pub fn view(label: &str) -> Option<WebView> { VIEWS.with(|m| m.borrow().get(label).cloned()) }
/// Ana is parcaciginda: bu goruntu hangi sekmenin
pub fn label_of(v: &WebView) -> Option<String> { VIEWS.with(|m| m.borrow().iter().find(|(_, x)| *x == v).map(|(l, _)| l.clone())) }

fn event(app: &AppHandle, label: &str, kind: &'static str) {
    wins::emit_tab(app, label, "tab-event", TabEvent { label: label.into(), kind, url: String::new(), title: String::new() });
}

/// Betigi Frost'un dunyasinda calistirir. Cevap beklenmiyorsa None.
pub fn eval(v: &WebView, js: &str) {
    v.evaluate_javascript(js, Some(WORLD), None, None::<&gio::Cancellable>, |_| {});
}

pub fn setup(wv: &tauri::Webview, app: AppHandle, label: String) {
    with(wv, move |v| {
        VIEWS.with(|m| m.borrow_mut().insert(label.clone(), v.clone()));
        let (l, a) = (label.clone(), app.clone());
        v.connect_destroy(move |v| {
            VIEWS.with(|m| m.borrow_mut().retain(|_, x| x != v));
            webext::gone(&a, &l);
        });
        if let Some(st) = WebViewExt::settings(&v) {
            st.set_enable_media_stream(true);
            st.set_enable_mediasource(true);
            st.set_enable_encrypted_media(true);
            st.set_enable_smooth_scrolling(true);
            st.set_enable_page_cache(true);
            // Acilir pencereleri window_open_script ayirir: tiklamayla acilanlar serbest
            st.set_javascript_can_open_windows_automatically(true);
            st.set_enable_back_forward_navigation_gestures(true);
        }
        // Site window.close() derse wry goruntuyu yok ediyor; Frost sekmeyi kendi yolundan kapatir
        unsafe {
            let id = glib::subclass::SignalId::lookup("close", WebView::static_type());
            if let Some(id) = id {
                glib::gobject_ffi::g_signal_handlers_disconnect_matched(v.as_ptr() as *mut _, glib::gobject_ffi::G_SIGNAL_MATCH_ID,
                    glib::translate::IntoGlib::into_glib(id), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            }
        }
        let (a, l) = (app.clone(), label.clone());
        v.connect_close(move |_| event(&a, &l, "close"));

        let (a, l) = (app.clone(), label.clone());
        v.connect_enter_fullscreen(move |_| { event(&a, &l, "fullscreen-on"); false });
        let (a, l) = (app.clone(), label.clone());
        v.connect_leave_fullscreen(move |_| { event(&a, &l, "fullscreen-off"); false });
        // Frost Split: hangi tarafa tiklandigini arayuz bilsin
        let (a, l) = (app.clone(), label.clone());
        v.connect_focus_in_event(move |_, _| { event(&a, &l, "focus"); glib::Propagation::Proceed });

        if let Some(ucm) = v.user_content_manager() {
            for s in super::page_scripts().into_iter().chain([LINUX_SCRIPT]) {
                ucm.add_script(&UserScript::for_world(&s.replace(WIN_POST, GTK_POST), UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::Start, WORLD, &[], &[]));
            }
            ucm.register_script_message_handler_in_world("frost", WORLD);
            let (a, l, me) = (app.clone(), label.clone(), v.downgrade());
            ucm.connect_script_message_received(Some("frost"), move |_, res| {
                let (Some(v), Some(value)) = (me.upgrade(), res.js_value()) else { return };
                let raw = value.to_str();
                if let Ok(m) = serde_json::from_str(&raw) { on_message(&a, &l, &v, m); }
            });
            webext::add_filter(&ucm);
        }
        // Cizim sirasi kaptaki siraya, fare ise GdkWindow yiginina gore gider: gosterilen sekme yiginda da en uste alinir
        // Menu ya da soru acilinca sayfa gizlenir: klavye arayuze gecer, sayfa geri gelince ona doner
        let had = std::rc::Rc::new(Cell::new(false));
        let h = had.clone();
        v.connect_map(move |v| { raise(v); if h.replace(false) { v.grab_focus(); } });
        let (a, l) = (app.clone(), label.clone());
        v.connect_hide(move |v| {
            let top = v.toplevel().and_then(|t| t.downcast::<gtk::Window>().ok());
            let focus = top.and_then(|t| t.focused_widget());
            if focus.is_some_and(|f| f != *v.upcast_ref::<gtk::Widget>()) { return; }
            had.set(true);
            if let Some(ui) = a.get_webview(&wins::owner(&l)) { let _ = ui.set_focus(); }
        });
        raise(&v);
        edges(&v);
        webext::attach(&v, app, label);
    });
}

fn raise(v: &WebView) { if let Some(w) = v.window() { w.raise(); } }

/// Frost betiklerinden gelen mesaj. Site bu kapiya ulasamaz; yine de yalnizca bilinen turler kabul edilir.
fn on_message(app: &AppHandle, label: &str, view: &WebView, v: serde_json::Value) {
    let kind = v["frost"].as_str().unwrap_or("");
    let link = || v["url"].as_str().and_then(|u| Url::parse(u).ok()).filter(urls::is_tab_safe).map(|u| u.to_string());
    let value = match kind {
        "pwsave" if !super::is_private(app, label) => {
            let origin = view.uri().and_then(|u| passwords::origin_of(&u));
            if let (Some(origin), Some(user), Some(pass)) = (origin, v["user"].as_str(), v["pass"].as_str()) {
                webext::offer_password(app, label, origin, user.to_string(), pass.to_string());
            }
            None
        }
        "cmd" => {
            if let Some(c) = v["c"].as_str().filter(|c| super::COMMANDS.contains(c)) {
                wins::emit_tab(app, label, "page-command", super::PageCommand { label: label.into(), command: c.to_string() });
                if matches!(c, "newtab" | "private" | "address" | "find" | "clipboard" | "history" | "bookmarks" | "downloads") {
                    if let Some(ui) = app.get_webview(&wins::owner(label)) { let _ = ui.set_focus(); }
                }
            }
            None
        }
        "ctx" => {
            if let (Some(id), Some(cmd)) = (v["id"].as_u64(), v["cmd"].as_i64()) { webext::menu_pick(app, label, id, cmd as i32, &v); }
            None
        }
        "tab" => {
            if let Some(url) = link() { wins::emit_tab(app, label, "open-tab", serde_json::json!({ "url": url, "private": super::is_private(app, label), "background": true })); }
            None
        }
        "popup" | "peek" => link(),
        "clip" if !super::is_private(app, label) => v["text"].as_str().filter(|t| t.len() <= 4000).map(str::to_owned),
        _ => None,
    };
    if let Some(value) = value { wins::emit_tab(app, label, "page-msg", PageMsg { label: label.into(), kind: kind.into(), value }); }
}

pub fn go(wv: &tauri::Webview, action: &str) -> Result<(), String> {
    let action = action.to_string();
    with(wv, move |v| match action.as_str() { "back" => v.go_back(), "forward" => v.go_forward(), _ => v.stop_loading() });
    Ok(())
}

/// Kayitli sifre varsa yalnizca ayni sitede (origin) giris formunu doldurur.
/// Anahtar cuzdandan istenirken pencere donmasin diye ayri is parcaciginda.
pub fn fill_password(wv: &tauri::Webview, url: &str) {
    let Some(origin) = passwords::origin_of(url) else { return };
    let wv = wv.clone();
    std::thread::spawn(move || {
        let app = wv.app_handle().clone();
        let has = app.state::<AppState>().db.lock().is_ok_and(|d| passwords::has(d.conn(), &origin));
        if !has || passwords::unlock().is_err() { return; }
        let found = app.state::<AppState>().db.lock().ok().and_then(|d| passwords::lookup(d.conn(), &origin));
        let Some((user, pass)) = found else { return };
        with(&wv, move |v| {
            // Bu arada baska siteye gecilmis olabilir
            if v.uri().and_then(|u| passwords::origin_of(&u)).as_deref() == Some(&origin) { eval(&v, &passwords::fill_script(&user, &pass)); }
        });
    });
}

// ---------------- Pencere: kenardan boyutlandirma, son hareket ----------------

/// Frost'un kendi arayuzu (main, win-*)
pub fn setup_ui(wv: &tauri::Webview) { with(wv, |v| edges(&v)); }

const EDGE: f64 = 5.0;

fn edge_at(w: &gtk::Widget, x: f64, y: f64) -> Option<(gdk::WindowEdge, &'static str)> {
    let top = w.toplevel()?;
    let state = top.window()?.state();
    if state.intersects(gdk::WindowState::MAXIMIZED | gdk::WindowState::FULLSCREEN | gdk::WindowState::TILED) { return None; }
    let (ox, oy) = w.translate_coordinates(&top, 0, 0)?;
    let (x, y) = (x + ox as f64, y + oy as f64);
    let (ww, hh) = (top.allocated_width() as f64, top.allocated_height() as f64);
    let (l, r, t, b) = (x < EDGE, x >= ww - EDGE, y < EDGE, y >= hh - EDGE);
    use gdk::WindowEdge::*;
    Some(match (l, r, t, b) {
        (true, _, true, _) => (NorthWest, "nw-resize"), (_, true, true, _) => (NorthEast, "ne-resize"),
        (true, _, _, true) => (SouthWest, "sw-resize"), (_, true, _, true) => (SouthEast, "se-resize"),
        (true, ..) => (West, "w-resize"), (_, true, ..) => (East, "e-resize"),
        (_, _, true, _) => (North, "n-resize"), (_, _, _, true) => (South, "s-resize"),
        _ => return None,
    })
}

/// Cercevesiz pencere kenarindan tutulup boyutlandirilir. Kenari hem arayuz hem sekmeler kapladigi icin ikisine de baglanir.
fn edges(v: &WebView) {
    let on = Cell::new(false);
    v.connect_motion_notify_event(move |v, e| {
        LAST_INPUT.set(glib::monotonic_time());
        let (x, y) = e.position();
        let hit = if e.state().intersects(gdk::ModifierType::BUTTON1_MASK) { None } else { edge_at(v.upcast_ref(), x, y) };
        if let Some(win) = v.window() {
            match hit {
                Some((_, name)) => { win.set_cursor(gdk::Cursor::from_name(&v.display(), name).as_ref()); on.set(true); return glib::Propagation::Stop; }
                None if on.replace(false) => win.set_cursor(None),
                None => {}
            }
        }
        glib::Propagation::Proceed
    });
    v.connect_button_press_event(|v, e| {
        LAST_INPUT.set(glib::monotonic_time());
        let (x, y) = e.position();
        if e.button() != 1 { return glib::Propagation::Proceed; }
        let Some((edge, _)) = edge_at(v.upcast_ref(), x, y) else { return glib::Propagation::Proceed };
        let Some(top) = v.toplevel().and_then(|t| t.downcast::<gtk::Window>().ok()) else { return glib::Propagation::Proceed };
        let (rx, ry) = e.root();
        top.begin_resize_drag(edge, 1, rx as i32, ry as i32, e.time());
        glib::Propagation::Stop
    });
    v.connect_key_press_event(|_, _| { LAST_INPUT.set(glib::monotonic_time()); glib::Propagation::Proceed });
    v.connect_scroll_event(|_, _| { LAST_INPUT.set(glib::monotonic_time()); glib::Propagation::Proceed });
}

fn on_main<T: Send + 'static>(app: &AppHandle, wait: u64, f: impl FnOnce(&AppHandle) -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    let a = app.clone();
    app.run_on_main_thread(move || { let _ = tx.send(f(&a)); }).ok()?;
    rx.recv_timeout(std::time::Duration::from_millis(wait)).ok()
}

/// Imlecin altindaki Frost penceresi. Wayland baska pencerelerin yerini soylemez; ama dugme birakilinca
/// imlecin girdigi pencereyi bildirir, bu yuzden kisa bir sure beklenip o sorulur.
pub fn window_at_pointer(app: &AppHandle) -> Option<(String, tauri::Window)> {
    std::thread::sleep(std::time::Duration::from_millis(90));
    on_main(app, 500, |app| {
        let (win, ..) = gdk::Display::default()?.default_seat()?.pointer()?.window_at_position();
        let top = win?.toplevel();
        wins::all(app).into_iter().find(|(_, w)| w.gtk_window().ok().and_then(|g| g.window()).is_some_and(|g| g == top))
    }).flatten()
}

/// Onde Frost var ve kullanici bilgisayar basinda (ekran suresi icin). Ana is parcaciginda cagrilir.
pub fn in_use(app: &AppHandle, ui: &str, playing: bool) -> bool {
    let Some(w) = app.get_window(ui) else { return false };
    if !w.is_focused().unwrap_or(false) { return false; }
    let (tx, rx) = std::sync::mpsc::channel();
    let read = move || { let _ = tx.send(LAST_INPUT.get()); };
    if glib::MainContext::default().is_owner() { read() } else { let _ = app.run_on_main_thread(read); }
    let last = rx.recv_timeout(std::time::Duration::from_millis(300)).unwrap_or(0);
    playing || glib::monotonic_time() - last < 120_000_000
}

// ---------------- Goruntu ----------------

fn encode(s: &cairo::Surface, format: &str) -> Option<Vec<u8>> {
    let s = cairo::ImageSurface::try_from(s.clone()).ok()?;
    let pix = gdk::pixbuf_get_from_surface(&s, 0, 0, s.width(), s.height())?;
    let opts: &[(&str, &str)] = if format == "jpeg" { &[("quality", "88")] } else { &[] };
    pix.save_to_bufferv(format, opts).ok()
}

fn snapshot(wv: &tauri::Webview, format: &'static str, then: impl FnOnce(Option<Vec<u8>>) + Send + 'static) {
    let label = wv.label().to_string();
    with(wv, move |v| {
        thaw(&label);
        v.snapshot(SnapshotRegion::Visible, SnapshotOptions::NONE, None::<&gio::Cancellable>, move |r| then(r.ok().and_then(|s| encode(&s, format))));
    });
}

/// Frost Capture: sekmenin gorunen kismini PNG olarak kaydeder
pub fn capture(wv: &tauri::Webview, app: AppHandle, path: PathBuf) {
    let label = wv.label().to_string();
    snapshot(wv, "png", move |img| {
        let ok = img.is_some_and(|b| std::fs::write(&path, b).is_ok());
        wins::emit_tab(&app, &label, "capture-done", serde_json::json!({ "ok": ok, "path": path.display().to_string() }));
    });
}

/// Panel acikken sayfanin yerine konan goruntu (yalnizca bellekte)
pub fn snapshot_jpeg(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<Option<Vec<u8>>>) {
    snapshot(wv, "jpeg", move |img| { let _ = tx.send(img); });
}

/// Sayfa cevap veremezken (confirm gibi sorular) goruntu, pencerenin son cizdigi kareden alinir: sayfaya hic sorulmaz
pub fn snapshot_screen(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<Option<Vec<u8>>>) {
    with(wv, move |v| {
        let shot = || {
            let (w, h, k) = (v.allocated_width(), v.allocated_height(), v.scale_factor());
            if w < 8 || h < 8 { return None; }
            let s = cairo::ImageSurface::create(cairo::Format::Rgb24, w * k, h * k).ok()?;
            s.set_device_scale(k as f64, k as f64);
            v.draw(&cairo::Context::new(&s).ok()?);
            s.set_device_scale(1.0, 1.0);
            encode(&s, "jpeg")
        };
        let _ = tx.send(shot());
    });
}

// ---------------- Gizli sekmeler: dondurma ve soguk uyku ----------------
//
// Uzun sure bakilmayan sekme kapatilmaz. Once islemi bellegini takas alanina (LUK OS'ta sikistirilmis RAM: zram) birakir,
// sonra SIGSTOP ile durdurulur: islemci hic harcamaz, RAM'de sikistirilmis bir iz kalir. Sekmeye donunce SIGCONT yeter;
// sayfa yeniden yuklenmez, form ve video kaldigi yerdedir.

/// Durdurulan sekmeler ve islemleri
static FROZEN: LazyLock<Mutex<HashMap<String, u32>>> = LazyLock::new(Default::default);
/// Su an gorunen sekmeler: soguma sorusunun cevabi gelene kadar one alinan sekme dondurulmasin
static VISIBLE: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

fn signal(pid: u32, sig: i32) { unsafe { libc::kill(pid as i32, sig); } }

pub fn thaw(label: &str) {
    if let Some(pid) = FROZEN.lock().ok().and_then(|mut m| m.remove(label)) { signal(pid, libc::SIGCONT); }
}
pub fn thaw_all() {
    if let Ok(mut m) = FROZEN.lock() { for (_, pid) in m.drain() { signal(pid, libc::SIGCONT); } }
}

pub fn show_no_activate(wv: &tauri::Webview) {
    thaw(wv.label());
    let _ = wv.show();
}

/// Gorunurluk degisti. WebKitGTK gizli sayfanin zamanlayicilarini ve cizimini kendisi kisar.
pub fn set_low_memory(wv: &tauri::Webview, low: bool) {
    if let Ok(mut v) = VISIBLE.lock() { if low { v.remove(wv.label()); } else { v.insert(wv.label().into()); } }
    if !low { thaw(wv.label()); }
}

pub fn suspend(wv: &tauri::Webview) {
    let (label, wv) = (wv.label().to_string(), wv.clone());
    if VISIBLE.lock().is_ok_and(|v| v.contains(&label)) || FROZEN.lock().is_ok_and(|m| m.contains_key(&label)) { return; }
    with(&wv, move |v| {
        let v2 = v.clone();
        who(&v, move |pid| {
            let Some(pid) = pid else { return };
            let msg = UserMessage::new("frost-cold", None);
            let v3 = v2.clone();
            v2.send_message_to_page(&msg, None::<&gio::Cancellable>, move |r| {
                if r.is_err() || v3.is_playing_audio() { return; }
                // Gorunurluk kilit altinda sorulur: tam bu sirada one alinan sekme durdurulmus kalmasin
                let Ok(mut m) = FROZEN.lock() else { return };
                if VISIBLE.lock().is_ok_and(|s| s.contains(&label)) { return; }
                signal(pid, libc::SIGSTOP);
                m.insert(label, pid);
            });
        });
    });
}

/// Sekmenin sayfa isleminin gercek numarasi. Kum havuzundaki islem kendini baska numarayla gorur:
/// ad alani kimligiyle Frost'un alt islemleri arasinda bulunur.
fn who(v: &WebView, then: impl FnOnce(Option<u32>) + 'static) {
    v.send_message_to_page(&UserMessage::new("frost-who", None), None::<&gio::Cancellable>, move |r| {
        let me = r.ok().and_then(|m| m.parameters()).and_then(|p| p.get::<(String, u32)>());
        then(me.and_then(|(ns, inner)| host_pid(&ns, inner)));
    });
}

fn host_pid(ns: &str, inner: u32) -> Option<u32> {
    let own = std::fs::read_link("/proc/self/ns/pid").ok()?;
    if own.as_os_str() == ns { return tree().contains(&inner).then_some(inner); }
    tree().into_iter().find(|p| {
        std::fs::read_link(format!("/proc/{p}/ns/pid")).is_ok_and(|l| l.as_os_str() == ns)
            && std::fs::read_to_string(format!("/proc/{p}/status")).ok()
                .and_then(|s| s.lines().find_map(|l| l.strip_prefix("NSpid:").map(|l| l.split_whitespace().last().map(str::to_owned)))).flatten()
                .is_some_and(|n| n == inner.to_string())
    })
}

/// Sekmenin islemi, bellek gostergesi icin. Donmus sekme soruya cevap veremez: numarasi kayitli.
pub fn pid_of(wv: &tauri::Webview, then: impl FnOnce(u32) + Send + 'static) {
    if let Some(pid) = FROZEN.lock().ok().and_then(|m| m.get(wv.label()).copied()) { return then(pid); }
    with(wv, move |v| who(&v, move |p| then(p.unwrap_or(0))));
}

/// Frost ve ondan dogan tum islemler
pub fn tree() -> Vec<u32> {
    let mut kids: HashMap<u32, Vec<u32>> = HashMap::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        // "pid (ad) durum ebeveyn ...": ad parantez ve bosluk icerebilir
        let Some(ppid) = std::fs::read_to_string(e.path().join("stat")).ok()
            .and_then(|s| s.rsplit_once(')').and_then(|(_, r)| r.split_whitespace().nth(1).and_then(|p| p.parse().ok()))) else { continue };
        kids.entry(ppid).or_default().push(pid);
    }
    let mut out = vec![std::process::id()];
    let mut i = 0;
    while i < out.len() {
        if let Some(k) = kids.get(&out[i]) { out.extend(k); }
        i += 1;
    }
    out
}

/// Islemin RAM'deki payi (PSS): ortak kutuphaneler islemler arasinda bolusulur, takastaki bellek sayilmaz
pub fn private_ws(pid: u32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("Pss:").and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok()))).unwrap_or(0) * 1024
}

/// (bayt, islem sayisi)
pub fn memory() -> (u64, usize) {
    let t = tree();
    (t.iter().map(|p| private_ws(*p)).sum(), t.len())
}
