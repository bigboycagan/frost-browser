//! Adres cubugu girdisini guvenli bir URL'ye cevirir.

use url::Url;

/// Arama motoru kimligini sorgu URL'sine cevirir.
pub fn search_url(engine: &str, query: &str) -> Url {
    let base = match engine {
        "bing" => "https://www.bing.com/search",
        "duckduckgo" => "https://duckduckgo.com/",
        "yandex" => "https://yandex.com.tr/search/",
        "brave" => "https://search.brave.com/search",
        _ => "https://www.google.com/search",
    };
    let key = if engine == "yandex" { "text" } else { "q" };
    let mut url = Url::parse(base).expect("sabit arama adresi gecerli");
    url.query_pairs_mut().append_pair(key, query);
    url
}

/// Sekmede acilmasina izin verilen adresler: yalnizca http, https ve about:blank.
pub fn is_tab_safe(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => url.host_str().is_some(),
        "about" => url.as_str() == "about:blank",
        _ => false,
    }
}

/// Bilgisayardaki dosyalar (file://). Yalnizca kullanicinin actigi (cift tik, surukleme, adres cubugu) ya da baska bir
/// yerel sayfanin gosterdigi adresler buraya gelir: sitelerin file:// adresine gitmesini tarayici motoru zaten engeller.
pub fn is_file(url: &Url) -> bool {
    url.scheme() == "file"
}

/// Dosya yolunu adrese cevirir: C:\Klasor\index.html, \\sunucu\paylasim\a.html ya da file:///C:/...
pub fn file_url(input: &str) -> Option<Url> {
    let text = input.trim().trim_matches('"').trim();
    if text.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:")) {
        return Url::parse(text).ok().filter(|u| is_file(u) && u.path().len() > 1);
    }
    let path = std::path::Path::new(text);
    if path.is_absolute() { Url::from_file_path(path).ok() } else { None }
}

/// Komut satirindaki adresler ve dosyalar. Dosya yolu goreli olabilir; yalnizca gercekten var olan dosyalar acilir.
pub fn from_args(args: &[String], cwd: &std::path::Path) -> Vec<String> {
    args.iter().skip(1).filter_map(|a| {
        let a = a.trim_matches('"');
        if let Ok(u) = Url::parse(a) {
            if matches!(u.scheme(), "http" | "https") { return Some(u.to_string()); }
            if is_file(&u) { return file_url(a).map(|u| u.to_string()); }
        }
        let path = cwd.join(a);
        if a.is_empty() || !path.is_file() { return None; }
        Url::from_file_path(path).ok().map(|u| u.to_string())
    }).collect()
}

fn looks_like_host(s: &str) -> bool {
    let host = s.split(['/', '?', '#']).next().unwrap_or("");
    let host_only = host.rsplit_once(':').map_or(host, |(h, port)| {
        if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) { h } else { host }
    });
    if host_only.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if host_only.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    let labels: Vec<&str> = host_only.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty() && l.len() <= 63 && l.chars().all(|c| c.is_alphanumeric() || c == '-')
                && !l.starts_with('-') && !l.ends_with('-')
        })
        && labels.last().is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_alphabetic()))
}

/// "example.com" -> site, "https://..." -> dogrudan, "yarin hava" -> arama.
pub fn resolve(input: &str, engine: &str) -> Url {
    let text = input.trim();
    if text.is_empty() {
        return search_url(engine, "");
    }
    if let Some(url) = file_url(text) { return url; }
    let has_space = text.chars().any(char::is_whitespace);
    if !has_space {
        if let Ok(url) = Url::parse(text) {
            if matches!(url.scheme(), "http" | "https") && url.host_str().is_some() {
                return url;
            }
        }
        if looks_like_host(text) {
            let scheme = if text.starts_with("localhost") || text.split(['/', ':']).next().is_some_and(|h| h.parse::<std::net::Ipv4Addr>().is_ok()) {
                "http"
            } else {
                "https"
            };
            if let Ok(url) = Url::parse(&format!("{scheme}://{text}")) {
                return url;
            }
        }
    }
    search_url(engine, text)
}

/// Kopyalanan linkten yalnizca reklam ve takip kodlarini ayiklar. Linkin geri kalani harfi harfine ayni kalir.
pub fn strip_tracking(link: &str) -> String {
    let Ok(u) = Url::parse(link) else { return link.to_string() };
    if !matches!(u.scheme(), "http" | "https") { return link.to_string(); }
    let Some(q) = link.find('?').filter(|q| link.find('#').is_none_or(|h| *q < h)) else { return link.to_string() };
    let end = link.find('#').unwrap_or(link.len());
    let host = u.host_str().unwrap_or("").trim_start_matches("www.").to_string();
    let on = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    let amazon = host.split('.').any(|p| p == "amazon");
    let tracks = |pair: &str| {
        let key = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
        const ALWAYS: &[&str] = &["fbclid", "gclid", "gclsrc", "gbraid", "wbraid", "dclid", "msclkid", "yclid", "ymclid", "ysclid", "ttclid", "twclid", "li_fat_id", "igshid", "igsh", "mc_eid", "mc_cid",
            "_hsenc", "_hsmi", "mkt_tok", "vero_id", "oly_anon_id", "oly_enc_id", "srsltid", "_gl", "gad_source", "gad_campaignid", "epik", "wickedid", "mibextid", "ref_src", "ref_url", "__twitter_impression"];
        key.starts_with("utm_") || ALWAYS.contains(&key.as_str())
            || (on("youtube.com") || on("youtu.be")) && matches!(key.as_str(), "si" | "pp" | "feature")
            || on("spotify.com") && matches!(key.as_str(), "si" | "nd")
            || (on("x.com") || on("twitter.com")) && matches!(key.as_str(), "s" | "t") && u.path().contains("/status/")
            || on("tiktok.com") && matches!(key.as_str(), "_r" | "_t" | "is_from_webapp" | "sender_device" | "is_copy_url")
            || amazon && (key.starts_with("pd_rd_") || key.starts_with("pf_rd_") || matches!(key.as_str(), "ref_" | "crid" | "sprefix" | "qid"))
    };
    let kept: Vec<&str> = link[q + 1..end].split('&').filter(|p| !tracks(p)).collect();
    if kept.is_empty() { format!("{}{}", &link[..q], &link[end..]) } else { format!("{}?{}{}", &link[..q], kept.join("&"), &link[end..]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_inputs() {
        assert_eq!(resolve("example.com", "google").as_str(), "https://example.com/");
        assert_eq!(resolve("https://example.com/a?b=1", "google").as_str(), "https://example.com/a?b=1");
        assert_eq!(resolve("github.com/tauri-apps", "google").as_str(), "https://github.com/tauri-apps");
        assert_eq!(resolve("localhost:3000", "google").as_str(), "http://localhost:3000/");
        assert!(resolve("weather tomorrow", "google").as_str().starts_with("https://www.google.com/search?q=weather+tomorrow"));
        assert!(resolve("yarın hava", "duckduckgo").as_str().starts_with("https://duckduckgo.com/?q="));
        assert!(resolve("javascript:alert(1)", "google").as_str().starts_with("https://www.google.com/search"));
        assert!(resolve("merhaba", "google").as_str().starts_with("https://www.google.com/search?q=merhaba"));
        assert!(resolve("türkçe.com.tr", "google").as_str().starts_with("https://xn--"));
        assert!(resolve("1.5", "google").as_str().contains("search"));
    }

    #[test]
    fn opens_local_files() {
        assert_eq!(resolve("file:///C:/Sitem/index.html", "google").as_str(), "file:///C:/Sitem/index.html");
        assert!(resolve("file:", "google").as_str().starts_with("https://www.google.com/search"));
        let dir = std::env::temp_dir().join("frost deneme ş");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("index.html");
        std::fs::write(&file, "x").unwrap();
        let want = Url::from_file_path(&file).unwrap();
        let path = file.to_string_lossy().to_string();
        assert_eq!(resolve(&path, "google"), want);
        assert_eq!(resolve(&format!("\"{path}\""), "google"), want);
        let args = |list: &[&str]| from_args(&std::iter::once("frost.exe").chain(list.iter().copied()).map(String::from).collect::<Vec<_>>(), &dir);
        assert_eq!(args(&[&path]), [want.as_str()]);
        assert_eq!(args(&["index.html", "https://a.com/", "yok.html", "--flag", "", "javascript:alert(1)"]), [want.as_str(), "https://a.com/"]);
        #[cfg(windows)]
        assert_eq!(resolve(r"C:\Sitem\a b.html", "google").as_str(), "file:///C:/Sitem/a%20b.html");
    }

    #[test]
    fn tab_safety() {
        assert!(is_tab_safe(&Url::parse("https://a.com").unwrap()));
        assert!(!is_tab_safe(&Url::parse("file:///etc/passwd").unwrap()));
        assert!(!is_tab_safe(&Url::parse("javascript:alert(1)").unwrap()));
        assert!(!is_tab_safe(&Url::parse("data:text/html,hi").unwrap()));
    }

    #[test]
    fn strips_tracking() {
        let s = strip_tracking;
        assert_eq!(s("https://a.com/x?utm_source=q&id=5&fbclid=z#b?utm_x=1"), "https://a.com/x?id=5#b?utm_x=1");
        assert_eq!(s("https://a.com/x?utm_source=q#b"), "https://a.com/x#b");
        assert_eq!(s("https://youtu.be/abc?si=1&t=42"), "https://youtu.be/abc?t=42");
        assert_eq!(s("https://www.youtube.com/watch?v=abc&list=L&pp=x&si=2"), "https://www.youtube.com/watch?v=abc&list=L");
        assert_eq!(s("https://x.com/a/status/1?s=20&t=zz"), "https://x.com/a/status/1");
        assert_eq!(s("https://x.com/search?q=a&t=1"), "https://x.com/search?q=a&t=1");
        assert_eq!(s("https://a.com/?s=20&t=5&si=1&q=a%20b+c&bos&"), "https://a.com/?s=20&t=5&si=1&q=a%20b+c&bos&");
        assert_eq!(s("https://a.com/#x?fbclid=1"), "https://a.com/#x?fbclid=1");
        assert_eq!(s("mailto:a@b.c?utm_source=1"), "mailto:a@b.c?utm_source=1");
        assert_eq!(s("https://www.amazon.com.tr/dp/B0?ref_=x&th=1&pd_rd_w=2"), "https://www.amazon.com.tr/dp/B0?th=1");
    }
}
