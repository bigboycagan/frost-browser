# Frost Browser

A light, calm and ad-free web browser for Windows, built with [Tauri](https://tauri.app) on Microsoft Edge WebView2.
Every tab runs real WebView2, so sites look and work the way they do in Edge and Chrome, while the shell itself stays a few megabytes.

*Türkçe açıklama aşağıda.*

## Features

- Real tabs on WebView2, with back, forward, reload, stop, home, zoom and full screen
- Smart address bar: `example.com` opens the site, anything else searches (Google, Bing, DuckDuckGo, Yandex or Brave)
- Vertical tabs, three workspaces, drag to reorder, Ctrl+K command panel
- Bookmarks, history, recently closed tabs and downloads, stored locally in SQLite
- Private tabs (not saved to history, cookies dropped when the tab closes)
- Idle tabs go to sleep and free their memory, hidden tabs run in WebView2's low-memory mode
- Built-in ad and tracker blocker, including YouTube video ads (can be turned off in settings)
- Frost Split: two tabs side by side with a draggable divider (Ctrl+Shift+S or the tab's right-click menu)
- Real full screen for videos (YouTube and others)
- Frost Performance: real memory use read from Windows, a Reduce usage button and five modes (Normal, Balanced, Low power, Fast browser, Browser only)
- Frost Peek (Shift+click a link), Frost Sessions, Frost Capture (Ctrl+Shift+E), Frost Clipboard (Ctrl+Shift+V, off by default, memory only)
- Download manager with live progress, pause, resume and a warning for program files
- Find in page (Ctrl+F), site info with HTTPS status, site permissions and cookies
- Pop-up blocker and automatic rejection of cookie banners (never clicks Accept)
- Passwords: import from your old browser's CSV export, encrypted with Windows DPAPI
- Proxy support: route traffic through your own VPN or proxy service (HTTP or SOCKS5)
- Import bookmarks and history from Chrome, Edge, Opera, Opera GX, Brave, Vivaldi and Firefox (passwords are never imported)
- Themes: Black (default), Liquid Glass, Graphite, Sand, Forest, Rose, Light, and your own
- Frost-styled right-click menu and link preview instead of the built-in ones
- Links that open in a new tab (target=_blank) open as Frost tabs
- Automatic updates: Frost checks GitHub Releases on startup and installs a new version in one click (signed update files)
- Pinned tabs that survive restarts and stay asleep until you click them
- Mini video window that stays on top while you switch tabs
- Reader mode, and page translation through Google Translate (the page address goes to Google, only when you press it)
- Automatic game mode: when a game comes to the front, background tabs go to sleep and leave the RAM to it
- Hide this element: right-click anything on a page and it stays hidden next time
- Copied links lose their tracking parameters (utm_…, fbclid, gclid and similar)
- Screen time per site, stored only on your computer, never for private tabs
- Blocked sites (experimental, off by default): encrypted DNS and a split first packet, for Frost only. It is not a VPN and does not hide your IP address
- Internet speed test in the Ctrl+K panel (runs against Cloudflare, only when you start it)
- Turkish and English interface
- No telemetry: Frost collects nothing about you, history and settings stay on your computer

## Download

Get the latest installer from the Releases page. The builds are not code-signed yet ([code signing policy](CODE_SIGNING_POLICY.md)), so Windows SmartScreen shows a warning on first launch: choose **More info**, then **Run anyway**.

## Build from source

Requirements: Windows 10 or 11, Microsoft C++ Build Tools ("Desktop development with C++"), Rust and Node.js LTS.

```
npm install
npm run dev      # development
npm run build    # installer in src-tauri/target/release/bundle/nsis/
```

| Path | What it does |
| --- | --- |
| `src/index.html` | The whole interface (HTML, CSS and JS) |
| `src-tauri/src/browser.rs` | One WebView2 per tab, navigation rules, downloads, private tabs |
| `src-tauri/src/db.rs` | SQLite storage |
| `src-tauri/src/webext.rs` | Permissions, dialogs, right-click menu and other WebView2 features |
| `src-tauri/src/game.rs` | Automatic game mode (reads the program path and window size only) |
| `src-tauri/src/unblock.rs` | Local helper behind the Blocked sites setting |
| `src-tauri/src/import.rs` | Importing from other browsers |
| `src-tauri/src/urls.rs` | Address bar parsing and URL safety checks |
| `scripts/sign-windows.ps1` | Authenticode signing and verification |

## Code signing policy

Windows builds are signed for free through the SignPath Foundation open source program. See [CODE_SIGNING_POLICY.md](CODE_SIGNING_POLICY.md).

## Security

Websites in tabs get no access to Frost's own commands: every command checks that it was called by the Frost interface itself.
Only `http`, `https` and `about:blank` open in tabs. `mailto:`, `tel:` and `sms:` go to the system app, and every other scheme is blocked.

## License

The code is licensed under the [Mozilla Public License 2.0](LICENSE).
The Frost name and logo are not covered by the license. See [TRADEMARK.md](TRADEMARK.md).
Reader mode uses Mozilla Readability, see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

---

## Türkçe

Frost Browser, Windows için hafif, sakin ve reklamsız bir web tarayıcısı. Tauri ve Microsoft Edge WebView2 ile yapıldı.
Her sekme gerçek bir WebView2 olduğu için siteler Edge ve Chrome'daki gibi açılır, tarayıcının kendisi ise birkaç megabayt tutar.

**Öne çıkanlar:** dikey sekmeler ve çalışma alanları, akıllı adres çubuğu, yer imleri, geçmiş, indirmeler, gizli sekme,
uyuyan sekmeler, sabit sekmeler, küçük video penceresi, okuma modu, sayfa çevirisi, otomatik oyun modu, istemediğin öğeyi gizleme,
takip kodu olmadan link kopyalama, site başına ekran süresi, hız testi, reklam engelleyici, diğer tarayıcılardan aktarma, 7 hazır tema ve kendi temanı oluşturma, Türkçe ve İngilizce arayüz.
Frost senin hakkında veri toplamaz, geçmişin ve ayarların bilgisayarında kalır. Çeviriye basınca sayfanın adresi Google'a gider.

**Lisans:** Kod [MPL-2.0](LICENSE) ile açık kaynaktır. Frost adı ve logosu lisansa dahil değildir, ayrıntılar [TRADEMARK.md](TRADEMARK.md) dosyasında.

---

© 2026 bigboycagan
