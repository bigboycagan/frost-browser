# Frost Browser

Microsoft Edge WebView2 motoruyla çalışan, Tauri tabanlı hafif bir Windows tarayıcısı.

## Yapı

- `src/index.html`: arayüzün tamamı (HTML, CSS, JS tek dosyada)
- `src-tauri/src/main.rs`: arayüzün çağırdığı komutlar (yalnızca Frost arayüzü çağırabilir, sitelere kapalı)
- `src-tauri/src/browser.rs`: her sekme için ayrı WebView2, gezinme, indirmeler, gizli sekme, dış protokoller
- `src-tauri/src/db.rs`: SQLite (yer imleri, geçmiş, ayarlar, indirmeler, kapatılan sekmeler, oturum)
- `src-tauri/src/import.rs`: Chrome, Edge, Opera, Opera GX, Brave, Vivaldi ve Firefox'tan yer imi ve geçmiş aktarma
- `src-tauri/src/urls.rs`: adres çubuğu (site mi, arama mı) ve adres denetimi
- `design/`: logo (SVG)
- `scripts/sign-windows.ps1`: Authenticode imzalama ve doğrulama
- `.github/workflows/release.yml`: Windows'ta derleme, sertifika verilirse imzalama

## Windows'ta derleme

Gerekenler: Microsoft C++ Build Tools ("Desktop development with C++"), Rust, Node.js LTS.

```
npm install
npm run dev      # geliştirme
npm run build    # kurulum dosyası: src-tauri/target/release/bundle/nsis/
```

## İmzalama

Kurulum dosyası şu an imzasız. Windows ilk açılışta "Windows bilgisayarınızı korudu" uyarısı gösterir.
Bunu kaldırmak için bir kod imzalama sertifikası (OV veya EV) gerekir. Sertifikayla:

```
$env:FROST_CERT_PATH = "C:\yol\frost.pfx"
$env:FROST_CERT_PASSWORD = "..."
.\scripts\sign-windows.ps1 "src-tauri\target\release\FrostBrowser.exe" "src-tauri\target\release\bundle\nsis\Frost Browser_0.2.0_x64-setup.exe"
```

Betik imzaladıktan sonra `signtool verify` ile imzayı doğrular.
