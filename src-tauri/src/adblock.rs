//! Yerlesik reklam ve izleyici engelleyici. Bilinen reklam/izleme alan adlarina giden
//! istekler sayfaya ulasmadan durdurulur. Liste kucuk ve bellekte sabit durur (RAM maliyeti ~0).

use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(true);
pub static POPUPS: AtomicBool = AtomicBool::new(true);
pub static COOKIE_BANNERS: AtomicBool = AtomicBool::new(true);

/// Kullanici tiklamadan acilan pencereleri (pop-up) durdurur; engellenince arayuze haber verir.
pub const POPUP_SCRIPT: &str = r#"
(() => {
  const open = window.open;
  window.open = function (url, ...rest) {
    if (navigator.userActivation && !navigator.userActivation.isActive) {
      try { window.chrome.webview.postMessage(JSON.stringify({ frost: "popup", url: String(new URL(url, location.href)) })); } catch (_) {}
      return null;
    }
    return open.call(this, url, ...rest);
  };
})();
"#;

/// Cerez bannerlari: once "Reddet" dugmesi aranir; bulunamazsa banner gizlenir. "Kabul et"e asla basilmaz.
pub const COOKIE_SCRIPT: &str = r##"
(() => {
  if (window.top !== window) return;
  const rejectSel = ["#onetrust-reject-all-handler", "#CybotCookiebotDialogBodyButtonDecline", "#didomi-notice-disagree-button",
    ".fc-cta-do-not-consent", "button.sp_choice_type_REJECT_ALL", "[data-testid='uc-deny-all-button']", ".cmplz-deny", "#truste-consent-required",
    ".qc-cmp2-summary-buttons button[mode='secondary']", "button[aria-label='Reject all']", "button[aria-label='Tümünü reddet']"];
  const words = /^(reject all|reject|decline|deny|refuse|tümünü reddet|reddet|hepsini reddet|kabul etme|alle ablehnen|ablehnen|tout refuser|refuser|rechazar todo|rifiuta tutto)$/i;
  const hideCss = "#onetrust-banner-sdk,#onetrust-consent-sdk,#CybotCookiebotDialog,.fc-consent-root,#didomi-host,.qc-cmp2-container,#usercentrics-root,.cmplz-cookiebanner,#cookie-law-info-bar,.cc-window,#cookiescript_injected,#truste-consent-track{display:none!important}html,body{overflow:auto!important}";
  let done = false, tries = 0;
  const tryReject = () => {
    if (done) return true;
    for (const s of rejectSel) { const b = document.querySelector(s); if (b && b.offsetParent !== null) { b.click(); return (done = true); } }
    const scope = document.querySelectorAll("[id*='cookie' i] button, [class*='cookie' i] button, [id*='consent' i] button, [class*='consent' i] button, [role='dialog'] button");
    for (const b of scope) { if (words.test((b.innerText || "").trim())) { b.click(); return (done = true); } }
    return false;
  };
  const hide = () => { if (document.getElementById("frost-cmp")) return; const st = document.createElement("style"); st.id = "frost-cmp"; st.textContent = hideCss; (document.head || document.documentElement).appendChild(st); };
  const loop = () => { if (tryReject()) return; if (++tries > 12) return hide(); setTimeout(loop, 800); };
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", loop, { once: true }); else loop();
})();
"##;

pub fn set_enabled(on: bool) { ENABLED.store(on, Ordering::Relaxed); }
pub fn enabled() -> bool { ENABLED.load(Ordering::Relaxed) }

/// Alfabetik sirali olmali (ikili arama).
const DOMAINS: &[&str] = &[
    "2mdn.net", "33across.com", "360yield.com", "adcolony.com", "addthis.com", "adform.net", "adhigh.net",
    "adkernel.com", "adnxs.com", "adroll.com", "adrta.com", "ads-twitter.com", "ads.linkedin.com",
    "ads.pubmatic.com", "ads.yahoo.com", "adsafeprotected.com", "adservice.google.com", "adsrvr.org",
    "adsterra.com", "adtech.de", "adtelligent.com", "advertising.com", "adzerk.net", "amazon-adsystem.com",
    "an.yandex.ru", "app-measurement.com", "appnexus.com", "bidswitch.net", "bluekai.com", "branch.io",
    "casalemedia.com", "chartbeat.com", "chartbeat.net", "clarity.ms", "contextweb.com", "crazyegg.com",
    "criteo.com", "criteo.net", "crwdcntrl.net", "demdex.net", "doubleclick.net", "doubleverify.com",
    "exoclick.com", "exponential.com", "eyeota.net", "flashtalking.com", "googleadservices.com",
    "googlesyndication.com", "googletagservices.com", "gumgum.com", "hotjar.com", "hotjar.io",
    "imasdk.googleapis.com", "indexww.com", "inmobi.com", "juicyads.com", "krxd.net", "lijit.com",
    "media.net", "mediavine.com", "moatads.com", "mookie1.com", "mouseflow.com", "openx.net", "outbrain.com",
    "pagead2.googlesyndication.com", "popads.net", "popcash.net", "propellerads.com", "pubmatic.com",
    "quantcount.com", "quantserve.com", "revcontent.com", "rfihub.com", "rlcdn.com", "rubiconproject.com",
    "scorecardresearch.com", "serving-sys.com", "sharethrough.com", "smaato.net", "smartadserver.com",
    "spotxchange.com", "taboola.com", "tapad.com", "teads.tv", "tremorhub.com", "tribalfusion.com",
    "triplelift.com", "turn.com", "unityads.unity3d.com", "yieldmo.com", "zedo.com",
];

pub fn blocks(host: &str) -> bool {
    if !ENABLED.load(Ordering::Relaxed) { return false; }
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let mut h = host.as_str();
    loop {
        if DOMAINS.binary_search(&h).is_ok() { return true; }
        match h.find('.') { Some(i) => h = &h[i + 1..], None => return false }
    }
}

/// YouTube'un kendi adresindeki reklam istekleri (video ve sayfa istekleri gecer)
pub fn blocks_url(host: &str, url: &str) -> bool {
    if !enabled() || !(host == "youtube.com" || host.ends_with(".youtube.com") || host.ends_with(".youtube-nocookie.com")) { return false; }
    let path = url.split_once("://").and_then(|(_, r)| r.find('/').map(|i| &r[i..])).unwrap_or("");
    path.starts_with("/pagead/") || path.starts_with("/api/stats/ads")
}

#[cfg(test)]
mod tests {
    #[test]
    fn youtube() {
        let b = |u: &str| super::blocks_url(u.split('/').nth(2).unwrap(), u);
        assert!(b("https://www.youtube.com/pagead/viewthroughconversion/1/") && b("https://www.youtube.com/api/stats/ads?ver=2"));
        assert!(!b("https://www.youtube.com/watch?v=pagead") && !b("https://www.youtube.com/api/stats/watchtime?x=/pagead/") && !b("https://ornek.com/pagead/"));
    }
    #[test]
    fn sorted() { let mut v = super::DOMAINS.to_vec(); v.sort(); assert_eq!(v, super::DOMAINS); }
}
