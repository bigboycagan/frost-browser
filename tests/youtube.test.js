// youtube.js'i YouTube gibi davranan sahte bir sayfada dener (gercek siteye baglanmaz).
// Kullanim: node tests/youtube.test.js
const { chromium } = require("playwright");
const fs = require("fs"), path = require("path"), assert = require("assert");
const script = fs.readFileSync(path.join(__dirname, "../src-tauri/src/youtube.js"), "utf8");
const player = () => ({ videoDetails: { videoId: "abc", title: '"adSlots" ne demek' }, streamingData: { ok: 1 }, adPlacements: [{ a: 1 }], playerAds: [1], adSlots: [2] });
const page = `<!doctype html><title>t</title><script>var ytInitialPlayerResponse = ${JSON.stringify(player())};</script>
<ytd-ad-slot-renderer id=feed>reklam</ytd-ad-slot-renderer>
<div id=movie_player class=html5-video-player><video></video><button class=ytp-skip-ad-button onclick="window.skipped=1"></button></div>`;
const clean = (o) => { assert(o.videoDetails && o.streamingData, "video bilgisi kaldi"); for (const k of ["adPlacements", "adSlots", "playerAds"]) assert(!(k in o), k); };

(async () => {
  const br = await chromium.launch(), ctx = await br.newContext();
  await ctx.addInitScript(script);
  await ctx.route("**/*", (r) => {
    const u = new URL(r.request().url());
    if (u.pathname.startsWith("/youtubei/v1/player")) return r.fulfill({ json: player() });
    if (u.pathname.startsWith("/youtubei/v1/get_watch")) return r.fulfill({ json: [{ playerResponse: player() }] });
    if (u.pathname.startsWith("/youtubei/v1/reel")) return r.fulfill({ json: { entries: [{ command: { reelWatchEndpoint: { adClientParams: { isAd: true } } } }, { command: { reelWatchEndpoint: { videoId: "x" } } }] } });
    return r.fulfill({ contentType: "text/html", body: page });
  });
  const p = await ctx.newPage(), errors = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  // Oynatici: istegini JSON.stringify ile kurar, cevabi JSON.parse ile okur
  await ctx.addInitScript(() => {
    window.ytcfg = { get: () => ({}) }; window.asks = []; window.refuse = 0;
    addEventListener("DOMContentLoaded", () => {
      const m = document.querySelector("#movie_player"); if (!m) return;
      m.loadVideoById = (id, t) => {
        const q = JSON.parse(JSON.stringify({ videoId: id, context: { client: { clientName: "WEB" } }, playbackContext: { contentPlaybackContext: {} } }));
        window.asks.push([q.params ?? null, !!q.playbackContext.contentPlaybackContext.isInlinePlaybackNoAd, t]);
        JSON.parse(window.refuse-- > 0 ? '{"playabilityStatus":{"status":"UNPLAYABLE"}}' : '{"playabilityStatus":{"status":"OK"},"streamingData":{},"videoDetails":{"videoId":"' + id + '"}}');
      };
    });
  });
  const asks = () => p.evaluate(() => window.asks);
  await p.goto("https://www.youtube.com/watch?v=abc&t=1m5s");
  await p.waitForTimeout(100);
  // Baslangic reklami olan video bir kez, reklamsiz istekle ve kaldigi yerden yeniden istenir
  assert.deepEqual(await asks(), [["eAFgAQ", false, 65]]);
  // Listeden gecis istegi (videonun istegi baska istegin icinde) ve baska istekler
  const sent = (o) => p.evaluate((o) => JSON.parse(JSON.stringify(o)), o);
  assert.equal((await sent({ context: { client: { clientName: "WEB" } }, playerRequest: { videoId: "x", params: "8AUB", playbackContext: { contentPlaybackContext: {} } } })).playerRequest.params, "eAFgAQ");
  assert.equal((await sent({ videoId: "x", params: "p", context: { client: { clientName: "WEB" } } })).params, "p");
  // YouTube istegi reddederse siradaki yola gecilir, hepsi reddedilirse durulur
  await p.evaluate(() => { window.asks = []; window.refuse = 9; document.querySelector("#movie_player").loadVideoById("abc", 0); });
  await p.waitForTimeout(200);
  assert.deepEqual((await asks()).map((a) => a.slice(0, 2)), [["eAFgAQ", false], ["oAEBogYBLg", false], [null, true], [null, false]]);
  // Acilmayan tek video digerlerinin yolunu degistirmez
  await p.evaluate(() => { window.asks = []; window.refuse = 0; document.querySelector("#movie_player").loadVideoById("baska", 0); });
  assert.deepEqual((await asks()).map((a) => a[0]), ["eAFgAQ"]);

  clean(await p.evaluate(() => window.ytInitialPlayerResponse));
  const url = "/youtubei/v1/player?x=1";
  clean(await p.evaluate((u) => fetch(u).then((r) => r.json()), url));
  clean(await p.evaluate((u) => fetch(u).then((r) => r.text()).then(JSON.parse), url));
  const text = await p.evaluate((u) => fetch(u).then((r) => r.text()), url);
  assert(!/"adPlacements":|"adSlots":/.test(text)); assert.equal(JSON.parse(text).videoDetails.title, '"adSlots" ne demek');
  clean((await p.evaluate(() => fetch("/youtubei/v1/get_watch").then((r) => r.json())))[0].playerResponse);
  for (const type of ["json", ""]) clean(await p.evaluate(([u, type]) => new Promise((done) => { const x = new XMLHttpRequest(); x.open("GET", u); x.responseType = type; x.onload = () => done(type ? x.response : JSON.parse(x.responseText)); x.send(); }), [url, type]));
  assert.equal((await p.evaluate(() => fetch("/youtubei/v1/reel/x").then((r) => r.json()))).entries.length, 1);
  // Parca parca okunan cevap
  clean(await p.evaluate(async (u) => { const rd = (await fetch(u)).body.pipeThrough(new TextDecoderStream()).getReader(); let s = ""; for (;;) { const { done, value } = await rd.read(); if (done) break; s += value; } return JSON.parse(s); }, url));
  // Temiz cerceveden alinan fetch/JSON
  clean(await p.evaluate((u) => { const f = document.createElement("iframe"); document.body.appendChild(f); return f.contentWindow.fetch(u).then((r) => r.json()); }, url));
  clean(await p.evaluate((s) => { const f = document.createElement("iframe"); document.body.appendChild(f); return window[window.length - 1].JSON.parse(s); }, JSON.stringify(player())));
  assert(await p.evaluate(() => [JSON.parse, setTimeout, Response.prototype.json].every((f) => Function.prototype.toString.call(f).includes("[native code]"))));

  // Yapay bekleme kisalir, sitenin kendi sayaclari degismez
  assert(await p.evaluate(() => Promise.race([new Promise((r) => setTimeout(r.bind(null, true), 17000)), new Promise((r) => setTimeout(() => r(false), 1500))])));
  assert.equal(await p.evaluate(() => Promise.race([new Promise((r) => setTimeout(() => r("erken"), 17000)), new Promise((r) => setTimeout(() => r("normal"), 700))])), "normal");

  // Sizan reklam: aninda gecilir, ses ve hiz geri gelir
  assert.equal(await p.evaluate(() => getComputedStyle(document.querySelector("#feed")).display), "none");
  const state = () => p.evaluate(() => { const v = document.querySelector("video"); return { muted: v.muted, rate: v.playbackRate, at: window.at, skipped: window.skipped }; });
  await p.evaluate(() => { const v = document.querySelector("video"); v.playbackRate = 1.5; Object.defineProperty(v, "duration", { value: 30, configurable: true }); Object.defineProperty(v, "currentTime", { set: (x) => { window.at = x; }, get: () => 0, configurable: true }); });
  await p.waitForTimeout(400);
  await p.evaluate(() => document.querySelector("#movie_player").classList.add("ad-showing"));
  await p.waitForTimeout(50);
  assert.deepEqual(await state(), { muted: true, rate: 1.5, at: 30, skipped: 1 });
  await p.evaluate(() => { window.at = undefined; document.querySelector("#movie_player").classList.remove("ad-showing"); });
  await p.waitForTimeout(50);
  let s = await state(); assert.equal(s.muted, false); assert.equal(s.rate, 1.5); assert.equal(s.at, undefined);

  // Videonun icine gomulu reklam: yalnizca reklamin sonuna gidilir, videonun sonuna degil
  await p.evaluate(() => { const m = document.querySelector("#movie_player"); window.ad = true; m.getStatsForNerds = () => ({ debug_info: window.ad ? "SSAP, AD 1" : "SSAP" }); m.getProgressState = () => ({ duration: 15 }); m.seekTo = (t) => { window.seek = t; window.ad = false; }; });
  await p.waitForTimeout(800);
  assert.equal(await p.evaluate(() => window.seek), 15); s = await state(); assert.equal(s.at, undefined); assert.equal(s.muted, false);

  // "Reklam engelleyiciye izin yok" penceresi
  await p.evaluate(() => { const d = document.createElement("tp-yt-paper-dialog"); d.append(document.createElement("ytd-enforcement-message-view-model")); document.body.append(d, document.createElement("tp-yt-iron-overlay-backdrop")); });
  await p.waitForTimeout(500);
  assert.equal(await p.evaluate(() => document.querySelectorAll("tp-yt-paper-dialog,tp-yt-iron-overlay-backdrop").length), 0);
  assert.deepEqual(errors, []);

  // Baska sitelere dokunulmaz
  await p.goto("https://ornek.com/watch?v=1");
  assert(await p.evaluate(() => "adSlots" in JSON.parse('{"adSlots":1}') && !document.getElementById("frost-yt")));
  await br.close(); console.log("HEPSI GECTI");
})().catch((e) => { console.error(e); process.exit(1); });
