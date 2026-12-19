# Send to On-Screen Notes — browser extension

Sends pictures, GIFs and videos from Firefox or Chrome straight onto the slide
you have open in On-Screen Notes, with no download step. One codebase for both
browsers (Manifest V3).

- **Right-click** any picture, GIF or video → **Send to On-Screen Notes**. It
  works through the covers sites lay over their pictures (Instagram, Pinterest,
  X): the extension looks at everything under the click, not only the top layer.
- **Pick**: `Alt+Shift+S`, the toolbar button, or **Pick media to send…** in the
  right-click menu. Hover to see what would be sent (and whether it is **on a
  slide already**), the mouse wheel steps to the picture beneath, click sends,
  `Shift`+click picks several and `Enter` sends them, `Ctrl`+click sends a
  video's frame, `Alt`+click records a video as it plays, `Esc` stops.
- **Send what's under the pointer**: `Alt+Shift+D` — no menu, no picker.
- **Send, tagged with who posted it**: `Alt+Shift+F` (or the right-click menu)
  — the same, with the poster's handle put on as a tag right away, spelled as
  the artist's tag you have already (`kaizin.art` joins your `kaizin_art`).
  "Send all pictures of the post, tagged" has a key too (none by default).
- **Is this artist on my slides?**: `Alt+Shift+W` (or the right-click menu)
  over a post, a link to an artist, or their page — or with their name
  highlighted, or a right-clicked link whose text is their name. A note on
  the page says how many things carry their tag, on how many slides; **Show
  in app** (or the same key again) brings On-Screen Notes to the front with
  find open on it. None yet: type a tag you have in the note's box (*Same
  artist as #…*, offered as you type) to link the handle to it, or send the
  post under the pointer tagged. Names match your tags whatever the case and
  punctuation (`Kaizin.Art` finds `#kaizin_art`).
- **Accounts that are never the artist** (reposters, aggregator pages, pinners):
  add one from the note after a tagged send (*@x isn't the artist* — it also
  takes the tag off what you just sent), from the app (right-click a
  `+#handle` chip), or in the options. A tagged send from such an account
  looks for a credit in the post ("art by @x", "🎨 @x", "credit: @x") and tags
  that artist; with none it sends untagged and offers *Find the artist (Lens)*,
  which tags the picture already sent.
- **How many of an artist's you have**: the picker's label and each tile of
  *All media on this page* say `@handle · 34 on your slides` (or `new`, or
  `reposts`). Opt in to a chip on posts in the options (it shows when the
  pointer rests on a post; a click opens them in the app's find).
- **Tagged in the picker and the grid**: `Alt+T` in the picker turns tagging
  with the poster on or off; the grid has a *Tag with poster* switch.
- **Notes on the page**: each thing you do gets its own card, bottom right,
  with the picture it is about. It shows at once with a spinner ("Sending to
  On-Screen Notes…", "Sending 2 of 5…") and turns into what came of it (it
  pulses then). The cards pile up: the latest in front, the ones before it
  behind (their top edges show), and a line over the pile says how those are
  doing ("2 in progress · 1 problem"; red when something failed, yellow for a
  warning). Point at the
  pile and it spreads into a list, the latest at the bottom (it scrolls when
  there are many), with *Close all* for the finished ones. Something still
  under way stays until it is done; errors (red) until you close them (×) or
  use a button on them; warnings (yellow: nothing broke, but look) go by
  themselves after 20 seconds, the rest sooner (the pointer over them holds
  them). They are left out of screen grabs.
- **When a send fails** for a reason that may pass (the site or the app didn't
  answer, or answered "try later", or the connection broke), it is tried again
  by itself — up to 4 times over about 8 seconds, the card saying so. Failed
  for good, the card has *Retry* (*Retry those 3* for several). A try that got
  through but whose answer was lost isn't put on the slide twice. Recordings,
  screenshots and video frames are kept, so *Retry* sends the same one. While a
  send is under way the extension keeps the browser from putting it to sleep
  (it did after 30 seconds, losing slow sends).
- **Closing the tab** (or going to another page in it) doesn't stop a send: the
  page hands it to the extension's background as soon as you ask, and that
  sends, and tries again, with or without the page. What came of it then shows
  in the tab you are in ("Sent 6 of 6 … (its page was closed)"), with *Retry*
  and the box for who made what went with no artist. Closed before the page
  could ask whether to send copies already on a slide, those are left out.
  Only these need the page to stay: a video recorded as it plays, a video file
  the page holds, and a screen grab of a picture the site won't hand over.
  Quitting the browser stops everything.
- **Already on a slide?** Sending a picture you have asks first, on a yellow
  note: the same key again sends it anyway (or *Send it anyway* / *Show it* on
  the note). Several
  at once leave copies out and say how many. Options: Ask / Skip / Send.
  When the copy on your slides has no artist's tag, the note offers
  *Tag it #handle*: who posted it goes on that copy (every copy without an
  artist's tag) instead of sending it again. *Send, tagged* does that by
  itself. Several at once: *Tag the 3 untagged*.
  When the copy is tagged with someone else, the note says with whom and
  lets you choose: *Send as #old* (the tag your copy has), *Send as #new*
  (the same key again does that), or *Same artist*, which links the two
  names so find and counts take them together. Several at once: *Send those
  as #old*, or *Send those, tagged as there* when their tags differ.
- **Screenshot an area**: `Alt+Shift+C` (or the right-click menu). The part
  under the pointer is outlined — the wheel picks a bigger or smaller one,
  a click takes it — or drag your own box (hold `Space` to move it while
  dragging). Hold `Shift` as you let go to adjust it (drag a corner or the box,
  `Enter` takes it). `Enter` alone sends the whole visible page, `Esc` stops.
  *Screenshot the same area again* (a key you set) takes the last box again —
  handy for a paused video's next frame. No need for the browser's own tool.
- **Send highlighted text**: `Alt+Shift+X` (or right-click the highlight) — a
  label on the slide, with your send tags. The label remembers the page: select
  it in the app and the arrange bar's *Open the page* button opens it. Pictures
  sent from the browser have the same button (their post, else their page).
- **Send what's on the clipboard**: `Alt+Shift+V` (or the right-click menu) — a
  picture (a screenshot you copied) or text. The app reads the clipboard, so
  the extension needs no clipboard permission.
- **All media on this page**: `Alt+Shift+A` or the right-click menu — every
  picture, GIF and video on the page as a grid; tick some (or *Select all*, or
  *Select ones not on a slide*) and send them. Tiles already on a slide say
  which. Scroll the page to load more first (Pinterest boards, profiles).
- **Send all pictures in this post**: an X post's pictures, an Instagram
  carousel (stepped through), a Bluesky or Tumblr post's.
- **Send this video frame**: the frame a paused (or playing) video shows.
- **Look in my slides** (a key in the options, or the right-click menu): a
  note says where the picture's copies are (slide numbers and names) and how
  many have no artist's tag — with *Tag it #x* or a box to type who made it.
  **Show in app** (or the same key again) goes to its copy when there is
  one, else opens the app's find with pictures like it. Not on a slide: send
  it from the note. The options can make both lookups go to the app at once.
- **Sent with no artist found** (no poster on the page, or a reposter's post
  that credits no one): the note has a box — type who made it (your artist
  tags are offered as you type; ↑/↓ and Tab pick one) and Enter tags it in
  the app, its copies too. `Alt+Shift+T` (*Tag as the artist*) puts the
  highlighted name, or the link under the pointer, in the box, or moves the
  keyboard to it.
- **Send to** (right-click menu): the open slide, or one of the last visited —
  everything goes there until you change it back.
- **Number keys**, for filling several slides at once: `Alt+Shift+1` … `9` each
  send what's under the pointer to a slide of their own, tagged with who posted
  it, whatever slide is open and whatever *Send to* says. The first time, a key
  asks which slide it is for (type a number or a name, or click one) and then
  sends the picture there. Change it under *Send to → Number keys* or in the
  options. A slide that moved is found by its name; one that is gone is asked
  about again.
- **Where it lands**: beside the picture selected on that slide, else beside the
  last one sent there or selected before you left it — so each slide's row goes
  on by itself, open or not, and wraps at the edge of the view. Esc or a click on
  nothing in the app lets go of the place: the next one lands mid-view. The app
  remembers these places until it is closed.
- **A locked slide** takes nothing: the note says which slide is locked, before
  anything is fetched or recorded, with *Retry* for once you unlocked it.
- **Tags for what you send…** (right-click menu): type some tags once; everything
  you send gets them until you clear them.
- **Who posted it**: on X, Instagram, Bluesky, DeviantArt, Tumblr,
  ArtStation and Cara the poster's handle goes with the picture; on a
  Pinterest pin, the artist of the page the pin links to. Where a page doesn't
  show the handle (ArtStation's and Cara's grids), the extension asks that same
  site whose post it is, waiting at most 4 seconds and only a few at a time;
  with no answer the picture goes untagged, and a site that refuses isn't asked
  again for 5 minutes. *All media on this page* doesn't ask for its labels, only for what
  you send. The app only *offers*
  it as a tag (`+#handle` beside the tag button); nothing is tagged by itself.
  Right-click the offer if the poster is not the artist.
- **Teach it a site**: on any other site, right-click the artist's name and
  choose **This is the artist here (remember for this site)**. The note says
  what it learned (*Use … instead* when the link and the name shown differ, and
  *Forget it*). From then on pictures from that site go with the name that
  stands in the same place: beside each card of a feed, or on a picture's own
  page — teach it once on each, as they are laid out differently. Where it
  finds several names, or none, the picture goes untagged rather than with a
  wrong name. The options list what you taught it; what you teach goes before
  the sites it knows by itself. A site that changes its layout may need
  teaching again.
- **Find the artist, then send…** (right-click a picture): it opens on Google Lens
  in a new tab; pick the artist on the bar there and the picture is sent tagged
  with them (or *Send without an artist*, or *Cancel*).
- The biggest version is fetched where the site has one (X `name=orig`,
  Pinterest `/originals/`, ArtStation `4k`, the largest `srcset` entry). Picture
  types the app can't read (AVIF, SVG…) are turned into PNG first. A picture
  whose file the site refuses is sent as the screen shows it (while its tab is
  in front).
- **Still loading, blurry on the page?** The file itself is fetched, so one
  half loaded comes whole. Behind a blurry stand-in the real one is looked for:
  in the same spot on the page, and where sites keep its address until it is
  loaded (`data-src`, `data-srcset` and the like, or the copy for browsers
  without scripts). The best version is tried again before a smaller one goes
  instead. When what went may still not be the picture in full (a smaller
  version, one shown at twice its size or more, or a screen grab), the note is
  yellow and says why, with *Send it again* for once the page has loaded it
  (that is a new picture: the small one stays on the slide).

- **Videos that only stream** (`blob:` addresses — Instagram, X and most
  players) come in two ways:
  - **Downloaded whole** from their post by the app with
    [yt-dlp](https://github.com/yt-dlp/yt-dlp), when it is installed. The app
    offers to install it (with WinGet) the first time a stream video comes
    without it. The site's cookies go to yt-dlp for that one download, so posts
    you can see while logged in work; the app deletes them right after. A
    carousel post brings up to 6 videos.
  - **Recorded as they play**, when there is no yt-dlp or no post to download
    from (a feed with no post link): the video restarts and is recorded to its
    end (3 minutes at most; `Esc` stops early), without sound. Keep the tab in
    view while it records.
  - **Record video as it plays** in the right-click menu, or `Alt`+click in the
    picker, records whatever the video is.
- When a download fails, the app updates yt-dlp (once a run) and tries again.
  By hand: `winget upgrade yt-dlp.yt-dlp`.
- **Find artist** (for pictures already on your slides): select them in the
  app and press the arrange bar's *Find artist* button (or *Find the artist* in
  the command palette). The app opens a page in your default browser, which the
  extension takes over:
  1. It puts the first picture into Google Lens's own upload box (tried as a
     file, then a paste, then a drop; if Lens takes none, the bar shows the
     picture to drag onto the page or click to copy).
  2. Over the results, a bar lists the artists their links point at
     (`@handle · X ×3`): click who made it. Or right-click any link or a
     highlighted name → **Tag as the artist → On-Screen Notes**, on the
     results or on a page you opened from them. **Same as last: @handle**
     (beside Skip) tags it with the artist you tagged last — often the next
     picture's artist too.
  3. The app tags the picture straight away (undo takes it off) — and its
     copies on other slides — and the tab moves on to the next picture.
     **Skip** and **Stop** are on the bar; the app rings the picture being
     looked up, shows how far it got, and can stop it too.

  Keys on the bar: `1`–`6` pick a chip, `S` is *Same as last*; on Google's pages
  `Space` skips and `Esc` stops. The bar follows the lookup: it comes back on
  every page the lookup tab goes to (an X post opened from the results gets a
  chip for its own author first), and on tabs opened from it.

  Find artist passes over pictures that already have an **artist's tag** (unless
  every selected one has: then they are looked up again), and a picture whose
  copy elsewhere has one gets that tag without a lookup. Which tags are artists:
  every tag you had when this first ran, plus handles picked on Lens or taken
  from posts; tags given while sending (`pose`, `hands`) are not. Find's tag
  list (Ctrl+F, nothing typed) has an **artist** switch on each tag to fix one.

  All of the web side (Google's pages, reading links) is the extension's; the
  app only keeps the list and takes the answers. When Google changes its Lens
  page, the extension is what needs fixing.

## How it talks to the app

The app listens on `http://127.0.0.1:47823` (this computer only; the port is
`browser_link_port` in the app's config, and the extension's options). The first
time you send something, the app asks **Connect the browser extension?** — press
**Connect**, and the extension keeps the token it is given. Web pages can't use
the port: every request needs a header that makes a page's browser ask first,
and the app never says yes to that. Turn it off with **Settings → Browser
extension → Receive from the browser**.

## Installing

### Firefox

Firefox only keeps extensions that Mozilla has signed.

- **To try it now**: open `about:debugging#/runtime/this-firefox` → **Load
  Temporary Add-on…** → pick `manifest.json` in this folder. It stays until
  Firefox closes.
- **To keep it**: sign it for yourself (free, not listed in the store). Once: make
  an account at addons.mozilla.org, create API keys under *Tools → Manage API
  Keys*, and keep them in your environment (then open a new terminal):

  ```powershell
  setx AMO_JWT_ISSUER "user:…"
  ```

  ```powershell
  setx AMO_JWT_SECRET "…"
  ```

  Then, for each new version, one command in this folder: it bumps the version,
  has Mozilla sign it (usually minutes), and opens the signed `.xpi` in Firefox
  to install:

  ```powershell
  .\sign-firefox.ps1
  ```

  It signs a copy made for Firefox, without the manifest's Chrome-only
  `background.service_worker`. To check that copy as Mozilla will, with no
  keys and no new version:

  ```powershell
  .\sign-firefox.ps1 -Check
  ```

  Mozilla sometimes holds a version for a person to review ("Awaiting
  Review" on the add-on's page), even one not listed: that can take days.

- **Firefox Developer Edition or Nightly** can keep it unsigned, with no
  Mozilla step: set `xpinstall.signatures.required` to `false` in
  `about:config` (once), then build an unsigned `.xpi` — no keys, no new
  version — which opens in Developer Edition to install:

  ```powershell
  .\sign-firefox.ps1 -Unsigned
  ```

  It lands in `web-ext-artifacts` as `…-unsigned.xpi`; build again after each
  change. Regular Firefox and Zen ignore that setting and refuse it.

### Chrome, Edge, Brave

`chrome://extensions` → turn on **Developer mode** → **Load unpacked** → pick this
folder. It stays installed.

### After installing

Tabs that were open before need a reload before right-click finds what is under
the cursor (the picker works in them anyway).

### Keys

Set them in the extension's options (`about:addons` → the extension →
*Preferences* in Firefox; *Extension options* in Chrome): every action has a
row — click it and press the new keys (`Esc` keeps the old one, `Backspace`
takes it off). A key moved from one action to another leaves the first without
one, and keys the browser keeps for itself (`Ctrl+W`, `Ctrl+T`…) are refused.
Defaults: `Alt+Shift+D` send what's under the pointer, `Alt+Shift+F` the same,
tagged with who posted it, `Alt+Shift+W` is this artist on my slides?,
`Alt+Shift+C` screenshot an area, `Alt+Shift+X` send highlighted text,
`Alt+Shift+V` send the clipboard, `Alt+Shift+S` the picker, `Alt+Shift+A` all
media on the page, `Alt+Shift+T` *Tag as the artist* while Find artist looks a
picture up (the name you highlighted, else the link under the pointer); the rest
have none. Keys you set before keep their place; a new default that clashes
with one of yours is worth a look in the options.

These work on web pages. Every action is also a *browser shortcut* (none set),
which works even while the address bar has the keyboard: the options' *Browser
shortcuts…* button opens where they are set (`about:addons` → ⚙ → *Manage
Extension Shortcuts* in Firefox, `chrome://extensions/shortcuts` in Chrome).

## Tests

```powershell
node --test browser-extension/tests/sites.test.js browser-extension/tests/taught.test.js
```
