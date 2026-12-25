// Release modunda arkada konsol penceresi acilmasin
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod unblock;
mod adblock;
mod browser;
mod db;
mod diag;
mod downloads;
#[cfg_attr(target_os = "linux", path = "linux/ghost.rs")]
mod ghost;
#[cfg_attr(target_os = "linux", path = "linux/game.rs")]
mod game;
mod import;
mod passwords;
mod updates;
#[cfg_attr(target_os = "linux", path = "linux/webext.rs")]
mod webext;
mod urls;
mod wins;
#[cfg(target_os = "linux")]
#[path = "linux/sys.rs"]
mod sys;

use browser::Bounds;
use db::Db;
use std::collections::HashSet;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, Webview};
use tauri_plugin_opener::OpenerExt;

pub struct AppState {
    pub db: Mutex<Db>,
    /// Gizli sekmelerin etiketleri: bunlarin gecmisi ve indirmeleri kaydedilmez
    pub private: Mutex<HashSet<String>>,
}

type R<T> = Result<T, String>;

/// Komutlari yalnizca Frost'un kendi pencereleri cagirabilir.
/// Sekmelerde acilan web siteleri bu komutlara asla ulasamaz.
fn only_ui(caller: &Webview) -> R<()> {
    if wins::is_ui(caller.label()) { Ok(()) } else { Err("izin yok".into()) }
}

fn db<'a>(state: &'a State<AppState>) -> R<std::sync::MutexGuard<'a, Db>> {
    state.db.lock().map_err(|_| "Veritabanı kilitlendi".to_string())
}

// ---------------- Sekmeler ----------------

#[tauri::command]
async fn tab_create(caller: Webview, app: AppHandle, label: String, url: String, private: bool, zoom: f64, bounds: Bounds) -> R<()> {
    only_ui(&caller)?;
    browser::create(&app, caller.label(), &label, &url, private, zoom, bounds)
}

#[tauri::command]
async fn tab_navigate(caller: Webview, app: AppHandle, state: State<'_, AppState>, label: String, input: String) -> R<String> {
    only_ui(&caller)?;
    let engine = db(&state)?.setting_str("searchEngine").unwrap_or_else(|| "google".into());
    let url = urls::resolve(&input, &engine);
    browser::navigate(&app, &label, url.clone())?;
    Ok(url.to_string())
}

#[tauri::command]
fn resolve_input(caller: Webview, state: State<'_, AppState>, input: String) -> R<String> {
    only_ui(&caller)?;
    let engine = db(&state)?.setting_str("searchEngine").unwrap_or_else(|| "google".into());
    Ok(urls::resolve(&input, &engine).to_string())
}

#[tauri::command]
async fn tab_action(caller: Webview, app: AppHandle, label: String, action: String) -> R<()> {
    only_ui(&caller)?;
    browser::action(&app, &label, &action)
}

#[tauri::command]
async fn tab_show(caller: Webview, app: AppHandle, label: Option<String>, bounds: Bounds, extra: Option<Vec<(String, Bounds)>>) -> R<()> {
    only_ui(&caller)?;
    browser::show_only(&app, caller.label(), label.as_deref(), bounds, extra.unwrap_or_default())
}

#[tauri::command]
async fn tab_close(caller: Webview, app: AppHandle, label: String) -> R<()> {
    only_ui(&caller)?;
    browser::close(&app, &label)
}

#[tauri::command]
async fn tab_zoom(caller: Webview, app: AppHandle, label: String, factor: f64) -> R<()> {
    only_ui(&caller)?;
    browser::zoom(&app, &label, factor)
}

// ---------------- Ayarlar ----------------

/// "Engelli siteler" yardimcisi denenene kadar kapali: ayari da gorunmez
const UNBLOCK: bool = false;

#[tauri::command]
fn settings_get(caller: Webview, state: State<'_, AppState>) -> R<serde_json::Map<String, serde_json::Value>> {
    only_ui(&caller)?;
    db(&state)?.settings_all()
}

#[tauri::command]
fn settings_set(caller: Webview, app: AppHandle, state: State<'_, AppState>, key: String, value: serde_json::Value) -> R<()> {
    only_ui(&caller)?;
    if key.is_empty() || key.len() > 64 || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("Geçersiz ayar".into());
    }
    if key == "adblock" {
        adblock::set_enabled(value.as_bool().unwrap_or(true));
        #[cfg(target_os = "linux")]
        webext::refresh_filters(&app);
    }
    if key == "perfMode" { browser::SIMPLE.store(value.as_str() == Some("sade"), std::sync::atomic::Ordering::Relaxed); }
    if key == "popupBlock" { adblock::POPUPS.store(value.as_bool().unwrap_or(true), std::sync::atomic::Ordering::Relaxed); }
    if key == "cookieBanners" { adblock::COOKIE_BANNERS.store(value.as_bool().unwrap_or(true), std::sync::atomic::Ordering::Relaxed); }
    if key == "gameMode" { game::ENABLED.store(value.as_bool().unwrap_or(true), std::sync::atomic::Ordering::Relaxed); }
    if key == "proxy" {
        if let Some(s) = value.as_str() {
            if !s.is_empty() && browser::parse_proxy(s).is_none() { return Err("Geçersiz proxy adresi".into()); }
        }
    }
    if key == "homepage" {
        if let Some(s) = value.as_str() {
            if !s.is_empty() {
                let u = url::Url::parse(s).map_err(|_| "Geçersiz adres".to_string())?;
                if !urls::is_tab_safe(&u) { return Err("Geçersiz adres".into()); }
            }
        }
    }
    db(&state)?.set_setting(&key, &value)?;
    // Diger Frost pencereleri de ayni ayarla calissin
    for (l, _) in wins::all(&app) {
        if l != caller.label() { let _ = app.emit_to(l.as_str(), "setting", (&key, &value)); }
    }
    Ok(())
}

/// Bir pencerede yer imi degisince digerlerinin yildizi ve listesi de guncellenir
fn bookmarks_changed(caller: &Webview, app: &AppHandle) {
    for (l, _) in wins::all(app) { if l != caller.label() { let _ = app.emit_to(l.as_str(), "bookmarks-changed", ()); } }
}

// ---------------- Pencereler ----------------

#[tauri::command]
async fn window_new(caller: Webview, app: AppHandle) -> R<()> {
    only_ui(&caller)?;
    wins::open(&app, Some(&caller.window()), None, None)
}

/// Yeni pencerenin arayuzu acildi: icine konacak sekme (yoksa bos pencere)
#[tauri::command]
fn window_boot(caller: Webview) -> R<Option<serde_json::Value>> {
    only_ui(&caller)?;
    Ok(wins::boot(caller.label()))
}

#[tauri::command]
fn session_save(caller: Webview, app: AppHandle, data: serde_json::Value) -> R<()> {
    only_ui(&caller)?;
    wins::session_save(&app, caller.label(), data);
    Ok(())
}

/// Sekme pencereden sokuldu: "new" yeni pencere, "moved" baska Frost penceresi, "window" pencere tasindi
#[tauri::command]
async fn tab_drop(caller: Webview, app: AppHandle, tab: serde_json::Value, solo: bool, fresh: bool) -> R<&'static str> {
    only_ui(&caller)?;
    let label = tab["label"].as_str().unwrap_or("");
    if !label.starts_with("tab-") || (app.get_webview(label).is_some() && wins::owner(label) != caller.label()) { return Err("Sekme bulunamadı".into()); }
    wins::drop_tab(&app, &caller.window(), tab, solo, fresh)
}

/// Birakilan sekmeyi bu pencereye alir
#[tauri::command]
async fn tab_adopt(caller: Webview, app: AppHandle, label: String, from: String) -> R<serde_json::Value> {
    only_ui(&caller)?;
    if !label.starts_with("tab-") || !wins::is_ui(&from) { return Err("Sekme bulunamadı".into()); }
    if app.get_webview(&label).is_some() && wins::owner(&label) != from { return Err("Sekme bulunamadı".into()); }
    wins::adopt(&app, &label, caller.label(), &from)
}

/// Pencere disina cekilen sekmenin imlec yanindaki etiketi
#[tauri::command]
fn drag_ghost(caller: Webview, app: AppHandle, title: Option<String>) -> R<()> {
    only_ui(&caller)?;
    ghost::set(&app, title);
    Ok(())
}

/// Isletim sisteminin dosya penceresi (Linux'ta xdg masaustu portali). tauri-plugin-dialog kullanilmaz: her siteye kendi alert/confirm'unu yerlestirip
/// "emin misin?" sorularini sormadan onaylanmis gosteriyordu.
fn file_dialog(caller: &Webview) -> rfd::FileDialog {
    let d = rfd::FileDialog::new();
    d.set_parent(&caller.window())
}

#[tauri::command]
async fn pick_download_dir(caller: Webview) -> R<Option<String>> {
    only_ui(&caller)?;
    Ok(file_dialog(&caller).pick_folder().map(|p| p.display().to_string()))
}

// ---------------- Yer imleri ----------------

fn web_url(u: &str) -> R<String> {
    let parsed = url::Url::parse(u).map_err(|_| "Geçersiz adres".to_string())?;
    if matches!(parsed.scheme(), "http" | "https") { Ok(parsed.to_string()) } else { Err("Yalnızca web adresleri".into()) }
}

#[tauri::command]
fn bookmarks_list(caller: Webview, state: State<'_, AppState>) -> R<Vec<db::Bookmark>> {
    only_ui(&caller)?;
    db(&state)?.bookmarks()
}

#[tauri::command]
fn bookmark_add(caller: Webview, app: AppHandle, state: State<'_, AppState>, title: String, url: String) -> R<()> {
    only_ui(&caller)?;
    let url = web_url(&url)?;
    db(&state)?.bookmark_add(title.trim(), &url)?;
    bookmarks_changed(&caller, &app);
    Ok(())
}

#[tauri::command]
fn bookmark_update(caller: Webview, app: AppHandle, state: State<'_, AppState>, id: i64, title: String, url: String) -> R<()> {
    only_ui(&caller)?;
    let url = web_url(&url)?;
    db(&state)?.bookmark_update(id, title.trim(), &url)?;
    bookmarks_changed(&caller, &app);
    Ok(())
}

#[tauri::command]
fn bookmark_remove(caller: Webview, app: AppHandle, state: State<'_, AppState>, id: Option<i64>, url: Option<String>) -> R<()> {
    only_ui(&caller)?;
    let d = db(&state)?;
    if let Some(id) = id { d.bookmark_remove(id)?; }
    if let Some(url) = url { d.bookmark_remove_url(&url)?; }
    bookmarks_changed(&caller, &app);
    Ok(())
}

#[derive(serde::Deserialize)]
struct ImportedMark { title: String, url: String }

#[tauri::command]
fn bookmarks_import_html(caller: Webview, state: State<'_, AppState>, items: Vec<ImportedMark>) -> R<usize> {
    only_ui(&caller)?;
    let d = db(&state)?;
    let mut n = 0;
    for m in items.iter().take(20_000) {
        if let Ok(url) = web_url(&m.url) {
            if d.bookmark_add(&m.title, &url).is_ok() { n += 1; }
        }
    }
    Ok(n)
}

// ---------------- Gecmis ve kapatilan sekmeler ----------------

#[tauri::command]
fn history_list(caller: Webview, state: State<'_, AppState>, query: String, limit: i64) -> R<Vec<db::HistoryEntry>> {
    only_ui(&caller)?;
    db(&state)?.history(&query, limit.clamp(1, 2000))
}

#[tauri::command]
fn top_sites(caller: Webview, state: State<'_, AppState>, limit: i64) -> R<Vec<db::HistoryEntry>> {
    only_ui(&caller)?;
    db(&state)?.top_sites(limit.clamp(1, 50))
}

#[tauri::command]
fn history_remove(caller: Webview, state: State<'_, AppState>, id: i64) -> R<()> {
    only_ui(&caller)?;
    db(&state)?.history_remove(id)
}

#[tauri::command]
fn closed_push(caller: Webview, state: State<'_, AppState>, title: String, url: String) -> R<()> {
    only_ui(&caller)?;
    let url = web_url(&url)?;
    db(&state)?.closed_push(&title, &url)
}

#[tauri::command]
fn closed_pop(caller: Webview, state: State<'_, AppState>) -> R<Option<db::ClosedTab>> {
    only_ui(&caller)?;
    db(&state)?.closed_pop()
}

#[tauri::command]
fn closed_list(caller: Webview, state: State<'_, AppState>) -> R<Vec<db::ClosedTab>> {
    only_ui(&caller)?;
    db(&state)?.closed_list()
}

#[tauri::command]
fn closed_remove(caller: Webview, state: State<'_, AppState>, id: i64) -> R<()> {
    only_ui(&caller)?;
    db(&state)?.closed_remove(id)
}

// ---------------- Indirmeler ----------------

#[tauri::command]
async fn downloads_list(caller: Webview, app: AppHandle) -> R<Vec<downloads::Item>> {
    only_ui(&caller)?;
    downloads::list(&app)
}

/// pause | resume | cancel | open | reveal | remove
#[tauri::command]
async fn download_action(caller: Webview, app: AppHandle, id: i64, action: String) -> R<()> {
    only_ui(&caller)?;
    match action.as_str() {
        "pause" | "resume" | "cancel" => return downloads::control(&app, id, &action),
        "remove" => return downloads::remove(&app, Some(id)),
        "open" | "reveal" => {}
        _ => return Err("Bilinmeyen işlem".into()),
    }
    let path = downloads::path_of(&app, id)?;
    if !std::path::Path::new(&path).exists() { return Err("Dosya taşınmış ya da silinmiş".into()); }
    if action == "reveal" { app.opener().reveal_item_in_dir(&path).map_err(|e| e.to_string()) }
    else { app.opener().open_path(&path, None::<&str>).map_err(|e| e.to_string()) }
}

#[tauri::command]
async fn downloads_folder(caller: Webview, app: AppHandle) -> R<()> {
    only_ui(&caller)?;
    app.opener().open_path(downloads::dir(&app).display().to_string(), None::<&str>).map_err(|e| e.to_string())
}

// ---------------- Verileri temizleme ----------------

#[tauri::command]
async fn clear_data(caller: Webview, app: AppHandle, state: State<'_, AppState>, history: bool, cookies: bool, downloads: bool, cache: Option<bool>) -> R<()> {
    only_ui(&caller)?;
    // Cerez ve onbellek ayri ayri temizlenir (WebView2 ClearBrowsingData)
    webext::clear(&app, cache.unwrap_or(false), cookies);
    if history { db(&state)?.history_clear()?; if let Ok(mut b) = SCREEN.lock() { b.ms = 0; } }
    if downloads { downloads::remove(&app, None)?; }
    Ok(())
}

// ---------------- Diger tarayicilardan aktarma ----------------

#[tauri::command]
fn import_detect(caller: Webview) -> R<Vec<import::Source>> {
    only_ui(&caller)?;
    Ok(import::detect())
}

#[tauri::command]
async fn import_run(caller: Webview, app: AppHandle, id: String, bookmarks: bool, history: bool) -> R<import::ImportResult> {
    only_ui(&caller)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let tmp = std::env::temp_dir();
        let d = state.db.lock().map_err(|_| "Veritabanı kilitlendi".to_string())?;
        import::run(&d, &id, bookmarks, history, &tmp)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Komut satirindan gelen http/https adresleri (Frost varsayilan tarayiciyken link tiklaninca)
fn urls_from_args(args: &[String]) -> Vec<String> {
    args.iter().skip(1).filter_map(|a| {
        let u = url::Url::parse(a.trim_matches('"')).ok()?;
        matches!(u.scheme(), "http" | "https").then(|| u.to_string())
    }).collect()
}

/// Arayuzun bilmesi gerekenler: Linux'ta karsilama ekrani, yazilar ve bazi dugmeler farklidir.
/// managed: Frost isletim sistemiyle birlikte guncellenir, kendini guncellemez.
/// cold: uyuyan sekme kapatilmaz, bellegi takasa (zram) alinip durdurulur.
#[derive(serde::Serialize)]
struct Platform { os: &'static str, managed: bool, engine: String, name: String, cold: bool }

#[tauri::command]
fn platform(caller: Webview) -> R<Platform> {
    only_ui(&caller)?;
    #[cfg(target_os = "linux")]
    return Ok(Platform { os: "linux", managed: sys::managed(), engine: sys::engine(), name: sys::os_name(), cold: sys::has_swap() });
    #[cfg(not(target_os = "linux"))]
    Ok(Platform { os: "windows", managed: false, engine: String::new(), name: String::new(), cold: false })
}

/// Masaustu simgesinin sag tik menusundeki eylemler: "--new-window", "--private"
fn action_from_args(args: &[String]) -> Option<&'static str> {
    args.iter().skip(1).find_map(|a| match a.as_str() { "--new-window" => Some("window"), "--private" => Some("private"), _ => None })
}

#[tauri::command]
fn startup_action(caller: Webview) -> R<Option<&'static str>> {
    only_ui(&caller)?;
    // Ilk pencere zaten acildi; ikinci bir pencereye gerek yok
    static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ONCE.swap(true, std::sync::atomic::Ordering::Relaxed) { return Ok(None); }
    Ok(action_from_args(&std::env::args().collect::<Vec<_>>()).filter(|a| *a == "private"))
}

#[tauri::command]
fn startup_urls(caller: Webview) -> R<Vec<String>> {
    only_ui(&caller)?;
    Ok(urls_from_args(&std::env::args().collect::<Vec<_>>()))
}

#[derive(serde::Serialize)]
struct MemInfo { bytes: u64, processes: usize }

/// Frost Performance: Windows'tan okunan gercek bellek kullanimi
#[tauri::command]
async fn perf_memory(caller: Webview) -> R<MemInfo> {
    only_ui(&caller)?;
    let (bytes, processes) = tauri::async_runtime::spawn_blocking(browser::memory).await.map_err(|e| e.to_string())?;
    Ok(MemInfo { bytes, processes })
}

/// Hata (internet yok gibi) "güncel" cevabindan ayri doner
#[tauri::command]
async fn update_check(caller: Webview, app: AppHandle) -> R<Option<updates::Info>> {
    only_ui(&caller)?;
    updates::check(&app).await
}

#[tauri::command]
async fn update_install(caller: Webview, app: AppHandle) -> R<()> {
    only_ui(&caller)?;
    updates::install(&app).await
}

/// Uyutmadan once sekmenin durumu (ses, yarim video, form, kaydirma)
#[tauri::command]
async fn tab_state(caller: Webview, app: AppHandle, label: String) -> R<Option<serde_json::Value>> {
    // Hata = durum bilinmiyor (sayfa cevap vermedi): arayuz bu sekmeyi uyutmaz
    only_ui(&caller)?;
    let Some(wv) = app.get_webview(&label).filter(|_| label.starts_with("tab-")) else { return Ok(None) };
    let (tx, rx) = std::sync::mpsc::channel();
    webext::tab_state(&wv, tx);
    tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(std::time::Duration::from_millis(1500)))
        .await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

/// Gorunen sekmenin o anki goruntusu (JPEG). Diske yazilmaz.
#[tauri::command]
async fn tab_snapshot(caller: Webview, app: AppHandle, label: String, screen: Option<bool>) -> R<tauri::ipc::Response> {
    only_ui(&caller)?;
    let wv = app.get_webview(&label).filter(|_| label.starts_with("tab-")).ok_or("Sekme bulunamadı")?;
    let (tx, rx) = std::sync::mpsc::channel();
    if screen == Some(true) { browser::os::snapshot_screen(&wv, tx) } else { browser::os::snapshot_jpeg(&wv, tx) }
    let img = tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(std::time::Duration::from_millis(400)))
        .await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    img.map(tauri::ipc::Response::new).ok_or_else(|| "Görüntü alınamadı".to_string())
}

/// Linki takip kodlarindan arindirip panoya yazar
#[tauri::command]
fn copy_link(caller: Webview, app: AppHandle, url: String) -> R<()> {
    only_ui(&caller)?;
    let clean = urls::strip_tracking(&url);
    webext::copy_text(&app, &clean)
}

#[tauri::command]
fn hidden_sites(caller: Webview, state: State<'_, AppState>) -> R<Vec<(String, i64)>> {
    only_ui(&caller)?;
    db(&state)?.hidden_sites()
}

#[tauri::command]
fn hidden_remove(caller: Webview, app: AppHandle, state: State<'_, AppState>, id: Option<i64>, origin: Option<String>) -> R<()> {
    only_ui(&caller)?;
    db(&state)?.hidden_remove(id, origin.as_deref())?;
    webext::refresh_hidden(&app);
    Ok(())
}

// ---------- Ekran suresi: yalnizca bu bilgisayarda, gizli sekmeler hic sayilmaz ----------
#[derive(Default)]
struct ScreenBuf { last: std::collections::HashMap<String, std::time::Instant>, day: String, host: String, ms: u128 }
static SCREEN: std::sync::LazyLock<Mutex<ScreenBuf>> = std::sync::LazyLock::new(Default::default);

fn screen_flush(app: &AppHandle) {
    let Ok(mut b) = SCREEN.lock() else { return };
    let secs = (b.ms / 1000) as i64;
    if secs > 0 && !b.host.is_empty() {
        if let Ok(d) = app.state::<AppState>().db.lock() { let _ = d.screen_add(&b.day, &b.host, secs); }
    }
    b.ms = 0;
}
fn valid_day(d: &str) -> bool { d.len() == 10 && d.chars().all(|c| c.is_ascii_digit() || c == '-') }

/// Arayuz 15 saniyede bir ondeki sekmenin sitesini bildirir; Frost gercekten kullaniliyorsa sure eklenir
#[tauri::command]
fn screen_tick(caller: Webview, app: AppHandle, label: String, host: String, day: String, playing: bool) -> R<()> {
    only_ui(&caller)?;
    if host.is_empty() || host.len() > 253 || !valid_day(&day) || browser::is_private(&app, &label) { return Ok(()); }
    let change = SCREEN.lock().map(|b| b.host != host || b.day != day || b.ms > 60_000).unwrap_or(false);
    if change { screen_flush(&app); }
    let used = browser::os::in_use(&app, caller.label(), playing);
    if let Ok(mut b) = SCREEN.lock() {
        let now = std::time::Instant::now();
        // Bilgisayar uykudan donunce arada gecen sure sayilmaz
        let ms = b.last.get(caller.label()).map_or(15_000, |t| now.duration_since(*t).as_millis()).min(16_000);
        b.last.insert(caller.label().into(), now);
        if used { b.host = host; b.day = day; b.ms += ms; }
    }
    Ok(())
}

#[tauri::command]
fn screen_get(caller: Webview, app: AppHandle, state: State<'_, AppState>, day: String) -> R<Vec<(String, i64)>> {
    only_ui(&caller)?;
    if !valid_day(&day) { return Err("Geçersiz gün".into()); }
    screen_flush(&app);
    db(&state)?.screen_since(&day)
}

#[tauri::command]
fn screen_clear(caller: Webview, state: State<'_, AppState>) -> R<()> {
    only_ui(&caller)?;
    if let Ok(mut b) = SCREEN.lock() { b.ms = 0; }
    db(&state)?.screen_clear()
}

/// Sayfada betik calistirir ve sonucunu metin olarak dondurur. "gesture": site bunu kullanici tiklamasi sayar (kucuk video penceresi sart kosar)
async fn page_eval(app: &AppHandle, label: &str, js: String, gesture: bool) -> R<String> {
    let wv = app.get_webview(label).filter(|_| label.starts_with("tab-")).ok_or("Sekme bulunamadı")?;
    let (tx, rx) = std::sync::mpsc::channel();
    webext::evaluate(&wv, js, gesture, tx);
    tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(std::time::Duration::from_secs(6)))
        .await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}

/// Videoyu her seyin ustunde duran kucuk pencereye alir ya da geri koyar: "on" | "off" | "none"
#[tauri::command]
async fn tab_pip(caller: Webview, app: AppHandle, label: String) -> R<String> {
    only_ui(&caller)?;
    page_eval(&app, &label, r#"(async () => {
  if (document.pictureInPictureElement) { await document.exitPictureInPicture(); return "off"; }
  const area = (v) => { const r = v.getBoundingClientRect(); return r.width * r.height; };
  const v = [...document.querySelectorAll("video")].filter((v) => v.readyState > 0 && v.videoWidth).sort((a, b) => (!b.paused - !a.paused) || area(b) - area(a))[0];
  if (!v) return "none";
  v.disablePictureInPicture = false; v.removeAttribute("disablepictureinpicture");
  await v.requestPictureInPicture();
  return "on";
})().catch(() => "none")"#.into(), true).await
}

/// Okuma modu: sayfanin ustunde sade metin gorunumu acar ya da kapatir: "on" | "off" | "none"
#[tauri::command]
async fn tab_reader(caller: Webview, app: AppHandle, label: String, opts: serde_json::Value) -> R<String> {
    only_ui(&caller)?;
    let js = format!("(() => {{ {}\nreturn ({})({opts}); }})()", include_str!("readability.js"), include_str!("reader.js").trim());
    page_eval(&app, &label, js, false).await
}

/// Uyanan sekme kaldigi yere kaydirilir
#[tauri::command]
fn tab_scroll(caller: Webview, app: AppHandle, label: String, y: f64) -> R<()> {
    only_ui(&caller)?;
    if !label.starts_with("tab-") { return Err("Sekme bulunamadı".into()) }
    let wv = app.get_webview(&label).ok_or("Sekme bulunamadı")?;
    let y = if y.is_finite() { y.max(0.0) } else { 0.0 };
    wv.eval(format!("(() => {{ let n = 0; const go = () => {{ scrollTo(0, {y}); if (Math.abs(scrollY - {y}) > 4 && ++n < 10) setTimeout(go, 300); }}; go(); }})()")).map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
struct TabMem { bytes: u64, shared: usize }

/// Sekmenin gercek RAM'i: o sekmenin cercevelerini calistiran islemlerin ozel calisma kumesi.
/// Ayni siteden sekmeler bir islemi paylasir: shared = o islemi kullanan diger sekme sayisi.
#[tauri::command]
async fn tab_memory(caller: Webview, app: AppHandle, label: String) -> R<Option<TabMem>> {
    only_ui(&caller)?;
    use std::time::Duration;
    let tabs: Vec<_> = app.webviews().into_iter().filter(|(l, _)| l.starts_with("tab-")).map(|(_, w)| w).collect();
    if !tabs.iter().any(|w| w.label() == label) { return Ok(None) }
    let (tx, rx) = std::sync::mpsc::channel();
    for w in &tabs { webext::frame_id(w, tx.clone()); }
    let n = tabs.len();
    let (ptx, prx) = std::sync::mpsc::channel();
    webext::process_frames(&app, ptx);
    let res = tauri::async_runtime::spawn_blocking(move || {
        let mut ids = std::collections::HashMap::new();
        for _ in 0..n { if let Ok((l, id)) = rx.recv_timeout(Duration::from_millis(1500)) { ids.insert(l, id); } }
        let procs = prx.recv_timeout(Duration::from_millis(2000)).unwrap_or_default();
        let mine = *ids.get(&label)?;
        if mine == 0 { return None }
        let my_procs: Vec<&(u32, Vec<u32>)> = procs.iter().filter(|(_, tops)| tops.contains(&mine)).collect();
        if my_procs.is_empty() { return None }
        let bytes = my_procs.iter().map(|(pid, _)| browser::os::private_ws(*pid)).sum();
        // Ana cercevenin islemini paylasan diger sekmeler
        let shared = ids.iter().filter(|(l, id)| **l != label && my_procs.iter().any(|(_, tops)| tops.contains(id))).count();
        Some(TabMem { bytes, shared })
    }).await.map_err(|e| e.to_string())?;
    Ok(res)
}

#[tauri::command]
fn tab_suspend(caller: Webview, app: AppHandle, label: String) -> R<()> {
    only_ui(&caller)?;
    browser::suspend(&app, &label)
}

#[tauri::command]
fn perf_suspend(caller: Webview, app: AppHandle, keep: Vec<String>) -> R<()> {
    only_ui(&caller)?;
    browser::suspend_hidden(&app, caller.label(), &keep);
    Ok(())
}

/// Frost Capture: Resimler\Frost klasorune PNG
#[tauri::command]
fn tab_capture(caller: Webview, app: AppHandle, label: String) -> R<()> {
    only_ui(&caller)?;
    let dir = app.path().picture_dir().or_else(|_| app.path().download_dir()).map_err(|e| e.to_string())?.join("Frost");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("Frost-{}.png", db::now_ms()));
    browser::capture(&app, &label, path)
}

#[tauri::command]
fn diag_open(caller: Webview, app: AppHandle) -> R<()> {
    only_ui(&caller)?;
    let p = diag::path().ok_or("Kayıt yok")?;
    if !p.exists() { diag::log("kayit acildi"); }
    app.opener().reveal_item_in_dir(&p).map_err(|e| e.to_string())
}

#[tauri::command]
fn open_path(caller: Webview, app: AppHandle, path: String) -> R<()> {
    only_ui(&caller)?;
    let p = std::path::PathBuf::from(&path);
    let pics = app.path().picture_dir().ok();
    let dls = app.path().download_dir().ok();
    let allowed = p.extension().is_some_and(|e| e == "png")
        && [pics, dls].into_iter().flatten().any(|d| p.starts_with(d.join("Frost")));
    if !allowed { return Err("Bu dosya açılamaz".into()); }
    app.opener().open_path(&path, None::<&str>).map_err(|e| e.to_string())
}

// ---------------- Sifreler (CSV ile ice alma, sistem anahtariyla saklama) ----------------

#[tauri::command]
async fn passwords_import(caller: Webview, app: AppHandle) -> R<Option<usize>> {
    only_ui(&caller)?;
    let Some(path) = file_dialog(&caller).add_filter("CSV", &["csv"]).pick_file() else { return Ok(None) };
    let bytes = std::fs::read(&path).map_err(|_| "Dosya okunamadı".to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    passwords::unlock()?;
    let state = app.state::<AppState>();
    let d = state.db.lock().map_err(|_| "Veritabanı kilitlendi".to_string())?;
    passwords::import_csv(d.conn(), &text).map(Some)
}

#[tauri::command]
fn passwords_count(caller: Webview, state: State<'_, AppState>) -> R<usize> {
    only_ui(&caller)?;
    Ok(state.db.lock().map(|d| passwords::count(d.conn())).unwrap_or(0))
}

#[tauri::command]
fn passwords_clear(caller: Webview, state: State<'_, AppState>) -> R<()> {
    only_ui(&caller)?;
    let d = state.db.lock().map_err(|_| "Veritabanı kilitlendi".to_string())?;
    passwords::clear(d.conn())
}

// ---------------- Indirme yonetimi, izinler, cerezler, sayfada bul ----------------

#[tauri::command]
fn perm_answer(caller: Webview, app: AppHandle, state: State<'_, AppState>, id: u64, allow: bool, remember: bool, origin: String, kind: String) -> R<()> {
    only_ui(&caller)?;
    if remember && passwords::origin_of(&origin).as_deref() == Some(origin.as_str()) && kind.len() < 20 {
        let d = db(&state)?;
        let mut all = d.setting("perms").unwrap_or_else(|| serde_json::json!({}));
        if !all.is_object() { all = serde_json::json!({}); }
        all[&origin][&kind] = serde_json::json!(if allow { "allow" } else { "deny" });
        d.set_setting("perms", &all)?;
    }
    webext::perm_answer(&app, id, allow);
    Ok(())
}

#[tauri::command]
fn site_cookies(caller: Webview, app: AppHandle, url: String, delete: bool) -> R<()> {
    only_ui(&caller)?;
    let u = url::Url::parse(&url).map_err(|_| "Geçersiz adres".to_string())?;
    if !matches!(u.scheme(), "http" | "https") { return Err("Geçersiz adres".into()); }
    webext::site_cookies(&app, url, delete);
    Ok(())
}

#[tauri::command]
fn dialog_answer(caller: Webview, app: AppHandle, id: u64, ok: bool, text: String) -> R<()> {
    only_ui(&caller)?;
    webext::dialog_answer(&app, id, ok, text);
    Ok(())
}

#[tauri::command]
fn auth_answer(caller: Webview, app: AppHandle, id: u64, ok: bool, user: String, pass: String) -> R<()> {
    only_ui(&caller)?;
    webext::auth_answer(&app, id, ok, user, pass);
    Ok(())
}

#[tauri::command]
fn pw_answer(caller: Webview, app: AppHandle, id: u64, save: bool) -> R<()> {
    only_ui(&caller)?;
    webext::pw_answer(&app, id, save);
    Ok(())
}

#[tauri::command]
fn tab_print(caller: Webview, app: AppHandle, label: String) -> R<()> {
    only_ui(&caller)?;
    browser::print(&app, &label)
}

#[tauri::command]
fn site_scheme(caller: Webview, app: AppHandle, scheme: String) -> R<()> {
    only_ui(&caller)?;
    webext::set_scheme(&app, &scheme);
    Ok(())
}

#[tauri::command]
fn find_in_page(caller: Webview, app: AppHandle, label: String, text: String, back: bool) -> R<()> {
    only_ui(&caller)?;
    if text.len() > 500 { return Err("Çok uzun".into()); }
    browser::find(&app, &label, &text, back)
}

/// Fareyle secili metin (Linux'un ikinci panosu): yeni sekme dugmesine orta tikla acilir
#[tauri::command]
fn primary_text(caller: Webview, app: AppHandle) -> R<Option<String>> {
    only_ui(&caller)?;
    #[cfg(target_os = "linux")]
    return Ok(sys::primary_text(&app));
    #[cfg(not(target_os = "linux"))]
    { let _ = app; Ok(None) }
}

#[tauri::command]
fn open_default_apps(caller: Webview, app: AppHandle) -> R<()> {
    only_ui(&caller)?;
    #[cfg(target_os = "linux")]
    { let _ = app; sys::open_default_apps() }
    #[cfg(not(target_os = "linux"))]
    app.opener()
        .open_url("ms-settings:defaultapps?registeredAppUser=Frost%20Browser", None::<&str>)
        .map_err(|e| e.to_string())
}

fn main() {
    #[cfg(target_os = "linux")]
    sys::prepare();
    tauri::Builder::default()
        // Ikinci kez acilinca (or. baska uygulamada link tiklandi) adresi acik pencereye gonder
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if let Some((label, w)) = wins::last(app) {
                match action_from_args(&args) {
                    Some("window") => {
                        // Pencere acmak ana dongunun surmesini bekler: ayri is parcaciginda
                        let app = app.clone();
                        std::thread::spawn(move || { if let Err(e) = wins::open(&app, Some(&w), None, None) { diag::log(&e); } });
                        return;
                    }
                    Some("private") => { let _ = app.emit_to(label.as_str(), "open-tab", serde_json::json!({ "url": "", "private": true })); }
                    _ => {}
                }
                for url in urls_from_args(&args) {
                    let _ = app.emit_to(label.as_str(), "open-tab", serde_json::json!({ "url": url, "private": false }));
                }
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        // Eklentinin sayfalara ekledigi tiklama betigi kapali: target=_blank linkleri onu yakalayip sessizce yutuyordu.
        // Yeni pencere istekleri on_new_window ile Frost sekmesinde acilir.
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            diag::init(dir.clone());
            let database = match Db::open(&dir.join("frost.db")) {
                Ok(d) => d,
                Err(err) => {
                    // Bozuk veritabani: yedekleyip temiz bir tane ac, kullaniciyi bos ekranla birakma
                    eprintln!("{err}");
                    let _ = std::fs::rename(dir.join("frost.db"), dir.join(format!("frost.db.bozuk-{}", db::now_ms())));
                    Db::open(&dir.join("frost.db")).map_err(std::io::Error::other)?
                }
            };
            // Proxy (ayarlarda girilen adres) acilista okunur; tum WebView2'ler ayni ayarla baslamali
            let proxy = if database.setting("proxyOn").and_then(|v| v.as_bool()).unwrap_or(false) {
                database.setting_str("proxy").and_then(|s| browser::parse_proxy(&s))
            } else if UNBLOCK && database.setting("unblock").and_then(|v| v.as_bool()).unwrap_or(false) {
                match unblock::start() {
                    Ok(port) => browser::parse_proxy(&format!("http://127.0.0.1:{port}")),
                    Err(e) => { diag::log(&format!("engelli siteler yardimcisi baslamadi: {e}")); None }
                }
            } else { None };
            let _ = browser::PROXY.set(proxy.clone());
            if let Some(on) = database.setting("adblock").and_then(|v| v.as_bool()) { adblock::set_enabled(on); }
            browser::SIMPLE.store(database.setting_str("perfMode").as_deref() == Some("sade"), std::sync::atomic::Ordering::Relaxed);
            if let Some(on) = database.setting("popupBlock").and_then(|v| v.as_bool()) { adblock::POPUPS.store(on, std::sync::atomic::Ordering::Relaxed); }
            if let Some(on) = database.setting("cookieBanners").and_then(|v| v.as_bool()) { adblock::COOKIE_BANNERS.store(on, std::sync::atomic::Ordering::Relaxed); }
            game::ENABLED.store(database.setting("gameMode").and_then(|v| v.as_bool()).unwrap_or(true), std::sync::atomic::Ordering::Relaxed);
            app.manage(AppState { db: Mutex::new(database), private: Mutex::new(HashSet::new()) });
            let mut main = tauri::WebviewWindowBuilder::from_config(app.handle(), &app.config().app.windows[0])?
                .additional_browser_args(&browser::browser_args());
            #[cfg(target_os = "linux")]
            { main = main.extensions_path(browser::os::extension_dir()); }
            if let Some(p) = proxy { main = main.proxy_url(p); }
            let main = main.build()?;
            // Arayuz basit bir sayfa: WebView2'den onbelleklerini kucuk tutmasini iste (gorunurken de gecerli)
            browser::low_memory_ui(main.as_ref());
            #[cfg(target_os = "linux")]
            browser::os::setup_ui(main.as_ref());
            #[cfg(target_os = "linux")]
            webext::load_filter(app.handle());
            game::start(app.handle());
            updates::watch(app.handle());
            Ok(())
        })
        .on_window_event(wins::on_event)
        .invoke_handler(tauri::generate_handler![
            tab_create, tab_navigate, resolve_input, tab_action, tab_show, tab_close, tab_zoom,
            settings_get, settings_set, pick_download_dir,
            bookmarks_list, bookmark_add, bookmark_update, bookmark_remove, bookmarks_import_html,
            history_list, top_sites, history_remove, closed_push, closed_pop, closed_list, closed_remove,
            downloads_list, download_action, downloads_folder, window_new, window_boot, session_save, tab_drop, tab_adopt, drag_ghost, clear_data, import_detect, import_run,
            startup_urls, startup_action, platform, primary_text, open_default_apps, perm_answer, site_cookies, find_in_page, dialog_answer, auth_answer, pw_answer, tab_print, site_scheme, passwords_import, passwords_count, passwords_clear, perf_memory, perf_suspend, tab_suspend, update_check, update_install, diag_open, tab_state, tab_pip, tab_reader, tab_snapshot, copy_link, hidden_sites, hidden_remove, screen_tick, screen_get, screen_clear, tab_scroll, tab_memory, tab_capture, open_path
        ])
        .run(tauri::generate_context!())
        .expect("Frost başlatılamadı");
}
