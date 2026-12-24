//! Indirmeler: WebView2 indirir, Frost yerini secer, izler, duraklatir ve kaydeder.
//! Tek kaynak burasidir; arayuz pencereleri yalnizca "download" olaylarini cizer.

use crate::{wins, AppState};
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use tauri::{AppHandle, Manager};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{take_pwstr, BytesReceivedChangedEventHandler, DownloadStartingEventHandler, StateChangedEventHandler};
use windows::core::{Interface, BOOL, HSTRING, PWSTR};

/// status: progress | paused | interrupted (devam edebilir) | done | failed | canceled
#[derive(Serialize, Clone)]
pub struct Item {
    pub id: i64, pub url: String, pub path: String, pub status: String,
    pub received: i64, pub total: i64, pub created_at: i64, pub finished_at: Option<i64>,
    pub private: bool, pub risky: bool, pub missing: bool,
    /// Indiren sekme ve onun penceresi (bildirimi yalnizca o pencere gosterir)
    pub label: String, pub window: String,
}

// COM nesneleri ana is parcaciginda yasar
thread_local! { static OPS: RefCell<HashMap<i64, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new()); }
/// Suren indirmeler ve gizli sekmelerin (diske yazilmayan) indirmeleri
static LIVE: LazyLock<Mutex<HashMap<i64, Item>>> = LazyLock::new(Default::default);

fn over(status: &str) -> bool { matches!(status, "done" | "failed" | "canceled") }

/// Calistirilabilir ya da betik dosyalari: acmadan once uyari gosterilir
fn risky(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    ["exe", "msi", "bat", "cmd", "com", "scr", "ps1", "vbs", "js", "jse", "wsf", "hta", "jar", "lnk", "reg", "dll", "pif", "cpl"].contains(&ext.as_str())
}

pub fn dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().db.lock().ok().and_then(|d| d.setting_str("downloadDir")).map(PathBuf::from).filter(|p| p.is_dir())
        .or_else(|| app.path().download_dir().ok()).unwrap_or_else(std::env::temp_dir)
}

/// Var olan ya da su an inen bir dosyanin ustune yazilmaz: "ad (1).zip"
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let busy: Vec<String> = LIVE.lock().map(|m| m.values().filter(|i| !over(&i.status)).map(|i| i.path.to_lowercase()).collect()).unwrap_or_default();
    crate::browser::unique_path(dir, name, |p| p.exists() || busy.contains(&p.display().to_string().to_lowercase()))
}

fn send(app: &AppHandle, item: &Item) { wins::emit_all(app, "download", Item { window: wins::owner(&item.label), ..item.clone() }); }

/// Durumu yazar ve pencerelere bildirir. Biten indirme bir daha degismez.
fn update(app: &AppHandle, id: i64, status: &str, bytes: Option<(i64, i64)>) {
    let item = {
        let Ok(mut m) = LIVE.lock() else { return };
        let Some(i) = m.get_mut(&id).filter(|i| !over(&i.status)) else { return };
        i.status = status.into();
        if let Some((r, t)) = bytes { i.received = r; i.total = t; }
        if over(status) {
            i.finished_at = Some(crate::db::now_ms());
            if status == "done" && i.total <= 0 { i.total = i.received; }
        }
        let item = i.clone();
        if over(status) && !item.private { m.remove(&id); }
        item
    };
    if over(status) && !item.private {
        if let Ok(d) = app.state::<AppState>().db.lock() { let _ = d.download_finish(id, status, item.total.max(0)); }
    }
    send(app, &item);
}

unsafe fn bytes_of(op: &ICoreWebView2DownloadOperation) -> (i64, i64) {
    let (mut r, mut t) = (0i64, 0i64);
    let _ = op.BytesReceived(&mut r);
    let _ = op.TotalBytesToReceive(&mut t);
    (r, t)
}

pub unsafe fn attach(core: &ICoreWebView2, app: AppHandle, label: String) {
    let Ok(c4) = core.cast::<ICoreWebView2_4>() else { return };
    let h = DownloadStartingEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2DownloadStartingEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        // Edge'in indirme penceresi acilmasin: Frost kendi listesinde gosterir
        let _ = args.SetHandled(true);
        let op = args.DownloadOperation()?;
        let mut p = PWSTR::null(); let _ = op.Uri(&mut p); let url = take_pwstr(p);
        let mut p = PWSTR::null(); let _ = args.ResultFilePath(&mut p); let suggested = take_pwstr(p);
        let name = Path::new(&suggested).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let path = free_path(&dir(&app), &name).display().to_string();
        args.SetResultFilePath(&HSTRING::from(path.as_str()))?;

        let private = crate::browser::is_private(&app, &label);
        let row = if private { None } else { app.state::<AppState>().db.lock().ok().and_then(|d| d.download_start(&url, &path).ok()) };
        // Gizli indirme veritabanina yazilmaz, eksi numara alir
        thread_local! { static HIDDEN: Cell<i64> = const { Cell::new(0) }; }
        let id = row.unwrap_or_else(|| HIDDEN.with(|n| { n.set(n.get() - 1); n.get() }));
        let (received, total) = bytes_of(&op);
        let item = Item { id, url, risky: risky(&path), path, status: "progress".into(), received, total, created_at: crate::db::now_ms(), finished_at: None,
            private: id < 0, missing: false, label: label.clone(), window: String::new() };
        if let Ok(mut m) = LIVE.lock() { m.insert(id, item.clone()); }
        OPS.with(|m| m.borrow_mut().insert(id, op.clone()));
        send(&app, &item);

        let (a, last) = (app.clone(), Cell::new(std::time::Instant::now()));
        let on_bytes = BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
            // En fazla saniyede 3 guncelleme: islemci ve arayuz yorulmasin
            if last.get().elapsed().as_millis() < 330 { return Ok(()) }
            last.set(std::time::Instant::now());
            if let Some(op) = op {
                let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
                let _ = op.State(&mut st);
                if st == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS { update(&a, id, "progress", Some(bytes_of(&op))); }
            }
            Ok(())
        }));
        let mut t = 0i64;
        let _ = op.add_BytesReceivedChanged(&on_bytes, &mut t);
        let a = app.clone();
        let on_state = StateChangedEventHandler::create(Box::new(move |op, _| {
            let Some(op) = op else { return Ok(()) };
            let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
            let _ = op.State(&mut st);
            let status = match st {
                COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => "done",
                COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => {
                    let mut why = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
                    let _ = op.InterruptReason(&mut why);
                    let mut can = BOOL::default();
                    let _ = op.CanResume(&mut can);
                    match why {
                        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => "canceled",
                        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => "paused",
                        _ if can.as_bool() => "interrupted",
                        _ => "failed",
                    }
                }
                _ => "progress",
            };
            update(&a, id, status, Some(bytes_of(&op)));
            if over(status) { drop_op(&a, id); }
            Ok(())
        }));
        let _ = op.add_StateChanged(&on_state, &mut t);
        Ok(())
    }));
    let mut token = 0i64;
    let _ = c4.add_DownloadStarting(&h, &mut token);
}

/// Olay isleyicisi calisirken nesnesi silinmesin diye bir sonraki turda birakilir
fn drop_op(app: &AppHandle, id: i64) {
    let app = app.clone();
    std::thread::spawn(move || { let _ = app.run_on_main_thread(move || { OPS.with(|m| m.borrow_mut().remove(&id)); }); });
}

pub fn control(app: &AppHandle, id: i64, action: &str) -> Result<(), String> {
    let (a, action) = (app.clone(), action.to_string());
    app.run_on_main_thread(move || {
        let op = OPS.with(|m| m.borrow().get(&id).cloned());
        unsafe {
            match (action.as_str(), op) {
                ("pause", Some(op)) => { let _ = op.Pause(); }
                ("resume", Some(op)) => { let _ = op.Resume(); }
                // Duraklatilmis indirmede WebView2 "durum degisti" demeyebilir: sonucu Frost yazar
                ("cancel", op) => {
                    if let Some(op) = op { let _ = op.Cancel(); }
                    update(&a, id, "canceled", None);
                    drop_op(&a, id);
                }
                _ => {}
            }
        }
    }).map_err(|e| e.to_string())
}

/// Sekmesi kapanan indirme WebView2 tarafindan iptal edilir
pub fn tab_gone(app: &AppHandle, label: &str) {
    let ids: Vec<i64> = LIVE.lock().map(|m| m.values().filter(|i| i.label == label && !over(&i.status)).map(|i| i.id).collect()).unwrap_or_default();
    for id in ids { update(app, id, "failed", None); drop_op(app, id); }
}

pub fn list(app: &AppHandle) -> Result<Vec<Item>, String> {
    let live = LIVE.lock().map_err(|e| e.to_string())?.clone();
    let rows = app.state::<AppState>().db.lock().map_err(|_| "Veritabanı kilitlendi")?.downloads()?;
    let mut out: Vec<Item> = rows.into_iter().filter(|r| !live.contains_key(&r.id)).map(|r| Item {
        missing: r.status == "done" && !Path::new(&r.path).exists(),
        id: r.id, url: r.url, risky: risky(&r.path), path: r.path, status: r.status, received: r.size, total: r.size,
        created_at: r.created_at, finished_at: r.finished_at, private: false, label: String::new(), window: String::new(),
    }).collect();
    out.extend(live.into_values().map(|mut i| { i.missing = i.status == "done" && !Path::new(&i.path).exists(); i }));
    out.sort_by_key(|i| std::cmp::Reverse((i.created_at, i.id)));
    Ok(out)
}

pub fn path_of(app: &AppHandle, id: i64) -> Result<String, String> {
    if let Some(i) = LIVE.lock().ok().and_then(|m| m.get(&id).cloned()) {
        if i.status != "done" { return Err("İndirme henüz bitmedi".into()); }
        return Ok(i.path);
    }
    Ok(app.state::<AppState>().db.lock().map_err(|_| "Veritabanı kilitlendi")?.download(id)?.ok_or("İndirme bulunamadı")?.path)
}

/// Listeden kaldirir (dosya silinmez). None: biten hepsi
pub fn remove(app: &AppHandle, id: Option<i64>) -> Result<(), String> {
    if let Ok(mut m) = LIVE.lock() { m.retain(|k, i| !over(&i.status) || id.is_some_and(|x| x != *k)); }
    let live: Vec<i64> = LIVE.lock().map(|m| m.keys().copied().collect()).unwrap_or_default();
    {
        let state = app.state::<AppState>();
        let d = state.db.lock().map_err(|_| "Veritabanı kilitlendi")?;
        match id { Some(id) if !live.contains(&id) => d.download_remove(id)?, None => d.downloads_clear()?, _ => {} }
    }
    wins::emit_all(app, "downloads-changed", ());
    Ok(())
}
