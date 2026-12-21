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
        assert!(resolve("file:///C:/Windows", "google").as_str().starts_with("https://www.google.com/search"));
        assert!(resolve("merhaba", "google").as_str().starts_with("https://www.google.com/search?q=merhaba"));
        assert!(resolve("türkçe.com.tr", "google").as_str().starts_with("https://xn--"));
        assert!(resolve("1.5", "google").as_str().contains("search"));
    }

    #[test]
    fn tab_safety() {
        assert!(is_tab_safe(&Url::parse("https://a.com").unwrap()));
        assert!(!is_tab_safe(&Url::parse("file:///etc/passwd").unwrap()));
        assert!(!is_tab_safe(&Url::parse("javascript:alert(1)").unwrap()));
        assert!(!is_tab_safe(&Url::parse("data:text/html,hi").unwrap()));
    }
}
