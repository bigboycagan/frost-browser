//! Kucuk hata kaydi. Yalnizca bu bilgisayarda, uygulama veri klasorunde durur.
//! Gezilen adresler yazilmaz: sadece surum, hata kodlari ve cokmeler.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static PATH: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());

pub fn init(dir: PathBuf) {
    // 0.5.1-0.5.4 kayitlarinda sayfa adresleri vardi: sil
    for old in ["frost-tanilama.txt", "frost-tanilama.eski.txt"] { let _ = std::fs::remove_file(dir.join(old)); }
    let _ = PATH.set(dir.join("frost-kayit.txt"));
    log(&format!("Frost {} basladi", env!("CARGO_PKG_VERSION")));
}

pub fn path() -> Option<PathBuf> { PATH.get().cloned() }

pub fn log(line: &str) {
    let Some(p) = PATH.get() else { return };
    let _g = LOCK.lock();
    if std::fs::metadata(p).map(|m| m.len() > 100_000).unwrap_or(false) { let _ = std::fs::remove_file(p); }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{s} {line}");
    }
}
