//! Engelli siteler icin hafif yardimci. Yalnizca Frost'un trafigi icin 127.0.0.1'de calisan kucuk bir aktarici:
//! site adresini sifreli DNS ile sorar ve TLS selamlamasini (ClientHello) iki parcaya bolerek gonderir.
//! HTTPS uctan uca sifreli kalir: sertifika eklenmez, icerik cozulmez. VPN degildir, IP adresini gizlemez.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way { Record, Segment, Plain }
const WAYS: [Way; 3] = [Way::Record, Way::Segment, Way::Plain];

struct Shared {
    http: Option<reqwest::Client>,
    dns: Mutex<HashMap<String, (Vec<IpAddr>, Instant)>>,
    /// Sitede en son ise yarayan yol: her baglantida bastan denenmesin
    ways: Mutex<HashMap<String, Way>>,
}

/// Dinlemeye baslar ve portu dondurur. Yalnizca bu bilgisayardan erisilir.
pub fn start() -> std::io::Result<u16> {
    let std = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    std.set_nonblocking(true)?;
    let port = std.local_addr()?.port();
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder().no_proxy().https_only(true).timeout(Duration::from_millis(2500)).build().ok();
    let shared: &'static Shared = Box::leak(Box::new(Shared { http, dns: Default::default(), ways: Default::default() }));
    spawn(async move {
        let Ok(listener) = TcpListener::from_std(std) else { return };
        loop {
            match listener.accept().await {
                Ok((client, _)) => { spawn(async move { let _ = serve(client, shared).await; }); }
                Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    });
    Ok(port)
}

fn spawn(f: impl std::future::Future<Output = ()> + Send + 'static) { tauri::async_runtime::spawn(f); }

async fn serve(mut client: TcpStream, sh: &'static Shared) -> std::io::Result<()> {
    client.set_nodelay(true)?;
    let mut buf = Vec::with_capacity(4096);
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i + 4; }
        if buf.len() > 64 * 1024 || !read_more(&mut client, &mut buf, Duration::from_secs(30)).await? { return Ok(()); }
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let rest = buf.split_off(end);
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    if method == "CONNECT" {
        let Some((host, port)) = split_host(target, 443) else { return fail(client).await };
        let Some(server) = connect(sh, &host, port).await else { return fail(client).await };
        client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?;
        tunnel(client, server, rest, &host, port, sh).await
    } else {
        // Sifresiz http: istek satirindaki tam adres yola cevrilir
        let Some(u) = target.strip_prefix("http://") else { return fail(client).await };
        let (authority, path) = u.split_at(u.find(['/', '?']).unwrap_or(u.len()));
        let Some((host, port)) = split_host(authority.rsplit('@').next().unwrap_or(authority), 80) else { return fail(client).await };
        let Some(mut server) = connect(sh, &host, port).await else { return fail(client).await };
        let slash = if path.starts_with('/') { "" } else { "/" };
        let mut out = format!("{method} {slash}{path} HTTP/1.1\r\n");
        for line in head.lines().skip(1).filter(|l| !l.is_empty()) {
            let name = line.split(':').next().unwrap_or("").to_ascii_lowercase();
            if !matches!(name.as_str(), "connection" | "proxy-connection" | "proxy-authorization" | "keep-alive") { out += line; out += "\r\n"; }
        }
        out += "Connection: close\r\n\r\n";
        let mut data = out.into_bytes();
        let cut = find(&data, host.as_bytes()).map_or(data.len() / 2, |i| i + host.len() / 2);
        data.extend_from_slice(&rest);
        send_split(&mut server, &data, cut).await?;
        pump(client, server).await
    }
}

async fn fail(mut client: TcpStream) -> std::io::Result<()> {
    client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await
}

async fn tunnel(mut client: TcpStream, server: TcpStream, mut hello: Vec<u8>, host: &str, port: u16, sh: &'static Shared) -> std::io::Result<()> {
    if hello.is_empty() && !read_more(&mut client, &mut hello, Duration::from_secs(60)).await? { return Ok(()); }
    let mut server = Some(server);
    if hello[0] != 0x16 {
        let mut s = server.take().expect("ilk baglanti");
        s.write_all(&hello).await?;
        return pump(client, s).await;
    }
    // ClientHello birden cok pakete bolunmus gelebilir: kaydin tamamini bekle
    loop {
        let want = if hello.len() < 5 { 5 } else { 5 + u16::from_be_bytes([hello[3], hello[4]]) as usize };
        if hello.len() >= 5 && hello.len() >= want { break; }
        if !read_more(&mut client, &mut hello, Duration::from_secs(10)).await? { return Ok(()); }
    }
    let known = sh.ways.lock().ok().and_then(|m| m.get(host).copied());
    let order: Vec<Way> = known.into_iter().chain(WAYS.into_iter().filter(|w| Some(*w) != known)).collect();
    for (i, way) in order.iter().enumerate() {
        let Some(mut s) = (match server.take() { Some(s) => Some(s), None => connect(sh, host, port).await }) else { continue };
        if send_hello(&mut s, &hello, host, *way).await.is_err() { continue; }
        let wait = Duration::from_secs(if i + 1 == order.len() { 20 } else { 5 });
        let mut reply = Vec::with_capacity(4096);
        match read_more(&mut s, &mut reply, wait).await {
            // 0x15: TLS uyarisi. Sunucu bolunmus selamlamayi sevmediyse sonraki yol denenir
            Ok(true) if reply[0] != 0x15 || i + 1 == order.len() => {
                if reply[0] != 0x15 { if let Ok(mut m) = sh.ways.lock() { if m.len() > 2000 { m.clear(); } m.insert(host.to_string(), *way); } }
                client.write_all(&reply).await?;
                return pump(client, s).await;
            }
            _ => continue,
        }
    }
    Ok(())
}

async fn send_hello(s: &mut TcpStream, hello: &[u8], host: &str, way: Way) -> std::io::Result<()> {
    let len = u16::from_be_bytes([hello[3], hello[4]]) as usize;
    let cut = find(hello, host.as_bytes()).map_or(5 + len / 2, |i| i + host.len() / 2).clamp(6, 5 + len - 1);
    match way {
        Way::Plain => s.write_all(hello).await,
        Way::Segment => send_split(s, hello, cut).await,
        Way::Record => {
            // Tek TLS kaydi yerine iki kayit: ayni selamlama, site adi iki kayda yayilir
            let mut out = record(&hello[..3], &hello[5..cut]);
            let mid = out.len();
            out.extend(record(&hello[..3], &hello[cut..5 + len]));
            out.extend_from_slice(&hello[5 + len..]);
            send_split(s, &out, mid).await
        }
    }
}

fn record(head: &[u8], body: &[u8]) -> Vec<u8> {
    let mut r = head.to_vec();
    r.extend_from_slice(&(body.len() as u16).to_be_bytes());
    r.extend_from_slice(body);
    r
}

async fn send_split(s: &mut TcpStream, data: &[u8], cut: usize) -> std::io::Result<()> {
    s.write_all(&data[..cut]).await?;
    s.flush().await?;
    tokio::time::sleep(Duration::from_millis(5)).await;
    s.write_all(&data[cut..]).await
}

async fn pump(mut a: TcpStream, mut b: TcpStream) -> std::io::Result<()> {
    tokio::io::copy_bidirectional(&mut a, &mut b).await.map(|_| ())
}

async fn read_more<S: AsyncRead + Unpin>(s: &mut S, buf: &mut Vec<u8>, wait: Duration) -> std::io::Result<bool> {
    let n = timeout(wait, s.read_buf(buf)).await.map_err(|_| std::io::ErrorKind::TimedOut)??;
    Ok(n > 0)
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() { None } else { data.windows(needle.len()).position(|w| w == needle) }
}

fn split_host(s: &str, default: u16) -> Option<(String, u16)> {
    let (host, port) = if let Some(v6) = s.strip_prefix('[') {
        let (h, p) = v6.split_once(']')?;
        (h, p.strip_prefix(':').map_or(Some(default), |p| p.parse().ok())?)
    } else if let Some((h, p)) = s.rsplit_once(':') { (h, p.parse().ok()?) } else { (s, default) };
    (!host.is_empty()).then(|| (host.to_ascii_lowercase(), port))
}

async fn connect(sh: &'static Shared, host: &str, port: u16) -> Option<TcpStream> {
    for ip in resolve(sh, host).await.into_iter().take(4) {
        if let Ok(Ok(s)) = timeout(Duration::from_secs(6), TcpStream::connect(SocketAddr::new(ip, port))).await {
            let _ = s.set_nodelay(true);
            return Some(s);
        }
    }
    None
}

async fn resolve(sh: &'static Shared, host: &str) -> Vec<IpAddr> {
    if let Ok(ip) = host.parse() { return vec![ip]; }
    // Ev agi adlari (modem, yazici) disariya sorulmaz
    let local = !host.contains('.') || [".local", ".lan", ".home", ".internal", ".localhost", ".test"].iter().any(|s| host.ends_with(s));
    if !local {
        if let Some((ips, until)) = sh.dns.lock().ok().and_then(|m| m.get(host).cloned()) {
            if until > Instant::now() { return ips; }
        }
        for url in ["https://1.1.1.1/dns-query", "https://8.8.8.8/resolve"] {
            let Some((ips, ttl)) = doh(sh, url, host).await else { continue };
            if let Ok(mut m) = sh.dns.lock() {
                if m.len() > 2000 { m.clear(); }
                m.insert(host.to_string(), (ips.clone(), Instant::now() + Duration::from_secs(ttl.clamp(60, 1800))));
            }
            return ips;
        }
    }
    tokio::net::lookup_host((host, 0)).await.map(|l| l.map(|a| a.ip()).collect()).unwrap_or_default()
}

async fn doh(sh: &Shared, url: &str, host: &str) -> Option<(Vec<IpAddr>, u64)> {
    let r = sh.http.as_ref()?.get(format!("{url}?name={host}&type=A")).header("accept", "application/dns-json").send().await.ok()?;
    parse_answer(&serde_json::from_slice(&r.bytes().await.ok()?).ok()?)
}

fn parse_answer(v: &serde_json::Value) -> Option<(Vec<IpAddr>, u64)> {
    let a: Vec<(IpAddr, u64)> = v.get("Answer")?.as_array()?.iter()
        .filter(|x| x["type"] == 1)
        .filter_map(|x| Some((x["data"].as_str()?.parse().ok()?, x["TTL"].as_u64().unwrap_or(300)))).collect();
    let ttl = a.iter().map(|x| x.1).min()?;
    Some((a.into_iter().map(|x| x.0).collect(), ttl))
}
