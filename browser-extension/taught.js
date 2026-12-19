// Who posted a picture, on sites the user taught it: "This is the artist
// here" on a name makes a rule of where that name stands, and the rule
// finds the name beside other pictures of that site. A rule that finds
// several names, or none, says nothing: no tag is better than a wrong one.
// Loaded between sites.js and content.js (as `OSNTaught`); node runs what
// needs no page, for the tests in tests/.
"use strict";
(function (root) {
  const node = typeof module !== "undefined" && module.exports;
  const S = node ? require("./sites.js") : root.OSNSites;

  // Smaller than this on a side is an avatar or an icon.
  const PIC_SIDE = 100;
  // Rules kept for one site, the newest first.
  const MAX_RULES = 8;
  // How much further from the picture than where it was taught a name may
  // stand (a page wraps some pictures in a box more than others).
  const SLACK = 2;
  // Ways to find the name kept for a rule.
  const MAX_SELS = 6;
  // A picture narrower than this part of the widest one by the same name is
  // a thumbnail of something else ("more like this").
  const THUMB = 0.4;

  // Words in addresses that are no one's name.
  const GENERIC = new Set([
    "user", "users", "u", "profile", "profiles", "people", "person", "artist", "artists", "author", "authors", "member", "members",
    "creator", "creators", "account", "accounts", "channel", "channels", "c", "gallery", "galleries", "portfolio", "portfolios",
    "work", "works", "post", "posts", "art", "artwork", "artworks", "illustration", "illustrations", "image", "images", "view",
    "about", "home", "index", "all", "store", "shop",
  ]);
  const FILE = /\.(php|html?|aspx?|jsp|cgi)$/i;
  const LANGUAGE = /^[a-z]{2}([-_][a-z]{2})?$/i;

  function hostOf(host) {
    return String(host || "").replace(/^(www|mobile|m)\./, "");
  }

  function parse(href, base) {
    try {
      const u = new URL(href, base);
      return /^https?:$/.test(u.protocol) ? u : null;
    } catch {
      return null;
    }
  }

  const partsOf = (u) => u.pathname.split("/").filter(Boolean);

  // ---- Kinds of pages ---------------------------------------------------

  // A page's address with what differs from one picture to the next left
  // open: "/en/artworks/123" → "/artworks/*", "/alice/art/title" (`name`:
  // Alice) → "/*/art/*".
  function pageShape(href, name = "") {
    const u = parse(href);
    let parts = u ? partsOf(u) : [];
    if (parts.length > 1 && LANGUAGE.test(parts[0])) parts = parts.slice(1);
    const who = S.fold(name);
    const open = (p, i) => i === parts.length - 1 || /\d/.test(p) || p.length > 20 || (who && S.fold(p) === who);
    return "/" + parts.map((p, i) => (open(p, i) ? "*" : p.toLowerCase())).join("/");
  }

  // Whether the page at `href` is of the kind `shape` says.
  function matchShape(shape, href) {
    const want = shape.split("/").filter(Boolean);
    const u = parse(href);
    if (!u) return false;
    const same = (parts) => parts.length === want.length && parts.every((p, i) => want[i] === "*" || want[i] === p.toLowerCase());
    const parts = partsOf(u);
    return same(parts) || (parts.length > 1 && LANGUAGE.test(parts[0]) && same(parts.slice(1)));
  }

  // ---- Names ------------------------------------------------------------

  // A part of an address as a name, or "" for an id, a file or the like.
  function cleanName(part) {
    let s = part;
    try {
      s = decodeURIComponent(part);
    } catch {
      /* as it is */
    }
    s = s.replace(/^[@~]/, "");
    if (!/^[\p{L}\p{N}._-]{2,64}$/u.test(s)) return "";
    if (/^\d+(-|$)/.test(s) || FILE.test(s) || /^[0-9a-f-]{16,}$/i.test(s)) return "";
    return s;
  }

  // The name an element shows, as a tag: "by John Smith" → "John-Smith".
  // "" for what is too long to be one.
  function textName(text) {
    const t = String(text || "").replace(/\s+/g, " ").trim().replace(/^(?:(?:art(?:work)?|posted|made|created|drawn)\s+)?by:?\s+/i, "").replace(/^artist\s*:\s*/i, "");
    if (!t || t.length > 60 || t.split(" ").length > 5) return "";
    return S.handleFromText(t);
  }

  // What kind of link `href` (on the page `base`, showing `text`) is, to
  // know others like it, and who it names: `{ link, name }` (`name` "" when
  // only its text says), or null for a link that can't tell.
  // `link.on`: "site" (an address on this site: `parts`, "*" for what
  // differs, the name at `at`), "label" (name.site.com) or "known" (another
  // site's, which sites.js reads).
  function linkKind(href, base, text) {
    const u = parse(href, base);
    const b = parse(base);
    if (!u || !b) return null;
    const here = hostOf(b.hostname);
    const there = hostOf(u.hostname);
    if (there !== here) {
      const label = there.endsWith(`.${here}`) ? there.slice(0, -here.length - 1) : "";
      if (label && !label.includes(".") && cleanName(label)) return { link: { on: "label" }, name: label };
      const known = S.authorFromLink(u.href, text);
      return known && known.author ? { link: { on: "known" }, name: known.author } : null;
    }
    const parts = partsOf(u);
    if (!parts.length) return null;
    const isWord = (p, i) => GENERIC.has(p.toLowerCase()) || FILE.test(p) || (i === 0 && parts.length > 1 && LANGUAGE.test(p));
    const names = parts.map((p, i) => (isWord(p, i) ? "" : cleanName(p)));
    const shown = S.fold(text);
    const close = (n) => n.length > 2 && shown.length > 2 && (n.includes(shown) || shown.includes(n));
    let at = names.findIndex((n) => n && S.fold(n) === shown);
    if (at < 0) at = names.findIndex((n) => n && close(S.fold(n)));
    if (at < 0) at = names.findLastIndex(Boolean);
    const link = { on: "site", parts: parts.map((p, i) => (isWord(p, i) ? p.toLowerCase() : "*")), at };
    return { link, name: at < 0 ? "" : names[at] };
  }

  // Who a link names, if it is of the kind `link`: "" when only its text
  // would say, null when it is another kind.
  function linkName(link, href, base, text) {
    const u = parse(href, base);
    const b = parse(base);
    if (!u || !b) return null;
    if (link.on !== "site") {
      const k = linkKind(href, base, text);
      return k && k.link.on === link.on ? k.name : null;
    }
    if (hostOf(u.hostname) !== hostOf(b.hostname)) return null;
    const parts = partsOf(u);
    if (parts.length !== link.parts.length || !parts.every((p, i) => link.parts[i] === "*" || link.parts[i] === p.toLowerCase())) return null;
    if (link.at < 0) return "";
    return GENERIC.has(parts[link.at].toLowerCase()) ? null : cleanName(parts[link.at]) || null;
  }

  // ---- Telling an element apart -------------------------------------------

  // Whether part of a class's name looks made up by a build tool ("3kXyZ"),
  // and so changes when the site does.
  function madeUp(s) {
    if (s.length < 3) return false;
    if (/\d/.test(s) && /[a-z]/i.test(s)) return true;
    const flips = [...s].slice(1).filter((c, i) => /[A-Z]/.test(c) !== /[A-Z]/.test(s[i])).length;
    return flips >= 3 && s.length <= 10;
  }

  const quoted = (v) => `"${String(v).replace(/["\\]/g, "\\$&")}"`;

  // A class as a selector that should outlive the site's next version:
  // ".owner-name"; `[class*="UserInfo_name__"]` for "UserInfo_name__3kXyZ";
  // "" for one made up, or one that comes and goes.
  function classSelector(c) {
    if (/^(ng|jsx?|css|sc|emotion|svelte|styled)-/.test(c) || /^(is|has)-|^(active|hover|focus|selected|open|visited|loaded)$/.test(c)) return "";
    const built = /^([A-Za-z][\w-]*?(?:__|--|[-_]))([A-Za-z0-9]{3,10})$/.exec(c);
    if (built && madeUp(built[2])) return built[1].length >= 5 ? `[class*=${quoted(built[1])}]` : "";
    if (madeUp(c)) return "";
    return /^[A-Za-z_][\w-]*$/.test(c) ? `.${c}` : "";
  }

  const classesOf = (el) => [...el.classList].map(classSelector).filter(Boolean).slice(0, 3).join("");

  // What an element says it is, on purpose, as selectors.
  function marksOf(el, name) {
    const out = [];
    for (const a of ["itemprop", "rel", "data-testid", "data-test", "data-qa", "data-hook"]) {
      const v = el.getAttribute(a);
      if (!v || v.length > 60 || /\d/.test(v)) continue;
      if (a === "rel" && !/\bauthor\b/.test(v)) continue;
      if (name && S.fold(v).includes(S.fold(name))) continue;
      out.push(`[${a}=${quoted(v)}]`);
    }
    return out;
  }

  const signOf = (el) => marksOf(el, "")[0] || classesOf(el);

  function stepOf(el) {
    let n = 1;
    for (let s = el.previousElementSibling; s; s = s.previousElementSibling) if (s.localName === el.localName) n++;
    return `${el.localName}:nth-of-type(${n})`;
  }

  // Parts of a page worth naming without a class.
  const LANDMARK = /^(h[1-6]|header|aside|article|figcaption|address)$/;

  // Selectors that find `el`, those likely to outlive the site's next
  // version first. `telling`: its link alone tells it apart from others.
  function selectorsOf(el, name, telling) {
    const tag = el.localName;
    const out = marksOf(el, name).map((m) => tag + m);
    if (telling) out.push(tag);
    const own = tag + classesOf(el);
    if (own !== tag) out.push(own);
    let signed = 0;
    for (let a = el.parentElement; a && a !== el.ownerDocument.body && signed < 4; a = a.parentElement) {
      const sign = signOf(a);
      if (!sign && !LANDMARK.test(a.localName)) continue;
      out.push(`${a.localName}${sign} ${own}`);
      signed++;
    }
    let path = stepOf(el);
    let sign = "";
    for (let a = el.parentElement, n = 0; a && a !== el.ownerDocument.documentElement && n < 8 && !sign; a = a.parentElement, n++) {
      sign = signOf(a);
      path = `${sign ? a.localName + sign : stepOf(a)} > ${path}`;
    }
    out.push(path);
    return [...new Set(out)];
  }

  // ---- Using a rule -------------------------------------------------------

  // The name `el` gives by `rule`, or "".
  function nameIn(rule, el, href) {
    if (rule.link) {
      const a = el.closest("a[href]");
      const name = a && linkName(rule.link, a.href, href, a.textContent);
      if (name === null || name === undefined) return "";
      if (rule.read === "link") return name;
    }
    return textName(el.textContent);
  }

  // The names `rule` finds in `box` by its selector `sel`, folded → as
  // they are.
  function namesIn(rule, sel, box, href) {
    const names = new Map();
    const take = (el) => {
      const name = nameIn(rule, el, href);
      if (name) names.set(S.fold(name), name);
    };
    if (box.matches(sel)) take(box);
    box.querySelectorAll(sel).forEach(take);
    return names;
  }

  // Whether the picture `el` links to another page of the kind `rule` was
  // taught on: a thumbnail of someone's, not what this page shows.
  function leadsOff(rule, el, href) {
    const a = el.closest("a[href]");
    const to = a && parse(a.href, href);
    const here = parse(href);
    return !!to && to.hostname === here.hostname && to.pathname !== here.pathname && matchShape(rule.shape, to.href);
  }

  const isPic = (el) => /^(img|video|canvas)$/.test(el.localName);

  function isThumb(el, box) {
    return isPic(el) && el.offsetWidth < THUMB * Math.max(0, ...bigPics(box).map((p) => p.offsetWidth));
  }

  // Who `rule` says posted the picture `el` on the page at `href`: the one
  // name in the closest box around it that has any. "" when that box has
  // several; when it is a thumbnail of something else; or when the name is
  // further off than where it was taught, unless this is the same kind of
  // page, with one name for all of it. Its selectors are tried in turn: one
  // that was enough where it was taught may find others' names too here
  // (in comments), which the next, a closer one, doesn't.
  function artistBy(rule, el, href) {
    if (!rule.linked && leadsOff(rule, el, href)) return "";
    for (const sel of rule.sels) {
      const name = artistAt(rule, sel, el, href);
      if (name) return name;
    }
    return "";
  }

  function artistAt(rule, sel, el, href) {
    let up = 0;
    for (let box = el; box; box = box.parentElement, up++) {
      const names = namesIn(rule, sel, box, href);
      if (!names.size) continue;
      if (names.size > 1) return "";
      if (up > rule.up + SLACK && (rule.card || !matchShape(rule.shape, href))) return "";
      if (isThumb(el, box)) return "";
      return names.values().next().value;
    }
    return "";
  }

  // Who the first of `rules` that can say says posted `el`, or "".
  function artistOf(rules, el, href) {
    for (const rule of rules || []) {
      try {
        const name = artistBy(rule, el, href);
        if (name) return name;
      } catch {
        /* a rule this browser can't read */
      }
    }
    return "";
  }

  // ---- Learning one ---------------------------------------------------------

  const bigPics = (box) => [...box.querySelectorAll("img, video, canvas")].filter((p) => p.offsetWidth >= PIC_SIDE && p.offsetHeight >= PIC_SIDE);

  // The picture the name `el` stands by: the biggest in the closest box
  // around it that has one (its artist's avatar isn't it). Null for none.
  function pictureBy(el) {
    const link = el.closest("a[href]");
    const size = (p) => p.offsetWidth * p.offsetHeight;
    for (let box = el.parentElement; box; box = box.parentElement) {
      const pics = bigPics(box).filter((p) => {
        const a = p.closest("a[href]");
        return !(a && link && a !== link && a.href === link.href);
      });
      if (pics.length) return pics.reduce((a, b) => (size(b) > size(a) ? b : a));
    }
    return null;
  }

  // The rule that reads `name` off `el` for the picture `pic`, with the
  // selectors that give that name and no other here: null when none does.
  function ruleFor(el, pic, name, read, link, href) {
    let up = 0;
    for (let box = pic; box && !box.contains(el); box = box.parentElement) up++;
    const telling = !!link && (link.on !== "site" || link.parts.some((p) => p !== "*"));
    const rule = { sels: [], read, link, up, shape: pageShape(href, name), card: false, linked: false, eg: name };
    rule.linked = leadsOff(rule, pic, href);
    const all = selectorsOf(el, name, telling);
    // Several names on the page, however they are found: cards.
    rule.card = all.some((sel) => namesIn(rule, sel, el.ownerDocument.documentElement, href).size > 1);
    rule.sels = all.filter((sel) => S.fold(artistAt(rule, sel, pic, href)) === S.fold(name)).slice(0, MAX_SELS);
    return rule.sels.length ? rule : null;
  }

  // What to make of `el`, pointed at as the artist's name on the page at
  // `href`: `{ rules }`, the best first (by its link, then by its text when
  // that says something else), or `{ error }`.
  function learn(el, href) {
    let a = el.closest("a[href]");
    // A card that is one big link goes to the picture, not to its artist.
    if (a && bigPics(a).length) a = null;
    const kind = a ? linkKind(a.href, href, a.textContent) : null;
    const tries = [];
    if (kind && kind.name) tries.push([a, kind.name, "link"]);
    const shown = textName(el.textContent);
    if (shown && !tries.some(([, n]) => S.fold(n) === S.fold(shown))) tries.push([el, shown, "text"]);
    if (!tries.length) return { error: "No name to read there — right-click the artist's name itself" };
    const pic = pictureBy(a || el);
    if (!pic) return { error: "No picture by that name — open a picture's own page and try it there" };
    const rules = tries.map(([e, name, read]) => ruleFor(e, pic, name, read, kind && kind.link, href)).filter(Boolean);
    return rules.length ? { rules } : { error: "Can't tell that name from the others on this page — try it on a picture's own page" };
  }

  // Rules for the same kind of page: a site keeps one of them.
  const sameKind = (a, b) => a.shape === b.shape && !!a.card === !!b.card;

  // `rules` with `rule` first, over one taught on the same kind of page.
  function added(rules, rule) {
    return [rule, ...(rules || []).filter((r) => !sameKind(r, rule))].slice(0, MAX_RULES);
  }

  // Every site's rules (`all`, by site) without `rule` of `host`'s.
  function without(all, host, rule) {
    const out = { ...all };
    const left = (out[host] || []).filter((r) => !sameKind(r, rule));
    if (left.length) out[host] = left;
    else delete out[host];
    return out;
  }

  const api = { hostOf, pageShape, matchShape, textName, linkKind, linkName, classSelector, artistOf, learn, added, without };
  if (node) module.exports = api;
  else root.OSNTaught = api;
})(typeof globalThis !== "undefined" ? globalThis : this);
