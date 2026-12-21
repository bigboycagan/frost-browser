//! Kucuk tanilama kaydi: link tiklamalari, gezinme ve yeni pencere olaylari.
//! Sadece bu bilgisayarda, uygulama veri klasorunde frost-tanilama.txt olarak durur (en fazla ~200 KB).
//! Adreslerin yalnizca site ve yol kismi yazilir (sorgu ve # kismi atilir).

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static PATH: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());

pub fn init(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let _ = PATH.set(dir.join("frost-tanilama.txt"));
    log(&format!("--- Frost {} basladi", env!("CARGO_PKG_VERSION")));
}

pub fn path() -> Option<PathBuf> { PATH.get().cloned() }

/// Sorgu ve parcayi atar: kayitta arama kelimeleri ya da oturum anahtarlari olmasin
pub fn short(url: &str) -> String {
    let cut = url.find(['?', '#']).map_or(url, |i| &url[..i]);
    cut.chars().take(160).collect()
}

pub fn log(line: &str) {
    let Some(p) = PATH.get() else { return };
    let _g = LOCK.lock();
    if std::fs::metadata(p).map(|m| m.len() > 200_000).unwrap_or(false) {
        let _ = std::fs::rename(p, p.with_extension("eski.txt"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let _ = writeln!(f, "{ms} {line}");
    }
}
