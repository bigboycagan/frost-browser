(opts) => {
  const ID = "frost-okuma";
  const open = document.getElementById(ID);
  if (open) { open.dispatchEvent(new CustomEvent("frost-close")); return "off"; }
  let art = null;
  try {
    // Sayfanin kopyasi islenir, sitenin kendisine dokunulmaz
    art = new Readability(document.cloneNode(true), { charThreshold: 400, serializer: (el) => el }).parse();
  } catch (_) {}
  if (!art || !art.content || (art.textContent || "").trim().length < 400) return "none";
  const box = document.importNode(art.content, true);
  for (const el of [box, ...box.querySelectorAll("*")]) {
    if (/^(script|style|link|iframe|object|embed|form|input|button|select|textarea|svg|noscript|template)$/i.test(el.localName)) { if (el !== box) el.remove(); continue; }
    for (const a of [...el.attributes]) if (!/^(href|src|srcset|alt|colspan|rowspan|lang|dir|title)$/i.test(a.name)) el.removeAttribute(a.name);
    for (const k of ["href", "src"]) if (/^\s*(javascript|vbscript):/i.test(el.getAttribute(k) || "")) el.removeAttribute(k);
    if (el.localName === "img") { el.loading = "lazy"; el.decoding = "async"; }
  }
  const mk = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text) e.textContent = text; return e; };
  const host = mk("div"); host.id = ID;
  host.style.cssText = "all:initial;position:fixed;inset:0;z-index:2147483646;display:block";
  const root = host.attachShadow({ mode: "closed" });
  const css = new CSSStyleSheet();
  css.replaceSync(`
    :host { color-scheme: ${opts.light ? "light" : "dark"}; }
    .page { position: absolute; inset: 0; overflow-y: auto; outline: 0; background: ${opts.bg}; color: ${opts.fg}; scrollbar-width: thin;
      font: 18px/1.7 ${opts.font}; }
    .page > article { max-width: 680px; margin: 0 auto; padding: 72px 24px 120px; overflow-wrap: break-word; }
    article article, article > div { margin: 0; padding: 0; }
    article > div > :first-child { margin-top: 0; }
    h1.t { font: 700 36px/1.18 ${opts.display}; letter-spacing: -0.022em; margin: 0 0 12px; text-wrap: balance; }
    article > .by { font-size: 14px; color: ${opts.dim}; margin-bottom: 36px; }
    h1, h2, h3, h4 { font-family: ${opts.display}; line-height: 1.3; letter-spacing: -0.012em; margin: 1.6em 0 .5em; }
    h1, h2 { font-size: 25px; } h3, h4 { font-size: 20px; }
    p, ul, ol, blockquote, pre, table, figure { margin: 0 0 1.15em; }
    img, video { max-width: 100%; height: auto; border-radius: 10px; }
    figure { margin-left: 0; margin-right: 0; } figcaption { font-size: 14px; color: ${opts.dim}; margin-top: 8px; line-height: 1.45; }
    a { color: inherit; text-decoration-color: ${opts.dim}; text-underline-offset: 3px; }
    blockquote { margin-left: 0; padding-left: 18px; border-left: 2px solid ${opts.line}; color: ${opts.dim}; }
    pre, code { font: 15px/1.55 ui-monospace, Consolas, monospace; } pre { overflow-x: auto; padding: 14px 16px; border-radius: 10px; background: ${opts.fill}; }
    table { border-collapse: collapse; display: block; overflow-x: auto; font-size: 16px; } td, th { border: 1px solid ${opts.line}; padding: 6px 10px; text-align: left; }
    .close { position: fixed; top: 16px; right: 22px; height: 32px; padding: 0 14px; border: 0; border-radius: 9px; background: ${opts.fill}; color: ${opts.fg}; font: 500 13px ${opts.font}; }
    .close:active { transform: scale(.97); }`);
  root.adoptedStyleSheets = [css];
  const page = mk("div", "page"), article = mk("article"), btn = mk("button", "close", opts.close);
  page.tabIndex = -1;
  const words = (art.textContent.match(/\S+/g) || []).length;
  const by = [art.byline, art.siteName || location.hostname, opts.minutes.replace("{n}", Math.max(1, Math.round(words / 200)))].filter(Boolean).join(" · ");
  article.append(mk("h1", "t", art.title || document.title), mk("div", "by", by), box);
  page.append(article, btn); root.append(page);
  const html = document.documentElement, was = html.style.overflow;
  const close = () => { html.style.overflow = was; removeEventListener("keydown", key, true); removeEventListener("popstate", close); host.remove(); };
  const key = (e) => { if (e.key === "Escape" && !document.fullscreenElement) { e.preventDefault(); e.stopPropagation(); close(); } };
  btn.addEventListener("click", close); host.addEventListener("frost-close", close);
  addEventListener("keydown", key, true); addEventListener("popstate", close);
  html.style.overflow = "hidden";
  html.append(host);
  // Reklam ve video sesi arkada surmesin
  document.querySelectorAll("video,audio").forEach((m) => m.pause());
  if (opts.motion) page.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: "ease-out" });
  page.focus({ preventScroll: true });
  return "on";
}
