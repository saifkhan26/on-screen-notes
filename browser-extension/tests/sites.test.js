// Run with: node --test browser-extension/tests/
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const S = require("../sites.js");

test("X posts name their author in the address", () => {
  assert.deepEqual(S.authorFromUrl("https://x.com/Antin_Illust/status/1789?s=20"), {
    author: "Antin_Illust",
    site: "X",
    post: "https://x.com/Antin_Illust/status/1789",
  });
  assert.equal(S.authorFromUrl("https://twitter.com/abc/status/5/photo/1").author, "abc");
  assert.equal(S.authorFromUrl("https://x.com/home"), null);
  assert.equal(S.authorFromUrl("https://x.com/i/status/123"), null);
  assert.equal(S.authorFromUrl("https://x.com/someone"), null);
});

test("Instagram addresses name the author when they hold it", () => {
  assert.deepEqual(S.authorFromUrl("https://www.instagram.com/kaizin.art/p/C1x2Y3/?img_index=2"), {
    author: "kaizin.art",
    site: "Instagram",
    post: "https://www.instagram.com/kaizin.art/p/C1x2Y3/",
  });
  assert.equal(S.authorFromUrl("https://www.instagram.com/nod.artss/reel/Abc/").author, "nod.artss");
  assert.equal(S.authorFromUrl("https://www.instagram.com/p/C1x2Y3/"), null);
  assert.equal(S.authorFromUrl("https://www.instagram.com/explore/p/x/"), null);
  assert.equal(S.authorFromUrl("https://www.instagram.com/"), null);
});

test("other sites", () => {
  assert.equal(S.authorFromUrl("https://bsky.app/profile/artist.bsky.social/post/3k").author, "artist");
  assert.equal(S.authorFromUrl("https://bsky.app/profile/did:plc:abc/post/3k"), null);
  assert.equal(S.authorFromUrl("https://www.deviantart.com/someone/art/Title-123").author, "someone");
  assert.equal(S.authorFromUrl("https://drawer.tumblr.com/post/123/slug").author, "drawer");
  assert.equal(S.authorFromUrl("https://www.tumblr.com/drawer/7234567").author, "drawer");
  assert.equal(S.authorFromUrl("https://painter.artstation.com/projects/abc").author, "painter");
  assert.equal(S.authorFromUrl("https://www.artstation.com/artwork/abc"), null);
  assert.equal(S.authorFromUrl("https://www.pinterest.com/pin/123/"), null);
  assert.equal(S.authorFromUrl("not a url"), null);
});

test("X post links", () => {
  assert.deepEqual(S.xPostFromHref("/Abc_1/status/42", "https://x.com/home"), { author: "Abc_1", post: "https://x.com/Abc_1/status/42" });
  assert.equal(S.xPostFromHref("/home", "https://x.com/"), null);
});

test("bigger versions of pictures come first", () => {
  assert.deepEqual(S.biggerUrls("https://pbs.twimg.com/media/GxY12ab?format=jpg&name=small"), [
    "https://pbs.twimg.com/media/GxY12ab?format=jpg&name=orig",
    "https://pbs.twimg.com/media/GxY12ab?format=jpg&name=small",
  ]);
  assert.deepEqual(S.biggerUrls("https://pbs.twimg.com/media/GxY12ab.jpg:large"), [
    "https://pbs.twimg.com/media/GxY12ab.jpg:orig",
    "https://pbs.twimg.com/media/GxY12ab.jpg:large",
  ]);
  assert.deepEqual(S.biggerUrls("https://i.pinimg.com/236x/aa/bb/cc/abc.jpg"), [
    "https://i.pinimg.com/originals/aa/bb/cc/abc.jpg",
    "https://i.pinimg.com/736x/aa/bb/cc/abc.jpg",
    "https://i.pinimg.com/236x/aa/bb/cc/abc.jpg",
  ]);
  assert.deepEqual(S.biggerUrls("https://i.pinimg.com/originals/aa/abc.gif"), ["https://i.pinimg.com/originals/aa/abc.gif"]);
  const art = S.biggerUrls("https://cdna.artstation.com/p/assets/images/images/012/345/678/medium/x.jpg?1");
  assert.equal(art[0], "https://cdna.artstation.com/p/assets/images/images/012/345/678/4k/x.jpg?1");
  assert.equal(art[1], "https://cdna.artstation.com/p/assets/images/images/012/345/678/large/x.jpg?1");
  assert.deepEqual(S.biggerUrls("https://example.com/a.png"), ["https://example.com/a.png"]);
});

test("the biggest srcset candidate is picked", () => {
  const ig = "https://scontent.cdninstagram.com/a.jpg?x=1 640w,https://scontent.cdninstagram.com/b.jpg?x=1 1080w,https://scontent.cdninstagram.com/c.jpg 750w";
  assert.equal(S.largestFromSrcset(ig, "https://www.instagram.com/"), "https://scontent.cdninstagram.com/b.jpg?x=1");
  assert.equal(S.largestFromSrcset(["a.jpg 1x, b.jpg 2x", "c.jpg 1500w"], "https://e.com/p/"), "https://e.com/p/b.jpg");
  assert.equal(S.largestFromSrcset("", "https://e.com/"), null);
  assert.equal(S.largestFromSrcset(null, "https://e.com/"), null);
});

test("feeds are told from single posts", () => {
  assert.equal(S.isFeedUrl("https://x.com/home"), true);
  assert.equal(S.isFeedUrl("https://x.com/a/status/1"), false);
  assert.equal(S.isFeedUrl("https://www.instagram.com/"), true);
  assert.equal(S.isFeedUrl("https://www.instagram.com/kaizin.art/"), true);
  assert.equal(S.isFeedUrl("https://www.instagram.com/p/C1/"), false);
  assert.equal(S.isFeedUrl("https://www.instagram.com/reels/C1/"), false);
  assert.equal(S.isFeedUrl("https://www.instagram.com/kaizin.art/reel/C1/"), false);
  assert.equal(S.isFeedUrl("https://www.youtube.com/watch?v=x"), false);
  assert.equal(S.isFeedUrl("https://www.youtube.com/"), true);
  assert.equal(S.isFeedUrl("https://www.pinterest.com/pin/123/"), false);
  assert.equal(S.isFeedUrl("https://example.com/"), true);
  assert.equal(S.isFeedUrl("https://example.com/video/1"), false);
});

test("cookies are written the way yt-dlp reads them", () => {
  const text = S.netscapeCookies([
    { name: "sessionid", value: "abc", domain: ".instagram.com", hostOnly: false, path: "/", secure: true, httpOnly: true, expirationDate: 1800000000.5 },
    { name: "csrftoken", value: "x1", domain: "www.instagram.com", hostOnly: true, path: "/", secure: true, httpOnly: false, session: true },
    { name: "bad\tname", value: "v", domain: ".a.com", path: "/" },
  ]);
  const lines = text.trim().split("\n");
  assert.equal(lines[0], "# Netscape HTTP Cookie File");
  assert.equal(lines[1], "#HttpOnly_.instagram.com\tTRUE\t/\tTRUE\t1800000000\tsessionid\tabc");
  assert.equal(lines[2], "www.instagram.com\tFALSE\t/\tTRUE\t0\tcsrftoken\tx1");
  assert.equal(lines.length, 3);
});

test("result links name who they point at", () => {
  const g = "https://www.google.com/url?sa=t&q=https%3A%2F%2Fx.com%2FAntin_Illust%2Fstatus%2F12&usg=x";
  assert.equal(S.unwrapGoogle(g), "https://x.com/Antin_Illust/status/12");
  assert.deepEqual(S.authorFromLink(g, ""), { author: "Antin_Illust", site: "X", post: "https://x.com/Antin_Illust/status/12" });
  assert.deepEqual(S.authorFromLink("https://x.com/Antin_Illust", ""), { author: "Antin_Illust", site: "X", post: "" });
  assert.equal(S.authorFromLink("https://x.com/Antin_Illust/media", "").author, "Antin_Illust");
  assert.equal(S.authorFromLink("https://x.com/home", ""), null);
  assert.equal(S.authorFromLink("https://x.com/search?q=a", ""), null);
  assert.equal(S.authorFromLink("https://www.instagram.com/kaizin.art/", "").author, "kaizin.art");
  assert.equal(S.authorFromLink("https://www.instagram.com/explore/", ""), null);
  assert.deepEqual(S.authorFromLink("https://www.instagram.com/p/C1x/", "kaizin.art on Instagram: \"sketch\""), {
    author: "kaizin.art",
    site: "Instagram",
    post: "https://www.instagram.com/p/C1x/",
  });
  assert.equal(S.authorFromLink("https://www.instagram.com/p/C1x/", "Kai (@kaizin.art) • Instagram photos").author, "kaizin.art");
  assert.equal(S.authorFromLink("https://www.instagram.com/p/C1x/", "a picture"), null);
  assert.equal(S.authorFromLink("https://www.artstation.com/painter", "").author, "painter");
  assert.equal(S.authorFromLink("https://www.artstation.com/artwork/abc", ""), null);
  assert.equal(S.authorFromLink("https://www.deviantart.com/someone", "").author, "someone");
  assert.equal(S.authorFromLink("https://bsky.app/profile/drawer.bsky.social", "").author, "drawer");
  assert.equal(S.authorFromLink("https://www.pinterest.com/pin/1/", ""), null);
  assert.equal(S.authorFromLink("https://www.google.com/search?q=x", ""), null);
});

test("highlighted names become tags", () => {
  assert.equal(S.handleFromText("by @Antin_Illust"), "Antin_Illust");
  assert.equal(S.handleFromText("  Kai Zin "), "Kai-Zin");
  assert.equal(S.handleFromText("Ilya (illustrator)!"), "Ilya-illustrator");
});

test("keys are named by where they are, with what is held", () => {
  assert.equal(S.keyCombo({ code: "KeyD", altKey: true, shiftKey: true }), "Alt+Shift+D");
  assert.equal(S.keyCombo({ code: "Digit7", ctrlKey: true }), "Ctrl+7");
  assert.equal(S.keyCombo({ code: "Numpad3" }), "Num3");
  assert.equal(S.keyCombo({ code: "F2", metaKey: true }), "Meta+F2");
  assert.equal(S.keyCombo({ code: "ShiftLeft", shiftKey: true }), "");
  assert.equal(S.keyCombo({ code: "AltRight", altKey: true }), "");
  assert.equal(S.keyCombo({}), "");
});

test("keys the browser keeps are refused, plain ones come with a warning", () => {
  assert.equal(S.keyCheck("Ctrl+W").ok, false);
  assert.equal(S.keyCheck("Escape").ok, false);
  assert.deepEqual(S.keyCheck("Alt+Shift+D"), { ok: true, note: "" });
  const plain = S.keyCheck("S");
  assert.equal(plain.ok, true);
  assert.match(plain.note, /typing/);
  assert.equal(S.keyCheck("Shift+S").note !== "", true);
  assert.deepEqual(S.keyCheck(""), { ok: true, note: "" });
});

test("every action has a default (maybe none) and the defaults don't clash", () => {
  const d = S.defaultKeys();
  assert.equal(Object.keys(d).length, S.KEY_ACTIONS.length);
  const bound = Object.values(d).filter(Boolean);
  assert.equal(new Set(bound).size, bound.length);
  for (const k of bound) assert.equal(S.keyCheck(k).ok, true, k);
});

test("saved keys win; a new action's default gives way to a key the user took", () => {
  assert.deepEqual(S.mergeKeys(null), S.defaultKeys());
  // Saved before "send-tagged" existed: the user had put Alt+Shift+F on "post".
  const keys = S.mergeKeys({ send: "Alt+Shift+D", post: "Alt+Shift+F", pick: "" });
  assert.equal(keys.post, "Alt+Shift+F");
  assert.equal(keys["send-tagged"], "", "not a second action on the same key");
  assert.equal(keys.pick, "", "taken off by the user, stays off");
  assert.equal(keys.who, "Alt+Shift+W", "new and free: its default");
});

test("every key action is a browser shortcut too, and only those", () => {
  const manifest = JSON.parse(require("node:fs").readFileSync(require("node:path").join(__dirname, "..", "manifest.json"), "utf8"));
  assert.deepEqual(Object.keys(manifest.commands).sort(), S.KEY_ACTIONS.map((a) => a.id).sort());
});

test("highlighted text: a text box's (not a password's), else the page's", () => {
  const page = (sel, active) => ({ activeElement: active, defaultView: { getSelection: () => sel } });
  assert.equal(S.selectionText(page("  Some words\nmore  ", null)), "Some words\nmore");
  const box = { tagName: "TEXTAREA", type: "textarea", value: "hello there world", selectionStart: 6, selectionEnd: 11 };
  assert.equal(S.selectionText(page("page text", box)), "there");
  const empty = { ...box, selectionStart: 3, selectionEnd: 3 };
  assert.equal(S.selectionText(page("page text", empty)), "page text");
  const secret = { tagName: "INPUT", type: "password", value: "hunter2", selectionStart: 0, selectionEnd: 7 };
  assert.equal(S.selectionText(page("", secret)), "");
});

test("a repost's text names who made the art", () => {
  assert.equal(S.creditIn("Beautiful piece! Art by @kaizin.art", "artdaily"), "kaizin.art");
  assert.equal(S.creditIn("🎨: @Antin_Illust\n#art #anime", "artdaily"), "Antin_Illust");
  assert.equal(S.creditIn("🖌️ @inkyfox", "artdaily"), "inkyfox");
  assert.equal(S.creditIn("Credit — @someone_draws.", "x"), "someone_draws");
  assert.equal(S.creditIn("wow (by @punipaws)", "x"), "punipaws");
  assert.equal(S.creditIn("illustration: @a.b.c", "x"), "a.b.c");
  assert.equal(S.creditIn("Follow @artdaily for more", "artdaily"), "", "no credit words");
  assert.equal(S.creditIn("art by @artdaily", "ArtDaily"), "", "never the poster");
  assert.equal(S.creditIn("", "x"), "");
});

test("file names from addresses", () => {
  assert.equal(S.nameFromUrl("https://pbs.twimg.com/media/GxY12ab.jpg:orig"), "GxY12ab.jpg");
  assert.equal(S.nameFromUrl("https://e.com/a/My%20Pic.png?x=1"), "My Pic.png");
  assert.equal(S.nameFromUrl("blob:https://e.com/123"), "");
  assert.equal(S.nameFromUrl("https://e.com/"), "");
});

test("number keys: one per slide, all sending tagged", () => {
  const keys = S.KEY_ACTIONS.filter((a) => a.slot);
  assert.deepEqual(keys.map((a) => a.slot), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
  assert.ok(keys.every((a) => a.mode === "tagged" && a.where === "pointer"));
  const press = (code) => S.keyCombo({ code, altKey: true, shiftKey: true });
  assert.deepEqual(keys.map((a) => a.key), keys.map((a) => press(`Digit${a.slot}`)));
});

test("slides are offered by number or name", () => {
  const all = ["", "hands", "poses 1", "Old hands", ...Array(10).fill("")].map((name, index) => ({ index, name }));
  const numbers = (typed) => S.matchSlides(all, [all[3], all[0]], typed).map((s) => s.index + 1);
  assert.deepEqual(numbers(""), [4, 1], "the last visited until something is typed");
  assert.deepEqual(numbers("hands"), [2, 4], "names that start with it first");
  assert.deepEqual(numbers("1"), [1, 3, 10, 11, 12, 13, 14], "that slide, names with it, then numbers that start with it");
  assert.deepEqual(numbers("Slide 14"), [14]);
  assert.deepEqual(numbers("nothing"), []);
  assert.equal(S.slideTitle(all[1]), "Slide 2 · hands");
  assert.equal(S.slideTitle(all[0]), "Slide 1");
});

test("a copy tagged with someone else says so", () => {
  const ways = [["kaizin_art"], ["kzn", "antin"]];
  assert.deepEqual(S.otherTags(ways, ["painter"]), ways);
  assert.deepEqual(S.otherTags(ways, ["painter", undefined, ""]), ways, "no names say nothing");
  assert.deepEqual(S.otherTags(ways, ["Kaizin.Art"]), [], "another spelling of it");
  assert.deepEqual(S.otherTags(ways, ["painter", "", "Antin"]), [], "linked to one of them");
  assert.deepEqual(S.otherTags([["___"]], ["..."]), [["___"]], "no letters to compare");
  assert.deepEqual(S.otherTags([], ["painter"]), []);
  assert.equal(S.tagWords(["kaizin_art"]), "#kaizin_art");
  assert.equal(S.tagWords(["a", "b", "c", "d"]), "#a #b +2");
});

test("a send that may work in a moment is tried again, then gives up", async () => {
  const waits = [0, 0, 0];
  let n = 0;
  const heard = [];
  const r = await S.keepTrying(
    async (more) => {
      n++;
      return n < 3 ? { ok: false, error: "Couldn't reach x.com", retry: true, more } : { ok: true, more };
    },
    { waits, again: (why, k, of) => heard.push(`${why} ${k}/${of}`) },
  );
  assert.deepEqual(r, { ok: true, more: true });
  assert.deepEqual(heard, ["Couldn't reach x.com 2/4", "Couldn't reach x.com 3/4"]);
  // Never answering, or throwing, is a reason to try again; the last try is told it is the last.
  const told = [];
  const gone = await S.keepTrying(async (more) => (told.push(more), n++ % 2 ? null : Promise.reject(new Error("port closed"))), { waits });
  assert.equal(gone.ok, false);
  assert.match(gone.error, /stopped the extension.*tried 4 times/);
  assert.deepEqual(told, [true, true, true, false]);
  // A refusal that won't change is not tried again.
  let tries = 0;
  const locked = await S.keepTrying(async () => (tries++, { ok: false, error: "slide 2 is locked" }), { waits });
  assert.deepEqual([tries, locked.error], [1, "slide 2 is locked"]);
});

test("a lazy picture's real address is found where sites keep it", () => {
  const of = (attrs, sets) => S.lazyUrls((n) => attrs[n] ?? null, "https://blog.example/post/1", sets);
  assert.deepEqual(of({ "data-src": "/img/full.jpg" }), ["https://blog.example/img/full.jpg"]);
  assert.deepEqual(of({ "data-srcset": "a-300.jpg 300w, a-1600.jpg 1600w", "data-src": "//cdn.example/a.jpg" }), ["https://blog.example/post/a-1600.jpg", "https://cdn.example/a.jpg"]);
  assert.deepEqual(of({}, ["b.webp 2x, c.webp 1x"]), ["https://blog.example/post/b.webp"]);
  // Flags, numbers and blanks other scripts keep there are no addresses.
  assert.deepEqual(of({ "data-lazy": "true", "data-original": "1234", "data-src": "data:image/gif;base64,R0lGOD", "data-full-src": "javascript:alert(1)" }), []);
});

test("a picture shown at twice its size or more looks like a stand-in", () => {
  assert.equal(S.stretched(32, 24, { w: 640, h: 480 }), true);
  assert.equal(S.stretched(500, 400, { w: 640, h: 480 }), false);
  // Cropped to fill (a banner of a tall picture): only one side is stretched.
  assert.equal(S.stretched(600, 900, { w: 600, h: 100 }), false);
  assert.equal(S.stretched(0, 0, { w: 640, h: 480 }), false); // not loaded: can't say
  assert.equal(S.stretched(32, 24, null), false);
});

test("ArtStation and Cara links name their artists, and their other pages no one", () => {
  assert.equal(S.authorFromLink("https://www.artstation.com/projects/1Lwrd2", ""), null);
  assert.equal(S.authorFromLink("https://www.artstation.com/subscribe", ""), null);
  assert.deepEqual(S.authorFromLink("https://cara.app/spices", ""), { author: "spices", site: "Cara", post: "" });
  assert.equal(S.authorFromLink("https://cara.app/spices/portfolio/all", "").author, "spices");
  for (const p of ["", "explore", "post/c1d9b75f-e35f-42d9-9cf8-d90a01c1c0ba", "search?q=oc&type=posts", "login"]) assert.equal(S.authorFromLink(`https://cara.app/${p}`, ""), null, p);
});

test("whose pictures a profile page shows", () => {
  assert.equal(S.ownerOfPage("https://www.artstation.com/ulysses-graphics").author, "ulysses-graphics");
  assert.equal(S.ownerOfPage("https://www.artstation.com/ulysses-graphics/albums/12").author, "ulysses-graphics");
  assert.equal(S.ownerOfPage("https://cara.app/spices").author, "spices");
  // What they like or collect is others'.
  for (const u of ["https://www.artstation.com/ulysses-graphics/likes", "https://www.artstation.com/ulysses-graphics/collections/3", "https://cara.app/spices/likes", "https://cara.app/spices/all"]) assert.equal(S.ownerOfPage(u), null, u);
  assert.equal(S.ownerOfPage("https://www.artstation.com/?sort_by=trending"), null);
  assert.equal(S.ownerOfPage("https://www.artstation.com/trending"), null);
  assert.equal(S.ownerOfPage("https://x.com/someone"), null);
});

test("what to ask ArtStation and Cara, and who their answers name", () => {
  assert.equal(S.artstationWork("https://www.artstation.com/artwork/1Lwrd2?album=1"), "1Lwrd2");
  assert.equal(S.artstationWork("https://www.artstation.com/projects/1Lwrd2"), "1Lwrd2");
  assert.equal(S.artstationWork("https://www.artstation.com/ulysses-graphics"), "");
  assert.equal(S.artstationWork("https://example.com/artwork/1Lwrd2"), "");
  assert.equal(S.artstationUser('{"id":1,"user":{"username":"ulysses-graphics","full_name":"ULYSSES GRAPHICS"}}'), "ulysses-graphics");
  for (const s of ["", "<html>Just a moment</html>", "{}", '{"user":{"username":"a b"}}']) assert.equal(S.artstationUser(s), "", s);
  const id = "c1d9b75f-e35f-42d9-9cf8-d90a01c1c0ba";
  assert.equal(S.caraPost(`https://cara.app/post/${id}`), id);
  assert.equal(S.caraPost(`https://images.cara.app/production/posts/${id}/1797413198385-rw6gpskpcfi.jpg?verify=1&width=384`), id);
  assert.equal(S.caraPost(`https://images.cara.app/production/profiles/${id}/me.jpg`), "");
  assert.equal(S.caraPost(""), "");
  // Most covers are named for who posted them; the rest by time.
  const cover = (name) => S.caraFileUser(`https://images.cara.app/production/posts/${id}/${name}?verify=1&width=384`);
  assert.equal(cover("inkvisage-cA4_qe25haqu7m8PvKuWD-post-cover-image.jpeg"), "inkvisage");
  assert.equal(cover("pinkertonart---3zzlJWB2RhRjizcp6Cu-post-cover-image.jpeg"), "pinkertonart");
  assert.equal(cover("two-words-jakBsHQ4inG5SxilqAc37-post-cover-image.jpeg"), "two-words");
  assert.equal(cover("1797612928844-4551ds3fm08.jpg"), "");
  assert.equal(S.caraFileUser("https://example.com/a-cA4_qe25haqu7m8PvKuWD-post-cover-image.jpeg"), "");
  assert.equal(S.caraUser("<head><title>Alex Cheng (@spices)  | Cara - Artist Social &amp; Portfolio Platform</title>"), "spices");
  assert.equal(S.caraUser("<title>Al (@old) (@new.one) | Cara - Artist</title>"), "new.one");
  assert.equal(S.caraUser("<title>Cara | Artist Social &amp; Portfolio Platform</title><p>(@x) | Cara"), "");
});
