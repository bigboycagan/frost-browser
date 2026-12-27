// YouTube reklamlari videoyla ayni sunucudan gelir, alan adi listesiyle kesilemez.
// Reklam bilgisini yalnizca silmek yetmez: sunucu reklami vermisse videoyu reklam suresi kadar gec gonderir (siyah ekran).
// 1) Video sunucudan bastan reklamsiz istenir (PLANS): reklam da bekleme de olmaz.
// 2) Adres dogrudan acilinca cevap sayfanin icinde hazir gelir; icinde baslangic reklami varsa video reklamsiz istekle yeniden yuklenir.
// 3) Kalan reklam bilgisi oynatici gormeden silinir. Yine de sizan reklam aninda gecilir; ses ve hiz geri konur.
(() => {
  // about:blank cerceveler adresi degil kokeni (origin) devralir
  const host = (self.origin || "").replace(/^https?:\/\//, "");
  if (!/(^|\.)(youtube|youtube-nocookie|youtubekids)\.com$/.test(host)) return;

  const KEYS = ["adPlacements", "playerAds", "adSlots", "adBreakHeartbeatParams"];
  const DATA = /\/youtubei\/v1\/(player|get_watch|next|reel|resolve_url|browse)|\/(watch|playlist)\?/;
  const isShortAd = (e) => !!e?.command?.reelWatchEndpoint?.adClientParams?.isAd;
  const cutOne = (o) => {
    if (!o || typeof o !== "object") return;
    if (o.playabilityStatus) answered(o);
    for (const k of KEYS) if (k in o) delete o[k];
    if (o.playerResponse && typeof o.playerResponse === "object") cutOne(o.playerResponse);
    if (Array.isArray(o.entries) && o.entries.some(isShortAd)) o.entries = o.entries.filter((e) => !isShortAd(e));
    if (o.reelWatchSequenceResponse) cutOne(o.reelWatchSequenceResponse);
    const ahead = o.endpoint?.watchEndpoint?.unserializedPrefetchData?.playerResponse;
    if (ahead) cutOne(ahead);
  };
  const cut = (o) => { try { if (Array.isArray(o)) { if (o.length < 50) o.forEach(cutOne); } else cutOne(o); } catch (_) {} return o; };
  // Metin olarak okunan cevapta anahtarin adi degisir: oynatici tanimadigi alani atlar
  const cutText = (s) => typeof s === "string" && s.includes('"ad') ? s.replace(/"(adPlacements|adSlots)"(?=\s*:)/g, '"no_ads"') : s;

  // Reklamsiz istek yollari, sirayla. YouTube birini reddederse digerine gecilir; sonuncusu istegi oldugu gibi birakir.
  const PLANS = [
    (q) => { q.params = "eAFgAQ"; },
    (q) => { q.params = "oAEBogYBLg"; },
    (q, play) => { play.isInlinePlaybackNoAd = true; },
    () => {},
  ];
  // Acilmayan video (silinmis, ulkede kapali...) baska videolarin yolunu degistirmez: sira video basinadir,
  // baslangic yolu ancak ust uste iki video sonraki yolla acilirsa degisir.
  const turn = new Map();
  let first = 0, late = 0, asked = null; // asked: reklamsiz istenen son video
  const ask = (o) => {
    const q = o?.playerRequest || o, play = q?.playbackContext?.contentPlaybackContext;
    if (!play || typeof q.videoId !== "string" || !/^WEB/.test((q.context || o.context)?.client?.clientName || "") || /\/shorts\//.test(play.currentUrl || location.pathname)) return;
    const plan = turn.get(q.videoId) ?? first;
    PLANS[plan](q, play);
    asked = { id: q.videoId, plan };
  };
  // Bizim istegimiz yuzunden acilmayan video siradaki yolla yeniden istenir
  const answered = (o) => {
    const st = o.playabilityStatus?.status;
    if (!asked || !st || (o.videoDetails && o.videoDetails.videoId !== asked.id)) return;
    const { id, plan } = asked;
    if (st === "OK" && o.streamingData) {
      asked = null;
      late = plan > first ? late + 1 : 0;
      if (late >= 2) { first = plan; late = 0; }
    } else if (/^(UNPLAYABLE|ERROR)$/.test(st) && plan < PLANS.length - 1) {
      asked = null;
      turn.set(id, plan + 1);
      setTimeout(() => reload(id), 0);
    }
  };

  // Proxy: degistirilen islevler sayfaya hala yerlesik gorunur
  const wrap = (obj, name, apply) => { try { obj[name] = new Proxy(obj[name], { apply }); } catch (_) {} };
  const wrapGet = (proto, name, fix) => {
    const d = Object.getOwnPropertyDescriptor(proto, name);
    if (d?.get) Object.defineProperty(proto, name, { ...d, get: new Proxy(d.get, { apply: (f, self) => fix(Reflect.apply(f, self, []), self) }) });
  };
  const done = new WeakSet();
  const install = (w) => {
    if (done.has(w)) return;
    done.add(w);
    wrap(w.JSON, "parse", (f, self, a) => cut(Reflect.apply(f, self, a)));
    wrap(w.JSON, "stringify", (f, self, a) => { try { ask(a[0]); } catch (_) {} return Reflect.apply(f, self, a); });
    wrap(w.Response.prototype, "json", (f, self, a) => Reflect.apply(f, self, a).then(cut));
    wrap(w.Response.prototype, "text", (f, self, a) => { const p = Reflect.apply(f, self, a); return DATA.test(self.url) ? p.then(cutText) : p; });
    const xhr = (v, self) => self.readyState !== 4 ? v : typeof v === "string" ? (DATA.test(self.responseURL) ? cutText(v) : v) : self.responseType === "json" ? cut(v) : v;
    wrapGet(w.XMLHttpRequest.prototype, "response", xhr);
    wrapGet(w.XMLHttpRequest.prototype, "responseText", xhr);
    // YouTube reklam engelleyen tarayicilari 17 saniyelik yapay beklemeyle cezalandiriyor
    wrap(w, "setTimeout", (f, self, a) => {
      if (a[1] === 17000 && typeof a[0] === "function" && Function.prototype.toString.call(a[0]).includes("[native code]")) a[1] = 17;
      return Reflect.apply(f, self, a);
    });
    // Sayfa temiz bir cerceveden degistirilmemis islevleri almaya calisirsa orasi da ayni olsun
    const frame = w.HTMLIFrameElement.prototype;
    const reach = (win) => { try { if (win && win.origin === self.origin && win.JSON) install(win); } catch (_) {} };
    wrapGet(frame, "contentWindow", (v) => { reach(v); return v; });
    wrapGet(frame, "contentDocument", (v) => { if (v) reach(v.defaultView); return v; });
    const added = (f, self, a) => { const r = Reflect.apply(f, self, a); if (a[0]?.nodeName === "IFRAME") void a[0].contentWindow; return r; };
    wrap(w.Node.prototype, "appendChild", added);
    wrap(w.Node.prototype, "insertBefore", added);
  };
  install(window);

  // Videoyu oynaticinin kendisine yeniden istetir; kaldigi saniye ve calma listesi korunur
  const seconds = (t) => { const m = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s?)?$/.exec(t || ""); return m ? (+m[1] || 0) * 3600 + (+m[2] || 0) * 60 + (+m[3] || 0) : 0; };
  const reload = (id, tries = 0) => {
    const player = document.querySelector("#movie_player"), here = new URLSearchParams(location.search);
    if (location.pathname !== "/watch" || here.get("v") !== id) return;
    if (!player?.loadVideoById || !window.ytcfg?.get?.("INNERTUBE_CONTEXT")) { if (tries < 500) setTimeout(() => reload(id, tries + 1), 20); return; }
    player.loadVideoById(id, player.getCurrentTime?.() || seconds(here.get("t") || here.get("start")));
    document.querySelector("ytd-watch-flexy[player-unavailable]")?.removeAttribute("player-unavailable");
    if (here.get("list")) keepList(0);
  };
  const keepList = (n) => {
    const player = document.querySelector("#movie_player"), manager = document.querySelector("yt-playlist-manager"), list = manager?.getPlaylistData?.();
    if (list && player?.getPlaylistId?.() == null) { manager.setPlaylistData?.(list); manager.setPlayerPlaybackControlData?.({ playlistPanelRenderer: list }); }
    if (n < 10) setTimeout(() => keepList(n + 1), 1000);
  };

  // Ilk sayfada oynatici bilgisi dogrudan sayfanin icine yazilir
  for (const name of ["ytInitialPlayerResponse", "ytInitialReelWatchSequenceResponse"]) {
    let v;
    const set = (x) => {
      const id = x?.videoDetails?.videoId, ad = Array.isArray(x?.adSlots) && x.adSlots.length > 0;
      v = cut(x);
      if (ad && id && location.pathname === "/watch") reload(id);
    };
    try { Object.defineProperty(window, name, { configurable: true, enumerable: true, get: () => v, set }); } catch (_) {}
  }
  if (location.protocol === "about:") return;

  const css = "ytd-ad-slot-renderer,ytm-promoted-sparkles-web-renderer,ytd-in-feed-ad-layout-renderer,ytd-banner-promo-renderer,ytd-statement-banner-renderer,ytd-promoted-sparkles-web-renderer,ytd-display-ad-renderer,ytd-companion-slot-renderer,ytd-action-companion-ad-renderer,ytd-search-pyv-renderer,ytd-player-legacy-desktop-watch-ads-renderer,ytd-engagement-panel-section-list-renderer[target-id='engagement-panel-ads'],ytd-mealbar-promo-renderer,ytmusic-mealbar-promo-renderer,ytmusic-statement-banner-renderer,ad-slot-renderer,#player-ads,#masthead-ad,.ytp-ad-overlay-container,.ytp-ad-message-container,ytd-rich-item-renderer:has(ytd-ad-slot-renderer),ytd-rich-section-renderer:has(ytd-statement-banner-renderer),ytd-reel-video-renderer:has(ytd-ad-slot-renderer),tp-yt-paper-dialog:has(ytd-enforcement-message-view-model){display:none!important}";
  const addCss = () => { if (document.documentElement && !document.getElementById("frost-yt")) { const st = document.createElement("style"); st.id = "frost-yt"; st.textContent = css; document.documentElement.appendChild(st); } };

  let before = null; // reklam baslamadan onceki ses ve hiz
  const skip = (player) => {
    const v = player.querySelector("video");
    if (!v) return;
    let stitched = false;
    try { stitched = !!player.getStatsForNerds?.()?.debug_info?.startsWith("SSAP, AD"); } catch (_) {}
    if (!stitched && !player.classList.contains("ad-showing")) {
      if (before) { v.muted = before.muted; v.playbackRate = before.rate; before = null; }
      return;
    }
    if (!before) before = { muted: v.muted, rate: v.playbackRate };
    v.muted = true;
    if (stitched) {
      // Reklam videoyla tek akista: v.duration butun videodur, yalnizca reklam parcasinin sonuna gidilir
      const p = player.getProgressState?.();
      if (p?.duration > 0) player.seekTo?.(p.duration);
    } else if (isFinite(v.duration) && v.duration > 0) v.currentTime = v.duration;
    player.querySelector(".ytp-skip-ad-button, .ytp-ad-skip-button, .ytp-ad-skip-button-modern")?.click();
  };

  let watched = null;
  const seen = new MutationObserver(() => watched && skip(watched));
  const tick = () => {
    addCss();
    const player = document.querySelector("#movie_player, .html5-video-player");
    if (player && player !== watched) { watched = player; before = null; seen.disconnect(); seen.observe(player, { attributes: true, attributeFilter: ["class"] }); }
    if (player) skip(player);
    // "Reklam engelleyicilere izin verilmiyor" penceresi videoyu durdurur: kaldir, video surer
    const wall = document.querySelector("ytd-enforcement-message-view-model");
    if (wall) {
      (wall.closest("tp-yt-paper-dialog") || wall).remove();
      document.querySelector("tp-yt-iron-overlay-backdrop")?.remove();
      player?.querySelector("video")?.play().catch(() => {});
    }
  };
  addCss();
  setInterval(tick, 300);
})();
