// The extension's background: the right-click menu, the picker's key and
// button, fetching what is to be sent, and sending it to On-Screen Notes
// on this computer (http://127.0.0.1:<port>). The app must have let the
// extension in once: `connect` asks it, and keeps the token it gives.
// Firefox runs this as an event page, Chrome as a service worker.
"use strict";

const api = globalThis.browser ?? globalThis.chrome;
const DEFAULT_PORT = 47823;
// What On-Screen Notes reads as is; other picture types become PNG first.
const APP_TYPES = new Set(["image/png", "image/jpeg", "image/webp", "image/bmp", "image/gif", "video/mp4", "video/webm", "video/quicktime", "video/x-matroska"]);
const NOT_RUNNING = "On-Screen Notes isn't running — or \"Receive from the browser\" is off in its settings";
const STREAM = "This video plays as a stream — right-click it → Record video as it plays";
// A site that hasn't started answering after this long, or sends nothing
// more for the second, isn't answering.
const FIRST_BYTE_MS = 60_000;
const STALL_MS = 30_000;
// Where "Find artist" uploads a picture: Google's start page with the
// Lens dialog open.
const LENS_URL = "https://www.google.com/?olud";

// ---- Menus, key and button --------------------------------------------

// What the right-click menu does to what is under the click: the mode
// content.js's `sendAll` takes ("post": every picture of the post).
const ACTIONS = [
  ["osn-send", "Send to On-Screen Notes", "send"],
  ["osn-tagged", "Send, tagged with who posted it", "tagged"],
  ["osn-post", "Send all pictures in this post", "post"],
  ["osn-frame", "Send this video frame", "frame"],
  ["osn-record", "Record video as it plays", "record"],
  ["osn-artist", "Find the artist, then send…", "artist"],
  ["osn-look", "Look in my slides", "look"],
];
// Slides offered to send to, besides "the open one".
const SLIDE_ITEMS = 10;
// Number keys that each send to a slide of their own.
const SLOTS = 9;

function setupMenus() {
  Promise.resolve(api.contextMenus.removeAll())
    .catch(() => {})
    .then(() => {
      for (const [id, title] of ACTIONS) api.contextMenus.create({ id, title, contexts: ["all"] });
      api.contextMenus.create({ id: "osn-who", title: "Is this artist on my slides?", contexts: ["all"] });
      api.contextMenus.create({ id: "osn-teach", title: "This is the artist here (remember for this site)", contexts: ["page", "link", "selection"] });
      api.contextMenus.create({ id: "osn-pick", title: "Pick media to send…", contexts: ["all"] });
      api.contextMenus.create({ id: "osn-grid", title: "All media on this page…", contexts: ["all"] });
      api.contextMenus.create({ id: "osn-shot", title: "Screenshot an area…", contexts: ["all"] });
      api.contextMenus.create({ id: "osn-text", title: "Send highlighted text", contexts: ["selection"] });
      api.contextMenus.create({ id: "osn-clipboard", title: "Send what's on the clipboard", contexts: ["all"] });
      api.contextMenus.create({ id: "osn-sep", type: "separator", contexts: ["all"] });
      api.contextMenus.create({ id: "osn-slides", title: "Send to: the open slide", contexts: ["all"] });
      api.contextMenus.create({ id: "osn-slide-open", parentId: "osn-slides", type: "radio", title: "The open slide", checked: true, contexts: ["all"] });
      for (let k = 0; k < SLIDE_ITEMS; k++) {
        api.contextMenus.create({ id: `osn-slide-${k}`, parentId: "osn-slides", type: "radio", title: "…", visible: false, contexts: ["all"] });
      }
      api.contextMenus.create({ id: "osn-keys-sep", parentId: "osn-slides", type: "separator", contexts: ["all"] });
      api.contextMenus.create({ id: "osn-slots", parentId: "osn-slides", title: "Number keys", contexts: ["all"] });
      for (let n = 1; n <= SLOTS; n++) api.contextMenus.create({ id: `osn-slot-${n}`, parentId: "osn-slots", title: `${n}: not set…`, contexts: ["all"] });
      api.contextMenus.create({ id: "osn-tags", title: "Tags for what you send…", contexts: ["all"] });
      // Only while "Find artist" is looking a picture up.
      api.contextMenus.create({ id: "osn-lens-tag", title: "Tag as the artist → On-Screen Notes", contexts: ["link", "selection"], visible: false });
      lensLoad().then((l) => setLensMenu(!!l));
      refreshSlides();
      refreshTagsTitle();
    });
}
api.runtime.onInstalled.addListener(setupMenus);
api.runtime.onStartup.addListener(setupMenus);

api.contextMenus.onClicked.addListener((info, tab) => {
  if (!tab) return;
  const id = String(info.menuItemId);
  const action = ACTIONS.find((a) => a[0] === id);
  if (action) sendFromMenu(info, tab, action[2]);
  else if (id === "osn-pick") togglePicker(tab);
  else if (id === "osn-grid") toggleGrid(tab);
  else if (id === "osn-who") whoAt(tab, info.frameId ?? 0, true);
  else if (id === "osn-teach") teachAt(tab, info.frameId ?? 0);
  else if (id === "osn-shot") toggleShot(tab);
  else if (id === "osn-text") sendSelected(tab, info);
  else if (id === "osn-clipboard") sendClipboard(tab);
  else if (id === "osn-tags") askTags(tab);
  else if (id === "osn-lens-tag") tagFromMenu(info, tab);
  else if (id.startsWith("osn-slide-")) pickSlide(id);
  else if (id.startsWith("osn-slot-")) askSlot(tab, Number(id.slice("osn-slot-".length)));
});

// The browser's own shortcuts (set in its settings, none by default):
// every key action is one, named by its id. They work even while the
// address bar has the keyboard; the keys set in the options work on pages.
api.commands.onCommand.addListener(async (command, tab) => {
  if (!tab) [tab] = await api.tabs.query({ active: true, currentWindow: true });
  if (tab) keyAction(command, tab);
});

// Do key action `id` (`OSNSites.KEY_ACTIONS`) in `tab`.
function keyAction(id, tab) {
  const action = globalThis.OSNSites.KEY_ACTIONS.find((a) => a.id === id);
  if (!action) return;
  if (action.where === "pointer") sendHovered(tab, action.mode, action.slot);
  else if (action.where === "link") tagHovered(tab);
  else if (action.where === "who") whoAt(tab, 0, false);
  else if (action.where === "text") sendSelected(tab, {});
  else if (id === "pick") togglePicker(tab);
  else if (id === "grid") toggleGrid(tab);
  else if (id === "shot") toggleShot(tab);
  else if (id === "shot-again") shotAgain(tab);
  else if (id === "clipboard") sendClipboard(tab);
  else if (id === "tags") askTags(tab);
  else if (id === "same-artist") {
    lensSame().then((r) => {
      if (r && !r.ok) toast(tab, r.error, "error");
    });
  }
}

// The slides to offer change in the app: asked again when the browser
// comes back to the front, or another tab is.
api.tabs.onActivated.addListener(() => refreshSlides());
api.windows.onFocusChanged.addListener((w) => {
  if (w !== api.windows.WINDOW_ID_NONE) refreshSlides();
});
if (api.menus && api.menus.onShown) {
  // Firefox: just before the menu shows.
  api.menus.onShown.addListener(async () => {
    await refreshSlides();
    api.menus.refresh();
  });
}

api.action.onClicked.addListener((tab) => togglePicker(tab));

api.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  if (!msg || typeof msg.type !== "string") return;
  if (msg.type === "osn-send") {
    send(msg.desc, sender.tab).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-connect") {
    connect().then(
      () => sendResponse({ ok: true }),
      (e) => sendResponse({ ok: false, error: e.message }),
    );
    return true;
  }
  if (msg.type === "osn-status") {
    appStatus().then(sendResponse);
    return true;
  }
  if (msg.type === "osn-link") {
    sendLink(msg.desc, msg.link, sender.tab).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-relay-toast") {
    // A button whose action runs in the frame it came from (`back`).
    const actions = (msg.actions || []).map((a) => (a.back ? { label: a.label, msg: { type: "osn-run", frameId: sender.frameId, back: a.back } } : a));
    toast(sender.tab, msg.text, msg.kind, actions, msg.pics || [], msg.id || "");
    return;
  }
  if (msg.type === "osn-run") {
    if (sender.tab) api.tabs.sendMessage(sender.tab.id, { type: "osn-run", back: msg.back }, { frameId: msg.frameId }).catch(() => {});
    return;
  }
  if (msg.type === "osn-job-again") {
    if (sender.tab) sendAgainHere(msg.go || [], msg.title || "", sender.tab);
    return;
  }
  if (msg.type === "osn-send-again") {
    if (sender.tab) sendFromHere(msg.desc, sender.tab, msg.pics || []);
    return;
  }
  if (msg.type === "osn-artists") {
    artistsInfo(msg.names || [], !!msg.quiet).then(
      (artists) => sendResponse({ ok: true, artists }),
      (e) => sendResponse({ ok: false, error: e?.message || String(e) }),
    );
    return true;
  }
  if (msg.type === "osn-never") {
    if (sender.tab && !msg.quiet) toast(sender.tab, `Telling On-Screen Notes about @${msg.author}…`, "");
    setNever(msg.author, msg.never !== false, !!msg.undo).then((r) => {
      if (sender.tab && !msg.quiet) toast(sender.tab, r.ok ? r.message : r.error, r.ok ? "ok" : "error");
      sendResponse(r);
    });
    return true;
  }
  if (msg.type === "osn-never-list") {
    appRequest("POST", "/v1/artists", { headers: { "X-OSN-Names": "" } }).then(
      (j) => sendResponse({ ok: true, never: j.never || [] }),
      (e) => sendResponse({ ok: false, error: e?.message || String(e) }),
    );
    return true;
  }
  if (msg.type.startsWith("osn-lens-")) {
    lensMessage(msg, sender).then(sendResponse, (e) => sendResponse({ ok: false, error: e?.message || String(e) }));
    return true;
  }
  if (msg.type === "osn-key-action") {
    if (sender.tab) keyAction(msg.action, sender.tab);
    return;
  }
  if (msg.type === "osn-tag-artist") {
    // The "Tag as the artist" key, pressed on a page (maybe in a frame).
    if (sender.tab) tagWith(msg, sender.tab, true);
    return;
  }
  if (msg.type === "osn-open-shortcuts") {
    openShortcuts().then(sendResponse);
    return true;
  }
  if (msg.type === "osn-check") {
    checkPicture(msg.desc, msg.quiet !== false).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-tag-copies") {
    // `author`: a name typed in a note's box, over who posted it.
    tagCopies(msg.author ? { ...msg.desc, author: String(msg.author).replace(/^[@#]+/, "") } : msg.desc).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-look") {
    lookFor(msg.desc, sender.tab).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-send-shot") {
    shoot(msg.desc, sender.tab).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-send-text") {
    sendText(msg.text, msg.page, sender.tab).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-check-artist") {
    checkArtist(msg.author, msg.open !== false).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-link-artist") {
    linkArtist(msg.author, msg.tag).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-artist-tags") {
    artistTags().then(sendResponse);
    return true;
  }
  if (msg.type === "osn-target") {
    targetState(msg.slot || 0).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-slides") {
    slideList().then(sendResponse);
    return true;
  }
  if (msg.type === "osn-set-slot") {
    setSlot(msg.slot, msg.slide, msg.by).then(sendResponse);
    return true;
  }
  if (msg.type === "osn-ask-slot") {
    if (sender.tab) askSlot(sender.tab, msg.slot);
    return;
  }
  if (msg.type === "osn-send-to-open") {
    api.storage.local.set({ target: null }).then(refreshSlides);
    if (sender.tab) toast(sender.tab, "What you send goes to the open slide again", "ok");
    return;
  }
  if (msg.type === "osn-tag-typed") {
    tagTyped(msg.items || [], msg.author).then(sendResponse);
    return true;
  }
});

// A file from a content script, in pieces (a recording, or a video file
// kept in the page): put together, then sent like a fetched one.
api.runtime.onConnect.addListener((port) => {
  if (port.name !== "osn-upload") return;
  let desc = null;
  let type = "";
  const parts = [];
  port.onMessage.addListener(async (msg) => {
    if (msg.start) {
      desc = msg.start;
      type = msg.type || "";
    } else if (msg.chunk) {
      parts.push(base64ToBytes(msg.chunk));
    } else if (msg.end) {
      const blob = new Blob(parts, { type });
      parts.length = 0;
      const r = await send(desc, port.sender && port.sender.tab, blob);
      try {
        port.postMessage({ done: r });
      } catch {
        /* the page went away */
      }
    }
  });
});

// ---- Sends handed over whole ---------------------------------------------
// A page hands a send over as soon as it is asked for (an `osn-job` port):
// first the pictures as it described them (`start`), then, once it has
// asked what it must (copies already on a slide), which go and how
// (`go`), or none (`cancel`). The sending is done here, so it goes on when
// the page goes away (its tab closed, another page opened): with no `go`
// yet it decides alone, as the page would have, and what came of it shows
// in the tab you are in then. What only the page can do (record a video
// as it plays, send a file it holds, say where a picture is for a screen
// grab) it is asked for while it is there.

api.runtime.onConnect.addListener((port) => {
  if (port.name === "osn-job") takeJob(port);
});

function takeJob(port) {
  const job = { port, tab: port.sender && port.sender.tab, gone: false, asks: new Map(), n: 0, start: null };
  let decide = () => {};
  const decided = new Promise((r) => (decide = r));
  port.onMessage.addListener((msg) => {
    if (msg.start) job.start = msg.start;
    else if (msg.go) decide(msg.go);
    else if (msg.cancel) decide([]);
    else if (msg.answer) {
      const a = job.asks.get(msg.answer);
      job.asks.delete(msg.answer);
      if (a) a(msg.r);
    }
  });
  port.onDisconnect.addListener(() => {
    job.gone = true;
    for (const a of job.asks.values()) a(null);
    job.asks.clear();
    // Gone before it said which go: decided here.
    decide(null);
  });
  const done = stayAwake();
  runJob(job, decided)
    .catch(() => {})
    .finally(done);
}

// Ask the job's page for `msg` (`work`: do item k, `rect`: where item k is);
// its answer, or null once it is gone (or after `ms`, if given).
function askPage(job, msg, ms = 0) {
  if (job.gone) return Promise.resolve(null);
  const key = `a${++job.n}`;
  return new Promise((resolve) => {
    const timer = ms ? setTimeout(() => job.asks.delete(key) && resolve(null), ms) : 0;
    job.asks.set(key, (r) => {
      clearTimeout(timer);
      resolve(r);
    });
    try {
      job.port.postMessage({ ...msg, ask: key });
    } catch {
      job.asks.delete(key);
      resolve(null);
    }
  });
}

// How the job is going, on its card: in its page while it is there, else
// on the card it was tried again from (if it was), else nowhere until the end.
function sayInJob(job, text, pics) {
  if (!job.gone) {
    try {
      job.port.postMessage({ note: text, pics });
    } catch {
      /* gone this moment */
    }
  } else if (job.card) toast(job.card.tab, text, "", [], pics, job.card.id);
}

async function runJob(job, decided) {
  let go = await decided;
  const s = job.start;
  if (!s) return;
  let left = 0;
  if (go === null) {
    const alone = await decideAlone(s);
    if (alone.error) return report(job, s, [], [], 0, alone.error);
    go = alone.go;
    left = alone.left;
  }
  // Called off by the page (it said why there).
  if (!go.length && !left) return;
  const results = await sendItems(job, go);
  if (!job.gone) {
    try {
      job.port.postMessage({ end: results });
      return;
    } catch {
      /* gone this moment: told here */
    }
  }
  await report(job, s, go, results, left);
}

async function sendItems(job, go) {
  const results = [];
  for (const [i, w] of go.entries()) {
    if (go.length > 1) sayInJob(job, `Sending ${i + 1} of ${go.length}…`, [w.pic]);
    results.push(await sendItem(job, w).catch((e) => ({ ok: false, error: e?.message || String(e) })));
  }
  return results;
}

// One of a job's: `w` as `go` gives it (`{ k, desc, link, same, page, pic }`).
async function sendItem(job, w) {
  if (w.same) return { ok: true, message: "Coming with the post's download" };
  const again = (why, n, of) => sayInJob(job, `${why} — trying again (${n} of ${of})…`, [w.pic]);
  const { keepTrying } = globalThis.OSNSites;
  if (w.link) {
    const r = await keepTrying((more) => sendLink({ ...w.desc, more }, w.link, job.tab), { again });
    if (r.ok || !r.fallback) return r;
  }
  if (w.link || w.page) {
    const r = await askPage(job, { work: w.k, record: !!w.link });
    const gone = w.link || !w.blob ? "Not recorded: its page was closed (a video is recorded as it plays there)" : "Not sent: its page was closed before the file it held was read";
    return r || { ok: false, error: gone };
  }
  return keepTrying((more) => send({ ...w.desc, more }, job.tab, null, () => askPage(job, { rect: w.k }, 3000)), { again });
}

// What the page would have decided, as far as it can be without it:
// pictures already on a slide are left out if it would have asked (none
// can be asked now), and "Send, tagged" tags with who posted each, or whom
// the post credits when the poster reposts others' art.
async function decideAlone(s) {
  const t = await targetState(s.slot || 0);
  if (!t.ok) return { error: t.error };
  const authors = s.items.map((it) => it.desc.author).filter(Boolean);
  const info = authors.length ? await artistsInfo(authors, true).catch(() => ({})) : {};
  const go = [];
  const links = new Set();
  let left = 0;
  for (const [k, it] of s.items.entries()) {
    if (s.ask && !it.link && !it.page) {
      const c = await checkPicture(it.desc, true);
      if (c.ok && c.found.length) {
        left++;
        continue;
      }
    }
    let d = it.desc;
    let artistless = false;
    const who = d.author ? info[d.author.toLowerCase()] : null;
    if (it.fixed) {
      /* sent with its copy's tags */
    } else if (s.mode === "tagged") {
      const name = who && who.never ? it.credit : d.author;
      if (name) d = { ...d, author: name, tags: [...(d.tags || []), name] };
      artistless = !name;
    } else artistless = !d.author || !!(who && who.never);
    const w = { k, desc: d, link: it.link, page: it.page, blob: it.blob, pic: it.pic, artistless };
    if (w.link && links.has(w.link)) w.same = true;
    else if (w.link) links.add(w.link);
    go.push(w);
  }
  return { go, left };
}

// What came of a send whose page went away: in the tab you are in now (or
// on the card it was tried again from), with *Retry* for what didn't go
// and the box to say who made what went with no artist.
async function report(job, s, go, results, left, error = "") {
  const tab = job.card ? job.card.tab : await tabHere();
  if (!tab || !(await ensureContent(tab))) return;
  const from = job.card ? "" : ` from “${(s.title || "its page").slice(0, 60)}” (its page was closed)`;
  const n = go.length;
  const failed = [];
  const whys = new Set();
  const doubts = new Set();
  const boxes = [];
  let sent = 0;
  let small = 0;
  results.forEach((r, i) => {
    const w = go[i];
    if (r && r.ok) {
      sent++;
      if (r.doubt) {
        small++;
        doubts.add(r.doubt);
      }
      if (w.artistless && Number.isInteger(r.sent)) {
        boxes.push({ sent: r.sent, page: w.desc.page || "", post: w.desc.post || "", media: (w.desc.urls || []).find((u) => /^https?:/i.test(u)) || "" });
      }
    } else {
      failed.push(w);
      whys.add((r && r.error) || "Couldn't send it");
    }
  });
  const why = [...whys].join(" · ");
  let text;
  if (error) text = `Not sent${from}: ${error}`;
  else if (!n) text = `Not sent${from}: ${left === 1 ? "it is" : `all ${left} are`} on your slides already`;
  else if (n === 1) text = sent ? `${results[0].message}${from}` : `Not sent${from}: ${why}`;
  else text = `Sent ${sent} of ${n} to On-Screen Notes${from}${failed.length ? ` — ${failed.length} not sent: ${why}` : ""}`;
  if (small) text += ` — ${n > 1 ? `${small} ` : ""}maybe not in full: ${[...doubts].slice(0, 2).join(" · ")}`;
  if (boxes.length) text += n > 1 ? ` · ${boxes.length} with no artist found` : " — no artist found";
  if (left && n) text += ` · left out ${left} already on your slides`;
  const actions = [];
  // What needs its page can't go now.
  const again = failed.filter((w) => !w.page && !w.blob).map((w) => ({ ...w, same: false, k: -1 }));
  if (again.length) actions.push({ label: again.length > 1 ? `Retry those ${again.length}` : "Retry", msg: { type: "osn-job-again", go: again, title: s.title } });
  if (boxes.length) {
    const many = boxes.length > 1;
    actions.push({ label: "Tag", input: { placeholder: many ? `Who made these ${boxes.length}? @handle` : "Who made it? @handle", field: "author", busy: "Tagging" }, msg: { type: "osn-tag-typed", items: boxes } });
  }
  const kind = error || failed.length ? "error" : small || !n ? "warn" : "ok";
  const pics = (failed.length ? failed : go.length ? go : s.items).map((w) => w.pic).filter(Boolean);
  toast(tab, text, kind, actions, pics, job.card ? job.card.id : "");
}

// The tab you are in: the one in front, else the one used last.
async function tabHere() {
  const [front] = await api.tabs.query({ active: true, lastFocusedWindow: true }).catch(() => []);
  if (front) return front;
  const all = await api.tabs.query({}).catch(() => []);
  return all.sort((a, b) => (b.lastAccessed || 0) - (a.lastAccessed || 0))[0] || null;
}

// *Retry* on a card about a send whose page went away: those again, from
// here, on a card in `tab`.
async function sendAgainHere(go, title, tab) {
  const job = { gone: true, card: { tab, id: crypto.randomUUID() }, start: { title, items: [] } };
  toast(tab, go.length > 1 ? `Sending ${go.length} to On-Screen Notes…` : "Sending to On-Screen Notes…", "", [], go.map((w) => w.pic), job.card.id);
  const done = stayAwake();
  try {
    await report(job, job.start, go, await sendItems(job, go), 0);
  } finally {
    done();
  }
}

// The content scripts are not in tabs that were open before the
// extension came: put them in when needed.
async function ensureContent(tab, frameId = 0) {
  try {
    await api.tabs.sendMessage(tab.id, { type: "osn-ping" }, { frameId });
    return true;
  } catch {
    try {
      await api.scripting.executeScript({ target: { tabId: tab.id, frameIds: [frameId] }, files: ["sites.js", "taught.js", "content.js", "lens.js", "grid.js"] });
      return true;
    } catch {
      return false;
    }
  }
}

async function togglePicker(tab) {
  if (await ensureContent(tab)) {
    await api.tabs.sendMessage(tab.id, { type: "osn-picker" }, { frameId: 0 }).catch(() => {});
  }
}

async function toggleGrid(tab) {
  if (await ensureContent(tab)) {
    await api.tabs.sendMessage(tab.id, { type: "osn-grid" }, { frameId: 0 }).catch(() => {});
  }
}

async function shotAgain(tab) {
  if (await ensureContent(tab)) await api.tabs.sendMessage(tab.id, { type: "osn-shot-again" }, { frameId: 0 }).catch(() => {});
}

async function toggleShot(tab) {
  if (await ensureContent(tab)) {
    await api.tabs.sendMessage(tab.id, { type: "osn-shot" }, { frameId: 0 }).catch(() => {});
  }
}

// The area the page's box was drawn over, as the screen shows it, sent
// as a picture. Taken before anything else, so no note of the
// extension's own ("Connecting…") is in it. Not sent: the answer has it
// (`taken`, a data: URL), so trying again sends the same one.
async function shoot(desc, tab) {
  let blob;
  try {
    blob = await screenGrab(tab, desc);
  } catch (e) {
    return { ok: false, error: `Couldn't take the screenshot: ${e?.message || e}` };
  }
  const r = await send(desc, tab, blob);
  return r.ok ? r : { ...r, taken: `data:image/png;base64,${bytesToBase64(new Uint8Array(await blob.arrayBuffer()))}` };
}

// "Is this artist on my slides?" in `frameId`: where the right-click was
// (`click`), else where the pointer is.
async function whoAt(tab, frameId, click) {
  if (!(await ensureContent(tab, frameId))) return;
  await api.tabs.sendMessage(tab.id, { type: "osn-who", click }, { frameId }).catch(() => {});
}

// "This is the artist here" on the name right-clicked in `frameId`.
async function teachAt(tab, frameId) {
  if (!(await ensureContent(tab, frameId))) return;
  await api.tabs.sendMessage(tab.id, { type: "osn-teach" }, { frameId }).catch(() => {});
}

// A key: act on what is under the pointer (`mode` as content.js's
// `sendAll` takes it), for the open slide or number key `slot`'s.
async function sendHovered(tab, mode = "send", slot = 0) {
  if (!(await ensureContent(tab))) return;
  const answer = await api.tabs.sendMessage(tab.id, { type: "osn-send-hovered", mode, slot }, { frameId: 0 }).catch(() => null);
  if (answer && answer.none) {
    toast(tab, answer.frame ? "That's inside an embedded player — right-click it instead" : "Nothing to send under the pointer — point at a picture, GIF or video", "error");
  }
}

// The browser's own shortcut settings, where it can open them: `{ ok }`,
// or `{ ok: false, where }` saying where to find them.
async function openShortcuts() {
  try {
    if (api.commands.openShortcutSettings) {
      await api.commands.openShortcutSettings(); // Firefox 137+
      return { ok: true };
    }
    if (!/Firefox\//.test(navigator.userAgent)) {
      await api.tabs.create({ url: "chrome://extensions/shortcuts" });
      return { ok: true };
    }
  } catch {
    /* told below where to find them */
  }
  return { ok: false, where: "about:addons → the ⚙ menu → Manage Extension Shortcuts" };
}

// ---- Tags and slide for what is sent ----------------------------------

async function sendTags() {
  return (await api.storage.local.get({ sendTags: "" })).sendTags || "";
}

function tagList(text) {
  return text.split(/[\s,]+/).filter(Boolean).map((t) => `#${t.replace(/^#/, "")}`).join(" ");
}

async function refreshTagsTitle() {
  const t = await sendTags();
  const title = t ? `Tags for what you send: ${tagList(t)}` : "Tags for what you send…";
  Promise.resolve(api.contextMenus.update("osn-tags", { title: title.slice(0, 90) })).catch(() => {});
}

async function askTags(tab) {
  if (!(await ensureContent(tab))) return;
  const r = await api.tabs.sendMessage(tab.id, { type: "osn-ask-tags", current: await sendTags() }, { frameId: 0 }).catch(() => null);
  if (!r || typeof r.tags !== "string") return; // cancelled
  const tags = r.tags.trim();
  await api.storage.local.set({ sendTags: tags });
  refreshTagsTitle();
  toast(tab, tags ? `Everything you send now gets ${tagList(tags)}` : "Nothing you send gets tags now", "ok");
}

let slideOffer = []; // [{ index, name, locked }] as the menu shows them

const slideTitle = (s) => globalThis.OSNSites.slideTitle(s);

// The app's slides: `{ ok, active, slides, all }` — `slides` the ones to
// offer first (an app from before this gives only those).
async function slideList() {
  try {
    const j = await appRequest("GET", "/v1/slides", { quiet: true });
    return { ok: true, active: j.active, slides: j.slides || [], all: j.all || j.slides || [] };
  } catch (e) {
    return { ok: false, slides: [], all: [], error: e?.message || String(e) };
  }
}

async function refreshSlides() {
  // With the app not running, the menu keeps what it had.
  const got = await slideList();
  const list = got.ok ? got : null;
  if (list) slideOffer = list.slides;
  const { target, slots } = await api.storage.local.get({ target: null, slots: {} });
  const update = (id, props) => Promise.resolve(api.contextMenus.update(id, props)).catch(() => {});
  for (let k = 0; k < SLIDE_ITEMS; k++) {
    const s = slideOffer[k];
    if (!s) {
      update(`osn-slide-${k}`, { visible: false });
      continue;
    }
    const open = (list && s.index === list.active ? " (open now)" : "") + (s.locked ? " (locked)" : "");
    update(`osn-slide-${k}`, { visible: true, title: slideTitle(s) + open, checked: !!target && target.index === s.index && target.name === s.name });
  }
  update("osn-slide-open", { checked: !target });
  update("osn-slides", { title: target ? `Send to: ${slideTitle(target)}` : "Send to: the open slide" });
  for (let n = 1; n <= SLOTS; n++) update(`osn-slot-${n}`, { title: slots[n] ? `${n}: ${slideTitle(slots[n])}` : `${n}: not set…` });
}

async function pickSlide(id) {
  const k = id === "osn-slide-open" ? -1 : Number(id.slice("osn-slide-".length));
  const s = slideOffer[k];
  await api.storage.local.set({ target: k < 0 || !s ? null : { index: s.index, name: s.name } });
  refreshSlides();
}

// The slide things go to, `{ index, name }`: number key `slot`'s, or with
// none the one picked under "Send to"; null for the open one (or a key
// with no slide yet).
async function slideFor(slot) {
  const { target, slots } = await api.storage.local.get({ target: null, slots: {} });
  return (slot ? slots[slot] : target) || null;
}

function slideHeaders(to) {
  return to ? { "X-OSN-Slide": String(to.index), "X-OSN-Slide-Name": enc(to.name) } : {};
}

// Number key `slot` sends to `slide` from now on (to none for null). `by`:
// the card it was picked on, for the send that waits for it there.
async function setSlot(slot, slide, by = "") {
  const { slots } = await api.storage.local.get({ slots: {} });
  if (slide) slots[slot] = { index: slide.index, name: slide.name || "", by };
  else delete slots[slot];
  await api.storage.local.set({ slots });
  refreshSlides();
  return { ok: true, message: slide ? `Number key ${slot} sends to ${slideTitle(slide)} now` : `Number key ${slot} has no slide now` };
}

// Ask on the page which slide number key `slot` sends to.
async function askSlot(tab, slot) {
  if (!(await ensureContent(tab))) return;
  await api.tabs.sendMessage(tab.id, { type: "osn-ask-slot", slot }, { frameId: 0 }).catch(() => {});
}

// Whether the slide a send is for takes it, asked before anything is
// fetched or recorded: `{ ok }`, or `{ ok: false, error }` with `unset` (the
// number key has no slide), `locked` or `gone`. What can't be told here
// (the app isn't running, or is from before this) the send itself says.
async function targetState(slot) {
  const to = await slideFor(slot);
  if (slot && !to) return { ok: false, unset: true, error: `Number key ${slot} has no slide yet` };
  try {
    const { port, token } = await settings();
    if (!token) return { ok: true };
    const r = await fetch(`http://127.0.0.1:${port}/v1/target`, { headers: { "X-OSN": "1", "X-OSN-Token": token, ...slideHeaders(to) } });
    const j = await r.json();
    if (j.locked || j.gone) return { ok: false, locked: !!j.locked, gone: !!j.gone, error: refusal(j) };
    // Moved or named since it was picked: kept as it is now.
    const now = r.ok && to && j.slide;
    if (now && (now.index !== to.index || now.name !== to.name)) {
      const slide = { ...to, index: now.index, name: now.name };
      if (slot) {
        const { slots } = await api.storage.local.get({ slots: {} });
        await api.storage.local.set({ slots: { ...slots, [slot]: slide } });
      } else await api.storage.local.set({ target: slide });
    }
  } catch {
    /* the send says */
  }
  return { ok: true };
}

// Why the app turned something down (its answer `j`), when it is about
// the slide; "" otherwise.
function refusal(j) {
  if (j.locked) return `${j.slide ? slideTitle(j.slide) : "That slide"} is locked — unlock it in On-Screen Notes to send there`;
  if (j.gone) return `${String(j.error).replace(/^s/, "S")} in On-Screen Notes — pick another under Send to`;
  return "";
}

// The headers that carry the tags and the slide asked for (`desc.slot`: a
// number key's).
async function extras(desc) {
  const target = await slideFor(desc.slot);
  if (desc.slot && !target) throw new Error(`Number key ${desc.slot} has no slide yet`);
  const tags = [await sendTags(), ...(desc.tags || [])].join(" ").trim();
  const h = slideHeaders(target);
  if (tags) h["X-OSN-Tags"] = enc(tags);
  return { headers: h, tags, target };
}

// What the toast says beyond "Sent": where to, and the tags.
function sentNote(x) {
  let s = "";
  if (x.target) s += ` to ${slideTitle(x.target)}`;
  if (x.tags) s += `, tagged ${tagList(x.tags)}`;
  return s;
}

// ---- Text, the clipboard, artists ---------------------------------------

// The highlighted text in `tab`: in the frame the right-click was in,
// else in whichever frame has some.
async function selectionIn(tab, frameId) {
  if (frameId != null) {
    const r = await api.tabs.sendMessage(tab.id, { type: "osn-get-text" }, { frameId }).catch(() => null);
    if (r && r.text) return r.text;
  }
  try {
    const found = await api.scripting.executeScript({
      target: { tabId: tab.id, allFrames: true },
      func: () => (globalThis.OSNSites ? globalThis.OSNSites.selectionText(document) : String(getSelection() || "").trim()),
    });
    for (const f of found || []) if (f && f.result) return f.result;
  } catch {
    /* a page scripts can't go in */
  }
  return "";
}

// Highlighted text as a label in the app: `{ ok, message }`.
async function sendText(text, page, tab) {
  try {
    const app = await appStatus();
    if (!app.running) throw new Error(NOT_RUNNING);
    if (!app.paired) toast(tab, "Connecting — press Connect in On-Screen Notes", "");
    const x = await extras({});
    await appRequest("POST", "/v1/text", { headers: { ...x.headers, "Content-Type": "text/plain; charset=utf-8", "X-OSN-Page": enc(page) }, body: text });
    return { ok: true, message: `Sent the text to On-Screen Notes as a label${sentNote(x)}` };
  } catch (e) {
    return { ok: false, error: e?.message || String(e) };
  }
}

// The menu's (or a browser shortcut's) "Send highlighted text".
async function sendSelected(tab, info) {
  await ensureContent(tab); // for its note
  // Chrome's `selectionText` loses the line breaks: the page's own first.
  const text = (await selectionIn(tab, info.frameId ?? null)) || (info.selectionText || "").trim();
  if (!text) {
    toast(tab, "Highlight some text first", "error");
    return;
  }
  toast(tab, "Sending the text…", "");
  const r = await sendText(text, info.pageUrl || tab.url || "", tab);
  toast(tab, r.ok ? r.message : r.error, r.ok ? "ok" : "error");
}

// What's on the clipboard (a screenshot copied, a picture, text), sent:
// the app reads it, so the extension needs no permission to.
async function sendClipboard(tab) {
  await ensureContent(tab); // for its note
  toast(tab, "Sending what's on the clipboard…", "");
  try {
    const app = await appStatus();
    if (!app.running) throw new Error(NOT_RUNNING);
    if (!app.paired) toast(tab, "Connecting — press Connect in On-Screen Notes", "");
    const x = await extras({});
    const j = await appRequest("POST", "/v1/paste", { headers: x.headers });
    const where = sentNote(x);
    if (j.what === "picture") toast(tab, `Sent the clipboard's picture to On-Screen Notes${where}`, "ok");
    else if (j.what === "text") toast(tab, `Sent the clipboard's text to On-Screen Notes as a label${where}`, "ok");
    else if (j.what === "objects") toast(tab, "The clipboard holds things copied in On-Screen Notes — paste them there with Ctrl+V", "error");
    else toast(tab, "Nothing to send: the clipboard holds no picture or text", "error");
  } catch (e) {
    toast(tab, e?.message || String(e), "error");
  }
}

// Ask the app for its tag for `author`; with `open`, it opens its find on
// the tag when it has one (else it only answers). `{ ok, message, found }`.
async function checkArtist(author, open = true) {
  try {
    const j = await appRequest("POST", "/v1/artist", { headers: { "X-OSN-Author": enc(author), "X-OSN-Open": open ? "1" : "0" } });
    return { ok: true, found: !!j.found, message: artistAnswer(j, author, open) };
  } catch (e) {
    return { ok: false, error: e?.message || String(e) };
  }
}

// What the app said of `author` (`/v1/artist`'s answer), in words;
// `shown`: its find opened on them.
function artistAnswer(j, author, shown) {
  const unread = j.unread ? ` (${j.unread} slide${j.unread === 1 ? "" : "s"} not read yet)` : "";
  const tag = j.tag || (j.aliases || [])[0] || author;
  if (!j.found) return `No #${tag} on your slides yet${unread}`;
  const things = j.objects === 1 ? "1 thing" : `${j.objects} things`;
  const slides = j.slides === 1 ? "1 slide" : `${j.slides} slides`;
  const also = (j.aliases || []).filter((a) => a !== tag);
  const aka = also.length ? ` (also ${also.slice(0, 3).map((a) => `#${a}`).join(", ")})` : "";
  // Known by another spelling, or a tag linked to the handle.
  const name = tag.toLowerCase() !== author.toLowerCase() ? `@${author} → #${tag}` : `#${tag}`;
  return `${name}${aka}: ${things} on ${slides}${shown ? " — showing them in On-Screen Notes" : ""}${unread}`;
}

// "Same artist as #tag": the app links the handle to the tag it has.
// `{ ok, found, message }`.
async function linkArtist(author, tag) {
  try {
    const j = await appRequest("POST", "/v1/link-artist", { headers: { "X-OSN-Author": enc(author), "X-OSN-Tag": enc(tag) } });
    forgetArtists([author]);
    artistTagsCache = null;
    const show = { label: "Show in app", msg: { type: "osn-check-artist", author, open: true }, answer: true, busy: "Showing them in On-Screen Notes…" };
    return { ok: true, found: !!j.found, message: `Linked: ${artistAnswer(j, author, false)}`, actions: j.found ? [show] : [] };
  } catch (e) {
    const none = /no such tag/.test(e?.message || "");
    return { ok: false, error: none ? `No #${String(tag).replace(/^#/, "")} on your slides — pick one of the tags offered` : e?.message || String(e) };
  }
}

// The artists' tags on the slides, most used first, for the box that
// takes one: `{ ok, tags: [{ tag, objects }] }`. Kept a minute.
let artistTagsCache = null; // { at, tags }
async function artistTags() {
  if (artistTagsCache && Date.now() - artistTagsCache.at < ARTIST_KEEP_MS) return { ok: true, tags: artistTagsCache.tags };
  try {
    const j = await appRequest("GET", "/v1/artist-tags", { quiet: true });
    artistTagsCache = { at: Date.now(), tags: j.tags || [] };
    return { ok: true, tags: artistTagsCache.tags };
  } catch (e) {
    return { ok: false, tags: [], error: e?.message || String(e) };
  }
}

// Tag pictures sent with no artist with one typed in the note: each of
// `items` is `{ sent, page, post, media }` (`sent`: the number the app
// answered the send with). `{ ok, message }`.
async function tagTyped(items, typed) {
  const author = String(typed || "").trim().replace(/^[@#]+/, "");
  if (!author) return { ok: false, error: "Type who made it" };
  let done = 0;
  let gone = 0;
  let error = "";
  for (const it of items) {
    try {
      const headers = { "X-OSN-Author": enc(author), "X-OSN-Page": enc(it.page || ""), "X-OSN-Post": enc(it.post || ""), "X-OSN-Media": enc(it.media || "") };
      if (Number.isInteger(it.sent)) headers["X-OSN-Sent"] = String(it.sent);
      await appRequest("POST", "/v1/tag-sent", { headers });
      done++;
    } catch (e) {
      if (/not sent this run/.test(e?.message || "")) gone++;
      else error = e?.message || String(e);
    }
  }
  forgetArtists([author]);
  artistTagsCache = null;
  if (done) {
    await rememberArtist(author, "");
    const what = items.length === 1 ? "it" : done === items.length ? `all ${done}` : `${done} of ${items.length}`;
    return { ok: true, message: `Tagged ${what} #${author} in On-Screen Notes` };
  }
  if (gone) return { ok: false, error: "On-Screen Notes doesn't have that from this run any more — tag it there" };
  return { ok: false, error: error || "Couldn't tag it" };
}

// ---- Looking at a picture: on a slide already? like it? ---------------

// What the page shows of a picture, small: at most `side` on its long
// side, as JPEG. Quick to fetch (the browser has it), enough to compare.
async function smallPicture(desc, side) {
  let blob = null;
  if (desc.dataUrl) blob = dataUrlToBlob(desc.dataUrl);
  else {
    const urls = [desc.shown, ...(desc.urls || []).slice().reverse()].filter((u) => u && /^https?:/i.test(u));
    for (const u of urls) {
      try {
        blob = (await fetchFile(u)).blob;
        break;
      } catch {
        /* the next one */
      }
    }
  }
  if (!blob) throw new Error("Couldn't fetch the picture");
  const bmp = await createImageBitmap(blob);
  const k = Math.min(1, side / Math.max(bmp.width, bmp.height, 1));
  const c = new OffscreenCanvas(Math.max(1, Math.round(bmp.width * k)), Math.max(1, Math.round(bmp.height * k)));
  c.getContext("2d").drawImage(bmp, 0, 0, c.width, c.height);
  return c.convertToBlob({ type: "image/jpeg", quality: 0.9 });
}

// Which slides hold this picture (five at most), how many copies there
// are, how many have no artist's tag and the artists' tags of the rest (a
// list for each way they are tagged, the commonest first; none from an app
// from before this): `{ ok, found: [{ index, name }], copies, untagged,
// tags }`. `quiet` (as the pointer moves): never asks to connect.
async function checkPicture(desc, quiet = true) {
  try {
    const pic = await smallPicture(desc, 512);
    const j = await appRequest("POST", "/v1/check", { headers: { "Content-Type": "image/jpeg" }, body: pic, quiet });
    const found = j.found || [];
    return { ok: true, found, copies: Number.isInteger(j.copies) ? j.copies : found.length, untagged: j.untagged || 0, tags: j.tags || [] };
  } catch (e) {
    return { ok: false, error: e?.message || String(e) };
  }
}

// Tag the copies of this picture on the slides that have no artist's tag
// with `desc.author`. `{ ok, tagged, tag, message }` or `{ ok: false, error }`.
async function tagCopies(desc) {
  try {
    const pic = await smallPicture(desc, 512);
    const headers = {
      "Content-Type": "image/jpeg",
      "X-OSN-Author": enc(desc.author),
      "X-OSN-Site": enc(desc.site || ""),
      "X-OSN-Post": enc(desc.post || ""),
      "X-OSN-Page": enc(desc.page || ""),
      "X-OSN-Media": enc((desc.urls || [])[0] || ""),
    };
    const j = await appRequest("POST", "/v1/tag-copies", { headers, body: pic });
    forgetArtists([desc.author]);
    if (j.tagged) {
      const where = j.tagged === 1 ? "on your slides" : `on its ${j.tagged} copies on your slides`;
      return { ok: true, tagged: j.tagged, tag: j.tag, message: `Tagged #${j.tag} ${where}` };
    }
    if (j.locked) return { ok: false, error: `Not tagged: ${j.locked === 1 ? "its slide is" : "its slides are"} locked` };
    return { ok: true, tagged: 0, tag: j.tag, message: "It has an artist's tag on your slides already" };
  } catch (e) {
    const never = /never the artist/.test(e?.message || "");
    return { ok: false, error: never ? `Not tagged: @${desc.author} is never the artist` : e?.message || String(e) };
  }
}

async function lookFor(desc) {
  try {
    const pic = await smallPicture(desc, 1600);
    await appRequest("POST", "/v1/find", { headers: { "Content-Type": "image/jpeg" }, body: pic });
    return { ok: true, message: "Showing it in On-Screen Notes" };
  } catch (e) {
    return { ok: false, error: e?.message || String(e) };
  }
}

// A note on the page; `actions`: buttons, each `{ label, msg }` — a
// click sends `msg` here, as a content script would. `pics`: addresses
// of the pictures it is about (the first is shown beside it).
function toast(tab, text, kind, actions = [], pics = [], id = "") {
  if (tab) api.tabs.sendMessage(tab.id, { type: "osn-toast", text, kind, actions, pics, id }, { frameId: 0 }).catch(() => {});
}

// ---- What the app knows of artists -------------------------------------
// Kept a minute (the counts change as you send), asked many at once.

const artistCache = new Map(); // folded handle → { info, at }
const ARTIST_KEEP_MS = 60_000;

// `{ folded handle: { found, name, tag, aliases, objects, slides, never } }`
// for `names`. `quiet`: never asks to connect (it runs as the pointer moves).
async function artistsInfo(names, quiet) {
  const now = Date.now();
  const want = [...new Set(names.map((n) => String(n || "").replace(/^@/, "").trim()).filter(Boolean))];
  const missing = want.filter((n) => {
    const c = artistCache.get(n.toLowerCase());
    return !c || now - c.at > ARTIST_KEEP_MS;
  });
  for (let i = 0; i < missing.length; i += 64) {
    const part = missing.slice(i, i + 64);
    const j = await appRequest("POST", "/v1/artists", { headers: { "X-OSN-Names": part.map(enc).join(",") }, quiet });
    for (const a of j.artists || []) artistCache.set(String(a.name).toLowerCase(), { info: { ...a, unread: j.unread || 0 }, at: now });
  }
  const out = {};
  for (const n of want) {
    const c = artistCache.get(n.toLowerCase());
    if (c) out[n.toLowerCase()] = c.info;
  }
  return out;
}

function forgetArtists(names) {
  for (const n of names) if (n) artistCache.delete(String(n).replace(/^@/, "").toLowerCase());
}

// The account `author` posts others' art (`never`), or not after all;
// `undo`: its handle comes off what was just sent tagged with it.
async function setNever(author, never, undo) {
  try {
    const j = await appRequest("POST", "/v1/never", { headers: { "X-OSN-Author": enc(author), "X-OSN-Never": never ? "1" : "0", "X-OSN-Undo": undo ? "1" : "0" } });
    forgetArtists([author]);
    if (!never) return { ok: true, message: `@${author} can be the artist again` };
    const off = j.untagged ? ` — #${author} taken off what you just sent` : "";
    return { ok: true, message: `@${author} is never the artist now${off}` };
  } catch (e) {
    return { ok: false, error: e?.message || String(e) };
  }
}

async function sendFromMenu(info, tab, mode) {
  const frameId = info.frameId ?? 0;
  // The content script finds what is under the click and sends it from
  // the page, where a streamed video can be recorded.
  let answer = null;
  try {
    answer = await api.tabs.sendMessage(tab.id, { type: "osn-send-at-click", srcUrl: info.srcUrl || "", mode }, { frameId });
  } catch {
    // No content script in that frame (a tab open from before): what the
    // browser saw under the click is all there is.
  }
  if (answer && answer.started) return;
  if (!info.srcUrl || mode !== "send") {
    await ensureContent(tab);
    const what = mode === "record" || mode === "frame" ? "No video there" : "No picture, GIF or video there";
    toast(tab, `${what} — try the picker (Alt+Shift+S)${answer ? "" : ", or reload the page"}`, "error");
    return;
  }
  {
    const desc = {
      kind: info.mediaType === "video" ? "video" : "image",
      urls: [info.srcUrl],
      page: info.pageUrl || tab.url || "",
      title: tab.title || "",
      author: "",
      site: "",
      post: "",
      name: "",
    };
    await ensureContent(tab);
    await sendFromHere(desc, tab, info.mediaType === "video" ? [] : [info.srcUrl]);
  }
}

// Send `desc` (or `blob`, its file) with no page script in charge of it:
// its card in `tab` (with `pics`) says how it goes, is tried again while
// that may help, and has a button for more. What it came to, as `send`.
async function sendFromHere(desc, tab, pics = [], blob = null) {
  const id = crypto.randomUUID();
  const d = { ...desc, sendId: desc.sendId || id };
  toast(tab, "Sending to On-Screen Notes…", "", [], pics, id);
  const r = await globalThis.OSNSites.keepTrying((more) => send({ ...d, more }, tab, blob), {
    again: (why, n, of) => toast(tab, `${why} — trying again (${n} of ${of})…`, "", [], pics, id),
  });
  if (r.ok && r.doubt) toast(tab, `${r.message} — ${r.doubt}`, "warn", [{ label: "Send it again", msg: { type: "osn-send-again", desc, pics } }], pics, id);
  else toast(tab, r.ok ? r.message : r.error, r.ok ? "ok" : "error", r.ok ? [] : [{ label: "Retry", msg: { type: "osn-send-again", desc: d, pics } }], pics, id);
  return r;
}

// ---- Staying awake, trying again ---------------------------------------

// The browser stops this background once it has heard nothing for 30 s,
// even in the middle of a download: the send is lost, and the page gets no
// answer. Calling the browser now and then while something is under way
// keeps it. `const done = stayAwake(); …; done();`
let underWay = 0;
let awake = 0;
function stayAwake() {
  if (!underWay++) awake = setInterval(() => Promise.resolve(api.runtime.getPlatformInfo()).catch(() => {}), 10_000);
  return () => {
    if (!--underWay) clearInterval(awake);
  };
}

// An error that may pass by itself (the site or the app didn't answer):
// what it stopped is tried again.
function passing(text) {
  return Object.assign(new Error(text), { retry: true });
}

// ---- Getting the file -------------------------------------------------

// A site's answers that may be different in a moment.
const TRY_LATER = new Set([408, 425, 429, 500, 502, 503, 504]);

// The file at `url`: `{ blob, type }`, the type as the site says it. A
// long one takes the time it takes, as long as something keeps coming.
// Asked for twice at once (checked whether it is on a slide while it is
// sent), it is fetched once: the browser would hold the second back.
const fetching = new Map(); // url → its fetch under way
function fetchFile(url) {
  let got = fetching.get(url);
  if (!got) {
    got = fetchOnce(url).finally(() => fetching.delete(url));
    fetching.set(url, got);
  }
  return got;
}

async function fetchOnce(url) {
  const host = new URL(url).hostname;
  const stop = new AbortController();
  let timer = 0;
  const heard = (ms = STALL_MS) => {
    clearTimeout(timer);
    timer = setTimeout(() => stop.abort(), ms);
  };
  heard(FIRST_BYTE_MS);
  try {
    const r = await fetch(url, { credentials: "include", signal: stop.signal });
    if (!r.ok) throw Object.assign(new Error(`${host} answered ${r.status}`), { retry: TRY_LATER.has(r.status), answered: true });
    const type = r.headers.get("content-type") || "";
    const counted = r.body && r.body.pipeThrough(new TransformStream({
      transform(bytes, out) {
        heard(STALL_MS);
        out.enqueue(bytes);
      },
    }));
    return { blob: await new Response(counted, { headers: { "Content-Type": type } }).blob(), type };
  } catch (e) {
    if (e.answered) throw e;
    const stalled = stop.signal.aborted;
    throw Object.assign(passing(stalled ? `${host} stopped answering` : `Couldn't reach ${host}`), { stalled });
  } finally {
    clearTimeout(timer);
  }
}

function base64ToBytes(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return bytes;
}

function dataUrlToBlob(url) {
  const [head, data] = url.split(",", 2);
  const type = (head.match(/^data:([^;,]+)/) || [])[1] || "application/octet-stream";
  if (/;base64/i.test(head)) {
    const bin = atob(data);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return new Blob([bytes], { type });
  }
  return new Blob([decodeURIComponent(data)], { type });
}

// What the bytes are, by their first few, else by what the server said.
async function sniff(blob, contentType) {
  const h = new Uint8Array(await blob.slice(0, 16).arrayBuffer());
  const is = (sig, at = 0) => sig.every((b, i) => h[at + i] === b);
  if (is([0x89, 0x50, 0x4e, 0x47])) return "image/png";
  if (is([0xff, 0xd8, 0xff])) return "image/jpeg";
  if (is([0x47, 0x49, 0x46, 0x38])) return "image/gif";
  if (is([0x52, 0x49, 0x46, 0x46]) && is([0x57, 0x45, 0x42, 0x50], 8)) return "image/webp";
  if (is([0x42, 0x4d])) return "image/bmp";
  if (is([0x66, 0x74, 0x79, 0x70], 4)) {
    const brand = String.fromCharCode(...h.slice(8, 12));
    return /^(avif|avis|heic|heix|mif1|msf1)/.test(brand) ? "image/avif" : "video/mp4";
  }
  if (is([0x1a, 0x45, 0xdf, 0xa3])) return "video/webm";
  const ct = (contentType || "").split(";")[0].trim().toLowerCase();
  return ct.startsWith("image/") || ct.startsWith("video/") ? ct : null;
}

async function toPng(blob) {
  const bmp = await createImageBitmap(blob);
  const c = new OffscreenCanvas(bmp.width, bmp.height);
  c.getContext("2d").drawImage(bmp, 0, 0);
  return c.convertToBlob({ type: "image/png" });
}

const EXT = { "image/png": "png", "image/jpeg": "jpg", "image/webp": "webp", "image/bmp": "bmp", "image/gif": "gif", "video/mp4": "mp4", "video/webm": "webm", "video/quicktime": "mov", "video/x-matroska": "mkv" };

// `name` with the extension its type has.
function named(name, type) {
  const ext = EXT[type] || "bin";
  const stem = (name || "").replace(/\.[A-Za-z0-9]{1,5}$/, "") || "from-browser";
  return `${stem}.${ext}`;
}

// The bytes in a type On-Screen Notes reads, or an error saying why not.
async function readable(blob, type) {
  if (APP_TYPES.has(type)) return type === blob.type ? blob : new Blob([blob], { type });
  if (type.startsWith("image/")) {
    try {
      return await toPng(blob);
    } catch {
      throw new Error(`Can't read this kind of picture (${type})`);
    }
  }
  throw new Error(`On-Screen Notes can't show ${type}`);
}

// What the screen shows of a picture: the last resort, for one whose
// file the site will not hand over.
async function screenGrab(tab, desc) {
  // The extension's notes on the page are not part of it.
  const notes = (show) => api.tabs.sendMessage(tab.id, { type: "osn-notes", show }, { frameId: 0 }).catch(() => {});
  await notes(false);
  let shot;
  try {
    // What is captured is the tab in front: another by now, maybe.
    const now = await api.tabs.get(tab.id);
    if (!now.active) throw new Error("Its tab isn't in front");
    shot = await api.tabs.captureVisibleTab(now.windowId, { format: "png" });
  } finally {
    notes(true);
  }
  const bmp = await createImageBitmap(dataUrlToBlob(shot));
  const k = bmp.width / (desc.vw || bmp.width);
  const x = Math.max(0, Math.round(desc.rect.x * k));
  const y = Math.max(0, Math.round(desc.rect.y * k));
  const w = Math.min(bmp.width - x, Math.round(desc.rect.w * k));
  const h = Math.min(bmp.height - y, Math.round(desc.rect.h * k));
  if (w < 8 || h < 8) throw new Error("It is off screen");
  const c = new OffscreenCanvas(w, h);
  c.getContext("2d").drawImage(bmp, x, y, w, h, 0, 0, w, h);
  return c.convertToBlob({ type: "image/png" });
}

// `{ blob, name, grabbed, smaller }` for what `desc` describes. `desc.more`:
// it is asked for again if this fails for a reason that may pass.
// `smaller`: why it isn't the best version the page has. `where()`, if
// given: where the picture is in the window now (`{ rect, vw }`), or null
// once its page is gone; a screen grab is taken only there.
async function getFile(desc, tab, where = null) {
  const now = async () => (where ? where() : {});
  // A video's frame the page wouldn't let be read: what the screen shows.
  if (desc.frame && !desc.dataUrl) {
    if (!desc.topFrame) throw new Error("Can't take a frame from inside an embedded player");
    const at = await now();
    if (!at) throw new Error("Its page was closed before the frame could be taken off the screen");
    return { blob: await screenGrab(tab, { ...desc, ...at }), name: named(desc.name, "image/png"), grabbed: true };
  }
  if (desc.dataUrl) {
    const blob = dataUrlToBlob(desc.dataUrl);
    const type = await sniff(blob, blob.type);
    if (!type) throw new Error("Not a picture, GIF or video");
    return { blob: await readable(blob, type), name: named(desc.name, APP_TYPES.has(type) ? type : "image/png") };
  }
  const urls = (desc.urls || []).filter((u) => /^https?:/i.test(u));
  if (!urls.length) {
    if (desc.stream || (desc.urls || []).some((u) => u.startsWith("blob:"))) throw new Error(STREAM);
    throw new Error("It has no address to fetch it from");
  }
  let lastError = null;
  let hiccup = null;
  for (const url of urls) {
    try {
      const got = await fetchFile(url);
      const type = await sniff(got.blob, got.type);
      if (!type) {
        lastError = new Error("That address gave something that is not a picture, GIF or video");
        continue;
      }
      const name = desc.name || globalThis.OSNSites?.nameFromUrl(url) || "";
      return { blob: await readable(got.blob, type), name: named(name, APP_TYPES.has(type) ? type : "image/png"), smaller: hiccup ? hiccup.message : "" };
    } catch (e) {
      lastError = e;
      if (!e.retry) continue;
      hiccup = e;
      // The best one may come in a moment: asked for again before a smaller
      // one does. Not after a minute's silence: that was its chance.
      if (desc.more && !e.stalled) throw e;
    }
  }
  // Asked for again first, if it is to be: the file itself beats what the
  // screen shows of it.
  if (hiccup && desc.more) throw hiccup;
  if (desc.kind !== "video" && desc.topFrame && desc.rect) {
    try {
      const at = await now();
      if (at) return { blob: await screenGrab(tab, { ...desc, ...at }), name: named(desc.name || "screen-grab", "image/png"), grabbed: true };
    } catch {
      /* the fetch's error says more */
    }
  }
  throw hiccup || lastError || new Error("Couldn't fetch it");
}

// A file the page handed over: typed by its bytes, named.
async function fromPage(blob, desc) {
  const type = await sniff(blob, blob.type);
  if (!type) throw new Error("Not a picture, GIF or video");
  return { blob: await readable(blob, type), name: named(desc.name, APP_TYPES.has(type) ? type : "image/png") };
}

// What is wrong with `file`, for a note ("" when nothing is): not the best
// version the page has, or much smaller than the room the page gives it
// (`desc.box`), as the blurry stand-in of one still loading is.
async function doubts(file, desc) {
  // A video's frame is meant to be what the screen shows.
  if (file.grabbed) return desc.frame ? "" : "as shown on screen: the site would not hand over the file";
  if (file.smaller) return `a smaller version: the full one didn't come (${file.smaller})`;
  if (!desc.box) return "";
  try {
    const bmp = await createImageBitmap(file.blob);
    const { width: w, height: h } = bmp;
    bmp.close();
    if (globalThis.OSNSites.stretched(w, h, desc.box)) return `only ${w}×${h}, shown at ${Math.round(desc.box.w)}×${Math.round(desc.box.h)} on the page: maybe its blurry stand-in`;
  } catch {
    /* not a picture */
  }
  return "";
}

// ---- Talking to the app -----------------------------------------------

async function settings() {
  const s = await api.storage.local.get({ port: DEFAULT_PORT, token: "" });
  return { port: Number(s.port) || DEFAULT_PORT, token: s.token || "" };
}

function browserName() {
  const ua = navigator.userAgent;
  if (/Firefox\//.test(ua)) return "Firefox";
  if (/Edg\//.test(ua)) return "Edge";
  if (/OPR\//.test(ua)) return "Opera";
  if (/Vivaldi\//.test(ua)) return "Vivaldi";
  return "Chrome";
}

const enc = (s) => encodeURIComponent(s || "").slice(0, 4000);

// This install's own id for itself, made once: the app keeps one pass
// per install, so connecting again replaces the old one.
async function installId() {
  let { installId: id } = await api.storage.local.get({ installId: "" });
  if (!id) {
    const bytes = crypto.getRandomValues(new Uint8Array(8));
    id = [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
    await api.storage.local.set({ installId: id });
  }
  return id;
}

// Ask On-Screen Notes to let this extension in; it waits for the user.
async function connect() {
  const { port } = await settings();
  const install = await installId();
  let r;
  const done = stayAwake();
  try {
    r = await fetch(`http://127.0.0.1:${port}/v1/pair`, { method: "POST", headers: { "X-OSN": "1", "X-OSN-Client": enc(browserName()), "X-OSN-Install": install } });
  } catch {
    throw passing(NOT_RUNNING);
  } finally {
    done();
  }
  const j = await r.json().catch(() => ({}));
  if (r.ok && j.token) {
    await api.storage.local.set({ token: j.token });
    return j.token;
  }
  if (j.error === "denied") throw new Error("Not connected: On-Screen Notes said no");
  if (r.status === 408) throw new Error("On-Screen Notes got no answer — try again, and press Connect there");
  throw new Error(`Couldn't connect: ${j.error || r.status}`);
}

async function appStatus() {
  const { port, token } = await settings();
  try {
    const r = await fetch(`http://127.0.0.1:${port}/v1/status`, { headers: { "X-OSN": "1", "X-OSN-Token": token } });
    const j = await r.json();
    return { running: true, paired: !!j.paired, ytdlp: !!j.ytdlp, version: j.version || "" };
  } catch {
    return { running: false, paired: false };
  }
}

async function post(file, desc, token, port, more = {}) {
  const headers = {
    ...more,
    "X-OSN": "1",
    "X-OSN-Token": token,
    "Content-Type": file.blob.type || "application/octet-stream",
    "X-OSN-Name": enc(file.name),
    "X-OSN-Page": enc(desc.page),
    "X-OSN-Post": enc(desc.post),
    "X-OSN-Author": enc(desc.author),
    "X-OSN-Site": enc(desc.site),
    "X-OSN-Media": enc((desc.urls || [])[0] || ""),
    ...sendHeader(desc),
  };
  try {
    return await fetch(`http://127.0.0.1:${port}/v1/media`, { method: "POST", headers, body: file.blob });
  } catch {
    throw passing(NOT_RUNNING);
  }
}

// One send's own id, the same for each try of it: one that got through but
// whose answer was lost isn't put on the slide twice.
function sendHeader(desc) {
  return desc.sendId ? { "X-OSN-Send": enc(desc.sendId) } : {};
}

// The app said no (its answer `r`, read as `j`), as an error.
function turnedDown(r, j) {
  const why = refusal(j) || `On-Screen Notes turned it down: ${j.error || r.status}`;
  // Cut short on the way (400), or it couldn't just now.
  return r.status === 400 || r.status >= 500 ? passing(why) : new Error(why);
}

// The site's cookies for `url`, for yt-dlp: a post seen while logged in
// downloads only with them. Firefox keeps them per container.
async function cookiesFor(url, tab) {
  const query = { url };
  if (tab && tab.cookieStoreId) query.storeId = tab.cookieStoreId;
  try {
    return await api.cookies.getAll(query);
  } catch {
    try {
      // Firefox with first-party isolation asks for this too.
      return await api.cookies.getAll({ ...query, firstPartyDomain: null });
    } catch {
      return [];
    }
  }
}

// Ask the app to download a streamed video from its post (`link`) with
// yt-dlp. `{ ok, message }`; `{ ok: false, fallback: true }` when the app
// can't (no yt-dlp), so the page records it instead.
async function sendLink(desc, link, tab) {
  const done = stayAwake();
  try {
    const app = await appStatus();
    if (!app.running) throw passing(NOT_RUNNING);
    let { port, token } = await settings();
    if (!token || !app.paired) {
      toast(tab, "Connecting — press Connect in On-Screen Notes", "");
      token = await connect();
    }
    const jar = await cookiesFor(link, tab);
    const body = jar.length ? globalThis.OSNSites.netscapeCookies(jar) : "";
    const x = await extras(desc);
    const headers = {
      ...x.headers,
      "X-OSN": "1",
      "X-OSN-Token": token,
      "Content-Type": "text/plain",
      "X-OSN-Link": enc(link),
      "X-OSN-Page": enc(desc.page),
      "X-OSN-Post": enc(desc.post || link),
      "X-OSN-Author": enc(desc.author),
      "X-OSN-Site": enc(desc.site),
      ...sendHeader(desc),
    };
    let r;
    try {
      r = await fetch(`http://127.0.0.1:${port}/v1/link`, { method: "POST", headers, body });
    } catch {
      throw passing(NOT_RUNNING);
    }
    const j = await r.json().catch(() => ({}));
    if (r.ok) return { ok: true, message: `Downloading the video in On-Screen Notes — it lands${x.target ? ` on ${slideTitle(x.target)}` : " on the slide"} when done` };
    if (j.error === "ytdlp") return { ok: false, fallback: true, error: "yt-dlp isn't installed" };
    throw turnedDown(r, j);
  } catch (e) {
    return { ok: false, error: e?.message || String(e), retry: !!e?.retry };
  } finally {
    done();
  }
}

// Fetch what `desc` describes (or take `blob`, already fetched; `where`:
// as `getFile` takes it) and send
// it to the app: `{ ok, message, doubt }` (`doubt`: why it may not be the
// picture in full) or `{ ok: false, error, retry }` (`retry`: it may work
// in a moment; `OSNSites.keepTrying` sees to that).
async function send(desc, tab, blob = null, where = null) {
  const done = stayAwake();
  try {
    // Asked first, so nothing is fetched for an app that isn't there,
    // and a token the app no longer knows is replaced before sending.
    const app = await appStatus();
    if (!app.running) throw passing(NOT_RUNNING);
    let { port, token } = await settings();
    if (!token || !app.paired) {
      toast(tab, "Connecting — press Connect in On-Screen Notes", "");
      token = await connect();
    }
    const file = blob ? await fromPage(blob, desc) : await getFile(desc, tab, where);
    const x = await extras(desc);
    let r = await post(file, desc, token, port, x.headers);
    if (r.status === 401) {
      // The app forgot this extension: ask again, once.
      await api.storage.local.set({ token: "" });
      toast(tab, "Connecting — press Connect in On-Screen Notes", "");
      token = await connect();
      r = await post(file, desc, token, port, x.headers);
    }
    const j = await r.json().catch(() => ({}));
    if (!r.ok) throw turnedDown(r, j);
    const who = desc.author && !x.tags ? ` — posted by @${desc.author}` : "";
    refreshSlides();
    forgetArtists([desc.author, ...(desc.tags || [])]);
    // `sent`: what the app knows it by, to tag it later (an app from
    // before this answers without it).
    const sent = Number.isInteger(j.sent) ? j.sent : null;
    return { ok: true, message: `Sent to On-Screen Notes${sentNote(x)}${who}`, sent, doubt: await doubts(file, desc) };
  } catch (e) {
    return { ok: false, error: e?.message || String(e), retry: !!e?.retry };
  } finally {
    done();
  }
}

// ---- Find artist ------------------------------------------------------
// The app holds a list of pictures; this tab looks each up on Google
// Lens, and the user picks who made it from the results. The tab doing it
// and the picture it is on are kept across the service worker's restarts.

let lens = null; // { tabId, id, index, total, mode?, sourceTabId?, desc? }
const lensPictures = new Map(); // picture id → data: URL
// "Find the artist, then send" from a page: the file fetched, by id.
const lensFiles = new Map();

async function lensLoad() {
  if (lens) return lens;
  try {
    lens = (await api.storage.session.get("lens")).lens || null;
  } catch {
    /* no session storage: memory only */
  }
  return lens;
}

async function lensSave(value) {
  lens = value;
  try {
    await api.storage.session.set({ lens: value });
  } catch {
    /* memory only */
  }
  setLensMenu(!!value);
}

function setLensMenu(visible) {
  Promise.resolve(api.contextMenus.update("osn-lens-tag", { visible })).catch(() => {});
}

// A request to the app as the connected extension; connects first if it
// must (unless `quiet`). The parsed JSON, or a Blob for `blob`.
async function appRequest(method, path, { headers = {}, body = undefined, blob = false, quiet = false } = {}) {
  let { port, token } = await settings();
  if (!token) {
    if (quiet) throw new Error("not connected");
    token = await connect();
  }
  const go = (t) => fetch(`http://127.0.0.1:${port}${path}`, { method, headers: { "X-OSN": "1", "X-OSN-Token": t, ...headers }, body });
  let r;
  try {
    r = await go(token);
    if (r.status === 401) {
      if (quiet) throw new Error("not connected");
      await api.storage.local.set({ token: "" });
      r = await go(await connect());
    }
  } catch {
    throw new Error(NOT_RUNNING);
  }
  if (!r.ok) {
    const j = await r.json().catch(() => ({}));
    throw new Error(refusal(j) || j.error || `On-Screen Notes answered ${r.status}`);
  }
  return blob ? r.blob() : r.json();
}

function bytesToBase64(bytes) {
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(bin);
}

// A picture as a JPEG data: URL at most 1600 on its long side, for Lens.
async function lensJpeg(blob) {
  const bmp = await createImageBitmap(blob);
  const k = Math.min(1, 1600 / Math.max(bmp.width, bmp.height, 1));
  const c = new OffscreenCanvas(Math.max(1, Math.round(bmp.width * k)), Math.max(1, Math.round(bmp.height * k)));
  c.getContext("2d").drawImage(bmp, 0, 0, c.width, c.height);
  const jpeg = await c.convertToBlob({ type: "image/jpeg", quality: 0.9 });
  return `data:image/jpeg;base64,${bytesToBase64(new Uint8Array(await jpeg.arrayBuffer()))}`;
}

async function lensPicture(l) {
  if (!lensPictures.has(l.id)) {
    let url;
    if (l.mode === "browser") {
      // Lost with a restart of the background: fetched again.
      if (!lensFiles.has(l.id)) lensFiles.set(l.id, await getFile(l.desc, { id: l.sourceTabId }));
      url = await lensJpeg(lensFiles.get(l.id).blob);
    } else {
      const blob = await appRequest("GET", `/v1/queue/${l.id}/picture`, { blob: true });
      url = `data:image/jpeg;base64,${bytesToBase64(new Uint8Array(await blob.arrayBuffer()))}`;
    }
    lensPictures.clear();
    lensPictures.set(l.id, url);
  }
  return lensPictures.get(l.id);
}

// "Find the artist, then send" from a page: look the picture up in a new
// tab; it is sent once the artist is picked there (or without one).
// `sent`: it was sent already (untagged): the pick tags it in the app.
async function lensFromPage(desc, tab, sent = false) {
  const file = await getFile(desc, tab);
  const id = `b${Date.now()}`;
  lensFiles.clear();
  lensFiles.set(id, file);
  lensPictures.clear();
  lensPictures.set(id, await lensJpeg(file.blob));
  const t = await api.tabs.create({ url: LENS_URL, index: tab.index + 1, openerTabId: tab.id });
  await lensSave({ mode: "browser", tabId: t.id, id, index: 1, total: 1, sourceTabId: tab.id, desc, sent });
  return { ok: true, message: "Looking it up on Google Lens — pick the artist there" };
}

// Tag a picture sent earlier (untagged) with the artist picked for it.
async function tagSent(desc, pick) {
  try {
    const headers = { "X-OSN-Media": enc((desc.urls || [])[0] || ""), "X-OSN-Author": enc(pick.author), "X-OSN-Site": enc(pick.site || ""), "X-OSN-Post": enc(pick.post || desc.post || "") };
    await appRequest("POST", "/v1/tag-sent", { headers });
    forgetArtists([pick.author]);
    return { ok: true, message: `Tagged #${pick.author} in On-Screen Notes` };
  } catch (e) {
    const gone = /not sent this run/.test(e.message || "");
    return { ok: false, error: gone ? "On-Screen Notes doesn't have that picture from this run any more — tag it there" : e?.message || String(e) };
  }
}

// Send the picture looked up from a page, with the artist picked (or
// none), then back to the page it came from.
async function sendPicked(l, pick) {
  const desc = { ...l.desc, author: pick.author || l.desc.author, site: pick.site || l.desc.site, post: pick.post || l.desc.post, tags: pick.author ? [pick.author] : [] };
  const source = { id: l.sourceTabId };
  const file = lensFiles.get(l.id);
  let r;
  if (l.sent) {
    r = pick.author ? await tagSent(l.desc, pick) : { ok: true, message: "Left without an artist" };
    toast(source, r.ok ? r.message : r.error, r.ok ? "ok" : "error");
  } else r = await sendFromHere(desc, source, [desc.shown].filter(Boolean), file && !file.smaller ? file.blob : null);
  if (r.ok && pick.author) await rememberArtist(pick.author, pick.site);
  await lensSave(null);
  lensFiles.delete(l.id);
  await Promise.resolve(api.tabs.remove(l.tabId)).catch(() => {});
  await Promise.resolve(api.tabs.update(l.sourceTabId, { active: true })).catch(() => {});
  return r;
}

// The artist tagged last on Lens: often the next picture's too ("Same
// as last"). Kept across restarts.
async function rememberArtist(author, site) {
  await api.storage.local.set({ lastArtist: { author, site: site || "" } });
}

async function lastArtist() {
  return (await api.storage.local.get({ lastArtist: null })).lastArtist;
}

// Tag the picture being looked up with the last artist.
async function lensSame() {
  const last = await lastArtist();
  if (!last || !last.author) return { ok: false, error: "No artist tagged yet to repeat" };
  try {
    return await lensTag(last.author, last.site, "");
  } catch (e) {
    return { ok: false, error: e?.message || String(e) };
  }
}

// The lookup as the bar in tab `tabId` shows it: the lookup tab, or a tab
// opened from it.
async function lensStateFor(tabId, openerTabId) {
  const l = await lensLoad();
  if (!l || (l.tabId !== tabId && openerTabId !== l.tabId)) return { active: false };
  return { active: true, index: l.index, total: l.total, mode: l.mode || "app", last: await lastArtist() };
}

// The bar follows the lookup: each page the lookup tab (or a tab opened
// from it) loads gets it again.
api.tabs.onUpdated.addListener(async (tabId, info, tab) => {
  if (info.status !== "complete") return;
  const state = await lensStateFor(tabId, tab && tab.openerTabId);
  if (state.active) api.tabs.sendMessage(tabId, { type: "osn-lens-show", state }, { frameId: 0 }).catch(() => {});
});

// On to the app's next picture in `tabId`, or done.
async function lensNext(tabId) {
  const j = await appRequest("GET", "/v1/queue/next");
  if (j.done) {
    await lensSave(null);
    const tab = { id: tabId };
    if (j.total) toast(tab, `Finding artists done: ${j.tagged} tagged, ${j.skipped} skipped`, "ok");
    else toast(tab, "No pictures are waiting — press Find artist in On-Screen Notes", "error");
    return { ok: true, done: true };
  }
  await lensSave({ tabId, id: j.id, index: j.index, total: j.total });
  await api.tabs.update(tabId, { url: LENS_URL });
  return { ok: true };
}

// Runs inside Google's page (not the extension's sandbox): hand Lens the
// picture as a user would — its file box, else a paste, else a drop.
// Returns how it went in, or "none". Google's page leaving (on to the
// results) is the sign it worked.
async function uploadToLens(dataUrl) {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const bin = atob(dataUrl.split(",")[1]);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  const file = new File([bytes], "picture.jpg", { type: "image/jpeg" });
  const dt = () => {
    const d = new DataTransfer();
    d.items.add(file);
    return d;
  };
  const start = location.href;
  const left = async (ms) => {
    for (const t = Date.now(); Date.now() - t < ms; await sleep(150)) if (location.href !== start) return true;
    return false;
  };
  const waitFor = async (find, ms) => {
    for (const t = Date.now(); Date.now() - t < ms; await sleep(150)) {
      const x = find();
      if (x) return x;
    }
    return null;
  };
  const findInput = () => document.querySelector('input[type="file"]');
  let input = await waitFor(findInput, 2500);
  if (!input) {
    const button = document.querySelector('[aria-label="Search by image"], [aria-label*="by image" i], [aria-label*="Lens" i]');
    if (button) {
      button.click();
      input = await waitFor(findInput, 5000);
    }
  }
  if (input) {
    input.files = dt().files;
    input.dispatchEvent(new Event("change", { bubbles: true }));
    if (await left(10000)) return "input";
  }
  try {
    (document.activeElement || document.body).dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt(), bubbles: true, cancelable: true }));
  } catch {
    /* no ClipboardEvent with data here */
  }
  if (await left(6000)) return "paste";
  const zone = document.querySelector('[role="dialog"]') || document.body;
  for (const type of ["dragenter", "dragover", "drop"]) {
    try {
      zone.dispatchEvent(new DragEvent(type, { dataTransfer: dt(), bubbles: true, cancelable: true }));
    } catch {
      /* no DragEvent with data here */
    }
  }
  if (await left(6000)) return "drop";
  return "none";
}

async function lensTag(author, site, post) {
  const l = await lensLoad();
  if (!l) throw new Error("No picture is being looked up — press Find artist in On-Screen Notes");
  const clean = (author || "").replace(/^@/, "").trim();
  if (!clean) throw new Error("No name there to tag with");
  if (l.mode === "browser") return sendPicked(l, { author: clean, site, post });
  try {
    await appRequest("POST", `/v1/queue/${l.id}/artist`, { headers: { "X-OSN-Author": enc(clean), "X-OSN-Site": enc(site), "X-OSN-Post": enc(post) } });
  } catch (e) {
    if (/not waiting|no such/.test(e.message)) {
      // Stopped (or answered) in the app meanwhile.
      await lensSave(null);
      throw new Error("On-Screen Notes isn't looking this picture up any more");
    }
    throw e;
  }
  await rememberArtist(clean, site);
  return lensNext(l.tabId);
}

async function lensMessage(msg, sender) {
  const tabId = sender.tab && sender.tab.id;
  switch (msg.type) {
    case "osn-lens-begin":
      return lensNext(tabId);
    case "osn-lens-state":
      return lensStateFor(tabId, sender.tab && sender.tab.openerTabId);
    case "osn-lens-same":
      return lensSame();
    case "osn-lens-browser":
      return lensFromPage(msg.desc, sender.tab, !!msg.sent);
    case "osn-lens-upload-here": {
      const l = await lensLoad();
      if (!l || l.tabId !== tabId) return { how: "inactive" };
      const picture = await lensPicture(l);
      try {
        const [res] = await api.scripting.executeScript({ target: { tabId, frameIds: [0] }, world: "MAIN", func: uploadToLens, args: [picture] });
        const how = res && res.result;
        return { how: how || "left", picture: how === "none" ? picture : "" };
      } catch {
        // The page left mid-way: on to the results.
        return { how: "left" };
      }
    }
    case "osn-lens-artist":
      return lensTag(msg.author, msg.site, msg.post);
    case "osn-lens-skip": {
      const l = await lensLoad();
      if (!l) return { ok: false, error: "Nothing to skip" };
      // From a page: send it without an artist.
      if (l.mode === "browser") return sendPicked(l, {});
      await appRequest("POST", `/v1/queue/${l.id}/skip`);
      return lensNext(l.tabId);
    }
    case "osn-lens-stop": {
      const l = await lensLoad();
      if (l && l.mode === "browser") {
        await lensSave(null);
        lensFiles.delete(l.id);
        await Promise.resolve(api.tabs.remove(l.tabId)).catch(() => {});
        return { ok: true };
      }
      await appRequest("POST", "/v1/queue/stop").catch(() => {});
      await lensSave(null);
      return { ok: true };
    }
  }
  return { ok: false, error: "unknown" };
}

// "Tag as the artist" on a link (who it points at) or a highlighted name.
async function tagFromMenu(info, tab) {
  // A right-clicked link names who it points at; else the highlighted name.
  tagWith({ href: info.linkUrl || "", text: info.selectionText || info.linkText || "", selection: info.selectionText || "", page: info.pageUrl || "" }, tab, false);
}

// The "Tag as the artist" key: the highlighted name first (picked on
// purpose), else the link under the pointer.
async function tagHovered(tab) {
  if (!(await ensureContent(tab))) return;
  const info = await api.tabs.sendMessage(tab.id, { type: "osn-hovered-link" }, { frameId: 0 }).catch(() => null);
  // A note's artist box took it.
  if (info && info.handled) return;
  tagWith(info || {}, tab, true);
}

// Tag the picture being looked up with who `info` names: a link (`href`,
// its `text`), or a highlighted name (`selection`).
async function tagWith(info, tab, selectionFirst) {
  const S = globalThis.OSNSites;
  const fromLink = () => (info.href ? S.authorFromLink(info.href, info.text || "") : null);
  const fromText = () => (info.selection ? { author: S.handleFromText(info.selection), site: "", post: info.page || "" } : null);
  const who = selectionFirst ? fromText() || fromLink() : fromLink() || fromText();
  if (!who || !who.author) {
    toast(tab, "No name to read there — point at the artist's link, or highlight their name", "error");
    return;
  }
  toast(tab, `Tagging #${who.author}…`, "");
  try {
    await lensTag(who.author, who.site, who.post || info.href || "");
    toast(tab, `Tagged #${who.author} in On-Screen Notes`, "ok");
  } catch (e) {
    toast(tab, e.message || String(e), "error");
  }
}

// Chrome's service worker has no `OSNSites` unless it is loaded here;
// Firefox's event page has no `importScripts`, and does not need it.
if (typeof importScripts === "function") {
  try {
    importScripts("sites.js");
  } catch {
    /* names fall back to the page's */
  }
}
