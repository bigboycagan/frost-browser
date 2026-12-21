//! WebView2'nin kendi arayuzleriyle yapilan isler (yalnizca Windows):
//! indirme ilerlemesi/duraklatma/devam, site izinleri, site cerezleri, onbellek temizleme.
//! COM nesneleri ana (arayuz) is parcaciginda yasar; komutlar run_on_main_thread ile oraya gecer.

use crate::AppState;
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use tauri::{AppHandle, Emitter, Manager};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{take_pwstr, BytesReceivedChangedEventHandler, ClearBrowsingDataCompletedHandler, DownloadStartingEventHandler,
    GetCookiesCompletedHandler, PermissionRequestedEventHandler, StateChangedEventHandler};
use windows::core::{Interface, HSTRING, PWSTR};

thread_local! {
    static DOWNLOADS: RefCell<HashMap<u64, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<HashMap<u64, (ICoreWebView2PermissionRequestedEventArgs, ICoreWebView2Deferral)>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(1) };
}
fn next_id() -> u64 { NEXT.with(|n| { let v = n.get(); n.set(v + 1); v }) }

#[derive(Serialize, Clone)]
struct DlProgress { id: u64, url: String, path: String, received: i64, total: i64, state: &'static str, risky: bool }

#[derive(Serialize, Clone)]
struct PermAsk { id: u64, label: String, origin: String, kind: &'static str }

/// Calistirilabilir ya da betik dosyalari: indirmede uyari gosterilir
fn risky(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    ["exe", "msi", "bat", "cmd", "com", "scr", "ps1", "vbs", "js", "jse", "wsf", "hta", "jar", "lnk", "reg", "dll", "pif", "cpl"].contains(&ext.as_str())
}

fn perm_name(k: COREWEBVIEW2_PERMISSION_KIND) -> Option<&'static str> {
    Some(match k {
        COREWEBVIEW2_PERMISSION_KIND_CAMERA => "camera",
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => "microphone",
        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => "location",
        COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => "notifications",
        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => "clipboard",
        _ => return None,
    })
}

/// Kayitli karar: Some(true) izin, Some(false) engel
fn stored(app: &AppHandle, origin: &str, kind: &str) -> Option<bool> {
    let state = app.state::<AppState>();
    let v = state.db.lock().ok()?.setting("perms")?;
    v.get(origin)?.get(kind)?.as_str().map(|s| s == "allow")
}

pub unsafe fn attach(core: &ICoreWebView2, app: AppHandle, label: String) {
    let mut token = 0i64;
    // --- Indirmeler
    if let Ok(c4) = core.cast::<ICoreWebView2_4>() {
        let a = app.clone();
        let h = DownloadStartingEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2DownloadStartingEventArgs>| {
            let Some(args) = args else { return Ok(()) };
            let op = args.DownloadOperation()?;
            let id = next_id();
            let mut p = PWSTR::null(); let _ = op.Uri(&mut p); let url = take_pwstr(p);
            let mut p = PWSTR::null(); let _ = op.ResultFilePath(&mut p); let path = take_pwstr(p);
            let is_risky = risky(&path);
            DOWNLOADS.with(|m| m.borrow_mut().insert(id, op.clone()));
            let send = {
                let (a, url, path) = (a.clone(), url.clone(), path.clone());
                move |op: &ICoreWebView2DownloadOperation, state: &'static str| {
                    let (mut rec, mut tot) = (0i64, 0i64);
                    let _ = op.BytesReceived(&mut rec);
                    let _ = op.TotalBytesToReceive(&mut tot);
                    let _ = a.emit_to("main", "dl-progress", DlProgress { id, url: url.clone(), path: path.clone(), received: rec, total: tot, state, risky: is_risky });
                }
            };
            send(&op, "progress");
            let last = Cell::new(std::time::Instant::now());
            let s1 = send.clone();
            let bytes = BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
                // En fazla saniyede 3 guncelleme: islemci ve arayuz yorulmasin
                if last.get().elapsed().as_millis() < 330 { return Ok(()) }
                last.set(std::time::Instant::now());
                if let Some(op) = op { s1(&op, "progress"); }
                Ok(())
            }));
            let mut t = 0i64;
            let _ = op.add_BytesReceivedChanged(&bytes, &mut t);
            let s2 = send.clone();
            let state = StateChangedEventHandler::create(Box::new(move |op, _| {
                let Some(op) = op else { return Ok(()) };
                let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
                let _ = op.State(&mut st);
                let name = match st {
                    COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => "done",
                    COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => {
                        let mut can = windows::core::BOOL::default();
                        let _ = op.CanResume(&mut can);
                        if can.as_bool() { "paused" } else { "failed" }
                    }
                    _ => "progress",
                };
                s2(&op, name);
                if name == "done" || name == "failed" { DOWNLOADS.with(|m| m.borrow_mut().remove(&id)); }
                Ok(())
            }));
            let _ = op.add_StateChanged(&state, &mut t);
            Ok(())
        }));
        let _ = c4.add_DownloadStarting(&h, &mut token);
    }

    // --- Site izinleri: kayitli karar varsa uygula, yoksa arayuze sor
    let a = app.clone();
    let h = PermissionRequestedEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2PermissionRequestedEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
        args.PermissionKind(&mut kind)?;
        let Some(kname) = perm_name(kind) else { return Ok(()) };
        let mut p = PWSTR::null(); args.Uri(&mut p)?;
        let Some(origin) = crate::passwords::origin_of(&take_pwstr(p)) else { return Ok(()) };
        match stored(&a, &origin, kname) {
            Some(allow) => { args.SetState(if allow { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY })?; }
            None => {
                let deferral = args.GetDeferral()?;
                let id = next_id();
                PENDING.with(|m| m.borrow_mut().insert(id, (args.clone(), deferral)));
                let _ = a.emit_to("main", "perm-ask", PermAsk { id, label: label.clone(), origin, kind: kname });
            }
        }
        Ok(())
    }));
    let _ = core.add_PermissionRequested(&h, &mut token);
}

pub fn download_control(app: &AppHandle, id: u64, action: String) {
    let _ = app.run_on_main_thread(move || DOWNLOADS.with(|m| {
        if let Some(op) = m.borrow().get(&id) {
            unsafe {
                let _ = match action.as_str() { "pause" => op.Pause(), "resume" => op.Resume(), _ => op.Cancel() };
            }
        }
    }));
}

pub fn perm_answer(app: &AppHandle, id: u64, allow: bool) {
    let _ = app.run_on_main_thread(move || PENDING.with(|m| {
        if let Some((args, deferral)) = m.borrow_mut().remove(&id) {
            unsafe {
                let _ = args.SetState(if allow { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY });
                let _ = deferral.Complete();
            }
        }
    }));
}

fn with_core(app: &AppHandle, f: impl FnOnce(ICoreWebView2) + Send + 'static) {
    if let Some(wv) = app.get_webview("main") {
        let _ = wv.with_webview(move |pw| unsafe { if let Ok(c) = pw.controller().CoreWebView2() { f(c) } });
    }
}

/// Sitenin cerez sayisi (cookies-count olayi) ya da silme (delete=true)
pub fn site_cookies(app: &AppHandle, url: String, delete: bool) {
    let a = app.clone();
    with_core(app, move |core| unsafe {
        let Ok(mgr) = core.cast::<ICoreWebView2_2>().and_then(|c| c.CookieManager()) else { return };
        let m2 = mgr.clone();
        let u2 = url.clone();
        let done = GetCookiesCompletedHandler::create(Box::new(move |_, list: Option<ICoreWebView2CookieList>| {
            let mut n = 0u32;
            if let Some(list) = list {
                let _ = list.Count(&mut n);
                if delete { for i in 0..n { if let Ok(c) = list.GetValueAtIndex(i) { let _ = m2.DeleteCookie(&c); } } }
            }
            let _ = a.emit_to("main", "cookies-count", serde_json::json!({ "url": u2, "count": if delete { 0 } else { n } }));
            Ok(())
        }));
        let _ = mgr.GetCookies(&HSTRING::from(url.as_str()), &done);
    });
}

/// Onbellek ve/veya cerezleri ayri ayri temizler
pub fn clear(app: &AppHandle, cache: bool, cookies: bool) {
    with_core(app, move |core| unsafe {
        let Ok(profile) = core.cast::<ICoreWebView2_13>().and_then(|c| c.Profile()).and_then(|p| p.cast::<ICoreWebView2Profile2>()) else { return };
        let mut kinds = COREWEBVIEW2_BROWSING_DATA_KINDS(0);
        if cache { kinds = COREWEBVIEW2_BROWSING_DATA_KINDS(kinds.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE.0); }
        if cookies { kinds = COREWEBVIEW2_BROWSING_DATA_KINDS(kinds.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES.0); }
        if kinds.0 == 0 { return }
        let done = ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(())));
        let _ = profile.ClearBrowsingData(kinds, &done);
    });
}
