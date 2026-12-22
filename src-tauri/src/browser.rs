//! Sekmeler: her sekme ana pencerenin icinde ayri bir WebView2.
//! Arayuz ("main") sekmenin konumunu ve boyutunu bildirir, Rust tarafi
//! WebView2'yi olusturur, gosterir, gizler ve kapatir.

use crate::{db, urls, AppState};
use serde::{Deserialize, Serialize};
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, Url, WebviewUrl};
use tauri_plugin_opener::OpenerExt;

/// Tum WebView2'ler (arayuz ve sekmeler) ayni argumanlarla baslamali, yoksa ortam paylasilamaz.
/// Bellek icin: hazirda bekleyen yedek islem, geri-ileri onbellegi ve Edge'in arka plan ozellikleri kapali;
/// ayni sitenin sekmeleri tek islemi paylasir. Site yalitimi ve SmartScreen acik kalir.
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,SpareRendererForSitePerProcess,BackForwardCache,Translate,msEdgeTranslate,OptimizationHints,MediaRouter,AutofillServerCommunication --process-per-site";

/// YouTube'un video ici reklamlari ayni sunucudan geldigi icin alan adi listesiyle engellenemez.
/// Bu betik reklam basladiginda videoyu sessize alip sonuna sarar, "Atla" dugmesine basar ve reklam kutularini gizler.
const YT_SCRIPT: &str = r#"
(() => {
  if (window.top !== window || !/(^|\.)youtube\.com$/.test(location.hostname)) return;
  const css = "ytd-ad-slot-renderer,ytd-in-feed-ad-layout-renderer,ytd-banner-promo-renderer,ytd-statement-banner-renderer,ytd-promoted-sparkles-web-renderer,ytd-display-ad-renderer,ytd-companion-slot-renderer,#player-ads,#masthead-ad,.ytp-ad-overlay-container,ytd-rich-item-renderer:has(ytd-ad-slot-renderer){display:none!important}";
  const addCss = () => { if (document.documentElement && !document.getElementById("frost-yt")) { const st = document.createElement("style"); st.id = "frost-yt"; st.textContent = css; document.documentElement.appendChild(st); } };
  const tick = () => {
    addCss();
    const player = document.querySelector(".html5-video-player");
    if (!player || !player.classList.contains("ad-showing")) return;
    const v = player.querySelector("video");
    if (v) { v.muted = true; if (isFinite(v.duration) && v.duration > 0) v.currentTime = v.duration; }
    const skip = player.querySelector(".ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern");
    if (skip) skip.click();
  };
  setInterval(tick, 300);
})();
"#;

/// Acilista belirlenen proxy (yoksa None). Degisiklik yeniden baslatinca gecerli olur.
pub static PROXY: std::sync::OnceLock<Option<Url>> = std::sync::OnceLock::new();

/// "socks5://host:port" ya da "http://host:port" kabul edilir; sema yoksa http varsayilir.
pub fn parse_proxy(s: &str) -> Option<Url> {
    let s = s.trim();
    let s = if s.contains("://") { s.to_string() } else { format!("http://{s}") };
    let u = Url::parse(&s).ok()?;
    (matches!(u.scheme(), "http" | "socks5") && u.host_str().is_some() && u.port().is_some()).then_some(u)
}

#[derive(Deserialize, Clone, Copy)]
pub struct Bounds { pub x: f64, pub y: f64, pub width: f64, pub height: f64 }

impl Bounds {
    fn rect(self) -> Rect {
        Rect {
            position: LogicalPosition::new(self.x, self.y).into(),
            size: LogicalSize::new(self.width.max(1.0), self.height.max(1.0)).into(),
        }
    }
}

#[derive(Serialize, Clone)]
struct TabEvent { label: String, kind: &'static str, url: String, title: String }

#[derive(Serialize, Clone)]
struct PageMsg { label: String, kind: String, value: String }

#[derive(Serialize, Clone)]
struct PageCommand { label: String, command: String }

#[derive(Serialize, Clone)]
struct OpenTab { url: String, private: bool }

#[derive(Serialize, Clone)]
struct Notice { kind: &'static str, detail: String }

/// Sayfanin icindeyken de Frost kisayollari calissin diye her sekmeye eklenir.
/// Kisayol yakalaninca var olmayan bir adrese ("frost.invalid") gidilmeye calisilir;
/// Rust bu gezinmeyi iptal edip komutu arayuze iletir. Sayfaya hicbir yetki verilmez.
const SHORTCUT_SCRIPT: &str = r#"
(() => {
  if (window.top !== window) return;
  // Kisayollar mesajla gider (eskiden sahte adrese gezinmeydi: sayfada gezinme baslatmak yuklemeleri kesebiliyordu)
  const send = (c) => { try { window.chrome.webview.postMessage(JSON.stringify({ frost: "cmd", c })); } catch (_) { try { location.href = "https://frost.invalid/cmd/" + c; } catch (_) {} } };
  addEventListener("keydown", (e) => {
    const k = e.key.toLowerCase();
    let c = null;
    if (e.ctrlKey && e.shiftKey && k === "t") c = "reopen";
    else if (e.ctrlKey && e.shiftKey && k === "n") c = "private";
    else if (e.ctrlKey && e.shiftKey && k === "b") c = "bookmarks";
    else if (e.ctrlKey && e.shiftKey && k === "s") c = "split";
    else if (e.ctrlKey && e.shiftKey && k === "e") c = "capture";
    else if (e.ctrlKey && !e.shiftKey && k === "f") c = "find";
    else if (e.ctrlKey && !e.shiftKey && k === "p") c = "print";
    else if (e.ctrlKey && e.shiftKey && k === "v") c = "clipboard";
    else if (e.ctrlKey && !e.shiftKey && (k === "t")) c = "newtab";
    else if (e.ctrlKey && !e.shiftKey && (k === "w")) c = "close";
    else if (e.ctrlKey && !e.shiftKey && (k === "l" || k === "k")) c = "address";
    else if (e.ctrlKey && !e.shiftKey && k === "d") c = "bookmark";
    else if (e.ctrlKey && !e.shiftKey && k === "h") c = "history";
    else if (e.ctrlKey && !e.shiftKey && k === "j") c = "downloads";
    else if (e.ctrlKey && k === "tab") c = e.shiftKey ? "prevtab" : "nexttab";
    else if (e.ctrlKey && /^[1-9]$/.test(e.key)) c = "tab" + e.key;
    else if (e.key === "F11") c = "fullscreen";
    else if (e.key === "Escape" && document.fullscreenElement == null) c = "escape";
    else if (e.altKey && k === "home") c = "home";
    else if (e.ctrlKey && !e.altKey && (k === "+" || k === "=")) c = "zoomin";
    else if (e.ctrlKey && !e.altKey && k === "-") c = "zoomout";
    else if (e.ctrlKey && !e.altKey && k === "0") c = "zoomreset";
    // Esc sitenin de isidir (pencere kapatma vb.): engellenmez, Frost sadece kendi acik cubugunu kapatir
    if (c === "escape") { send(c); return; }
    if (c) { e.preventDefault(); e.stopPropagation(); send(c); }
  }, true);
  // Ctrl + tekerlek: dinleyici yalnizca Ctrl basiliyken takilir, normal kaydirma yavaslamaz
  let wheelOn = false, wheelAt = 0;
  const onWheel = (e) => { if (!e.ctrlKey) return offWheel(); e.preventDefault(); if (e.timeStamp - wheelAt < 90 || !e.deltaY) return; wheelAt = e.timeStamp; send(e.deltaY < 0 ? "zoomin" : "zoomout"); };
  const offWheel = () => { if (wheelOn) { wheelOn = false; removeEventListener("wheel", onWheel, true); } };
  addEventListener("keydown", (e) => { if (e.key === "Control" && !wheelOn) { wheelOn = true; addEventListener("wheel", onWheel, { capture: true, passive: false }); } }, true);
  addEventListener("keyup", (e) => { if (e.key === "Control") offWheel(); }, true);
  addEventListener("blur", offWheel);
  const post = (m) => { try { window.chrome.webview.postMessage(JSON.stringify(m)); } catch (_) {} };
  // Frost gorunumunde sag tik menusu ve link adres balonu (Edge'inkiler yerine). Sayfanin stilinden etkilenmesin diye gizli kok (shadow) icinde.
  let mx = 0, my = 0, mt = -1e9;
  addEventListener("contextmenu", (e) => { mx = e.clientX; my = e.clientY; mt = performance.now(); mel = e.target; }, true);
  const css = ":host{all:initial}.m{position:fixed;z-index:2147483647;min-width:200px;max-width:320px;padding:5px;border-radius:10px;background:rgba(28,28,30,.97);border:1px solid rgba(255,255,255,.08);box-shadow:0 12px 40px rgba(0,0,0,.45);font:13px/1.2 'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif;color:rgba(255,255,255,.92)}.i{display:flex;justify-content:space-between;gap:16px;width:100%;padding:7px 10px;border:0;border-radius:6px;background:none;color:inherit;font:inherit;text-align:left;cursor:default}.i:hover:not([disabled]){background:rgba(255,255,255,.1)}.i[disabled]{opacity:.38}.k{opacity:.45;font-size:12px}.s{height:1px;margin:4px 6px;background:rgba(255,255,255,.1)}.b{position:fixed;left:6px;bottom:6px;z-index:2147483647;max-width:60vw;padding:4px 9px;border-radius:7px;background:rgba(28,28,30,.94);color:rgba(255,255,255,.85);font:12px 'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;pointer-events:none}";
  let root = null;
  const ensure = () => {
    if (root && root.host.isConnected) return root;
    const host = document.createElement("frost-ui");
    root = host.attachShadow({ mode: "closed" });
    const sheet = new CSSStyleSheet(); sheet.replaceSync(css); root.adoptedStyleSheets = [sheet];
    (document.body || document.documentElement).appendChild(host);
    return root;
  };
  let menuEl = null, menuId = 0;
  const closeMenu = (cmd, more) => { if (!menuEl) return; menuEl.remove(); menuEl = null; post({ frost: "ctx", id: menuId, cmd, ...more }); };
  // "Bu ogeyi gizle": tiklanan ogenin gorunur kutusu ve onu sonraki acilista da bulacak kisa CSS adresi
  let mel = null, hideEl = null;
  const hideTarget = (el) => {
    if (!el || !el.getBoundingClientRect) return null;
    el = el.ownerSVGElement || el;
    const top = (x) => !x || x === document.body || x === document.documentElement;
    // Sayfanin neredeyse tamami yanlislikla gizlenmesin
    const huge = (x) => { const r = x.getBoundingClientRect(); return r.width > innerWidth * .8 && r.height > innerHeight * .8; };
    if (top(el) || huge(el)) return null;
    // Ayni kutuyu dolduran ya da icinde baska bir sey olmayan ust ogeye cikilir: geride bos kutu kalmasin
    for (let up = el.parentElement; !top(up) && !huge(up); up = el.parentElement) {
      const a = el.getBoundingClientRect(), b = up.getBoundingClientRect();
      const alone = up.children.length === 1 && up.textContent.trim() === el.textContent.trim();
      if (!alone && (b.width > a.width + 8 || b.height > a.height + 8)) break;
      el = up;
    }
    return el;
  };
  const keep = (s) => s && s.length < 40 && !/\d{2,}|^(css|sc|jsx?)-|^(active|open|show|hover|focus|selected|visible)$/i.test(s);
  const selectorOf = (el) => {
    const count = (s) => { try { return document.querySelectorAll(s).length; } catch (_) { return 0; } };
    let rest = "", exact = true;
    for (let x = el; x && x !== document.body && x !== document.documentElement; x = x.parentElement) {
      const tag = CSS.escape(x.localName), id = keep(x.id) ? '#' + CSS.escape(x.id) : "";
      if (id && count(id + rest) === 1) return { sel: id + rest, path: exact ? "" : location.pathname };
      const cls = tag + [...x.classList].filter(keep).slice(0, 3).map((c) => "." + CSS.escape(c)).join("");
      if (cls !== tag && count(cls + rest) === 1) return { sel: cls + rest, path: exact ? "" : location.pathname };
      const same = x.parentElement ? [...x.parentElement.children].filter((y) => y.localName === x.localName) : [x];
      if (same.length > 1) exact = false; // sirasina gore bulunan oge yalnizca bu sayfada gizlenir
      rest = " > " + tag + (same.length > 1 ? `:nth-of-type(${same.indexOf(x) + 1})` : "") + rest;
    }
    return { sel: "body" + rest, path: location.pathname };
  };
  let hideSheet = null;
  Object.defineProperty(window, "__frostHide", { configurable: false, value: (list) => {
    if (!hideSheet) hideSheet = new CSSStyleSheet();
    while (hideSheet.cssRules.length) hideSheet.deleteRule(0);
    for (const [path, sel] of list) if (!path || path === location.pathname) { try { hideSheet.insertRule(sel + "{display:none!important}"); } catch (_) {} }
    if (!document.adoptedStyleSheets.includes(hideSheet)) document.adoptedStyleSheets = [...document.adoptedStyleSheets, hideSheet];
  } });
  Object.defineProperty(window, "__frostMenu", { configurable: false, value: (items, id, px, py) => {
    // Cerceve (iframe) icindeki sag tik ust sayfaya ulasmaz: konumu WebView2'den al
    if (performance.now() - mt > 1000 && px >= 0) { mx = px / devicePixelRatio; my = py / devicePixelRatio; mel = document.elementFromPoint(mx, my); }
    if (menuEl) closeMenu(-1);
    hideEl = hideTarget(mel || document.elementFromPoint(mx, my)); mel = null;
    const r = ensure(); menuId = id;
    const m = document.createElement("div"); m.className = "m";
    m.addEventListener("mousedown", (e) => e.preventDefault()); // odak yazi kutusunda kalsin: Kopyala/Kes/Yapistir ona uygulanir
    for (const it of items) {
      if (it.sep) { const s = document.createElement("div"); s.className = "s"; m.appendChild(s); continue; }
      const b = document.createElement("button"); b.className = "i"; b.disabled = !it.on || (it.cmd === -101 && !hideEl);
      const l = document.createElement("span"); l.textContent = it.label; b.appendChild(l);
      if (it.kbd) { const k = document.createElement("span"); k.className = "k"; k.textContent = it.kbd; b.appendChild(k); }
      b.addEventListener("click", (e) => { e.stopPropagation(); closeMenu(it.cmd, it.cmd === -101 && hideEl ? selectorOf(hideEl) : null); });
      m.appendChild(b);
    }
    r.appendChild(m); menuEl = m;
    const w = m.offsetWidth, h = m.offsetHeight;
    m.style.left = Math.max(4, Math.min(mx, innerWidth - w - 4)) + "px";
    m.style.top = Math.max(4, Math.min(my, innerHeight - h - 4)) + "px";
  } });
  // Menu kapali (closed) golge kokte: disaridan bakinca tiklanan oge degil, kokun sahibi gorunur
  addEventListener("mousedown", (e) => { if (menuEl && !(root && e.composedPath().includes(root.host))) closeMenu(-1); }, true);
  addEventListener("keydown", (e) => { if (menuEl && e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closeMenu(-1); } }, true);
  addEventListener("blur", () => closeMenu(-1));
  addEventListener("scroll", () => closeMenu(-1), true);
  let bubble = null;
  addEventListener("mouseover", (e) => {
    const a = e.target.closest && e.target.closest("a[href]");
    if (!a || !/^(https?|mailto):/.test(a.href)) { if (bubble) bubble.style.display = "none"; return; }
    if (!bubble || !bubble.isConnected) { bubble = document.createElement("div"); bubble.className = "b"; ensure().appendChild(bubble); }
    let shown = a.href; try { shown = decodeURI(shown); } catch (_) {}
    bubble.textContent = shown.slice(0, 300); bubble.style.display = "block";
  }, true);
  // Sifre kaydetme: giris formu gonderilince Frost sorar (Edge balonu yerine)
  const offer = (form) => {
    const pw = [...form.querySelectorAll('input[type="password"]')].find((x) => x.value);
    if (!pw) return;
    const fields = [...form.querySelectorAll('input[type="email"], input[type="text"], input[autocomplete="username"], input:not([type])')].filter((x) => x.value);
    post({ frost: "pwsave", user: fields.length ? fields[fields.length - 1].value : "", pass: pw.value });
  };
  addEventListener("submit", (e) => { if (e.target && e.target.querySelector) offer(e.target); }, true);
  addEventListener("click", (e) => {
    const b = e.target.closest && e.target.closest('button, input[type="submit"]');
    const f = b && (b.form || b.closest("form"));
    if (f) offer(f);
  }, true);
})();
"#;

/// Frost'un ekstralari (Peek, Clipboard). "Sadece tarayici" modunda sekmelere hic eklenmez.
pub static SIMPLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const EXTRAS_SCRIPT: &str = r#"
(() => {
  if (window.top !== window) return;
  const post = (m) => { try { window.chrome.webview.postMessage(JSON.stringify(m)); } catch (_) {} };
  // Frost Peek: Shift + tik bir baglantiyi sayfadan cikmadan onizler
  addEventListener("click", (e) => {
    if (!e.shiftKey || e.button !== 0) return;
    const a = e.target.closest && e.target.closest("a[href]");
    if (!a || !/^https?:/.test(a.href)) return;
    e.preventDefault(); e.stopPropagation();
    post({ frost: "peek", url: a.href });
  }, true);
  // Frost Clipboard: kopyalanan metin (ozellik aciksa arayuz saklar, gizli sekmelerden alinmaz)
  addEventListener("copy", () => {
    const s = String(getSelection() || "");
    if (s && s.length <= 4000) post({ frost: "clip", text: s });
  }, true);
})();
"#;

const COMMANDS: &[&str] = &[
    "reopen", "private", "bookmarks", "newtab", "close", "address", "bookmark", "history",
    "downloads", "prevtab", "nexttab", "fullscreen", "escape", "home",
    "split", "capture", "clipboard", "find", "print", "zoomin", "zoomout", "zoomreset", "tab1", "tab2", "tab3", "tab4", "tab5", "tab6", "tab7", "tab8", "tab9",
];

fn valid_label(label: &str) -> Result<(), String> {
    let ok = label.starts_with("tab-") && label.len() < 40
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if ok { Ok(()) } else { Err("Geçersiz sekme".into()) }
}

fn notify(app: &AppHandle, kind: &'static str, detail: String) {
    let _ = app.emit_to("main", "frost-notice", Notice { kind, detail });
}

/// Sitenin actigi kucuk pencere (giris pencereleri). Arayuz komutlarina erisimi yoktur (yetki yalnizca "main").
fn popup_window(app: &AppHandle, url: &Url, features: tauri::webview::NewWindowFeatures) -> Option<tauri::WebviewWindow> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let label = format!("popup-{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let b = tauri::WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url.clone()))
        .title("Frost")
        .inner_size(520.0, 640.0)
        // Acan sekmenin WebView2 ortamini kullanir (ayni oturum, ayni proxy)
        .window_features(features)
        .on_navigation(|u| urls::is_tab_safe(u) || u.scheme() == "blob");
    match b.build() {
        Ok(w) => Some(w),
        Err(e) => { crate::diag::log(&format!("acilir-pencere hata {e}")); None }
    }
}

pub fn is_private(app: &AppHandle, label: &str) -> bool {
    app.state::<AppState>().private.lock().map(|s| s.contains(label)).unwrap_or(true)
}

fn unique_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let clean: String = name.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    let clean = if clean.trim().is_empty() { "indirme".to_string() } else { clean };
    let candidate = dir.join(&clean);
    if !candidate.exists() { return candidate; }
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (clean.clone(), String::new()),
    };
    (1..1000).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).unwrap_or(candidate)
}

pub fn create(app: &AppHandle, label: &str, url: &str, private: bool, zoom: f64, bounds: Bounds) -> Result<(), String> {
    valid_label(label)?;
    if app.get_webview(label).is_some() { return Ok(()); }
    let url = Url::parse(url).map_err(|_| "Geçersiz adres".to_string())?;
    if !urls::is_tab_safe(&url) { return Err("Bu adres açılamaz".into()); }
    let window = app.get_window("main").ok_or("Pencere bulunamadı")?;
    if private {
        if let Ok(mut set) = app.state::<AppState>().private.lock() { set.insert(label.to_string()); }
    }

    let l = label.to_string();
    let (a1, l1) = (app.clone(), l.clone());
    let (a2, l2) = (app.clone(), l.clone());
    let (a3, l3) = (app.clone(), l.clone());
    let (a4, l4) = (app.clone(), l.clone());

    let mut builder = WebviewBuilder::new(label, WebviewUrl::External(url)).additional_browser_args(BROWSER_ARGS);
    if crate::adblock::enabled() { builder = builder.initialization_script(YT_SCRIPT); }
    if !SIMPLE.load(std::sync::atomic::Ordering::Relaxed) { builder = builder.initialization_script(EXTRAS_SCRIPT); }
    if crate::adblock::POPUPS.load(std::sync::atomic::Ordering::Relaxed) { builder = builder.initialization_script(crate::adblock::POPUP_SCRIPT); }
    if crate::adblock::COOKIE_BANNERS.load(std::sync::atomic::Ordering::Relaxed) { builder = builder.initialization_script(crate::adblock::COOKIE_SCRIPT); }
    if let Some(Some(p)) = PROXY.get() { builder = builder.proxy_url(p.clone()); }
    let builder = builder
        .incognito(private)
        .initialization_script(SHORTCUT_SCRIPT)
        .devtools(cfg!(debug_assertions))
        // Dosya surukle-birak sayfanin kendisine gitsin (yukleme alanlari calissin)
        .disable_drag_drop_handler()
        .on_navigation(move |target| {
            if target.host_str() == Some("frost.invalid") {
                let cmd = target.path().trim_start_matches("/cmd/");
                if COMMANDS.contains(&cmd) {
                    let _ = a1.emit_to("main", "page-command", PageCommand { label: l1.clone(), command: cmd.to_string() });
                    if let Some(ui) = a1.get_webview("main") { let _ = ui.set_focus(); }
                }
                return false;
            }
            if urls::is_tab_safe(target) || target.scheme() == "blob" {
                return true;
            }
            match target.scheme() {
                // Bilinen guvenli dis protokoller sistemdeki uygulamayla acilir
                "mailto" | "tel" | "sms" => {
                    let _ = a1.opener().open_url(target.as_str(), None::<&str>);
                    notify(&a1, "external", target.scheme().to_string());
                }
                _ => notify(&a1, "blocked", target.scheme().to_string()),
            }
            false
        })
        .on_page_load(move |wv, payload| {
            let url = payload.url().to_string();
            let kind = match payload.event() { PageLoadEvent::Started => "loading", PageLoadEvent::Finished => "loaded" };
            // Kayitli sifre varsa yalnizca ayni sitede (origin) giris formunu doldur
            if kind == "loaded" {
                if let Some(origin) = crate::passwords::origin_of(&url) {
                    let found = a2.state::<AppState>().db.lock().ok().and_then(|d| crate::passwords::lookup(d.conn(), &origin));
                    if let Some((user, pass)) = found { let _ = wv.eval(crate::passwords::fill_script(&user, &pass)); }
                }
            }
            let _ = a2.emit_to("main", "tab-event", TabEvent { label: l2.clone(), kind, url: url.clone(), title: String::new() });
            if kind == "loaded" && !is_private(&a2, &l2) && (url.starts_with("http://") || url.starts_with("https://")) {
                if let Ok(d) = a2.state::<AppState>().db.lock() { let _ = d.history_add(&url, ""); }
            }
        })
        .on_document_title_changed(move |wv, title| {
            let url = wv.url().map(|u| u.to_string()).unwrap_or_default();
            if !is_private(&a3, &l3) {
                if let Ok(d) = a3.state::<AppState>().db.lock() { let _ = d.history_set_title(&url, &title); }
            }
            let _ = a3.emit_to("main", "tab-event", TabEvent { label: l3.clone(), kind: "title", url, title });
        })
        .on_new_window(move |target, features| {
            let private = is_private(&a4, &l4);
            // Boyutu verilmis acilir pencereler (Google/Discord ile giris gibi) ya da bos acilip sonradan adres verilenler
            // gercek bir kucuk pencerede acilir: site pencereyle konusabilmeli (window.opener), yoksa giris tamamlanmaz.
            let wants_popup = features.size().is_some() || target.as_str() == "about:blank";
            if wants_popup && !private && urls::is_tab_safe(&target) {
                if let Some(window) = popup_window(&a4, &target, features) { return NewWindowResponse::Create { window }; }
            }
            // Diger yeni pencere istekleri (target=_blank, window.open) yeni sekmede acilir
            if urls::is_tab_safe(&target) && target.as_str() != "about:blank" {
                let _ = a4.emit_to("main", "open-tab", OpenTab { url: target.to_string(), private });
            }
            NewWindowResponse::Deny
        })
        .on_download({
            let app = app.clone();
            let label = l.clone();
            move |_wv, event| {
                let state = app.state::<AppState>();
                let private = is_private(&app, &label);
                match event {
                    DownloadEvent::Requested { url, destination } => {
                        let dir = state.db.lock().ok()
                            .and_then(|d| d.setting_str("downloadDir"))
                            .map(std::path::PathBuf::from)
                            .filter(|p| p.is_dir())
                            .or_else(|| app.path().download_dir().ok())
                            .unwrap_or_else(std::env::temp_dir);
                        let name = destination.file_name().map(|n| n.to_string_lossy().to_string())
                            .or_else(|| url.path_segments().and_then(|mut s| s.next_back().map(str::to_owned)))
                            .unwrap_or_else(|| "indirme".into());
                        let path = unique_path(&dir, &name);
                        *destination = path.clone();
                        if !private {
                            if let Ok(d) = state.db.lock() {
                                if let Ok(rec) = d.download_start(url.as_str(), &path.display().to_string()) {
                                    let _ = app.emit_to("main", "download", rec);
                                }
                            }
                        } else {
                            let _ = app.emit_to("main", "download", db::Download {
                                id: -1, url: url.to_string(), path: path.display().to_string(),
                                status: "progress".into(), created_at: db::now_ms(), finished_at: None,
                            });
                        }
                        true
                    }
                    DownloadEvent::Finished { url, path, success } => {
                        let p = path.map(|p| p.display().to_string());
                        let rec = if private { None } else {
                            state.db.lock().ok().and_then(|d| d.download_finish(url.as_str(), p.as_deref(), success).ok().flatten())
                        };
                        let rec = rec.unwrap_or(db::Download {
                            id: -1, url: url.to_string(), path: p.unwrap_or_default(),
                            status: if success { "done" } else { "failed" }.into(), created_at: db::now_ms(), finished_at: Some(db::now_ms()),
                        });
                        let _ = app.emit_to("main", "download", rec);
                        true
                    }
                    _ => true,
                }
            }
        });

    let webview = window
        .add_child(builder, LogicalPosition::new(bounds.x, bounds.y), LogicalSize::new(bounds.width.max(1.0), bounds.height.max(1.0)))
        .map_err(|e| format!("Sekme açılamadı (WebView2): {e}"))?;
    if (zoom - 1.0).abs() > f64::EPSILON { let _ = webview.set_zoom(zoom); }
    #[cfg(windows)]
    win::setup(&webview, app.clone(), l);
    Ok(())
}

/// Windows'a ozel WebView2 ayarlari: site tam ekrana gecince haber ver, arka plandaki sekmelerin bellegini azalt.
#[cfg(windows)]
pub mod win {
    use super::{PageMsg, TabEvent};
    use tauri::Url;
    use tauri::{AppHandle, Emitter};
    use webview2_com::{take_pwstr, CapturePreviewCompletedHandler, ContainsFullScreenElementChangedEventHandler, FocusChangedEventHandler, TrySuspendCompletedHandler, WebMessageReceivedEventHandler, WebResourceRequestedEventHandler};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2_19, ICoreWebView2_2, ICoreWebView2_3, ICoreWebView2WebMessageReceivedEventArgs, ICoreWebView2WebResourceRequestedEventArgs,
        COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows::core::{w, Interface, PWSTR};

    pub fn setup(wv: &tauri::Webview, app: AppHandle, label: String) {
        let (app2, label2) = (app.clone(), label.clone());
        let _ = wv.with_webview(move |pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return };

            // Site (or. YouTube) tam ekrana gecince arayuze haber ver
            let handler = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, _| {
                let mut on = windows::core::BOOL::default();
                if let Some(s) = sender { let _ = s.ContainsFullScreenElement(&mut on); }
                let kind = if on.as_bool() { "fullscreen-on" } else { "fullscreen-off" };
                let _ = app.emit_to("main", "tab-event", TabEvent { label: label.clone(), kind, url: String::new(), title: String::new() });
                Ok(())
            }));
            let mut token = 0i64;
            let _ = core.add_ContainsFullScreenElementChanged(&handler, &mut token);

            crate::webext::attach(&core, app2.clone(), label2.clone());

            // Frost Split: hangi tarafa tiklandigini arayuz bilsin
            let (app_f, label_f) = (app2.clone(), label2.clone());
            let focus = FocusChangedEventHandler::create(Box::new(move |_, _| {
                let _ = app_f.emit_to("main", "tab-event", TabEvent { label: label_f.clone(), kind: "focus", url: String::new(), title: String::new() });
                Ok(())
            }));
            let _ = pw.controller().add_GotFocus(&focus, &mut token);

            // Sayfadaki Frost betiginden gelen mesajlar (Peek, Clipboard). Sayfa da yazabilir: sadece dogrulanmis iki tur kabul edilir.
            let (app_m, label_m) = (app2.clone(), label2.clone());
            let on_msg = WebMessageReceivedEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2WebMessageReceivedEventArgs>| {
                let Some(args) = args else { return Ok(()) };
                let mut raw = PWSTR::null();
                if args.TryGetWebMessageAsString(&mut raw).is_err() { return Ok(()) }
                let raw = take_pwstr(raw);
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { return Ok(()) };
                let kind = v["frost"].as_str().unwrap_or("");
                let value = match kind {
                    "pwsave" if !super::is_private(&app_m, &label_m) => {
                        // Site adresi sayfanin iddiasindan degil, WebView2'nin bildirdigi belge adresinden alinir
                        let mut src = PWSTR::null();
                        let origin = if args.Source(&mut src).is_ok() { crate::passwords::origin_of(&take_pwstr(src)) } else { None };
                        if let (Some(origin), Some(user), Some(pass)) = (origin, v["user"].as_str(), v["pass"].as_str()) {
                            crate::webext::offer_password(&app_m, &label_m, origin, user.to_string(), pass.to_string());
                        }
                        None
                    }
                    "cmd" => {
                        if let Some(c) = v["c"].as_str().filter(|c| super::COMMANDS.contains(c)) {
                            let _ = app_m.emit_to("main", "page-command", super::PageCommand { label: label_m.clone(), command: c.to_string() });
                            if matches!(c, "newtab" | "private" | "address" | "find" | "clipboard" | "history" | "bookmarks" | "downloads") { if let Some(ui) = tauri::Manager::get_webview(&app_m, "main") { let _ = ui.set_focus(); } }
                        }
                        None
                    }
                    "ctx" => {
                        if let (Some(id), Some(cmd)) = (v["id"].as_u64(), v["cmd"].as_i64()) { crate::webext::menu_pick(&app_m, &label_m, id, cmd as i32, &v); }
                        None
                    }
                    "popup" => v["url"].as_str().and_then(|u| Url::parse(u).ok()).filter(crate::urls::is_tab_safe).map(|u| u.to_string()),
                    "peek" => v["url"].as_str().and_then(|u| Url::parse(u).ok()).filter(crate::urls::is_tab_safe).map(|u| u.to_string()),
                    "clip" if !super::is_private(&app_m, &label_m) => v["text"].as_str().filter(|t| t.len() <= 4000).map(str::to_owned),
                    _ => None,
                };
                if let Some(value) = value {
                    let _ = app_m.emit_to("main", "page-msg", PageMsg { label: label_m.clone(), kind: kind.to_string(), value });
                }
                Ok(())
            }));
            let _ = core.add_WebMessageReceived(&on_msg, &mut token);

            // Reklam engelleyici: listedeki alan adlarina giden istekleri 403 ile kes
            let Ok(env) = core.cast::<ICoreWebView2_2>().and_then(|c| c.Environment()) else { return };
            // Sayfanin kendisi (gezinme) bu kancaya hic girmez: sadece resim, betik, xhr gibi alt istekler
            for ctx in [COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER] {
                let _ = core.AddWebResourceRequestedFilter(w!("*"), ctx);
            }
            let blocker = WebResourceRequestedEventHandler::create(Box::new(move |_, args: Option<ICoreWebView2WebResourceRequestedEventArgs>| {
                let Some(args) = args else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Request()?.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                let host = uri.split("://").nth(1).and_then(|r| r.split(['/', ':', '?', '#']).next()).unwrap_or("");
                if crate::adblock::blocks(host) {
                    let resp = env.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?;
                    args.SetResponse(&resp)?;
                }
                Ok(())
            }));
            let _ = core.add_WebResourceRequested(&blocker, &mut token);
        });
    }

    /// Gorunmeyen sekmeler "dusuk bellek" moduna alinir: WebView2 onbellekleri bosaltip RAM'i geri verir.
    /// Sekmeyi gosterir ama odagi almaz (SW_SHOWNA): arayuzdeki tiklama/surukleme kesilmez
    pub fn show_no_activate(wv: &tauri::Webview) {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNA};
        let _ = wv.with_webview(|pw| unsafe {
            let c = pw.controller();
            let mut hwnd = windows::Win32::Foundation::HWND::default();
            if c.ParentWindow(&mut hwnd).is_ok() && !hwnd.is_invalid() { let _ = ShowWindow(hwnd, SW_SHOWNA); }
            let _ = c.SetIsVisible(true);
        });
    }

    /// Tek bir islemin ozel calisma kumesi (Gorev Yoneticisi "Bellek")
    pub fn private_ws(pid: u32) -> u64 {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2};
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return 0 };
            let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
            let v = if K32GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb).as_bool() { c.PrivateWorkingSetSize as u64 } else {
                let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
                if K32GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb).as_bool() { c.PrivateUsage as u64 } else { 0 }
            };
            let _ = CloseHandle(h);
            v
        }
    }

    pub fn set_low_memory(wv: &tauri::Webview, low: bool) {
        let _ = wv.with_webview(move |pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return };
            if let Ok(c19) = core.cast::<ICoreWebView2_19>() {
                let level = if low { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW } else { COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL };
                let _ = c19.SetMemoryUsageTargetLevel(level);
            }
        });
    }

    /// Gorunmeyen sekmeyi askiya alir (WebView2 TrySuspend): islemciyi birakir, bellegin bir kismini geri verir.
    pub fn suspend(wv: &tauri::Webview) {
        let _ = wv.with_webview(|pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return };
            if let Ok(c3) = core.cast::<ICoreWebView2_3>() {
                let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = c3.TrySuspend(&done);
            }
        });
    }

    /// Frost Capture: sekmenin gorunen kismini PNG olarak kaydeder.
    pub fn capture(wv: &tauri::Webview, app: AppHandle, path: std::path::PathBuf) {
        snapshot(wv, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, move |img| {
            let ok = img.is_some_and(|b| std::fs::write(&path, b).is_ok());
            let _ = app.emit_to("main", "capture-done", serde_json::json!({ "ok": ok, "path": path.display().to_string() }));
        });
    }

    /// Panel acikken sayfanin yerine konan goruntu (yalnizca bellekte)
    pub fn snapshot_jpeg(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<Option<Vec<u8>>>) {
        snapshot(wv, COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG, move |img| { let _ = tx.send(img); });
    }

    /// Sayfa cevap veremezken (confirm gibi sorular) goruntuyu ekrandan alir. Frost onde degilse ya da sayfanin
    /// ustunde baska bir pencere varsa alinmaz: baska programin goruntusu karismasin.
    pub fn snapshot_screen(wv: &tauri::Webview, tx: std::sync::mpsc::Sender<Option<Vec<u8>>>) {
        use windows::Win32::Foundation::{HWND, POINT, RECT};
        use windows::Win32::Graphics::Gdi::*;
        use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow, GetWindowRect, IsWindowVisible, WindowFromPoint, GA_ROOT};
        let _ = wv.with_webview(move |pw| unsafe {
            let shot = || -> Option<Vec<u8>> {
                let mut hwnd = HWND::default();
                pw.controller().ParentWindow(&mut hwnd).ok()?;
                let root = GetAncestor(hwnd, GA_ROOT);
                if !IsWindowVisible(hwnd).as_bool() || GetForegroundWindow() != root { return None; }
                let mut r = RECT::default();
                GetWindowRect(hwnd, &mut r).ok()?;
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                if w < 8 || h < 8 || w > 16000 || h > 16000 { return None; }
                const N: i32 = 8;
                for i in 0..=N { for j in 0..=N {
                    let p = POINT { x: r.left + 2 + (w - 5) * i / N, y: r.top + 2 + (h - 5) * j / N };
                    if GetAncestor(WindowFromPoint(p), GA_ROOT) != root { return None; }
                } }
                let screen = GetDC(None);
                let mem = CreateCompatibleDC(Some(screen));
                let bmp = CreateCompatibleBitmap(screen, w, h);
                let old = SelectObject(mem, bmp.into());
                let copied = BitBlt(mem, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY).is_ok();
                SelectObject(mem, old);
                let stride = (w as usize * 3).div_ceil(4) * 4;
                let size = stride * h as usize;
                let mut info = BITMAPINFO::default();
                info.bmiHeader = BITMAPINFOHEADER { biSize: 40, biWidth: w, biHeight: h, biPlanes: 1, biBitCount: 24, biCompression: BI_RGB.0, biSizeImage: size as u32, ..Default::default() };
                // BMP dosyasi: 14 bayt dosya basligi, 40 bayt goruntu basligi, noktalar
                let mut out = vec![0u8; 54 + size];
                out[..2].copy_from_slice(b"BM");
                out[2..6].copy_from_slice(&((54 + size) as u32).to_le_bytes());
                out[10..14].copy_from_slice(&54u32.to_le_bytes());
                std::ptr::copy_nonoverlapping(&info.bmiHeader as *const _ as *const u8, out.as_mut_ptr().add(14), 40);
                let lines = if copied { GetDIBits(screen, bmp, 0, h as u32, Some(out.as_mut_ptr().add(54) as *mut _), &mut info, DIB_RGB_COLORS) } else { 0 };
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(mem);
                ReleaseDC(None, screen);
                (lines == h).then_some(out)
            };
            let _ = tx.send(shot());
        });
    }

    /// Onde Frost var ve kullanici bilgisayar basinda (ekran suresi icin)
    pub fn in_use(app: &AppHandle, playing: bool) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let Some(own) = tauri::Manager::get_window(app, "main").and_then(|w| w.hwnd().ok()) else { return false };
        unsafe {
            if GetForegroundWindow() != own { return false; }
            let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
            playing || !GetLastInputInfo(&mut li).as_bool() || (windows::Win32::System::SystemInformation::GetTickCount()).wrapping_sub(li.dwTime) < 120_000
        }
    }

    fn snapshot(wv: &tauri::Webview, format: COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT, then: impl FnOnce(Option<Vec<u8>>) + Send + 'static) {
        use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
        use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
        let _ = wv.with_webview(move |pw| unsafe {
            let Ok(core) = pw.controller().CoreWebView2() else { return then(None) };
            let Ok(stream) = CreateStreamOnHGlobal(Default::default(), true) else { return then(None) };
            let s2 = stream.clone();
            let done = CapturePreviewCompletedHandler::create(Box::new(move |res| {
                let mut img = None;
                if let (true, Ok(hg)) = (res.is_ok(), GetHGlobalFromStream(&s2)) {
                    let size = GlobalSize(hg);
                    let ptr = GlobalLock(hg) as *const u8;
                    if !ptr.is_null() {
                        if size > 0 { img = Some(std::slice::from_raw_parts(ptr, size).to_vec()); }
                        let _ = GlobalUnlock(hg);
                    }
                }
                then(img);
                Ok(())
            }));
            let _ = core.CapturePreview(format, &stream, &done);
        });
    }

    /// Frost ve onun WebView2 islemlerinin (alt islemler dahil) toplam ozel bellegi, bayt.
    pub fn memory() -> (u64, usize) {
        use windows::Win32::Foundation::{CloseHandle, FILETIME};
        use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
        use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2};
        use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        unsafe {
            let me = std::process::id();
            let mut pairs = Vec::new();
            if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
                let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
                if Process32FirstW(snap, &mut e).is_ok() {
                    loop {
                        pairs.push((e.th32ProcessID, e.th32ParentProcessID));
                        if Process32NextW(snap, &mut e).is_err() { break; }
                    }
                }
                let _ = CloseHandle(snap);
            }
            // Gorev Yoneticisi'nin "Bellek" sutunu = ozel calisma kumesi (private working set).
            // Agac: Frost ve ondan dogan WebView2 surecleri. Eski bir ebeveyn PID'i baska bir uygulamaya
            // gecmis olabilir, bu yuzden cocuk ebeveynden once baslamissa sayilmaz.
            let start = |pid: u32| -> Option<u64> {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
                let (mut c, mut x, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                let ok = GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u).is_ok();
                let _ = CloseHandle(h);
                ok.then(|| ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
            };
            let mut tree = vec![(me, start(me).unwrap_or(0))];
            let mut i = 0;
            while i < tree.len() {
                let (parent, pstart) = tree[i];
                for &(pid, ppid) in &pairs {
                    if ppid == parent && pid != 0 && !tree.iter().any(|t| t.0 == pid) {
                        if let Some(cs) = start(pid) { if cs >= pstart { tree.push((pid, cs)); } }
                    }
                }
                i += 1;
            }
            let mut total = 0u64;
            for &(pid, _) in &tree {
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                    let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
                    if K32GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb).as_bool() {
                        total += c.PrivateWorkingSetSize as u64;
                    } else {
                        // Windows 10 1809 oncesi: EX2 yok, commit edilen ozel bellege dus
                        let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
                        if K32GetProcessMemoryInfo(h, &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb).as_bool() { total += c.PrivateUsage as u64; }
                    }
                    let _ = CloseHandle(h);
                }
            }
            (total, tree.len())
        }
    }
}

fn tab(app: &AppHandle, label: &str) -> Result<tauri::Webview, String> {
    valid_label(label)?;
    app.get_webview(label).ok_or_else(|| "Sekme bulunamadı".to_string())
}

pub fn navigate(app: &AppHandle, label: &str, url: Url) -> Result<(), String> {
    if !urls::is_tab_safe(&url) { return Err("Bu adres açılamaz".into()); }
    tab(app, label)?.navigate(url).map_err(|e| e.to_string())
}

pub fn action(app: &AppHandle, label: &str, action: &str) -> Result<(), String> {
    let wv = tab(app, label)?;
    let result = match action {
        "back" => wv.eval("history.back()"),
        "forward" => wv.eval("history.forward()"),
        "reload" => wv.reload(),
        "stop" => wv.eval("window.stop()"),
        "focus" => wv.set_focus(),
        "hush" => wv.eval("document.querySelectorAll('video,audio').forEach((m) => m.pause())"),
        _ => return Err("Bilinmeyen işlem".into()),
    };
    result.map_err(|e| e.to_string())
}

/// Yalnizca verilen sekmeyi gosterir, digerlerini gizler. Etiket yoksa hepsi gizlenir
/// (baslangic sayfasi, ayarlar ve komut paneli gibi arayuz ekranlari icin).
/// Etkin sekmeyi (ve Frost Split acikken yanindaki ikinci sekmeyi) gosterir, digerlerini gizler.
type ShownKey = Option<(u64, u64, u64, u64)>;
static SHOWN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, ShownKey>>> = std::sync::LazyLock::new(Default::default);

pub fn show_only(app: &AppHandle, label: Option<&str>, bounds: Bounds, extra: Vec<(String, Bounds)>) -> Result<(), String> {
    for (l, wv) in app.webviews() {
        if !l.starts_with("tab-") { continue; }
        let target = if Some(l.as_str()) == label { Some(bounds) }
            else { extra.iter().find(|(sl, _)| *sl == l).map(|(_, b)| *b) };
        // Ayni durum tekrar uygulanmaz: her senkronda gosterme/boyutlama pencere odagini sayfaya kaydirip
        // kenar cubugundaki surukleme gibi islemleri bozuyordu
        let prev = SHOWN.lock().ok().and_then(|m| m.get(&l).copied());
        if let Some(b) = target {
            let key = Some((b.x.to_bits(), b.y.to_bits(), b.width.to_bits(), b.height.to_bits()));
            if prev != Some(key) {
                wv.set_bounds(b.rect()).map_err(|e| e.to_string())?;
                if !matches!(prev, Some(Some(_))) {
                    #[cfg(windows)]
                    win::show_no_activate(&wv);
                    #[cfg(not(windows))]
                    wv.show().map_err(|e| e.to_string())?;
                    #[cfg(windows)]
                    win::set_low_memory(&wv, false);
                }
                if let Ok(mut m) = SHOWN.lock() { m.insert(l.clone(), key); }
            }
        } else if prev != Some(None) {
            let _ = wv.hide();
            #[cfg(windows)]
            win::set_low_memory(&wv, true);
            if let Ok(mut m) = SHOWN.lock() { m.insert(l.clone(), None); }
        }
    }
    Ok(())
}

/// Gorunmeyen tum sekmeleri askiya alir.
pub fn suspend_hidden(app: &AppHandle, keep: &[String]) {
    for (l, _wv) in app.webviews() {
        if !l.starts_with("tab-") || keep.contains(&l) { continue; }
        #[cfg(windows)]
        win::suspend(&_wv);
    }
}

pub fn print(app: &AppHandle, label: &str) -> Result<(), String> {
    let _wv = tab(app, label)?;
    #[cfg(windows)]
    crate::webext::print(&_wv);
    Ok(())
}

/// Sayfada bul (Ctrl+F): tarayicinin kendi bulma islevi, eslesmeyi secer ve kaydirir
pub fn find(app: &AppHandle, label: &str, text: &str, back: bool) -> Result<(), String> {
    let wv = tab(app, label)?;
    let js = if text.is_empty() { "getSelection().removeAllRanges()".to_string() }
        else { format!("window.find({}, false, {}, true, false, false, false)", serde_json::to_string(text).unwrap_or_default(), back) };
    wv.eval(js).map_err(|e| e.to_string())
}

pub fn capture(app: &AppHandle, label: &str, path: std::path::PathBuf) -> Result<(), String> {
    let _wv = tab(app, label)?;
    #[cfg(windows)]
    win::capture(&_wv, app.clone(), path);
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

pub fn low_memory_ui(_wv: &tauri::Webview) {
    #[cfg(windows)]
    win::set_low_memory(_wv, true);
}

/// (bayt, islem sayisi)
pub fn memory() -> (u64, usize) {
    #[cfg(windows)]
    return win::memory();
    #[cfg(not(windows))]
    (0, 0)
}

pub fn close(app: &AppHandle, label: &str) -> Result<(), String> {
    valid_label(label)?;
    if let Ok(mut m) = SHOWN.lock() { m.remove(label); }
    if let Some(wv) = app.get_webview(label) {
        // WebView2 kaynaklari burada serbest birakilir
        wv.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn zoom(app: &AppHandle, label: &str, factor: f64) -> Result<(), String> {
    tab(app, label)?.set_zoom(factor.clamp(0.25, 5.0)).map_err(|e| e.to_string())
}
