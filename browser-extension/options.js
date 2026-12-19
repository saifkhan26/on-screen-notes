"use strict";
const api = globalThis.browser ?? globalThis.chrome;
const DEFAULT_PORT = 47823;
const ALL = { origins: ["<all_urls>"] };
const $ = (id) => document.getElementById(id);

async function refresh() {
  $("state").textContent = "Checking…";
  const s = await api.runtime.sendMessage({ type: "osn-status" }).catch(() => ({ running: false }));
  if (!s.running) $("state").textContent = "On-Screen Notes isn't answering — is it running, with “Receive from the browser” on?";
  else if (!s.paired) $("state").textContent = "On-Screen Notes is running, but this browser isn't connected yet — press Connect.";
  else $("state").textContent = `Connected to On-Screen Notes ${s.version}.`;
  const has = await api.permissions.contains(ALL).catch(() => true);
  $("access").hidden = has;
}

$("check").addEventListener("click", refresh);

$("connect").addEventListener("click", async () => {
  $("state").textContent = "Waiting — press Connect in On-Screen Notes…";
  const r = await api.runtime.sendMessage({ type: "osn-connect" }).catch((e) => ({ ok: false, error: String(e) }));
  if (r.ok) refresh();
  else $("state").textContent = r.error;
});

$("grant").addEventListener("click", async () => {
  await api.permissions.request(ALL).catch(() => false);
  refresh();
});

$("save").addEventListener("click", async () => {
  const port = Math.round(Number($("port").value));
  if (!(port >= 1024 && port <= 65535)) {
    $("state").textContent = "A port is a number from 1024 to 65535.";
    return;
  }
  await api.storage.local.set({ port });
  refresh();
});

// ---- Keys -----------------------------------------------------------

const S = globalThis.OSNSites;
let keys = S.defaultKeys();
let recording = null; // the action id whose key is being pressed

async function loadKeys() {
  const s = await api.storage.local.get({ keys: null });
  keys = S.mergeKeys(s.keys);
}

async function saveKeys() {
  await api.storage.local.set({ keys });
}

// The number keys' slides (`slots` in storage, as background.js keeps
// them), and every slide the app has.
let slots = {};
let slides = [];

// Which slide number key `n` sends to, to pick.
function slidePick(n) {
  const pick = document.createElement("select");
  pick.setAttribute("aria-label", `Slide for number key ${n}`);
  const add = (text, value) => {
    const o = document.createElement("option");
    o.textContent = text;
    o.value = value;
    pick.appendChild(o);
  };
  add("Ask when it is pressed", "");
  const now = slots[n];
  const at = now ? slides.findIndex((s) => s.index === now.index && s.name === now.name) : -1;
  slides.forEach((s, i) => add(S.slideTitle(s) + (s.locked ? " (locked)" : ""), String(i)));
  // Not on the app's list now (or the app isn't running): kept as it is.
  if (now && at < 0) add(S.slideTitle(now), "kept");
  pick.value = at >= 0 ? String(at) : now ? "kept" : "";
  pick.addEventListener("change", async () => {
    if (pick.value === "kept") return;
    await api.runtime.sendMessage({ type: "osn-set-slot", slot: n, slide: pick.value === "" ? null : slides[Number(pick.value)] }).catch(() => null);
  });
  return pick;
}

async function loadSlides() {
  slots = (await api.storage.local.get({ slots: {} })).slots || {};
  const r = await api.runtime.sendMessage({ type: "osn-slides" }).catch(() => null);
  slides = (r && r.all) || [];
  drawKeys();
}

api.storage.onChanged.addListener((changes, area) => {
  if (area !== "local" || !changes.slots) return;
  slots = changes.slots.newValue || {};
  drawKeys();
});

function drawKeys() {
  $("keys").textContent = "";
  $("slide-keys").textContent = "";
  for (const a of S.KEY_ACTIONS) {
    const table = $(a.slot ? "slide-keys" : "keys");
    const tr = document.createElement("tr");
    const name = document.createElement("td");
    if (a.slot) name.append(`${a.slot} · `, slidePick(a.slot));
    else name.textContent = a.label;
    const cell = document.createElement("td");
    cell.className = "key";
    const b = document.createElement("button");
    b.className = "key";
    if (recording === a.id) {
      b.classList.add("rec");
      b.textContent = "Press keys…";
    } else if (keys[a.id]) {
      b.textContent = keys[a.id];
    } else {
      b.classList.add("none");
      b.textContent = "none";
    }
    b.addEventListener("click", () => {
      recording = recording === a.id ? null : a.id;
      $("keys-note").textContent = recording ? `Press the keys for “${a.label}”` : "";
      drawKeys();
    });
    cell.appendChild(b);
    tr.append(name, cell);
    table.appendChild(tr);
  }
}

document.addEventListener(
  "keydown",
  async (e) => {
    if (!recording) return;
    e.preventDefault();
    e.stopPropagation();
    const id = recording;
    const label = S.KEY_ACTIONS.find((a) => a.id === id).label;
    if (e.code === "Escape") {
      recording = null;
      $("keys-note").textContent = "";
      drawKeys();
      return;
    }
    if (e.code === "Backspace" || e.code === "Delete") {
      keys[id] = "";
      recording = null;
      await saveKeys();
      $("keys-note").textContent = `“${label}” has no key now`;
      drawKeys();
      return;
    }
    const combo = S.keyCombo(e);
    if (!combo) return; // a modifier on its own: wait for the key
    const check = S.keyCheck(combo);
    if (!check.ok) {
      $("keys-note").textContent = check.note;
      return;
    }
    // A key does one thing: the action that had it lets it go.
    const had = S.KEY_ACTIONS.find((a) => a.id !== id && keys[a.id] === combo);
    if (had) keys[had.id] = "";
    keys[id] = combo;
    recording = null;
    await saveKeys();
    const notes = [];
    if (had) notes.push(`Taken from “${had.label}”, which has no key now.`);
    if (check.note) notes.push(check.note + ".");
    $("keys-note").textContent = notes.join(" ");
    drawKeys();
  },
  true,
);

$("keys-reset").addEventListener("click", async () => {
  keys = S.defaultKeys();
  recording = null;
  await saveKeys();
  $("keys-note").textContent = "Back to the defaults";
  drawKeys();
});

$("shortcuts").addEventListener("click", async () => {
  const r = await api.runtime.sendMessage({ type: "osn-open-shortcuts" }).catch(() => null);
  if (!r || !r.ok) $("keys-note").textContent = `Open ${r && r.where ? r.where : "the browser's extension shortcuts"}.`;
});

// ---- While sending ------------------------------------------------------

$("dup").addEventListener("change", () => api.storage.local.set({ dupMode: $("dup").value }));
$("post-chip").addEventListener("change", () => api.storage.local.set({ postChip: $("post-chip").checked }));
$("answer-in").addEventListener("change", () => api.storage.local.set({ answerIn: $("answer-in").value }));

// ---- Never the artist (kept by the app) ----------------------------------

async function drawNever() {
  const list = $("never");
  const r = await api.runtime.sendMessage({ type: "osn-never-list" }).catch(() => null);
  list.textContent = "";
  if (!r || !r.ok) {
    $("never-note").textContent = "The list lives in On-Screen Notes: start it (and connect) to see it.";
    return;
  }
  $("never-note").textContent = r.never.length ? "" : "None yet.";
  for (const handle of r.never) {
    const li = document.createElement("li");
    const name = document.createElement("span");
    name.textContent = `@${handle}`;
    const b = document.createElement("button");
    b.textContent = "Can be the artist";
    b.addEventListener("click", async () => {
      await api.runtime.sendMessage({ type: "osn-never", author: handle, never: false, quiet: true }).catch(() => null);
      drawNever();
    });
    li.append(name, b);
    list.appendChild(li);
  }
}

$("never-add-btn").addEventListener("click", async () => {
  const handle = $("never-add").value.trim().replace(/^@/, "");
  if (!handle) return;
  const r = await api.runtime.sendMessage({ type: "osn-never", author: handle, never: true, quiet: true }).catch(() => null);
  if (r && r.ok) $("never-add").value = "";
  else $("never-note").textContent = (r && r.error) || "Couldn't reach On-Screen Notes";
  drawNever();
});

// ---- Sites you taught it ---------------------------------------------------

const T = globalThis.OSNTaught;

async function drawTaught() {
  const all = (await api.storage.local.get({ taught: {} })).taught || {};
  const list = $("taught");
  list.textContent = "";
  const hosts = Object.keys(all).sort();
  $("taught-note").textContent = hosts.length ? "" : "None yet.";
  for (const host of hosts) {
    for (const rule of all[host]) {
      const li = document.createElement("li");
      const name = document.createElement("span");
      name.textContent = `${host} · taught on @${rule.eg}`;
      name.title = `Pages like ${rule.shape}`;
      const b = document.createElement("button");
      b.textContent = "Forget";
      b.addEventListener("click", async () => {
        const now = (await api.storage.local.get({ taught: {} })).taught || {};
        await api.storage.local.set({ taught: T.without(now, host, rule) });
      });
      li.append(name, b);
      list.appendChild(li);
    }
  }
}

api.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && changes.taught) drawTaught();
});

(async () => {
  const s = await api.storage.local.get({ port: DEFAULT_PORT, dupMode: "ask", postChip: false, answerIn: "browser" });
  $("port").value = s.port;
  $("dup").value = s.dupMode;
  $("post-chip").checked = !!s.postChip;
  $("answer-in").value = s.answerIn === "app" ? "app" : "browser";
  await loadKeys();
  drawKeys();
  loadSlides();
  refresh();
  drawNever();
  drawTaught();
})();
