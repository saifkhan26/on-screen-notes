// What can be read from addresses alone: the biggest version of a
// picture, and who posted what a page shows. Loaded before content.js
// (as `OSNSites`); node runs it too, for the tests in tests/.
"use strict";
(function (root) {
  // Instagram paths that are not someone's profile.
  const NOT_IG_USERS = new Set([
    "p", "reel", "reels", "tv", "explore", "stories", "direct", "accounts", "about", "legal", "developer",
    "web", "challenge", "emails", "session", "api", "graphql", "static", "privacy", "terms", "ads", "help",
    "your_activity", "notifications", "create", "threads", "meta", "lite",
  ]);
  // X paths that are not someone's profile.
  const NOT_X_USERS = new Set(["i", "home", "search", "explore", "notifications", "messages", "settings", "compose", "intent", "hashtag"]);

  function isIgUser(s) {
    return /^[A-Za-z0-9._]{1,30}$/.test(s) && !NOT_IG_USERS.has(s.toLowerCase());
  }

  function isXUser(s) {
    return /^[A-Za-z0-9_]{1,15}$/.test(s) && !NOT_X_USERS.has(s.toLowerCase());
  }

  // A Bluesky handle as a tag: "name.bsky.social" → "name"; a bare
  // account id (did:…) is no name at all.
  function bskyHandle(h) {
    h = decodeURIComponent(h || "").trim().replace(/^@/, "");
    if (!h || h.startsWith("did:")) return "";
    return h.replace(/\.bsky\.social$/i, "");
  }

  // A picture's address, with the addresses of bigger versions of it
  // before it where the site has them: best first, the address itself
  // last.
  function biggerUrls(url) {
    let u;
    try {
      u = new URL(url);
    } catch {
      return [url];
    }
    const out = [];
    const host = u.hostname;
    if (host === "pbs.twimg.com" && u.pathname.startsWith("/media/")) {
      if (u.searchParams.has("name") || u.searchParams.has("format")) {
        const v = new URL(u.href);
        v.searchParams.set("name", "orig");
        out.push(v.href);
      } else {
        const m = u.pathname.match(/^(\/media\/[^.:/]+\.\w+)(:\w+)?$/);
        if (m) {
          const v = new URL(u.href);
          v.pathname = m[1] + ":orig";
          out.push(v.href);
        }
      }
    } else if (host === "i.pinimg.com") {
      const m = u.pathname.match(/^\/(\d+x\d*)\/(.+)$/);
      if (m) {
        out.push(`${u.origin}/originals/${m[2]}`);
        if (m[1] !== "736x") out.push(`${u.origin}/736x/${m[2]}`);
      }
    } else if (/(^|\.)artstation\.com$/.test(host)) {
      const small = /\/(small|smaller|medium|small_square|smaller_square|micro_square|large)\//;
      if (/\/images\//.test(u.pathname) && small.test(u.pathname)) {
        for (const size of ["4k", "large"]) {
          const v = new URL(u.href);
          v.pathname = u.pathname.replace(small, `/${size}/`);
          out.push(v.href);
        }
      }
    }
    out.push(url);
    return [...new Set(out)];
  }

  // The candidates of a `srcset`, read as the HTML spec does: an address
  // runs to the next space, and commas at its end separate candidates.
  function splitSrcset(s) {
    const out = [];
    let i = 0;
    while (i < s.length) {
      while (i < s.length && /[\s,]/.test(s[i])) i++;
      let j = i;
      while (j < s.length && !/\s/.test(s[j])) j++;
      let url = s.slice(i, j);
      let desc = "";
      if (url.endsWith(",")) {
        url = url.replace(/,+$/, "");
        i = j;
      } else {
        let k = j;
        while (k < s.length && s[k] !== ",") k++;
        desc = s.slice(j, k).trim();
        i = k + 1;
      }
      if (url) out.push({ url, desc });
    }
    return out;
  }

  // The biggest candidate of one or more `srcset`s, as a full address.
  function largestFromSrcset(srcsets, base) {
    let best = null;
    let bestSize = -1;
    for (const s of [].concat(srcsets || [])) {
      if (!s) continue;
      for (const { url, desc } of splitSrcset(s)) {
        let size = 1;
        const w = desc.match(/^(\d+(?:\.\d+)?)w$/);
        const x = desc.match(/^(\d+(?:\.\d+)?)x$/);
        if (w) size = parseFloat(w[1]);
        else if (x) size = parseFloat(x[1]) * 1000;
        if (size > bestSize) {
          bestSize = size;
          best = url;
        }
      }
    }
    if (!best) return null;
    try {
      return new URL(best, base).href;
    } catch {
      return null;
    }
  }

  // Who posted what a page shows, from its address alone:
  // `{ author, site, post }`, or null when the address does not say.
  function authorFromUrl(href) {
    let u;
    try {
      u = new URL(href);
    } catch {
      return null;
    }
    const host = u.hostname.replace(/^(www|mobile|m)\./, "");
    const parts = u.pathname.split("/").filter(Boolean);
    if (host === "x.com" || host === "twitter.com") {
      if (parts.length >= 3 && parts[1] === "status" && isXUser(parts[0]) && /^\d+$/.test(parts[2])) {
        return { author: parts[0], site: "X", post: `https://x.com/${parts[0]}/status/${parts[2]}` };
      }
      return null;
    }
    if (host === "instagram.com") {
      if (parts.length >= 3 && ["p", "reel", "reels", "tv"].includes(parts[1]) && isIgUser(parts[0])) {
        return { author: parts[0], site: "Instagram", post: `https://www.instagram.com/${parts[0]}/${parts[1]}/${parts[2]}/` };
      }
      return null;
    }
    if (host === "bsky.app") {
      if (parts[0] === "profile" && parts[2] === "post" && parts[1]) {
        const author = bskyHandle(parts[1]);
        return author ? { author, site: "Bluesky", post: `https://bsky.app/profile/${parts[1]}/post/${parts[3] || ""}` } : null;
      }
      return null;
    }
    if (host === "deviantart.com") {
      if (parts.length >= 3 && parts[1] === "art") {
        return { author: parts[0], site: "DeviantArt", post: `https://www.deviantart.com/${parts.slice(0, 3).join("/")}` };
      }
      return null;
    }
    const tumblr = host.match(/^([a-z0-9-]+)\.tumblr\.com$/);
    if (tumblr && !["www", "assets", "media", "api"].includes(tumblr[1]) && !/^\d+$/.test(tumblr[1])) {
      return { author: tumblr[1], site: "Tumblr", post: parts[0] === "post" ? `${u.origin}/${parts.slice(0, 2).join("/")}` : "" };
    }
    if (host === "tumblr.com" && parts.length >= 2 && /^\d+$/.test(parts[1]) && /^[a-z0-9-]+$/.test(parts[0])) {
      return { author: parts[0], site: "Tumblr", post: `https://www.tumblr.com/${parts[0]}/${parts[1]}` };
    }
    const artstation = host.match(/^([a-z0-9_-]+)\.artstation\.com$/);
    if (artstation && !["www", "cdna", "cdnb", "cdn", "magazine", "help"].includes(artstation[1])) {
      return { author: artstation[1], site: "ArtStation", post: "" };
    }
    return null;
  }

  // An X post's author and address from its link ("/name/status/123").
  function xPostFromHref(href, base) {
    let u;
    try {
      u = new URL(href, base);
    } catch {
      return null;
    }
    const m = u.pathname.match(/^\/([^/]+)\/status\/(\d+)/);
    return m && isXUser(m[1]) ? { author: m[1], post: `https://x.com/${m[1]}/status/${m[2]}` } : null;
  }

  // A file name from an address: its last part, if it has one.
  function nameFromUrl(url) {
    try {
      const u = new URL(url);
      if (u.protocol === "data:" || u.protocol === "blob:") return "";
      const last = decodeURIComponent(u.pathname.split("/").filter(Boolean).pop() || "");
      return last.replace(/:\w+$/, "");
    } catch {
      return "";
    }
  }

  // Pages that show many posts: their address is no use for downloading
  // one video from them.
  function isFeedUrl(href) {
    let u;
    try {
      u = new URL(href);
    } catch {
      return true;
    }
    const host = u.hostname.replace(/^(www|mobile|m)\./, "");
    const parts = u.pathname.split("/").filter(Boolean);
    if (host === "x.com" || host === "twitter.com") return !(parts.length >= 3 && parts[1] === "status");
    if (host === "instagram.com") return !parts.some((p) => ["p", "reel", "reels", "tv"].includes(p)) || (parts[0] === "reels" && parts.length < 2);
    if (host === "bsky.app") return !(parts[0] === "profile" && parts[2] === "post");
    if (host === "facebook.com") return !parts.some((p) => ["videos", "reel", "watch", "posts"].includes(p)) && !u.searchParams.has("v");
    if (host === "youtube.com") return !(u.pathname === "/watch" || parts[0] === "shorts");
    if (host === "tiktok.com") return !parts.includes("video");
    if (host === "reddit.com") return !parts.includes("comments");
    if (host === "pinterest.com" || /\.pinterest\./.test(host)) return parts[0] !== "pin";
    return parts.length === 0;
  }

  // Cookies (as the browser's cookies API gives them) in the Netscape
  // format yt-dlp reads.
  function netscapeCookies(list) {
    const lines = ["# Netscape HTTP Cookie File"];
    for (const c of list || []) {
      if (!c || !c.name || /[\t\n\r]/.test(`${c.name}${c.value}${c.domain}${c.path}`)) continue;
      const domain = c.hostOnly ? c.domain.replace(/^\./, "") : c.domain.startsWith(".") ? c.domain : `.${c.domain}`;
      const sub = c.hostOnly ? "FALSE" : "TRUE";
      const expires = c.session || !c.expirationDate ? 0 : Math.floor(c.expirationDate);
      lines.push([c.httpOnly ? `#HttpOnly_${domain}` : domain, sub, c.path || "/", c.secure ? "TRUE" : "FALSE", expires, c.name, c.value].join("\t"));
    }
    return lines.join("\n") + "\n";
  }

  // A Google result link's real address: Google wraps some in
  // /url?q=… (or url=, imgrefurl= for picture results).
  function unwrapGoogle(href) {
    let u;
    try {
      u = new URL(href);
    } catch {
      return href;
    }
    if (/(^|\.)google\.[a-z.]+$/.test(u.hostname) && (u.pathname === "/url" || u.pathname === "/imgres")) {
      return u.searchParams.get("q") || u.searchParams.get("url") || u.searchParams.get("imgrefurl") || href;
    }
    return href;
  }

  const NOT_ARTSTATION_USERS = new Set([
    "artwork", "projects", "search", "learning", "marketplace", "prints", "jobs", "blogs", "challenges", "contests", "channels", "about",
    "community", "schools", "studios", "users", "magazine", "a", "p", "ap", "api", "embed", "registration", "subscribe", "settings",
    "notifications", "messages", "following", "guides", "podcast", "cart", "orders", "library", "trending", "latest", "featured",
    "explore", "home", "feed", "pro", "pricing", "contact", "artists", "shop", "store",
  ]);
  const NOT_CARA_USERS = new Set([
    "post", "posts", "explore", "search", "home", "blog", "jobs", "job", "coffee", "login", "logout", "signup", "register", "ai-policy",
    "settings", "notifications", "messages", "bookmarks", "about", "terms", "privacy", "faq", "contact", "support", "api", "icons",
    "production", "reset-password", "verify", "onboarding",
  ]);
  const NOT_DEVIANT_USERS = new Set(["tag", "search", "watch", "notifications", "settings", "daily-deviations", "topic", "popular", "users", "core-membership", "shop", "about"]);

  // An ArtStation artwork's id, from its address, or "".
  function artstationWork(href) {
    const m = /^https?:\/\/(?:www\.)?artstation\.com\/(?:artwork|projects)\/([A-Za-z0-9]{3,20})(?:[/?#]|$)/.exec(href || "");
    return m ? m[1] : "";
  }

  // Who made an ArtStation artwork, from what the site answers about it
  // (/projects/<id>.json): the handle, which its pages mostly don't show.
  function artstationUser(json) {
    try {
      const name = JSON.parse(json).user.username;
      return /^[A-Za-z0-9_-]{1,64}$/.test(name) ? name : "";
    } catch {
      return "";
    }
  }

  // A Cara post's id, from its address or one of its pictures', or "".
  function caraPost(href) {
    const m = /^https?:\/\/(?:www\.|images\.)?cara\.app\/(?:production\/posts|post)\/([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})(?:[/?#]|$)/i.exec(href || "");
    return m ? m[1].toLowerCase() : "";
  }

  // Who posted a Cara picture, when its file is named for them, as most
  // covers are ("<handle>-<21 letters>-post-cover-image.jpeg"), or "".
  function caraFileUser(href) {
    const m = caraPost(href) && /\/([A-Za-z0-9._-]{1,64})-[A-Za-z0-9_-]{21}-post-cover-image\.\w+(?:[?#]|$)/.exec(href);
    return m ? m[1] : "";
  }

  // Who posted a Cara post, from its page's title: "Name (@handle) | Cara
  // - …". The last "(@…)", as a name may hold one too.
  function caraUser(html) {
    const m = /<title[^>]*>[^<]*\(@([A-Za-z0-9._-]{1,64})\)\s*\|\s*Cara\b/i.exec(html || "");
    return m ? m[1] : "";
  }

  // Whose own pictures the page at `href` shows (an ArtStation or Cara
  // profile): `{ author, site, post }`, or null — also for the tabs of a
  // profile that show others' (likes, collections).
  function ownerOfPage(href) {
    const who = authorFromLink(href, "");
    if (!who || !["ArtStation", "Cara"].includes(who.site)) return null;
    const tab = (new URL(href).pathname.split("/").filter(Boolean)[1] || "").toLowerCase();
    const own = who.site === "Cara" ? ["", "portfolio"] : ["", "albums", "profile"];
    return own.includes(tab) ? who : null;
  }

  // Who a result link (on Google Lens, or any page) points at: a post's
  // author, or a profile's owner. `text` is the link's own text, for
  // links whose address names no one (Instagram's /p/…).
  // `{ author, site, post }` or null.
  function authorFromLink(href, text) {
    href = unwrapGoogle(href);
    const post = authorFromUrl(href);
    if (post) return post;
    let u;
    try {
      u = new URL(href);
    } catch {
      return null;
    }
    const host = u.hostname.replace(/^(www|mobile|m)\./, "");
    const parts = u.pathname.split("/").filter(Boolean);
    const profile = (author, site) => ({ author, site, post: "" });
    if (host === "x.com" || host === "twitter.com") {
      if (parts.length >= 1 && isXUser(parts[0]) && (parts.length === 1 || ["media", "with_replies", "likes", "highlights", "photo"].includes(parts[1]))) return profile(parts[0], "X");
      return null;
    }
    if (host === "instagram.com") {
      if (parts.length >= 1 && isIgUser(parts[0]) && (parts.length === 1 || ["reels", "tagged", "saved"].includes(parts[1]))) return profile(parts[0], "Instagram");
      if (["p", "reel", "reels", "tv"].includes(parts[0])) {
        // "kaizin.art on Instagram: …", "Name (@kaizin.art) • Instagram photos…"
        const t = (text || "").trim();
        const at = t.match(/@([A-Za-z0-9._]{1,30})/);
        const on = t.match(/^([A-Za-z0-9._]{1,30}) on Instagram/);
        const name = (at && at[1]) || (on && on[1]);
        if (name && isIgUser(name)) return { author: name, site: "Instagram", post: u.origin + u.pathname };
      }
      return null;
    }
    if (host === "bsky.app") {
      const author = parts[0] === "profile" && parts[1] ? bskyHandle(parts[1]) : "";
      return author ? profile(author, "Bluesky") : null;
    }
    if (host === "deviantart.com") {
      if (parts.length === 1 && /^[A-Za-z0-9-]{1,40}$/.test(parts[0]) && !NOT_DEVIANT_USERS.has(parts[0].toLowerCase())) return profile(parts[0], "DeviantArt");
      return null;
    }
    if (host === "artstation.com") {
      if (parts.length >= 1 && /^[A-Za-z0-9_-]{1,40}$/.test(parts[0]) && !NOT_ARTSTATION_USERS.has(parts[0].toLowerCase())) return profile(parts[0], "ArtStation");
      return null;
    }
    if (host === "cara.app") {
      if (parts.length >= 1 && /^[A-Za-z0-9._-]{1,64}$/.test(parts[0]) && !NOT_CARA_USERS.has(parts[0].toLowerCase())) return profile(parts[0], "Cara");
      return null;
    }
    if (host === "behance.net") {
      if (parts.length >= 1 && /^[A-Za-z0-9_-]{1,40}$/.test(parts[0]) && !["gallery", "search", "galleries", "joblist", "hire", "assets"].includes(parts[0].toLowerCase())) return profile(parts[0], "Behance");
      return null;
    }
    return null;
  }

  // A name the user highlighted, as a tag: the @handle in it, or its
  // words joined by hyphens.
  function handleFromText(text) {
    const t = (text || "").trim();
    const at = t.match(/@([A-Za-z0-9._-]{1,64})/);
    if (at) return at[1];
    return t.replace(/[^\p{L}\p{N}._\s-]/gu, "").trim().split(/\s+/).filter(Boolean).join("-").slice(0, 64);
  }

  // Who a post's text credits for the art ("art by @x", "🎨: @x",
  // "credit: @x", "(by @x)"): their handle, or "" — never the poster
  // (`poster`) itself. For accounts that post others' art.
  function creditIn(text, poster) {
    const t = String(text || "");
    const h = "@([A-Za-z0-9._]{1,30})";
    const pats = [
      new RegExp(`(?:art(?:work)?|drawn|drawing|illustrat(?:ion|ed)|illust|paint(?:ed|ing)|sketch(?:ed)?|made|created|artist)\\s*(?:by|:|：|-|–|—)\\s*${h}`, "iu"),
      new RegExp(`(?:credits?|cr|source|src|🎨|🖌\\uFE0F?|✏\\uFE0F?|✍\\uFE0F?|🖍\\uFE0F?)\\s*[:：\\-–—]?\\s*(?:by\\s*)?${h}`, "iu"),
      new RegExp(`\\(\\s*by\\s*${h}\\s*\\)`, "iu"),
      new RegExp(`(?:^|\\s)by\\s+${h}`, "iu"),
    ];
    const not = String(poster || "").replace(/^@/, "").toLowerCase();
    for (const re of pats) {
      const m = t.match(re);
      if (!m) continue;
      const handle = m[1].replace(/\.+$/, "");
      if (handle && handle.toLowerCase() !== not) return handle;
    }
    return "";
  }

  // The text highlighted in `doc`: in a text box (not a password's) if
  // one has the keyboard, else on the page. "" for none.
  function selectionText(doc) {
    const el = doc.activeElement;
    if (el && /^(INPUT|TEXTAREA)$/.test(el.tagName) && el.type !== "password") {
      try {
        if (typeof el.selectionStart === "number" && el.selectionEnd > el.selectionStart) {
          return el.value.slice(el.selectionStart, el.selectionEnd).trim();
        }
      } catch {
        /* a box that has no selection to read */
      }
    }
    const sel = doc.defaultView && doc.defaultView.getSelection();
    return String(sel || "").trim();
  }

  // ---- Keys -----------------------------------------------------------

  // What a key can do: on what is under the pointer ("pointer", with the
  // mode content.js's `sendAll` takes), or on the page. `key`: the
  // default, empty for none.
  // "who": the artist of what is under the pointer (a post, a link to
  // them, their page); "text": the highlighted text.
  // "slide-1" … "slide-9", the number keys: to the slide that has that
  // number (`slots` in storage), whatever "Send to" says.
  const KEY_ACTIONS = [
    { id: "send", label: "Send what's under the pointer", where: "pointer", mode: "send", key: "Alt+Shift+D" },
    { id: "send-tagged", label: "Send what's under the pointer, tagged with who posted it", where: "pointer", mode: "tagged", key: "Alt+Shift+F" },
    { id: "post", label: "Send all pictures of the post under the pointer", where: "pointer", mode: "post", key: "" },
    { id: "post-tagged", label: "Send all pictures of the post under the pointer, tagged with who posted it", where: "pointer", mode: "post-tagged", key: "" },
    { id: "frame", label: "Send the frame of the video under the pointer", where: "pointer", mode: "frame", key: "" },
    { id: "record", label: "Record the video under the pointer as it plays", where: "pointer", mode: "record", key: "" },
    { id: "artist", label: "Find the artist of the picture under the pointer, then send", where: "pointer", mode: "artist", key: "" },
    { id: "look", label: "Look for the picture under the pointer in my slides", where: "pointer", mode: "look", key: "" },
    { id: "who", label: "Is this artist on my slides? (the post, link or page under the pointer, or a highlighted name)", where: "who", key: "Alt+Shift+W" },
    { id: "pick", label: "Pick media to send", where: "page", key: "Alt+Shift+S" },
    { id: "grid", label: "All media on this page", where: "page", key: "Alt+Shift+A" },
    { id: "shot", label: "Screenshot an area of the page and send it", where: "page", key: "Alt+Shift+C" },
    { id: "shot-again", label: "Screenshot the same area again (a paused video's next frame…)", where: "page", key: "" },
    { id: "text", label: "Send the highlighted text as a label", where: "text", key: "Alt+Shift+X" },
    { id: "clipboard", label: "Send what's on the clipboard (a picture or text)", where: "page", key: "Alt+Shift+V" },
    { id: "tags", label: "Tags for what you send", where: "page", key: "" },
    // While Find artist looks a picture up: the highlighted name, else the
    // link under the pointer.
    { id: "tag-artist", label: "Tag as the artist (Find artist): the highlighted name, or the link under the pointer", where: "link", key: "Alt+Shift+T" },
    { id: "same-artist", label: "Same as the last artist (Find artist)", where: "page", key: "" },
    ...Array.from({ length: 9 }, (_, i) => ({
      id: `slide-${i + 1}`,
      label: `Send what's under the pointer to number key ${i + 1}'s slide, tagged with who posted it`,
      where: "pointer",
      mode: "tagged",
      slot: i + 1,
      key: `Alt+Shift+${i + 1}`,
    })),
  ];

  // ---- Slides ---------------------------------------------------------

  // A slide (`{ index, name }`) as the app calls it: "Slide 14 · hands".
  function slideTitle(s) {
    return `Slide ${s.index + 1}${s.name ? ` · ${s.name}` : ""}`;
  }

  // The slides to offer for what was typed, eight at most: by number or
  // name — the number itself first, then names that start with it. With
  // nothing typed, `recent` (the open one, then the last visited).
  function matchSlides(all, recent, typed) {
    const q = String(typed || "").trim().toLowerCase().replace(/^slide\s+(?=\d)/, "");
    if (!q) return recent.slice(0, 8);
    const rank = (s) => {
      const name = (s.name || "").toLowerCase();
      if (String(s.index + 1) === q) return 0;
      if (name.startsWith(q)) return 1;
      if (name.includes(q)) return 2;
      return String(s.index + 1).startsWith(q) ? 3 : 4;
    };
    return all.map((s) => [rank(s), s]).filter(([r]) => r < 4).sort((a, b) => a[0] - b[0]).slice(0, 8).map(([, s]) => s);
  }

  // A tag's letters and digits alone, to compare it whatever its case,
  // dots and dashes.
  function fold(t) {
    return String(t || "").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");
  }

  // "#kaizin_art", "#a #b", "#a #b +2": tags in a button or a note.
  function tagWords(tags) {
    const more = tags.length > 2 ? ` +${tags.length - 2}` : "";
    return tags.slice(0, 2).map((t) => `#${t}`).join(" ") + more;
  }

  // How a picture's copies are tagged (`ways`: a list of artists' tags for
  // each way) when none of them is by `names`, spelled one way or another
  // (who it would be tagged with now); none when one is.
  function otherTags(ways, names) {
    const same = new Set(names.map(fold).filter(Boolean));
    return ways.some((way) => way.some((t) => same.has(fold(t)))) ? [] : ways;
  }

  function defaultKeys() {
    return Object.fromEntries(KEY_ACTIONS.map((a) => [a.id, a.key]));
  }

  // The keys in use: the ones the user saved, and the defaults of actions
  // they never set (new ones) unless the user gave that key to another.
  function mergeKeys(saved) {
    const keys = defaultKeys();
    if (!saved) return keys;
    const taken = new Set(Object.values(saved).filter(Boolean));
    for (const id of Object.keys(keys)) {
      if (Object.prototype.hasOwnProperty.call(saved, id)) keys[id] = saved[id] || "";
      else if (taken.has(keys[id])) keys[id] = "";
    }
    return keys;
  }

  // A key by where it is on the keyboard (so Shift or another layout
  // doesn't change its name): "D", "7", "Num7", "F2", "Space", "ArrowUp"…
  function keyName(code) {
    let m;
    if ((m = /^Key([A-Z])$/.exec(code))) return m[1];
    if ((m = /^Digit(\d)$/.exec(code))) return m[1];
    if ((m = /^Numpad(\d)$/.exec(code))) return `Num${m[1]}`;
    return code;
  }

  // A key press as "Ctrl+Alt+Shift+Meta+Key" (those that are held), or ""
  // for a modifier on its own.
  function keyCombo(e) {
    if (!e || !e.code || /^(Shift|Control|Alt|Meta|OS)(Left|Right)?$/.test(e.code)) return "";
    const parts = [];
    if (e.ctrlKey) parts.push("Ctrl");
    if (e.altKey) parts.push("Alt");
    if (e.shiftKey) parts.push("Shift");
    if (e.metaKey) parts.push("Meta");
    parts.push(keyName(e.code));
    return parts.join("+");
  }

  // Keys the browser keeps for itself (a page never sees them), or that
  // every page needs as they are.
  const RESERVED = new Set([
    "Ctrl+T", "Ctrl+W", "Ctrl+N", "Ctrl+Shift+N", "Ctrl+Shift+T", "Ctrl+Shift+W", "Ctrl+Tab", "Ctrl+Shift+Tab", "Ctrl+L",
    "Ctrl+R", "Ctrl+Shift+R", "F5", "Ctrl+F5", "F11", "F12", "Ctrl+Shift+I", "Ctrl+Shift+J", "Alt+F4", "Ctrl+Q",
    "Ctrl+C", "Ctrl+V", "Ctrl+X", "Ctrl+Z", "Ctrl+Y", "Ctrl+A", "Ctrl+F", "Ctrl+P", "Ctrl+S", "Ctrl+D", "Ctrl+H", "Ctrl+J",
    "Escape", "Tab", "Shift+Tab", "Enter", "Backspace", "Delete", "Space", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
  ]);

  // Whether `combo` can be a key: `{ ok, note }`, `note` saying why not,
  // or what to keep in mind.
  function keyCheck(combo) {
    if (!combo) return { ok: true, note: "" };
    if (RESERVED.has(combo)) return { ok: false, note: `${combo} belongs to the browser or every page — pick another` };
    if (!/(^|\+)(Ctrl|Alt|Meta)\+/.test(combo)) {
      return { ok: true, note: `${combo} works only while you aren't typing, and the site may use it too` };
    }
    return { ok: true, note: "" };
  }

  // ---- Blurry stand-ins ---------------------------------------------------

  // Where sites keep a picture's real address until it is loaded, while its
  // `src` is a small blurry stand-in (or a blank one).
  const LAZY_SETS = ["data-srcset", "data-lazy-srcset", "data-original-set"];
  const LAZY_SRCS = [
    "data-src", "data-lazy-src", "data-original", "data-lazy", "data-actualsrc", "data-hi-res-src", "data-full-src", "data-fullsrc",
    "data-large-file", "data-orig-file", "data-large_image",
  ];

  // The addresses a picture's lazy-load attributes give, best first.
  // `attr(name)` reads one of its attributes (null without it), `sets` are
  // more `srcset`s of it; `base`: the page's address.
  function lazyUrls(attr, base, sets = []) {
    const best = largestFromSrcset([...LAZY_SETS.map(attr), ...sets], base);
    const out = best ? [best] : [];
    for (const name of LAZY_SRCS) {
      const v = (attr(name) || "").trim();
      // An address, not a flag or a number some other script keeps there.
      if (!/^(https?:)?\/\/|^\.{0,2}\/|^[^\s:]+\.(jpe?g|png|webp|gif|avif|bmp)(\?|$)/i.test(v)) continue;
      try {
        out.push(new URL(v, base).href);
      } catch {
        /* a broken address */
      }
    }
    return [...new Set(out.filter((u) => /^https?:/i.test(u)))];
  }

  // Whether a picture `w` × `h` is shown at least twice its size in `box`
  // (`{ w, h }`, in page pixels): it looks blurry, as a stand-in does.
  function stretched(w, h, box) {
    return !!box && w > 0 && h > 0 && Math.min(box.w / w, box.h / h) >= 2;
  }

  // ---- Trying again ------------------------------------------------------

  // How long after each failed try the next one comes.
  const RETRY_WAITS = [1000, 2500, 5000];

  // What `attempt` came to: `{ ok, … }` or `{ ok: false, error, retry }`.
  // While it fails for a reason that may pass (`retry`), or never answers
  // (the browser stopped the extension's background under it), it is tried
  // again. `attempt` is told whether another try follows if it fails;
  // `again(error, n, of)` hears, before each wait, that try `n` of `of` is
  // next.
  async function keepTrying(attempt, { again = () => {}, waits = RETRY_WAITS } = {}) {
    const of = waits.length + 1;
    for (let n = 1; ; n++) {
      const r = (await (async () => attempt(n < of))().catch(() => null)) || { ok: false, error: "The browser stopped the extension while it was sending", retry: true };
      if (r.ok || !r.retry) return r;
      if (n === of) return { ...r, error: of > 1 ? `${r.error} — tried ${of} times` : r.error };
      again(r.error, n + 1, of);
      await new Promise((done) => setTimeout(done, waits[n - 1]));
    }
  }

  const api = {
    biggerUrls, splitSrcset, largestFromSrcset, authorFromUrl, xPostFromHref, isIgUser, isXUser, bskyHandle, nameFromUrl,
    isFeedUrl, netscapeCookies, unwrapGoogle, authorFromLink, artstationWork, artstationUser, caraPost, caraFileUser, caraUser, ownerOfPage, handleFromText, selectionText, creditIn,
    KEY_ACTIONS, defaultKeys, mergeKeys, keyName, keyCombo, keyCheck, slideTitle, matchSlides, fold, tagWords, otherTags, keepTrying, lazyUrls, stretched,
  };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.OSNSites = api;
})(typeof globalThis !== "undefined" ? globalThis : this);
