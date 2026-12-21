//! Yerlesik reklam ve izleyici engelleyici. Bilinen reklam/izleme alan adlarina giden
//! istekler sayfaya ulasmadan durdurulur. Liste kucuk ve bellekte sabit durur (RAM maliyeti ~0).

use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(true);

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

#[cfg(test)]
mod tests {
    #[test]
    fn sorted() { let mut v = super::DOMAINS.to_vec(); v.sort(); assert_eq!(v, super::DOMAINS); }
}
