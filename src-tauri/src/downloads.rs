//! Indirmeler: motor (WebView2, Linux'ta WebKitGTK) indirir, Frost yerini secer, izler, duraklatir ve kaydeder.
//! Tek kaynak burasidir; arayuz pencereleri yalnizca "download" olaylarini cizer.

use crate::{wins, AppState};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{LazyLock, Mutex};
use tauri::{AppHandle, Manager};

#[cfg_attr(windows, path = "downloads_win.rs")]
#[cfg_attr(target_os = "linux", path = "linux/downloads.rs")]
mod os;
pub use os::{attach, control, tab_gone};

/// status: progress | paused | interrupted (devam edebilir) | done | failed | canceled
#[derive(Serialize, Clone)]
pub struct Item {
    pub id: i64, pub url: String, pub path: String, pub status: String,
    pub received: i64, pub total: i64, pub created_at: i64, pub finished_at: Option<i64>,
    pub private: bool, pub risky: bool, pub missing: bool,
    /// Indiren sekme ve onun penceresi (bildirimi yalnizca o pencere gosterir)
    pub label: String, pub window: String,
}

/// Suren indirmeler ve gizli sekmelerin (diske yazilmayan) indirmeleri
static LIVE: LazyLock<Mutex<HashMap<i64, Item>>> = LazyLock::new(Default::default);

fn over(status: &str) -> bool { matches!(status, "done" | "failed" | "canceled") }

/// Calistirilabilir ya da betik dosyalari: acmadan once uyari gosterilir
fn risky(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    ["exe", "msi", "bat", "cmd", "com", "scr", "ps1", "vbs", "js", "jse", "wsf", "hta", "jar", "lnk", "reg", "dll", "pif", "cpl",
        #[cfg(target_os = "linux")] "sh", #[cfg(target_os = "linux")] "run", #[cfg(target_os = "linux")] "appimage", #[cfg(target_os = "linux")] "desktop",
        #[cfg(target_os = "linux")] "rpm", #[cfg(target_os = "linux")] "deb", #[cfg(target_os = "linux")] "flatpakref", #[cfg(target_os = "linux")] "py"].contains(&ext.as_str())
}

pub fn dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().db.lock().ok().and_then(|d| d.setting_str("downloadDir")).map(PathBuf::from).filter(|p| p.is_dir())
        .or_else(|| app.path().download_dir().ok())
        // Linux'ta klasor tanimli degilse (user-dirs.dirs yok) ev klasorundeki Downloads kullanilir
        .or_else(|| app.path().home_dir().ok().map(|h| h.join("Downloads"))).unwrap_or_else(std::env::temp_dir)
}

/// Var olan ya da su an inen bir dosyanin ustune yazilmaz: "ad (1).zip"
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let busy: Vec<String> = LIVE.lock().map(|m| m.values().filter(|i| !over(&i.status)).map(|i| i.path.to_lowercase()).collect()).unwrap_or_default();
    crate::browser::unique_path(dir, name, |p| p.exists() || busy.contains(&p.display().to_string().to_lowercase()))
}

fn send(app: &AppHandle, item: &Item) { wins::emit_all(app, "download", Item { window: wins::owner(&item.label), ..item.clone() }); }

/// Yeni indirmeyi listeye yazar ve pencerelere bildirir
fn begin(app: &AppHandle, label: &str, url: String, path: String, (received, total): (i64, i64)) -> i64 {
    let private = crate::browser::is_private(app, label);
    let row = if private { None } else { app.state::<AppState>().db.lock().ok().and_then(|d| d.download_start(&url, &path).ok()) };
    // Gizli indirme veritabanina yazilmaz, eksi numara alir
    static HIDDEN: AtomicI64 = AtomicI64::new(0);
    let id = row.unwrap_or_else(|| HIDDEN.fetch_sub(1, Ordering::Relaxed) - 1);
    let item = Item { id, url, risky: risky(&path), path, status: "progress".into(), received, total, created_at: crate::db::now_ms(), finished_at: None,
        private: id < 0, missing: false, label: label.to_string(), window: String::new() };
    if let Ok(mut m) = LIVE.lock() { m.insert(id, item.clone()); }
    send(app, &item);
    id
}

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
