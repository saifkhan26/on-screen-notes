# On-Screen Notes

A cross-platform pressure-sensitive on-screen pen-annotation app written in Rust.

Draw and write directly over anything on your screen — browser, IDE, video,
slides — with a pressure-sensitive pen tablet. The window is transparent and
borderless, holds multiple canvases (←/→ to flip) and supports per-canvas
layers.

---

## Features

- Transparent, borderless, resizable overlay window
- Tiny floating circular activator button (always-on-top)
- Pressure-sensitive ink (Wacom / Huion / XP-Pen / native pen via Wintab on
  Windows, XInput2 on X11, tablet-v2 on Wayland)
- **Krita-parity stroke smoothing** — five algorithms, per-mode knobs (see
  [Stroke smoothing](#stroke-smoothing))
- **Command palette** — `Ctrl+K` opens a search box: type a few letters
  of any command (a tool, an edit, a slide or layer command, any button,
  "go to" a slide by name), see its key, `Enter` runs it. Recently run
  commands come first; what needs a selection only shows with one
- **Find** — `Ctrl+F` finds text labels on every slide by what they say
  (case aside), and anything tagged by its tags; lists each with its
  slide, and goes there: `Enter` walks the matches in turn, `↑` / `↓` or a
  click picks one, and the view glides to it, which flashes
- **Turn 90°** — the arrange bar's turn buttons (beside flip) turn the
  selection a quarter turn left or right about its middle. A group, or
  strokes, turned with these or with the knob keep a turned frame, also
  the next time they are selected; set `arrange.rotate_left` /
  `rotate_right` in hotkeys.toml for keys
- **Tags** — select anything (a picture, a video, a group, strokes) and
  the tag button on the arrange bar takes words for it, separated by
  spaces or commas: `pose ref walk-cycle`. Tags already used are offered
  as you type (click one, or `Tab` for the first). A group counts as one
  when every member has the tag. Tags show on the arrange bar while
  selected; set `arrange.tag` in hotkeys.toml for a key that opens them.
  The slide panel's tag button (or "Every tag" in the command palette)
  opens a list of every tag in the app, in the middle of the screen, with
  its counts: pick some to see only the slides with any of them (going to
  one lights them up there), or rename / remove a tag everywhere
  (locked slides are left alone)
- **Smart guides** — while a selection is moved, its edges and middle
  line up with those of the objects around it (any shown layer, a group
  as one), and a thin line shows each. Hold `Alt` to move freely; turn
  them off with **Smart guides** in the settings
- **Shape snap** — finish a stroke and hold the pen still for half a
  second: it springs into the straight line, triangle, rectangle, other
  polygon (up to six sides), circle or ellipse it was meant to be. See
  [Shape snap](#shape-snap)
- **Pen** for ink on the slide; on a **drawing pad** also Pencil (builds
  up like graphite), Marker (see-through felt tip) and Airbrush (soft
  spray that builds up while held still)
- **Shapes**: rectangle, ellipse, straight line, arrow, freehand arrow,
  with optional animated-dashed border; rectangles and ellipses can be
  filled solid
- **Arrows that connect**: straight, curved or in right angles, from
  object to object, following them wherever they go. See
  [Connecting objects](#connecting-objects)
- **Laser pointer** — strokes fade ~1 s after pen-up
- **Spotlight** — dims everything except a square around the cursor
- **Lasso erase** — draw a closed loop, or click corner by corner for a
  polygon; ink inside gets removed (with undo)
- **Lasso capture** — draw a closed loop, or click corner by corner for a
  polygon; the screen pixels inside become an image on the active layer
- **Select** — pick objects, then move / resize / rotate them with
  handles; multi-select, duplicate, copy / paste, recolour, re-order
- **Text labels** — click to place, type, Enter to commit; the box
  button beside the Text tool puts labels in a rounded box that keeps
  them readable over anything
- **Videos, GIFs & pictures** — drop a video, animated GIF or picture
  onto the canvas (or use the film button); videos and GIFs play /
  pause, scrub, and step frame by frame forward and back. See
  [Videos & GIFs](#videos--gifs)
- **PureRef boards** — drop a `.pur` file (PureRef 1.x or 2.x) to open it
  as a new slide. See [PureRef boards](#pureref-boards)
- **Zoom to fit / zoom to the selection** — `Ctrl+1` shows everything on
  the slide, `Ctrl+2` the selection; hold `C` to look at the selection
  (or the whole slide) and let go to glide back. The view glides there
  rather than jumping
- **Flip the view** — `F` shows the whole slide mirrored left to right,
  `Shift+F` upside down, to check a drawing with fresh eyes; press again
  to go back. Only the view: nothing on the slide changes or is saved,
  it goes back on its own on another slide, and drawing, selecting and
  drawing pads all work while it is flipped
- **Flip** the selection left to right or top to bottom, pictures,
  videos and GIFs included (text moves but keeps reading forwards)
- **A picture's colours** — select one picture and the palette button on
  the bar under the toolbar shows the colours that sum it up: click one
  to draw with it, or keep them all as the toolbar's palette
- **Multiple canvases**, persistent on disk via RON
- **Slide panel** — every slide listed in the bottom-left corner by number
  and name: click one to go there, double-click (or `F2`) to name it,
  `+` (or `Ctrl+N`) to add a slide after the one shown, the arrow-to-line button (or `End`) for the last
  one. **Drag a row** to move the slide (a line shows where it lands), or
  right-click it for Move to the top / up / down / to the bottom (keys
  for the slide shown: `move_slide_up` / `move_slide_down` in
  `hotkeys.toml`, unbound until set). Its name, lock, view, undo
  history and pins go with it. Moving renames the slide files rather
  than rewriting them, so a huge slide moves as fast as an empty one; a
  crash part way is finished on the next start. `Ctrl+Tab` / `Ctrl+Shift+Tab` cycle through the slides by
  number; the clock button switches them to *recently used* order, like
  `Alt+Tab` — a tap flips back to the slide you were on before, holding
  `Ctrl` and tapping again goes further back. The `‹` button folds the
  panel to a small `n/N` tab. Names are kept in `canvases/names.ron`,
  so naming never rewrites a slide
- **Lock a slide** with `Ctrl+R` so nothing on it can change by
  accident: a drag pans, the wheel zooms, the laser and spotlight still
  work, and edit keys (undo, delete, paste…) are refused. A badge under
  the toolbar shows the lock (click it, or `Ctrl+R` again, to unlock);
  locked slides carry a lock in the slide panel. `Ctrl+Shift+R` locks
  every slide at once, or, when all are locked, unlocks them all. Kept in
  `canvases/locks.ron`, so locking never rewrites a slide
- **Big slides open without freezing the app** — a slide still being
  read shows a progress bar while it opens, and its pictures load in
  the background (faint boxes until they arrive) with a count of how
  many are in
- **Pictures are kept as files** — a pasted, captured or inserted
  picture is moved in the background into the `media` folder, byte for
  byte, and the slide keeps only its file name and a small preview, so a
  slide of hundreds of screenshots stays a few MB and saves in a moment.
  Slides from older versions are converted the same way when they load
- **Multiple layers per canvas** (independent visibility + opacity, and
  each layer can be panned / zoomed on its own with `Shift+Space`)
- **Global hotkey screenshot** — saved PNG contains background + ink
- **Screen recording** — GIF (built-in) or MP4 (if ffmpeg on PATH)
- **Pins** — keep objects on screen as you pan and zoom their slide,
  or on every slide, each pin moved and sized on its own. See
  [Pinning](#pinning)
- **Freeze frame** — bake the current screen behind into a new layer
- **Close button** — the × at the end of the toolbar closes the app,
  saving everything first. It asks only when slides deleted this run
  (which undo can bring back until then) would be gone for good

---

## Build

```sh
# Release build (smallest, fastest)
cargo build --release

# Or run directly with logging
RUST_LOG=on_screen_notes=debug cargo run --release
```

Release binary lands in `target/release/on-screen-notes`
(`.exe` on Windows). Expect 6–10 MB after `strip` + `lto`.

### Linux build deps

eframe (wgpu / winit / xkbcommon) and xcap (screenshot) link
against system libs:

```sh
sudo apt-get install -y \
  libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev wayland-protocols libxdo-dev \
  libgtk-3-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev \
  libxcb-xfixes0-dev libxcb-randr0-dev libxcb-xinerama0-dev \
  libxcb-cursor-dev libssl-dev pkg-config
```

### CI builds

Every push (any branch) and every PR to `main` triggers
`.github/workflows/build.yml`, which builds the release binary on
Windows, Ubuntu, and macOS hosted runners. Artifacts are uploaded as
**workflow artifacts** under the Actions tab and kept for 90 days.

To grab the latest CI build: **GitHub repo → Actions → pick a green
run → scroll to Artifacts → download the zip for your OS.**

### Cutting a release

Push a `v*` tag and `.github/workflows/release.yml` builds all three
platforms, zips each binary with `README.md` + sample `hotkeys.toml`,
and publishes a public GitHub Release with the zips attached:

```sh
git tag v0.2.0
git push --tags
```

Releases are **portable** — no installer, no admin rights. Extract
the zip anywhere, run the binary. `hotkeys.toml` auto-writes next to
the binary on first launch.

> First Windows launch shows a SmartScreen warning because the
> binary is unsigned. Click *More info → Run anyway*. A
> code-signing cert would suppress this — not required for personal
> use.

---

## Tools

| Tool | Key | Notes |
|---|---|---|
| Pen | `P` | Smooth ribbon ink |
| Pencil | `B` | Drawing pads only. Soft graphite; going over it again darkens it |
| Marker | `M` | Drawing pads only. See-through felt tip of one width: a stroke never darkens itself, a new one over it does |
| Airbrush | `G` | Drawing pads only. Very soft spray of one size; pressure sets how much it lays, holding still builds it up |
| Laser pointer | `L` | Strokes fade after pen-up |
| Text | `T` | Click anywhere, type, Enter commits. The box button beside it puts labels in a box (for selected labels too) |
| Spotlight | `S` | Press again to exit |
| Lasso erase | `X` | Draw closed loop, or click corners for a polygon (closes like Lasso capture's). On an open drawing pad it rubs out the pixels inside, then gives the brush back (`Esc` cancels it) |
| Lasso capture | `Shift+X` | Draw closed loop → image object on the active layer. Or click corners for a polygon: click the first corner, double-click or `Enter` to close, `Backspace` takes back a corner |
| Select | `V` | See [Selecting and transforming](#selecting-and-transforming) |
| Eyedropper | `I` | One-shot — next click picks a pixel |
| Eraser | `Ctrl` (hold) | Modifier — pen erases the ink it touches while held |
| Rectangle | `R` | |
| Ellipse | `O` | |
| Arrow | `A` | Again: straight, curved, right angles. Object to object connects them: see [Connecting objects](#connecting-objects) |
| Freehand arrow | `Shift+A` | |
| Straight line | toolbar only | |
| Insert picture / video / GIF | toolbar film button, or drag & drop | See [Videos & GIFs](#videos--gifs) |
| Open a PureRef board | toolbar film button, or drag & drop a `.pur` | Opens as a new slide; see [PureRef boards](#pureref-boards) |
| Resync a slide from its PureRef board | slide panel right-click, or the command palette | Brings over board changes, deletes nothing; see [PureRef boards](#pureref-boards) |

### Shape snap

With the pen (any brush style), finish a stroke and keep the tip
pressed and still for about half a second. If the stroke was clearly
meant as a shape, it morphs onto it, with a little springy overshoot:

- **Open** strokes become a straight line, if they were near one.
- **Closed** strokes (ending near where they began) become a
  triangle, a rectangle (level when drawn nearly level, turned when
  drawn turned), another polygon of up to six sides, a circle (when
  nearly round) or an ellipse — whichever fits the stroke best, if one
  fits well. Scribbles, curves and handwriting snap to nothing.

The snapped shape is still a stroke: it keeps its colour and width, at
the stroke's average pressure,
and is one undo step like any other. Once it has snapped, moving the pen
before lifting it changes nothing. Turn it off with **Shape snap** in the
settings (gear button).

The pen and the eraser (and a drawing pad's brushes) work at the chosen
size as it looks on screen, whatever the zoom: zoomed in 4×, a new line is a
quarter as wide on the canvas, so you can sketch zoomed out and zoom in
for fine detail. Thin lines, airbrush density and smoothing feel the
same at every zoom too, and the ring at the pointer always shows the
line you are about to draw (for the eraser, how far it reaches). A line
keeps its width once drawn and scales with the view like everything
else; the size slider re-widths selected lines the same way. Freehand
arrows, the laser and shapes keep their size in canvas units.

### Connecting objects

With the Arrow tool (`A`), drag from one object to another: the arrow
holds on to both and follows when they are moved, resized, turned,
packed or flipped. An object can have any number of arrows. While the
tool is out, the object under the pointer is outlined to show what an
arrow would hold on to:

- on the middle of a side (the dots) or on the edge: that very spot
- anywhere else on the object: the object as a whole; the arrow picks
  the side that suits it, and changes it as things move
- with `Alt` held: the very spot under the pointer

Pictures, videos, frozen frames, text, rectangles, ellipses and closed
loops drawn with the pen can be connected, selected or not and on any
layer; handwriting cannot. Between a picture and something lying on it,
the end on the picture holds the spot it was put on. An arrow begun in
the open, or drawn inside one object, is a plain arrow and stays where it
was drawn (`Alt` at its end attaches that end all the same).

The toolbar has three buttons for how arrows run while the Arrow tool is
out or arrows are selected: **straight**, **curved** and **right
angles** (which go round the objects they join). They set the next
arrow and change the selected ones. The **magnet** turns connecting off;
`Alt` still connects then.

Select one arrow to change it: drag an end onto another object, or off
it to let go; drag its middle (or the line, once connected) to bend it,
and back again to undo the bend. Deleting an object deletes the arrows
on it, in one undo step. Copies of connected objects are connected to
each other when their arrow is copied with them, and moving objects to
another slide takes the arrows between them along.

**To another slide.** Drag an arrow from an object and let go in the
open: a list of the slides opens there. Pick one, and the arrow runs into
a circle that carries that slide's name, with its number small above it.
You are taken to that slide, where a matching circle waits with an arrow
on your pointer: click what it should point at. A click that misses
changes nothing, and `Esc` leaves the arrow at the circle, to be drawn
from there later. `Esc` or a click elsewhere on the list leaves the first
arrow as you drew it. With many slides, type part of a name or a number
to shorten the list; `Enter` takes the first.

- Double-click a circle to go to the other one; it works on a locked
  slide too. The arrow-out-of-circle button on the selection's bar does
  the same, and a key can be set (`go_to_linked` in `hotkeys.toml`).
- A circle is an object like any other: move it, resize it, recolour it,
  and draw as many arrows to and from it as you like.
- The circles find each other wherever they are: slides can be moved and
  renamed, and a circle moved to another slide, or cut and pasted, still
  leads where it did. A copy of a circle is a plain ellipse.
- When a circle or its slide is deleted, the other one is drawn broken
  and says so. Undo, or bring the slide back, and it works again.
- Undo works on one slide at a time: undoing a connection here leaves the
  other slide's circle there, broken, to be deleted.
- A locked slide is on the list but cannot be picked.

**With the arrow keys.** With an object selected, an arrow key goes along
the arrow that leaves it that way and selects what is at the other end,
whichever way the arrow points. Of several, the one most in line is
taken. Through a circle it goes on to the other slide, to the object
joined to the circle there; where that is none or more than one, to the
circle itself. A selected circle is gone through by the key that points
away from its arrow. When no arrow goes that way, the nearest object is
selected, connected or not. Off in Settings → Editing → *Arrow keys follow
arrows*, or in the command palette, they always take the nearest one.

### Dashed border

Rect / Ellipse / Line / Arrow tools expose a contextual **dashed-border
toggle** in the toolbar. When active, the shape commits with an
animated marching-ants outline. Toggle is per-tool, not global.

### Filled shapes

Beside it, with the Rect or Ellipse tool (or rectangles and ellipses
selected), the **filled toggle** fills new rectangles and ellipses solid
with the colour; flipping it fills (or empties) the selected ones too.
A shape is outlined, dashed or filled, never dashed and filled: the two
toggles turn each other off, and filling a dashed shape makes its border
solid. It can be bound to a key as `tool.filled_shape` (unbound by
default).

### Selecting and transforming

The Select tool (`V`) picks through **every visible layer**: strokes,
shapes, text, fills and images. Whatever is topmost under the pointer
wins. A selection lives on one layer, so selecting something on another
layer makes that layer the active one.

| Do this | To |
|---|---|
| Click an object | Select it |
| `Shift` + click | Add it to / remove it from the selection |
| `Ctrl+G` / `Ctrl+Shift+G` (or the bar's group buttons) | Group the selection / ungroup it. A group selects, moves, resizes and arranges as one |
| `Alt` + click | Select just that object, not the group it is in |
| Drag from empty space | Box-select everything fully inside the box (on the active layer; if nothing there is inside, on the topmost layer that has something) |
| Drag inside the frame | Move the selection |
| Drag a corner handle | Resize, keeping proportions |
| Drag a side handle | Stretch along one axis |
| Drag the knob above the frame | Rotate (`Shift` snaps to 15°) |
| `Delete` / `Backspace` | Delete the selection |
| `Ctrl+D` | Duplicate |
| `Ctrl+Shift+D` | Copy to a new slide (added after the last) |
| `Ctrl+P` | Pin to every slide, or unpin (see [below](#pinning)) |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copy / cut / paste (works across slides and layers; on Windows the copy also pastes as a picture in other apps) |
| `Ctrl+V` with an image on the clipboard | Paste it as an image object |
| `Ctrl+↑` / `Ctrl+↓` | Bring to front / send to back |
| Pick a palette colour, move the size slider | Recolour / change line width of the selection |
| Flip buttons on the bar | Mirror the selection left to right / top to bottom, about its middle |
| Magnifier-in-a-frame button on the bar, or `Ctrl+2` | Zoom to the selection; hold `C` to look and come back |
| Palette button on the bar (one picture selected) | Show its colours: click one to draw with it, **Use as palette** keeps them all (**Restore palette** brings the old one back) |
| `Esc` | Cancel the drag in progress, then deselect |

Every action is one undo step. Things worth knowing:

- **Big deletes ask first**: deleting 20 or more objects at once, deleting
  a layer that has anything on it (its bin in the layer panel, or the
  `delete_layer` key), clearing a layer (`Ctrl+Delete`) and deleting a
  slide. `Enter` (or the same key again) goes ahead, `Esc` keeps it.
  Each is one undo step too: `Ctrl+Z` brings the layer, the objects or
  the slide back until the app closes. Adding, deleting and moving layers
  no longer wipes the slide's undo history.
- An image, video or GIF on the **active layer** is picked up and moved
  as soon as you drag it. One on **another layer** (say, a screenshot
  under the ink you are drawing) is selected by a **click**; dragging
  from it draws the selection box instead, so you can box-select ink
  drawn over a screenshot without dragging the screenshot away. Clicks
  pass through the transparent parts of an image to whatever is visible
  underneath. Neither eraser removes images — delete them here.
- With **two or more objects selected**, a bar under the toolbar arranges
  them: pack into a tight block, group by type (pictures, GIFs, videos,
  everything else), group by tags (a cluster per tag, A to Z, untagged
  last; an object with several tags joins the one most of the selection
  shares), align edges or centres, distribute evenly. Pictures,
  GIFs and videos move one by one, taking the ink drawn on them along;
  other ink moves in touching clusters, so handwriting stays in one
  piece. Its last button copies the selection to a new slide.
- **Pack** keeps every size and keeps the result on screen. The arrow
  beside it picks how (remembered across restarts): **Optimal**, the
  tightest block, shaped like the screen; **Horizontal**, rows left to
  right in reading order, wrapping at the screen's edge; **Vertical**,
  columns top to bottom, wrapping at its bottom. A block that fits stays
  as near where the selection was as it can; one too big for the screen
  is shaped like it, and the view glides out to show it whole.
- **Copy to a new slide** (`Ctrl+Shift+D`, any selection) adds a slide
  after the last one holding copies of the selected objects, in the same
  spot and view, and goes there with them selected.
- **Move to slide…** (the bar's arrow-into-box button) lists the other
  slides; the selection leaves this slide and lands on the one picked,
  where it shows now on screen through that slide's own view. You go
  there with the moved objects still selected, ready to place. One undo
  step on each slide; moved objects leave their pin.
- **Slide window** — right-click a slide in the slide panel and pick
  "Open in a window" to show it in a second window with its own pan and
  zoom. The toolbar's tool works there too (pens, eraser, shapes, laser,
  Select; Ctrl+Z on that slide); middle-drag or Space+drag pans. Drag a
  selection from the canvas into the window, or back, to move it to the
  other slide, landing where you let go. Its **Pins** toggle shows the
  pins on every slide there instead of on the canvas; with Select they
  move, resize and turn there as on the canvas (Delete unpins,
  double-click goes to the pin's slide).
- The **funnel** button highlights pictures, GIFs and/or videos on the
  slide (each type outlined in its own colour, the rest dimmed), its
  groups (each boxed whole), and what is tagged: everything tagged, or
  just the tags picked from the slide's list, each labelled with its
  tags. "Select these" selects them, ready to arrange or copy;
  "Unhighlight all" turns every highlight off.
- **Duplicates just added**: a picture or GIF pasted or dropped in that
  is already on a slide — the same picture, maybe resized, re-saved,
  mirrored or turned — gets a ring (and so does the copy, when it is on
  the slide shown). A bar says where the copy is: *Show it* goes there
  (and on through several), *Remove this one* deletes the new one
  (undoable), *Keep both* marks the pair as not copies for good (find's
  duplicates list leaves them out too). The rings stay until you hide
  them: the bar's ×, or the funnel menu's *Duplicates* switch or
  *Unhighlight all*. The first check in a run reads every picture on the
  slides, which takes a few seconds; copies made inside the app (copy,
  duplicate) are not flagged.
- Captures made by older versions, and frozen frames, are stored as a
  layer's background rather than as objects. Clicking one turns it into
  an ordinary image object in place — nothing moves — and from then on
  it selects, moves, resizes and rotates like any other.
- Side handles appear only where a one-axis stretch can be stored
  exactly: a single shape, or a selection of strokes, lines, arrows and
  unrotated boxes. Text, and groups containing rotated shapes, resize
  from the corners.
- Within a layer, ink always paints above shapes and images. Bring to
  front / send to back re-orders strokes among strokes and shapes among
  shapes; to put an image over ink, use a layer above.
- While the Select tool is active, `Shift` + click selects rather than
  picking a colour, and `Ctrl` does not erase. `I` still picks a colour.
- Objects on different layers cannot be in one selection.
- **Groups.** Clicking, Shift+clicking or box-selecting any object of a
  group takes the whole group; `Alt`+click takes one object of it. A
  selection holding groups among other things shows each group as a
  dashed box inside the frame. Arrange packs, aligns and spaces a group
  as one block. Duplicates and pastes of a group make a group of their
  own. Grouping and ungrouping are undo steps. Groups in groups are not
  kept: grouping again makes one flat group.
- Pasting an image-only clipboard works on Windows; elsewhere the
  clipboard must also carry text for the paste to be noticed.
- **Copying into other apps (Windows).** `Ctrl+C` / `Ctrl+X` also put
  the selection on the clipboard as a picture, so it pastes into Krita,
  Photoshop, a browser or a chat. A single picture goes over at its full
  size, as its original pixels (a PureRef picture with its crop and
  mirror, a video or GIF as the frame it shows). Anything else goes
  over as drawn, at its on-screen sharpness, cropped to the selection,
  on a transparent background; text labels are left out of it for now.
  Pasting back into this app still pastes the objects themselves, not
  a flattened picture of them. A big picture takes a moment to reach
  the clipboard.

### Pinning

Select some objects and press `Ctrl+P` (or the pin button on the bar
under the toolbar) to keep them on screen. The objects stay where they
are, on their own slide. A *pin* showing them appears a little off to
the side, selected, ready to be dragged where it should stay. A pin
holds its place on screen as the slide is panned and zoomed.

- **Global or local.** A new pin is *global*: it shows on every slide,
  the one its objects are on included. The selected pin's bar switches
  it between **Every slide** and **This slide**; a local pin shows only
  on its own slide. Pin things from as many slides as you like.

- **A pin is a live view, not a copy.** Recolour the objects, edit the
  text, draw over a pinned fill or play a pinned video, and the pin
  shows it. Their layer's visibility and opacity do not touch the pin:
  hide or fade the layer on its slide and the pin still shows in full.
- **Moving, resizing and turning a pin never touches the objects.** With
  the Select tool, drag a pin to move it, drag a corner to resize it
  (proportions kept), or drag the knob above it to turn it (`Shift`
  snaps to 15°). A global pin keeps the same place on every slide.
- With the Select tool, pins show a faint outline and a pin badge, so
  they can be told from the slide's own objects. A pin sits on top of
  the slide, so press on it to take the pin; to reach what is under it,
  move the pin aside first.
- A selected pin's bar says which slide its objects are on, goes there
  (or **double-click** the pin), sets it local or global, and unpins it. `Delete` or `Ctrl+P` on
  a selected pin unpins it as well. Unpinning only stops the showing:
  the objects stay on their slide.
- Pinning and unpinning are undo steps on the objects' slide; moving a
  pin or switching it between local and global is not an edit of any
  slide. Pin places are kept in `canvases/pins.ron` beside the slides.
  Without that file the pins still show, back over their objects and
  global.
- Hover a pinned video or GIF for its playback bar, or select its pin.
  It is the same player as on its own slide, so it keeps playing as you
  change slides.
- Copies (duplicate, paste, copy to a new slide) are not pinned. Deleting
  a slide removes the pins of its objects.
- Screenshots and recordings include pins.
- **Hide / show pins** with `Shift+P` or the eye button in the toolbar
  (it appears once something is pinned, and stays lit while pins are
  hidden). This hides every pin at once; their objects stay on their own
  slides. Pins always show again when the app starts, and pinning
  something new shows them too.

---

## Stroke smoothing

Settings popup (toolbar gear icon) exposes two selectors:

### Stroke smoothing — Low / Medium / High

Drives the legacy `Adaptive` pipeline (One Euro filter + wobble killer +
causal EMA on cache build). Picks a position-pass budget and an internal
cutoff/beta tuning.

### Smoothing mode — Krita-parity

| Mode | Algorithm | Feel |
|---|---|---|
| **Adaptive** | OEF + wobble + EMA | Default. Speed-adaptive, no perceptible lag |
| **None** | Raw pass-through | Every digitiser tick lands unchanged |
| **Simple** | 2-tap moving average | Krita "Basic" — old-tablet jitter only |
| **Weighted** | Gaussian history with tail-aggressiveness | Krita "Weighted" — pressure-aware lift-off taper |
| **Stabilizer** | Sample queue + delay-distance gate | Krita "Stabilizer" — rope-pull, cursor leads, ink trails |

#### Weighted knobs

- **Distance px** — Gaussian σ · 3. Bigger = smoother, laggier.
- **Tail aggressiveness** — boosts the penalty on rising-pressure
  samples so lift-off taper tightens.
- **Smooth pressure** — also blends pressure through the history.

#### Stabilizer knobs

- **Sample size** — queue depth. Bigger = more rope-pull lag.
- **Use delay distance** — gate ink behind a radius; cursor must move
  further than the radius before a sample commits.
- **Delay px** — that radius.
- **Finish stabilized curve** — drain queue on pen-up so the trail
  catches up to the final cursor position.
- **Stabilize sensors** — mix pressure / tilt through the running-mean
  blender, not only position.

#### Render-time

- **Fan corners** — stamps a disc at every interior polyline vertex
  whose tangent rotates by more than the step. Cheap version of
  Krita's `paintFan` — fills the wedge a miter joint would leave
  empty.

Each stroke snapshots the active options at pen-down so a mid-stroke UI
change does not retro-apply.

---

## Global hotkeys

Work even when overlay is unfocused. While the app runs, Windows hands
these combos to it alone — the app in focus never sees them — so the
defaults use `Ctrl+Alt+Shift`, which other apps leave alone.

| Action | Default |
|---|---|
| Toggle overlay visibility | `Ctrl+Alt+Shift+N` |
| Screenshot (bg + ink) | `Ctrl+Alt+Shift+S` |
| Start / stop recording | `Ctrl+Alt+Shift+R` |
| Pause / resume recording | `Ctrl+Alt+Shift+P` |

They used to be `Ctrl+Shift+N/S/R/P`, which took Save As, VS Code's
command palette and the browser's hard reload away from other apps. An
existing `hotkeys.toml` is upgraded once on launch: each global still on
its old default moves to the new one, and bindings you changed are kept.

All hotkeys (globals + in-overlay shortcuts) are configurable via
`hotkeys.toml`. See [Customising hotkeys](#customising-hotkeys).

---

## In-overlay shortcuts

| Action | Binding |
|---|---|
| Tool switch | letter keys above |
| Eraser (modifier) | hold `Ctrl` |
| Undo / redo | `Ctrl+Z` / `Ctrl+Shift+Z` |
| Clear active layer (asks first; `Ctrl+Z` brings it back) | `Ctrl+Delete` |
| Delete active canvas (asks first unless it is empty; `Enter` deletes, `Esc` keeps it). `Ctrl+Z` right after, or *Bring back the deleted slide* in the command palette, puts it back until the app closes | `Ctrl+Shift+Backspace` |
| Previous / next canvas (`→` stops at the last one) | `←` / `→` |
| New slide right after the active one (the slides after it move up one, their files renamed, not rewritten) | `Ctrl+N` |
| Previous / next slide, wrapping round (never adds a slide) — or, with the slide panel's clock button on, back / forward through recently used slides | `Ctrl+Shift+Tab` / `Ctrl+Tab` |
| First / last slide | `Home` / `End` |
| Name the active slide (in the slide panel) | `F2` |
| Lock / unlock the active slide (pan and zoom only) | `Ctrl+R` |
| Lock every slide, or unlock them all when every one is locked | `Ctrl+Shift+R` |
| Move the active slide one place up / down (or drag it in the slide panel) | unbound; set `move_slide_up` / `move_slide_down` |
| Previous / next layer | `↓` / `↑` |
| Hide / show the active layer | `H` |
| Command palette: find any command by name (`↑` / `↓`, `Enter` runs, `Esc` closes) | `Ctrl+K` |
| Find text on the slides (`Enter` / `Shift+Enter` next / previous, `↑` / `↓` pick, `Esc` closes) | `Ctrl+F` |
| Reset pan + zoom | `Ctrl+0` |
| Zoom to fit everything on the slide | `Ctrl+1` |
| Zoom to the selection (nothing selected: the whole slide) | `Ctrl+2` |
| Look at the selection while held, back when let go (a quick tap stays) | hold `C` |
| Magnifier round the pointer while held: the screen behind and your drawing, live; scroll zooms it 1.5–12× (`magnifier` under `[tool]`) | hold `Z` |
| Flip the view left to right / upside down, and back (view only) | `F` / `Shift+F` |
| Reset active layer position | `Ctrl+Shift+0` |
| Reset active layer zoom | `Ctrl+Shift+9` |
| Freeze frame → layer | `Ctrl+Shift+F` |
| Pan canvas | hold `Space` + drag |
| Zoom canvas (any tool, the pen too) | hold `Space` + scroll |
| Pan active layer | hold `Shift+Space` + drag |
| Zoom active layer | hold `Shift+Space` + scroll |
| Active layer opacity — absolute | `1`=10 % … `9`=90 %, `0`=0 % |
| Active layer opacity — step | `-` −10 %, `=` +10 % |
| Layer preview popup (active layer) | `Q` (toggle) |
| Toggle floating UI | `Tab` |
| UI bigger / smaller / back to 100 % — toolbar, panels and popups; the slides keep their size on screen (also Settings → General → UI size) | unbound; set `ui_scale_up` / `ui_scale_down` / `ui_scale_reset` (`Ctrl+=` / `Ctrl+-` / `Ctrl+0` are free to bind: egui's own zoom keys are off) |
| Cancel pending (eyedropper / lasso / text / selection) | `Esc` |
| Selection: next object left / right / up / down, along an arrow first ([Connecting objects](#connecting-objects)) | `←` / `→` / `↑` / `↓` |
| Selection: delete / duplicate | `Delete` / `Ctrl+D` |
| Selection: copy to a new slide | `Ctrl+Shift+D` |
| Selection: group / ungroup (`Alt`+click picks one object of a group) | `Ctrl+G` / `Ctrl+Shift+G` |
| Selection: pin to every slide / unpin | `Ctrl+P` |
| Hide / show all pins | `Shift+P` |
| Selection: copy / cut / paste | `Ctrl+C` / `Ctrl+X` / `Ctrl+V` |
| Selection: bring to front / send to back | `Ctrl+↑` / `Ctrl+↓` |
| Text mode: newline | `Shift+Enter` |
| Text mode: commit | `Enter` |
| Video / GIF: play / pause | `K` |
| Video / GIF: previous / next frame | `,` / `.` (hold to repeat) |
| Video / GIF: previous / next drawing, past held frames | `Shift+,` / `Shift+.` |
| Onion skin on / off (every GIF and video, while paused) | media bar's layers button; or set `media_onion` |

---

## Customising hotkeys

A `hotkeys.toml` file is auto-generated next to the executable on
first launch. Edit it in any text editor and restart the app — the
changes are picked up at startup.

Resolution order (first hit wins):

1. `<binary-dir>/hotkeys.toml` — portable mode, preferred.
2. `<user-config-dir>/hotkeys.toml` — installed mode fallback
   (`%APPDATA%\on-screen-notes\` on Windows etc.).
3. Built-in defaults if neither file exists.

### Format

Strings are case-insensitive. Modifiers: `ctrl` (also `cmd` /
`command` on macOS), `shift`, `alt` (also `option`). Special keys:
`arrowleft|right|up|down`, `backspace`, `delete`, `enter`, `escape`,
`tab`, `space`, `comma`, `period`, `f1`..`f12`. Letters and digits as-is
(`a`, `0`).

A bad binding (typo, unknown token) is silently disabled — only that
one shortcut goes dead, the rest still work. Look at `RUST_LOG=warn`
output for the offending line.

```toml
version = 10

[global]
toggle_overlay = "ctrl+alt+shift+n"
screenshot     = "ctrl+alt+shift+s"
start_record   = "ctrl+alt+shift+r"
pause_record   = "ctrl+alt+shift+p"

[tool]
pen        = "p"
pencil     = "b"
marker     = "m"
airbrush   = "g"
laser      = "l"
text       = "t"
spotlight  = "s"
lasso      = "x"
lasso_select = "shift+x"
select     = "v"
eyedropper = "i"
rect       = "r"
ellipse    = "o"
arrow      = "a"
freehand_arrow = "shift+a"
magnifier  = "z"

[canvas]
undo          = "ctrl+z"
redo          = "ctrl+shift+z"
clear_layer   = "ctrl+delete"
delete_canvas = "ctrl+shift+backspace"
reset_view    = "ctrl+0"
zoom_to_fit   = "ctrl+1"
zoom_to_selection = "ctrl+2"
hold_zoom_to_selection = "c"
flip_view_x   = "f"
flip_view_y   = "shift+f"
reset_layer_pos = "ctrl+shift+0"
reset_layer_zoom = "ctrl+shift+9"
freeze_frame  = "ctrl+shift+f"
prev_canvas   = "arrowleft"
next_canvas   = "arrowright"
prev_layer    = "arrowdown"
next_layer    = "arrowup"
toggle_ui     = "tab"

# Layer opacity (active layer). Absolute values + step keys.
opacity_0 = "0"
opacity_1 = "1"
opacity_2 = "2"
opacity_3 = "3"
opacity_4 = "4"
opacity_5 = "5"
opacity_6 = "6"
opacity_7 = "7"
opacity_8 = "8"
opacity_9 = "9"
opacity_dec = "-"
opacity_inc = "="
preview_layer = "q"
toggle_layer_visible = "h"

# Select-tool actions (only act while objects are selected).
delete_selection = "delete"
duplicate   = "ctrl+d"
copy_to_new_slide = "ctrl+shift+d"
pin_selection = "ctrl+p"
toggle_pins = "shift+p"
bring_front = "ctrl+arrowup"
send_back   = "ctrl+arrowdown"

# Video / GIF playback: the selected one, else the one under the
# pointer, else the only one on the slide.
media_play_pause = "k"
media_prev_frame = "comma"
media_next_frame = "period"
media_prev_drawing = "shift+comma"
media_next_drawing = "shift+period"
```

Copy / cut / paste are fixed to `Ctrl+C` / `Ctrl+X` / `Ctrl+V`.

Modifier-key gestures stay hard-coded (they are not shortcuts):
`Ctrl` (eraser), `Space` (pan), `Shift+Space`
(pan / zoom the active layer instead of the view).

---

## Mouse & wheel

| Context | Wheel | Result |
|---|---|---|
| Pen / Pencil / Marker / Airbrush / Eraser | scroll | Adjust brush size |
| Spotlight active | scroll | Resize spotlight square |
| Any other tool | scroll | Canvas zoom |
| Any tool | `Space` + scroll | Canvas zoom (about the cursor) |
| Any tool | `Shift` + scroll | Active layer opacity |
| Any tool | `Shift+Space` + scroll | Active layer zoom (about the cursor) |

Right-click a palette swatch to recolour it.

### Drawing with the mouse

Every tool works with the mouse, with or without a tablet connected:
left-drag draws, `Ctrl` + drag erases, `Shift` + click picks a colour,
`Space` + drag pans. Mouse strokes have no pressure, so they are drawn
at full width.

With a tablet connected the pen and the mouse share the pointer. The
mouse takes over about a quarter of a second after the pen stops
pressing or moving — lift the pen out of range, or leave it lying
still, and draw with the mouse.

---

## Canvases & layers

- Canvases are independent sheets. `→` walks forward and stops at the
  last one; `Ctrl+N` puts a new blank canvas right after the one shown.
  `←` walks backward; wraps from the first.
- Each canvas holds a stack of **layers** (strokes + shapes + optional
  raster background). `↑` / `↓` walk the active layer, `H` hides or
  shows it. Per-layer visibility + opacity edit also lives in the
  layer panel.
- Both canvases and layers persist as RON files (`canvases\canvas_N.ron`,
  one per slide, plus `config.ron` and the `media` folder) under the
  platform's data dir: `%APPDATA%\OnScreenNotes\on-screen-notes\data\` on
  Windows, `~/.local/share/on-screen-notes/` on Linux,
  `~/Library/Application Support/dev.OnScreenNotes.on-screen-notes/` on
  macOS, unless you move it (below). Setting the `OSN_DATA_DIR`
  environment variable points the app at another folder instead; that is
  for scratch and test runs.

### Moving the data folder

Settings → General → **Data folder** → **Move…** keeps the slides,
pictures and videos in another folder or on another drive. Pick a folder
(in a drive or folder with other things in it, an `OnScreenNotes` folder
is made), then confirm: only a click on **Move** starts it, no key does.

- The app closes, copies everything, and compares every file with its
  original, byte for byte. Only then is the new folder used. Cancelled,
  failed or cut off part way, the slides stay where they were; moving to
  the same folder again carries on.
- The **old folder is never changed or deleted**. Once you have seen that
  your slides are all there, delete it yourself to free the space.
- Picking a folder that holds slides already opens those instead,
  without copying anything.
- When the folder is not there at the next start (its drive is
  unplugged), the app says so and waits, rather than open with no slides.

The folder in use is named in `data-folder.txt`, in
`%APPDATA%\OnScreenNotes\on-screen-notes\config\` on Windows,
`~/.config/on-screen-notes/` on Linux and
`~/Library/Preferences/dev.OnScreenNotes.on-screen-notes/` on macOS.
Deleting that file goes back to the default folder. The picture search
models stay in the system's cache folder; they can be downloaded again.
`OSN_HOME` names a scratch folder to stand in for both the default data
folder and that one, to try a move without your own slides.

### Compressing pictures

Settings → General → **Compress pictures** → **Compress…** (or *Compress
the pictures* in the command palette) saves every PNG picture in the
media folder again as **lossless WebP**, about 40 % smaller. Not one
pixel changes: each picture is decoded again and compared with the PNG,
pixel by pixel, before it takes the PNG's place, and anything that does
not match stays PNG. It runs in the background (a bar under the toolbar
shows how far it has got) and can be stopped and started again.

- Nothing is written over in place. The WebP is written beside the PNG,
  read back, and only then swapped in under the PNG's name in one step,
  so a crash or a power cut leaves either picture whole. The file names
  stay, so no slide file changes.
- The **PNGs are kept** in `media-originals` beside the media folder (as
  hard links, so keeping them costs no extra space at first). The space
  comes free when you click **Originals → Delete…**; only a click on
  *Delete originals* does it. **Put back** makes the pictures PNG again.
- JPGs, GIFs, videos, 16-bit pictures and PNGs WebP would not shrink stay
  as they are.
- **Compress new pictures** (on after the first run) compresses the
  pictures added since, at each start. Their PNGs go to the originals
  too.
- The app reads a picture by its contents, not its file type, so a
  compressed file still named `.png` shows as before. Outside the app,
  such a file is a WebP picture with a `.png` name.

---

## Videos & GIFs

Drop a video or animated GIF from Explorer onto the canvas, or click the
**film** button in the toolbar and pick one or more files. The object
lands where it was dropped (or mid-view), sized to its natural size or
shrunk to fit, and selected. **With a picture, GIF or video selected**,
one you drop, insert or paste (from another app, or an in-app copy)
instead comes in at the selected one's height and lands right beside
it, past any already there; several dropped at once line up one after
another. **A full row goes on below**: one that would pass the edge of the
view lands under the start of the row instead, and so on down, so rows stay
in sight and nothing already placed moves. A row always takes two, and a
close-up of one picture doesn't count as the view. Settings → *New picture
beside the selected one* switches this between **Same height**, **Same
width** and **Off**, picks the **left** or **right** side, and turns **Wrap
rows** off (a row then goes on to the side). All saved with the settings. From there it is
an ordinary picture:
move / resize / rotate it with the Select tool, draw over it, undo,
duplicate (each copy plays on its own), put it on any layer.

**Pictures** (PNG, JPEG, WebP, BMP) drop in the same way and become a
still image, like a pasted one: turned upright if a phone stored it
sideways and scaled down to 3840 px on the long side. A single-frame GIF
does the same. Any picture over 64 KB, pasted or inserted, then moves to
the `media` folder within a second or so, with a small preview left in
the slide.

- **Formats** — GIF always; MP4, M4V, MOV, MKV, WebM, AVI, WMV through
  FFmpeg. Video plays **muted**.
- **On a slide** — nothing plays by itself. GIFs and videos wait on
  their first frame until you press play (the bar's play button, or
  `K`), every time the app starts. A GIF then loops; a video stops on
  its last frame (turn on loop in the bar to repeat). One you started
  keeps playing, from where it was, when you flip away from its slide
  and back.
- **Playback bar** — appears just below the object while the pointer is
  over it (with any tool) and while it is selected:
  previous frame · play / pause · next frame · seek bar · time and
  frame number · loop · onion skin. Tapping the bar never draws ink.
  The bar is never in screenshots or recordings.
- **Drawings** — animation holds one drawing for two, three or more
  frames. Pause, step or seek a video and the app reads it through once
  (a second or two for a long one) to find where the drawing changes; a
  GIF is checked as it opens. The bar then gets a second row: one block
  per drawing with the number of frames it is held, the one on screen
  solid, and beside them how many frames are left until the next
  (`next in 2`). Click a block to go to that drawing, or use `Shift+,` /
  `Shift+.`. Where the whole picture moves — live action, a fast camera
  move — every frame counts as a new drawing.
- **Onion skin** — the layers button on the bar (or `media_onion` in
  `hotkeys.toml`, unbound until set) turns it on for every GIF and
  video: while one is paused, the frame before shows in red and the
  frame after in green, only where they differ from the frame shown, so
  what moves stands out and what stays still stays clean. Step with
  `,` / `.` to walk through a motion. A looping GIF wraps round at its
  ends. Screenshots and copies keep the plain frame.
- **Keys** — `K` play / pause, `,` / `.` previous / next frame,
  `Shift+,` / `Shift+.` previous / next drawing (see
  [In-overlay shortcuts](#in-overlay-shortcuts)).
- **Screenshots** include the frame each video / GIF is showing.

### Where the files go

Inserted files are **copied** into a `media` folder next to the
slides (`%APPDATA%\OnScreenNotes\on-screen-notes\data\media\` on
Windows), named after a hash of their content, so moving or deleting
the original does not break the slide and inserting the same file twice
stores it once. Slides keep only the file name plus a small poster
frame. Copying slides to another computer means copying `media` too.

Deleted objects, layers and slides keep their files in `media` while the
app is open, since `Ctrl+Z` can bring them back. **When the app closes**,
after every slide is saved, `media` loses every file no slide uses any
more: those deleted pictures, videos and GIFs, and the picture a drawing
pad drew over. The cleanup is skipped (and tried again at the next
close) when a slide failed to read or to save, slides are still opening,
or pictures are still being stored; files written in the last minute
wait for the next close too. Only the app's own files (named by a hash of
their contents) are ever removed; the file you originally dropped or
picked is never touched.

A **drawing pad** puts its pixels into the slide only when you put it
away (`Esc`, a click outside it, another tool or slide, closing the app),
not while you draw: one new file per time the pad was open. If the app
crashes while a pad is open, what was drawn since it was opened is lost.

After a **crash** nothing is cleaned up (the cleanup runs only on a
normal close). The slides come back as last autosaved, about a second
and a half before the crash; the undo history is gone, so objects
deleted before the crash stay deleted. Their files stay in `media` until
the next normal close.

### PureRef boards

Drop a PureRef `.pur` file onto the canvas, pick one with the **film**
button, or open it with the app from Explorer ("Open with", or
`on-screen-notes.exe board.pur`), and it opens as a **new slide** at the
end, which the app switches to. Boards saved by PureRef 1.10 / 1.11 and
by PureRef 2 (including 2's "save as legacy") both work.

- **Progress:** while a board opens, a card at the bottom shows what it
  is doing (reading the board, then picture N of M) with a progress bar
  and a **Cancel** button. Big boards take a while: a 1.8 GB board with
  1,500 pictures takes about half a minute. Several boards can open at
  once.
- **Pictures** keep their place, size, rotation, crop and mirroring. The
  whole board is shown at its natural size and shrunk to fit the view if
  it is bigger. Each picture becomes an ordinary picture object on the
  slide.
- **Animated GIFs** come in as GIFs you can play, like a dropped one
  (paused until you start them), unless the board crops or mirrors
  them: those come in as a still of the first frame.
- **Groups** come over: what moves together in PureRef — a group's
  contents, a picture and the notes on it — is one group on the slide.
  A group inside a group becomes part of the outer one. A **named**
  group's name becomes a tag on each of its members (one word: spaces
  become `-`, so "walk cycle" is `#walk-cycle`), and so does the name of
  every named group around it; find (Ctrl+F) and the filter know them.
- **Notes** become text labels with their colour and rotation, wrapped
  to the note's width when it has a fixed one. A note's background
  becomes the label's box, in the note's colour; rich-text styling is
  dropped.
- **Not brought over:** pictures that are only linked from disk rather
  than stored in the board, formats the app cannot decode (such as PSD,
  TIFF or EXR in PureRef 2 boards), and drawings. The toast says how
  many items were skipped.

**How it is stored.** A board's pictures are copied into the app's
`media` folder (next to `canvases`), mostly as the original files,
named after a hash of their content so the same picture is stored once.
The slide itself keeps only their names, where they go, and a small
preview of each, so even a board with hundreds of pictures makes a slide
file of a few MB, and startup and autosave stay fast. On screen each
picture is loaded in the background at about the size it is shown, so a
big board opens quickly and zooming in sharpens what you look at.
Screenshots use the full pictures.

**Resync from PureRef.** Keep working on the board in PureRef, then
right-click the slide in the slide panel → **Resync from *board*.pur**
(or the command palette's "Resync from PureRef", or a key you bind to
`canvas.resync_pureref`). The slide is brought up to date with the
board and **nothing on the slide is deleted**:

- What changed on the board since the last resync comes over, part by
  part — where an item is, its size and turn, its crop or picture, a
  note's text and colours, its group, its group's name as a tag. What
  the board did not change keeps your edits on the slide: move a picture
  on the slide and leave it alone in PureRef, and it stays where you put
  it. Where both changed the same part, the board's version wins.
- New items on the board are added at their place and depth, and left
  selected so you can see them.
- Your additions are never touched: ink, shapes, labels and pictures you
  added, tags you typed. Group tags are only added — a group renamed in
  PureRef leaves its old name on its members too.
- Items deleted from the board **stay on the slide**. The filter's
  **Gone from the board** row (or the command palette's "Highlight what
  is gone from the PureRef board") highlights them, so you can decide.
- Items you deleted on the slide stay deleted.
- The whole resync is **one undo step**. Only pictures the slide does
  not show yet are decoded, so a resync of an unchanged board is quick.

Slides opened from a board before resync existed do not know their
board yet: the first resync asks for the `.pur` file and links the slide
by matching — pictures by the picture they show, notes by their text,
and by position for anything edited since. Matched items keep the
slide's version but join their board group and gain its name as a tag
(a board group the slide never had a group for is made on the next
resync; one you ungroup on the slide afterwards stays ungrouped); board
items with no match
are added and selected, in case they are ones you had deleted (Delete
them again and later resyncs leave them out). A board with too little
in common with the slide is refused. If a board has moved, the next
resync asks where it is.

Opening is one-way: the board file is only read, never changed. The
slide keeps the board's path only to read it again for a resync, and no
link to the pictures' original files.
Deleting the slide never touches the `.pur` file or any picture on disk;
the app's own copies in `media` are deleted once the slides are saved
without it and nothing else uses them (another slide, undo history, the
in-app clipboard), as with videos and GIFs. A huge PureRef 2 board is
read through a temporary copy of its database in the system temp folder,
deleted when the board is open.

### FFmpeg

Videos are decoded by an `ffmpeg` child process (nothing is linked, so
the app builds and runs without it — GIFs need no FFmpeg at all). The
app looks for `ffmpeg` + `ffprobe`, in order:

1. `ffmpeg_path` in `config.ron` (the exe or its folder — set by
   **Locate ffmpeg…**),
2. next to `on-screen-notes.exe` (portable setup),
3. WinGet's install folders (so a fresh install is found without a
   restart),
4. `PATH`.

If it is missing, inserting a video opens a **Video needs FFmpeg**
window: **Install FFmpeg** runs
`winget install Gyan.FFmpeg.Essentials` in a console window (answer its
prompts there) and picks FFmpeg up when it finishes; **Locate ffmpeg…**
points the app at an existing copy. On macOS / Linux install it with
`brew install ffmpeg` / your package manager.

Decoding is capped at 1920 px on the long side and at about the size the
video is shown at. Decoders stop a few seconds after a video is paused
and always exit with the app.

---

## Recording

`Ctrl+Alt+Shift+R` starts a screen capture of the area under the overlay;
press again to stop. `Ctrl+Alt+Shift+P` pauses / resumes mid-record.

Output format toggle in settings:

- **GIF** — pure-Rust encoder, ~80 KB dependency, always available.
- **MP4 if available** — uses `ffmpeg` (found the same way as for
  [videos](#ffmpeg)); falls back to GIF when ffmpeg is missing. Smaller
  files, better quality.

Recorded GIF bytes are pushed to the clipboard too — paste straight
into Slack / Discord.

---

## Platform notes

- **Windows** — pen pressure via Wintab (Wacom, Huion, XP-Pen, Gaomon).
  We pick Wintab over RTS / WM_POINTER because it polls on the main
  thread and never starves the message pump.
- **macOS** — Screen Recording permission required for screenshots
  and recording. Pen-pressure via octotablet is partial; mouse fallback
  always works.
- **Linux X11** — pen pressure via XInput2.
- **Linux Wayland** — pen pressure via tablet-v2.

---

## Repository layout

```
src/
├── app.rs            ─ top-level eframe app, event loop
├── canvas/
│   ├── canvas.rs     ─ one drawable sheet + layers + undo
│   ├── render.rs     ─ egui Painter + tiny-skia paths
│   ├── shape.rs      ─ Rect / Ellipse / Line / Arrow / Text / Raster
│   ├── smoothing.rs  ─ Krita-parity smoothing modes + per-mode state
│   └── stroke.rs     ─ PenSample, Stroke, OneEuroFilter, cache build
├── config.rs         ─ AppConfig (RON-serialised preferences)
├── input/
│   ├── filter.rs     ─ wobble + One Euro pre-conditioner
│   ├── hotkeys.rs    ─ global hotkey bindings
│   ├── pen.rs        ─ Wintab queue → PenEvent
│   └── picker.rs     ─ window-pick helpers
├── interaction/      ─ keyboard / mouse dispatch
├── media/            ─ video / GIF playback, import, ffmpeg discovery
├── persistence/      ─ canvas + config load/save, where the data folder is
├── platform/         ─ OS-specific window tweaks
├── recording.rs      ─ frame capture, GIF / MP4 encode
├── screenshot/       ─ xcap composite + PNG write
├── tools/            ─ ActiveTool dispatch, per-tool helpers
└── ui/               ─ toolbar, overlay, loupe, slide panel, layer panel,
                        media playback bar
```

Every module starts with a `//!` doc comment explaining its role —
`cargo doc --open` for a navigable reference.
