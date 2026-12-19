// Run with: node --test browser-extension/tests/
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const T = require("../taught.js");

test("pages of one kind have one shape", () => {
  assert.equal(T.pageShape("https://site.example/"), "/");
  assert.equal(T.pageShape("https://site.example/en/artworks/123"), "/artworks/*");
  assert.equal(T.pageShape("https://site.example/gallery/123456/Some-Title"), "/gallery/*/*");
  // The artist's own part differs from one page to the next.
  assert.equal(T.pageShape("https://site.example/alice/art/title", "Alice"), "/*/art/*");
  assert.ok(T.matchShape("/artworks/*", "https://site.example/artworks/9"));
  assert.ok(T.matchShape("/artworks/*", "https://site.example/ja/artworks/9"));
  assert.ok(!T.matchShape("/artworks/*", "https://site.example/users/9"));
  assert.ok(!T.matchShape("/", "https://site.example/artworks/9"));
  assert.ok(!T.matchShape("/", "not a url"));
});

test("a name is read as it is shown", () => {
  assert.equal(T.textName("  John   Smith "), "John-Smith");
  assert.equal(T.textName("by John Smith"), "John-Smith");
  assert.equal(T.textName("Art by John Smith"), "John-Smith");
  assert.equal(T.textName("Artist: @kaizin.art"), "kaizin.art");
  assert.equal(T.textName("Byron"), "Byron");
  // A sentence is no name.
  assert.equal(T.textName("this is what I made for the weekly challenge"), "");
  assert.equal(T.textName(""), "");
});

test("a link to an artist is told from others, and names them", () => {
  const page = "https://www.site.example/gallery/1/Title";
  const kind = (href, text) => T.linkKind(href, page, text);
  // Their handle in the address goes before the name it shows.
  const own = kind("/gfxguy", "John Smith");
  assert.equal(own.name, "gfxguy");
  assert.equal(T.linkName(own.link, "/other-one", page, "Other"), "other-one");
  assert.equal(T.linkName(own.link, "/gallery/2", page, ""), null);
  assert.equal(T.linkName(own.link, "/about", page, "About"), null);
  // An id names no one: the text does.
  const byId = kind("/en/users/12345", "John Smith");
  assert.equal(byId.name, "");
  assert.equal(T.linkName(byId.link, "/en/users/777", page, "Jane"), "");
  assert.equal(T.linkName(byId.link, "/en/tags/777", page, "Jane"), null);
  // With more in the address, the part that is the name shown.
  const deep = kind("/artists/john-smith/portfolio", "John Smith");
  assert.equal(deep.name, "john-smith");
  assert.equal(T.linkName(deep.link, "/artists/jane/portfolio", page, ""), "jane");
  // john.site.example, and another site's link that sites.js reads.
  const label = kind("https://john.site.example/", "John");
  assert.deepEqual(label, { link: { on: "label" }, name: "john" });
  assert.equal(T.linkName(label.link, "https://jane.site.example/", page, ""), "jane");
  assert.equal(kind("https://x.com/Antin_Illust", "my X").name, "Antin_Illust");
  // Home, and places that say nothing.
  assert.equal(kind("/", "Home"), null);
  assert.equal(kind("https://elsewhere.example/john", "John"), null);
  assert.equal(kind("javascript:void(0)", "John"), null);
});

test("classes a build tool made up aren't relied on", () => {
  assert.equal(T.classSelector("owner-name"), ".owner-name");
  assert.equal(T.classSelector("userName"), ".userName");
  assert.equal(T.classSelector("UserInfo_name__3kXyZ"), '[class*="UserInfo_name__"]');
  assert.equal(T.classSelector("Project-owner-k3Qz"), '[class*="Project-owner-"]');
  for (const c of ["css-1x2y3z", "sc-bdVaJa", "ng-tns-c365938379-2", "x1lliihq", "is-active", "active"]) assert.equal(T.classSelector(c), "", c);
});

test("teaching the same kind of page again takes the old rule's place", () => {
  const rule = (shape, card, eg) => ({ sels: ["a"], read: "link", shape, card, eg });
  let rules = T.added(undefined, rule("/a/*", false, "one"));
  rules = T.added(rules, rule("/", true, "two"));
  rules = T.added(rules, rule("/a/*", false, "three"));
  assert.deepEqual(rules.map((r) => r.eg), ["three", "two"]);
  for (let i = 0; i < 20; i++) rules = T.added(rules, rule(`/k${i}/*`, false, `${i}`));
  assert.equal(rules.length, 8);
  assert.equal(rules[0].eg, "19");
});

test("forgetting a rule leaves the others", () => {
  const a = { sels: ["a"], read: "link", shape: "/", card: true, eg: "a" };
  const b = { sels: ["b"], read: "text", shape: "/x/*", card: false, eg: "b" };
  const all = { "one.example": [a, b], "two.example": [a] };
  // As storage gives it back: equal, not the same object.
  const left = T.without(all, "one.example", { ...a });
  assert.deepEqual(left, { "one.example": [b], "two.example": [a] });
  assert.deepEqual(T.without(left, "two.example", a), { "one.example": [b] });
  assert.equal(all["one.example"].length, 2);
});
