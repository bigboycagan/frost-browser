"""Frost'u gercek Windows'ta acar ve gercek fareyle dener (GitHub Actions).
Kullanim: python windows_e2e.py pencere <FrostBrowser.exe>  |  python windows_e2e.py guncelleme <eski surumlu FrostBrowser.exe>"""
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

with sync_playwright() as pw:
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
log = DATA / "frost-kayit.txt"
print("--- kayit\n" + (log.read_text(encoding="utf-8", errors="replace") if log.exists() else "yok"))
print("BASARISIZ: " + ", ".join(fails) if fails else "HEPSI GECTI"); sys.stdout.flush()
subprocess.run(["taskkill", "/f", "/im", "FrostBrowser.exe"], capture_output=True)
os._exit(1 if fails else 0)
