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
    GetCookiesCompletedHandler, NavigationCompletedEventHandler, ContextMenuRequestedEventHandler, ContentLoadingEventHandler, NavigationStartingEventHandler, AddScriptToExecuteOnDocumentCreatedCompletedHandler, DOMContentLoadedEventHandler, ExecuteScriptCompletedHandler, GetProcessExtendedInfosCompletedHandler, ScriptDialogOpeningEventHandler, BasicAuthenticationRequestedEventHandler,  PermissionRequestedEventHandler, ProcessFailedEventHandler, StateChangedEventHandler};
use windows::core::{Interface, HSTRING, PWSTR};

thread_local! {
    static DOWNLOADS: RefCell<HashMap<u64, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<HashMap<u64, (ICoreWebView2PermissionRequestedEventArgs, ICoreWebView2Deferral)>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u64> = const { Cell::new(1) };
    static DIALOGS: RefCell<HashMap<u64, (ICoreWebView2ScriptDialogOpeningEventArgs, ICoreWebView2Deferral)>> = RefCell::new(HashMap::new());
    static AUTHS: RefCell<HashMap<u64, (ICoreWebView2BasicAuthenticationRequestedEventArgs, ICoreWebView2Deferral)>> = RefCell::new(HashMap::new());
    // Kaydedilmeyi bekleyen sifre arayuze hic gonderilmez, burada bekler
    static MENUS: RefCell<HashMap<u64, (ICoreWebView2ContextMenuRequestedEventArgs, ICoreWebView2Deferral)>> = RefCell::new(HashMap::new());
    // Sekme basina kayitli "gizlenen ogeler" betigi: sayfa ilk kareyi cizmeden calisir
    static HIDDEN: RefCell<HashMap<String, HiddenScript>> = RefCell::new(HashMap::new());
    static PW_OFFERS: RefCell<HashMap<u64, (String, String, String)>> = RefCell::new(HashMap::new());
}
fn next_id() -> u64 { NEXT.with(|n| { let v = n.get(); n.set(v + 1); v }) }

#[derive(Serialize, Clone)]
struct DlProgress { id: u64, label: String, url: String, path: String, received: i64, total: i64, state: &'static str, risky: bool }

#[derive(Serialize, Clone)]
struct NetError { label: String, kind: &'static str, url: String }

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

#[derive(Serialize, Clone)]
struct DialogAsk { id: u64, label: String, kind: &'static str, host: String, message: String, value: String }

pub unsafe fn attach(core: &ICoreWebView2, app: AppHandle, label: String) {
    let mut token = 0i64;
    apply_scheme(core);
    // Linkin uzerine gelince cikan Edge adres balonu kapali; Frost'unki sayfa betiginde
    if let Ok(st) = core.Settings() { let _ = st.SetIsStatusBarEnabled(false); }
    // Sag tik menusu: WebView2'nin kendi ogeleri (yapistir, yazim denetimi dahil) Frost gorunumunde cizilir
    if let Ok(c11) = core.cast::<ICoreWebView2_11>() {
        let am = app.clone();
        let menu = ContextMenuRequestedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, args: Option<ICoreWebView2ContextMenuRequestedEventArgs>| {
            let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
            let list = args.MenuItems()?;
            let mut n = 0u32; list.Count(&mut n)?;
            let mut items = Vec::new();
            let mut inspect = None;
            let mut editable = windows::core::BOOL::default();
            if let Ok(t) = args.ContextMenuTarget() { let _ = t.IsEditable(&mut editable); }
            for i in 0..n {
                let Ok(it) = list.GetValueAtIndex(i) else { continue };
                let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default(); let _ = it.Kind(&mut kind);
                if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR { items.push(serde_json::json!({ "sep": true })); continue; }
                if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU { continue; }
                let mut p = PWSTR::null(); let _ = it.Label(&mut p);
                let label = take_pwstr(p).replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&");
                let mut cmd = 0i32; let _ = it.CommandId(&mut cmd);
                let mut p = PWSTR::null(); let _ = it.Name(&mut p);
                match take_pwstr(p).as_str() { "copyLinkLocation" => cmd = COPY_LINK, "inspectElement" => inspect = Some(items.len()), _ => {} }
                let mut en = windows::core::BOOL::default(); let _ = it.IsEnabled(&mut en);
                let mut p = PWSTR::null(); let _ = it.ShortcutKeyDescription(&mut p);
                items.push(serde_json::json!({ "label": label, "cmd": cmd, "on": en.as_bool(), "kbd": take_pwstr(p) }));
            }
            while items.last().is_some_and(|x| x.get("sep").is_some()) { items.pop(); }
            if items.is_empty() { return Ok(()) }
            if !editable.as_bool() {
                let en = am.state::<AppState>().db.lock().ok().and_then(|d| d.setting_str("lang")).as_deref() == Some("en");
                let hide = serde_json::json!({ "label": if en { "Hide this element" } else { "Bu öğeyi gizle" }, "cmd": HIDE_ELEMENT, "on": true, "kbd": "" });
                match inspect { Some(i) => items.insert(i, hide), None => { items.push(serde_json::json!({ "sep": true })); items.push(hide); } }
            }
            args.SetHandled(true)?;
            let deferral = args.GetDeferral()?;
            let id = next_id();
            // Onceki menu hala aciksa once onu bitir (bitmeyen erteleme sayfanin tiklamalarini yutar)
            let old: Vec<u64> = MENUS.with(|m| m.borrow().keys().copied().collect());
            for o in old { menu_select(o, -1); }
            MENUS.with(|m| { m.borrow_mut().insert(id, (args.clone(), deferral)); });
            let mut pt = windows::Win32::Foundation::POINT::default(); let _ = args.Location(&mut pt);
            let js = format!("window.__frostMenu ? (window.__frostMenu({}, {id}, {}, {}), true) : false", serde_json::Value::Array(items), pt.x, pt.y);
            // Sayfada Frost betigi yoksa (yukleniyor, ozel sayfa) menu acilamaz: ertelemeyi hemen bitir
            let done = ExecuteScriptCompletedHandler::create(Box::new(move |err, res| {
                if err.is_err() || res != "true" { menu_select(id, -1); }
                Ok(())
            }));
            if sender.ExecuteScript(&HSTRING::from(js), &done).is_err() { menu_select(id, -1); }
            Ok(())
        }));
        let _ = c11.add_ContextMenuRequested(&menu, &mut token);
    }
    // --- Edge'in kendi pencereleri yerine Frost'unkiler: alert/confirm/prompt ve sifre isteyen siteler
    if let Ok(st) = core.Settings() {
        let _ = st.SetAreDefaultScriptDialogsEnabled(false);
        // Edge'in sifre kaydet balonu ve otomatik doldurma listesi kapali; Frost kendi kasasini kullanir
        if let Ok(st4) = st.cast::<ICoreWebView2Settings4>() {
            let _ = st4.SetIsPasswordAutosaveEnabled(false);
            let _ = st4.SetIsGeneralAutofillEnabled(false);
        }
    }
    let (a, l) = (app.clone(), label.clone());
    let dlg = ScriptDialogOpeningEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2ScriptDialogOpeningEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        let mut k = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
        args.Kind(&mut k)?;
        let kind = match k {
            COREWEBVIEW2_SCRIPT_DIALOG_KIND_ALERT => "alert",
            COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM => "confirm",
            COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT => "prompt",
            _ => "leave",
        };
        let mut p = PWSTR::null(); args.Uri(&mut p)?; let uri = take_pwstr(p);
        let mut p = PWSTR::null(); args.Message(&mut p)?; let message = take_pwstr(p);
        let mut p = PWSTR::null(); args.DefaultText(&mut p)?; let value = take_pwstr(p);
        let host = url::Url::parse(&uri).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
        let deferral = args.GetDeferral()?;
        let id = next_id();
        DIALOGS.with(|m| m.borrow_mut().insert(id, (args.clone(), deferral)));
        let _ = a.emit_to("main", "frost-dialog", DialogAsk { id, label: l.clone(), kind, host, message: message.chars().take(2000).collect(), value: value.chars().take(500).collect() });
        Ok(())
    }));
    let _ = core.add_ScriptDialogOpening(&dlg, &mut token);
    if let Ok(c10) = core.cast::<ICoreWebView2_10>() {
        let (a, l) = (app.clone(), label.clone());
        let auth = BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2BasicAuthenticationRequestedEventArgs>| {
            let Some(args) = args else { return Ok(()) };
            let mut p = PWSTR::null(); args.Uri(&mut p)?; let uri = take_pwstr(p);
            let host = url::Url::parse(&uri).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
            let deferral = args.GetDeferral()?;
            let id = next_id();
            AUTHS.with(|m| m.borrow_mut().insert(id, (args.clone(), deferral)));
            let _ = a.emit_to("main", "frost-dialog", DialogAsk { id, label: l.clone(), kind: "auth", host, message: String::new(), value: String::new() });
            Ok(())
        }));
        let _ = c10.add_BasicAuthenticationRequested(&auth, &mut token);
    }
    // --- Edge'in kendi hata sayfasi yerine Frost'un sayfasi (logo/marka gorunmez)
    if let Ok(st) = core.Settings() { let _ = st.SetIsBuiltInErrorPageEnabled(false); }
    let (a, l) = (app.clone(), label.clone());
    let nav = NavigationCompletedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, args: Option<ICoreWebView2NavigationCompletedEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        let mut ok = windows::core::BOOL::default();
        args.IsSuccess(&mut ok)?;
        let mut url = String::new();
        if let Some(s) = &sender { let mut p = PWSTR::null(); if s.Source(&mut p).is_ok() { url = take_pwstr(p); } }
        let tell = |kind: &str| { let _ = a.emit_to("main", "tab-event", serde_json::json!({ "label": l, "kind": kind, "url": url, "title": "" })); };
        if ok.as_bool() { tell("ok"); return Ok(()) }
        let mut st = COREWEBVIEW2_WEB_ERROR_STATUS::default();
        args.WebErrorStatus(&mut st)?;
        // Sunucu cevap verdiyse (404, 403 dogrulama sayfasi...) sitenin kendi sayfasi gosterilir, Frost'unki degil
        if let Ok(a2) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
            let mut code = 0i32;
            if a2.HttpStatusCode(&mut code).is_ok() && code >= 400 {
                tell("ok");
                // Govdesi bos hata cevabi bembeyaz sayfa birakir: Frost aciklasin
                if let Some(core) = &sender {
                    let (a, l, url) = (a.clone(), l.clone(), url.clone());
                    let done = ExecuteScriptCompletedHandler::create(Box::new(move |err, res| {
                        if err.is_ok() && res == "true" { let _ = a.emit_to("main", "net-error", NetError { label: l.clone(), kind: "server", url: url.clone() }); }
                        Ok(())
                    }));
                    let _ = core.ExecuteScript(&HSTRING::from("location.protocol === 'chrome-error:' || !document.body || (!document.body.children.length && !document.body.textContent.trim())"), &done);
                }
                return Ok(());
            }
        }
        if !matches!(st.0, 0 | 9 | 14) { crate::diag::log(&format!("sayfa acilamadi: hata {}", st.0)); }
        let kind = match st.0 {
            // bilinmeyen / yarida kesildi (indirmeye donen linkler) / iptal: acik sayfa yerinde kalir
            0 | 9 | 14 => { tell("stopped"); return Ok(()) }
            1..=5 => "cert",
            7 => "timeout",
            11 => "offline",
            13 => "notfound",
            17 | 18 => "auth",
            _ => "refused",
        };
        let _ = a.emit_to("main", "net-error", NetError { label: l.clone(), kind, url });
        Ok(())
    }));
    let _ = core.add_NavigationCompleted(&nav, &mut token);
    // Sayfa ici gecisler (YouTube gibi tek sayfa siteler): adres, geri/ileri durumu ve site ikonu arayuze bildirilir
    let ev = |kind: &'static str| {
        let (a, l) = (app.clone(), label.clone());
        move |url: String, title: String| { let _ = a.emit_to("main", "tab-event", serde_json::json!({ "label": l, "kind": kind, "url": url, "title": title })); }
    };
    // Gizlenen ogeler: sayfa cizilmeden once, garanti icin icerik hazir olunca bir daha
    let (ac, lc) = (app.clone(), label.clone());
    let starting = NavigationStartingEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, args: Option<ICoreWebView2NavigationStartingEventArgs>| {
        if let (Some(c), Some(args)) = (sender, args) {
            let mut p = PWSTR::null(); args.Uri(&mut p)?;
            prepare_hidden(&c, &ac, &lc, crate::passwords::origin_of(&take_pwstr(p)));
        }
        Ok(())
    }));
    let _ = core.add_NavigationStarting(&starting, &mut token);
    let ac = app.clone();
    let loading = ContentLoadingEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, _| {
        if let Some(c) = sender { apply_hidden(&c, &ac, None); }
        Ok(())
    }));
    let _ = core.add_ContentLoading(&loading, &mut token);
    if let Ok(c2) = core.cast::<ICoreWebView2_2>() {
        let ac = app.clone();
        let ready = DOMContentLoadedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, _| {
            if let Some(c) = sender { apply_hidden(&c, &ac, None); }
            Ok(())
        }));
        let _ = c2.add_DOMContentLoaded(&ready, &mut token);
    }
    let (send, ah, lh) = (ev("source"), app.clone(), label.clone());
    let src = webview2_com::SourceChangedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, args: Option<ICoreWebView2SourceChangedEventArgs>| {
        let Some(core) = sender else { return Ok(()) };
        let mut p = PWSTR::null(); core.Source(&mut p)?;
        let url = take_pwstr(p);
        let mut newdoc = windows::core::BOOL::default();
        if let Some(args) = args { let _ = args.IsNewDocument(&mut newdoc); }
        let private = ah.state::<AppState>().private.lock().map(|s| s.contains(&lh)).unwrap_or(true);
        if !newdoc.as_bool() && !private && url.starts_with("http") && !url.contains('#') && !url.contains("/maps/") {
            if let Ok(d) = ah.state::<AppState>().db.lock() { let _ = d.history_add(&url, ""); }
        }
        send(url, String::new());
        if !newdoc.as_bool() { apply_hidden(&core, &ah, None); }
        Ok(())
    }));
    let _ = core.add_SourceChanged(&src, &mut token);
    let send = ev("nav");
    let hist = webview2_com::HistoryChangedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, _| {
        let Some(core) = sender else { return Ok(()) };
        let (mut b, mut f) = (windows::core::BOOL::default(), windows::core::BOOL::default());
        let _ = core.CanGoBack(&mut b); let _ = core.CanGoForward(&mut f);
        send(String::new(), format!("{}{}", b.as_bool() as u8, f.as_bool() as u8));
        Ok(())
    }));
    let _ = core.add_HistoryChanged(&hist, &mut token);
    if let Ok(c8) = core.cast::<ICoreWebView2_8>() {
        let send = ev("audio");
        let on = webview2_com::IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, _| {
            let mut b = windows::core::BOOL::default();
            if let Some(c) = sender.and_then(|c| c.cast::<ICoreWebView2_8>().ok()) { let _ = c.IsDocumentPlayingAudio(&mut b); }
            send(String::new(), if b.as_bool() { "1" } else { "0" }.into());
            Ok(())
        }));
        let _ = c8.add_IsDocumentPlayingAudioChanged(&on, &mut token);
    }
    if let Ok(c15) = core.cast::<ICoreWebView2_15>() {
        let send = ev("icon");
        let fav = webview2_com::FaviconChangedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, _| {
            if let Some(c) = sender.and_then(|c| c.cast::<ICoreWebView2_15>().ok()) {
                let mut p = PWSTR::null();
                if c.FaviconUri(&mut p).is_ok() { send(take_pwstr(p), String::new()); }
            }
            Ok(())
        }));
        let _ = c15.add_FaviconChanged(&fav, &mut token);
    }
    let (a, l) = (app.clone(), label.clone());
    let crash = ProcessFailedEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2ProcessFailedEventArgs>| {
        let Some(args) = args else { return Ok(()) };
        let mut k = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        args.ProcessFailedKind(&mut k)?;
        // Kisa sureli takilma (UNRESPONSIVE) cokme sayilmaz: sayfa kendine gelebilir
        if k == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
            let _ = a.emit_to("main", "net-error", NetError { label: l.clone(), kind: "crash", url: String::new() });
        }
        Ok(())
    }));
    let _ = core.add_ProcessFailed(&crash, &mut token);
    // --- Indirmeler
    if let Ok(c4) = core.cast::<ICoreWebView2_4>() {
        let (a, l) = (app.clone(), label.clone());
        let h = DownloadStartingEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2DownloadStartingEventArgs>| {
            let Some(args) = args else { return Ok(()) };
            // Edge'in indirme penceresi acilmasin: Frost kendi listesinde gosterir
            let _ = args.SetHandled(true);
            let op = args.DownloadOperation()?;
            let id = next_id();
            let mut p = PWSTR::null(); let _ = op.Uri(&mut p); let url = take_pwstr(p);
            let mut p = PWSTR::null(); let _ = op.ResultFilePath(&mut p); let path = take_pwstr(p);
            let is_risky = risky(&path);
            DOWNLOADS.with(|m| m.borrow_mut().insert(id, op.clone()));
            let send = {
                let (a, l, url, path) = (a.clone(), l.clone(), url.clone(), path.clone());
                move |op: &ICoreWebView2DownloadOperation, state: &'static str| {
                    let (mut rec, mut tot) = (0i64, 0i64);
                    let _ = op.BytesReceived(&mut rec);
                    let _ = op.TotalBytesToReceive(&mut tot);
                    let _ = a.emit_to("main", "dl-progress", DlProgress { id, label: l.clone(), url: url.clone(), path: path.clone(), received: rec, total: tot, state, risky: is_risky });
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
                if let Ok(a3) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() { let _ = a3.SetSavesInProfile(false); }
                if let Ok(a2) = args.cast::<ICoreWebView2PermissionRequestedEventArgs2>() { let _ = a2.SetHandled(true); }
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

pub fn dialog_answer(app: &AppHandle, id: u64, ok: bool, text: String) {
    let _ = app.run_on_main_thread(move || DIALOGS.with(|m| {
        if let Some((args, deferral)) = m.borrow_mut().remove(&id) {
            unsafe {
                if ok {
                    let _ = args.SetResultText(&HSTRING::from(text.as_str()));
                    let _ = args.Accept();
                }
                let _ = deferral.Complete();
            }
        }
    }));
}

pub fn auth_answer(app: &AppHandle, id: u64, ok: bool, user: String, pass: String) {
    let _ = app.run_on_main_thread(move || AUTHS.with(|m| {
        if let Some((args, deferral)) = m.borrow_mut().remove(&id) {
            unsafe {
                if ok {
                    if let Ok(r) = args.Response() {
                        let _ = r.SetUserName(&HSTRING::from(user.as_str()));
                        let _ = r.SetPassword(&HSTRING::from(pass.as_str()));
                    }
                } else { let _ = args.SetCancel(true); }
                let _ = deferral.Complete();
            }
        }
    }));
}

/// Sayfada giris yapildi: sifreyi bekletir, arayuze sadece site ve kullanici adini sorar
pub fn offer_password(app: &AppHandle, label: &str, origin: String, user: String, pass: String) {
    let known = app.state::<AppState>().db.lock().ok()
        .is_some_and(|d| crate::passwords::is_saved(d.conn(), &origin, &user, &pass));
    if known || pass.is_empty() || pass.len() > 500 || user.len() > 300 { return; }
    let id = next_id();
    let host = url::Url::parse(&origin).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
    PW_OFFERS.with(|m| { let mut m = m.borrow_mut(); m.clear(); m.insert(id, (origin, user.clone(), pass)); });
    let _ = app.emit_to("main", "pw-offer", serde_json::json!({ "id": id, "label": label, "host": host, "user": user }));
}

pub fn pw_answer(app: &AppHandle, id: u64, save: bool) {
    let a = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some((origin, user, pass)) = PW_OFFERS.with(|m| m.borrow_mut().remove(&id)) else { return };
        if !save { return; }
        if let Ok(d) = a.state::<AppState>().db.lock() { let _ = crate::passwords::save(d.conn(), &origin, &user, &pass); }
    });
}

/// Yazdir: Windows'un kendi yazdirma penceresi (Edge onizlemesi yerine)
pub fn print(wv: &tauri::Webview) {
    let _ = wv.with_webview(|pw| unsafe {
        let Ok(core) = pw.controller().CoreWebView2() else { return };
        if let Ok(c16) = core.cast::<ICoreWebView2_16>() { let _ = c16.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM); }
    });
}

/// Sitelerin renk duzeni (prefers-color-scheme): 0 Windows'u izle, 1 acik, 2 koyu.
/// Frost'un kendi temasi bunu degistirmesin diye her pencere temasi degisiminden ve her yeni sekmeden sonra yeniden uygulanir.
pub static SCHEME: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub unsafe fn apply_scheme(core: &ICoreWebView2) {
    let v = match SCHEME.load(std::sync::atomic::Ordering::Relaxed) {
        1 => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
        2 => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
        _ => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
    };
    if let Ok(p) = core.cast::<ICoreWebView2_13>().and_then(|c| c.Profile()) { let _ = p.SetPreferredColorScheme(v); }
}

pub fn set_scheme(app: &AppHandle, scheme: &str) {
    SCHEME.store(match scheme { "light" => 1, "dark" => 2, _ => 0 }, std::sync::atomic::Ordering::Relaxed);
    with_core(app, |core| unsafe { apply_scheme(&core) });
}

/// Sayfadaki Frost menusunden secim geldi (cmd < 0: kapatildi)
pub fn menu_select(id: u64, cmd: i32) {
    MENUS.with(|m| {
        if let Some((args, deferral)) = m.borrow_mut().remove(&id) {
            unsafe {
                if cmd >= 0 { let _ = args.SetSelectedCommandId(cmd); }
                let _ = deferral.Complete();
            }
        }
    });
}

/// Menudeki Frost ogeleri (WebView2'nin komut numaralari hep artidir; -1: menu kapandi)
pub const COPY_LINK: i32 = -100;
pub const HIDE_ELEMENT: i32 = -101;

pub fn menu_pick(app: &AppHandle, label: &str, id: u64, cmd: i32, v: &serde_json::Value) {
    // Menu gercekten acik degilse (sayfa kendisi yazmissa) hicbir sey yapilmaz
    let Some(args) = MENUS.with(|m| m.borrow().get(&id).map(|(a, _)| a.clone())) else { return };
    let link = unsafe { let mut p = PWSTR::null(); args.ContextMenuTarget().and_then(|t| t.LinkUri(&mut p)).map(|_| take_pwstr(p)) };
    menu_select(id, if cmd >= 0 { cmd } else { -1 });
    if cmd == COPY_LINK {
        let Ok(link) = link else { return };
        if let Err(e) = copy_text(app, &crate::urls::strip_tracking(&link)) { crate::diag::log(&format!("link kopyalanamadi: {e}")); }
    } else if cmd == HIDE_ELEMENT {
        let (Some(sel), Some(path)) = (v["sel"].as_str(), v["path"].as_str()) else { return };
        if sel.is_empty() || sel.len() > 600 || path.len() > 2000 { return; }
        let Some(wv) = app.get_webview(label) else { return };
        let private = app.state::<AppState>().private.lock().map(|s| s.contains(label)).unwrap_or(true);
        let (app, label, sel, path) = (app.clone(), label.to_string(), sel.to_string(), path.to_string());
        let _ = wv.with_webview(move |pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return };
            let Some(origin) = origin_of(&core) else { return };
            if private { return apply_hidden(&core, &app, Some((path, sel))); }
            let id = app.state::<AppState>().db.lock().map_err(|e| e.to_string()).and_then(|d| d.hidden_add(&origin, &path, &sel));
            prepare_hidden(&core, &app, &label, Some(origin));
            apply_hidden(&core, &app, Some((path, sel)));
            if let Ok(id) = id { let _ = app.emit_to("main", "page-msg", serde_json::json!({ "label": label, "kind": "hidden", "value": id.to_string() })); }
        });
    }
}

unsafe fn origin_of(core: &ICoreWebView2) -> Option<String> {
    let mut p = PWSTR::null();
    core.Source(&mut p).ok()?;
    crate::passwords::origin_of(&take_pwstr(p))
}

/// Bu sitede gizlenen ogelerin listesini sayfaya verir (sayfa yalnizca kendi listesini gorur)
unsafe fn apply_hidden(core: &ICoreWebView2, app: &AppHandle, extra: Option<(String, String)>) {
    let Some(origin) = origin_of(core) else { return };
    let mut list = app.state::<AppState>().db.lock().ok().and_then(|d| d.hidden_for(&origin).ok()).unwrap_or_default();
    list.extend(extra);
    if list.is_empty() { return; }
    send_hidden(core, &list);
}
unsafe fn send_hidden(core: &ICoreWebView2, list: &[(String, String)]) {
    let js = format!("window.__frostHide && window.__frostHide({})", serde_json::json!(list));
    let done = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
    let _ = core.ExecuteScript(&HSTRING::from(js), &done);
}
struct HiddenScript { seq: u64, origin: String, list: Vec<(String, String)>, script: Option<String> }

/// Gidilen sitenin gizlenen ogelerini belge betigi olarak kaydeder, onceki sitenin betigini kaldirir.
/// Kaydi olmayan sitede hicbir sey yapmaz.
unsafe fn prepare_hidden(core: &ICoreWebView2, app: &AppHandle, label: &str, origin: Option<String>) {
    let list = origin.as_deref().and_then(|o| app.state::<AppState>().db.lock().ok()?.hidden_for(o).ok()).unwrap_or_default();
    let origin = origin.unwrap_or_default();
    let same = HIDDEN.with(|m| m.borrow().get(label).map_or(list.is_empty(), |h| h.origin == origin && h.list == list));
    if same { return; }
    if let Some(id) = HIDDEN.with(|m| m.borrow_mut().remove(label)).and_then(|h| h.script) { let _ = core.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id)); }
    if list.is_empty() { return; }
    let js = format!("location.origin === {} && window.__frostHide && window.__frostHide({})", serde_json::json!(origin), serde_json::json!(list));
    let seq = next_id();
    HIDDEN.with(|m| m.borrow_mut().insert(label.to_string(), HiddenScript { seq, origin, list, script: None }));
    let (label, c) = (label.to_string(), core.clone());
    let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |err, id| {
        if err.is_err() { return Ok(()) }
        let kept = HIDDEN.with(|m| match m.borrow_mut().get_mut(&label) { Some(h) if h.seq == seq => { h.script = Some(id.clone()); true } _ => false });
        if !kept { let _ = c.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id)); } // bu arada baska siteye gecildi
        Ok(())
    }));
    let _ = core.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(js), &done);
}
/// Geri alinca acik sekmeler de guncellenir
pub fn refresh_hidden(app: &AppHandle) {
    for (l, wv) in app.webviews() {
        if !l.starts_with("tab-") { continue; }
        let app = app.clone();
        let _ = wv.with_webview(move |pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return };
            let Some(origin) = origin_of(&core) else { return };
            let list = app.state::<AppState>().db.lock().ok().and_then(|d| d.hidden_for(&origin).ok()).unwrap_or_default();
            send_hidden(&core, &list);
            prepare_hidden(&core, &app, &l, Some(origin));
        });
    }
}

/// Panoya metin yazar
pub fn copy_text(app: &AppHandle, text: &str) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    let own = app.get_window("main").and_then(|w| w.hwnd().ok());
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        // Pano o an baska bir programda acik olabilir
        let mut tries = 0;
        while let Err(e) = OpenClipboard(own) {
            tries += 1;
            if tries == 10 { return Err(e.to_string()); }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let res = (|| {
            EmptyClipboard()?;
            let mem = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            let p = GlobalLock(mem) as *mut u16;
            if p.is_null() { let _ = GlobalFree(Some(mem)); return Err(windows::core::Error::from_thread()); }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            let _ = GlobalUnlock(mem);
            if let Err(e) = SetClipboardData(windows::Win32::System::Ole::CF_UNICODETEXT.0 as u32, Some(HANDLE(mem.0))) { let _ = GlobalFree(Some(mem)); return Err(e); }
            Ok(())
        })();
        let _ = CloseClipboard();
        res.map_err(|e| e.to_string())
    }
}

/// Betigi calistirir, metin sonucunu gonderir (metin degilse "none")
pub fn evaluate(wv: &tauri::Webview, js: String, gesture: bool, tx: std::sync::mpsc::Sender<String>) {
    let args = serde_json::json!({ "expression": js, "userGesture": gesture, "awaitPromise": true, "returnByValue": true }).to_string();
    let _ = wv.with_webview(move |pw| unsafe {
        let Ok(core) = pw.controller().CoreWebView2() else { return };
        let done = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, res| {
            let v: serde_json::Value = serde_json::from_str(&res).unwrap_or_default();
            let _ = tx.send(v["result"]["value"].as_str().unwrap_or("none").to_string());
            Ok(())
        }));
        let _ = core.CallDevToolsProtocolMethod(&HSTRING::from("Runtime.evaluate"), &HSTRING::from(args), &done);
    });
}

/// Sekmenin durumu (uyutmadan once): ses caliyor mu, yarim kalmis video, doldurulmus form, kaydirma ve video zamani
pub fn tab_state(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<Option<serde_json::Value>>) {
    let r = wv.with_webview(move |pw| unsafe {
        let Ok(core) = pw.controller().CoreWebView2() else { let _ = tx.send(None); return };
        let mut audio = windows::core::BOOL::default();
        if let Ok(c8) = core.cast::<ICoreWebView2_8>() { let _ = c8.IsDocumentPlayingAudio(&mut audio); }
        let audio = audio.as_bool();
        let js = r#"(() => { try {
  const ms = [...document.querySelectorAll("video,audio")];
  const bg = (m) => m.muted && m.loop; // sessiz donen arka plan videosu
  const playing = !!document.pictureInPictureElement || ms.some((m) => !m.paused && !m.ended && !bg(m));
  const part = ms.find((m) => !bg(m) && m.currentTime > 1 && !m.ended && (m.duration || 0) > 5);
  const skip = /^(hidden|password|checkbox|radio|search|submit|button|range|color|file)$/i;
  const form = [...document.querySelectorAll("input,textarea")].some((i) => !skip.test(i.type || "") && i.value && i.value !== i.defaultValue)
    || [...document.querySelectorAll("[contenteditable='true'],[contenteditable='']")].some((e) => e.isContentEditable && e.textContent.trim().length > 20);
  return { playing, partial: !!part, form, y: Math.round(scrollY), t: part ? Math.floor(part.currentTime) : 0 };
} catch (_) { return null; } })()"#;
        let tx2 = tx.clone();
        let done = ExecuteScriptCompletedHandler::create(Box::new(move |err, res| {
            let mut v: Option<serde_json::Value> = if err.is_ok() { serde_json::from_str(&res).ok() } else { None };
            if let Some(serde_json::Value::Object(m)) = v.as_mut() { m.insert("audio".into(), audio.into()); }
            else if audio { v = Some(serde_json::json!({ "audio": true })); }
            let _ = tx2.send(v);
            Ok(())
        }));
        if core.ExecuteScript(&HSTRING::from(js), &done).is_err() { let _ = tx.send(None); }
    });
    let _ = r;
}

/// Her sekmenin ana cerceve kimligi (process eslemesi icin)
pub fn frame_id(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<(String, u32)>) {
    let label = wv.label().to_string();
    let _ = wv.with_webview(move |pw| unsafe {
        let mut id = 0u32;
        if let Ok(core) = pw.controller().CoreWebView2() {
            if let Ok(c20) = core.cast::<ICoreWebView2_20>() { let _ = c20.FrameId(&mut id); }
        }
        let _ = tx.send((label, id));
    });
}

/// WebView2 islemleri: (pid, bu islemdeki sayfalarin ust cerceve kimlikleri)
pub fn process_frames(app: &AppHandle, tx: std::sync::mpsc::Sender<Vec<(u32, Vec<u32>)>>) {
    with_core(app, move |core| unsafe {
        let env = core.cast::<ICoreWebView2_2>().and_then(|c| c.Environment()).and_then(|e| e.cast::<ICoreWebView2Environment13>());
        let Ok(env) = env else { let _ = tx.send(Vec::new()); return };
        let tx2 = tx.clone();
        let done = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |_err, list| {
            let mut out = Vec::new();
            if let Some(list) = list {
                let mut n = 0u32; let _ = list.Count(&mut n);
                for i in 0..n {
                    let Ok(info) = list.GetValueAtIndex(i) else { continue };
                    let mut pid = 0i32;
                    if let Ok(pi) = info.ProcessInfo() { let _ = pi.ProcessId(&mut pid); }
                    let mut tops = Vec::new();
                    if let Ok(frames) = info.AssociatedFrameInfos() {
                        let Ok(it) = frames.GetIterator() else { continue };
                        for _ in 0..512 {
                            let mut has = windows::core::BOOL::default();
                            if it.HasCurrent(&mut has).is_err() || !has.as_bool() { break; }
                            let Ok(f) = it.GetCurrent() else { break };
                            let mut more = windows::core::BOOL::default(); let _ = it.MoveNext(&mut more);
                            // Ust cerceveye kadar cik: reklam/iframe islemleri de o sekmeye sayilir
                            let mut cur = f.cast::<ICoreWebView2FrameInfo2>().ok();
                            let mut top = 0u32;
                            for _ in 0..16 {
                                let Some(c) = cur.take() else { break };
                                let mut id = 0u32; let _ = c.FrameId(&mut id); top = id;
                                cur = c.ParentFrameInfo().ok().and_then(|p| p.cast::<ICoreWebView2FrameInfo2>().ok());
                            }
                            if top != 0 && !tops.contains(&top) { tops.push(top); }
                        }
                    }
                    if pid > 0 { out.push((pid as u32, tops)); }
                }
            }
            let _ = tx2.send(out);
            Ok(())
        }));
        if env.GetProcessExtendedInfos(&done).is_err() { let _ = tx.send(Vec::new()); }
    });
}
