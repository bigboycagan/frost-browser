//! Sekmeler: her sekme ana pencerenin icinde ayri bir WebView2.
//! Arayuz ("main") sekmenin konumunu ve boyutunu bildirir, Rust tarafi
//! WebView2'yi olusturur, gosterir, gizler ve kapatir.

use crate::{db, urls, AppState};
use serde::{Deserialize, Serialize};
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, Url, WebviewUrl};
use tauri_plugin_opener::OpenerExt;

/// Acilista belirlenen proxy (yoksa None). Degisiklik yeniden baslatinca gecerli olur.
pub static PROXY: std::sync::OnceLock<Option<Url>> = std::sync::OnceLock::new();

/// "socks5://host:port" ya da "http://host:port" kabul edilir; sema yoksa http varsayilir.
pub fn parse_proxy(s: &str) -> Option<Url> {
    let s = s.trim();
    let s = if s.contains("://") { s.to_string() } else { format!("http://{s}") };
    let u = Url::parse(&s).ok()?;
    (matches!(u.scheme(), "http" | "socks5") && u.host_str().is_some() && u.port().is_some()).then_some(u)
}

#[derive(Deserialize, Clone, Copy)]
pub struct Bounds { pub x: f64, pub y: f64, pub width: f64, pub height: f64 }

impl Bounds {
    fn rect(self) -> Rect {
        Rect {
            position: LogicalPosition::new(self.x, self.y).into(),
            size: LogicalSize::new(self.width.max(1.0), self.height.max(1.0)).into(),
        }
    }
}

#[derive(Serialize, Clone)]
struct TabEvent { label: String, kind: &'static str, url: String, title: String }

#[derive(Serialize, Clone)]
struct PageCommand { label: String, command: String }

#[derive(Serialize, Clone)]
struct OpenTab { url: String, private: bool }

#[derive(Serialize, Clone)]
struct Notice { kind: &'static str, detail: String }

/// Sayfanin icindeyken de Frost kisayollari calissin diye her sekmeye eklenir.
/// Kisayol yakalaninca var olmayan bir adrese ("frost.invalid") gidilmeye calisilir;
/// Rust bu gezinmeyi iptal edip komutu arayuze iletir. Sayfaya hicbir yetki verilmez.
const SHORTCUT_SCRIPT: &str = r#"
(() => {
  if (window.top !== window) return;
  const send = (c) => { try { location.href = "https://frost.invalid/cmd/" + c; } catch (_) {} };
  addEventListener("keydown", (e) => {
    const k = e.key.toLowerCase();
    let c = null;
    if (e.ctrlKey && e.shiftKey && k === "t") c = "reopen";
    else if (e.ctrlKey && e.shiftKey && k === "n") c = "private";
    else if (e.ctrlKey && e.shiftKey && k === "b") c = "bookmarks";
    else if (e.ctrlKey && e.shiftKey && k === "s") c = "split";
    else if (e.ctrlKey && !e.shiftKey && (k === "t")) c = "newtab";
    else if (e.ctrlKey && !e.shiftKey && (k === "w")) c = "close";
    else if (e.ctrlKey && !e.shiftKey && (k === "l" || k === "k")) c = "address";
    else if (e.ctrlKey && !e.shiftKey && k === "d") c = "bookmark";
    else if (e.ctrlKey && !e.shiftKey && k === "h") c = "history";
    else if (e.ctrlKey && !e.shiftKey && k === "j") c = "downloads";
    else if (e.ctrlKey && k === "tab") c = e.shiftKey ? "prevtab" : "nexttab";
    else if (e.ctrlKey && /^[1-9]$/.test(e.key)) c = "tab" + e.key;
    else if (e.key === "F11") c = "fullscreen";
    else if (e.key === "Escape" && document.fullscreenElement == null) c = "escape";
    else if (e.altKey && k === "home") c = "home";
    if (c) { e.preventDefault(); e.stopPropagation(); send(c); }
  }, true);
})();
"#;

const COMMANDS: &[&str] = &[
    "reopen", "private", "bookmarks", "newtab", "close", "address", "bookmark", "history",
    "downloads", "prevtab", "nexttab", "fullscreen", "escape", "home",
    "split", "tab1", "tab2", "tab3", "tab4", "tab5", "tab6", "tab7", "tab8", "tab9",
];

fn valid_label(label: &str) -> Result<(), String> {
    let ok = label.starts_with("tab-") && label.len() < 40
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if ok { Ok(()) } else { Err("Geçersiz sekme".into()) }
}

fn notify(app: &AppHandle, kind: &'static str, detail: String) {
    let _ = app.emit_to("main", "frost-notice", Notice { kind, detail });
}

fn is_private(app: &AppHandle, label: &str) -> bool {
    app.state::<AppState>().private.lock().map(|s| s.contains(label)).unwrap_or(true)
}

fn unique_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let clean: String = name.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let clean = if clean.trim().is_empty() { "indirme".to_string() } else { clean };
    let candidate = dir.join(&clean);
    if !candidate.exists() { return candidate; }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    (1..1000).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).unwrap_or(candidate)
}

pub fn create(app: &AppHandle, label: &str, url: &str, private: bool, zoom: f64, bounds: Bounds) -> Result<(), String> {
    valid_label(label)?;
    if app.get_webview(label).is_some() { return Ok(()); }
    let url = Url::parse(url).map_err(|_| "Geçersiz adres".to_string())?;
    if !urls::is_tab_safe(&url) { return Err("Bu adres açılamaz".into()); }
    let window = app.get_window("main").ok_or("Pencere bulunamadı")?;
    if private {
        if let Ok(mut set) = app.state::<AppState>().private.lock() { set.insert(label.to_string()); }
    }

    let l = label.to_string();
    let (a1, l1) = (app.clone(), l.clone());
    let (a2, l2) = (app.clone(), l.clone());
    let (a3, l3) = (app.clone(), l.clone());
    let (a4, l4) = (app.clone(), l.clone());

    let mut builder = WebviewBuilder::new(label, WebviewUrl::External(url));
    if let Some(Some(p)) = PROXY.get() { builder = builder.proxy_url(p.clone()); }
    let builder = builder
        .incognito(private)
        .initialization_script(SHORTCUT_SCRIPT)
        .devtools(cfg!(debug_assertions))
        // Dosya surukle-birak sayfanin kendisine gitsin (yukleme alanlari calissin)
        .disable_drag_drop_handler()
        .on_navigation(move |target| {
            if target.host_str() == Some("frost.invalid") {
                let cmd = target.path().trim_start_matches("/cmd/");
                if COMMANDS.contains(&cmd) {
                    let _ = a1.emit_to("main", "page-command", PageCommand { label: l1.clone(), command: cmd.to_string() });
                    if let Some(ui) = a1.get_webview("main") { let _ = ui.set_focus(); }
                }
                return false;
            }
            if urls::is_tab_safe(target) || target.scheme() == "blob" {
                return true;
            }
            match target.scheme() {
                // Bilinen guvenli dis protokoller sistemdeki uygulamayla acilir
                "mailto" | "tel" | "sms" => {
                    let _ = a1.opener().open_url(target.as_str(), None::<&str>);
                    notify(&a1, "external", target.scheme().to_string());
                }
                _ => notify(&a1, "blocked", target.scheme().to_string()),
            }
            false
        })
        .on_page_load(move |_wv, payload| {
            let url = payload.url().to_string();
            let kind = match payload.event() { PageLoadEvent::Started => "loading", PageLoadEvent::Finished => "loaded" };
            let _ = a2.emit_to("main", "tab-event", TabEvent { label: l2.clone(), kind, url: url.clone(), title: String::new() });
            if kind == "loaded" && !is_private(&a2, &l2) && (url.starts_with("http://") || url.starts_with("https://")) {
                if let Ok(d) = a2.state::<AppState>().db.lock() { let _ = d.history_add(&url, ""); }
            }
        })
        .on_document_title_changed(move |wv, title| {
            let url = wv.url().map(|u| u.to_string()).unwrap_or_default();
            if !is_private(&a3, &l3) {
                if let Ok(d) = a3.state::<AppState>().db.lock() { let _ = d.history_set_title(&url, &title); }
            }
            let _ = a3.emit_to("main", "tab-event", TabEvent { label: l3.clone(), kind: "title", url, title });
        })
        .on_new_window(move |target, _features| {
            // Yeni pencere istekleri (target=_blank, window.open) yeni sekmede acilir
            if urls::is_tab_safe(&target) {
                let private = is_private(&a4, &l4);
                let _ = a4.emit_to("main", "open-tab", OpenTab { url: target.to_string(), private });
            }
            NewWindowResponse::Deny
        })
        .on_download({
            let app = app.clone();
            let label = l.clone();
            move |_wv, event| {
                let state = app.state::<AppState>();
                let private = is_private(&app, &label);
                match event {
                    DownloadEvent::Requested { url, destination } => {
                        let dir = state.db.lock().ok()
                            .and_then(|d| d.setting_str("downloadDir"))
                            .map(std::path::PathBuf::from)
                            .filter(|p| p.is_dir())
                            .or_else(|| app.path().download_dir().ok())
                            .unwrap_or_else(std::env::temp_dir);
                        let name = destination.file_name().map(|n| n.to_string_lossy().to_string())
                            .or_else(|| url.path_segments().and_then(|mut s| s.next_back().map(str::to_owned)))
                            .unwrap_or_else(|| "indirme".into());
                        let path = unique_path(&dir, &name);
                        *destination = path.clone();
                        if !private {
                            if let Ok(d) = state.db.lock() {
                                if let Ok(rec) = d.download_start(url.as_str(), &path.display().to_string()) {
                                    let _ = app.emit_to("main", "download", rec);
                                }
                            }
                        } else {
                            let _ = app.emit_to("main", "download", db::Download {
                                id: -1, url: url.to_string(), path: path.display().to_string(),
                                status: "progress".into(), created_at: db::now_ms(), finished_at: None,
                            });
                        }
                        true
                    }
                    DownloadEvent::Finished { url, path, success } => {
                        let p = path.map(|p| p.display().to_string());
                        let rec = if private { None } else {
                            state.db.lock().ok().and_then(|d| d.download_finish(url.as_str(), p.as_deref(), success).ok().flatten())
                        };
                        let rec = rec.unwrap_or(db::Download {
                            id: -1, url: url.to_string(), path: p.unwrap_or_default(),
                            status: if success { "done" } else { "failed" }.into(), created_at: db::now_ms(), finished_at: Some(db::now_ms()),
                        });
                        let _ = app.emit_to("main", "download", rec);
                        true
                    }
                    _ => true,
                }
            }
        });

    let webview = window
        .add_child(builder, LogicalPosition::new(bounds.x, bounds.y), LogicalSize::new(bounds.width.max(1.0), bounds.height.max(1.0)))
        .map_err(|e| format!("Sekme açılamadı (WebView2): {e}"))?;
    if (zoom - 1.0).abs() > f64::EPSILON { let _ = webview.set_zoom(zoom); }
    #[cfg(windows)]
    win::setup(&webview, app.clone(), l);
    Ok(())
}

/// Windows'a ozel WebView2 ayarlari: site tam ekrana gecince haber ver, arka plandaki sekmelerin bellegini azalt.
#[cfg(windows)]
mod win {
    use super::TabEvent;
    use tauri::{AppHandle, Emitter};
    use webview2_com::{take_pwstr, ContainsFullScreenElementChangedEventHandler, WebResourceRequestedEventHandler};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2_19, ICoreWebView2_2, ICoreWebView2WebResourceRequestedEventArgs,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows::core::{w, Interface, PWSTR};

    pub fn setup(wv: &tauri::Webview, app: AppHandle, label: String) {
        let _ = wv.with_webview(move |pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return };

            // Site (or. YouTube) tam ekrana gecince arayuze haber ver
            let handler = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, _| {
                let mut on = windows::core::BOOL::default();
                if let Some(s) = sender { let _ = s.ContainsFullScreenElement(&mut on); }
                let kind = if on.as_bool() { "fullscreen-on" } else { "fullscreen-off" };
                let _ = app.emit_to("main", "tab-event", TabEvent { label: label.clone(), kind, url: String::new(), title: String::new() });
                Ok(())
            }));
            let mut token = 0i64;
            let _ = core.add_ContainsFullScreenElementChanged(&handler, &mut token);

            // Reklam engelleyici: listedeki alan adlarina giden istekleri 403 ile kes
            let Ok(env) = core.cast::<ICoreWebView2_2>().and_then(|c| c.Environment()) else { return };
            let _ = core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
            let blocker = WebResourceRequestedEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2WebResourceRequestedEventArgs>| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Request()?.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                let host = uri.split("://").nth(1).and_then(|r| r.split(['/', ':', '?', '#']).next()).unwrap_or("");
                if crate::adblock::blocks(host) {
                    let resp = env.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?;
                    args.SetResponse(&resp)?;
                }
                Ok(())
            }));
            let _ = core.add_WebResourceRequested(&blocker, &mut token);
        });
    }

    /// Gorunmeyen sekmeler "dusuk bellek" moduna alinir: WebView2 onbellekleri bosaltip RAM'i geri verir.
    pub fn set_low_memory(wv: &tauri::Webview, low: bool) {
        let _ = wv.with_webview(move |pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return };
            if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
                let level = if low { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL };
                let _ = c19.SetMemoryUsageTargetLevel(level);
            }
        });
    }
}

fn tab(app: &AppHandle, label: &str) -> Result<tauri::Webview, String> {
    valid_label(label)?;
    app.get_webview(label).ok_or_else(|| "Sekme bulunamadı".to_string())
}

pub fn navigate(app: &AppHandle, label: &str, url: Url) -> Result<(), String> {
    if !urls::is_tab_safe(&url) { return Err("Bu adres açılamaz".into()); }
    tab(app, label)?.navigate(url).map_err(|e| e.to_string())
}

pub fn action(app: &AppHandle, label: &str, action: &str) -> Result<(), String> {
    let wv = tab(app, label)?;
    let result = match action {
        "back" => wv.eval("history.back()"),
        "forward" => wv.eval("history.forward()"),
        "reload" => wv.reload(),
        "stop" => wv.eval("window.stop()"),
        "focus" => wv.set_focus(),
        _ => return Err("Bilinmeyen işlem".into()),
    };
    result.map_err(|e| e.to_string())
}

/// Yalnizca verilen sekmeyi gosterir, digerlerini gizler. Etiket yoksa hepsi gizlenir
/// (baslangic sayfasi, ayarlar ve komut paneli gibi arayuz ekranlari icin).
/// Etkin sekmeyi (ve Frost Split acikken yanindaki ikinci sekmeyi) gosterir, digerlerini gizler.
pub fn show_only(app: &AppHandle, label: Option<&str>, bounds: Bounds, split: Option<(String, Bounds)>) -> Result<(), String> {
    for (l, wv) in app.webviews() {
        if !l.starts_with("tab-") { continue; }
        let target = if Some(l.as_str()) == label { Some(bounds) }
            else { split.as_ref().filter(|(sl, _)| *sl == l).map(|(_, b)| *b) };
        if let Some(b) = target {
            wv.set_bounds(b.rect()).map_err(|e| e.to_string())?;
            wv.show().map_err(|e| e.to_string())?;
            #[cfg(windows)]
            win::set_low_memory(&wv, false);
        } else {
            let _ = wv.hide();
            #[cfg(windows)]
            win::set_low_memory(&wv, true);
        }
    }
    Ok(())
}

pub fn close(app: &AppHandle, label: &str) -> Result<(), String> {
    valid_label(label)?;
    if let Some(wv) = app.get_webview(label) {
        // WebView2 kaynaklari burada serbest birakilir
        wv.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn zoom(app: &AppHandle, label: &str, factor: f64) -> Result<(), String> {
    tab(app, label)?.set_zoom(factor.clamp(0.25, 5.0)).map_err(|e| e.to_string())
}
