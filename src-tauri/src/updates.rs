//! Guncelleme: Windows GitHub'daki son yayinin latest.json dosyasina, Linux kendi kanalina bakar.
//! Acilista, sonra Frost acik kaldikca yarim saatte bir denetler; yeni surum cikinca haber verir.

use crate::{diag, wins, AppState};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

static FOUND: Mutex<Option<Update>> = Mutex::new(None);
static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(serde::Serialize, Clone)]
pub struct Info { version: String, notes: String }

/// Ok(None): guncel. Err: denetlenemedi ("güncel" sanilmasin diye ayri tutulur)
pub async fn check(app: &AppHandle) -> Result<Option<Info>, String> {
    // Imza anahtari yoksa dogrulanamayan dosya kurulmaz
    let has_key = app.config().plugins.0.get("updater").and_then(|u| u.get("pubkey")).and_then(|k| k.as_str()).is_some_and(|k| !k.trim().is_empty());
    if !has_key { return Err("no key".into()); }
    let res = ask(app).await;
    match res {
        Ok(Some(u)) => {
            let info = Info { version: u.version.clone(), notes: u.body.clone().unwrap_or_default() };
            if let Ok(mut f) = FOUND.lock() { *f = Some(u); }
            Ok(Some(info))
        }
        Ok(None) => Ok(None),
        Err(e) => { diag::log(&format!("guncelleme denetlenemedi: {e}")); Err(e) }
    }
}

#[cfg(windows)]
async fn ask(app: &AppHandle) -> Result<Option<Update>, String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    tokio::time::timeout(Duration::from_secs(20), updater.check()).await.map_err(|_| "timeout".to_string()).and_then(|r| r.map_err(|e| e.to_string()))
}

/// Linux surumleri Windows'takilerden ayri cikar. Adresler sirayla denenir: once Frost'un sitesi, olmazsa GitHub'daki "linux" yayini.
/// Eklentinin kendi sirasi kullanilmaz: site JSON yerine bir sayfa dondururse ikinci adrese hic gecmiyor.
#[cfg(target_os = "linux")]
async fn ask(app: &AppHandle) -> Result<Option<Update>, String> {
    let urls: Vec<url::Url> = app.config().plugins.0.get("updater").and_then(|u| u.get("endpoints")).and_then(|e| e.as_array())
        .into_iter().flatten().filter_map(|u| url::Url::parse(u.as_str()?).ok()).collect();
    let mut last = "no endpoint".to_string();
    for u in urls {
        let updater = app.updater_builder().endpoints(vec![u]).and_then(|b| b.build()).map_err(|e| e.to_string())?;
        match tokio::time::timeout(Duration::from_secs(12), updater.check()).await {
            Ok(Ok(found)) => return Ok(found),
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => last = "timeout".into(),
        }
    }
    Err(last)
}

/// Indirir, imzayi dogrular, kurulumu baslatir (Frost kapanip yeni surumle acilir)
pub async fn install(app: &AppHandle) -> Result<(), String> {
    use std::sync::atomic::Ordering::SeqCst;
    #[cfg(target_os = "linux")]
    if crate::sys::managed() { return Err("Bu sistemde Frost, sistem güncellemesiyle yenilenir".into()); }
    let u = FOUND.lock().ok().and_then(|f| f.clone()).ok_or("Güncelleme bulunamadı")?;
    if BUSY.swap(true, SeqCst) { return Ok(()); }
    let (a, mut got, mut last) = (app.clone(), 0usize, std::time::Instant::now());
    let res = u.download_and_install(
        move |n, total| {
            got += n;
            if last.elapsed().as_millis() > 250 {
                last = std::time::Instant::now();
                wins::emit_all(&a, "update-progress", (got as u64, total.unwrap_or(0)));
            }
        },
        || {},
    ).await;
    BUSY.store(false, SeqCst);
    #[cfg(target_os = "linux")]
    crate::browser::os::thaw_all();
    if let Err(e) = res { diag::log(&format!("guncelleme kurulamadi: {e}")); return Err(e.to_string()); }
    app.restart();
}

/// "Sonra" denince o surum bir sure sorulmaz: upSnooze = { version, until }
fn snoozed(app: &AppHandle, version: &str) -> bool {
    let v = app.state::<AppState>().db.lock().ok().and_then(|d| d.setting("upSnooze"));
    v.is_some_and(|v| v["version"] == version && v["until"].as_i64().unwrap_or(0) > crate::db::now_ms())
}

pub fn watch(app: &AppHandle) {
    // Salt okunur sistemlerde (LUK OS) yeni surum sistem guncellemesiyle gelir: Frost kendisi sormaz
    #[cfg(target_os = "linux")]
    if crate::sys::managed() { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut told = String::new();
        let mut wait = Duration::from_secs(8);
        loop {
            tokio::time::sleep(wait).await;
            wait = Duration::from_secs(30 * 60);
            // Ilk kurulum ekraninda araya girilmez
            let ready = app.state::<AppState>().db.lock().ok().and_then(|d| d.setting("firstRunDone")).is_some_and(|v| v == true);
            if !ready || BUSY.load(std::sync::atomic::Ordering::SeqCst) { continue; }
            let Ok(Some(info)) = check(&app).await else { continue };
            if snoozed(&app, &info.version) { continue; }
            wins::emit_all(&app, "update-found", info.clone());
            // Windows bildirimi surum basina bir kez
            if told != info.version { notify(&app, &info.version); told = info.version; }
        }
    });
}

#[cfg(windows)]
fn notify(app: &AppHandle, version: &str) {
    if let Err(e) = toast(app, version) { diag::log(&format!("bildirim gosterilemedi: {e}")); }
}
#[cfg(target_os = "linux")]
fn notify(app: &AppHandle, version: &str) {
    let en = app.state::<AppState>().db.lock().ok().and_then(|d| d.setting_str("lang")).as_deref() == Some("en");
    let (title, body, open, go) = if en { (format!("Frost {version} is out"), "Download it now, it takes a few seconds.", "Open Frost", "Update now") }
        else { (format!("Yeni sürüm var: Frost {version}"), "Hemen indir, birkaç saniye sürer.", "Frost'u aç", "Hemen güncelle") };
    let a = app.clone();
    crate::sys::notify(title, body.into(), (open.into(), go.into()), move |go| {
        let Some((l, w)) = wins::last(&a) else { return };
        let _ = w.unminimize();
        let _ = w.set_focus();
        if go { let _ = a.emit_to(l.as_str(), "update-go", ()); }
    });
}

/// Windows bildirimi. tauri-plugin-notification kullanilmaz: sitelerin kendi Notification'ini degistiriyor.
#[cfg(windows)]
pub fn toast(app: &AppHandle, version: &str) -> windows::core::Result<()> {
    use windows::core::{Interface, HSTRING, IInspectable};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager};
    // Bildirim nesnesi birakilirsa tiklama olayi gelmez
    static KEEP: Mutex<Option<ToastNotification>> = Mutex::new(None);
    let en = app.state::<AppState>().db.lock().ok().and_then(|d| d.setting_str("lang")).as_deref() == Some("en");
    let safe: String = version.chars().filter(|c| c.is_ascii_alphanumeric() || ".-+".contains(*c)).collect();
    let (title, body, go, later) = if en { (format!("Frost {safe} is out"), "Download it now, it takes a few seconds.", "Update now", "Later") }
        else { (format!("Yeni sürüm var: Frost {safe}"), "Hemen indir, birkaç saniye sürer.", "Hemen güncelle", "Sonra") };
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        r#"<toast launch="show"><visual><binding template="ToastGeneric"><text>{title}</text><text>{body}</text></binding></visual><actions><action content="{go}" arguments="update"/><action content="{later}" arguments="dismiss" activationType="system"/></actions><audio silent="true"/></toast>"#
    )))?;
    let n = ToastNotification::CreateToastNotification(&xml)?;
    let a = app.clone();
    n.Activated(&TypedEventHandler::new(move |_, args: windows::core::Ref<IInspectable>| {
        let go = args.as_ref().and_then(|x| x.cast::<ToastActivatedEventArgs>().ok()).and_then(|x| x.Arguments().ok()).is_some_and(|s| s == "update");
        if let Some((l, w)) = wins::last(&a) {
            let _ = w.unminimize();
            let _ = w.set_focus();
            if go { let _ = a.emit_to(l.as_str(), "update-go", ()); }
        }
        Ok(())
    }))?;
    // Kurulum, Baslat kisayoluna uygulama kimligini yazar; bildirim o adla gorunur
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app.config().identifier.as_str()))?.Show(&n)?;
    if let Ok(mut k) = KEEP.lock() { *k = Some(n); }
    Ok(())
}
