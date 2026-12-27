//! Frost pencereleri. Ilk pencere "main", sokulen sekmelerin pencereleri "win-1", "win-2"...
//! Her sekme (tab-*) bir pencereye aittir; o sekmenin olaylari yalnizca o pencerenin arayuzune gider.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Webview, Window};

static OWNER: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
static LAST: Mutex<String> = Mutex::new(String::new());
/// Yeni pencerenin arayuzu acilinca alacagi sekme
static BOOT: LazyLock<Mutex<HashMap<String, Value>>> = LazyLock::new(Default::default);
/// Pencerelerin kaydedilecek sekmeleri
static SESSIONS: LazyLock<Mutex<BTreeMap<String, Value>>> = LazyLock::new(Default::default);
/// Yuklenmekte olan sekmeler (pencere degistiren sekmenin donen simgesi dogru kalsin)
pub static LOADING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Frost'un kendi arayuzu mu? Siteler (tab-*) ve acilir pencereler (popup-*) asla degildir.
pub fn is_ui(label: &str) -> bool {
    label == "main" || label.strip_prefix("win-").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Sekmenin bulundugu pencere
pub fn owner(tab: &str) -> String {
    OWNER.lock().ok().and_then(|m| m.get(tab).cloned()).unwrap_or_else(|| "main".into())
}
pub fn set_owner(tab: &str, ui: &str) { if let Ok(mut m) = OWNER.lock() { m.insert(tab.into(), ui.into()); } }
pub fn forget(tab: &str) {
    if let Ok(mut m) = OWNER.lock() { m.remove(tab); }
    if let Ok(mut m) = LOADING.lock() { m.remove(tab); }
}

/// Sekmeyle ilgili olay: yalnizca sekmenin penceresine
pub fn emit_tab<S: Serialize + Clone>(app: &AppHandle, tab: &str, event: &str, payload: S) {
    let _ = app.emit_to(owner(tab).as_str(), event, payload);
}
/// Acik Frost pencereleri, etiketleriyle
pub fn all(app: &AppHandle) -> Vec<(String, Window)> {
    let mut v: Vec<_> = app.windows().into_iter().filter(|(l, _)| is_ui(l)).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}
pub fn emit_all<S: Serialize + Clone>(app: &AppHandle, event: &str, payload: S) {
    for (l, _) in all(app) { let _ = app.emit_to(l.as_str(), event, payload.clone()); }
}
/// En son kullanilan pencere
pub fn last(app: &AppHandle) -> Option<(String, Window)> {
    let l = LAST.lock().map(|l| l.clone()).unwrap_or_default();
    let mut v = all(app);
    let i = v.iter().position(|(x, _)| *x == l).unwrap_or(0);
    (!v.is_empty()).then(|| v.swap_remove(i))
}
/// Profil islerinde (cerez, renk duzeni) kullanilacak herhangi bir arayuz
pub fn any_webview(app: &AppHandle) -> Option<Webview> {
    all(app).into_iter().find_map(|(l, _)| app.get_webview(&l))
}

// ---------------- Pencere olaylari ----------------

/// Odak ve kapanma. Son Frost penceresi kapaninca uygulama biter.
pub fn on_event(w: &Window, e: &tauri::WindowEvent) {
    if !is_ui(w.label()) { return; }
    match e {
        tauri::WindowEvent::Focused(true) => { if let Ok(mut l) = LAST.lock() { *l = w.label().into(); } }
        tauri::WindowEvent::Destroyed => {
            let app = w.app_handle();
            let tabs: Vec<String> = OWNER.lock().map(|m| m.iter().filter(|(_, o)| *o == w.label()).map(|(t, _)| t.clone()).collect()).unwrap_or_default();
            for t in &tabs {
                #[cfg(windows)]
                crate::downloads::tab_gone(app, t);
                crate::browser::forget(app, t);
            }
            let rest: Vec<String> = all(app).into_iter().map(|(l, _)| l).filter(|l| l != w.label()).collect();
            if rest.is_empty() {
                // Acik kalan giris pencereleri Frost'u arka planda yasatmasin
                crate::screen_flush(app);
                app.exit(0);
                return;
            }
            if let Ok(mut m) = BOOT.lock() { m.remove(w.label()); }
            closed(app, w.label());
            save(app, &rest);
        }
        _ => {}
    }
}

// ---------------- Oturum ----------------

fn each_tab(s: &Value) -> impl Iterator<Item = &Value> {
    s["workspaces"].as_array().into_iter().flatten().flat_map(|w| w["tabs"].as_array().into_iter().flatten())
}

/// Kapatilan pencerenin sekmeleri "Kapatilan sekmeyi ac" listesine girer; sabit sekmeleri kaybolmaz
fn closed(app: &AppHandle, label: &str) {
    let Ok(mut m) = SESSIONS.lock() else { return };
    let Some(mut s) = m.remove(label) else { return };
    if let Ok(d) = app.state::<crate::AppState>().db.lock() {
        for t in each_tab(&s).filter(|t| t["pinned"] != true) {
            let (url, title) = (t["url"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""));
            if url.starts_with("http") || url.starts_with("file:") { let _ = d.closed_push(if title.is_empty() { url } else { title }, url); }
        }
    }
    for w in s["workspaces"].as_array_mut().into_iter().flatten() {
        if let Some(t) = w["tabs"].as_array_mut() { t.retain(|x| x["pinned"] == true); }
    }
    if each_tab(&s).next().is_some() { m.insert(label.into(), s); }
}

/// Tum pencerelerin sekmeleri tek oturumda toplanir: Frost yeniden acilinca hepsi ana pencerede geri gelir
fn merge(sessions: &BTreeMap<String, Value>, alive: &[String]) -> Option<Value> {
    let first = sessions.keys().find(|l| alive.contains(l))?;
    let mut out = sessions[first].clone();
    let spaces = out["workspaces"].as_array_mut()?;
    for (_, s) in sessions.iter().filter(|(l, _)| *l != first) {
        for (i, w) in s["workspaces"].as_array().into_iter().flatten().enumerate() {
            let Some(to) = spaces.get_mut(i).and_then(|x| x["tabs"].as_array_mut()) else { continue };
            to.extend(w["tabs"].as_array().into_iter().flatten().filter(|t| t["kind"] == "web").cloned());
        }
    }
    Some(out)
}

fn save(app: &AppHandle, alive: &[String]) {
    let Some(v) = SESSIONS.lock().ok().and_then(|m| merge(&m, alive)) else { return };
    if let Ok(d) = app.state::<crate::AppState>().db.lock() { let _ = d.set_setting("session", &v); }
}

pub fn session_save(app: &AppHandle, label: &str, data: Value) {
    if let Ok(mut m) = SESSIONS.lock() { m.insert(label.into(), data); }
    let alive: Vec<String> = all(app).into_iter().map(|(l, _)| l).collect();
    save(app, &alive);
}

// ---------------- Sekme sokme ve tasima ----------------

pub fn boot(label: &str) -> Option<Value> { BOOT.lock().ok()?.remove(label) }

/// Imlecin altindaki Frost penceresi
fn under_cursor(app: &AppHandle) -> Option<(String, Window)> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetCursorPos, WindowFromPoint, GA_ROOT};
        let mut p = POINT::default();
        GetCursorPos(&mut p).ok()?;
        let root = GetAncestor(WindowFromPoint(p), GA_ROOT);
        return all(app).into_iter().find(|(_, w)| w.hwnd().is_ok_and(|h| h == root));
    }
    #[cfg(not(windows))]
    { let _ = app; None }
}

/// Ekranin gorev cubugu disinda kalan alani (imlecin bulundugu ekran)
fn work_area(app: &AppHandle, at: PhysicalPosition<f64>) -> Option<(PhysicalPosition<i32>, PhysicalSize<u32>, f64)> {
    let m = app.monitor_from_point(at.x, at.y).ok().flatten().or_else(|| app.primary_monitor().ok().flatten())?;
    let r = m.work_area();
    Some((r.position, r.size, m.scale_factor()))
}

/// Sekme birakildi. Baska bir Frost penceresinin ustundeyse oraya, degilse yeni pencereye gider.
/// solo: penceredeki tek sekme; yeni pencere acmak yerine pencerenin kendisi tasinir.
pub fn drop_tab(app: &AppHandle, from: &Window, tab: Value, solo: bool, fresh: bool) -> Result<&'static str, String> {
    let payload = serde_json::json!({ "tab": tab, "from": from.label() });
    if !fresh {
        if let Some((l, w)) = under_cursor(app).filter(|(l, _)| l != from.label()) {
            app.emit_to(l.as_str(), "tab-adopt", payload).map_err(|e| e.to_string())?;
            let _ = w.set_focus();
            return Ok("moved");
        }
    }
    let cursor = app.cursor_position().map_err(|e| e.to_string())?;
    if solo {
        if !fresh {
            if from.is_maximized().unwrap_or(false) { let _ = from.unmaximize(); }
            let size = from.outer_size().map_err(|e| e.to_string())?;
            let _ = from.set_position(place(app, cursor, size));
        }
        return Ok("window");
    }
    open(app, Some(from), Some(payload), (!fresh).then_some(cursor))?;
    Ok("new")
}

/// Pencerenin sol ustu: birakilan sekme imlecin altinda kalir, pencere ekrandan tasmaz
fn place(app: &AppHandle, cursor: PhysicalPosition<f64>, size: PhysicalSize<u32>) -> PhysicalPosition<i32> {
    let Some((p, s, k)) = work_area(app, cursor) else { return PhysicalPosition::new(cursor.x as i32, cursor.y as i32) };
    let fit = |want: f64, start: i32, room: u32, len: u32| (want as i32).min(start + room as i32 - len as i32).max(start);
    PhysicalPosition::new(fit(cursor.x - 110.0 * k, p.x, s.width, size.width), fit(cursor.y - 24.0 * k, p.y, s.height, size.height))
}

/// Arayuzun ustune birakilan dosya arayuzun yerine degil, yeni sekmede acilir
pub fn open_dropped<'a>(b: tauri::WebviewWindowBuilder<'a, tauri::Wry, AppHandle>, app: &AppHandle, label: &str) -> tauri::WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    let (app, label) = (app.clone(), label.to_string());
    let open = move |u: &tauri::Url| {
        let file = crate::urls::is_file(u);
        if file { let _ = app.emit_to(label.as_str(), "open-tab", serde_json::json!({ "url": u.as_str(), "private": false })); }
        file
    };
    let open2 = open.clone();
    b.on_navigation(move |u| !open(u))
        .on_new_window(move |u, _| if open2(&u) { tauri::webview::NewWindowResponse::Deny } else { tauri::webview::NewWindowResponse::Allow })
}

/// Yeni Frost penceresi. Ayni WebView2 ortamini kullanir: oturumlar ve cerezler ortaktir.
pub fn open(app: &AppHandle, from: Option<&Window>, payload: Option<Value>, cursor: Option<PhysicalPosition<f64>>) -> Result<(), String> {
    static N: AtomicU32 = AtomicU32::new(1);
    let label = format!("win-{}", N.fetch_add(1, Ordering::Relaxed));
    let mut conf = app.config().app.windows.first().cloned().ok_or("Pencere ayarı yok")?;
    conf.label = label.clone();
    conf.center = false;
    conf.visible = false;
    if let (Some(p), Ok(mut m)) = (payload, BOOT.lock()) { m.insert(label.clone(), p); }
    let mut b = tauri::WebviewWindowBuilder::from_config(app, &conf).map_err(|e| e.to_string())?
        .additional_browser_args(&crate::browser::browser_args());
    if let Some(Some(p)) = crate::browser::PROXY.get() { b = b.proxy_url(p.clone()); }
    let w = open_dropped(b, app, &label).build().map_err(|e| { if let Ok(mut m) = BOOT.lock() { m.remove(&label); } format!("Pencere açılamadı: {e}") })?;
    crate::browser::low_memory_ui(w.as_ref());

    // Boyut: kaynak pencereninki; o ekrani kapliyorsa ekranin dortte ucu
    let at = cursor.or_else(|| app.cursor_position().ok()).unwrap_or_default();
    let full = from.is_none_or(|f| f.is_maximized().unwrap_or(false) || f.is_fullscreen().unwrap_or(false) || f.is_minimized().unwrap_or(false));
    let mut size = from.and_then(|f| f.outer_size().ok()).unwrap_or(PhysicalSize::new(1280, 820));
    if let Some((_, room, _)) = work_area(app, at) {
        let limit = |k: u32| PhysicalSize::new(room.width * k / 100, room.height * k / 100);
        if full { size = limit(75); }
        size = PhysicalSize::new(size.width.min(limit(95).width), size.height.min(limit(95).height));
    }
    let pos = match (cursor, from.filter(|_| !full).and_then(|f| f.outer_position().ok())) {
        (None, Some(p)) => PhysicalPosition::new(p.x + 36, p.y + 36),
        _ => place(app, at, size),
    };
    // Once yer (ekranin olcegi degisebilir), sonra boyut
    let _ = w.set_position(pos);
    let _ = w.set_size(size);
    let _ = w.show();
    let _ = w.set_focus();
    Ok(())
}

/// Sekmeyi cagiran pencereye tasir. Sayfa kapanmaz: video, form ve kaydirma oldugu gibi kalir.
pub fn adopt(app: &AppHandle, tab: &str, to: &str, from: &str) -> Result<Value, String> {
    let window = app.get_window(to).ok_or("Pencere bulunamadı")?;
    let mut info = Value::Null;
    if let Some(wv) = app.get_webview(tab) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (w2, l) = (window.clone(), tab.to_string());
        // Tasima ana is parcaciginda yapilir: ayni anda gelen WebView2 olaylariyla kilitlenmesin
        app.run_on_main_thread(move || {
            let r = wv.reparent(&w2).map_err(|e| format!("Sekme taşınamadı: {e}"));
            if r.is_ok() { crate::browser::moved(&l); }
            let _ = tx.send(r);
        }).map_err(|e| e.to_string())?;
        rx.recv_timeout(std::time::Duration::from_secs(5)).map_err(|_| "Sekme taşınamadı".to_string())??;
        set_owner(tab, to);
        #[cfg(windows)]
        if let Some(wv) = app.get_webview(tab) {
            let (tx, rx) = std::sync::mpsc::channel();
            crate::webext::page_info(&wv, tx);
            if let Ok(v) = rx.recv_timeout(std::time::Duration::from_secs(2)) { info = v; }
        }
        if info.is_object() { info["loading"] = LOADING.lock().map(|m| m.contains(tab)).unwrap_or(false).into(); }
    }
    let _ = app.emit_to(from, "tab-left", tab);
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn labels() {
        assert!(is_ui("main") && is_ui("win-12"));
        for l in ["win-", "win-1a", "tab-1", "popup-1", "win-1-x", ""] { assert!(!is_ui(l), "{l}"); }
    }

    #[test]
    fn sessions_merge_into_first_window() {
        let tab = |u: &str| json!({ "kind": "web", "url": u });
        let one = |t: Vec<Value>| json!({ "wsIndex": 0, "workspaces": [{ "active": 0, "tabs": t }, { "active": 0, "tabs": [] }] });
        let mut m = BTreeMap::new();
        m.insert("main".to_string(), one(vec![tab("https://a.com/")]));
        m.insert("win-1".to_string(), one(vec![tab("https://b.com/"), json!({ "kind": "start" })]));
        let v = merge(&m, &["main".into(), "win-1".into()]).unwrap();
        let urls: Vec<_> = each_tab(&v).map(|t| t["url"].as_str().unwrap().to_string()).collect();
        assert_eq!(urls, ["https://a.com/", "https://b.com/"]);
        // Ana pencere kapandiysa kalan pencere esas alinir
        assert_eq!(merge(&m, &["win-1".into()]).unwrap()["workspaces"][0]["tabs"].as_array().unwrap().len(), 3);
    }
}
