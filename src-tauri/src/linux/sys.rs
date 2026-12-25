//! Linux masaustuyle baglantilar: motor ayarlari, varsayilan tarayici, bildirim, sifre anahtari, renk duzeni.

use gtk::glib;
use std::process::Command;
use tauri::AppHandle;
use zbus::blocking::{Connection, MessageIterator};

/// Masaustu dosyasinin adi (com.frost.browser.desktop). Pencereler bu adla gorev cubugundaki simgeye baglanir.
pub const APP_ID: &str = "com.frost.browser";

/// main'in ilk isi: motor baslamadan once
pub fn prepare() {
    // Sayfalar bubblewrap kum havuzunda calisir (WebKitGTK'de bu istege baglidir)
    if std::env::var_os("WEBKIT_FORCE_SANDBOX").is_none() { std::env::set_var("WEBKIT_FORCE_SANDBOX", "1"); }
    glib::set_prgname(Some(APP_ID));
    glib::set_application_name("Frost");
}

/// Fedora Silverblue/Kinoite/Bazzite gibi (LUK OS dahil) sistemlerde /usr salt okunurdur: Frost'u sistem gunceller
pub fn managed() -> bool { std::path::Path::new("/run/ostree-booted").exists() }

/// Takas alani (LUK OS'ta zram) yoksa sayfanin bellegi bosaltilamaz: sekme eskisi gibi kapatilarak uyutulur
pub fn has_swap() -> bool {
    // Test makinesinde takas olmayabilir
    if cfg!(debug_assertions) && std::env::var_os("FROST_COLD").is_some() { return true; }
    std::fs::read_to_string("/proc/meminfo").ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("SwapTotal:").and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok()))).unwrap_or(0) > 0
}

pub fn engine() -> String {
    let (a, b, c) = unsafe { (webkit2gtk_sys::webkit_get_major_version(), webkit2gtk_sys::webkit_get_minor_version(), webkit2gtk_sys::webkit_get_micro_version()) };
    format!("WebKitGTK {a}.{b}.{c}")
}

/// Dagitimin adi: "LUK OS", "Fedora Linux"
pub fn os_name() -> String {
    std::fs::read_to_string("/etc/os-release").ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("NAME=").map(|v| v.trim_matches('"').to_string()))).unwrap_or_else(|| "Linux".into())
}

/// Sistem ayarlarinin varsayilan uygulamalar sayfasi
pub fn open_default_apps() -> Result<(), String> {
    for (cmd, args) in [("systemsettings", &["kcm_componentchooser"][..]), ("gnome-control-center", &["default-apps"]), ("xfce4-mime-settings", &[])] {
        if let Ok(mut c) = Command::new(cmd).args(args).spawn() {
            std::thread::spawn(move || { let _ = c.wait(); });
            return Ok(());
        }
    }
    Err("Sistem ayarları açılamadı. Varsayılan tarayıcıyı sistem ayarlarından seçebilirsin.".into())
}

/// Fareyle secili metin (birincil secim). Ana is parcaciginda okunur.
pub fn primary_text(app: &AppHandle) -> Option<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        gtk::Clipboard::get(&gtk::gdk::SELECTION_PRIMARY).request_text(move |_, t| { let _ = tx.send(t.map(str::to_owned)); });
    }).ok()?;
    let s = rx.recv_timeout(std::time::Duration::from_millis(700)).ok()??;
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty() && s.len() <= 2000).then_some(s)
}

/// Masaustunun renk duzeni (xdg portali: 1 koyu, 2 acik)
pub fn desktop_is_dark() -> bool {
    let read = || -> zbus::Result<u32> {
        let bus = Connection::session()?;
        let m = bus.call_method(Some("org.freedesktop.portal.Desktop"), "/org/freedesktop/portal/desktop", Some("org.freedesktop.portal.Settings"), "ReadOne", &("org.freedesktop.appearance", "color-scheme"))?;
        let v: zbus::zvariant::OwnedValue = m.body().deserialize()?;
        Ok(u32::try_from(v)?)
    };
    read().map(|v| v == 1).unwrap_or(false)
}

/// Masaustu bildirimi; dugmeye basilinca "go" cagrilir. Kapanana kadar is parcacigi bekler.
pub fn notify(title: String, body: String, action: (String, String), go: impl FnOnce(bool) + Send + 'static) {
    std::thread::spawn(move || {
        let run = || -> zbus::Result<Option<bool>> {
            const N: &str = "org.freedesktop.Notifications";
            const P: &str = "/org/freedesktop/Notifications";
            let bus = Connection::session()?;
            let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(N)?.path(P)?.build();
            let signals = MessageIterator::for_match_rule(rule, &bus, None)?;
            let hints = std::collections::HashMap::from([("desktop-entry", zbus::zvariant::Value::from(APP_ID))]);
            let id: u32 = bus.call_method(Some(N), P, Some(N), "Notify", &("Frost", 0u32, APP_ID, &title, &body, vec!["default", action.0.as_str(), "go", action.1.as_str()], hints, -1i32))?.body().deserialize()?;
            for m in signals {
                let m = m?;
                let member = m.header().member().map(|x| x.to_string()).unwrap_or_default();
                if member == "ActionInvoked" {
                    let (i, key): (u32, String) = m.body().deserialize()?;
                    if i == id { return Ok(Some(key == "go")); }
                } else if member == "NotificationClosed" {
                    let (i, _): (u32, u32) = m.body().deserialize()?;
                    if i == id { return Ok(None); }
                }
            }
            Ok(None)
        };
        match run() {
            Ok(Some(update)) => go(update),
            Ok(None) => {}
            Err(e) => crate::diag::log(&format!("bildirim gosterilemedi: {e}")),
        }
    });
}

// ---------------- Sifre anahtari ----------------
//
// Sifreler SQLite'ta AES-256-GCM ile sifreli durur; anahtar masaustunun parola cuzdanindadir (KWallet, GNOME Keyring).
// Cuzdan yoksa sifre kaydedilmez: acik metin hicbir zaman diske yazilmaz.

mod secret {
    use glib::ffi::{gboolean, GError, GHashTable};
    use gtk::{gio, glib};
    use std::ffi::{c_char, c_int, c_void};
    #[repr(C)]
    pub struct Attribute { pub name: *const c_char, pub kind: c_int }
    #[repr(C)]
    pub struct Schema { pub name: *const c_char, pub flags: c_int, pub attributes: [Attribute; 32], pub reserved: c_int, pub reserved1: [*mut c_void; 7] }
    extern "C" {
        pub fn secret_password_storev_sync(schema: *const Schema, attributes: *mut GHashTable, collection: *const c_char, label: *const c_char, password: *const c_char, cancellable: *mut gio::ffi::GCancellable, error: *mut *mut GError) -> gboolean;
        pub fn secret_password_lookupv_sync(schema: *const Schema, attributes: *mut GHashTable, cancellable: *mut gio::ffi::GCancellable, error: *mut *mut GError) -> *mut c_char;
        pub fn secret_password_free(password: *mut c_char);
    }
}

/// Cuzdandaki anahtar; yoksa uretilip oraya konur. Cuzdan kilitliyse kullaniciya sorulur, bu yuzden ana is parcaciginda cagrilmaz.
pub fn wallet_key() -> Result<[u8; 32], String> {
    use glib::translate::{from_glib_full, ToGlibPtr};
    use ring::rand::SecureRandom;
    use std::ptr::null_mut;
    let schema = secret::Schema {
        name: c"com.frost.browser.passwords".as_ptr(), flags: 0,
        attributes: std::array::from_fn(|i| secret::Attribute { name: if i == 0 { c"use".as_ptr() } else { std::ptr::null() }, kind: 0 }),
        reserved: 0, reserved1: [null_mut(); 7],
    };
    let attrs = std::collections::HashMap::from([("use".to_string(), "password-key".to_string())]);
    let fail = |e: *mut glib::ffi::GError| {
        let e: glib::Error = unsafe { from_glib_full(e) };
        crate::diag::log(&format!("parola cuzdani: {e}"));
        "Parola cüzdanı açılamadı. Sistem ayarlarından KWallet ya da GNOME Anahtarlık'ı aç, sonra tekrar dene.".to_string()
    };
    unsafe {
        let mut err = null_mut();
        let found = secret::secret_password_lookupv_sync(&schema, attrs.to_glib_none().0, null_mut(), &mut err);
        if !err.is_null() { return Err(fail(err)); }
        if !found.is_null() {
            let hex = std::ffi::CStr::from_ptr(found).to_string_lossy().into_owned();
            secret::secret_password_free(found);
            return unhex(&hex).ok_or_else(|| "Cüzdandaki Frost anahtarı bozuk".to_string());
        }
        let mut key = [0u8; 32];
        ring::rand::SystemRandom::new().fill(&mut key).map_err(|_| "Anahtar üretilemedi".to_string())?;
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        let ok = secret::secret_password_storev_sync(&schema, attrs.to_glib_none().0, null_mut::<i8>() as *const _, "Frost".to_glib_none().0, hex.to_glib_none().0, null_mut(), &mut err);
        if ok == 0 { return Err(if err.is_null() { "Parola cüzdanı açılamadı".into() } else { fail(err) }); }
        Ok(key)
    }
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() { return None; }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() { *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?; }
    Some(out)
}
