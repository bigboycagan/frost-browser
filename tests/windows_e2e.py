"""Frost'u gercek Windows'ta acar ve gercek fareyle dener (GitHub Actions).
Kullanim: python windows_e2e.py pencere <FrostBrowser.exe>  |  python windows_e2e.py guncelleme <eski surumlu FrostBrowser.exe>
            python windows_e2e.py dosya <Frost-Setup.exe ile ayni klasordeki FrostBrowser.exe>
            python windows_e2e.py youtube <FrostBrowser.exe>   (gercek YouTube)"""
import base64, ctypes, ctypes.wintypes as wt, http.server, io, json, os, subprocess, sys, threading, time, urllib.request
from pathlib import Path
from playwright.sync_api import sync_playwright
from PIL import ImageGrab

PART, EXE = sys.argv[1], sys.argv[2]
OUT = Path("e2e-out"); OUT.mkdir(exist_ok=True)
DL = Path(os.environ["USERPROFILE"]) / "Downloads"
DATA = Path(os.environ["APPDATA"]) / "com.frost.browser"
SIZE = 6_000_000
u32 = ctypes.windll.user32
u32.SetProcessDPIAware()
fails = []

def ok(name, cond, extra=""):
    print(("ok   " if cond else "FAIL ") + name, extra, flush=True)
    if not cond: fails.append(name)
def shot(name):
    img = ImageGrab.grab(all_screens=True); img.save(OUT / f"{name}.png")
    buf = io.BytesIO(); img.convert("RGB").save(buf, "JPEG", quality=60)
    print(f"IMG {name} {base64.b64encode(buf.getvalue()).decode()}", flush=True)
pump = lambda: None  # playwright yeni sayfalari ancak bir cagri yapilinca gorur
def until(fn, secs=15):
    end, last = time.time() + secs, None
    while time.time() < end:
        try:
            v = fn()
            if v: return v
        except Exception as e: last = e
        try: pump()
        except Exception as e: last = e
        time.sleep(0.15)
    print("     zaman doldu", repr(last)[:300], flush=True)
    return None

class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        if self.path.startswith("/dosya"):
            self.send_response(200); self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", 'attachment; filename="deneme.bin"'); self.send_header("Content-Length", str(SIZE)); self.end_headers()
            try:
                for _ in range(60): self.wfile.write(b"x" * (SIZE // 60)); time.sleep(0.12)
            except OSError: pass
            return
        body = f"<!doctype html><title>Sayfa {self.path[1:]}</title><body style='background:#246;color:#fff;font:40px sans-serif'><p>{self.path}<p><input id=i><p><a id=d href='/dosya'>indir</a>".encode()
        self.send_response(200); self.send_header("Content-Type", "text/html; charset=utf-8"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
srv = http.server.ThreadingHTTPServer(("127.0.0.1", 8123), Site)
threading.Thread(target=srv.serve_forever, daemon=True).start()

def windows(pid):
    out = []
    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def cb(h, _):
        p = wt.DWORD(); u32.GetWindowThreadProcessId(h, ctypes.byref(p))
        b = ctypes.create_unicode_buffer(200); u32.GetWindowTextW(h, b, 200)
        if p.value == pid and u32.IsWindowVisible(h) and b.value == "Frost Browser": out.append(h)
        return True
    u32.EnumWindows(cb, 0)
    return out
def rect(h): r = wt.RECT(); u32.GetWindowRect(h, ctypes.byref(r)); return r.left, r.top, r.right, r.bottom
def mouse(flag): u32.mouse_event(flag, 0, 0, 0, 0)
def drag(a, b, name=None):
    u32.SetCursorPos(*a); time.sleep(0.2); mouse(2); time.sleep(0.15)
    for i in range(1, 21):
        u32.SetCursorPos(int(a[0] + (b[0] - a[0]) * i / 20), int(a[1] + (b[1] - a[1]) * i / 20)); time.sleep(0.03)
    time.sleep(0.4)
    if name: shot(name)
    mouse(4)

def start(exe, port):
    env = {**os.environ, "FROST_TEST_PORT": str(port)}
    p = subprocess.Popen([exe], env=env)
    ready = until(lambda: urllib.request.urlopen(f"http://127.0.0.1:{port}/json/version", timeout=2).read(), 60)
    if not ready:
        shot("acilmadi")
        print("cikis:", p.poll(), subprocess.run(["powershell", "-c", "Get-CimInstance Win32_Process -Filter \"name='msedgewebview2.exe'\" | select -First 2 -Expand CommandLine"], capture_output=True, text=True).stdout, flush=True)
        os._exit(1)
    return p

def reg(path, name=""):
    import winreg
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, path) as k: return winreg.QueryValueEx(k, name)[0]
    except OSError: return None

class Exec(ctypes.Structure):
    _fields_ = [("cbSize", wt.DWORD), ("fMask", wt.ULONG), ("hwnd", wt.HWND), ("lpVerb", wt.LPCWSTR), ("lpFile", wt.LPCWSTR), ("lpParameters", wt.LPCWSTR), ("lpDirectory", wt.LPCWSTR), ("nShow", ctypes.c_int), ("hInstApp", wt.HINSTANCE),
                ("lpIDList", ctypes.c_void_p), ("lpClass", wt.LPCWSTR), ("hkeyClass", wt.HKEY), ("dwHotKey", wt.DWORD), ("hIcon", wt.HANDLE), ("hProcess", wt.HANDLE)]
def double_click(path):
    """Windows'un cift tiklamada yaptigi: dosyayi Frost'un kayitli dosya turuyle acar"""
    e = Exec(cbSize=ctypes.sizeof(Exec), fMask=0x1 | 0x40, lpVerb="open", lpFile=str(path), lpClass="FrostHTML", nShow=1)  # CLASSNAME | NOCLOSEPROCESS
    done = ctypes.windll.shell32.ShellExecuteExW(ctypes.byref(e))
    k32 = ctypes.windll.kernel32; k32.GetProcessId.argtypes = [wt.HANDLE]
    return k32.GetProcessId(e.hProcess) if done and e.hProcess else 0

def try_files(pw):
    os.environ["FROST_TEST_PORT"] = "9222"
    setup = Path(EXE).with_name("Frost-Setup.exe"); subprocess.run([str(setup), "/S"], check=True, timeout=120)
    app = Path(os.environ["LOCALAPPDATA"]) / "Frost Browser"
    exe = app / "FrostBrowser.exe"; ok("kuruldu", until(exe.exists, 30))
    ok("HTML dosyalari Frost'a bagli", str(exe).lower() in (reg(r"Software\Classes\FrostHTML\shell\open\command") or "").lower() and all(reg(rf"Software\Classes\{x}\OpenWithProgids", "FrostHTML") is not None
       and reg(r"Software\Clients\StartMenuInternet\FrostBrowser\Capabilities\FileAssociations", x) == "FrostHTML" for x in (".html", ".htm")))

    folder = Path(os.environ["USERPROFILE"]) / "Desktop" / "Benim Sitem ş"; folder.mkdir(parents=True, exist_ok=True)
    first, second = folder / "index.html", folder / "ikinci sayfa ğ.html"
    (folder / "stil.css").write_text("body{background:#264653;color:#fff;font:40px sans-serif}", encoding="utf-8")
    (folder / "kod.js").write_text("window.__js = 7", encoding="utf-8")
    first.write_text("<!doctype html><meta charset=utf-8><title>Ana sayfa</title><link rel=stylesheet href=stil.css><script src=kod.js></script><h1>Merhaba</h1><a id=l href='ikinci sayfa ğ.html'>ikinci</a>", encoding="utf-8")
    second.write_text("<!doctype html><meta charset=utf-8><title>İkinci sayfa</title><h1>İkinci</h1>", encoding="utf-8")

    def attach():
        global pump
        if not until(lambda: urllib.request.urlopen("http://127.0.0.1:9222/json/version", timeout=2).read(), 60): shot("acilmadi"); os._exit(1)
        br = pw.chromium.connect_over_cdp("http://127.0.0.1:9222"); pump = lambda: br.contexts[0].cookies("http://127.0.0.1")
        pages = lambda: [p for c in br.contexts for p in c.pages]
        return br, pages, until(lambda: next((p for p in pages() if "tauri.localhost" in p.url), None), 30)
    def quit(br, main, alive):
        main.evaluate("void setTimeout(() => appWindow.close(), 300)"); br.close(); return until(lambda: not alive(), 20)
    alive = lambda: "FrostBrowser.exe" in subprocess.run(["tasklist", "/fi", "imagename eq FrostBrowser.exe"], capture_output=True, text=True, errors="replace").stdout

    # Ilk acilis: karsilama gecilir
    subprocess.Popen([str(exe)]); br, pages, main = attach()
    main.evaluate("Promise.all([invoke('settings_set', {key:'firstRunDone', value:true}), invoke('settings_set', {key:'startup', value:'restore'})])"); ok("kapandi", quit(br, main, alive))

    # --- Frost kapaliyken cift tik
    pid = double_click(first); br, pages, main = attach()
    tabs = lambda: main.evaluate("allTabs().map(t => [tabTitle(t), t.url])"); names = lambda: [t[0] for t in tabs()]
    page = lambda title: until(lambda: next((p for p in pages() if p.url.startswith("file:") and p.title() == title), None), 15)
    one = page("Ana sayfa"); time.sleep(1.5); shot("d1-kapaliyken-cift-tik")
    ok("kapaliyken cift tik aciyor", one is not None and names()[-1] == "Ana sayfa", tabs())
    ok("yanindaki css ve js yukleniyor", one and one.evaluate("[window.__js, getComputedStyle(document.body).backgroundColor]") == [7, "rgb(38, 70, 83)"])
    ok("adres cubugunda dosya adi", main.text_content("#address-main .domain") == "index.html", main.text_content("#address-main"))

    # --- Frost acikken cift tik
    double_click(second); ok("acikken cift tik yeni sekmede", page("İkinci sayfa") is not None and until(lambda: names()[-1] == "İkinci sayfa", 8), tabs())
    ok("ikinci pencere acilmadi", len(windows(pid)) == 1, len(windows(pid))); time.sleep(1); shot("d2-acikken-cift-tik")

    # --- Dosyadan dosyaya link, adres cubuguna yol, olmayan dosya
    one.click("#l", timeout=8000) if main.evaluate("selectTab(allTabs().find(t => tabTitle(t) === 'Ana sayfa').id), true") else None
    ok("dosyadaki link calisiyor", until(lambda: one.title() == "İkinci sayfa", 8), one.url)
    main.evaluate("openTab()"); n = len(tabs()); main.evaluate("p => navigate(p)", f'"{first}"')
    ok("adres cubuguna yazilan yol", until(lambda: names().count("Ana sayfa") == 1, 10) and len(tabs()) == n, tabs())
    main.evaluate("p => openTab({url: p})", (folder / "yok.html").as_uri())
    ok("olmayan dosya anlatiliyor", until(lambda: main.evaluate("activeTab().netError") == "nofile", 10), main.evaluate("[activeTab().netError, activeTab().url]")); time.sleep(0.6); shot("d3-olmayan-dosya")
    main.evaluate("closeTab(activeTab().id)")

    # --- Site bilgisayardaki dosyayi acamaz
    main.evaluate("openTab({url:'http://127.0.0.1:8123/site'})"); web = until(lambda: next((p for p in pages() if p.url.endswith("/site")), None)); time.sleep(1); n = len(tabs())
    web.evaluate("u => { const a = document.createElement('a'); a.href = u; a.id = 'f'; a.textContent = 'dosya'; document.body.append(a); const b = a.cloneNode(true); b.id = 'g'; b.target = '_blank'; document.body.append(b); }", first.as_uri())
    web.click("#f"); time.sleep(1); web.click("#g"); time.sleep(1)
    web.evaluate("u => { try { window.open(u) } catch {} try { chrome.webview.postMessage(JSON.stringify({frost:'popup', url:u})); chrome.webview.postMessage(JSON.stringify({frost:'peek', url:u})) } catch {} setTimeout(() => { location.href = u }, 200) }", first.as_uri()); time.sleep(2)
    ok("site dosya acamiyor", web.url.endswith("/site") and len(tabs()) == n and main.evaluate("!peek"), [web.url, tabs()])

    # --- Surukleyip birakma: sayfanin ve arayuzun ustune
    def drop(p, x, y):
        s = p.context.new_cdp_session(p)
        for kind in ("dragEnter", "dragOver", "drop"):
            s.send("Input.dispatchDragEvent", {"type": kind, "x": x, "y": y, "data": {"items": [], "files": [str(second)], "dragOperationsMask": 1}}); time.sleep(0.2)
    count = lambda: sum(1 for t in tabs() if t[1].startswith("file:") and t[0] == "İkinci sayfa")
    c = count(); drop(web, 200, 200); ok("sayfaya birakinca aciliyor", until(lambda: count() == c + 1, 8), tabs())
    c = count(); drop(main, 60, 400); ok("kenar cubuguna birakinca aciliyor", until(lambda: count() == c + 1, 8), tabs())
    ok("arayuz yerinde", "tauri.localhost" in main.url, main.url); time.sleep(1); shot("d4-birakma")

    # --- Yeniden acilinca dosya sekmeleri geri gelir, kaldirinca kayitlar silinir
    before = sorted(t[1] for t in tabs() if t[1].startswith("file:")); time.sleep(1); ok("tekrar kapandi", quit(br, main, alive))
    subprocess.Popen([str(exe)]); br, pages, main = attach(); time.sleep(3)
    ok("dosya sekmeleri geri geldi", sorted(t[1] for t in tabs() if t[1].startswith("file:")) == before, tabs()); quit(br, main, alive)
    subprocess.run([str(app / "uninstall.exe"), "/S"], timeout=60)
    ok("kaldirinca kayitlar siliniyor", until(lambda: reg(r"Software\Classes\FrostHTML\shell\open\command") is None and reg(r"Software\Classes\.html\OpenWithProgids", "FrostHTML") is None, 40))

def finish():
    log = DATA / "frost-kayit.txt"
    print("--- kayit\n" + (log.read_text(encoding="utf-8", errors="replace") if log.exists() else "yok"))
    print("BASARISIZ: " + ", ".join(fails) if fails else "HEPSI GECTI"); sys.stdout.flush()
    subprocess.run(["taskkill", "/f", "/im", "FrostBrowser.exe"], capture_output=True)
    os._exit(1 if fails else 0)

with sync_playwright() as pw:
    if PART == "dosya":
        try: try_files(pw)
        except Exception as e: shot("d-hata"); ok("beklenmeyen hata", False, repr(e)[:800])
        finish()
    proc = start(EXE, 9222)
    br = pw.chromium.connect_over_cdp("http://127.0.0.1:9222")
    # playwright indirmeleri kendine ceker; Frost'un kendi yoluna geri verilir
    br.new_browser_cdp_session().send("Browser.setDownloadBehavior", {"behavior": "default"})
    pump = lambda: br.contexts[0].cookies("http://127.0.0.1")
    pages = lambda: [p for c in br.contexts for p in c.pages]
    label = lambda p: p.evaluate("window.__TAURI__?.webview?.getCurrentWebview?.().label ?? null") if "tauri.localhost" in p.url else None
    ui = lambda name="main": until(lambda: next((p for p in pages() if label(p) == name), None), 20)
    site = lambda path: until(lambda: next((p for p in pages() if p.url.endswith(path)), None), 20)
    main = ui()
    if not main:
        shot("arayuz-yok"); print([p.url for p in pages()], urllib.request.urlopen("http://127.0.0.1:9222/json/list").read().decode()[:3000], flush=True); os._exit(1)
    main.evaluate("invoke('settings_set', {key:'firstRunDone', value:true})"); main.reload(); time.sleep(2)
    main = ui()
    hwnd = until(lambda: windows(proc.pid))[0]
    u32.SetWindowPos(hwnd, 0, 0, 0, 780, 560, 0x0040); time.sleep(1)
    titles = lambda p: p.evaluate("allTabs().map(t => t.title || t.kind)")

    if PART == "pencere":
        # --- Sekmeyi sokup yeni pencereye alma
        main.evaluate("openTab({url:'http://127.0.0.1:8123/bir'})"); one = site("/bir")
        main.evaluate("openTab({url:'http://127.0.0.1:8123/iki'})"); site("/iki")
        one.evaluate("window.__x = 42; document.querySelector('#i').value = 'yarim yazi'")
        time.sleep(1); shot("1-iki-sekme")
        def row(p, h, text):
            b = until(lambda: next((r.bounding_box() for r in p.locator(".tab").all() if text in r.inner_text()), None))
            k = p.evaluate("devicePixelRatio"); l, t, *_ = rect(h)
            pt = wt.POINT(0, 0); u32.ClientToScreen(h, ctypes.byref(pt))
            return int(pt.x + (b["x"] + 60) * k), int(pt.y + (b["y"] + 12) * k)
        drag(row(main, hwnd, "bir"), (900, 420), "2-surukleme")
        w1 = ui("win-1"); time.sleep(2); shot("3-yeni-pencere")
        ok("yeni pencere acildi", w1 is not None and len(windows(proc.pid)) == 2, len(windows(proc.pid)))
        ok("sekme yeni pencerede", w1 and titles(w1) == ["Sayfa bir"], w1 and titles(w1))
        ok("sekme eski pencereden cikti", "Sayfa bir" not in titles(main), titles(main))
        ok("sayfa kapanmadan tasindi", site("/bir").evaluate("[window.__x, document.querySelector('#i').value]") == [42, "yarim yazi"])
        h1 = next(h for h in windows(proc.pid) if h != hwnd)
        def root_at(h):  # sayfa alaninin ortasindaki pencere
            l, t, r, b = rect(h); return u32.GetAncestor(u32.WindowFromPoint(wt.POINT((l + r) // 2 + 60, (t + b) // 2)), 2)
        ok("yeni pencere tiklanabilir", root_at(h1) == h1)
        site("/bir").evaluate("document.title = 'Degisti'")
        ok("olaylar yeni pencereye gidiyor", until(lambda: titles(w1) == ["Degisti"], 5))
        w1.evaluate("openTab({url:'http://127.0.0.1:8123/uc'})"); ok("yeni pencerede sekme aciliyor", site("/uc") is not None)
        time.sleep(1); w1.evaluate("closeTab(activeTab().id)"); time.sleep(1)

        # --- Geri birakma
        u32.SetWindowPos(h1, 0, 300, 230, 700, 480, 0x0040); u32.SetForegroundWindow(h1); time.sleep(1); shot("4-geri-oncesi")
        drag(row(w1, h1, "Degisti"), (150, 60), "5-geri")
        ok("sekme geri dondu", until(lambda: "Degisti" in titles(main), 8), titles(main))
        ok("bosalan pencere kapandi", until(lambda: len(windows(proc.pid)) == 1, 8), len(windows(proc.pid)))
        ok("sayfa hala ayni", site("/bir").evaluate("window.__x") == 42)
        time.sleep(1); shot("6-geri-dondu")

        # --- Indirmeler
        for f in DL.glob("deneme*"): f.unlink()
        items = lambda: main.evaluate("[...dls.values()].sort((a,b)=>a.id-b.id).map(d => ({id:d.id, status:d.status, name:dlName(d), received:d.received, total:d.total}))")
        rows = lambda: main.evaluate("invoke('downloads_list').then(l => l.sort((a,b)=>a.id-b.id).map(d => d.status))")
        page = site("/bir"); page.evaluate("document.querySelector('#d').click()")
        until(lambda: items() and items()[0]["received"] > 0); main.evaluate("openInternal('downloads')"); time.sleep(0.8); main.set_default_timeout(8000)
        shot("7-indiriliyor")
        main.click('.page .dl [title="Duraklat"]'); ok("duraklatildi", until(lambda: items()[0]["status"] == "paused", 5), items())
        ok("kayitta basarisiz yazmiyor", rows() == ["paused"], rows())
        page.evaluate("document.querySelector('#d').click()"); ok("ayni adli ikinci dosya", until(lambda: len(items()) == 2 and items()[1]["name"] == "deneme (1).bin", 8), items())
        main.locator('.page .dl', has_text="deneme.bin").locator('[title="Devam et"]').click()
        ok("devam edip bitti", until(lambda: [i["status"] for i in items()] == ["done", "done"], 40), items())
        ok("dosyalar tam", all((DL / n).exists() and (DL / n).stat().st_size == SIZE for n in ["deneme.bin", "deneme (1).bin"]))
        page.evaluate("document.querySelector('#d').click()"); until(lambda: len(items()) == 3 and items()[2]["received"] > 0)
        main.click('.page .dl [title="Duraklat"]'); until(lambda: items()[2]["status"] == "paused", 5); main.click('.page .dl [title="İptal"]')
        ok("duraklatilmisken iptal", until(lambda: items()[2]["status"] == "canceled", 5), items())
        (DL / "deneme (1).bin").unlink(); main.evaluate("renderPage()"); time.sleep(0.6)
        ok("silinen dosya belli", main.locator(".page .dl.gone").count() == 1); shot("8-indirmeler")
        main.click('#btn-dl'); time.sleep(0.8); shot("9-panel"); main.keyboard.press("Escape")

        # Indirme surerken sekme tasinir: indirme kesilmez
        main.evaluate("selectTab(allTabs().find(t => t.title === 'Degisti').id)"); page.evaluate("document.querySelector('#d').click()"); until(lambda: len(items()) == 4)
        main.evaluate("tearTab(allTabs().find(t => t.title === 'Degisti'), true)")
        w2 = ui("win-2"); ok("menuden yeni pencere", w2 is not None and until(lambda: titles(w2) == ["Degisti"], 8), w2 and titles(w2))
        ok("tasinirken indirme bitti", until(lambda: items()[3]["status"] == "done", 30), items()[3:])

        # --- Ilk pencere kapaninca digeri yasar
        main.evaluate("void setTimeout(() => appWindow.close(), 50)"); time.sleep(3)
        ok("ana pencere kapandi, digeri acik", proc.poll() is None and len(windows(proc.pid)) == 1)
        ok("kalan sekme calisiyor", site("/bir").evaluate("window.__x") == 42 and w2.evaluate("invoke('settings_get').then(s => !!s.firstRunDone)"))
        shot("10-kalan-pencere")
        w2.evaluate("void setTimeout(() => appWindow.close(), 50)")
        ok("son pencere kapaninca Frost bitti", until(lambda: proc.poll() is not None, 10))

    elif PART == "youtube":
        # --- Gercek YouTube: reklam hic baslamadan video oynar
        def raw(v):  # ayni sayfanin engelleyicisiz hali: reklam bilgisi geliyor mu
            q = urllib.request.Request(f"https://www.youtube.com/watch?v={v}", headers={"User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36", "Cookie": "SOCS=CAI"})
            t = urllib.request.urlopen(q, timeout=20).read().decode("utf-8", "replace")
            return {k: t.count(f'"{k}"') for k in ("adPlacements", "adSlots", "playerAds")}
        WATCH = """() => { if (window.__w) return; const w = window.__w = { ads: 0, first: null, t0: performance.now() };
            setInterval(() => { const p = document.querySelector('#movie_player'), v = p?.querySelector('video'); if (!v) return;
              if (p.classList.contains('ad-showing') || p.getStatsForNerds?.()?.debug_info?.startsWith('SSAP, AD')) w.ads++;
              else if (w.first === null && v.currentTime > 0.3) w.first = Math.round(performance.now()); }, 50); }"""
        STATE = """() => { const p = document.querySelector('#movie_player'), v = p?.querySelector('video'), r = p?.getPlayerResponse?.() || {};
            return { ...window.__w, t0: undefined, time: v?.currentTime, paused: v?.paused, muted: v?.muted, status: r.playabilityStatus?.status, reason: r.playabilityStatus?.reason, adKeys: ['adPlacements','adSlots','playerAds'].filter(k => k in r), css: !!document.getElementById('frost-yt') } }"""
        yt = None
        for i, v in enumerate(["jNQXAC9IVRw", "dQw4w9WgXcQ", "9bZkp7q19f0", "kJQP7kiw5Fk"]):
            try: print("     engelsiz sayfada:", v, raw(v), flush=True)
            except Exception as e: print("     engelsiz sayfa okunamadi", repr(e)[:200], flush=True)
            url = f"https://www.youtube.com/watch?v={v}"
            if yt is None:
                main.evaluate("u => openTab({url:u})", url); yt = until(lambda: next((p for p in pages() if "youtube.com" in p.url), None), 30)
            else: yt.evaluate("u => { location.href = u }", url)
            # Sayfa degisirken calistirilan betik yarida kalir: yeni sayfa oturana kadar denenir
            until(lambda: v in yt.url and yt.evaluate("document.readyState") == "complete", 20); time.sleep(1)
            until(lambda: yt.evaluate(WATCH) or True, 10); until(lambda: yt.evaluate("document.querySelector('#movie_player')?.playVideo?.()") or True, 10)
            until(lambda: (yt.evaluate(STATE).get("time") or 0) > 8, 30); st = yt.evaluate(STATE); shot(f"y{i + 1}-{v}")
            ok(f"betik calisiyor {v}", st["css"], st)
            if st["status"] != "OK": print("     YouTube bu makineye videoyu vermedi:", st["status"], st["reason"], flush=True); continue
            ok(f"reklam bilgisi yok {v}", st["adKeys"] == [], st["adKeys"])
            ok(f"reklamsiz oynadi {v}", (st["time"] or 0) > 8 and not st["ads"], st)
        yt.evaluate("location.href = 'https://www.youtube.com/results?search_query=laptop'"); time.sleep(8); shot("y5-arama")
        ok("aramada gorunen reklam yok", until(lambda: [yt.evaluate("[...document.querySelectorAll('ytd-ad-slot-renderer')].filter(e => e.offsetHeight).length")], 10) == [0])

    else:
        # --- Guncelleme: eski surum gibi acilir, GitHub'daki gercek yayini bulur ve kurar
        ok("acikken kendiliginden bildirim", until(lambda: main.is_visible("#up-bar"), 40), main.text_content("#up-text"))
        time.sleep(1); shot("11-guncelleme-bildirimi")
        main.evaluate("openInternal('settings')"); time.sleep(1); main.locator("#up-check").scroll_into_view_if_needed(); print("     ", main.text_content("#up-state")); shot("12-ayarlar")
        main.click("#up-check"); time.sleep(1)
        ok("kurulum icin Frost kapandi", until(lambda: proc.poll() is not None, 90))
        target = Path(os.environ["LOCALAPPDATA"]) / "Frost Browser" / "FrostBrowser.exe"
        ver = until(lambda: target.exists() and subprocess.run(["powershell", "-c", f"(Get-Item '{target}').VersionInfo.ProductVersion"], capture_output=True, text=True).stdout.strip(), 60)
        time.sleep(5); shot("13-guncellendi")
        latest = json.load(urllib.request.urlopen("https://github.com/bigboycagan/frost-browser/releases/latest/download/latest.json"))["version"]
        ok("yeni surum kuruldu", bool(ver) and ver.startswith(latest), f"{ver} / {latest}")
finish()
