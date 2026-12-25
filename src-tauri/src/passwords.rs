//! Frost'un kendi sifre kasasi. Sifreler diger tarayicilarin kasalarindan OKUNMAZ:
//! kullanici eski tarayicisindan CSV olarak disa aktarir, Frost bunu ice alir.
//! Her sifre Windows DPAPI ile (yalnizca bu Windows kullanicisi cozebilir), Linux'ta cuzdandaki anahtarla sifrelenip SQLite'ta saklanir
//! ve yalnizca ayni sitede (origin) otomatik doldurulur.

use rusqlite::{params, Connection};

pub fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS passwords (id INTEGER PRIMARY KEY, origin TEXT NOT NULL, username TEXT NOT NULL, secret BLOB NOT NULL, UNIQUE(origin, username));",
    ).map_err(|e| e.to_string())
}

/// "https://accounts.google.com/signin" -> "https://accounts.google.com"
pub fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") { return None; }
    Some(u.origin().ascii_serialization())
}

/// Tirnakli alanlari destekleyen kucuk CSV okuyucu
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => { field.push('"'); chars.next(); }
            ('"', _) => quoted = !quoted,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\n', false) => { row.push(std::mem::take(&mut field)); rows.push(std::mem::take(&mut row)); }
            ('\r', false) => {}
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() { row.push(field); rows.push(row); }
    rows
}

/// Chrome/Edge/Opera/Brave (name,url,username,password,note) ve Firefox (url,username,password,...) bicimleri
pub fn import_csv(conn: &Connection, text: &str) -> Result<usize, String> {
    let rows = parse_csv(text);
    let header: Vec<String> = rows.first().ok_or("Dosya boş")?.iter().map(|h| h.trim().to_ascii_lowercase()).collect();
    let col = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let (Some(cu), Some(cn), Some(cp)) = (col(&["url", "origin", "login_uri"]), col(&["username", "login_username"]), col(&["password", "login_password"])) else {
        return Err("Bu bir şifre CSV dosyası gibi görünmüyor".into());
    };
    let mut n = 0;
    for r in rows.iter().skip(1) {
        let (Some(url), Some(user), Some(pass)) = (r.get(cu), r.get(cn), r.get(cp)) else { continue };
        let Some(origin) = origin_of(url.trim()) else { continue };
        if pass.is_empty() { continue; }
        let secret = protect(pass.as_bytes())?;
        conn.execute(
            "INSERT INTO passwords(origin, username, secret) VALUES(?1, ?2, ?3) ON CONFLICT(origin, username) DO UPDATE SET secret=excluded.secret",
            params![origin, user, secret],
        ).map_err(|e| e.to_string())?;
        n += 1;
    }
    Ok(n)
}

pub fn save(conn: &Connection, origin: &str, user: &str, pass: &str) -> Result<(), String> {
    let secret = protect(pass.as_bytes())?;
    conn.execute(
        "INSERT INTO passwords(origin, username, secret) VALUES(?1, ?2, ?3) ON CONFLICT(origin, username) DO UPDATE SET secret=excluded.secret",
        params![origin, user, secret],
    ).map(|_| ()).map_err(|e| e.to_string())
}

/// Bu kullanici adi ve sifre zaten kayitli mi (tekrar sorulmasin)
pub fn is_saved(conn: &Connection, origin: &str, user: &str, pass: &str) -> bool {
    conn.query_row("SELECT secret FROM passwords WHERE origin=?1 AND username=?2", params![origin, user], |r| r.get::<_, Vec<u8>>(0))
        .ok().and_then(|s| unprotect(&s).ok()).is_some_and(|p| p == pass.as_bytes())
}

/// Bu site icin kayit var mi (sifre cozulmeden)
#[cfg_attr(windows, allow(dead_code))]
pub fn has(conn: &Connection, origin: &str) -> bool {
    conn.query_row("SELECT 1 FROM passwords WHERE origin=?1 LIMIT 1", [origin], |_| Ok(())).is_ok()
}

pub fn count(conn: &Connection) -> usize {
    conn.query_row("SELECT COUNT(*) FROM passwords", [], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
}

pub fn clear(conn: &Connection) -> Result<(), String> {
    conn.execute("DELETE FROM passwords", []).map(|_| ()).map_err(|e| e.to_string())
}

/// Bu site icin ilk kayit (kullanici adi, sifre)
pub fn lookup(conn: &Connection, origin: &str) -> Option<(String, String)> {
    let (user, secret): (String, Vec<u8>) = conn.query_row(
        "SELECT username, secret FROM passwords WHERE origin=?1 ORDER BY id LIMIT 1", [origin],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).ok()?;
    let plain = unprotect(&secret).ok()?;
    Some((user, String::from_utf8(plain).ok()?))
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>, String> { dpapi(data, true) }
#[cfg(windows)]
fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> { dpapi(data, false) }

#[cfg(windows)]
fn dpapi(data: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN};
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB::default();
        let res = if encrypt {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        res.map_err(|e| e.to_string())?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Ok(v)
    }
}

/// Sifrelemeye hazir ol. Linux'ta anahtari cuzdandan alir (kullaniciya soru cikabilir): veritabani kilidi tutulurken cagrilmaz.
#[cfg(windows)]
pub fn unlock() -> Result<(), String> { Ok(()) }
#[cfg(target_os = "linux")]
pub fn unlock() -> Result<(), String> {
    static ASK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ASK.lock();
    if KEY.get().is_none() { let _ = KEY.set(crate::sys::wallet_key()?); }
    Ok(())
}
#[cfg(target_os = "linux")]
static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();

/// Linux: AES-256-GCM, basta 12 baytlik rastgele sayi. Anahtar masaustunun parola cuzdaninda (linux/sys.rs)
#[cfg(target_os = "linux")]
fn protect(data: &[u8]) -> Result<Vec<u8>, String> { seal(KEY.get().ok_or("Parola cüzdanı kilitli")?, data) }
#[cfg(target_os = "linux")]
fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> { unseal(KEY.get().ok_or("Parola cüzdanı kilitli")?, data) }

#[cfg(target_os = "linux")]
fn seal(key: &[u8; 32], data: &[u8]) -> Result<Vec<u8>, String> {
    use ring::{aead, rand::SecureRandom};
    let bad = |_| "Şifrelenemedi".to_string();
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(bad)?);
    let mut nonce = [0u8; 12];
    ring::rand::SystemRandom::new().fill(&mut nonce).map_err(bad)?;
    let mut body = data.to_vec();
    key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::empty(), &mut body).map_err(bad)?;
    Ok([&nonce[..], &body].concat())
}
#[cfg(target_os = "linux")]
fn unseal(key: &[u8; 32], data: &[u8]) -> Result<Vec<u8>, String> {
    use ring::aead;
    let bad = |_| "Şifre çözülemedi".to_string();
    let (nonce, body) = data.split_at_checked(12).ok_or("Şifre çözülemedi")?;
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(bad)?);
    let mut body = body.to_vec();
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(bad)?;
    key.open_in_place(nonce, aead::Aad::empty(), &mut body).map(|p| p.to_vec()).map_err(bad)
}

/// Sayfadaki giris formunu doldurur. Degerler JSON olarak kacirilir.
pub fn fill_script(user: &str, pass: &str) -> String {
    let u = serde_json::to_string(user).unwrap_or_default();
    let p = serde_json::to_string(pass).unwrap_or_default();
    format!(r#"(() => {{
  const U = {u}, P = {p};
  const set = (el, v) => {{ const d = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value"); d.set.call(el, v); el.dispatchEvent(new Event("input", {{ bubbles: true }})); el.dispatchEvent(new Event("change", {{ bubbles: true }})); }};
  const fill = () => {{
    const pw = [...document.querySelectorAll('input[type="password"]')].find((x) => x.offsetParent !== null && !x.value);
    const form = pw ? (pw.form || document) : document;
    // Sayfada sifre kutusu yoksa yalnizca acikca kullanici adi istenen kutu doldurulur (arama kutulari degil)
    if (!pw) {{
      const id = [...document.querySelectorAll('input[autocomplete~="username"], input[name="identifier"], input[name="loginfmt"]')].find((x) => x.offsetParent !== null && !x.value);
      if (id && U) set(id, U);
      return !!id;
    }}
    const user = [...form.querySelectorAll('input[type="email"], input[type="text"], input[autocomplete="username"], input[name*="user" i], input[name*="mail" i], input[id*="user" i], input[id*="mail" i]')].find((x) => x.offsetParent !== null && !x.value);
    if (user && U) set(user, U);
    if (pw) {{ set(pw, P); return true; }}
    return !!user;
  }};
  if (!fill()) {{ let n = 0; const t = setInterval(() => {{ if (fill() || ++n > 10) clearInterval(t); }}, 700); }}
}})();"#)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn sealed_and_back() {
        let k = [7u8; 32];
        let a = super::seal(&k, b"gizli").unwrap();
        assert!(!a.windows(5).any(|w| w == b"gizli"));
        assert_ne!(a, super::seal(&k, b"gizli").unwrap());
        assert_eq!(super::unseal(&k, &a).unwrap(), b"gizli");
        assert!(super::unseal(&[8u8; 32], &a).is_err());
        assert!(super::unseal(&k, &a[..5]).is_err());
    }
}
