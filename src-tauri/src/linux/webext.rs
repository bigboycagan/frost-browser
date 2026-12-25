//! webext.rs'in Linux karsiligi: ayni islevler WebKitGTK ile. Sag tik menusu, sayfa sorulari, izinler, hata sayfalari,
//! gizlenen ogeler, reklam suzgeci, cerezler.

use crate::browser::os::{self, view, with, WORLD};
use crate::{diag, passwords, wins, AppState};
use gtk::prelude::*;
use gtk::{gio, glib};
use glib::translate::ToGlibPtr;
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use tauri::{AppHandle, Manager};
use javascriptcore::ValueExt;
use webkit2gtk::*;
use webkit2gtk::PrintOperationExt as _;

struct Menu { label: String, link: Option<String>, image: Option<String>, text: Option<String>, stock: HashMap<i32, (gio::Action, Option<glib::Variant>)> }
struct PermWait { request: PermissionRequest, label: String, origin: String, left: Vec<&'static str> }
struct Hidden { origin: String, list: Vec<(String, String)>, script: UserScript }

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(1) };
    static PENDING: RefCell<HashMap<u64, PermWait>> = RefCell::new(HashMap::new());
    static DIALOGS: RefCell<HashMap<u64, (String, ScriptDialog)>> = RefCell::new(HashMap::new());
    static AUTHS: RefCell<HashMap<u64, (String, AuthenticationRequest)>> = RefCell::new(HashMap::new());
    static MENUS: RefCell<HashMap<u64, Menu>> = RefCell::new(HashMap::new());
    static HIDDEN: RefCell<HashMap<String, Hidden>> = RefCell::new(HashMap::new());
    // Kaydedilmeyi bekleyen sifre arayuze hic gonderilmez, burada bekler
    static PW_OFFERS: RefCell<HashMap<u64, (String, String, String)>> = RefCell::new(HashMap::new());
    static CONTEXTS: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
    static FILTER: RefCell<Option<Filter>> = const { RefCell::new(None) };
}
fn next_id() -> u64 { NEXT.with(|n| { let v = n.get(); n.set(v + 1); v }) }

#[derive(Serialize, Clone)]
struct NetError { label: String, kind: &'static str, url: String }
#[derive(Serialize, Clone)]
struct PermAsk { id: u64, label: String, origin: String, kind: &'static str }
#[derive(Serialize, Clone)]
struct DialogAsk { id: u64, label: String, kind: &'static str, host: String, message: String, value: String }

fn host_of(url: &str) -> String { url::Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default() }
fn english(app: &AppHandle) -> bool { app.state::<AppState>().db.lock().ok().and_then(|d| d.setting_str("lang")).as_deref() == Some("en") }

pub fn attach(v: &WebView, app: AppHandle, label: String) {
    if let Some(ctx) = v.context() { attach_context(&ctx, &app); }
    context_menu(v, &app, &label);
    dialogs(v, &app, &label);
    loading(v, &app, &label);
    state(v, &app, &label);
    let (a, l) = (app.clone(), label.clone());
    v.connect_permission_request(move |v, r| permission(&a, &l, v, r));
    v.connect_web_process_terminated(move |v, why| {
        os::thaw(&label);
        if why == WebProcessTerminationReason::TerminatedByApi { return; }
        diag::log(&format!("sayfa islemi bitti: {why:?}"));
        wins::emit_tab(&app, &label, "net-error", NetError { label: label.clone(), kind: "crash", url: v.uri().map(|u| u.to_string()).unwrap_or_default() });
    });
}

/// Oturum (normal ya da gizli sekmeninki) basina bir kez
fn attach_context(ctx: &WebContext, app: &AppHandle) {
    let key = ctx.as_ptr() as usize;
    if !CONTEXTS.with(|c| c.borrow_mut().insert(key)) { return; }
    ctx.add_weak_ref_notify_local(move || CONTEXTS.with(|c| { c.borrow_mut().remove(&key); }));
    crate::downloads::attach(ctx, app.clone());
    // Site simgeleri: gizli oturumda diske yazilmaz
    if !ctx.is_ephemeral() {
        if let Ok(dir) = app.path().app_cache_dir() { ctx.set_favicon_database_directory(Some(&dir.join("icons").to_string_lossy())); }
    }
    ctx.set_spell_checking_enabled(true);
    ctx.set_spell_checking_languages(&["tr_TR", "en_US"]);
    let a = app.clone();
    ctx.connect_initialize_notification_permissions(move |ctx| {
        let all = a.state::<AppState>().db.lock().ok().and_then(|d| d.setting("perms")).unwrap_or_default();
        let pick = |want: &str| -> Vec<SecurityOrigin> {
            all.as_object().into_iter().flatten().filter(|(_, v)| v["notifications"] == want).map(|(o, _)| SecurityOrigin::for_uri(o)).collect()
        };
        let (yes, no) = (pick("allow"), pick("deny"));
        ctx.initialize_notification_permissions(&yes.iter().collect::<Vec<_>>(), &no.iter().collect::<Vec<_>>());
    });
}

/// Sekme yok oldu: bekleyen sorulari birak
pub fn gone(_: &AppHandle, label: &str) {
    MENUS.with(|m| m.borrow_mut().retain(|_, x| x.label != label));
    HIDDEN.with(|m| { m.borrow_mut().remove(label); });
    // Birakilan nesneler sinyal yollayabilir: once listeden cikarilir, sonra dusurulur
    let d: Vec<_> = DIALOGS.with(|m| { let mut m = m.borrow_mut(); let ids: Vec<u64> = m.iter().filter(|(_, x)| x.0 == label).map(|(i, _)| *i).collect(); ids.iter().filter_map(|i| m.remove(i)).collect() });
    let a: Vec<_> = AUTHS.with(|m| { let mut m = m.borrow_mut(); let ids: Vec<u64> = m.iter().filter(|(_, x)| x.0 == label).map(|(i, _)| *i).collect(); ids.iter().filter_map(|i| m.remove(i)).collect() });
    let p: Vec<_> = PENDING.with(|m| { let mut m = m.borrow_mut(); let ids: Vec<u64> = m.iter().filter(|(_, x)| x.label == label).map(|(i, _)| *i).collect(); ids.iter().filter_map(|i| m.remove(i)).collect() });
    drop((d, a, p));
}

// ---------------- Sag tik menusu ----------------

/// Menudeki Frost ogeleri (sayfa betigi HIDE_ELEMENT'i numarasindan tanir; -1: menu kapandi)
const COPY_LINK: i32 = -100;
const HIDE_ELEMENT: i32 = -101;
const OPEN_LINK: i32 = 1;
const SAVE_LINK: i32 = 2;
const OPEN_IMAGE: i32 = 3;
const SAVE_IMAGE: i32 = 4;
const COPY_IMAGE_URL: i32 = 5;
const SEARCH: i32 = 6;
const BACK: i32 = 7;
const FORWARD: i32 = 8;
const RELOAD: i32 = 9;
const PRINT: i32 = 10;
const CUT: i32 = 11;
const COPY: i32 = 12;
const PASTE: i32 = 13;
const PASTE_PLAIN: i32 = 14;
const SELECT_ALL: i32 = 15;
const UNDO: i32 = 16;
const REDO: i32 = 17;
const PRIVATE_LINK: i32 = 18;
/// Motorun kendi ogeleri (yazim onerileri, resmi kopyala, ogeyi incele)
const STOCK: i32 = 100;

fn context_menu(v: &WebView, app: &AppHandle, label: &str) {
    let (app, label) = (app.clone(), label.to_string());
    // Secili metin sayfadan ayrica istenir; menu onunla birlikte acilir
    v.connect_context_menu(move |v, menu, ev, hit| {
        let en = english(&app);
        let tr = |t: &'static str, e: &'static str| if en { e } else { t };
        let link = hit.context_is_link().then(|| hit.link_uri()).flatten().map(|s| s.to_string()).filter(|s| s.starts_with("http"));
        let image = hit.context_is_image().then(|| hit.image_uri()).flatten().map(|s| s.to_string());
        let (selected, editable) = (hit.context_is_selection(), hit.context_is_editable());
        let mut items: Vec<serde_json::Value> = Vec::new();
        let mut stock = HashMap::new();
        let item = |label: &str, cmd: i32, on: bool, kbd: &str| serde_json::json!({ "label": label, "cmd": cmd, "on": on, "kbd": kbd });
        let sep = || serde_json::json!({ "sep": true });
        let mut engine = |action: &[ContextMenuAction], name: Option<&str>, items: &mut Vec<serde_json::Value>| {
            for it in menu.items() {
                if !action.contains(&it.stock_action()) { continue; }
                let Some(g) = it.gaction() else { continue };
                // Yazim onerisinde ogenin adi onerilen kelimedir
                let text = name.map(str::to_owned).or_else(|| title_of(&it)).unwrap_or_default();
                if text.is_empty() { continue; }
                let cmd = STOCK + stock.len() as i32;
                items.push(item(&text, cmd, g.is_enabled(), ""));
                stock.insert(cmd, (g, target_of(&it)));
            }
        };
        if editable { engine(&[ContextMenuAction::SpellingGuess], None, &mut items); }
        if !items.is_empty() { items.push(sep()); }
        if link.is_some() {
            items.push(item(tr("Bağlantıyı yeni sekmede aç", "Open link in new tab"), OPEN_LINK, true, ""));
            items.push(item(tr("Bağlantıyı gizli sekmede aç", "Open link in private tab"), PRIVATE_LINK, true, ""));
            items.push(item(tr("Bağlantıyı kopyala", "Copy link"), COPY_LINK, true, ""));
            items.push(item(tr("Bağlantıyı indir", "Download link"), SAVE_LINK, true, ""));
            items.push(sep());
        }
        if image.is_some() {
            let web = image.as_deref().is_some_and(|u| u.starts_with("http"));
            items.push(item(tr("Resmi yeni sekmede aç", "Open image in new tab"), OPEN_IMAGE, web, ""));
            items.push(item(tr("Resmi indir", "Download image"), SAVE_IMAGE, web, ""));
            engine(&[ContextMenuAction::CopyImageToClipboard], Some(tr("Resmi kopyala", "Copy image")), &mut items);
            items.push(item(tr("Resim adresini kopyala", "Copy image address"), COPY_IMAGE_URL, web, ""));
            items.push(sep());
        }
        if editable {
            items.push(item(tr("Geri al", "Undo"), UNDO, true, "Ctrl+Z"));
            items.push(item(tr("Yinele", "Redo"), REDO, true, "Ctrl+Shift+Z"));
            items.push(sep());
            items.push(item(tr("Kes", "Cut"), CUT, selected, "Ctrl+X"));
            items.push(item(tr("Kopyala", "Copy"), COPY, selected, "Ctrl+C"));
            items.push(item(tr("Yapıştır", "Paste"), PASTE, true, "Ctrl+V"));
            items.push(item(tr("Düz metin olarak yapıştır", "Paste as plain text"), PASTE_PLAIN, true, ""));
            items.push(item(tr("Tümünü seç", "Select all"), SELECT_ALL, true, "Ctrl+A"));
            items.push(sep());
        } else if selected {
            items.push(item(tr("Kopyala", "Copy"), COPY, true, "Ctrl+C"));
            items.push(item(tr("Seçili metni ara", "Search for selection"), SEARCH, true, ""));
            items.push(sep());
        } else if link.is_none() && image.is_none() {
            items.push(item(tr("Geri", "Back"), BACK, v.can_go_back(), "Alt+←"));
            items.push(item(tr("İleri", "Forward"), FORWARD, v.can_go_forward(), "Alt+→"));
            items.push(item(tr("Yenile", "Reload"), RELOAD, true, "Ctrl+R"));
            items.push(item(tr("Yazdır", "Print"), PRINT, true, "Ctrl+P"));
            items.push(sep());
        }
        if !editable { items.push(item(tr("Bu öğeyi gizle", "Hide this element"), HIDE_ELEMENT, true, "")); }
        if cfg!(debug_assertions) { engine(&[ContextMenuAction::InspectElement], Some(tr("Öğeyi incele", "Inspect element")), &mut items); }
        while items.last().is_some_and(|x| x.get("sep").is_some()) { items.pop(); }
        let id = next_id();
        MENUS.with(|m| {
            let mut m = m.borrow_mut();
            m.retain(|_, x| x.label != label);
            m.insert(id, Menu { label: label.clone(), link, image, text: None, stock });
        });
        let k = v.scale_factor() as f64;
        let (x, y) = ev.coords().unwrap_or((-1.0, -1.0));
        let js = format!("(() => {{ window.__frostMenu?.({}, {id}, {}, {}); return String(getSelection() || '').slice(0, 500); }})()", serde_json::Value::Array(items), x * k, y * k);
        v.evaluate_javascript(&js, Some(WORLD), None, None::<&gio::Cancellable>, move |r| {
            if let Ok(s) = r { MENUS.with(|m| if let Some(m) = m.borrow_mut().get_mut(&id) { m.text = Some(js_string(&s)); }); }
        });
        true
    });
}

// webkit2gtk paketi 2.52'nin bu iki islevini henuz sarmiyor
fn title_of(it: &ContextMenuItem) -> Option<String> {
    let s: Option<glib::GString> = unsafe { glib::translate::from_glib_none(webkit2gtk_sys::webkit_context_menu_item_get_title(it.to_glib_none().0)) };
    s.map(|s| s.to_string())
}
fn target_of(it: &ContextMenuItem) -> Option<glib::Variant> {
    unsafe { glib::translate::from_glib_none(webkit2gtk_sys::webkit_context_menu_item_get_gaction_target(it.to_glib_none().0)) }
}

pub fn menu_pick(app: &AppHandle, label: &str, id: u64, cmd: i32, v: &serde_json::Value) {
    // Menu gercekten acik degilse hicbir sey yapilmaz
    let Some(menu) = MENUS.with(|m| { let mut m = m.borrow_mut(); if m.get(&id).is_some_and(|x| x.label == label) { m.remove(&id) } else { None } }) else { return };
    let Some(view) = view(label) else { return };
    let private = crate::browser::is_private(app, label);
    let open = |url: String, private: bool| wins::emit_tab(app, label, "open-tab", serde_json::json!({ "url": url, "private": private, "background": true }));
    let safe = |u: &Option<String>| u.as_deref().and_then(|u| url::Url::parse(u).ok()).filter(crate::urls::is_tab_safe).map(|u| u.to_string());
    let edit = |c: &str| view.execute_editing_command(c);
    match cmd {
        OPEN_LINK => if let Some(u) = safe(&menu.link) { open(u, private) },
        PRIVATE_LINK => if let Some(u) = safe(&menu.link) { open(u, true) },
        OPEN_IMAGE => if let Some(u) = safe(&menu.image) { open(u, private) },
        SAVE_LINK => if let Some(u) = safe(&menu.link) { view.download_uri(&u); },
        SAVE_IMAGE => if let Some(u) = safe(&menu.image) { view.download_uri(&u); },
        COPY_LINK => if let Some(u) = &menu.link { clipboard(&crate::urls::strip_tracking(u)); },
        COPY_IMAGE_URL => if let Some(u) = &menu.image { clipboard(u); },
        SEARCH => if let Some(q) = menu.text.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
            let engine = app.state::<AppState>().db.lock().ok().and_then(|d| d.setting_str("searchEngine")).unwrap_or_else(|| "google".into());
            wins::emit_tab(app, label, "open-tab", serde_json::json!({ "url": crate::urls::search_url(&engine, q).to_string(), "private": private }));
        },
        BACK => view.go_back(),
        FORWARD => view.go_forward(),
        RELOAD => view.reload(),
        PRINT => print_view(&view),
        CUT => edit("Cut"),
        COPY => edit("Copy"),
        PASTE => edit("Paste"),
        PASTE_PLAIN => edit("PasteAsPlainText"),
        SELECT_ALL => edit("SelectAll"),
        UNDO => edit("Undo"),
        REDO => edit("Redo"),
        HIDE_ELEMENT => {
            let (Some(sel), Some(path)) = (v["sel"].as_str(), v["path"].as_str()) else { return };
            if sel.is_empty() || sel.len() > 600 || path.len() > 2000 { return; }
            let Some(origin) = view.uri().and_then(|u| passwords::origin_of(&u)) else { return };
            let extra = Some((path.to_string(), sel.to_string()));
            if private { return apply_hidden(&view, app, extra); }
            let id = app.state::<AppState>().db.lock().map_err(|e| e.to_string()).and_then(|d| d.hidden_add(&origin, path, sel));
            prepare_hidden(&view, app, label, Some(origin));
            apply_hidden(&view, app, extra);
            if let Ok(id) = id { wins::emit_tab(app, label, "page-msg", serde_json::json!({ "label": label, "kind": "hidden", "value": id.to_string() })); }
        }
        c => if let Some((a, target)) = menu.stock.get(&c) { a.activate(target.as_ref()); },
    }
}

fn clipboard(text: &str) { gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_text(text); }
pub fn copy_text(app: &AppHandle, text: &str) -> Result<(), String> {
    let text = text.to_string();
    app.run_on_main_thread(move || clipboard(&text)).map_err(|e| e.to_string())
}

// ---------------- Sayfa sorulari: alert/confirm/prompt, sifre isteyen siteler ----------------

fn dialogs(v: &WebView, app: &AppHandle, label: &str) {
    let (a, l) = (app.clone(), label.to_string());
    v.connect_script_dialog(move |v, d| {
        let kind = match d.dialog_type() {
            ScriptDialogType::Alert => "alert", ScriptDialogType::Confirm => "confirm", ScriptDialogType::Prompt => "prompt", _ => "leave",
        };
        let id = next_id();
        let cut = |s: Option<glib::GString>, n: usize| s.map(|s| s.chars().take(n).collect::<String>()).unwrap_or_default();
        let value = if kind == "prompt" { cut(d.prompt_get_default_text(), 500) } else { String::new() };
        let ask = DialogAsk { id, label: l.clone(), kind, host: host_of(&v.uri().unwrap_or_default()), message: cut(d.message(), 2000), value };
        DIALOGS.with(|m| m.borrow_mut().insert(id, (l.clone(), d.clone())));
        wins::emit_tab(&a, &l, "frost-dialog", ask);
        true
    });
    let (a, l) = (app.clone(), label.to_string());
    v.connect_authenticate(move |_, r| {
        let id = next_id();
        AUTHS.with(|m| m.borrow_mut().insert(id, (l.clone(), r.clone())));
        wins::emit_tab(&a, &l, "frost-dialog", DialogAsk { id, label: l.clone(), kind: "auth", host: r.host().map(|h| h.to_string()).unwrap_or_default(), message: String::new(), value: String::new() });
        true
    });
}

pub fn dialog_answer(app: &AppHandle, id: u64, ok: bool, text: String) {
    let _ = app.run_on_main_thread(move || {
        let Some((_, d)) = DIALOGS.with(|m| m.borrow_mut().remove(&id)) else { return };
        match d.dialog_type() {
            ScriptDialogType::Confirm | ScriptDialogType::BeforeUnloadConfirm => d.confirm_set_confirmed(ok),
            ScriptDialogType::Prompt if ok => d.prompt_set_text(&text),
            _ => {}
        }
        d.close();
    });
}

pub fn auth_answer(app: &AppHandle, id: u64, ok: bool, user: String, pass: String) {
    let _ = app.run_on_main_thread(move || {
        let Some((_, r)) = AUTHS.with(|m| m.borrow_mut().remove(&id)) else { return };
        if !ok { return r.cancel(); }
        let c = Credential::new(&user, &pass, CredentialPersistence::ForSession);
        unsafe { webkit2gtk_sys::webkit_authentication_request_authenticate(r.to_glib_none().0, mut_ptr(&c)); }
    });
}

fn mut_ptr(c: &Credential) -> *mut webkit2gtk_sys::WebKitCredential { let p: *const _ = c.to_glib_none().0; p as *mut _ }

// ---------------- Yukleme, hatalar, sayfa durumu ----------------

fn loading(v: &WebView, app: &AppHandle, label: &str) {
    let tell = {
        let (a, l) = (app.clone(), label.to_string());
        move |kind: &str, url: &str| wins::emit_tab(&a, &l, "tab-event", serde_json::json!({ "label": l, "kind": kind, "url": url, "title": "" }))
    };
    // Bu yukleme hatayla bitti mi, sunucunun cevap kodu ne?
    let failed = Rc::new(Cell::new(false));
    let status = Rc::new(Cell::new(0u32));

    let st = status.clone();
    let (pa, pl) = (app.clone(), label.to_string());
    v.connect_decide_policy(move |_, d, kind| {
        if kind != PolicyDecisionType::Response { return false; }
        let Some(r) = d.dynamic_cast_ref::<ResponsePolicyDecision>() else { return false };
        let resp = r.response();
        let attached = resp.as_ref().and_then(|x| x.http_headers()).and_then(|h| h.one("Content-Disposition")).is_some_and(|c| c.trim_start().to_ascii_lowercase().starts_with("attachment"));
        // Motorun gosteremedigi dosyalar (zip, kurulum paketi...) indirilir
        let shown = r.is_mime_type_supported() || resp.as_ref().is_none_or(|x| x.status_code() >= 400 || x.mime_type().is_none_or(|m| m.is_empty()));
        if attached || !shown { d.download(); return true; }
        // Govdesi gosterilemeyen hata cevabi: sayfa sessizce acilmamis gibi kalmasin
        if !r.is_mime_type_supported() && r.is_main_frame_main_resource() {
            d.ignore();
            wins::emit_tab(&pa, &pl, "net-error", NetError { label: pl.clone(), kind: "server", url: r.request().and_then(|x| x.uri()).map(|u| u.to_string()).unwrap_or_default() });
            return true;
        }
        if r.is_main_frame_main_resource() { st.set(resp.map(|x| x.status_code()).unwrap_or(0)); }
        false
    });

    let (a, l, f, st, t) = (app.clone(), label.to_string(), failed.clone(), status.clone(), tell.clone());
    v.connect_load_changed(move |v, ev| {
        let url = v.uri().map(|u| u.to_string()).unwrap_or_default();
        match ev {
            LoadEvent::Started => { f.set(false); st.set(0); prepare_hidden(v, &a, &l, passwords::origin_of(&url)); }
            LoadEvent::Redirected => prepare_hidden(v, &a, &l, passwords::origin_of(&url)),
            LoadEvent::Committed => { prepare_hidden(v, &a, &l, passwords::origin_of(&url)); apply_hidden(v, &a, None); }
            LoadEvent::Finished if !f.get() => {
                t("ok", &url);
                // Govdesi bos hata cevabi bembeyaz sayfa birakir: Frost aciklasin
                if st.get() < 400 { return; }
                let (a, l) = (a.clone(), l.clone());
                v.evaluate_javascript("!document.body || (!document.body.children.length && !document.body.textContent.trim())", Some(WORLD), None, None::<&gio::Cancellable>, move |r| {
                    if r.is_ok_and(|x| x.to_boolean()) { wins::emit_tab(&a, &l, "net-error", NetError { label: l.clone(), kind: "server", url }); }
                });
            }
            _ => {}
        }
    });

    let (a, l, f) = (app.clone(), label.to_string(), failed.clone());
    v.connect_load_failed(move |v, _, url, e| {
        f.set(true);
        let Some(kind) = error_kind(e) else {
            // Iptal ya da indirmeye donen baglanti: acik sayfa yerinde kalir
            tell("stopped", &v.uri().unwrap_or_default());
            return true;
        };
        diag::log(&format!("sayfa acilamadi: {} {}", e.domain().as_str(), kind));
        wins::emit_tab(&a, &l, "net-error", NetError { label: l.clone(), kind, url: url.to_string() });
        true
    });
    let (a, l) = (app.clone(), label.to_string());
    v.connect_load_failed_with_tls_errors(move |_, url, _, _| {
        failed.set(true);
        wins::emit_tab(&a, &l, "net-error", NetError { label: l.clone(), kind: "cert", url: url.to_string() });
        true
    });
}

/// None: hata sayilmaz (kullanici durdurdu, baglanti indirmeye dondu)
fn error_kind(e: &glib::Error) -> Option<&'static str> {
    if e.matches(NetworkError::Cancelled) || e.matches(PolicyError::FrameLoadInterruptedByPolicyChange) || e.matches(gio::IOErrorEnum::Cancelled) { return None; }
    let online = gio::NetworkMonitor::default().is_network_available();
    Some(if e.matches(gio::ResolverError::NotFound) || e.matches(gio::ResolverError::TemporaryFailure) || e.matches(gio::IOErrorEnum::HostNotFound) { if online { "notfound" } else { "offline" } }
        else if e.matches(gio::IOErrorEnum::TimedOut) { "timeout" }
        else if e.matches(gio::IOErrorEnum::NetworkUnreachable) { "offline" }
        else if e.domain().as_str().starts_with("g-tls-error") { "cert" }
        else { "refused" })
}

fn state(v: &WebView, app: &AppHandle, label: &str) {
    let ev = |kind: &'static str| {
        let (a, l) = (app.clone(), label.to_string());
        move |url: &str, title: &str| wins::emit_tab(&a, &l, "tab-event", serde_json::json!({ "label": l, "kind": kind, "url": url, "title": title }))
    };
    // Sayfa ici gecis (YouTube gibi): adres degisir, yukleme baslamaz
    let (send, a, l) = (ev("source"), app.clone(), label.to_string());
    v.connect_uri_notify(move |v| {
        if v.is_loading() { return; }
        let url = v.uri().map(|u| u.to_string()).unwrap_or_default();
        // Yeni bir sayfaya gecis de once adresi degistirir; hangisi oldugu bir sonraki turda bellidir
        let (send, a, l, me) = (send.clone(), a.clone(), l.clone(), v.downgrade());
        glib::idle_add_local_once(move || {
            let Some(v) = me.upgrade() else { return };
            if v.is_loading() || v.uri().as_deref() != Some(&url) { return; }
            if !crate::browser::is_private(&a, &l) && url.starts_with("http") && !url.contains('#') && !url.contains("/maps/") {
                if let Ok(d) = a.state::<AppState>().db.lock() { let _ = d.history_add(&url, ""); }
            }
            send(&url, "");
            apply_hidden(&v, &a, None);
        });
    });
    if let Some(list) = v.back_forward_list() {
        let (send, me) = (ev("nav"), v.downgrade());
        list.connect_local("changed", true, move |_| {
            if let Some(v) = me.upgrade() { send("", &format!("{}{}", v.can_go_back() as u8, v.can_go_forward() as u8)); }
            None
        });
    }
    let send = ev("audio");
    v.connect_is_playing_audio_notify(move |v| send("", if v.is_playing_audio() { "1" } else { "0" }));
    let send = ev("icon");
    v.connect_favicon_notify(move |v| {
        let Some(url) = v.uri() else { return };
        let icon = v.context().and_then(|c| c.favicon_database()).and_then(|d| d.favicon_uri(&url));
        if let Some(i) = icon { send(&i, ""); }
    });
}

// ---------------- Site izinleri ----------------

/// Kayitli karar: Some(true) izin, Some(false) engel
fn stored(app: &AppHandle, origin: &str, kind: &str) -> Option<bool> {
    let state = app.state::<AppState>();
    let v = state.db.lock().ok()?.setting("perms")?;
    v.get(origin)?.get(kind)?.as_str().map(|s| s == "allow")
}

fn permission(app: &AppHandle, label: &str, v: &WebView, r: &PermissionRequest) -> bool {
    let kinds: Vec<&'static str> = if let Some(m) = r.dynamic_cast_ref::<UserMediaPermissionRequest>() {
        // Ekran paylasiminda hangi pencerenin gosterilecegini masaustu portali kendisi sorar
        [(m.is_for_video_device(), "camera"), (m.is_for_audio_device(), "microphone")].into_iter().filter(|(on, _)| *on).map(|(_, k)| k).collect()
    } else if r.is::<GeolocationPermissionRequest>() { vec!["location"] }
    else if r.is::<NotificationPermissionRequest>() { vec!["notifications"] }
    else if r.is::<PointerLockPermissionRequest>() || r.is::<MediaKeySystemPermissionRequest>() { r.allow(); return true }
    else if r.is::<DeviceInfoPermissionRequest>() {
        // Aygit listesi (gorusme siteleri): yalnizca kamera ya da mikrofona izin verilmis sitede
        let ok = v.uri().and_then(|u| passwords::origin_of(&u)).is_some_and(|o| stored(app, &o, "camera") == Some(true) || stored(app, &o, "microphone") == Some(true));
        if ok { r.allow() } else { r.deny() }
        return true;
    }
    else if r.type_().name() == "WebKitClipboardPermissionRequest" { vec!["clipboard"] }
    else { r.deny(); return true };
    let Some(origin) = v.uri().and_then(|u| passwords::origin_of(&u)) else { r.deny(); return true };
    ask_next(app, PermWait { request: r.clone(), label: label.into(), origin, left: kinds });
    true
}

/// Kamera ve mikrofon tek istekte gelebilir: sirayla sorulur, hepsine izin cikarsa istek kabul edilir
fn ask_next(app: &AppHandle, mut w: PermWait) {
    while let Some(kind) = w.left.first().copied() {
        match stored(app, &w.origin, kind) {
            Some(true) => { w.left.remove(0); }
            Some(false) => return w.request.deny(),
            None => {
                let id = next_id();
                let ask = PermAsk { id, label: w.label.clone(), origin: w.origin.clone(), kind };
                let label = w.label.clone();
                PENDING.with(|m| m.borrow_mut().insert(id, w));
                return wins::emit_tab(app, &label, "perm-ask", ask);
            }
        }
    }
    w.request.allow();
}

pub fn perm_answer(app: &AppHandle, id: u64, allow: bool) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(mut w) = PENDING.with(|m| m.borrow_mut().remove(&id)) else { return };
        if !allow { return w.request.deny(); }
        w.left.remove(0);
        ask_next(&a, w);
    });
}

// ---------------- Cerezler, temizleme ----------------

fn data_manager(app: &AppHandle, f: impl FnOnce(WebsiteDataManager) + Send + 'static) {
    if let Some(wv) = wins::any_webview(app) { with(&wv, move |v| if let Some(m) = v.website_data_manager() { f(m) }); }
}

/// Sitenin cerez sayisi (cookies-count olayi) ya da silme (delete=true)
pub fn site_cookies(app: &AppHandle, url: String, delete: bool) {
    let a = app.clone();
    data_manager(app, move |m| {
        let Some(jar) = m.cookie_manager() else { return };
        let j = jar.clone();
        let u = url.clone();
        jar.cookies(&url, None::<&gio::Cancellable>, move |list| {
            let list = list.unwrap_or_default();
            let n = if delete { 0 } else { list.len() };
            if delete { for mut c in list { j.delete_cookie(&mut c, None::<&gio::Cancellable>, |_| {}); } }
            wins::emit_all(&a, "cookies-count", serde_json::json!({ "url": u, "count": n }));
        });
    });
}

/// Onbellek ve/veya cerezleri ayri ayri temizler
pub fn clear(app: &AppHandle, cache: bool, cookies: bool) {
    let mut kinds = WebsiteDataTypes::empty();
    if cache { kinds |= WebsiteDataTypes::DISK_CACHE | WebsiteDataTypes::MEMORY_CACHE | WebsiteDataTypes::DOM_CACHE; }
    if cookies { kinds |= WebsiteDataTypes::COOKIES; }
    if kinds.is_empty() { return; }
    data_manager(app, move |m| m.clear(kinds, glib::TimeSpan(0), None::<&gio::Cancellable>, |r| if let Err(e) = r { diag::log(&format!("temizlenemedi: {e}")); }));
}

// ---------------- Sifre kaydetme ----------------

/// Sayfada giris yapildi: sifreyi bekletir, arayuze sadece site ve kullanici adini sorar
pub fn offer_password(app: &AppHandle, label: &str, origin: String, user: String, pass: String) {
    if pass.is_empty() || pass.len() > 500 || user.len() > 300 { return; }
    let (app, label) = (app.clone(), label.to_string());
    // Cuzdan ilk kez aciliyorsa kullaniciya soru sorabilir: pencere beklemesin
    std::thread::spawn(move || {
        let has = app.state::<AppState>().db.lock().is_ok_and(|d| passwords::has(d.conn(), &origin));
        if has && passwords::unlock().is_ok() && app.state::<AppState>().db.lock().is_ok_and(|d| passwords::is_saved(d.conn(), &origin, &user, &pass)) { return; }
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            let id = next_id();
            let ask = serde_json::json!({ "id": id, "label": label, "host": host_of(&origin), "user": user });
            PW_OFFERS.with(|m| { let mut m = m.borrow_mut(); m.clear(); m.insert(id, (origin, user, pass)); });
            wins::emit_tab(&a, &label, "pw-offer", ask);
        });
    });
}

pub fn pw_answer(app: &AppHandle, id: u64, save: bool) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some((origin, user, pass)) = PW_OFFERS.with(|m| m.borrow_mut().remove(&id)) else { return };
        if !save { return; }
        std::thread::spawn(move || {
            let res = passwords::unlock().and_then(|_| a.state::<AppState>().db.lock().map_err(|e| e.to_string()).and_then(|d| passwords::save(d.conn(), &origin, &user, &pass)));
            // Kaydedilemedigi gizlenmez
            if let Err(e) = res { diag::log(&format!("sifre kaydedilemedi: {e}")); wins::emit_all(&a, "frost-error", e); }
        });
    });
}

// ---------------- Yazdirma, renk duzeni ----------------

fn print_view(v: &WebView) {
    let top = v.toplevel().and_then(|t| t.downcast::<gtk::Window>().ok());
    PrintOperation::new(v).run_dialog(top.as_ref());
}
pub fn print(wv: &tauri::Webview) { with(wv, |v| print_view(&v)); }

/// Sitelerin renk duzeni (prefers-color-scheme): "light", "dark" ya da masaustu ayari
pub fn set_scheme(app: &AppHandle, scheme: &str) {
    let fixed = match scheme { "light" => Some(false), "dark" => Some(true), _ => None };
    let app = app.clone();
    std::thread::spawn(move || {
        let dark = fixed.unwrap_or_else(crate::sys::desktop_is_dark);
        let _ = app.run_on_main_thread(move || if let Some(s) = gtk::Settings::default() { s.set_gtk_application_prefer_dark_theme(dark); });
    });
}

// ---------------- Gizlenen ogeler ----------------

/// Bu sitede gizlenen ogelerin listesini sayfaya verir
fn apply_hidden(v: &WebView, app: &AppHandle, extra: Option<(String, String)>) {
    let Some(origin) = v.uri().and_then(|u| passwords::origin_of(&u)) else { return };
    let mut list = app.state::<AppState>().db.lock().ok().and_then(|d| d.hidden_for(&origin).ok()).unwrap_or_default();
    list.extend(extra);
    if !list.is_empty() { send_hidden(v, &list); }
}
fn send_hidden(v: &WebView, list: &[(String, String)]) {
    os::eval(v, &format!("window.__frostHide && window.__frostHide({})", serde_json::json!(list)));
}

/// Gidilen sitenin gizlenen ogelerini belge betigi olarak kaydeder: sayfa ilk kareyi cizmeden calisir
fn prepare_hidden(v: &WebView, app: &AppHandle, label: &str, origin: Option<String>) {
    let list = origin.as_deref().and_then(|o| app.state::<AppState>().db.lock().ok()?.hidden_for(o).ok()).unwrap_or_default();
    let origin = origin.unwrap_or_default();
    let Some(ucm) = v.user_content_manager() else { return };
    HIDDEN.with(|m| {
        let mut m = m.borrow_mut();
        if m.get(label).map_or(list.is_empty(), |h| h.origin == origin && h.list == list) { return; }
        if let Some(h) = m.remove(label) { ucm.remove_script(&h.script); }
        if list.is_empty() { return; }
        let js = format!("location.origin === {} && window.__frostHide && window.__frostHide({})", serde_json::json!(origin), serde_json::json!(list));
        let script = UserScript::for_world(&js, UserContentInjectedFrames::TopFrame, UserScriptInjectionTime::Start, WORLD, &[], &[]);
        ucm.add_script(&script);
        m.insert(label.to_string(), Hidden { origin, list, script });
    });
}

/// Geri alinca acik sekmeler de guncellenir
pub fn refresh_hidden(app: &AppHandle) {
    for (l, wv) in app.webviews().into_iter().filter(|(l, _)| l.starts_with("tab-")) {
        let app = app.clone();
        with(&wv, move |v| {
            let Some(origin) = v.uri().and_then(|u| passwords::origin_of(&u)) else { return };
            let list = app.state::<AppState>().db.lock().ok().and_then(|d| d.hidden_for(&origin).ok()).unwrap_or_default();
            send_hidden(&v, &list);
            prepare_hidden(&v, &app, &l, Some(origin));
        });
    }
}

// ---------------- Reklam suzgeci ----------------

/// Derlenmis suzgec. Motor listeyi bir kez derler; istekler sayfa isleminde, Frost'a sorulmadan durdurulur.
struct Filter(*mut webkit2gtk_sys::WebKitUserContentFilter);
impl Drop for Filter { fn drop(&mut self) { unsafe { webkit2gtk_sys::webkit_user_content_filter_unref(self.0) } } }
const FILTER_ID: &str = "frost-ads";

/// Acilista cagrilir: listeyi derler, hazir olunca acik sekmelere takar
pub fn load_filter(app: &AppHandle) {
    let Ok(dir) = app.path().app_cache_dir().map(|d| d.join("filters")) else { return };
    let _ = std::fs::create_dir_all(&dir);
    unsafe extern "C" fn done(store: *mut glib::gobject_ffi::GObject, res: *mut gio::ffi::GAsyncResult, data: glib::ffi::gpointer) {
        let app = unsafe { Box::from_raw(data as *mut AppHandle) };
        let mut err = std::ptr::null_mut();
        let f = unsafe { webkit2gtk_sys::webkit_user_content_filter_store_save_finish(store as *mut _, res, &mut err) };
        unsafe { glib::gobject_ffi::g_object_unref(store) };
        if f.is_null() {
            let e: glib::Error = unsafe { glib::translate::from_glib_full(err) };
            return diag::log(&format!("reklam suzgeci derlenemedi: {e}"));
        }
        FILTER.with(|x| *x.borrow_mut() = Some(Filter(f)));
        refresh_filters(&app);
    }
    let rules = glib::Bytes::from_owned(crate::adblock::webkit_rules().into_bytes());
    unsafe {
        let store = webkit2gtk_sys::webkit_user_content_filter_store_new(dir.to_string_lossy().to_glib_none().0);
        webkit2gtk_sys::webkit_user_content_filter_store_save(store, FILTER_ID.to_glib_none().0, rules.to_glib_none().0, std::ptr::null_mut(), Some(done), Box::into_raw(Box::new(app.clone())) as *mut _);
    }
}

pub fn add_filter(ucm: &UserContentManager) {
    ucm.remove_filter_by_id(FILTER_ID);
    if !crate::adblock::enabled() { return; }
    FILTER.with(|f| if let Some(f) = f.borrow().as_ref() { unsafe { webkit2gtk_sys::webkit_user_content_manager_add_filter(ucm.to_glib_none().0, f.0); } });
}

/// Ayar degisti ya da suzgec hazir: acik sekmelere uygula
pub fn refresh_filters(app: &AppHandle) {
    for (_, wv) in app.webviews().into_iter().filter(|(l, _)| l.starts_with("tab-")) {
        with(&wv, |v| if let Some(u) = v.user_content_manager() { add_filter(&u); });
    }
}

// ---------------- Betik calistirma, sekme durumu ----------------

fn js_string(v: &javascriptcore::Value) -> String { v.to_str().to_string() }

/// Betigi calistirir, metin sonucunu gonderir (metin degilse "none")
pub fn evaluate(wv: &tauri::Webview, js: String, _gesture: bool, tx: std::sync::mpsc::Sender<String>) {
    os::thaw(wv.label());
    with(wv, move |v| {
        v.call_async_javascript_function(&format!("return await ({js});"), None, Some(WORLD), None, None::<&gio::Cancellable>, move |r| {
            let text = r.ok().filter(|v| v.is_string()).map(|v| js_string(&v));
            let _ = tx.send(text.unwrap_or_else(|| "none".into()));
        });
    });
}

/// Sekmenin durumu (uyutmadan once): ses caliyor mu, yarim kalmis video, doldurulmus form, kaydirma ve video zamani
pub fn tab_state(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<Option<serde_json::Value>>) {
    os::thaw(wv.label());
    with(wv, move |v| {
        let audio = v.is_playing_audio();
        let js = r#"(() => { try {
  const ms = [...document.querySelectorAll("video,audio")];
  const bg = (m) => m.muted && m.loop; // sessiz donen arka plan videosu
  const playing = ms.some((m) => !m.paused && !m.ended && !bg(m));
  const part = ms.find((m) => !bg(m) && m.currentTime > 1 && !m.ended && (m.duration || 0) > 5);
  const skip = /^(hidden|password|checkbox|radio|search|submit|button|range|color|file)$/i;
  const form = [...document.querySelectorAll("input,textarea")].some((i) => !skip.test(i.type || "") && i.value && i.value !== i.defaultValue)
    || [...document.querySelectorAll("[contenteditable='true'],[contenteditable='']")].some((e) => e.isContentEditable && e.textContent.trim().length > 20);
  return JSON.stringify({ playing, partial: !!part, form, y: Math.round(scrollY), t: part ? Math.floor(part.currentTime) : 0 });
} catch (_) { return "null"; } })()"#;
        v.evaluate_javascript(js, Some(WORLD), None, None::<&gio::Cancellable>, move |r| {
            let mut s = r.ok().and_then(|x| serde_json::from_str::<serde_json::Value>(&js_string(&x)).ok()).filter(|x| x.is_object());
            if let Some(s) = s.as_mut() { s["audio"] = audio.into(); } else if audio { s = Some(serde_json::json!({ "audio": true })); }
            let _ = tx.send(s);
        });
    });
}

/// Bellek gostergesi: WebKitGTK'de her sekmenin kendi islemi vardir, kimlik yerine islem numarasi kullanilir
pub fn frame_id(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<(String, u32)>) {
    let label = wv.label().to_string();
    os::pid_of(wv, move |pid| { let _ = tx.send((label, pid)); });
}
pub fn process_frames(app: &AppHandle, tx: std::sync::mpsc::Sender<Vec<(u32, Vec<u32>)>>) {
    let _ = app;
    let _ = tx.send(os::tree().into_iter().map(|p| (p, vec![p])).collect());
}

/// Pencere degistiren sekmenin o anki durumu
pub fn page_info(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<serde_json::Value>) {
    with(wv, move |v| {
        let s = |x: Option<glib::GString>| x.map(|s| s.to_string()).unwrap_or_default();
        let _ = tx.send(serde_json::json!({ "url": s(v.uri()), "title": s(v.title()), "canBack": v.can_go_back(), "canFwd": v.can_go_forward(), "audio": v.is_playing_audio() }));
    });
}
