//! Diger tarayicilardan yer imi ve gecmis aktarma.
//! Chromium tabanlilar (Chrome, Edge, Opera, Opera GX, Brave, Vivaldi) ve Firefox desteklenir.
//! Sifreler diger tarayicinin kasasindan okunmaz: kullanicinin disa aktardigi CSV ile alinir (passwords.rs).

use crate::db::Db;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize, Clone)]
pub struct Source { pub id: String, pub name: String }

#[derive(Serialize, Default)]
pub struct ImportResult { pub bookmarks: usize, pub history: usize }

enum Kind { Chromium, Firefox }

struct Candidate { id: &'static str, name: &'static str, kind: Kind, dirs: Vec<PathBuf> }

fn env_path(key: &str) -> Option<PathBuf> { std::env::var_os(key).map(PathBuf::from) }

fn candidates() -> Vec<Candidate> {
    let mut list = Vec::new();
    #[cfg(windows)]
    {
        let local = env_path("LOCALAPPDATA").unwrap_or_default();
        let roaming = env_path("APPDATA").unwrap_or_default();
        let chromium = |p: &Path| chromium_profiles(p);
        list.push(Candidate { id: "chrome", name: "Google Chrome", kind: Kind::Chromium, dirs: chromium(&local.join(r"Google\Chrome\User Data")) });
        list.push(Candidate { id: "edge", name: "Microsoft Edge", kind: Kind::Chromium, dirs: chromium(&local.join(r"Microsoft\Edge\User Data")) });
        list.push(Candidate { id: "opera", name: "Opera", kind: Kind::Chromium, dirs: chromium(&roaming.join(r"Opera Software\Opera Stable")) });
        list.push(Candidate { id: "operagx", name: "Opera GX", kind: Kind::Chromium, dirs: chromium(&roaming.join(r"Opera Software\Opera GX Stable")) });
        list.push(Candidate { id: "brave", name: "Brave", kind: Kind::Chromium, dirs: chromium(&local.join(r"BraveSoftware\Brave-Browser\User Data")) });
        list.push(Candidate { id: "vivaldi", name: "Vivaldi", kind: Kind::Chromium, dirs: chromium(&local.join(r"Vivaldi\User Data")) });
        list.push(Candidate { id: "firefox", name: "Firefox", kind: Kind::Firefox, dirs: firefox_profiles(&roaming.join(r"Mozilla\Firefox\Profiles")) });
    }
    #[cfg(not(windows))]
    {
        // Dagitim paketi ve Flatpak ayri klasor kullanir: ikisine de bakilir
        let home = env_path("HOME").unwrap_or_default();
        let cfg = env_path("XDG_CONFIG_HOME").filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
        let app = |id: &str| home.join(".var/app").join(id);
        let chromium = |own: &str, flatpak: &str| [cfg.join(own), app(flatpak).join("config").join(own)].iter().flat_map(|p| chromium_profiles(p)).collect::<Vec<_>>();
        list.push(Candidate { id: "chrome", name: "Google Chrome", kind: Kind::Chromium, dirs: chromium("google-chrome", "com.google.Chrome") });
        list.push(Candidate { id: "chromium", name: "Chromium", kind: Kind::Chromium, dirs: chromium("chromium", "org.chromium.Chromium") });
        list.push(Candidate { id: "edge", name: "Microsoft Edge", kind: Kind::Chromium, dirs: chromium("microsoft-edge", "com.microsoft.Edge") });
        list.push(Candidate { id: "opera", name: "Opera", kind: Kind::Chromium, dirs: chromium("opera", "com.opera.Opera") });
        list.push(Candidate { id: "operagx", name: "Opera GX", kind: Kind::Chromium, dirs: chromium("opera-gx", "com.opera.opera-gx") });
        list.push(Candidate { id: "brave", name: "Brave", kind: Kind::Chromium, dirs: chromium("BraveSoftware/Brave-Browser", "com.brave.Browser") });
        list.push(Candidate { id: "vivaldi", name: "Vivaldi", kind: Kind::Chromium, dirs: chromium("vivaldi", "com.vivaldi.Vivaldi") });
        // Yeni Firefox profilini ~/.config altinda acar, eskiler ~/.mozilla'da kalir
        let fox = [cfg.join("mozilla/firefox"), home.join(".mozilla/firefox"), app("org.mozilla.firefox").join("config/mozilla/firefox"), app("org.mozilla.firefox").join(".mozilla/firefox")];
        list.push(Candidate { id: "firefox", name: "Firefox", kind: Kind::Firefox, dirs: fox.iter().flat_map(|p| firefox_profiles(p)).collect() });
    }
    list
}

/// Chromium tabanli tarayicinin tum profilleri (Default, Profile 1, ...; Opera'da klasorun kendisi).
/// En son kullanilan basta.
fn chromium_profiles(root: &Path) -> Vec<PathBuf> {
    let has_data = |d: &Path| ["Bookmarks", "AccountBookmarks", "History"].iter().any(|f| d.join(f).exists());
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::iter::once(root.to_path_buf())
        .chain(std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()))
        .filter(|d| has_data(d))
        .map(|d| {
            let t = ["History", "Bookmarks", "AccountBookmarks"].iter()
                .filter_map(|f| std::fs::metadata(d.join(f)).and_then(|m| m.modified()).ok()).max()
                .unwrap_or(std::time::UNIX_EPOCH);
            (t, d)
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, p)| p).collect()
}

/// En son kullanilan Firefox profili basta olacak sekilde profilleri dondurur.
fn firefox_profiles(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(root)
        .into_iter().flatten().flatten()
        .filter_map(|e| {
            let places = e.path().join("places.sqlite");
            let modified = std::fs::metadata(&places).and_then(|m| m.modified()).ok()?;
            Some((modified, e.path()))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, p)| p).collect()
}

fn profile_dir(c: &Candidate) -> Option<PathBuf> {
    c.dirs.iter().find(|d| match c.kind {
        Kind::Chromium => ["Bookmarks", "AccountBookmarks", "History"].iter().any(|f| d.join(f).exists()),
        Kind::Firefox => d.join("places.sqlite").exists(),
    }).cloned()
}

pub fn detect() -> Vec<Source> {
    candidates().iter().filter(|c| profile_dir(c).is_some())
        .map(|c| Source { id: c.id.into(), name: c.name.into() }).collect()
}

/// Tarayici acikken dosya kilitli olabilir: once gecici bir kopya alinir.
fn open_copy(src: &Path, tmp_dir: &Path, name: &str) -> Result<(Connection, PathBuf), String> {
    let copy = tmp_dir.join(format!("frost-import-{}-{name}", std::process::id()));
    std::fs::copy(src, &copy).map_err(|_| "Dosya okunamadı. Diğer tarayıcıyı kapatıp tekrar dene.".to_string())?;
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", src.display()));
        if side.exists() { let _ = std::fs::copy(&side, format!("{}{suffix}", copy.display())); }
    }
    let conn = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| format!("Dosya açılamadı: {e}"))?;
    Ok((conn, copy))
}

fn cleanup(copy: &Path) {
    let _ = std::fs::remove_file(copy);
    for suffix in ["-wal", "-shm"] { let _ = std::fs::remove_file(format!("{}{suffix}", copy.display())); }
}

fn web_url(u: &str) -> bool { u.starts_with("http://") || u.starts_with("https://") }

fn chromium_bookmarks(dir: &Path, out: &mut Vec<(String, String)>) {
    fn walk(node: &serde_json::Value, out: &mut Vec<(String, String)>) {
        match node.get("type").and_then(|t| t.as_str()) {
            Some("url") => {
                let url = node.get("url").and_then(|u| u.as_str()).unwrap_or("");
                let name = node.get("name").and_then(|u| u.as_str()).unwrap_or(url);
                if web_url(url) { out.push((name.to_string(), url.to_string())); }
            }
            _ => {
                if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
                    for c in children { walk(c, out); }
                }
            }
        }
    }
    // "Bookmarks" yerel, "AccountBookmarks" Google hesabiyla esitlenen yer imleri (yeni Chrome surumleri)
    for file in ["Bookmarks", "AccountBookmarks"] {
        let Ok(bytes) = std::fs::read(dir.join(file)) else { continue };
        let text = String::from_utf8_lossy(&bytes);
        let Ok(json) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { continue };
        if let Some(roots) = json.get("roots").and_then(|r| r.as_object()) {
            for root in roots.values() { walk(root, out); }
        }
    }
}

const HISTORY_LIMIT: i64 = 5000;

pub fn run(db: &Db, id: &str, bookmarks: bool, history: bool, tmp: &Path) -> Result<ImportResult, String> {
    let list = candidates();
    let c = list.iter().find(|c| c.id == id).ok_or("Bilinmeyen tarayıcı")?;
    let dir = profile_dir(c).ok_or("Bu tarayıcının verileri bulunamadı")?;
    let mut result = ImportResult::default();
    let mut marks: Vec<(String, String)> = Vec::new();
    let mut visits: Vec<(String, String, i64)> = Vec::new();

    match c.kind {
        Kind::Chromium => {
            // Yer imleri tum profillerden toplanir, gecmis en son kullanilan profilden alinir
            if bookmarks { for d in &c.dirs { chromium_bookmarks(d, &mut marks); } }
            if history && dir.join("History").exists() {
                let (conn, copy) = open_copy(&dir.join("History"), tmp, "History")?;
                // Chromium zamani: 1601'den beri mikrosaniye
                let mut stmt = conn.prepare(
                    "SELECT url, title, last_visit_time FROM urls WHERE hidden = 0 ORDER BY last_visit_time DESC LIMIT ?1",
                ).map_err(|e| e.to_string())?;
                let rows = stmt.query_map([HISTORY_LIMIT], |r| {
                    let t: i64 = r.get(2)?;
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1).unwrap_or_default(), t / 1000 - 11_644_473_600_000))
                }).map_err(|e| e.to_string())?;
                visits.extend(rows.flatten());
                drop(stmt);
                drop(conn);
                cleanup(&copy);
            }
        }
        Kind::Firefox => {
            let (conn, copy) = open_copy(&dir.join("places.sqlite"), tmp, "places.sqlite")?;
            if bookmarks {
                let mut stmt = conn.prepare(
                    "SELECT COALESCE(b.title, p.title, p.url), p.url FROM moz_bookmarks b JOIN moz_places p ON p.id = b.fk WHERE b.type = 1",
                ).map_err(|e| e.to_string())?;
                let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
                marks.extend(rows.flatten().filter(|(_, u)| web_url(u)));
            }
            if history {
                // Firefox zamani: 1970'ten beri mikrosaniye
                let mut stmt = conn.prepare(
                    "SELECT url, COALESCE(title, ''), last_visit_date FROM moz_places WHERE last_visit_date IS NOT NULL AND hidden = 0 ORDER BY last_visit_date DESC LIMIT ?1",
                ).map_err(|e| e.to_string())?;
                let rows = stmt.query_map([HISTORY_LIMIT], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? / 1000))).map_err(|e| e.to_string())?;
                visits.extend(rows.flatten());
            }
            drop(conn);
            cleanup(&copy);
        }
    }

    let mut seen = std::collections::HashSet::new();
    marks.retain(|(_, u)| seen.insert(u.clone()));
    for (title, url) in &marks {
        if db.bookmark_add(title, url).is_ok() { result.bookmarks += 1; }
    }
    visits.retain(|(u, _, _)| web_url(u));
    visits.reverse(); // eskiden yeniye
    result.history = db.history_import(&visits)?;
    Ok(result)
}
