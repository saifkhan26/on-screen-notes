// In every page and frame: finds the picture, GIF or video under a
// right-click or under the picker, even beneath the covers sites lay
// over them, reads who posted it, draws the screenshot box, and shows
// the little notes ("Sent…").
// The fetching and sending is background.js's.
"use strict";
(function () {
  if (globalThis.__osnContentLoaded) return;
  globalThis.__osnContentLoaded = true;

  const api = globalThis.browser ?? globalThis.chrome;
  const S = globalThis.OSNSites;
  const T = globalThis.OSNTaught;
  const top = window === window.top;

  // Smaller than this on a side is an icon, not a picture worth sending.
  const MIN_SIDE = 40;
  // A video file kept in the page is read whole only below this size.
  const MAX_PAGE_VIDEO = 1024 * 1024 * 1024;
  // Recording stops by itself after this long.
  const MAX_RECORD_S = 180;
  // Bytes per message when a recording or file goes to background.js.
  const CHUNK = 4 * 1024 * 1024;

  // ---- What is under a point ------------------------------------------

  let lastClick = null;
  document.addEventListener(
    "contextmenu",
    (e) => {
      lastClick = { x: e.clientX, y: e.clientY };
    },
    true,
  );
  // Where the pointer is, for "send what is under it" with a key.
  let pointer = null;
  document.addEventListener(
    "mousemove",
    (e) => {
      pointer = { x: e.clientX, y: e.clientY };
    },
    { capture: true, passive: true },
  );

  function shadowOf(el) {
    if ("openOrClosedShadowRoot" in el) return el.openOrClosedShadowRoot; // Firefox
    const dom = globalThis.chrome?.dom;
    if (dom?.openOrClosedShadowRoot) {
      try {
        return dom.openOrClosedShadowRoot(el);
      } catch {
        /* not an element it can read */
      }
    }
    return el.shadowRoot;
  }

  // Every element under (x, y), topmost first, inside shadow roots too.
  function stackAt(x, y) {
    const out = [];
    const walk = (root) => {
      let list;
      try {
        list = root.elementsFromPoint(x, y);
      } catch {
        return;
      }
      for (const el of list) {
        if (out.includes(el)) continue;
        const sr = shadowOf(el);
        if (sr && sr !== root) walk(sr);
        if (!out.includes(el)) out.push(el);
      }
    };
    walk(document);
    return out;
  }

  function contains(r, x, y) {
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
  }

  function backgroundUrl(el) {
    let v;
    try {
      v = getComputedStyle(el).backgroundImage;
    } catch {
      return null;
    }
    if (!v || v === "none") return null;
    const m = v.match(/url\((['"]?)(.*?)\1\)/);
    if (!m || m[2].startsWith("data:image/svg")) return null;
    try {
      return new URL(m[2], location.href).href;
    } catch {
      return null;
    }
  }

  // `el` as something to send, or null.
  function asMedia(el) {
    if (!(el instanceof Element)) return null;
    const tag = el.tagName.toUpperCase();
    if (tag === "IMG") return el.currentSrc || el.src ? { el, kind: "image" } : null;
    if (tag === "VIDEO") return { el, kind: "video" };
    if (tag === "CANVAS") return el.width > 0 && el.height > 0 ? { el, kind: "canvas" } : null;
    if (tag === "PICTURE") {
      const img = el.querySelector("img");
      return img ? asMedia(img) : null;
    }
    if (tag === "SVG" || tag === "HTML" || tag === "BODY") return null;
    const bg = backgroundUrl(el);
    return bg ? { el, kind: "background", url: bg } : null;
  }

  function sizeOk(el, min) {
    const r = el.getBoundingClientRect();
    return r.width >= min && r.height >= min;
  }

  // The pictures, GIFs and videos under (x, y), topmost first: those the
  // point hits, then those under covers that let the pointer through
  // (inside the topmost elements), then any whose box holds the point.
  // The room the page gives `el`, in its own pixels (a page or picture
  // zoomed by a script doesn't count).
  function boxOf(el) {
    return { w: el.offsetWidth || 0, h: el.offsetHeight || 0 };
  }

  // Whether `el` shows a picture much smaller than its room: likely the
  // blurry (or blank) stand-in for one still loading.
  function standIn(el) {
    if (el instanceof HTMLImageElement) return S.stretched(el.naturalWidth, el.naturalHeight, boxOf(el));
    return el instanceof HTMLCanvasElement && S.stretched(el.width, el.height, boxOf(el));
  }

  // `m`, or the picture it stands in for: sites put the real one in the
  // same spot, over or under the blurry one.
  function realOf(m, list) {
    if (!m || !standIn(m.el)) return m;
    const a = m.el.getBoundingClientRect();
    const near = (p, q) => Math.abs(p - q) <= 4;
    const same = (b) => near(a.left, b.left) && near(a.top, b.top) && near(a.right, b.right) && near(a.bottom, b.bottom);
    return list.find((k) => k.kind === "image" && k !== m && !standIn(k.el) && same(k.el.getBoundingClientRect())) || m;
  }

  function mediaAt(x, y, min = MIN_SIDE) {
    const found = [];
    const add = (m) => {
      if (m && !found.some((f) => f.el === m.el) && sizeOk(m.el, min)) found.push(m);
    };
    const stack = stackAt(x, y);
    for (const el of stack) add(asMedia(el));
    for (const el of stack.slice(0, 6)) {
      if (el === document.documentElement || el === document.body) continue;
      for (const inner of el.querySelectorAll("img, video, canvas")) {
        if (contains(inner.getBoundingClientRect(), x, y)) add(asMedia(inner));
      }
    }
    if (!found.length) {
      for (const inner of document.querySelectorAll("img, video, canvas")) {
        if (contains(inner.getBoundingClientRect(), x, y)) add(asMedia(inner));
      }
    }
    const first = realOf(found[0], found);
    return first ? [first, ...found.filter((m) => m !== first)] : found;
  }

  // ---- Who posted it --------------------------------------------------

  function handleInXName(block) {
    for (const span of block.querySelectorAll("span")) {
      const t = span.textContent.trim();
      if (/^@[A-Za-z0-9_]{1,15}$/.test(t)) return t.slice(1);
    }
    const a = block.querySelector('a[href^="/"]');
    const m = a && a.getAttribute("href").match(/^\/([A-Za-z0-9_]{1,15})$/);
    return m ? m[1] : null;
  }

  // X: the closest post around the media (a quoted post inside another
  // is closer than the one quoting it) names its author in a
  // "User-Name" block; its time stamp links to it.
  function fromX(el) {
    for (let a = el; a && a !== document.body; a = a.parentElement) {
      const name = a.querySelector('[data-testid="User-Name"]');
      if (!name) continue;
      const author = handleInXName(name);
      if (!author) return null;
      let post = "";
      const time = a.querySelector('a[href*="/status/"] time');
      const link = time && time.closest("a");
      const p = link && S.xPostFromHref(link.getAttribute("href"), location.href);
      if (p && p.author.toLowerCase() === author.toLowerCase()) post = p.post;
      return { author, site: "X", post };
    }
    return null;
  }

  // Instagram, where the address has no name (the feed): the post's
  // header links to its author's profile first.
  function fromInstagram(el) {
    const box = el.closest('article, div[role="dialog"]');
    if (!box) return null;
    for (const a of box.querySelectorAll("a[href]")) {
      let path;
      try {
        path = new URL(a.getAttribute("href"), location.href).pathname;
      } catch {
        continue;
      }
      const m = path.match(/^\/([A-Za-z0-9._]{1,30})\/?$/);
      if (!m || !S.isIgUser(m[1])) continue;
      let post = "";
      const pl = box.querySelector('a[href*="/p/"], a[href*="/reel/"]');
      if (pl) {
        try {
          const u = new URL(pl.getAttribute("href"), location.href);
          post = u.origin + u.pathname;
        } catch {
          /* no post address */
        }
      }
      return { author: m[1], site: "Instagram", post };
    }
    return null;
  }

  function fromBluesky(el) {
    const item = el.closest('[data-testid^="feedItem-by-"], [data-testid^="postThreadItem-by-"]');
    if (!item) return null;
    const author = S.bskyHandle(item.getAttribute("data-testid").replace(/^(feedItem|postThreadItem)-by-/, ""));
    if (!author) return null;
    const pl = item.querySelector('a[href*="/post/"]');
    let post = "";
    try {
      post = pl ? new URL(pl.getAttribute("href"), location.href).href : "";
    } catch {
      /* no post address */
    }
    return { author, site: "Bluesky", post };
  }

  // Pinterest: a pin's page links to where the picture came from (an
  // Instagram or X post, an ArtStation page…): who that names is the
  // likely artist; the pinner seldom is. Some links go through
  // pinterest.com/offsite/?url=….
  function fromPinterest() {
    if (!/^\/pin\/\d+/.test(location.pathname)) return null;
    let source = "";
    for (const a of document.querySelectorAll("a[href]")) {
      let u;
      try {
        u = new URL(a.href);
      } catch {
        continue;
      }
      if (/(^|\.)pinterest\.[a-z.]+$/.test(u.hostname)) {
        const out = u.pathname.startsWith("/offsite") && u.searchParams.get("url");
        if (!out) continue;
        try {
          u = new URL(out);
        } catch {
          continue;
        }
      }
      if (u.protocol !== "https:" && u.protocol !== "http:") continue;
      const r = S.authorFromLink(u.href, a.textContent);
      if (r) return { ...r, post: r.post || u.href };
      if (!source) source = u.href;
    }
    return source ? { author: "", site: "", post: source } : null;
  }

  // ArtStation: a card links to its artwork and shows only its artist's
  // display name, so the site is asked for the handle; on an artwork's own
  // page the link beside it names them too.
  function fromArtStation(el) {
    const a = el.closest("a[href]");
    let work = a ? S.artstationWork(a.href) : "";
    // A link to someone, with their avatar.
    const linked = a && !work ? S.authorFromLink(a.href, "") : null;
    if (linked) return linked;
    const owner = S.ownerOfPage(location.href);
    const here = S.artstationWork(location.href);
    work = work || here;
    if (!work) return owner;
    const post = `https://www.artstation.com/artwork/${work}`;
    if (owner) return { ...owner, post };
    const beside = work === here ? document.querySelector("a.project-user-avatar[href]") : null;
    const shown = beside && S.authorFromLink(beside.href, "");
    return { author: "", site: "ArtStation", post, ask: { url: `${location.origin}/projects/${work}.json`, read: S.artstationUser, else: shown ? shown.author : "" } };
  }

  // Cara: a post's header links to its poster three times (picture, name,
  // "@handle"). A picture in a grid has no header: its file may be named
  // for them, else its address holds its post's id, and the site is asked
  // whose that is.
  function fromCara(el) {
    const postOf = (e) => S.caraPost(e.currentSrc || e.src || e.href || e.poster || "");
    const file = el.currentSrc || el.src || backgroundUrl(el) || "";
    let id = postOf(el) || S.caraPost(file);
    const a = el.closest("a[href]");
    if (!id && a) {
      id = S.caraPost(a.href);
      const linked = id ? null : S.authorFromLink(a.href, "");
      if (linked) return linked;
    }
    let author = "";
    for (let box = el.parentElement; box && box !== document.body; box = box.parentElement) {
      const ids = new Set([...box.querySelectorAll('img[src*="/posts/"], video, a[href*="/post/"]')].map(postOf).filter(Boolean));
      if (id) ids.add(id);
      // More than one post: whatever header is in there may be another's.
      if (ids.size > 1) break;
      if (ids.size) [id] = ids;
      const links = [...box.querySelectorAll('a[href^="/"]')].map((l) => [l.getAttribute("href"), l.textContent.trim()]);
      // Not one the post's words mention: that is a single link.
      const head = links.find(([href, text]) => text.startsWith("@") && href.toLowerCase() === `/${text.slice(1).toLowerCase()}` && links.filter(([h]) => h === href).length > 1);
      if (head) {
        author = head[1].slice(1);
        break;
      }
    }
    const owner = author ? null : S.ownerOfPage(location.href);
    author = author || (owner ? owner.author : S.caraFileUser(file));
    if (!author && !id) return null;
    const who = { author, site: "Cara", post: id ? `https://cara.app/post/${id}` : "" };
    if (!author) who.ask = { url: `${location.origin}/post/${id}`, read: S.caraUser };
    return who;
  }

  // The rules the user taught it (taught.js), by site.
  let taught = {};
  const taughtRead = api.storage.local.get({ taught: {} }).then((s) => void (taught = s.taught || {}), () => {});
  api.storage.onChanged.addListener((changes, area) => {
    if (area === "local" && changes.taught) taught = changes.taught.newValue || {};
  });

  // Who posted `el`: `{ author, site, post }` or null. With no `author`
  // but `ask`, the site can be asked (`whoIs`). What the user taught it
  // about a site goes before what it knows.
  function whoPosted(el) {
    const host = T.hostOf(location.hostname);
    const who = whoBySite(el);
    const author = taught[host] ? T.artistOf(taught[host], el, location.href) : "";
    return author ? { site: host, post: "", ...who, author } : who;
  }

  function whoBySite(el) {
    const host = location.hostname.replace(/^(www|mobile|m)\./, "");
    const fromUrl = S.authorFromUrl(location.href);
    try {
      if (host === "artstation.com") return fromArtStation(el);
      if (host === "cara.app") return fromCara(el);
      if (host === "x.com" || host === "twitter.com") return fromX(el) || fromUrl;
      if (host === "instagram.com") return fromUrl || fromInstagram(el);
      if (host === "bsky.app") return fromBluesky(el) || fromUrl;
      if (/(^|\.)pinterest\.[a-z.]+$/.test(location.hostname)) return fromPinterest() || fromUrl;
    } catch {
      /* a page laid out unlike the one this was written for */
    }
    return fromUrl;
  }

  // ---- Asking the site who posted it ------------------------------------

  // A send waits for the answer, so not for long. Sites shut out who asks
  // too much at once: few at a time, with a pause between.
  const ASK_MS = 4000;
  const ASK_AT_ONCE = 2;
  const ASK_GAP_MS = 250;
  // Refused, or this many in a row without an answer: left alone a while.
  const ASK_FAILS = 2;
  const ASK_REST_MS = 5 * 60_000;
  const answers = new Map(); // address → Promise of the name, "" for none
  const askLine = [];
  let askNow = 0;
  let askFails = 0;
  let askAfter = 0;

  // What `read` finds in what this site answers at `url`: a name, or ""
  // (asked again next time).
  function askSite(url, read) {
    if (!answers.has(url)) {
      const p = new Promise((done) => askLine.push({ url, read, done }));
      answers.set(url, p);
      p.then((name) => name || answers.delete(url));
      askNext();
    }
    return answers.get(url);
  }

  async function askNext() {
    if (askNow >= ASK_AT_ONCE || !askLine.length) return;
    const { url, read, done } = askLine.shift();
    askNow++;
    let name = "";
    if (Date.now() >= askAfter) {
      let refused = false;
      try {
        const r = await fetch(url, { signal: AbortSignal.timeout(ASK_MS) });
        refused = [401, 403, 429].includes(r.status);
        if (r.ok) name = read(await r.text());
        // Gone is an answer.
        else if (r.status !== 404 && r.status !== 410) throw new Error(String(r.status));
        askFails = 0;
      } catch {
        if (++askFails >= ASK_FAILS || refused) {
          askFails = 0;
          askAfter = Date.now() + ASK_REST_MS;
        }
      }
    }
    done(name);
    if (askLine.length && Date.now() >= askAfter) await new Promise((r) => setTimeout(r, ASK_GAP_MS));
    askNow--;
    askNext();
  }

  // `whoPosted`, the site asked when the page doesn't say.
  async function whoIs(el) {
    await taughtRead;
    const who = whoPosted(el);
    if (!who || who.author || !who.ask) return who;
    return { ...who, author: (await askSite(who.ask.url, who.ask.read)) || who.ask.else || "" };
  }

  // ---- What to send ---------------------------------------------------

  function imageUrls(img) {
    const sets = [img.getAttribute("srcset")];
    const picture = img.closest("picture");
    if (picture) for (const s of picture.querySelectorAll("source[srcset]")) sets.push(s.getAttribute("srcset"));
    const best = S.largestFromSrcset(sets, location.href);
    const urls = [...lazyOf(img, picture), best, img.currentSrc, img.src].filter(Boolean);
    return [...new Set(urls.flatMap((u) => S.biggerUrls(u)))];
  }

  // The real picture's addresses, while `img` shows a stand-in or nothing
  // yet (`picture`: the element around it, if any). Once it shows the real
  // one, what it shows is right, whatever those attributes still say.
  function lazyOf(img, picture) {
    if (img.naturalWidth && !standIn(img)) return [];
    const sets = picture ? [...picture.querySelectorAll("source[data-srcset]")].map((s) => s.getAttribute("data-srcset")) : [];
    const out = S.lazyUrls((name) => img.getAttribute(name), location.href, sets);
    // Or in the copy beside it for browsers without scripts.
    const spare = [img.nextElementSibling, img.previousElementSibling].find((el) => el && el.tagName === "NOSCRIPT");
    const inner = spare && new DOMParser().parseFromString(spare.textContent, "text/html").querySelector("img");
    if (inner) {
      const best = S.largestFromSrcset([inner.getAttribute("srcset")], location.href) || inner.getAttribute("src");
      try {
        const u = new URL(best || "", location.href);
        if (best && /^https?:$/.test(u.protocol)) out.push(u.href);
      } catch {
        /* a broken address */
      }
    }
    return out;
  }

  function videoUrls(v) {
    const urls = [];
    if (v.currentSrc) urls.push(v.currentSrc);
    if (v.src) urls.push(v.src);
    for (const s of v.querySelectorAll("source[src]")) {
      try {
        urls.push(new URL(s.getAttribute("src"), location.href).href);
      } catch {
        /* a broken address */
      }
    }
    return [...new Set(urls)];
  }

  function blobToDataUrl(blob) {
    return new Promise((resolve, reject) => {
      const r = new FileReader();
      r.onload = () => resolve(r.result);
      r.onerror = () => reject(r.error);
      r.readAsDataURL(blob);
    });
  }

  // A picture shown from this page's own memory (blob:), or a canvas, as
  // PNG: those have no address the background could fetch.
  function drawn(el) {
    const w = el.naturalWidth || el.width;
    const h = el.naturalHeight || el.height;
    const c = document.createElement("canvas");
    c.width = w;
    c.height = h;
    c.getContext("2d").drawImage(el, 0, 0, w, h);
    return c.toDataURL("image/png");
  }

  // What background.js needs to send `m`. `peek`: only to look at it
  // (check it, look for it), so a video file kept in the page isn't read.
  // `ask`: the site is asked who posted it if the page doesn't say.
  async function describe(m, peek = false, ask = true) {
    if (m.desc && !peek) return m.desc;
    const el = m.el;
    const r = el.getBoundingClientRect();
    // Read off the page now; the rest too, while the site answers.
    const poster = ask ? whoIs(el) : Promise.resolve(whoPosted(el));
    const d = {
      kind: m.kind,
      urls: [],
      page: location.href,
      title: document.title,
      author: "",
      site: "",
      post: "",
      name: "",
      rect: { x: r.left, y: r.top, w: r.width, h: r.height },
      vw: window.innerWidth,
      topFrame: top,
    };
    if (m.kind === "image") d.urls = imageUrls(el);
    else if (m.kind === "background") d.urls = S.biggerUrls(m.url);
    else if (m.kind === "video") d.urls = videoUrls(el);
    // What the page shows: small, quick to fetch, enough to compare.
    d.shown = m.kind === "image" ? el.currentSrc || el.src : m.kind === "background" ? m.url : m.kind === "video" ? el.poster || "" : "";
    // Not its stand-in, which may look like any other.
    if (m.kind === "image" && (!el.naturalWidth || standIn(el)) && d.urls.length) d.shown = d.urls[0];
    // For telling a stand-in by its size, once the file is here. Not for one
    // the page shows in its own size on purpose.
    const look = getComputedStyle(el);
    const fills = m.kind === "background" ? /cover|contain/.test(look.backgroundSize) : !/^(none|scale-down)$/.test(look.objectFit);
    if (m.kind !== "video" && fills) d.box = boxOf(el);
    const first = d.urls[0] || "";
    try {
      if (m.kind === "canvas") {
        d.dataUrl = el.toDataURL("image/png");
      } else if (m.kind === "image" && first.startsWith("data:")) {
        d.dataUrl = first;
      } else if (m.kind === "image" && first.startsWith("blob:")) {
        d.dataUrl = drawn(el);
      } else if (m.kind === "video" && peek) {
        /* nothing to read */
      } else if (m.kind === "video" && (!first || first.startsWith("blob:") || /\.m3u8(\?|$)/i.test(first))) {
        // A whole file kept in the page can be read here; a stream (most
        // sites' players) cannot: it is downloaded from its post, or
        // recorded as it plays.
        d.stream = true;
        if (first.startsWith("blob:")) {
          const blob = await (await fetch(first)).blob();
          if (blob.size > 0 && blob.size <= MAX_PAGE_VIDEO && /^video\//.test(blob.type)) {
            m.blob = blob;
            d.stream = false;
          }
        }
      }
    } catch {
      /* the background tries what it can */
    }
    const who = (await poster) || {};
    d.author = who.author || "";
    d.site = who.site || "";
    d.post = who.post || "";
    d.name = S.nameFromUrl(d.urls[0] || "") || d.author;
    return d;
  }

  // ---- Notes on the page ----------------------------------------------

  // Each note is a card of its own, in a pile at the bottom right: the
  // newest in front, the ones before it behind, their top edges showing
  // and a line over them saying how they are doing. The pointer over the
  // pile spreads it out as a list, the newest at the bottom. What went
  // fine goes when its own time is up (the pointer holds it); something
  // still under way stays until it is done, an error until it is closed or
  // a button on it is used. There may be any number. A note of
  // something under way (`kind` "": "Sending…", "Sending 2 of 5…", a
  // recording's clock) has a spinner; one thing done (a send, from the key
  // press to what it came to) is one card, known by its `id` (`opId()`),
  // so two sends at once keep their own, in the order they were started.
  // What it came to taking it over makes it pulse where it is.
  // How many show behind the front one.
  const PEEK = 2;
  const STACK_CSS =
    ":host{all:initial}" +
    ".stack{position:relative;display:flex;flex-direction:column;align-items:flex-end;gap:8px}" +
    // Spread out: room around it for the shadows, and it scrolls when it is taller than the window.
    ".stack.open{box-sizing:border-box;max-height:100vh;margin:-16px;padding:16px;overflow:hidden auto;overscroll-behavior:contain;scrollbar-width:thin;scrollbar-color:#52525b transparent}" +
    // Piled up: those behind take the front one's size.
    ".stack:not(.open) .card:not(.front){position:absolute;right:0;bottom:0;width:100%;height:100%;max-width:none;overflow:hidden;transform-origin:top;transform:translateY(calc(var(--d)*-9px)) scale(calc(1 - var(--d)*.05))}" +
    ".stack:not(.open) .card:not(.front)>*{visibility:hidden}.stack:not(.open) .card.deep{opacity:0}" +
    ".sum{display:none;font:11px/1.3 system-ui,sans-serif;color:#d4d4d8}.sum.on{display:block}" +
    ".stack:not(.open) .sum{position:absolute;right:0;bottom:calc(100% + var(--peek)*9px + 6px);white-space:nowrap;background:#18181b;border:1px solid #3f3f46;border-radius:999px;padding:2px 9px}.stack .sum.warn{border-color:#eab308}.stack .sum.bad{border-color:#ef4444}" +
    ".stack:not(.open) .sum button,.stack.open .sum span{display:none}" +
    ".card{position:relative;flex:none;box-sizing:border-box;display:flex;gap:10px;align-items:flex-start;font:13px/1.4 system-ui,sans-serif;color:#f4f4f5;background:#18181b;" +
    "border:1px solid #3f3f46;border-radius:8px;padding:8px 26px 8px 12px;max-width:360px;box-shadow:0 4px 16px rgba(0,0,0,.35);" +
    "transition:opacity .2s;animation:osn-in .22s cubic-bezier(.2,.8,.2,1)}" +
    ".card.error{border-color:#ef4444}.card.warn{border-color:#eab308}.card.ok{border-color:#a1a1aa}.card.live{border-style:dashed}" +
    ".spin{display:inline-block;width:9px;height:9px;margin-right:7px;vertical-align:-1px;border:2px solid #52525b;border-top-color:#f4f4f5;border-radius:50%;animation:osn-spin .8s linear infinite}" +
    "@keyframes osn-spin{to{transform:rotate(360deg)}}" +
    ".card.front.pulse,.open .card.pulse{animation:osn-pulse .4s ease-out}.card.out{animation:osn-out .18s ease-in forwards}" +
    "@keyframes osn-in{from{transform:translateY(24px);opacity:0}to{transform:none;opacity:1}}" +
    "@keyframes osn-out{to{transform:translateX(32px);opacity:0}}" +
    "@keyframes osn-pulse{0%{transform:scale(1.04)}100%{transform:none}}" +
    "@media (prefers-reduced-motion:reduce){.card,.card.pulse,.card.out{animation-duration:1ms}.spin{animation-duration:2.4s}}" +
    ".pics{position:relative;flex:none}.pics:empty{display:none}" +
    ".pics img{display:block;width:44px;height:44px;object-fit:cover;border-radius:5px;background:#27272a}" +
    ".more{position:absolute;right:-4px;bottom:-4px;font-size:11px;line-height:1;padding:2px 4px;border-radius:5px;background:#3f3f46;color:#f4f4f5}" +
    ".body{min-width:0}" +
    ".acts{display:flex;gap:6px;flex-wrap:wrap;margin-top:6px}.acts:empty{display:none}" +
    "button{font:12px/1.3 system-ui,sans-serif;color:#f4f4f5;background:#27272a;border:1px solid #52525b;border-radius:6px;padding:3px 9px;cursor:pointer}" +
    "button:hover{background:#3f3f46}" +
    "button.x{position:absolute;top:4px;right:4px;border:0;background:none;color:#a1a1aa;padding:0 4px;font-size:15px;line-height:1;opacity:0}" +
    ".card:hover button.x,.card.error button.x,.card.warn button.x,.card.boxed button.x{opacity:1}button.x:hover{color:#f4f4f5;background:none}" +
    ".box{margin-top:6px}.box .row{display:flex;gap:6px}" +
    "input{font:12px/1.3 system-ui,sans-serif;color:#f4f4f5;background:#09090b;border:1px solid #52525b;border-radius:6px;padding:3px 7px;width:180px;min-width:0;flex:1}" +
    "input:focus{outline:none;border-color:#f4f4f5}input::placeholder{color:#71717a}" +
    ".sugg{display:flex;gap:4px;flex-wrap:wrap;margin-top:5px}.sugg:empty{display:none}" +
    "button.chip{padding:1px 8px;border-radius:999px}button.chip span{color:#a1a1aa}button.chip.on{border-color:#f4f4f5;background:#3f3f46}";
  let stack = null; // { host, list, sum, cards: [{ el, id, kind, live, sticky, timer, due, left, box }], held }
  let ops = 0;
  // This frame's own, so ids from other frames' notes never clash.
  const OPS_FROM = Math.random().toString(36).slice(2, 8);
  // A new card's id, for one thing done.
  function opId() {
    return `${OPS_FROM}-${++ops}`;
  }

  function noteStack() {
    if (stack && stack.host.isConnected) return stack;
    const host = document.createElement("osn-toast");
    host.style.cssText = "all: initial; position: fixed; right: 16px; bottom: 16px; z-index: 2147483647;";
    const root = host.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = STACK_CSS;
    const list = document.createElement("div");
    list.className = "stack";
    // Over the pile: how those behind are doing. Over the list: close them.
    const sum = document.createElement("div");
    sum.className = "sum";
    const clear = document.createElement("button");
    clear.textContent = "Close all";
    clear.title = "Close all but what is still under way";
    clear.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      for (const c of stack.cards.filter((k) => !k.live)) dropCard(c);
    });
    sum.append(document.createElement("span"), clear);
    list.appendChild(sum);
    root.append(style, list);
    (document.body || document.documentElement).appendChild(host);
    stack = { host, list, sum, cards: [], held: false };
    list.addEventListener("mouseenter", () => holdCards(true));
    list.addEventListener("mouseleave", () => holdCards(false));
    // A box on a card has the keyboard: it must not slip behind.
    list.addEventListener("focusin", () => arrange());
    list.addEventListener("focusout", () => setTimeout(arrange, 0));
    return stack;
  }

  // The pointer over the stack holds every card; off it, each has what
  // it had left (a moment at least).
  function holdCards(hold) {
    const s = stack;
    if (!s) return;
    s.held = hold;
    for (const c of s.cards) {
      clearTimeout(c.timer);
      if (c.sticky) continue;
      if (hold) c.left = Math.max(0, c.due - Date.now());
      else timeCard(c, Math.max(c.left || 0, 1500));
    }
    arrange();
  }

  // `ms` 0: it stays until it is closed.
  function timeCard(c, ms) {
    clearTimeout(c.timer);
    c.sticky = !ms;
    if (c.sticky) return;
    c.due = Date.now() + ms;
    c.left = ms;
    if (!stack.held) c.timer = setTimeout(() => dropCard(c), ms);
  }

  // Change the stack, the cards that stay gliding to their new places.
  function glide(change) {
    const list = stack.list;
    const before = new Map([...list.children].map((el) => [el, el.getBoundingClientRect().top]));
    change();
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    for (const el of list.children) {
      const was = before.get(el);
      const dy = was === undefined ? 0 : was - el.getBoundingClientRect().top;
      // To wherever the styles have it (a card behind is moved by them).
      if (dy && el.animate) el.animate([{ transform: `translateY(${dy}px)` }], { duration: 220, easing: "cubic-bezier(.2,.8,.2,1)" });
    }
  }

  function dropCard(c) {
    const s = stack;
    if (!s || !s.cards.includes(c)) return;
    clearTimeout(c.timer);
    const front = s.cards[s.cards.length - 1] === c;
    s.cards = s.cards.filter((k) => k !== c);
    // The front one leaves the pile as it is, the next one in front at once.
    if (front && !s.list.classList.contains("open")) {
      const { offsetWidth: w, offsetHeight: h } = c.el;
      c.el.style.cssText += `position:absolute;right:0;bottom:0;width:${w}px;height:${h}px`;
      c.el.classList.add("front");
    }
    c.el.classList.add("out");
    arrange();
    setTimeout(() => glide(() => c.el.remove()), 180);
  }

  // Cards stay in the order things were started: the latest in front of
  // the pile, at the bottom of the list. Spread out while the pointer is
  // over it, or a box on a card has the keyboard.
  function arrange() {
    const s = stack;
    if (!s) return;
    const focused = s.list.getRootNode().activeElement;
    const open = s.held || !!(focused && focused.tagName === "INPUT");
    const behind = s.cards.slice(0, -1);
    const place = () => {
      s.list.classList.toggle("open", open);
      s.list.style.setProperty("--peek", String(Math.min(behind.length, PEEK)));
      s.cards.forEach((c, i) => {
        const d = s.cards.length - 1 - i;
        c.el.classList.toggle("front", !d);
        c.el.classList.toggle("deep", d > PEEK);
        c.el.style.setProperty("--d", String(d));
      });
      const many = (n, what) => (n ? [`${n} ${what}`] : []);
      const live = behind.filter((c) => c.live).length;
      const bad = behind.filter((c) => c.kind === "error").length;
      const warn = behind.filter((c) => c.kind === "warn").length;
      s.sum.firstChild.textContent = [...many(live, "in progress"), ...many(bad, bad === 1 ? "problem" : "problems"), ...many(warn, warn === 1 ? "warning" : "warnings"), ...many(behind.length - live - bad - warn, "done")].join(" · ");
      s.sum.classList.toggle("bad", bad > 0);
      s.sum.classList.toggle("warn", warn > 0);
      s.sum.classList.toggle("on", open ? s.cards.filter((c) => !c.live).length > 1 : behind.length > 0);
      // The newest is at the bottom, where the pile was.
      if (open && !was) s.list.scrollTop = s.list.scrollHeight;
    };
    const was = s.list.classList.contains("open");
    if (open === was) place();
    else glide(place);
  }

  function fillCard(c, text, kind, actions, pics) {
    const el = c.el;
    c.kind = kind;
    el.className = `card ${kind || "live"}`;
    el.textContent = "";
    c.box = null;
    const strip = document.createElement("div");
    strip.className = "pics";
    const shown = (pics || []).filter(Boolean);
    if (shown.length) {
      const img = document.createElement("img");
      img.alt = "";
      img.addEventListener("error", () => strip.remove());
      img.src = shown[0];
      strip.appendChild(img);
      if (shown.length > 1) {
        const more = document.createElement("span");
        more.className = "more";
        more.textContent = `+${shown.length - 1}`;
        strip.appendChild(more);
      }
    }
    const body = document.createElement("div");
    body.className = "body";
    const words = document.createElement("div");
    words.className = "text";
    if (!kind) {
      const spin = document.createElement("span");
      spin.className = "spin";
      words.appendChild(spin);
    }
    words.appendChild(document.createTextNode(text));
    const acts = document.createElement("div");
    acts.className = "acts";
    let box = null;
    for (const a of actions || []) {
      if (a.input) {
        box = box || cardBox(c, a, pics);
        continue;
      }
      const b = document.createElement("button");
      b.textContent = a.label;
      b.addEventListener("click", (e) => {
        e.preventDefault();
        e.stopPropagation();
        // Its answer takes the card's place.
        if (a.answer) return askInCard(c, a.msg, a.busy || "Asking On-Screen Notes…", pics);
        dropCard(c);
        if (a.run) a.run();
        else api.runtime.sendMessage(a.msg).catch(() => {});
      });
      acts.appendChild(b);
    }
    const x = document.createElement("button");
    x.className = "x";
    x.title = "Close";
    x.textContent = "×";
    x.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      dropCard(c);
    });
    body.append(words);
    if (box) {
      body.append(box);
      el.classList.add("boxed");
    }
    body.append(acts);
    el.append(strip, body, x);
  }

  // Send `msg` (a button's, or a box's with what was typed) to
  // background.js; the card says it is under way (`busy`), then what came
  // of it: `{ ok, message, actions }` or `{ ok: false, error }`.
  async function askInCard(c, msg, busy, pics) {
    settleCard(c, busy, "", [], pics);
    const r = await api.runtime.sendMessage(msg).catch((e) => ({ ok: false, error: String(e?.message || e) }));
    const ok = !!(r && r.ok);
    settleCard(c, ok ? r.message : (r && r.error) || "Couldn't reach On-Screen Notes", ok ? "ok" : "error", (ok && r.actions) || [], pics);
  }

  // Card `c` filled anew where it is (a new card if it was closed
  // meanwhile), and timed as `toast` times a card.
  function settleCard(c, text, kind, actions, pics) {
    if (!stack || !stack.cards.includes(c)) {
      if (kind) toast(text, kind, actions, pics);
      return;
    }
    const was = c.el.className;
    fillCard(c, text, kind, actions, pics);
    c.live = !kind;
    if (kind && was.includes("live")) {
      pulse(c);
    }
    arrange();
    timeCard(c, cardTime(kind, actions));
  }

  // What a card came to, taking it over: it pulses where it is (a card
  // behind the front one does not; it must not later either).
  function pulse(c) {
    c.el.classList.add("pulse");
    setTimeout(() => c.el.classList.remove("pulse"), 450);
  }

  // How long a card stays: one under way until what it came to takes its
  // place, an error until it is closed (0: no time of its own); a warning
  // (`kind` "warn": nothing broke, but look) longer than what went fine, one
  // with a box to type in long enough to get to it.
  function cardTime(kind, actions) {
    if (!kind || kind === "error") return 0;
    if (kind === "warn") return 20000;
    if ((actions || []).some((a) => a.input)) return 15000;
    return actions && actions.length ? 9000 : 4500;
  }

  // What a box on a card offers as you type (`a.input.list`): `ask` gets
  // it from background.js, `offer` picks from its answer for what was
  // typed, `chip` is one's words (plain, then faint), `fill` what Tab puts
  // in the box, and `send` what is sent of one (or of what was typed): the
  // fields to add to the box's `msg`, and what the card says meanwhile.
  const LISTS = {
    // The artists' tags the slides have, once something is typed.
    artist: {
      ask: "osn-artist-tags",
      offer(r, typed) {
        const q = S.fold(typed.replace(/^[@#]+/, ""));
        if (!q) return [];
        const hits = (r.tags || []).filter((t) => S.fold(t.tag).includes(q));
        // Those it starts with first, each lot most used first.
        return [...hits.filter((t) => S.fold(t.tag).startsWith(q)), ...hits.filter((t) => !S.fold(t.tag).startsWith(q))].slice(0, 5);
      },
      chip: (t) => [`#${t.tag}`, ` ${t.objects}`],
      fill: (t) => t.tag,
      send(t, opt) {
        const name = String((t && t.tag) || t || "").trim().replace(/^[@#]+/, "");
        return name ? { fields: { [opt.field || "author"]: name }, busy: `${opt.busy || "Tagging"} #${name}…` } : null;
      },
    },
    // The slides: the last visited until something is typed.
    slide: {
      ask: "osn-slides",
      atOnce: true,
      offer: (r, typed) => S.matchSlides(r.all || [], r.slides || [], typed),
      chip: (t) => [S.slideTitle(t), t.locked ? " locked" : ""],
      fill: (t) => S.slideTitle(t),
      send: (t) => (t && Number.isInteger(t.index) ? { fields: { slide: { index: t.index, name: t.name || "" } }, busy: "Setting it…" } : null),
    },
  };

  // A box on a card to type in (`a.input`: `{ list, placeholder, field,
  // busy, pickFirst, focus }`), with what `LISTS[list]` offers (the
  // artists' tags unless it says) as you type. Enter (or `a.label`'s
  // button) sends `a.msg` with what was typed; ↑/↓ pick an offered one,
  // Tab takes it into the box, Esc closes the card. `focus`: it has the
  // keyboard from the start. Keys typed here stay out of the page.
  function cardBox(c, a, pics) {
    const opt = a.input || {};
    const kind = LISTS[opt.list] || LISTS.artist;
    const wrap = document.createElement("div");
    wrap.className = "box";
    const row = document.createElement("div");
    row.className = "row";
    const input = document.createElement("input");
    input.type = "text";
    input.placeholder = opt.placeholder || "Who made it?";
    input.spellcheck = false;
    input.autocomplete = "off";
    const go = document.createElement("button");
    go.textContent = a.label || "Tag";
    const list = document.createElement("div");
    list.className = "sugg";
    row.append(input, go);
    wrap.append(row, list);
    let known = null;
    let shown = [];
    let pick = -1;
    const draw = () => {
      list.textContent = "";
      shown.forEach((t, i) => {
        const b = document.createElement("button");
        b.className = i === pick ? "chip on" : "chip";
        const [plain, faint] = kind.chip(t);
        b.textContent = plain;
        const n = document.createElement("span");
        n.textContent = faint;
        b.appendChild(n);
        // The box keeps the keyboard.
        b.addEventListener("mousedown", (e) => e.preventDefault());
        b.addEventListener("click", (e) => {
          e.preventDefault();
          e.stopPropagation();
          submit(t);
        });
        list.appendChild(b);
      });
    };
    const offer = () => {
      shown = known ? kind.offer(known, input.value) : [];
      pick = opt.pickFirst && input.value.trim() && shown.length ? 0 : -1;
      draw();
    };
    const load = () => {
      if (known) return;
      api.runtime
        .sendMessage({ type: kind.ask })
        .then((r) => {
          known = r || {};
          offer();
        })
        .catch(() => (known = {}));
    };
    const submit = (value) => {
      const sent = kind.send(value, opt);
      if (!sent) return input.focus();
      askInCard(c, { ...a.msg, ...sent.fields }, sent.busy, pics);
    };
    const chosen = () => (pick >= 0 && shown[pick] ? shown[pick] : input.value);
    input.addEventListener("focus", () => {
      timeCard(c, 0);
      load();
    });
    input.addEventListener("blur", () => {
      if (!input.value.trim() && stack && stack.cards.includes(c)) timeCard(c, 9000);
    });
    input.addEventListener("input", offer);
    input.addEventListener("keydown", (e) => {
      e.stopPropagation();
      if (e.key === "Enter") {
        e.preventDefault();
        submit(chosen());
      } else if (e.key === "Escape") {
        e.preventDefault();
        dropCard(c);
      } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && shown.length) {
        e.preventDefault();
        const n = shown.length + 1; // and none picked
        pick = ((pick + 1 + (e.key === "ArrowDown" ? 1 : -1) + n) % n) - 1;
        draw();
      } else if (e.key === "Tab" && shown.length) {
        e.preventDefault();
        input.value = kind.fill(shown[Math.max(pick, 0)]);
        offer();
      }
    });
    for (const t of ["keyup", "keypress"]) input.addEventListener(t, (e) => e.stopPropagation());
    go.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      submit(chosen());
    });
    if (kind.atOnce) load();
    c.box = { input, submit, field: opt.list === "slide" ? "slide" : opt.field || "author", focus: !!opt.focus };
    return wrap;
  }

  // A note: `actions` are buttons under the text, each `{ label, msg }` (a
  // click sends `msg` to background.js, as if this script had) or
  // `{ label, run }`; a click closes the card too. `pics`: addresses of
  // the pictures it is about, the first shown small beside it. `id`: the
  // card of the thing done it is about; without one, it takes over the
  // newest card without one that is under way (the background's notes:
  // "Connecting…", then what came of it).
  function toast(text, kind, actions = [], pics = [], id = "") {
    if (!top) return;
    const s = noteStack();
    s.host.style.display = "";
    const live = !kind;
    // What came of something under way, or how far it is now.
    let c = id ? s.cards.find((k) => k.id === id) : [...s.cards].reverse().find((k) => k.live && !k.id);
    if (c) {
      const was = c.el.className;
      fillCard(c, text, kind, actions, pics);
      if (!live && was.includes("live")) {
        pulse(c);
      }
    } else {
      c = { el: document.createElement("div"), id, live, sticky: false, timer: 0, due: 0, left: 0 };
      fillCard(c, text, kind, actions, pics);
      s.cards.push(c);
      glide(() => {
        s.list.appendChild(c.el);
        arrange();
      });
      if (s.list.classList.contains("open")) s.list.scrollTop = s.list.scrollHeight;
    }
    c.live = live;
    // Something done: what the background said was under way meanwhile
    // ("Connecting…") is over too.
    if (!live) for (const k of s.cards.filter((k) => k.live && !k.id && k !== c)) dropCard(k);
    arrange();
    timeCard(c, cardTime(kind, actions));
    if (c.box && c.box.focus) c.box.input.focus({ preventScroll: true });
  }

  // Hide the notes (a screen grab is taken: they are not the page's), or
  // show them again.
  function showNotes(show) {
    if (stack && stack.host.isConnected) stack.host.style.display = show ? "" : "none";
  }

  // What the buttons on this frame's notes do here, by number: the notes
  // show in the top frame, which can only say which was pressed.
  const runs = new Map();
  const MAX_RUNS = 60;

  // A note in the top frame, wherever this frame is.
  function note(text, kind, actions = [], pics = [], id = "") {
    if (top) return toast(text, kind, actions, pics, id);
    const far = actions.map((a) => {
      if (!a.run) return a;
      const back = opId();
      runs.set(back, a.run);
      if (runs.size > MAX_RUNS) runs.delete(runs.keys().next().value);
      return { label: a.label, back };
    });
    api.runtime.sendMessage({ type: "osn-relay-toast", text, kind, actions: far, pics, id }).catch(() => {});
  }

  // The address of what `m` shows, for a note's picture: a video's
  // poster, nothing for a canvas.
  function picOf(m) {
    if (!m) return "";
    if (m.kind === "image") return m.el.currentSrc || m.el.src || "";
    if (m.kind === "background") return m.url || "";
    if (m.kind === "video") return m.el.poster || "";
    return "";
  }

  // ---- Videos that only stream ----------------------------------------

  function secs(t) {
    return Number.isFinite(t) ? Math.round(t) : 0;
  }

  // Record `v` from its start to its end (or `MAX_RECORD_S`, or Esc) as
  // it plays: a WebM of its pictures, without sound.
  async function recordVideo(v, id = "") {
    const capture = v.captureStream ? () => v.captureStream() : v.mozCaptureStream ? () => v.mozCaptureStream() : null;
    if (!capture || typeof MediaRecorder === "undefined") throw new Error("This browser can't record videos");
    const types = ["video/webm;codecs=vp9", "video/webm;codecs=vp8", "video/webm"];
    const mimeType = types.find((t) => MediaRecorder.isTypeSupported(t));
    if (!mimeType) throw new Error("This browser can't record WebM video");
    const was = { loop: v.loop, time: v.currentTime, paused: v.paused };
    v.loop = false;
    try {
      v.currentTime = 0;
    } catch {
      /* a live stream starts where it is */
    }
    await v.play().catch(() => {});
    let stream;
    try {
      stream = new MediaStream(capture().getVideoTracks());
    } catch (e) {
      throw new Error(`The site won't let this video be recorded (${e.name || e})`);
    }
    if (!stream.getVideoTracks().length) throw new Error("This video has no picture to record");
    const rec = new MediaRecorder(stream, { mimeType, videoBitsPerSecond: 8_000_000 });
    const chunks = [];
    rec.ondataavailable = (e) => e.data && e.data.size && chunks.push(e.data);
    const stopped = new Promise((resolve) => (rec.onstop = resolve));
    let failed = null;
    rec.onerror = (e) => (failed = e.error || new Error("recording failed"));
    rec.start(1000);
    const started = performance.now();
    await new Promise((resolve) => {
      let last = v.currentTime;
      const done = () => {
        clearInterval(timer);
        window.removeEventListener("keydown", onKey, true);
        v.removeEventListener("ended", done);
        resolve();
      };
      const onKey = (e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          done();
        }
      };
      const timer = setInterval(() => {
        const t = v.currentTime;
        const total = Number.isFinite(v.duration) ? `${secs(v.duration)} s` : "?";
        note(`Recording the video as it plays — ${secs(t)} of ${total} · Esc stops early`, "", [], [v.poster], id);
        const elapsed = (performance.now() - started) / 1000;
        // Past its end, gone back to its start (the site loops it), or long enough.
        if (failed || t + 0.05 < last || (Number.isFinite(v.duration) && t >= v.duration - 0.06) || elapsed > MAX_RECORD_S) done();
        last = Math.max(last, t);
      }, 250);
      v.addEventListener("ended", done);
      window.addEventListener("keydown", onKey, true);
    });
    rec.stop();
    await stopped;
    v.loop = was.loop;
    if (failed) throw new Error(`Recording failed: ${failed.message || failed}`);
    const blob = new Blob(chunks, { type: "video/webm" });
    if (blob.size < 1024) throw new Error("Nothing was recorded — is the video playing?");
    return blob;
  }

  // Hand a file to background.js in pieces (messages can't carry a Blob
  // in Chrome, nor anything very big), which sends it to the app.
  async function uploadBlob(blob, d) {
    const port = api.runtime.connect({ name: "osn-upload" });
    const result = new Promise((resolve) => {
      port.onMessage.addListener((msg) => msg && msg.done && resolve(msg.done));
      port.onDisconnect.addListener(() => resolve(null)); // the background stopped
    });
    port.postMessage({ start: d, type: blob.type, size: blob.size });
    for (let at = 0; at < blob.size; at += CHUNK) {
      const url = await blobToDataUrl(blob.slice(at, at + CHUNK));
      port.postMessage({ chunk: url.slice(url.indexOf(",") + 1) });
    }
    port.postMessage({ end: true });
    const r = await result;
    port.disconnect();
    return r;
  }

  // ---- What else can be done with one ----------------------------------

  // The frame a video shows now, as PNG; throws for a video from another
  // site that won't be read (then the screen is grabbed instead).
  function frameDataUrl(v) {
    if (!v.videoWidth) throw new Error("no frame yet");
    const c = document.createElement("canvas");
    c.width = v.videoWidth;
    c.height = v.videoHeight;
    c.getContext("2d").drawImage(v, 0, 0);
    return c.toDataURL("image/png");
  }

  // `m` described for sending, once: kept for trying again, when the page
  // may have dropped it, and with it who posted it. For "frame" (`mode`),
  // a video is the frame it shows now, not the one it shows by then.
  async function described(m, mode) {
    if (mode !== "frame" || m.kind !== "video") return (m.kept = m.kept || (await describe(m)));
    if (!m.frame) {
      const v = m.el;
      const t = Math.floor(v.currentTime || 0);
      let shown = "";
      try {
        shown = frameDataUrl(v);
      } catch {
        /* a grab of the screen, then */
      }
      const d = await describe(m, true);
      d.kind = "image";
      d.urls = [];
      d.name = `${d.author || "video"}-frame-${Math.floor(t / 60)}m${String(t % 60).padStart(2, "0")}s`;
      if (shown) d.dataUrl = shown;
      else d.frame = true;
      m.frame = d;
    }
    return m.frame;
  }

  // `go(more)` sends `m` (`more`: another try follows if it fails): tried
  // again while that may help, card `id` saying so.
  function tries(go, m, id) {
    return S.keepTrying(go, { again: (why, n, of) => note(`${why} — trying again (${n} of ${of})…`, "", [], [picOf(m)], id) });
  }

  // `d` with where `m` is in the window now: for one taken off the screen,
  // which may have scrolled since it was described (or be gone).
  function placed(m, d) {
    const r = m.el.getBoundingClientRect();
    return { ...d, rect: { x: r.left, y: r.top, w: r.width, h: r.height }, vw: window.innerWidth };
  }

  // Open the app's find with pictures like this one.
  async function lookFor(m) {
    if (m.kind === "video" && !m.el.poster) {
      try {
        const dataUrl = frameDataUrl(m.el);
        const d = { ...(await describe(m, true, false)), dataUrl };
        return api.runtime.sendMessage({ type: "osn-look", desc: d });
      } catch {
        return { ok: false, error: "Can't read a picture from this video — send a frame, then look from the app" };
      }
    }
    return api.runtime.sendMessage({ type: "osn-look", desc: await describe(m, true, false) });
  }

  // Look the picture up on Google Lens first; it is sent once the artist
  // is picked there.
  async function findArtist(m) {
    if (m.kind === "video") return { ok: false, error: "Find the artist works on pictures — send a frame of the video, then use Find artist in the app" };
    return api.runtime.sendMessage({ type: "osn-lens-browser", desc: await describe(m) });
  }

  // ---- Already on a slide? --------------------------------------------

  function keyOf(m) {
    if (m.kind === "image") return m.el.currentSrc || m.el.src;
    if (m.kind === "background") return m.url;
    if (m.kind === "video") return m.el.currentSrc || m.el.src || m.el.poster || "";
    return "";
  }

  // What a picture is known by → Promise of the slides with it (null:
  // unknown); the list's `untagged`: how many copies have no artist's tag,
  // `tags`: those of the rest (as `osn-check` answers). Kept a minute: the
  // slides and their tags change.
  const checked = new Map();
  const CHECK_KEEP_MS = 60000;
  function keepCheck(key, found) {
    checked.set(key, found);
    setTimeout(() => checked.get(key) === found && checked.delete(key), CHECK_KEEP_MS);
  }
  const slidesIn = (r) => Object.assign([...r.found], { untagged: r.untagged || 0, tags: r.tags || [] });
  function checkMedia(m) {
    const key = keyOf(m);
    if (!key || (m.kind === "video" && !m.el.poster)) return Promise.resolve(null);
    if (!checked.has(key)) {
      keepCheck(
        key,
        (async () => {
          const r = await api.runtime.sendMessage({ type: "osn-check", desc: await describe(m, true, false) }).catch(() => null);
          if (!r || !r.ok) {
            checked.delete(key);
            return null;
          }
          return slidesIn(r);
        })(),
      );
    }
    return checked.get(key);
  }

  function foundText(found) {
    if (!found) return "";
    if (!found.length) return " · not on your slides";
    const f = found[0];
    return ` · on slide ${f.index + 1}${f.name ? ` · ${f.name}` : ""}${found.length > 1 ? ` (+${found.length - 1})` : ""}`;
  }

  // ---- A whole post ---------------------------------------------------

  function postAround(el) {
    const host = location.hostname.replace(/^(www|mobile|m)\./, "");
    if (host === "x.com" || host === "twitter.com") return el.closest("article");
    if (host === "instagram.com") return el.closest('article, div[role="dialog"], main');
    if (host === "bsky.app") return el.closest('[data-testid^="feedItem-by-"], [data-testid^="postThreadItem-by-"]');
    return el.closest('article, [role="article"]');
  }

  // Every picture, GIF and video in the post around `el`, each described
  // as it is found (Instagram drops a carousel's pictures from the page as
  // it moves on, so it is stepped through).
  async function mediaInPost(el) {
    const box = postAround(el);
    if (!box) return [];
    const found = [];
    const seen = new Set();
    const take = async () => {
      for (const inner of box.querySelectorAll("img, video")) {
        const r = inner.getBoundingClientRect();
        if (r.width < 100 || r.height < 100) continue;
        const m = asMedia(inner);
        const key = m && keyOf(m);
        if (!m || !key || seen.has(key)) continue;
        seen.add(key);
        m.desc = await describe(m);
        found.push(m);
      }
    };
    await take();
    const next = () => box.querySelector('button[aria-label="Next"]');
    for (let i = 0; i < 20 && next(); i++) {
      next().click();
      await new Promise((r) => setTimeout(r, 450));
      await take();
    }
    return found;
  }

  // ---- Sending --------------------------------------------------------

  // Send one picture, GIF or video; `record` records a video as it plays
  // whatever it is. `links`: posts asked for already in this lot (one
  // download brings all of a post's videos). `tagged`: with who posted it
  // as a tag (the app spells it as the artist's tag it has); `m.tags`: with
  // these instead (its copy's: `withTags`). `slot`: to that number key's
  // slide. `{ ok, message }` or `{ ok: false, error }`.
  async function sendOne(m, record = false, links = new Set(), tagged = false, id = "", slot = 0) {
    let d = { ...(await described(m, "send")), sendId: m.sendId };
    if (slot) d.slot = slot;
    let after = "";
    let actions = [];
    let artistless = false;
    if (m.tags) d = { ...d, tags: [...(d.tags || []), ...m.tags] };
    else if (tagged) {
      const t = await taggedBy(m, d);
      d = t.desc;
      after = t.note;
      actions = t.actions;
      artistless = !(d.author && (d.tags || []).includes(d.author));
    } else artistless = await noArtist(d);
    let r;
    if (m.kind === "video" && (record || d.stream)) r = await sendStream(m, d, record, links, id);
    else r = await tries((more) => (m.blob ? uploadBlob(m.blob, { ...d, more }) : api.runtime.sendMessage({ type: "osn-send", desc: { ...placed(m, d), more } })), m, id);
    if (r && r.ok && (after || actions.length)) r = { ...r, message: `${r.message}${after}`, actions };
    return withBox(r, d, artistless);
  }

  // No one to say who made `d`: no poster found, or one that reposts
  // others' art (the app keeps those).
  async function noArtist(d) {
    if (!d.author) return true;
    const a = await artistsOf([d.author]);
    const info = a && a[d.author.toLowerCase()];
    return !!(info && info.never);
  }

  // A send's answer `r`, with what the note's artist box needs to tag it
  // (`box`) when it went with no artist (`artistless`): the number the
  // app answered with, and where it came from.
  function withBox(r, d, artistless) {
    if (!r || !r.ok || !artistless || !Number.isInteger(r.sent)) return r;
    // Its web address only (a `data:` one can be huge): the number finds it.
    const media = (d.urls || []).find((u) => /^https?:/i.test(u)) || "";
    return { ...r, box: { sent: r.sent, page: d.page || "", post: d.post || "", media } };
  }

  // The box on a send's note that tags what went with no artist
  // (`boxes`: `withBox`'s) with the name typed in it.
  function tagBox(boxes) {
    const many = boxes.length > 1;
    return {
      label: "Tag",
      input: { placeholder: many ? `Who made these ${boxes.length}? @handle` : "Who made it? @handle", field: "author", busy: "Tagging" },
      msg: { type: "osn-tag-typed", items: boxes },
    };
  }

  // What "Send, tagged" puts on `m` (described as `d`): who posted it —
  // unless the account reposts others' art (`never`, as the app keeps
  // it): then whoever the post's text credits, else nothing, with Lens
  // offered once it is sent. `{ desc, note, actions }`.
  async function taggedBy(m, d) {
    if (!d.author) return { desc: d, note: " — no poster found on the page to tag it with", actions: [] };
    const r = await api.runtime.sendMessage({ type: "osn-artists", names: [d.author] }).catch(() => null);
    const info = r && r.ok ? r.artists[d.author.toLowerCase()] : null;
    if (info && info.never) {
      const credit = S.creditIn(postText(m.el), d.author);
      if (credit) {
        const desc = { ...d, author: credit, tags: [...(d.tags || []), credit] };
        return { desc, note: ` (@${d.author} reposts others' art; the post credits @${credit})`, actions: [{ label: `@${credit} isn't the artist`, msg: { type: "osn-never", author: credit, undo: true } }] };
      }
      const lens = m.kind === "video" ? [] : [{ label: "Find the artist (Lens)", msg: { type: "osn-lens-browser", desc: d, sent: true } }];
      return { desc: d, note: ` — untagged: @${d.author} reposts others' art and the post credits no one`, actions: lens };
    }
    return { desc: { ...d, tags: [...(d.tags || []), d.author] }, note: "", actions: [{ label: `@${d.author} isn't the artist`, msg: { type: "osn-never", author: d.author, undo: true } }] };
  }

  // A post's own words (its caption, the tweet's text), where credits go.
  function postText(el) {
    const host = location.hostname.replace(/^(www|mobile|m)\./, "");
    const take = (node, max = 1500) => (node ? String(node.innerText || node.textContent || "").slice(0, max) : "");
    try {
      if (host === "x.com" || host === "twitter.com") {
        const a = el.closest("article");
        return take(a && a.querySelector('[data-testid="tweetText"]'));
      }
      if (host === "instagram.com") {
        const box = el.closest('article, div[role="dialog"]');
        // The caption is the post's heading; the rest is comments.
        return take(box && box.querySelector("h1")) || take(box, 600);
      }
      if (host === "bsky.app") {
        const item = el.closest('[data-testid^="feedItem-by-"], [data-testid^="postThreadItem-by-"]');
        return take(item && item.querySelector('[data-testid="postText"]')) || take(item, 600);
      }
      return take(postAround(el), 1000);
    } catch {
      return "";
    }
  }

  async function sendStream(m, d, record, links, id = "") {
    // Recorded already, but not sent: that is what is tried again.
    const link = m.recorded ? "" : d.post || (S.isFeedUrl(d.page) ? "" : d.page);
    if (!record && link && links.has(link)) return { ok: true, message: "Coming with the post's download" };
    if (!record && link) {
      links.add(link);
      // The app downloads it whole from its post, if it has yt-dlp.
      const r = await tries((more) => api.runtime.sendMessage({ type: "osn-link", desc: { ...d, more }, link }), m, id);
      if (r.ok || !r.fallback) return r;
    }
    return recordAndSend(m, d, id);
  }

  // Record `m` as it plays (once: trying again sends that recording) and
  // send it.
  async function recordAndSend(m, d, id) {
    try {
      if (!m.recorded) {
        note("Recording the video as it plays…", "", [], [picOf(m)], id);
        m.recorded = await recordVideo(m.el, id);
      }
      note("Sending the recording…", "", [], [picOf(m)], id);
      return await tries((more) => uploadBlob(m.recorded, { ...d, name: `${d.author || "video"}-recording`, more }), m, id);
    } catch (e) {
      return { ok: false, error: e.message || String(e) };
    }
  }

  // ---- Sends handed to the background ------------------------------------
  // A send of these kinds is handed to background.js as soon as it is asked
  // for (`osn-job`): the sending is done there, so it goes on if this page
  // goes away (its tab closed, another page opened), and what came of it
  // then shows in the tab you are in. While this page is here it asks what
  // it must (copies already on a slide), says which go, shows how it goes,
  // and does what only a page can (record a video, send a file it holds).
  const JOB_MODES = new Set(["send", "tagged", "frame"]);

  // Hand over `start` (`{ mode, slot, ask, title, items }`), card `id`
  // showing how it goes. `go(list, work)` says which go and waits for what
  // came of each (null if the background stopped); `work(msg)` answers
  // what it asks of this page. `drop()` lets go of it, called off if it
  // wasn't said which go.
  function handOver(id, start) {
    const port = api.runtime.connect({ name: "osn-job" });
    let work = async () => null;
    let end = () => {};
    const ended = new Promise((r) => (end = r));
    let open = true;
    let said = false;
    const post = (msg) => {
      if (!open) return;
      try {
        port.postMessage(msg);
      } catch {
        open = false;
      }
    };
    port.onMessage.addListener(async (msg) => {
      if (msg.note) note(msg.note, "", [], msg.pics || [], id);
      else if (msg.end) end(msg.end);
      else if (msg.ask) post({ answer: msg.ask, r: await work(msg).catch(() => null) });
    });
    port.onDisconnect.addListener(() => {
      open = false;
      end(null);
    });
    post({ start });
    return {
      go(list, doer) {
        work = doer;
        said = true;
        post({ go: list });
        return ended;
      },
      drop() {
        if (!said) post({ cancel: true });
        if (open) port.disconnect();
        open = false;
      },
    };
  }

  // `m` as it is handed over: described, with what it goes with. `page`:
  // only this page can send it (a file it holds, `blob`, or a recording);
  // `link`: a streamed video's post, which the app downloads (else it is
  // recorded here); `credit`: whom the post's words credit, for "Send,
  // tagged" when the poster reposts others' art; `fixed`: its tags are
  // given (its copy's).
  async function handed(m, mode, slot) {
    const d = { ...(await described(m, mode)), sendId: m.sendId };
    if (slot) d.slot = slot;
    if (m.tags) d.tags = [...(d.tags || []), ...m.tags];
    const stream = mode !== "frame" && m.kind === "video" && d.stream && !m.blob;
    const link = stream && !m.recorded ? d.post || (S.isFeedUrl(d.page) ? "" : d.page) : "";
    return {
      desc: d,
      pic: picOf(m),
      fixed: !!m.tags,
      link,
      blob: !!m.blob,
      page: !!m.blob || !!m.recorded || (stream && !link),
      credit: mode === "tagged" && d.author ? S.creditIn(postText(m.el), d.author) : "",
    };
  }

  // What a handed-over one goes with, once it is to go: tags (`taggedBy`),
  // and what its note adds.
  async function readied(x, mode) {
    let d = x.w.desc;
    let after = "";
    let actions = [];
    let artistless = false;
    if (x.w.fixed) {
      /* its copy's tags */
    } else if (mode === "tagged") {
      const t = await taggedBy(x.m, d);
      d = t.desc;
      after = t.note;
      actions = t.actions;
      artistless = !(d.author && (d.tags || []).includes(d.author));
    } else artistless = await noArtist(d);
    return { ...x, desc: d, after, actions, artistless };
  }

  // What the background asks of this page about `ready[k]`: where it is
  // now (`rect`), or to send it from here (`work`: a file it holds, or a
  // video to record, `record`, when the app can't download it).
  async function pageWork(ready, msg, id) {
    if (msg.rect !== undefined) {
      const x = ready[msg.rect];
      return x && x.m.el.isConnected ? placed(x.m, {}) : null;
    }
    const x = ready[msg.work];
    if (!x) return null;
    if (x.m.blob && !msg.record) return tries((more) => uploadBlob(x.m.blob, { ...x.desc, more }), x.m, id);
    return recordAndSend(x.m, x.desc, id);
  }

  // ---- The picker -----------------------------------------------------

  let picker = null;

  function label(m) {
    const r = m.el.getBoundingClientRect();
    const size = `${Math.round(r.width)}×${Math.round(r.height)}`;
    const src = m.kind === "image" ? m.el.currentSrc || m.el.src : m.kind === "background" ? m.url : "";
    const what = m.kind === "video" ? "Video" : /\.gif(\?|$)/i.test(src) ? "GIF" : "Picture";
    return `${what} ${size}`;
  }

  // ---- How many of an artist's pictures the app has ---------------------

  // What the app knows of `names` (`{ folded name: info }`), or null when
  // it can't say (not running, not connected: never asks here).
  async function artistsOf(names) {
    const r = await api.runtime.sendMessage({ type: "osn-artists", names, quiet: true }).catch(() => null);
    return r && r.ok ? r.artists : null;
  }

  // An artist as the picker, the grid and the post chip show them.
  function artistText(info, name) {
    if (!info) return "";
    if (info.never) return `@${name} reposts others' art`;
    if (!info.objects) return `@${name} · new`;
    return `@${info.tag || name} · ${info.objects}${info.unread ? "+" : ""} on your slides`;
  }

  // Ask the app whether the picture under the picker is on a slide, and
  // how many of its poster's it has, once the pointer rests on it.
  function pickerCheck(m) {
    if (picker.found.has(m.el) && picker.who.has(m.el)) return;
    clearTimeout(picker.checkTimer);
    picker.checkTimer = setTimeout(() => {
      const redraw = () => {
        if (picker && picker.list[picker.index] && picker.list[picker.index].el === m.el) drawPicker();
      };
      if (!picker.found.has(m.el)) {
        checkMedia(m).then((found) => {
          if (!picker || found === null) return;
          picker.found.set(m.el, foundText(found));
          redraw();
        });
      }
      if (!picker.who.has(m.el)) {
        picker.who.set(m.el, "");
        describe(m, true)
          .then(async (d) => {
            if (!d.author) return;
            const a = await artistsOf([d.author]);
            if (!picker || !a) return;
            picker.who.set(m.el, artistText(a[d.author.toLowerCase()], d.author));
            redraw();
          })
          .catch(() => {});
      }
    }, 250);
  }

  function place(div, r) {
    div.style.left = `${r.left}px`;
    div.style.top = `${r.top}px`;
    div.style.width = `${r.width}px`;
    div.style.height = `${r.height}px`;
  }

  function drawPicker() {
    if (!picker) return;
    picker.frame = 0;
    const list = mediaAt(picker.x, picker.y, 16);
    const keep = picker.list[picker.index];
    picker.list = list;
    const at = keep ? list.findIndex((m) => m.el === keep.el) : -1;
    picker.index = at >= 0 ? at : 0;
    const m = list[picker.index];
    if (!m) {
      picker.box.hidden = true;
      picker.tag.hidden = true;
      return;
    }
    const r = m.el.getBoundingClientRect();
    place(picker.box, r);
    picker.box.hidden = false;
    const more = list.length > 1 ? ` · ${picker.index + 1} of ${list.length} — wheel for the others` : "";
    const who = picker.who.get(m.el);
    picker.tag.textContent = label(m) + (picker.found.get(m.el) || "") + (who ? ` · ${who}` : "") + (picker.tagged ? " · sent tagged" : "") + more;
    pickerCheck(m);
    picker.tag.style.left = `${Math.max(4, r.left)}px`;
    picker.tag.style.top = `${r.top > 28 ? r.top - 26 : r.bottom + 4}px`;
    picker.tag.hidden = false;
  }

  function redrawMarks() {
    for (const mark of picker.marks) {
      place(mark.div, mark.m.el.getBoundingClientRect());
    }
  }

  const swallow = (e) => {
    e.preventDefault();
    e.stopPropagation();
    e.stopImmediatePropagation();
  };

  function onMove(e) {
    picker.x = e.clientX;
    picker.y = e.clientY;
    if (!picker.frame) picker.frame = requestAnimationFrame(drawPicker);
  }

  function onWheel(e) {
    if (!picker.list.length || picker.list.length < 2) return;
    swallow(e);
    picker.index = (picker.index + (e.deltaY > 0 ? 1 : -1) + picker.list.length) % picker.list.length;
    // Drawn again from what is under the pointer now, keeping this one.
    drawPicker();
  }

  function onScroll() {
    if (!picker) return;
    if (!picker.frame) picker.frame = requestAnimationFrame(drawPicker);
    redrawMarks();
  }

  function onClick(e) {
    swallow(e);
    const m = picker.list[picker.index];
    if (!m) return;
    if (e.shiftKey) {
      const at = picker.marks.findIndex((k) => k.m.el === m.el);
      if (at >= 0) {
        picker.marks[at].div.remove();
        picker.marks.splice(at, 1);
      } else {
        const div = document.createElement("div");
        div.className = "picked";
        picker.root.appendChild(div);
        place(div, m.el.getBoundingClientRect());
        picker.marks.push({ m, div });
      }
      pickerHelp();
      return;
    }
    const all = picker.marks.map((k) => k.m);
    if (!all.some((k) => k.el === m.el)) all.push(m);
    const send = picker.tagged ? "tagged" : "send";
    stopPicker();
    sendAll(all, e.altKey ? "record" : e.ctrlKey ? "frame" : send);
  }

  function onKey(e) {
    if (e.key === "Escape") {
      swallow(e);
      stopPicker();
    } else if (e.key === "Enter" && picker.marks.length) {
      swallow(e);
      const all = picker.marks.map((k) => k.m);
      const send = picker.tagged ? "tagged" : "send";
      stopPicker();
      sendAll(all, send);
    } else if (e.code === "KeyT" && e.altKey && !e.ctrlKey && !e.shiftKey && !e.metaKey) {
      // Alt+T (a plain T is other extensions' — Vimium's).
      swallow(e);
      picker.tagged = !picker.tagged;
      pickerHelp();
      drawPicker();
    }
  }

  function pickerHelp() {
    const tag = picker.tagged ? " · TAGGING with who posted it — Alt+T stops" : " · Alt+T: tag with who posted it";
    picker.help.textContent = (picker.marks.length ? `${picker.marks.length} picked — Enter sends them · Shift+click picks more · Esc stops` : HELP) + tag;
  }

  const HELP = "Click a picture, GIF or video to send it · wheel: the one beneath · Shift+click: pick several, Enter sends · Ctrl+click: a video's frame · Alt+click: record a video · Esc: stop";
  const BLOCK = ["mousedown", "mouseup", "pointerdown", "pointerup", "dblclick", "contextmenu", "auxclick"];

  function startPicker() {
    if (picker) return stopPicker();
    const host = document.createElement("osn-picker");
    host.style.cssText = "all: initial; position: fixed; inset: 0; z-index: 2147483647; pointer-events: none;";
    const root = host.attachShadow({ mode: "closed" });
    root.innerHTML =
      "<style>" +
      ".box{position:fixed;border:2px solid #fff;outline:1px solid #000;border-radius:3px;box-shadow:0 0 0 100vmax rgba(0,0,0,.28);pointer-events:none}" +
      ".picked{position:fixed;border:2px dashed #fff;outline:1px solid #000;border-radius:3px;pointer-events:none}" +
      ".tag,.help{position:fixed;font:12px/1.4 system-ui,sans-serif;color:#f4f4f5;background:#18181b;border:1px solid #3f3f46;border-radius:6px;padding:3px 8px;white-space:nowrap;pointer-events:none}" +
      ".help{left:50%;top:12px;transform:translateX(-50%);padding:6px 10px}" +
      '</style><div class="box" hidden></div><div class="tag" hidden></div><div class="help"></div>';
    (document.body || document.documentElement).appendChild(host);
    picker = { host, root, box: root.querySelector(".box"), tag: root.querySelector(".tag"), help: root.querySelector(".help"), list: [], index: 0, x: -1, y: -1, frame: 0, marks: [], found: new Map(), who: new Map(), tagged: false, checkTimer: 0 };
    pickerHelp();
    window.addEventListener("mousemove", onMove, true);
    window.addEventListener("wheel", onWheel, { capture: true, passive: false });
    window.addEventListener("click", onClick, true);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("scroll", onScroll, true);
    for (const t of BLOCK) window.addEventListener(t, swallow, true);
  }

  function stopPicker() {
    if (!picker) return;
    window.removeEventListener("mousemove", onMove, true);
    window.removeEventListener("wheel", onWheel, { capture: true, passive: false });
    window.removeEventListener("click", onClick, true);
    window.removeEventListener("keydown", onKey, true);
    window.removeEventListener("scroll", onScroll, true);
    for (const t of BLOCK) window.removeEventListener(t, swallow, true);
    if (picker.frame) cancelAnimationFrame(picker.frame);
    clearTimeout(picker.checkTimer);
    picker.host.remove();
    picker = null;
  }

  // Send each of `list`: `mode` is "send", "tagged" (with who posted it
  // as a tag), "record" (a video as it plays), "frame" (a video's frame
  // now), "look" (look for it in the app) or "artist" (find the artist on
  // Lens, then send). `id`: the card it shows on, from the start ("Sending
  // to On-Screen Notes…") to what came of it. `slot`: to that number key's
  // slide, not the one under "Send to".
  function sendAll(list, mode = "send", force = false, id = opId(), slot = 0) {
    // Its card stays until it is told what came of it: always tell it.
    return sendThem(list, mode, force, id, slot).catch((e) => {
      const retry = { label: "Retry", run: () => sendAll(list, mode, force, opId(), slot) };
      note(String(e?.message || e), "error", [retry], list.map(picOf), id);
    });
  }

  async function sendThem(list, mode, force, id, slot) {
    if (!list.length) return;
    if (!api.runtime?.id) {
      note("The extension was updated — reload this page to send from it", "error", [], [], id);
      return;
    }
    const many = list.length > 1;
    const doing = slot && slots[slot] ? `Sending to ${S.slideTitle(slots[slot])}…` : UNDER_WAY[mode] || "Working on it…";
    note(many ? `Sending ${list.length} to On-Screen Notes…` : doing, "", [], list.map(picOf), id);
    const asking = (mode === "send" || mode === "tagged") && !force && dupMode !== "send";
    // Handed over before anything is asked: from here it goes on if the
    // page goes away.
    let job = null;
    const items = new Map(); // `list`'s → { it, m, w } (`w`: as handed over)
    if (JOB_MODES.has(mode)) {
      // Who posted them, asked together rather than one after the other.
      if (many) for (const it of list) if (!it.desc && !it.kept) whoIs(it.el).catch(() => {});
      for (const it of list) {
        // Its own for this send (`it` may be sent again another time),
        // known to the app by `sendId`, however often it is tried.
        const m = { ...it, sendId: it.sendId || opId() };
        items.set(it, { it, m, w: await handed(m, mode, slot) });
      }
      job = handOver(id, { mode, slot, ask: asking, title: document.title, items: [...items.values()].map((x) => x.w) });
    }
    try {
      await sendRest(list, mode, force, id, slot, asking, job, items);
    } finally {
      if (job) job.drop();
    }
  }

  async function sendRest(list, mode, force, id, slot, asking, job, items) {
    if (mode !== "look") {
      // Asked meanwhile, so neither waits for the other.
      if (asking) list.forEach(onSlides);
      if (!(await slideTakes(slot, list.map(picOf), id, (cid) => sendAll(list, mode, force, cid, slot)))) return;
    }
    // The picker's frame must be gone from the screen before a screen
    // grab could be taken.
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    let skipped = [];
    if (asking) {
      const kept = await leaveCopiesOut(list, mode, id, slot);
      if (!kept) return;
      skipped = list.filter((m) => !kept.includes(m));
      list = kept;
    }
    let sent = 0;
    let last = null;
    const boxes = [];
    const links = new Set();
    // What didn't go, to try again, and why.
    const failed = [];
    const whys = new Set();
    // What went, but maybe not in full, and why.
    const small = [];
    const doubts = new Set();
    const one = (m) => {
      if (mode === "look") return lookFor(m);
      if (mode === "artist") return findArtist(m);
      return sendOne(m, mode === "record" && m.kind === "video", links, mode === "tagged", id, slot);
    };
    const count = (it, m, r) => {
      last = r;
      if (r && r.ok) {
        sent++;
        if (r.box) boxes.push(r.box);
        if (r.doubt) {
          // Sent again as the page has it by then, as a picture of its own.
          small.push({ ...it, sendId: "", kept: null });
          doubts.add(r.doubt);
        }
        // On a slide now: asked again next time.
        checked.delete(keyOf(m));
      } else {
        failed.push(m);
        whys.add((r && r.error) || "Couldn't send it");
      }
    };
    // None left to go: dropping the job calls it off.
    if (job && list.length) {
      // Which go and how; the background sends them, telling this card.
      const ready = [];
      for (const it of list) ready.push(await readied(items.get(it), mode));
      const wires = ready.map((x, k) => {
        const w = { ...x.w, k, desc: x.desc, artistless: x.artistless };
        if (w.link && links.has(w.link)) w.same = true;
        else if (w.link) links.add(w.link);
        return w;
      });
      const stopped = { ok: false, error: "The browser stopped the extension while it was sending" };
      const results = (await job.go(wires, (msg) => pageWork(ready, msg, id))) || wires.map(() => stopped);
      ready.forEach((x, k) => {
        let r = results[k] || stopped;
        if (r.ok && (x.after || x.actions.length)) r = { ...r, message: `${r.message}${x.after}`, actions: x.actions };
        count(x.it, x.m, withBox(r, x.desc, x.artistless));
      });
    } else if (!job) {
      for (const [i, it] of list.entries()) {
        const m = { ...it, sendId: it.sendId || opId() };
        if (list.length > 1) note(`Sending ${i + 1} of ${list.length}…`, "", [], [picOf(m)], id);
        count(it, m, await one(m).catch((e) => ({ ok: false, error: String(e?.message || e) })));
      }
    }
    const retry = failed.length ? [{ label: failed.length > 1 ? `Retry those ${failed.length}` : "Retry", run: () => sendAll(failed, mode, true, opId(), slot) }] : [];
    const why = [...whys].join(" · ");
    if (small.length) retry.push({ label: small.length > 1 ? `Send those ${small.length} again` : "Send it again", run: () => sendAll(small, mode, true, opId(), slot) });
    const out = skipped.length ? await leftOut(skipped, mode, id, slot) : { tagged: "", again: [] };
    const left = skipped.length ? ` · left out ${skipped.length} already on your slides${out.tagged}` : "";
    // Sent with no artist: a box to type who made them.
    const box = boxes.length ? [tagBox(boxes)] : [];
    if (list.length === 1 && last && last.ok) {
      const none = box.length ? " — no artist found" : "";
      const doubt = last.doubt ? ` — ${last.doubt}` : "";
      note(`${last.message}${none}${doubt}${left}`, doubt ? "warn" : "ok", [...retry, ...box, ...(last.actions || []), ...out.again], [picOf(list[0])], id);
    } else if (list.length === 1) {
      note(`${why}${left}`, "error", [...retry, ...out.again], [picOf(list[0])], id);
    } else if (list.length > 1) {
      const none = box.length ? ` · ${boxes.length} with no artist found` : "";
      const not = failed.length ? ` — ${failed.length} not sent: ${why}` : "";
      const doubt = small.length ? ` — ${small.length} maybe not in full: ${[...doubts].slice(0, 2).join(" · ")}${doubts.size > 2 ? " · …" : ""}` : "";
      const odd = [...failed, ...small];
      note(`Sent ${sent} of ${list.length} to On-Screen Notes${not}${doubt}${none}${left}`, failed.length ? "error" : small.length ? "warn" : "ok", [...retry, ...box, ...out.again], (odd.length ? odd : list).map(picOf), id);
    }
    else if (!list.length) note(`Not sent: all ${skipped.length} are on your slides already${out.tagged}`, out.tagged ? "ok" : "warn", out.again, skipped.map(picOf), id);
  }

  // ---- The slide a send is for ------------------------------------------

  // The number keys' slides: `{ 1: { index, name }, … }`.
  let slots = {};
  // A send that waits for its number key to be given a slide, on the card
  // that asks which: `{ id, slot, send }`.
  let waiting = null;
  api.storage.local.get({ slots: {} }).then((s) => (slots = s.slots || {}), () => {});
  api.storage.onChanged.addListener((changes, area) => {
    if (area !== "local" || !changes.slots) return;
    slots = changes.slots.newValue || {};
    const w = waiting;
    // Given one on that card, not some other way later on.
    if (!w || !slots[w.slot] || slots[w.slot].by !== w.id) return;
    waiting = null;
    w.send(opId());
  });

  // Whether the slide a send is for takes it: asked first, so nothing is
  // fetched, or recorded for minutes, for a locked one. If not, card `id`
  // says why; `send(id)` starts the send again, once its number key has a
  // slide or on "Retry".
  async function slideTakes(slot, pics, id, send) {
    const r = await api.runtime.sendMessage({ type: "osn-target", slot }).catch(() => null);
    if (!r || r.ok) return true;
    if (slot && (r.unset || r.gone)) {
      waiting = { id, slot, send };
      const was = r.gone && slots[slot] ? `${S.slideTitle(slots[slot])} isn't there any more — which` : "Which";
      askSlide(slot, `${was} slide is number key ${slot} for? This goes there, and the key remembers it`, pics, id);
      return false;
    }
    const other = slot
      ? { label: `Another slide for key ${slot}`, msg: { type: "osn-ask-slot", slot } }
      : { label: "Send to the open slide from now on", msg: { type: "osn-send-to-open" } };
    const actions = [{ label: "Retry", run: () => send(opId()) }];
    if (slot || r.gone) actions.push(other);
    note(r.error, "error", actions, pics, id);
    return false;
  }

  // A card that asks which slide number key `slot` is for.
  function askSlide(slot, text, pics = [], id = opId()) {
    const input = { list: "slide", placeholder: "Slide number or name", pickFirst: true, focus: true };
    note(text, "ok", [{ label: "Set", input, msg: { type: "osn-set-slot", slot, by: id } }], pics, id);
  }

  // What a send's card says from the start, by `sendAll`'s mode.
  const UNDER_WAY = {
    send: "Sending to On-Screen Notes…",
    tagged: "Sending, tagged with who posted it…",
    record: "Getting the video…",
    frame: "Sending the video's frame…",
    look: "Looking for it in your slides…",
    artist: "Opening Google Lens…",
  };

  // Pictures left out as on a slide already: what the note adds of them
  // (`tagged`), and its buttons — send them anyway (or tagged as their
  // copies are, where this send would tag them otherwise), and tag their
  // copies with no artist's tag with who posted each (done at once for
  // "Send, tagged", but not where another copy names someone else).
  async function leftOut(skipped, mode, id, slot) {
    const again = [{ label: "Send those anyway", run: () => sendAll(skipped, mode, true, opId(), slot) }];
    const found = await Promise.all(skipped.map(onSlides));
    const old = await Promise.all(
      skipped.map(async (m, i) => {
        if (!found[i] || !found[i].tags.length) return null;
        const t = mode === "tagged" ? await taggedOrNull(m) : null;
        return (await otherTags(found[i], t ? t.desc.author : ""))[0] || null;
      }),
    );
    if (old.some(Boolean)) {
      const as = old.map((tags) => tags && S.tagWords(tags));
      const alike = as.every((a) => a && a === as[0]);
      const list = skipped.map((m, i) => (old[i] ? withTags(m, old[i]) : m));
      again.unshift({ label: alike ? `Send those as ${as[0]}` : "Send those, tagged as there", run: () => sendAll(list, old.every(Boolean) ? "send" : mode, true, opId(), slot) });
    }
    const bare = skipped.filter((_, i) => found[i] && found[i].untagged && !(mode === "tagged" && old[i]));
    let tagged = "";
    if (bare.length && mode === "tagged") {
      note(`Tagging the ${bare.length} already on your slides…`, "", [], bare.map(picOf), id);
      const n = await tagEach(bare);
      if (n) tagged = ` (tagged ${n} there)`;
    } else if (bare.length) {
      again.push({
        label: bare.length === 1 ? "Tag the untagged one" : `Tag the ${bare.length} untagged`,
        run: async () => {
          const tid = opId();
          note(`Tagging ${bare.length} on your slides with who posted ${bare.length === 1 ? "it" : "them"}…`, "", [], bare.map(picOf), tid);
          const n = await tagEach(bare);
          if (n) note(`Tagged ${n} already on your slides with who posted ${n === 1 ? "it" : "them"}`, "ok", [], bare.map(picOf), tid);
          else note("Nothing tagged: no one to tag them with, or they have an artist's tag already", "error", [], bare.map(picOf), tid);
        },
      });
    }
    return { tagged, again };
  }

  // Tag the copies on the slides of each of `list` that have no artist's
  // tag, as "Send, tagged" would tag it; how many pictures were tagged.
  async function tagEach(list) {
    let n = 0;
    for (const m of list) {
      const t = await taggedOrNull(m);
      if (!t) continue;
      const r = await tagCopiesOf(m, t);
      if (r.ok && r.tagged) n++;
    }
    return n;
  }

  // What "Send, tagged" would tag `m` with, as `taggedBy` says; null when
  // it would tag it with no one. `d`: `m` described, if it is already (a
  // post's pictures were as they were found: some are gone since).
  async function taggedOrNull(m, d = m.desc) {
    if (!d) d = await describe(m, true).catch(() => null);
    const t = d && (await taggedBy(m, d).catch(() => null));
    return t && (t.desc.tags || []).includes(t.desc.author) ? t : null;
  }

  // Tag `m`'s copies on the slides that have no artist's tag with who
  // `t` (`taggedBy`'s answer) says. `{ ok, tagged, tag, message }`.
  async function tagCopiesOf(m, t) {
    const r = await api.runtime.sendMessage({ type: "osn-tag-copies", desc: t.desc }).catch((e) => ({ ok: false, error: String(e?.message || e) }));
    // Asked again next time: its copies have a tag now.
    checked.delete(keyOf(m));
    return r || { ok: false, error: "Couldn't tag it" };
  }

  // ---- Its copies' tags, not the new one ---------------------------------

  // `m` to be sent with `tags`, whoever posted it.
  const withTags = (m, tags) => ({ ...m, tags });

  // How a picture's copies (`found`, as `onSlides` says) are tagged, a list
  // of artists' tags for each way, when none names `author` (who it would
  // be tagged with now; "" for no one), nor a tag linked to it as the same
  // artist. Else none.
  async function otherTags(found, author) {
    if (!found || !found.tags.length) return [];
    if (!author) return found.tags;
    const a = await artistsOf([author]);
    const info = (a && a[author.toLowerCase()]) || {};
    return S.otherTags(found.tags, [author, info.tag, ...(info.aliases || [])]);
  }

  // "@new and #old are the same artist": the app links them (its find and
  // counts take them together from then on), and the picture can go on
  // with the old tag.
  function sameArtistAction(author, tag, sendOld, pics) {
    return {
      label: "Same artist",
      run: async () => {
        const id = opId();
        note(`Linking @${author} to #${tag}…`, "", [], pics, id);
        const r = await api.runtime.sendMessage({ type: "osn-link-artist", author, tag }).catch((e) => ({ ok: false, error: String(e?.message || e) }));
        const ok = !!(r && r.ok);
        note(ok ? r.message : (r && r.error) || "Couldn't link them", ok ? "ok" : "error", [sendOld, ...((ok && r.actions) || [])], pics, id);
      },
    };
  }

  // ---- Already on a slide? (before sending) ------------------------------

  let dupMode = "ask"; // "ask" | "skip" | "send": options' "Already on a slide"
  api.storage.local.get({ dupMode: "ask" }).then((s) => (dupMode = s.dupMode || "ask"), () => {});
  api.storage.onChanged.addListener((changes, area) => {
    if (area === "local" && changes.dupMode) dupMode = changes.dupMode.newValue || "ask";
  });
  // "Press again to send it anyway": the picture asked about, until when.
  let sendAnyway = null;

  // Which slides hold `m`, if the app says within a moment (the first
  // question after it starts reads every picture: then it is sent, and
  // the app's own copy check rings it there).
  function onSlides(m) {
    if (m.kind === "video" && !m.el.poster) return Promise.resolve(null);
    return Promise.race([checkMedia(m).catch(() => null), new Promise((r) => setTimeout(() => r(null), 1500))]);
  }

  // `list` without what is on a slide already, as "Already on a slide"
  // asks; null when nothing is to be sent now (one picture, asked about).
  async function leaveCopiesOut(list, mode, id, slot) {
    const found = await Promise.all(list.map(onSlides));
    const kept = list.filter((_, i) => !(found[i] && found[i].length));
    if (list.length > 1 || kept.length === 1) return kept;
    // One picture, on a slide already.
    const m = list[0];
    // Another number key is another slide to ask about.
    const key = `${keyOf(m)}|${slot}`;
    if (sendAnyway && sendAnyway.key === key && Date.now() < sendAnyway.until) {
      sendAnyway = null;
      return list;
    }
    const where = foundText(found[0]).replace(/^ · /, "");
    const d = await describe(m, true).catch(() => null);
    const pics = [picOf(m)];
    const t = d && (mode === "tagged" || found[0].untagged) ? await taggedOrNull(m, d) : null;
    // Its copies are tagged otherwise than this send would tag it: it can
    // go with their tag, or the two names be linked as one artist.
    const others = t ? await otherTags(found[0], t.desc.author) : [];
    const now = mode === "tagged" && t ? t.desc.author : "";
    const old = (now ? others : found[0].tags).slice(0, 2);
    const actions = old.map((tags) => ({ label: `Send as ${S.tagWords(tags)}`, run: () => sendAll([withTags(m, tags)], "send", true, opId(), slot) }));
    const asNow = old.length && now ? ` as #${now}` : "";
    const same = asNow && old.length === 1 && old[0].length === 1 ? sameArtistAction(now, old[0][0], actions[0], pics) : null;
    actions.push({ label: asNow ? `Send${asNow}` : "Send it anyway", run: () => sendAll([m], mode, true, opId(), slot) });
    if (same) actions.push(same);
    if (d) actions.push({ label: "Show it", msg: { type: "osn-look", desc: d }, answer: true, busy: "Showing it in On-Screen Notes…" });
    // Copies with no artist's tag (and none that names someone else): who
    // posted it can go on them — at once for "Send, tagged", else from a
    // button.
    const bare = t && found[0].untagged && !others.length;
    let done = old.length ? `, tagged ${old.map(S.tagWords).join(" or ")}` : "";
    if (bare && mode === "tagged") {
      note(`Already ${where} — tagging it #${t.desc.author} there…`, "", [], pics, id);
      const r = await tagCopiesOf(m, t);
      if (r.ok && r.tagged) {
        done = ` — tagged it #${r.tag} there`;
        actions.push(...t.actions);
      } else if (!r.ok) done = ` (${r.error})`;
    } else if (bare) {
      actions.unshift(tagItAction(m, t, pics));
    }
    const kind = done.startsWith(" — tagged") ? "ok" : "warn";
    if (dupMode === "ask") {
      sendAnyway = { key, until: Date.now() + 3000 };
      note(`Already ${where}${done} — press again to send it ${asNow ? asNow.trim() : "anyway"}`, kind, actions, pics, id);
    } else {
      note(`Not sent: it's ${where}${done}`, kind, actions, pics, id);
    }
    return null;
  }

  // "Tag it #x": tag `m`'s copies on the slides that have no artist's tag
  // with who `t` (`taggedBy`'s answer) says.
  function tagItAction(m, t, pics) {
    return {
      label: `Tag it #${t.desc.author}`,
      run: async () => {
        const tid = opId();
        note(`Tagging it #${t.desc.author} on your slides…`, "", [], pics, tid);
        const r = await tagCopiesOf(m, t);
        note(r.ok ? r.message : r.error, r.ok ? "ok" : "error", r.ok && r.tagged ? t.actions : [], pics, tid);
      },
    };
  }

  // Act on what is at `at`: send it (or record it…) from here, where the
  // video plays. `mode` as `sendAll` takes it, or "post" for every
  // picture and video in the post around it ("post-tagged": each tagged
  // with who posted it). `srcUrl`: what the browser
  // saw under a right-click, preferred when it is there. `slot`: to that
  // number key's slide. `{ started }`, or `{ none, frame }` (`frame`: the
  // point is over an embedded player).
  function actAt(at, mode, srcUrl = "", slot = 0) {
    let list = at ? mediaAt(at.x, at.y) : [];
    if (at && !list.length) list = mediaAt(at.x, at.y, 1);
    let m = list[0];
    if (srcUrl) {
      const same = list.find((k) => {
        const urls = k.kind === "image" ? [k.el.currentSrc, k.el.src] : k.kind === "video" ? videoUrls(k.el) : [k.url];
        return urls.includes(srcUrl);
      });
      if (same) m = realOf(same, list);
    }
    if (mode === "record" || mode === "frame") m = list.find((k) => k.kind === "video");
    // Looked up already (the same picture, or nothing under the pointer
    // now): the same key again shows it in the app.
    if (mode === "look" && again("look", m ? keyOf(m) : "")) return { started: true };
    if (!m) {
      const under = at && document.elementFromPoint(at.x, at.y);
      return { none: true, frame: !!(under && under.tagName === "IFRAME") };
    }
    if (mode === "post" || mode === "post-tagged") sendPost(m, mode === "post" ? "send" : "tagged");
    else if (mode === "look") lookAt(m);
    else sendAll([m], mode, false, opId(), slot);
    return { started: true };
  }

  // Send every picture and video in the post around `m` (`mode` as
  // `sendAll` takes it).
  function sendPost(m, mode) {
    const id = opId();
    note("Gathering the post's pictures…", "", [], [picOf(m)], id);
    mediaInPost(m.el).then((all) => {
      if (!all.length) note("No post around it — try All media on this page", "error", [], [], id);
      else sendAll(all, mode, false, id);
    }).catch((e) => note(String(e?.message || e), "error", [], [picOf(m)], id));
  }

  // What "Tag as the artist" tags with: the highlighted text, and the link
  // under `at` (its address and its text).
  function linkAt(at) {
    const selection = String(window.getSelection() || "").trim().slice(0, 200);
    let href = "";
    let text = "";
    if (at) {
      const hit = stackAt(at.x, at.y).find((el) => el.closest && el.closest("a[href]"));
      const a = hit && hit.closest("a[href]");
      if (a) {
        href = a.href;
        text = a.textContent.trim().slice(0, 300);
      }
    }
    return { selection, href, text, page: location.href };
  }

  // ---- Look in my slides / Is this artist on my slides? ------------------
  // The answer shows in a note here first. Its "Show in app" button, or the
  // same key (or menu item) again on the same picture or artist, or on
  // nothing, shows it in the app. Options' "Look in my slides and Is this
  // artist on my slides?" can make them go to the app at once instead.

  let answerIn = "browser"; // "browser" | "app"
  api.storage.local.get({ answerIn: "browser" }).then((s) => (answerIn = s.answerIn || "browser"), () => {});
  api.storage.onChanged.addListener((changes, area) => {
    if (area === "local" && changes.answerIn) answerIn = changes.answerIn.newValue || "browser";
  });

  // The last answer given here: `{ kind: "look" | "who", key, id (its
  // card), msg (what shows it in the app), pics, at, shown }`.
  let lastAnswer = null;
  // In a frame (its notes show in the top one): how long the key again
  // still opens the last answer.
  const ANSWER_KEEP_MS = 12000;

  // " (Alt+Shift+W)": the key set for action `id`, for a button's label.
  function keyHint(id) {
    const k = keys && keys[id];
    return k ? ` (${k})` : "";
  }

  function answerUp(a) {
    if (top && stack && stack.host.isConnected) return stack.cards.some((c) => c.id === a.id);
    return Date.now() - a.at < ANSWER_KEEP_MS;
  }

  // The key again: show what the last answer of `kind` was about in the
  // app, if `key` (what is under the pointer now: "" for nothing) is
  // what it was about and its note is still up. Whether it did.
  function again(kind, key) {
    const a = lastAnswer;
    if (!a || a.kind !== kind || (key && key !== a.key) || !answerUp(a)) return false;
    a.shown = true;
    lastAnswer = null;
    showInApp(a.msg, a.pics, a.id);
    return true;
  }

  async function showInApp(msg, pics, id) {
    note("Showing it in On-Screen Notes…", "", [], pics, id);
    const r = await api.runtime.sendMessage(msg).catch((e) => ({ ok: false, error: String(e?.message || e) }));
    note(r && r.ok ? r.message : (r && r.error) || "Couldn't reach On-Screen Notes", r && r.ok ? "ok" : "error", [], pics, id);
  }

  // "Look for the picture under the pointer in my slides": where its
  // copies are, here; then "Show in app" (its one copy, or pictures like
  // it in the app's find). Not on the slides: send it from the note. Its
  // copies without an artist's tag: tag them from the note, with who
  // posted it or a name typed.
  async function lookAt(m) {
    if (answerIn === "app") return sendAll([m], "look");
    const id = opId();
    const pics = [picOf(m)];
    note("Looking for it in your slides…", "", [], pics, id);
    let d;
    try {
      const dataUrl = m.kind === "video" && !m.el.poster ? frameDataUrl(m.el) : "";
      d = await describe(m, true);
      if (dataUrl) d.dataUrl = dataUrl;
    } catch {
      note("Can't read a picture from this video — send a frame, then look from the app", "error", [], pics, id);
      return;
    }
    const show = { type: "osn-look", desc: d };
    const mine = { kind: "look", key: keyOf(m), id, msg: show, pics, at: Date.now(), shown: false };
    lastAnswer = mine;
    const r = await api.runtime.sendMessage({ type: "osn-check", desc: d, quiet: false }).catch((e) => ({ ok: false, error: String(e?.message || e) }));
    // The key again before the answer came: the app shows it already.
    if (mine.shown) return;
    mine.at = Date.now();
    if (!r || !r.ok) {
      note((r && r.error) || "Couldn't ask On-Screen Notes", "error", [], pics, id);
      return;
    }
    const k = keyOf(m);
    if (k) keepCheck(k, Promise.resolve(slidesIn(r)));
    const showBtn = { label: `Show in app${keyHint("look")}`, msg: show, answer: true, busy: "Showing it in On-Screen Notes…" };
    if (!r.found.length) {
      const sends = [
        { label: "Send it", run: () => sendAll([m], "send", true) },
        { label: "Send, tagged", run: () => sendAll([m], "tagged", true) },
      ];
      note("Not on your slides as this same picture — Show in app finds look-alikes too", "ok", [showBtn, ...sends], pics, id);
      return;
    }
    const actions = [showBtn];
    if (r.untagged) {
      const t = await taggedOrNull(m, d);
      if (t) actions.push(tagItAction(m, t, pics));
      else actions.push({ label: "Tag", input: { placeholder: "Who made it? @handle", field: "author", busy: "Tagging" }, msg: { type: "osn-tag-copies", desc: d } });
    }
    note(lookText(r), "ok", actions, pics, id);
  }

  // Where a picture's copies are, as `osn-check` answered.
  function lookText(r) {
    const n = Math.max(r.copies || 0, r.found.length);
    const where = r.found.map((f) => `slide ${f.index + 1}${f.name ? ` · ${f.name}` : ""}`).join(", ");
    const more = r.found.length >= 5 ? ", …" : "";
    const copies = n === 1 ? "1 copy" : `${n} copies`;
    let bare = "";
    if (r.untagged) bare = r.untagged >= n ? (n === 1 ? " · no artist's tag" : " · none has an artist's tag") : ` · ${r.untagged} without an artist's tag`;
    return `On your slides: ${copies}, on ${where}${more}${bare}`;
  }

  // "Tag as the artist" while a note's artist box is up: the highlighted
  // name, or the link under the pointer, goes in it (a box for who made
  // it), else the box takes the keyboard. Whether there was a box.
  function typeBox(info) {
    if (!top || !stack || !stack.host.isConnected) return false;
    const c = [...stack.cards].reverse().find((k) => k.box && k.box.field !== "slide" && k.el.isConnected);
    if (!c) return false;
    const fromText = info.selection ? S.handleFromText(info.selection) : "";
    const fromLink = info.href ? (S.authorFromLink(info.href, info.text || "") || {}).author : "";
    const name = c.box.field === "author" ? fromText || fromLink : "";
    if (name) c.box.submit(name);
    else c.box.input.focus();
    return true;
  }

  // ---- Is this artist on my slides? -----------------------------------

  // Whose art is at `at`: a highlighted name (picked on purpose), else
  // the link under the pointer when it names someone, else who posted
  // the post under it, else whose page this is. `clicked`: a link
  // right-clicked on purpose names someone by its text too, when its
  // address doesn't ("Kaizin Art" on a blog). `{ author, site }` or null.
  async function artistAt(at, clicked = false) {
    const sel = S.selectionText(document).slice(0, 200);
    if (sel) {
      const h = S.handleFromText(sel);
      if (h) return { author: h, site: "" };
    }
    if (at) {
      const l = linkAt(at);
      const fromLink = l.href ? S.authorFromLink(l.href, l.text) : null;
      if (fromLink && fromLink.author) return fromLink;
      const words = l.text.trim().split(/\s+/).filter(Boolean);
      if (clicked && l.href && words.length && words.length <= 4 && l.text.length <= 60) {
        const h = S.handleFromText(l.text);
        if (h) return { author: h, site: "" };
      }
      const el = stackAt(at.x, at.y).find((e) => e !== document.documentElement && e !== document.body && !(e.tagName || "").startsWith("OSN-"));
      if (el) {
        try {
          const w = await whoIs(el);
          if (w && w.author) return { ...w, fromPost: true };
        } catch {
          /* a page laid out unlike the one this was written for */
        }
      }
    }
    return S.authorFromLink(location.href, "");
  }

  // Ask the app whether it has the artist at `at`. The answer shows here,
  // with "Show in app" (or the same key again) to open their tag in the
  // app's find; not on the slides: a box to say they are an artist the
  // slides know by another tag, and sending their post tagged. Options'
  // "go to the app at once": find opens on their tag straight away.
  async function checkArtistAt(at, clicked = false) {
    const who = await artistAt(at, clicked);
    if (again("who", who && who.author ? who.author.toLowerCase() : "")) return;
    if (!who || !who.author) {
      note("No artist to look for there — point at a post, an artist's link or their page, or highlight their name", "error");
      return;
    }
    const id = opId();
    note(`Looking for @${who.author} on your slides…`, "", [], [], id);
    const open = answerIn === "app";
    const r = await api.runtime.sendMessage({ type: "osn-check-artist", author: who.author, open }).catch((e) => ({ ok: false, error: String(e?.message || e) }));
    if (!r || !r.ok) {
      note((r && r.error) || "Couldn't ask On-Screen Notes", "error", [], [], id);
      return;
    }
    if (open) {
      note(r.message, "ok", [], [], id);
      return;
    }
    const show = { type: "osn-check-artist", author: who.author, open: true };
    lastAnswer = { kind: "who", key: who.author.toLowerCase(), id, msg: show, pics: [], at: Date.now(), shown: false };
    const actions = [];
    if (r.found) actions.push({ label: `Show in app${keyHint("who")}`, msg: show, answer: true, busy: "Showing them in On-Screen Notes…" });
    else {
      actions.push({ label: "Link", input: { placeholder: "Same artist as #… (a tag you have)", field: "tag", busy: "Linking to", pickFirst: true }, msg: { type: "osn-link-artist", author: who.author } });
      // Their post is under the pointer: it can go to the slides tagged.
      const m = who.fromPost && at ? mediaAt(at.x, at.y)[0] : null;
      if (m) {
        actions.push({ label: "Send it, tagged", run: () => sendAll([m], "tagged") });
        if (postAround(m.el)) actions.push({ label: "Send the post, tagged", run: () => sendPost(m, "tagged") });
      }
    }
    note(r.message, "ok", actions, [], id);
  }

  // ---- "This is the artist here" ------------------------------------------

  // Learn from the name right-clicked at `at` where this site says who
  // posted a picture (taught.js), for every one sent from it after.
  async function teachAt(at) {
    const el = at && stackAt(at.x, at.y).find((e) => e !== document.documentElement && e !== document.body && !(e.tagName || "").startsWith("OSN-"));
    if (!el) {
      note("Right-click the artist's name once more", "error");
      return;
    }
    const got = T.learn(el, location.href);
    if (got.error) {
      note(got.error, "error");
      return;
    }
    await keepTaught(got.rules, 0, opId());
  }

  // Keep `rules[k]` for this site, and say so on card `id`; another of
  // them (the name as shown, not the one in its link) can be had instead.
  async function keepTaught(rules, k, id) {
    const host = T.hostOf(location.hostname);
    const rule = rules[k];
    const all = (await api.storage.local.get({ taught: {} })).taught || {};
    await api.storage.local.set({ taught: { ...all, [host]: T.added(all[host], rule) } });
    const actions = rules.map((r, i) => ({ label: `Use ${r.eg} instead`, run: () => keepTaught(rules, i, opId()) })).filter((_, i) => i !== k);
    actions.push({ label: "Forget it", run: () => forgetTaught(host, rule) });
    note(`Learned where ${host} names the artist: @${rule.eg} here. What you send from it goes with that name from now on.`, "ok", actions, [], id);
  }

  async function forgetTaught(host, rule) {
    const all = (await api.storage.local.get({ taught: {} })).taught || {};
    await api.storage.local.set({ taught: T.without(all, host, rule) });
    note(`Forgot what you taught it about ${host}`, "ok");
  }

  // ---- Highlighted text -----------------------------------------------

  async function sendSelection() {
    const text = S.selectionText(document);
    if (!text) {
      note("Highlight some text first", "error");
      return;
    }
    const id = opId();
    note("Sending the text…", "", [], [], id);
    const r = await api.runtime.sendMessage({ type: "osn-send-text", text, page: location.href }).catch((e) => ({ ok: false, error: String(e?.message || e) }));
    note(r && r.ok ? r.message : (r && r.error) || "Couldn't send the text", r && r.ok ? "ok" : "error", [], [], id);
  }

  // ---- Screenshot of an area ------------------------------------------
  // Over the page, the part under the pointer is outlined (the wheel
  // picks a bigger or smaller one around it) and a click takes it; or
  // drag a box of your own (Space held moves it). Shift as the button
  // comes up keeps the box to adjust: drag a corner or the box, Enter
  // takes it. What the screen shows in it is sent as a picture
  // (background.js takes the tab's picture and cuts the box out). The
  // last box can be taken again ("Screenshot the same area again").

  let shot = null;
  let lastShot = null; // the last box taken on this page
  const SHOT_HELP = "Click: the outlined part · wheel: bigger or smaller · drag: your own box (hold Space to move it) · Shift as you let go: adjust · Enter: the whole visible page · Esc: stop";
  const ADJUST_HELP = "Drag a corner, or the box to move it · drag outside: a new box · Enter takes it · Esc: stop";
  // Pointer events draw the box; the mouse events they bring stay off the page.
  const SHOT_BLOCK = ["mousedown", "mouseup", "click", "dblclick", "contextmenu", "auxclick"];
  // How far a press moves before it is a drag, and how near a corner grabs it.
  const DRAG_PX = 4;
  const CORNER_PX = 12;

  function shotBox(a, b) {
    const x = Math.max(0, Math.min(a.x, b.x));
    const y = Math.max(0, Math.min(a.y, b.y));
    return { x, y, w: Math.min(window.innerWidth, Math.max(a.x, b.x)) - x, h: Math.min(window.innerHeight, Math.max(a.y, b.y)) - y };
  }

  function clipped(r) {
    const x = Math.max(0, r.left);
    const y = Math.max(0, r.top);
    return { x, y, w: Math.min(window.innerWidth, r.right) - x, h: Math.min(window.innerHeight, r.bottom) - y };
  }

  // The parts of the page around (x, y) a click can take: the element
  // there and those it sits in, smallest first, each box once, none tiny.
  function snapBoxes(x, y) {
    const el = stackAt(x, y).find((e) => e !== document.documentElement && !(e.tagName || "").startsWith("OSN-"));
    const out = [];
    for (let a = el; a && a !== document.documentElement; a = a.parentElement || (a.getRootNode && a.getRootNode().host) || null) {
      const r = clipped(a.getBoundingClientRect());
      if (r.w < 24 || r.h < 24) continue;
      if (out.some((o) => Math.abs(o.x - r.x) < 2 && Math.abs(o.y - r.y) < 2 && Math.abs(o.w - r.w) < 2 && Math.abs(o.h - r.h) < 2)) continue;
      out.push(r);
    }
    return out;
  }

  // The box shown: the one being drawn or adjusted, else the outlined part.
  function shotShown() {
    if (shot.rect && (shot.dragging || shot.adjust)) return shot.rect;
    return shot.snaps[shot.level] || null;
  }

  function drawShot() {
    const r = shotShown();
    shot.veil.hidden = !!r;
    shot.box.hidden = !r;
    shot.size.hidden = !r;
    for (const h of shot.handles) h.hidden = !(r && shot.adjust);
    if (!r) return;
    place(shot.box, { left: r.x, top: r.y, width: r.w, height: r.h });
    shot.size.textContent = `${Math.round(r.w)}×${Math.round(r.h)}`;
    shot.size.style.left = `${r.x}px`;
    shot.size.style.top = `${r.y > 28 ? r.y - 26 : r.y + r.h + 4}px`;
    const corners = [
      [r.x, r.y],
      [r.x + r.w, r.y],
      [r.x, r.y + r.h],
      [r.x + r.w, r.y + r.h],
    ];
    shot.handles.forEach((h, i) => {
      h.style.left = `${corners[i][0] - 5}px`;
      h.style.top = `${corners[i][1] - 5}px`;
    });
  }

  // The outlined part under (x, y): the first one at least a small card's
  // size, unless the wheel picked another around the same element.
  function snapAt(x, y) {
    const boxes = snapBoxes(x, y);
    const same = shot.snaps.length && boxes.length && Math.abs(boxes[0].x - shot.snaps[0].x) < 2 && Math.abs(boxes[0].y - shot.snaps[0].y) < 2 && Math.abs(boxes[0].w - shot.snaps[0].w) < 2;
    shot.snaps = boxes;
    if (!same) {
      const fit = boxes.findIndex((b) => b.w >= 80 && b.h >= 40);
      shot.level = fit >= 0 ? fit : 0;
    }
    shot.level = Math.min(shot.level, Math.max(0, boxes.length - 1));
  }

  function onShotDown(e) {
    if (e.button !== 0) return;
    swallow(e);
    try {
      e.target.setPointerCapture(e.pointerId);
    } catch {
      /* the box still follows while the pointer is over the page */
    }
    const p = { x: e.clientX, y: e.clientY };
    shot.press = p;
    shot.last = p;
    shot.grab = null;
    const r = shot.adjust && shot.rect;
    if (!r) return;
    // Adjusting: a corner resizes it (from the opposite one), inside moves it.
    const corners = [
      { x: r.x, y: r.y, o: { x: r.x + r.w, y: r.y + r.h } },
      { x: r.x + r.w, y: r.y, o: { x: r.x, y: r.y + r.h } },
      { x: r.x, y: r.y + r.h, o: { x: r.x + r.w, y: r.y } },
      { x: r.x + r.w, y: r.y + r.h, o: { x: r.x, y: r.y } },
    ];
    const c = corners.find((k) => Math.abs(k.x - p.x) <= CORNER_PX && Math.abs(k.y - p.y) <= CORNER_PX);
    if (c) shot.grab = { fixed: c.o };
    else if (p.x >= r.x && p.x <= r.x + r.w && p.y >= r.y && p.y <= r.y + r.h) shot.grab = { move: { ...r } };
  }

  function onShotMove(e) {
    swallow(e);
    const p = { x: e.clientX, y: e.clientY };
    const last = shot.last || p;
    shot.last = p;
    if (!shot.press) {
      if (!shot.adjust) {
        snapAt(p.x, p.y);
        drawShot();
      }
      return;
    }
    if (shot.grab && shot.grab.fixed) {
      shot.rect = shotBox(shot.grab.fixed, p);
    } else if (shot.grab && shot.grab.move) {
      const m = shot.grab.move;
      const x = Math.min(Math.max(0, m.x + p.x - shot.press.x), window.innerWidth - m.w);
      const y = Math.min(Math.max(0, m.y + p.y - shot.press.y), window.innerHeight - m.h);
      shot.rect = { x, y, w: m.w, h: m.h };
    } else {
      if (!shot.dragging && Math.hypot(p.x - shot.press.x, p.y - shot.press.y) < DRAG_PX) return;
      if (!shot.dragging) {
        shot.dragging = true;
        shot.from = { ...shot.press };
      }
      // Space held: the box moves with the pointer instead of growing.
      if (shot.space) shot.from = { x: shot.from.x + p.x - last.x, y: shot.from.y + p.y - last.y };
      shot.rect = shotBox(shot.from, p);
    }
    drawShot();
  }

  function onShotUp(e) {
    if (!shot.press || e.button !== 0) return;
    swallow(e);
    const dragged = shot.dragging;
    shot.press = null;
    shot.dragging = false;
    if (shot.adjust) {
      // Corners and moves stay to adjust further; Enter takes it.
      shot.grab = null;
      drawShot();
      return;
    }
    const r = dragged ? shot.rect : shotShown();
    if (!r || r.w < 8 || r.h < 8) {
      shot.rect = null;
      drawShot();
      return;
    }
    if (e.shiftKey) {
      shot.rect = { ...r };
      shot.adjust = true;
      shot.help.textContent = ADJUST_HELP;
      drawShot();
      return;
    }
    finishShot(r);
  }

  function onShotWheel(e) {
    swallow(e);
    if (shot.adjust || shot.press || !shot.snaps.length) return;
    // Up: a bigger part, around this one; down: a smaller one.
    shot.level = Math.min(shot.snaps.length - 1, Math.max(0, shot.level + (e.deltaY < 0 ? 1 : -1)));
    drawShot();
  }

  function onShotKey(e) {
    if (e.key === "Escape") {
      swallow(e);
      stopShot();
    } else if (e.key === "Enter") {
      swallow(e);
      const r = shot.adjust ? shot.rect : null;
      finishShot(r || { x: 0, y: 0, w: window.innerWidth, h: window.innerHeight });
    } else if (e.code === "Space") {
      swallow(e);
      shot.space = e.type === "keydown";
    }
  }

  function startShot() {
    if (!top) return;
    if (shot) return stopShot();
    if (picker) stopPicker();
    hideChip();
    const host = document.createElement("osn-shot");
    host.style.cssText = "all: initial; position: fixed; inset: 0; z-index: 2147483647; cursor: crosshair;";
    const root = host.attachShadow({ mode: "closed" });
    root.innerHTML =
      "<style>" +
      ".veil{position:fixed;inset:0;background:rgba(0,0,0,.28)}" +
      ".box{position:fixed;border:1px solid #fff;outline:1px solid #000;box-shadow:0 0 0 100vmax rgba(0,0,0,.28);pointer-events:none}" +
      ".hd{position:fixed;width:8px;height:8px;background:#fff;border:1px solid #000;pointer-events:none}" +
      ".size,.help{position:fixed;font:12px/1.4 system-ui,sans-serif;color:#f4f4f5;background:#18181b;border:1px solid #3f3f46;border-radius:6px;padding:3px 8px;white-space:nowrap;pointer-events:none}" +
      ".help{left:50%;top:12px;transform:translateX(-50%);padding:6px 10px;white-space:normal;max-width:min(860px,90vw);text-align:center}" +
      '</style><div class="veil"></div><div class="box" hidden></div>' +
      '<div class="hd" hidden></div><div class="hd" hidden></div><div class="hd" hidden></div><div class="hd" hidden></div>' +
      '<div class="size" hidden></div><div class="help"></div>';
    (document.body || document.documentElement).appendChild(host);
    shot = {
      host,
      veil: root.querySelector(".veil"),
      box: root.querySelector(".box"),
      size: root.querySelector(".size"),
      help: root.querySelector(".help"),
      handles: [...root.querySelectorAll(".hd")],
      snaps: [],
      level: 0,
      press: null,
      last: null,
      from: null,
      rect: null,
      grab: null,
      dragging: false,
      adjust: false,
      space: false,
    };
    shot.help.textContent = SHOT_HELP;
    if (pointer) {
      snapAt(pointer.x, pointer.y);
      drawShot();
    }
    window.addEventListener("pointerdown", onShotDown, true);
    window.addEventListener("pointermove", onShotMove, true);
    window.addEventListener("pointerup", onShotUp, true);
    window.addEventListener("keydown", onShotKey, true);
    window.addEventListener("keyup", onShotKey, true);
    window.addEventListener("wheel", onShotWheel, { capture: true, passive: false });
    for (const t of SHOT_BLOCK) window.addEventListener(t, swallow, { capture: true, passive: false });
  }

  function stopShot() {
    if (!shot) return;
    window.removeEventListener("pointerdown", onShotDown, true);
    window.removeEventListener("pointermove", onShotMove, true);
    window.removeEventListener("pointerup", onShotUp, true);
    window.removeEventListener("keydown", onShotKey, true);
    window.removeEventListener("keyup", onShotKey, true);
    window.removeEventListener("wheel", onShotWheel, { capture: true, passive: false });
    for (const t of SHOT_BLOCK) window.removeEventListener(t, swallow, { capture: true, passive: false });
    shot.host.remove();
    shot = null;
  }

  // "Screenshot the same area again": the last box taken on this page.
  function shotAgain() {
    if (!top) return;
    if (!lastShot) {
      note("No area taken on this page yet — take one first (Screenshot an area)", "error");
      return;
    }
    finishShot(lastShot);
  }

  async function finishShot(rect) {
    stopShot();
    lastShot = { ...rect };
    // Nothing of the extension's own may be in the picture.
    const shotId = opId();
    note("Sending the screenshot…", "", [], [], shotId);
    showNotes(false);
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    await new Promise((r) => setTimeout(r, 30));
    const who = S.authorFromUrl(location.href) || {};
    const site = location.hostname.replace(/^www\./, "");
    const d = {
      kind: "image",
      shot: true,
      urls: [],
      page: location.href,
      title: document.title,
      author: who.author || "",
      site: who.site || "",
      post: who.post || "",
      name: `screenshot-${site || "page"}`,
      rect,
      vw: window.innerWidth,
      topFrame: true,
      sendId: shotId,
    };
    await sendShot(d, shotId);
  }

  // Take and send the screenshot `d` says, card `id` saying how it goes.
  // Once taken it is kept (`d.dataUrl`): trying again sends that one.
  async function sendShot(d, id) {
    const go = async () => {
      const r = await api.runtime.sendMessage(d.dataUrl ? { type: "osn-send", desc: d } : { type: "osn-send-shot", desc: d });
      if (r && r.taken) d.dataUrl = r.taken;
      return r;
    };
    const r = withBox(await S.keepTrying(go, { again: (why, n, of) => note(`${why} — trying again (${n} of ${of})…`, "", [], [], id) }), d, !d.author);
    if (r.ok) {
      note(r.box ? `${r.message} — no artist found` : r.message, "ok", r.box ? [tagBox([r.box])] : [], [], id);
      return;
    }
    const again = () => {
      const next = opId();
      note("Sending the screenshot…", "", [], [], next);
      sendShot(d, next);
    };
    note(r.error, "error", [{ label: "Retry", run: again }], [], id);
  }

  // ---- Keys ------------------------------------------------------------
  // The keys set in the options (`keys` in storage, over the defaults),
  // pressed on a page. Ones on what is under the pointer act here; the
  // rest go through background.js (the picker and the grid live in the
  // top frame).

  let keys = null;
  async function loadKeys() {
    const s = await api.storage.local.get({ keys: null }).catch(() => ({ keys: null }));
    keys = S.mergeKeys(s.keys);
  }
  loadKeys();
  api.storage.onChanged.addListener((changes, area) => {
    if (area === "local" && changes.keys) loadKeys();
  });

  function typingIn(e) {
    const el = (e.composedPath && e.composedPath()[0]) || e.target;
    if (!(el instanceof Element)) return false;
    return el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName);
  }

  window.addEventListener(
    "keydown",
    (e) => {
      if (!keys || e.repeat || picker || shot || document.querySelector("osn-grid")) return;
      const combo = S.keyCombo(e);
      if (!combo) return;
      const action = S.KEY_ACTIONS.find((a) => keys[a.id] === combo);
      if (!action) return;
      // A plain key while typing is typing.
      if (!e.ctrlKey && !e.altKey && !e.metaKey && typingIn(e)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      if (action.where === "pointer") {
        const r = actAt(pointer, action.mode, "", action.slot);
        if (r.none) note(r.frame ? "That's inside an embedded player — right-click it instead" : "Nothing under the pointer — point at a picture, GIF or video", "error");
      } else if (action.where === "link") {
        const info = linkAt(pointer);
        if (!typeBox(info)) api.runtime.sendMessage({ type: "osn-tag-artist", ...info }).catch(() => {});
      } else if (action.where === "who") {
        checkArtistAt(pointer);
      } else if (action.where === "text") {
        sendSelection();
      } else if (action.id === "shot" && top) {
        startShot();
      } else if (action.id === "shot-again" && top) {
        shotAgain();
      } else {
        api.runtime.sendMessage({ type: "osn-key-action", action: action.id }).catch(() => {});
      }
    },
    true,
  );

  // ---- Messages from background.js ------------------------------------

  api.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
    if (!msg || typeof msg.type !== "string") return;
    if (msg.type === "osn-send-at-click" || msg.type === "osn-send-hovered") {
      // The right-click menu (or a key over a picture): find what was
      // under the click (or the pointer), and act on it from here.
      const at = msg.type === "osn-send-hovered" ? pointer : lastClick;
      sendResponse(actAt(at, msg.mode || (msg.record ? "record" : "send"), msg.srcUrl || "", msg.slot || 0));
      return;
    }
    if (msg.type === "osn-ask-slot" && top) {
      const now = slots[msg.slot] ? ` (now ${S.slideTitle(slots[msg.slot])})` : "";
      askSlide(msg.slot, `Which slide does number key ${msg.slot} send to?${now}`);
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-hovered-link") {
      // A browser shortcut for "Tag as the artist": what to tag with (a
      // note's artist box takes it first).
      const info = linkAt(pointer);
      sendResponse(typeBox(info) ? { handled: true } : info);
      return;
    }
    if (msg.type === "osn-who") {
      // "Is this artist on my slides?": from the menu (where the click
      // was) or a browser shortcut (where the pointer is).
      checkArtistAt(msg.click ? lastClick : pointer, !!msg.click);
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-teach") {
      teachAt(lastClick).catch((e) => note(String(e?.message || e), "error"));
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-get-text") {
      sendResponse({ text: S.selectionText(document) });
      return;
    }
    if (msg.type === "osn-shot" && top) {
      startShot();
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-shot-again" && top) {
      shotAgain();
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-ask-tags" && top) {
      // A plain question box: the browser's own, so it works anywhere.
      const typed = window.prompt("Tags for everything you send from now on (spaces between; leave empty for none):", msg.current || "");
      sendResponse({ tags: typed });
      return;
    }
    if (msg.type === "osn-grid" && top) {
      if (globalThis.__osnGrid) globalThis.__osnGrid.toggle();
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-resolve") {
      const at = lastClick;
      if (!at) {
        sendResponse({ none: true });
        return;
      }
      let list = mediaAt(at.x, at.y);
      if (!list.length) list = mediaAt(at.x, at.y, 1);
      // What the browser itself saw under the click, when it saw one.
      let m = list[0];
      if (msg.srcUrl) {
        const same = list.find((k) => {
          const urls = k.kind === "image" ? [k.el.currentSrc, k.el.src] : k.kind === "video" ? videoUrls(k.el) : [k.url];
          return urls.includes(msg.srcUrl);
        });
        if (same) m = realOf(same, list);
      }
      if (!m) {
        sendResponse({ none: true });
        return;
      }
      describe(m).then(sendResponse, () => sendResponse({ none: true }));
      return true;
    }
    if (msg.type === "osn-picker" && top) {
      startPicker();
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-notes" && top) {
      showNotes(msg.show);
      // Answered once the page is painted without them.
      requestAnimationFrame(() => requestAnimationFrame(() => sendResponse({ ok: true })));
      return true;
    }
    if (msg.type === "osn-toast" && top) {
      toast(msg.text, msg.kind, msg.actions || [], msg.pics || [], msg.id || "");
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-ping") {
      sendResponse({ ok: true });
      return;
    }
    if (msg.type === "osn-run") {
      const run = runs.get(msg.back);
      if (run) run();
      return;
    }
  });

  // For grid.js ("All media on this page"), in the same page.
  // ---- The artist chip on posts (opt-in) --------------------------------
  // With "Show how many of an artist's pictures you have" on: when the
  // pointer rests on a post, a chip at its corner says how many of its
  // poster's the app has. A click opens them in the app's find.

  let postChip = false;
  let chip = null; // { host, box, author }
  let chipTimer = 0;
  api.storage.local.get({ postChip: false }).then((s) => (postChip = !!s.postChip), () => {});
  api.storage.onChanged.addListener((changes, area) => {
    if (area === "local" && changes.postChip) {
      postChip = !!changes.postChip.newValue;
      if (!postChip) hideChip();
    }
  });

  function hideChip() {
    if (chip) chip.host.remove();
    chip = null;
  }

  // The post `el` is in, where a chip can sit: X's, Instagram's and
  // Bluesky's posts, or any `article`.
  function chipPost(el) {
    const host = location.hostname.replace(/^(www|mobile|m)\./, "");
    if (host === "instagram.com") return el.closest('article, div[role="dialog"]');
    return postAround(el);
  }

  async function showChip() {
    if (!postChip || !top || !pointer || picker || shot || document.querySelector("osn-grid")) return;
    const el = stackAt(pointer.x, pointer.y).find((e) => e !== document.documentElement && e !== document.body && !(e.tagName || "").startsWith("OSN-"));
    const box = el && chipPost(el);
    if (!box) return hideChip();
    if (chip && chip.box === box) return;
    let who = null;
    try {
      who = whoPosted(el);
    } catch {
      /* a page laid out unlike the one this was written for */
    }
    if (!who || !who.author) return hideChip();
    const a = await artistsOf([who.author]);
    const text = a && artistText(a[who.author.toLowerCase()], who.author);
    if (!text) return hideChip();
    hideChip();
    const host = document.createElement("osn-chip");
    const r = box.getBoundingClientRect();
    host.style.cssText = `all: initial; position: fixed; z-index: 2147483646; top: ${Math.max(4, r.top + 8)}px; left: ${Math.max(4, r.right - 8)}px; transform: translateX(-100%);`;
    const root = host.attachShadow({ mode: "closed" });
    root.innerHTML =
      "<style>button{font:12px/1.3 system-ui,sans-serif;color:#f4f4f5;background:rgba(24,24,27,.92);border:1px solid #52525b;border-radius:999px;padding:2px 9px;cursor:pointer;white-space:nowrap}" +
      "button:hover{border-color:#f4f4f5}</style><button></button>";
    const b = root.querySelector("button");
    b.textContent = text;
    b.title = "Open them in On-Screen Notes' find";
    b.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      const id = opId();
      note(`Looking for @${who.author} on your slides…`, "", [], [], id);
      api.runtime
        .sendMessage({ type: "osn-check-artist", author: who.author, open: true })
        .then((res) => note(res && res.ok ? res.message : (res && res.error) || "Couldn't ask On-Screen Notes", res && res.ok ? "ok" : "error", [], [], id))
        .catch((e) => note(String(e?.message || e), "error", [], [], id));
    });
    (document.body || document.documentElement).appendChild(host);
    chip = { host, box, author: who.author };
  }

  if (top) {
    document.addEventListener(
      "mousemove",
      () => {
        if (!postChip) return;
        clearTimeout(chipTimer);
        chipTimer = setTimeout(showChip, 350);
      },
      { capture: true, passive: true },
    );
    window.addEventListener("scroll", () => chip && hideChip(), { capture: true, passive: true });
  }

  globalThis.__osnContent = { asMedia, keyOf, label, describe, sendAll, checkMedia, foundText, note, artistsOf, artistText };
})();
