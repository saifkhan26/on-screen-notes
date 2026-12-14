//! The listening thread and what each request does. The UI thread hears
//! of what came in through `Link::try_event`, each frame.

use super::http::{self, Request};
use super::queue::{self, Queue};
use super::tokens::Tokens;
use super::{Extra, Source};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The biggest file taken: a long video, not a film.
const MAX_BODY: u64 = 2 << 30;
/// How long the extension's "may I connect?" waits for the user.
const PAIR_WAIT: Duration = Duration::from_secs(120);
/// A connection that sends nothing for this long is dropped.
const IDLE: Duration = Duration::from_secs(30);
/// A body turned away is still read, up to this much, so the answer
/// reaches the sender: one still writing would see the connection reset
/// instead, and could not tell "not connected" from "not running".
const DRAIN: u64 = 256 << 20;
/// The most a site's cookies, sent along for a download, may weigh.
const MAX_COOKIES: u64 = 1 << 20;
/// The most a picture sent to be checked or looked for may weigh.
const MAX_PICTURE: u64 = 64 << 20;
/// How long a check waits for the app's pictures to be read.
const CHECK_WAIT: Duration = Duration::from_secs(20);
/// How many sends are remembered by their id (`X-OSN-Send`).
const LANDED: usize = 512;

/// What came in, for the UI thread.
pub enum Event {
    /// A picture, GIF or video, saved to `path` (in the `incoming`
    /// folder, under its own name), where it came from, and what the user
    /// asked for with it.
    Media { path: PathBuf, source: Source, extra: Extra },
    /// Which slides hold a copy of this picture (`Print::duplicate_of`),
    /// and how many copies have no artist's tag, go back on `reply`.
    Check { print: crate::tools::similar::Print, reply: Sender<Copies> },
    /// Tag the copies of this picture on the slides that have no artist's
    /// tag with who posted it (`source.author`); what was done goes back
    /// on `reply`.
    TagCopies { print: crate::tools::similar::Print, source: Source, reply: Sender<CopiesTagged> },
    /// Show the picture saved at `path` on the slides: its one copy, when
    /// there is just one (`print` finds it), else pictures like it in the
    /// app's find.
    Find { path: PathBuf, print: Option<crate::tools::similar::Print> },
    /// An extension asks to connect, calling itself `client`; the user's
    /// answer goes back on `reply`.
    Pair { client: String, reply: Sender<bool> },
    /// Something for the user to read: a download started or failed.
    Note(String),
    /// A stream video was sent and yt-dlp is not installed: offer to
    /// install it.
    NeedYtdlp,
    /// The user picked who made the picture known by `key` on `slide`
    /// ("Find artist"): tag it so.
    Artist { slide: usize, key: String, source: Source },
    /// Text highlighted on a page, or on the clipboard: a new label, with
    /// what the user asked for with it, and the page it came from (empty
    /// for the clipboard's).
    Text { text: String, extra: Extra, page: String },
    /// What the app knows of these handles (`ArtistInfo`, in the same
    /// order), for the browser to show; `open`: "Is this artist on my
    /// slides?" — find opens on the first one's tag, if there is one.
    Artists { names: Vec<String>, open: bool, reply: Sender<Directory> },
    /// The account `author` posts other people's art (`never`), or not
    /// after all. `undo`: take its handle off the pictures it was put on
    /// while sending this run. How many lost it goes back on `reply`.
    Never { author: String, never: bool, undo: bool, reply: Sender<usize> },
    /// Who made a picture sent earlier this run (known by the number
    /// `/v1/media` answered with, `sent`, else by its file's address,
    /// `source.media`), picked on Lens or typed after it was sent
    /// untagged: tag it so (once it is in, if it is still on its way).
    /// Whether it was found goes back on `reply`.
    TagSent { source: Source, sent: Option<u64>, reply: Sender<bool> },
    /// The handle `author` names the same artist as the tag `tag` the
    /// slides have: link them. What the app knows of `author` now goes
    /// back on `reply`; None when no slide has `tag`.
    LinkArtist { author: String, tag: String, reply: Sender<Option<Directory>> },
    /// The artists' tags on the slides, for the extension to offer as
    /// you type one.
    ArtistTags { reply: Sender<TagList> },
}

/// `Event::Check`'s answer: the slides holding a copy (index and name, at
/// most five), how many copies there are, how many have no artist's tag,
/// and the artists' tags the others have: a list for each way they are
/// tagged (at most three), the one on most copies first.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Copies {
    pub slides: Vec<(usize, String)>,
    pub copies: usize,
    pub untagged: usize,
    pub tags: Vec<Vec<String>>,
}

/// `Event::ArtistTags`' answer: each artist's tag as the slides spell it,
/// with how many objects carry it, most first; and the slides not read
/// yet.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TagList {
    pub tags: Vec<(String, usize)>,
    pub unread: usize,
}

/// `Event::TagCopies`' answer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CopiesTagged {
    /// The tag, as spelled on the slides.
    pub tag: String,
    /// Copies tagged, and copies not tagged because their slide is locked.
    pub tagged: usize,
    pub locked: usize,
    /// The account is never the artist: nothing was tagged.
    pub never: bool,
}

/// What the app knows of one handle.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArtistInfo {
    /// The handle asked about.
    pub name: String,
    /// Its tag as the app spells it; empty when it has none.
    pub tag: String,
    /// The other tags that name the same artist (as spelled on the slides).
    pub aliases: Vec<String>,
    /// Objects carrying the tag or an alias, and the slides they are on.
    pub objects: usize,
    pub slides: usize,
    /// The account posts other people's art: never the artist.
    pub never: bool,
}

/// `Event::Artists`' answer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Directory {
    pub artists: Vec<ArtistInfo>,
    /// Every account that is never the artist.
    pub never: Vec<String>,
    /// Slides not read yet: the counts may grow.
    pub unread: usize,
}

/// "Find artist" under way: how many pictures are answered of how many,
/// and the one being looked up now (its slide, and what it is known by
/// there: `browser_link::shape_key`).
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub answered: usize,
    pub total: usize,
    pub slide: usize,
    pub key: String,
}

/// An answer: its status, type and bytes.
struct Reply {
    status: u16,
    ctype: &'static str,
    body: Vec<u8>,
}

impl From<(u16, String)> for Reply {
    fn from((status, json): (u16, String)) -> Reply {
        Reply { status, ctype: "application/json", body: json.into_bytes() }
    }
}

/// The page "Find artist" opens in the browser: the extension sees it
/// and takes the tab over. Nothing in it but what to do if it doesn't.
const QUEUE_PAGE: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>On-Screen Notes</title>
<style>body{font:15px/1.5 system-ui,sans-serif;background:#18181b;color:#f4f4f5;display:grid;place-items:center;height:100vh;margin:0}
main{max-width:460px;padding:16px}p.muted{color:#a1a1aa;font-size:13px}</style></head>
<body><main><p>Handing the pictures to the On-Screen Notes extension…</p>
<p class="muted" id="none" hidden>Nothing happened? The extension isn't in this browser, or this tab was open before it was added.
Open this address in the browser that has it, or reload this tab.</p></main>
<script>setTimeout(function(){if(!document.documentElement.dataset.osnTaken)document.getElementById("none").hidden=false},4000)</script>
</body></html>"#;

/// What the listening thread and its connections share.
struct Shared {
    port: u16,
    tokens: Mutex<Tokens>,
    events: Mutex<Sender<Event>>,
    ctx: egui::Context,
    incoming: PathBuf,
    count: AtomicU64,
    /// "Find artist"'s pictures.
    queue: Mutex<Queue>,
    /// The slides things can be sent to (the UI thread keeps it up to
    /// date).
    slides: Mutex<Slides>,
    /// The last sends taken, by the id the extension gave each
    /// (`X-OSN-Send`), with the number each was answered: a send tried
    /// again because its answer was lost on the way gets that answer again
    /// instead of a second copy.
    landed: Mutex<std::collections::VecDeque<(String, u64)>>,
}

impl Shared {
    fn landed(&self) -> std::sync::MutexGuard<'_, std::collections::VecDeque<(String, u64)>> {
        self.landed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The number a send with this id was answered, if it was taken.
    fn landed_as(&self, id: &str) -> Option<u64> {
        if id.is_empty() {
            return None;
        }
        self.landed().iter().find(|(k, _)| k == id).map(|(_, n)| *n)
    }
}

/// Remember send `id` as answered with `n` (no id: nothing to remember).
fn remember(landed: &mut std::collections::VecDeque<(String, u64)>, id: &str, n: u64) {
    if id.is_empty() {
        return;
    }
    if landed.len() >= LANDED {
        landed.pop_front();
    }
    landed.push_back((id.to_string(), n));
}

/// The id the extension gave a send, the same for each try of it.
fn send_id(req: &Request) -> String {
    req.text("x-osn-send").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect()
}

/// The slides, as the extension may ask about them.
#[derive(Default)]
struct Slides {
    /// The one open.
    active: usize,
    /// The ones to offer first: the open one, then the most recently
    /// visited.
    offered: Vec<usize>,
    /// Every slide's name, and whether it is locked. Empty until the app
    /// has drawn once.
    all: Vec<(String, bool)>,
}

impl Slides {
    fn entry(&self, i: usize) -> String {
        let (name, locked) = self.all.get(i).map_or(("", false), |(n, l)| (n, *l));
        format!("{{\"index\":{i},\"name\":{},\"locked\":{locked}}}", http::json_str(name))
    }

    /// `/v1/slides`' answer: the ones to offer, and all of them.
    fn json(&self) -> String {
        let list = |it: &mut dyn Iterator<Item = usize>| it.map(|i| self.entry(i)).collect::<Vec<_>>().join(",");
        format!("{{\"active\":{},\"slides\":[{}],\"all\":[{}]}}", self.active, list(&mut self.offered.iter().copied()), list(&mut (0..self.all.len())))
    }

    /// The slide something sent with `extra` goes on, as `/v1/target`
    /// answers; `Err` when it can't: 423 for a locked one, 404 for one
    /// that isn't there any more (`gone`, to tell it from a request an
    /// older app does not know).
    fn target(&self, extra: &Extra) -> Result<String, (u16, String)> {
        // Not known yet: the app decides when it lands.
        if self.all.is_empty() {
            return Ok("{\"ok\":true}".to_string());
        }
        let label = |i: usize, name: &str| if name.is_empty() { format!("slide {}", i + 1) } else { format!("slide {} · {name}", i + 1) };
        let i = match &extra.slide {
            None => self.active,
            Some(asked) => match super::find_slide(asked, self.all.len(), |k| &self.all[k].0) {
                Some(i) => i,
                None => {
                    let error = format!("{} isn't there any more", label(asked.0, &asked.1));
                    return Err((404, format!("{{\"error\":{},\"gone\":true}}", http::json_str(&error))));
                }
            },
        };
        match self.all.get(i) {
            Some((name, true)) => {
                let error = format!("{} is locked", label(i, name));
                Err((423, format!("{{\"error\":{},\"locked\":true,\"slide\":{}}}", http::json_str(&error), self.entry(i))))
            }
            _ => Ok(format!("{{\"ok\":true,\"slide\":{}}}", self.entry(i))),
        }
    }
}

/// The server, while it runs. Dropping it stops it.
pub struct Link {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    events: Receiver<Event>,
    failed: Option<String>,
}

impl Link {
    /// Listen on 127.0.0.1:`port`. Files come in under `incoming`, which
    /// is emptied first: anything there is left from an earlier run.
    /// `ctx` is woken when something comes in.
    pub fn start(port: u16, ctx: egui::Context, incoming: PathBuf, tokens: Tokens) -> Link {
        let (tx, rx) = mpsc::channel();
        clear_dir(&incoming);
        let shared = Arc::new(Shared {
            port,
            tokens: Mutex::new(tokens),
            events: Mutex::new(tx),
            ctx,
            incoming,
            count: AtomicU64::new(0),
            queue: Mutex::new(Queue::default()),
            slides: Mutex::new(Slides::default()),
            landed: Mutex::new(std::collections::VecDeque::new()),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let failed = match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                let (shared, stop) = (Arc::clone(&shared), Arc::clone(&stop));
                std::thread::Builder::new()
                    .name("osn-browser-link".into())
                    .spawn(move || listen(listener, &shared, &stop))
                    .err()
                    .map(|e| format!("couldn't start: {e}"))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => Some(format!("port {port} is in use by another program")),
            Err(e) => Some(format!("can't listen on port {port}: {e}")),
        };
        if let Some(f) = &failed {
            log::warn!("browser link: {f}");
        }
        Link { shared, stop, events: rx, failed }
    }

    /// One line for the settings.
    pub fn status(&self) -> String {
        if let Some(f) = &self.failed {
            return format!("Not listening: {f}");
        }
        let names = self.shared.tokens.lock().unwrap_or_else(|e| e.into_inner()).browsers();
        let browsers = if names.is_empty() { "no browser connected yet".to_string() } else { format!("connected: {}", names.join(", ")) };
        format!("Listening on 127.0.0.1:{} · {browsers}", self.shared.port)
    }

    pub fn try_event(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// Every connected extension is let go: each asks again to send.
    pub fn forget_browsers(&self) {
        self.shared.tokens.lock().unwrap_or_else(|e| e.into_inner()).forget_all();
    }

    /// Whether it is listening.
    pub fn is_up(&self) -> bool {
        self.failed.is_none()
    }

    /// The address "Find artist" opens in the browser.
    pub fn queue_page(&self) -> String {
        format!("http://127.0.0.1:{}/v1/queue", self.shared.port)
    }

    /// Hand these pictures to the extension, in place of any waiting.
    pub fn find_artists(&self, list: Vec<(usize, String, queue::Picture)>) {
        self.queue().start(list);
    }

    /// How far "Find artist" is, while pictures wait for the extension.
    pub fn finding(&self) -> Option<Finding> {
        let q = self.queue();
        let (slide, key) = q.current()?;
        let (answered, total) = q.progress();
        Some(Finding { answered, total, slide, key })
    }

    pub fn stop_finding(&self) {
        self.queue().clear();
    }

    /// The picture known by `key` on `slide` got tag `tag` another way (a
    /// copy of it was tagged): it is not looked up.
    pub fn found_already(&self, slide: usize, key: &str, tag: &str) {
        self.queue().resolve_spot(slide, key, queue::State::Tagged(tag.to_string()));
    }

    /// The slides: the open one, the ones to offer first, and every one's
    /// name and lock. Called each frame, so it writes only what changed.
    pub fn set_slides<'a>(&self, active: usize, offered: &[usize], all: impl ExactSizeIterator<Item = (&'a str, bool)>) {
        let mut s = self.shared.slides.lock().unwrap_or_else(|e| e.into_inner());
        s.active = active;
        if s.offered != offered {
            s.offered = offered.to_vec();
        }
        s.all.resize_with(all.len(), Default::default);
        for (have, (name, locked)) in s.all.iter_mut().zip(all) {
            if have.0 != name {
                have.0 = name.to_string();
            }
            have.1 = locked;
        }
    }

    fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.shared.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn listen(listener: TcpListener, shared: &Arc<Shared>, stop: &AtomicBool) {
    // Not blocking, so the stop flag is seen within a tick.
    if let Err(e) = listener.set_nonblocking(true) {
        log::warn!("browser link: {e}");
        return;
    }
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let shared = Arc::clone(shared);
                let spawned = std::thread::Builder::new().name("osn-browser-request".into()).spawn(move || serve(stream, shared));
                if let Err(e) = spawned {
                    log::warn!("browser link: {e}");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => {
                log::warn!("browser link: {e}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

/// One request, answered.
fn serve(mut stream: TcpStream, shared: Arc<Shared>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(IDLE));
    let _ = stream.set_write_timeout(Some(IDLE));
    let reply = match http::read_head(&mut stream) {
        Ok(req) => {
            let mut taken = false;
            let answered = answer(&req, &mut stream, &shared, &mut taken);
            if !taken {
                drain(&req, &mut stream);
            }
            answered
        }
        Err(_) => (400, http::error_json("bad request")).into(),
    };
    let _ = http::respond_typed(&mut stream, reply.status, reply.ctype, &reply.body);
}

/// The answer to `req`; `taken` is set once its body is read.
fn answer(req: &Request, stream: &mut impl Read, shared: &Arc<Shared>, taken: &mut bool) -> Reply {
    // The page the browser opens for "Find artist": a plain visit, so it
    // has no extension header; it holds nothing.
    if req.method == "GET" && req.path == "/v1/queue" {
        if !http::host_ok(req.header("host"), shared.port) {
            return (403, http::error_json("host")).into();
        }
        return Reply { status: 200, ctype: "text/html; charset=utf-8", body: QUEUE_PAGE.as_bytes().to_vec() };
    }
    if let Err(refused) = admit(req, shared.port) {
        return refused.into();
    }
    let token_ok = || shared.tokens.lock().unwrap_or_else(|e| e.into_inner()).use_token(req.header("x-osn-token").unwrap_or(""));
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/v1/status") => {
            let paired = token_ok();
            let ytdlp = paired && crate::media::ytdlp::find().is_some();
            let version = http::json_str(env!("CARGO_PKG_VERSION"));
            (200, format!("{{\"app\":\"on-screen-notes\",\"version\":{version},\"paired\":{paired},\"ytdlp\":{ytdlp}}}")).into()
        }
        ("POST", "/v1/pair") => pair(req, shared).into(),
        (_, path) if path != "/v1/status" && !token_ok() => (401, http::error_json("pair")).into(),
        ("POST", "/v1/media") => receive(req, stream, shared, taken).into(),
        ("POST", "/v1/link") => link(req, stream, shared, taken).into(),
        ("GET", "/v1/slides") => (200, shared.slides.lock().unwrap_or_else(|e| e.into_inner()).json()).into(),
        // Asked before a send that takes a while (a video to record).
        ("GET", "/v1/target") => match target(&extra_of(req), shared) {
            Ok(json) => (200, json).into(),
            Err(no) => no.into(),
        },
        ("POST", "/v1/check") => check(req, stream, shared, taken).into(),
        ("POST", "/v1/tag-copies") => tag_copies(req, stream, shared, taken).into(),
        ("POST", "/v1/find") => find(req, stream, shared, taken).into(),
        ("POST", "/v1/paste") => paste(req, shared).into(),
        ("POST", "/v1/text") => text(req, stream, shared, taken).into(),
        ("POST", "/v1/artist") => check_artist(req, shared).into(),
        ("POST", "/v1/artists") => artists(req, shared).into(),
        ("POST", "/v1/never") => never(req, shared).into(),
        ("POST", "/v1/tag-sent") => tag_sent(req, shared).into(),
        ("POST", "/v1/link-artist") => link_artist(req, shared).into(),
        ("GET", "/v1/artist-tags") => artist_tags(shared).into(),
        (method, path) if path.starts_with("/v1/queue/") => finding(method, &path["/v1/queue/".len()..], req, shared),
        _ => (404, http::error_json("not found")).into(),
    }
}

/// "Find artist"'s requests, under `/v1/queue/`: `next`, `stop`,
/// `<id>/picture`, `<id>/artist`, `<id>/skip`.
fn finding(method: &str, rest: &str, req: &Request, shared: &Shared) -> Reply {
    let q = || shared.queue.lock().unwrap_or_else(|e| e.into_inner());
    match (method, rest) {
        ("GET", "next") => {
            let json = match q().next() {
                queue::Next::Item { id, index, total } => format!("{{\"done\":false,\"id\":{id},\"index\":{index},\"total\":{total}}}"),
                queue::Next::Done { tagged, skipped, total } => format!("{{\"done\":true,\"tagged\":{tagged},\"skipped\":{skipped},\"total\":{total}}}"),
            };
            (200, json).into()
        }
        ("POST", "stop") => {
            let had = q().is_waiting();
            q().clear();
            if had {
                tell(shared, Event::Note("Stopped finding artists".into()));
            }
            (200, "{\"ok\":true}".to_string()).into()
        }
        _ => {
            let Some((id, what)) = rest.split_once('/').and_then(|(id, what)| Some((id.parse::<u64>().ok()?, what))) else {
                return (404, http::error_json("not found")).into();
            };
            match (method, what) {
                ("GET", "picture") => {
                    let Some(picture) = q().picture(id) else { return (404, http::error_json("no such picture")).into() };
                    match queue::jpeg(&picture) {
                        Ok(bytes) => Reply { status: 200, ctype: "image/jpeg", body: bytes },
                        Err(e) => (500, http::error_json(&e)).into(),
                    }
                }
                ("POST", "artist") => {
                    let source = source_of(req);
                    if source.author.is_empty() {
                        return (400, http::error_json("no name")).into();
                    }
                    let Some((slide, key)) = q().resolve(id, queue::State::Tagged(source.author.clone())) else {
                        return (404, http::error_json("not waiting")).into();
                    };
                    tell(shared, Event::Artist { slide, key, source });
                    (200, "{\"ok\":true}".to_string()).into()
                }
                ("POST", "skip") => match q().resolve(id, queue::State::Skipped) {
                    Some(_) => {
                        shared.ctx.request_repaint();
                        (200, "{\"ok\":true}".to_string()).into()
                    }
                    None => (404, http::error_json("not waiting")).into(),
                },
                _ => (404, http::error_json("not found")).into(),
            }
        }
    }
}

/// Turn away whatever is not the extension: another host name, a page's
/// preflight, a request without the extension's header, or one a web
/// page sent. `Err` holds the answer.
fn admit(req: &Request, port: u16) -> Result<(), (u16, String)> {
    if !http::host_ok(req.header("host"), port) {
        return Err((403, http::error_json("host")));
    }
    // A page must ask before it sends `X-OSN` (CORS); the answer is no.
    if req.method == "OPTIONS" {
        return Err((403, http::error_json("no")));
    }
    if req.header("x-osn").is_none() {
        return Err((403, http::error_json("not the extension")));
    }
    if req.header("origin").is_some_and(|o| o.starts_with("http:") || o.starts_with("https:")) {
        return Err((403, http::error_json("not the extension")));
    }
    Ok(())
}

fn pair(req: &Request, shared: &Shared) -> (u16, String) {
    let mut client: String = req.text("x-osn-client").chars().filter(|c| !c.is_control()).take(80).collect();
    if client.trim().is_empty() {
        client = "A browser extension".into();
    }
    let (tx, rx) = mpsc::channel();
    if shared.events.lock().unwrap_or_else(|e| e.into_inner()).send(Event::Pair { client: client.clone(), reply: tx }).is_err() {
        return (503, http::error_json("app closing"));
    }
    shared.ctx.request_repaint();
    match rx.recv_timeout(PAIR_WAIT) {
        Ok(true) => {
            // Its own id for itself: connecting again replaces its old token.
            let install: String = req.text("x-osn-install").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
            let token = shared.tokens.lock().unwrap_or_else(|e| e.into_inner()).add(&client, &install);
            (200, format!("{{\"token\":{}}}", http::json_str(&token)))
        }
        Ok(false) => (403, http::error_json("denied")),
        Err(_) => (408, http::error_json("no answer")),
    }
}

/// `Slides::target` as the slides are now.
fn target(extra: &Extra, shared: &Shared) -> Result<String, (u16, String)> {
    shared.slides.lock().unwrap_or_else(|e| e.into_inner()).target(extra)
}

/// Take the file in, then tell the UI. Turned away at once when its slide
/// is locked, so the browser can say so.
fn receive(req: &Request, stream: &mut impl Read, shared: &Shared, taken: &mut bool) -> (u16, String) {
    // Taken already: its answer was lost, so it is tried again.
    let id = send_id(req);
    if let Some(n) = shared.landed_as(&id) {
        return (200, format!("{{\"ok\":true,\"sent\":{n}}}"));
    }
    let extra = extra_of(req);
    if let Err(no) = target(&extra, shared) {
        return no;
    }
    let Some(len) = req.content_length() else { return (411, http::error_json("length")) };
    if len > MAX_BODY {
        return (413, http::error_json("too big"));
    }
    let name = req.text("x-osn-name");
    let Some(ext) = ext_for(req.header("content-type").unwrap_or(""), &name) else {
        return (415, http::error_json("not a picture, GIF or video"));
    };
    let n = shared.count.fetch_add(1, Ordering::Relaxed);
    let dir = shared.incoming.join(n.to_string());
    let path = dir.join(file_name(&name, ext));
    *taken = true;
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| write_body(&path, &req.body_start, stream, len)) {
        log::warn!("browser link: {e}");
        let _ = std::fs::remove_dir_all(&dir);
        return (400, http::error_json("cut short"));
    }
    let source = source_of(req);
    // Two tries of one send at once: the one that got here first is it.
    let mut landed = shared.landed();
    if let Some(n) = (!id.is_empty()).then(|| landed.iter().find(|(k, _)| *k == id).map(|(_, n)| *n)).flatten() {
        let _ = std::fs::remove_dir_all(&dir);
        return (200, format!("{{\"ok\":true,\"sent\":{n}}}"));
    }
    if shared.events.lock().unwrap_or_else(|e| e.into_inner()).send(Event::Media { path, source, extra }).is_err() {
        let _ = std::fs::remove_dir_all(&dir);
        return (503, http::error_json("app closing"));
    }
    remember(&mut landed, &id, n);
    drop(landed);
    shared.ctx.request_repaint();
    // The number names it for `/v1/tag-sent`, whatever its address.
    (200, format!("{{\"ok\":true,\"sent\":{n}}}"))
}

/// The number `/v1/media` answered for the file at `path`
/// (`incoming/<n>/<name>`), if it came that way.
pub fn sent_number(path: &Path) -> Option<u64> {
    path.parent()?.file_name()?.to_str()?.parse().ok()
}

/// Read and drop what is left of a body not taken (see `DRAIN`).
fn drain(req: &Request, stream: &mut impl Read) {
    let Some(len) = req.content_length() else { return };
    let left = len.saturating_sub(req.body_start.len() as u64);
    if left > 0 && left <= DRAIN {
        let _ = std::io::copy(&mut stream.take(left), &mut std::io::sink());
    }
}

/// Where it came from, as the extension's headers say.
fn source_of(req: &Request) -> Source {
    Source {
        page: req.text("x-osn-page"),
        post: req.text("x-osn-post"),
        author: super::clean_handle(&req.text("x-osn-author")),
        site: req.text("x-osn-site").chars().filter(|c| !c.is_control()).take(40).collect(),
        media: req.text("x-osn-media"),
    }
}

/// What the user asked for with it, as the extension's headers say.
fn extra_of(req: &Request) -> Extra {
    let tags = crate::canvas::shape::parse_tags(&req.text("x-osn-tags")).into_iter().take(32).map(|t| t.chars().take(64).collect()).collect();
    let slide = req.header("x-osn-slide").and_then(|s| s.trim().parse::<usize>().ok()).map(|i| (i, req.text("x-osn-slide-name")));
    Extra { tags, slide }
}

/// Read a picture's bytes (at most `MAX_PICTURE`) from the body.
fn picture_body(req: &Request, stream: &mut impl Read, taken: &mut bool) -> Result<Vec<u8>, (u16, String)> {
    let Some(len) = req.content_length() else { return Err((411, http::error_json("length"))) };
    if len > MAX_PICTURE {
        return Err((413, http::error_json("too big")));
    }
    *taken = true;
    let mut body = req.body_start[..req.body_start.len().min(len as usize)].to_vec();
    let rest = len - body.len() as u64;
    if stream.take(rest).read_to_end(&mut body).map_or(true, |n| n as u64 != rest) {
        return Err((400, http::error_json("cut short")));
    }
    Ok(body)
}

/// Is this picture on a slide already?
/// `{"found":[{"index":3,"name":"…"}],"copies":2,"untagged":1,"tags":[["…"]]}`
/// (`found`: at most five slides; `untagged`: copies with no artist's tag;
/// `tags`: the artists' tags of the others, as `Copies` has them).
fn check(req: &Request, stream: &mut impl Read, shared: &Shared, taken: &mut bool) -> (u16, String) {
    let body = match picture_body(req, stream, taken) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let Some(print) = crate::tools::similar::Print::of_bytes(&body) else { return (415, http::error_json("not a picture")) };
    let (tx, rx) = mpsc::channel();
    if !tell(shared, Event::Check { print, reply: tx }) {
        return (503, http::error_json("app closing"));
    }
    match rx.recv_timeout(CHECK_WAIT) {
        Ok(c) => {
            let list: Vec<String> = c.slides.iter().map(|(i, n)| format!("{{\"index\":{i},\"name\":{}}}", http::json_str(n))).collect();
            let tags: Vec<String> = c.tags.iter().map(|way| format!("[{}]", way.iter().map(|t| http::json_str(t)).collect::<Vec<_>>().join(","))).collect();
            (200, format!("{{\"found\":[{}],\"copies\":{},\"untagged\":{},\"tags\":[{}]}}", list.join(","), c.copies, c.untagged, tags.join(",")))
        }
        Err(_) => (503, http::error_json("still reading the slides")),
    }
}

/// Tag the copies of this picture on the slides that have no artist's tag
/// with who posted it (`X-OSN-Author`, and `-Site`, `-Post`, `-Page`,
/// `-Media` for where it came from). `{"tag":"…","tagged":2,"locked":0}`;
/// 409 when the account is never the artist.
fn tag_copies(req: &Request, stream: &mut impl Read, shared: &Shared, taken: &mut bool) -> (u16, String) {
    let source = source_of(req);
    if source.author.is_empty() {
        return (400, http::error_json("no name"));
    }
    let body = match picture_body(req, stream, taken) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let Some(print) = crate::tools::similar::Print::of_bytes(&body) else { return (415, http::error_json("not a picture")) };
    let (tx, rx) = mpsc::channel();
    if !tell(shared, Event::TagCopies { print, source, reply: tx }) {
        return (503, http::error_json("app closing"));
    }
    match rx.recv_timeout(CHECK_WAIT) {
        Ok(t) if t.never => (409, http::error_json("never the artist")),
        Ok(t) => (200, format!("{{\"tag\":{},\"tagged\":{},\"locked\":{}}}", http::json_str(&t.tag), t.tagged, t.locked)),
        Err(_) => (503, http::error_json("still reading the slides")),
    }
}

/// Show this picture on the slides, with the app in front: its copy, if
/// there is one only, else pictures like it in the app's find.
fn find(req: &Request, stream: &mut impl Read, shared: &Shared, taken: &mut bool) -> (u16, String) {
    let body = match picture_body(req, stream, taken) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let ext = match image::guess_format(&body) {
        Ok(image::ImageFormat::Png) => "png",
        Ok(image::ImageFormat::Jpeg) => "jpg",
        Ok(image::ImageFormat::WebP) => "webp",
        Ok(image::ImageFormat::Gif) => "gif",
        Ok(image::ImageFormat::Bmp) => "bmp",
        _ => return (415, http::error_json("not a picture")),
    };
    let print = crate::tools::similar::Print::of_bytes(&body);
    let n = shared.count.fetch_add(1, Ordering::Relaxed);
    let dir = shared.incoming.join(n.to_string());
    let path = dir.join(format!("look-for.{ext}"));
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &body)) {
        return (500, http::error_json(&e.to_string()));
    }
    if !tell(shared, Event::Find { path, print }) {
        return (503, http::error_json("app closing"));
    }
    (200, "{\"ok\":true}".to_string())
}

/// Text past this is cut (a label caps it lower still).
const MAX_TEXT: usize = 100_000;

/// What the clipboard held, for `/v1/paste`.
#[derive(Debug, PartialEq)]
enum Clip {
    /// A picture (a screenshot, a picture copied in the browser), as
    /// RGBA rows.
    Picture { width: usize, height: usize, rgba: Vec<u8> },
    Text(String),
    Nothing,
}

/// The OS clipboard now: a picture first, else text.
fn read_clipboard() -> Clip {
    let Ok(mut cb) = arboard::Clipboard::new() else { return Clip::Nothing };
    if let Ok(img) = cb.get_image() {
        if img.width > 0 && img.height > 0 {
            return Clip::Picture { width: img.width, height: img.height, rgba: img.bytes.into_owned() };
        }
    }
    match cb.get_text() {
        Ok(t) if !t.trim().is_empty() => Clip::Text(t),
        _ => Clip::Nothing,
    }
}

/// "Send what's on the clipboard": the app reads it (the extension would
/// need a permission to), and it lands as a sent file does — on the
/// slide asked for, with the tags asked for. Answers what it was:
/// `{"what":"picture"}`, `"text"`, `"objects"` (a copy made in the app:
/// pasted there, not here) or `"none"`.
fn paste(req: &Request, shared: &Shared) -> (u16, String) {
    let extra = extra_of(req);
    match target(&extra, shared) {
        Ok(_) => deliver(read_clipboard(), extra, shared),
        Err(no) => no,
    }
}

fn deliver(clip: Clip, extra: Extra, shared: &Shared) -> (u16, String) {
    let what = |w: &str| (200, format!("{{\"what\":\"{w}\"}}"));
    match clip {
        Clip::Picture { width, height, rgba } => {
            let Some(img) = image::RgbaImage::from_raw(width as u32, height as u32, rgba) else { return what("none") };
            let n = shared.count.fetch_add(1, Ordering::Relaxed);
            let dir = shared.incoming.join(n.to_string());
            let path = dir.join("clipboard.png");
            let saved = std::fs::create_dir_all(&dir).map_err(|e| e.to_string()).and_then(|_| img.save_with_format(&path, image::ImageFormat::Png).map_err(|e| e.to_string()));
            if let Err(e) = saved {
                let _ = std::fs::remove_dir_all(&dir);
                return (500, http::error_json(&e));
            }
            if !tell(shared, Event::Media { path, source: Source::default(), extra }) {
                let _ = std::fs::remove_dir_all(&dir);
                return (503, http::error_json("app closing"));
            }
            what("picture")
        }
        Clip::Text(t) if t == crate::app::CLIP_MARKER => what("objects"),
        Clip::Text(t) => {
            let text = t.chars().take(MAX_TEXT).collect();
            if !tell(shared, Event::Text { text, extra, page: String::new() }) {
                return (503, http::error_json("app closing"));
            }
            what("text")
        }
        Clip::Nothing => what("none"),
    }
}

/// Text highlighted on a page (the body, UTF-8): a new label, with what
/// the user asked for with it.
fn text(req: &Request, stream: &mut impl Read, shared: &Shared, taken: &mut bool) -> (u16, String) {
    let extra = extra_of(req);
    if let Err(no) = target(&extra, shared) {
        return no;
    }
    let Some(len) = req.content_length() else { return (411, http::error_json("length")) };
    // UTF-8 takes up to four bytes a character.
    if len > (MAX_TEXT * 4) as u64 {
        return (413, http::error_json("too big"));
    }
    *taken = true;
    let mut body = req.body_start[..req.body_start.len().min(len as usize)].to_vec();
    let rest = len - body.len() as u64;
    if stream.take(rest).read_to_end(&mut body).map_or(true, |n| n as u64 != rest) {
        return (400, http::error_json("cut short"));
    }
    let text: String = String::from_utf8_lossy(&body).chars().take(MAX_TEXT).collect();
    if text.trim().is_empty() {
        return (400, http::error_json("no text"));
    }
    // Only a web page's address: it is opened in the browser later.
    let page = req.text("x-osn-page");
    let page = if (page.starts_with("https://") || page.starts_with("http://")) && page.len() <= 4000 && !page.chars().any(char::is_control) { page } else { String::new() };
    if !tell(shared, Event::Text { text, extra, page }) {
        return (503, http::error_json("app closing"));
    }
    (200, "{\"ok\":true}".to_string())
}

/// Ask the UI about `names`; `None` when it is closing or does not answer.
fn directory(shared: &Shared, names: Vec<String>, open: bool) -> Option<Directory> {
    let (tx, rx) = mpsc::channel();
    if !tell(shared, Event::Artists { names, open, reply: tx }) {
        return None;
    }
    rx.recv_timeout(CHECK_WAIT).ok()
}

/// "Is this artist on my slides?" (`X-OSN-Author`): find opens on their
/// tag when the app has one, unless `X-OSN-Open: 0` (the extension says
/// it first, and opens it on request). `{"found":true,"name":"…","tag":"…",
/// "aliases":[…],"objects":12,"slides":3,"never":false,"unread":0}`;
/// `found` false when no tag of theirs is on a slide.
fn check_artist(req: &Request, shared: &Shared) -> (u16, String) {
    let author = super::clean_handle(&req.text("x-osn-author"));
    if author.is_empty() {
        return (400, http::error_json("no name"));
    }
    let open = !req.header("x-osn-open").is_some_and(|v| v.trim() == "0");
    match directory(shared, vec![author], open) {
        Some(d) => (200, info_json(d.artists.first().unwrap_or(&ArtistInfo::default()), Some(d.unread))),
        None => (503, http::error_json("no answer")),
    }
}

/// The handle `X-OSN-Author` names the same artist as the tag `X-OSN-Tag`
/// the slides have: they are linked. What the app knows of the handle
/// now, as `/v1/artist` answers; 404 when no slide has the tag.
fn link_artist(req: &Request, shared: &Shared) -> (u16, String) {
    let author = super::clean_handle(&req.text("x-osn-author"));
    let tag = req.text("x-osn-tag").trim().trim_start_matches('#').chars().filter(|c| !c.is_control()).take(64).collect::<String>();
    if author.is_empty() || tag.is_empty() {
        return (400, http::error_json("no name or tag"));
    }
    let (tx, rx) = mpsc::channel();
    if !tell(shared, Event::LinkArtist { author, tag, reply: tx }) {
        return (503, http::error_json("app closing"));
    }
    match rx.recv_timeout(CHECK_WAIT) {
        Ok(Some(d)) => (200, info_json(d.artists.first().unwrap_or(&ArtistInfo::default()), Some(d.unread))),
        Ok(None) => (404, http::error_json("no such tag")),
        Err(_) => (503, http::error_json("no answer")),
    }
}

/// The artists' tags on the slides, most used first:
/// `{"tags":[{"tag":"kaizin_art","objects":12}],"unread":0}`.
fn artist_tags(shared: &Shared) -> (u16, String) {
    let (tx, rx) = mpsc::channel();
    if !tell(shared, Event::ArtistTags { reply: tx }) {
        return (503, http::error_json("app closing"));
    }
    match rx.recv_timeout(CHECK_WAIT) {
        Ok(l) => {
            let list: Vec<String> = l.tags.iter().map(|(t, n)| format!("{{\"tag\":{},\"objects\":{n}}}", http::json_str(t))).collect();
            (200, format!("{{\"tags\":[{}],\"unread\":{}}}", list.join(","), l.unread))
        }
        Err(_) => (503, http::error_json("no answer")),
    }
}

/// What the app knows of the handles in `X-OSN-Names` (comma
/// separated, at most 64), each as `/v1/artist` answers, and every
/// account that is never the artist:
/// `{"artists":[…],"never":[…],"unread":0}`.
fn artists(req: &Request, shared: &Shared) -> (u16, String) {
    let names: Vec<String> = req.text("x-osn-names").split(',').map(super::clean_handle).filter(|n| !n.is_empty()).take(64).collect();
    let Some(d) = directory(shared, names, false) else { return (503, http::error_json("no answer")) };
    let list: Vec<String> = d.artists.iter().map(|a| info_json(a, None)).collect();
    let never: Vec<String> = d.never.iter().map(|n| http::json_str(n)).collect();
    (200, format!("{{\"artists\":[{}],\"never\":[{}],\"unread\":{}}}", list.join(","), never.join(","), d.unread))
}

/// The account `X-OSN-Author` posts other people's art (`X-OSN-Never: 0`
/// takes it back); `X-OSN-Undo: 1` takes its handle off what was tagged
/// with it while sending this run. `{"ok":true,"untagged":1}`.
fn never(req: &Request, shared: &Shared) -> (u16, String) {
    let author = super::clean_handle(&req.text("x-osn-author"));
    if author.is_empty() {
        return (400, http::error_json("no name"));
    }
    let never = !req.header("x-osn-never").is_some_and(|v| v.trim() == "0");
    let undo = req.header("x-osn-undo").is_some_and(|v| v.trim() == "1");
    let (tx, rx) = mpsc::channel();
    if !tell(shared, Event::Never { author, never, undo, reply: tx }) {
        return (503, http::error_json("app closing"));
    }
    match rx.recv_timeout(CHECK_WAIT) {
        Ok(n) => (200, format!("{{\"ok\":true,\"untagged\":{n}}}")),
        Err(_) => (503, http::error_json("no answer")),
    }
}

/// Who made a picture sent earlier (`X-OSN-Sent`, the number `/v1/media`
/// answered, else `X-OSN-Media`, its file's address as it was sent):
/// `X-OSN-Author` (and `-Site`, `-Post`, `-Page`). `{"ok":true}`, or 404
/// when no picture sent this run was that one.
fn tag_sent(req: &Request, shared: &Shared) -> (u16, String) {
    let source = source_of(req);
    let sent = req.header("x-osn-sent").and_then(|v| v.trim().parse::<u64>().ok());
    if source.author.is_empty() || (source.media.is_empty() && sent.is_none()) {
        return (400, http::error_json("no name or picture"));
    }
    let (tx, rx) = mpsc::channel();
    if !tell(shared, Event::TagSent { source, sent, reply: tx }) {
        return (503, http::error_json("app closing"));
    }
    match rx.recv_timeout(CHECK_WAIT) {
        Ok(true) => (200, "{\"ok\":true}".to_string()),
        Ok(false) => (404, http::error_json("not sent this run")),
        Err(_) => (503, http::error_json("no answer")),
    }
}

fn info_json(a: &ArtistInfo, unread: Option<usize>) -> String {
    let aliases: Vec<String> = a.aliases.iter().map(|t| http::json_str(t)).collect();
    let unread = unread.map(|u| format!(",\"unread\":{u}")).unwrap_or_default();
    format!(
        "{{\"found\":{},\"name\":{},\"tag\":{},\"aliases\":[{}],\"objects\":{},\"slides\":{},\"never\":{}{unread}}}",
        a.objects > 0,
        http::json_str(&a.name),
        http::json_str(&a.tag),
        aliases.join(","),
        a.objects,
        a.slides,
        a.never
    )
}

fn tell(shared: &Shared, event: Event) -> bool {
    let sent = shared.events.lock().unwrap_or_else(|e| e.into_inner()).send(event).is_ok();
    shared.ctx.request_repaint();
    sent
}

/// A video the page only streams: download it from its post with yt-dlp
/// (the body holds the site's cookies, in the Netscape format yt-dlp
/// reads, or nothing). Answered at once; the download goes on in its own
/// thread, and each file it brings lands like a sent one.
fn link(req: &Request, stream: &mut impl Read, shared: &Arc<Shared>, taken: &mut bool) -> (u16, String) {
    let url = req.text("x-osn-link");
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.len() > 4000 {
        return (400, http::error_json("no address to download from"));
    }
    let extra = extra_of(req);
    if let Err(no) = target(&extra, shared) {
        return no;
    }
    let Some(exe) = crate::media::ytdlp::find() else {
        tell(shared, Event::NeedYtdlp);
        return (503, http::error_json("ytdlp"));
    };
    let len = req.content_length().unwrap_or(0);
    if len > MAX_COOKIES {
        return (413, http::error_json("too big"));
    }
    let n = shared.count.fetch_add(1, Ordering::Relaxed);
    // Downloading already: its answer was lost, so it is asked again.
    let id = send_id(req);
    {
        let mut landed = shared.landed();
        if !id.is_empty() && landed.iter().any(|(k, _)| *k == id) {
            return (202, "{\"ok\":true}".to_string());
        }
        remember(&mut landed, &id, n);
    }
    let dir = shared.incoming.join(n.to_string());
    let cookies = (len > 0).then(|| dir.join("cookies.txt"));
    *taken = true;
    let written = std::fs::create_dir_all(&dir).and_then(|_| match &cookies {
        Some(c) => write_body(c, &req.body_start, stream, len),
        None => Ok(()),
    });
    if let Err(e) = written {
        log::warn!("browser link: {e}");
        let _ = std::fs::remove_dir_all(&dir);
        return (400, http::error_json("cut short"));
    }
    let source = source_of(req);
    let shared = Arc::clone(shared);
    let spawned = std::thread::Builder::new().name("osn-ytdlp".into()).spawn(move || {
        let site = if source.site.is_empty() { String::new() } else { format!(" from {}", source.site) };
        tell(&shared, Event::Note(format!("Downloading the video{site}…")));
        let mut got = crate::media::ytdlp::download(&exe, &url, &dir, cookies.as_deref());
        // Sites change, and yt-dlp follows them: an old one is often why a
        // download fails. Updated once a run, then tried again.
        let unreachable = got.as_ref().err().is_some_and(|e| e.starts_with(crate::media::ytdlp::UNREACHABLE));
        if got.is_err() && !unreachable && crate::media::ytdlp::claim_update() {
            tell(&shared, Event::Note("Updating yt-dlp, then trying again…".into()));
            match crate::media::ytdlp::update(&exe) {
                Ok(true) => got = crate::media::ytdlp::download(&exe, &url, &dir, cookies.as_deref()),
                Ok(false) => {}
                Err(e) => log::warn!("yt-dlp update: {e}"),
            }
        }
        // The site's cookies go as soon as yt-dlp is done with them.
        if let Some(c) = &cookies {
            let _ = std::fs::remove_file(c);
        }
        match got {
            Ok(files) => {
                for path in files {
                    tell(&shared, Event::Media { path, source: source.clone(), extra: extra.clone() });
                }
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                log::warn!("yt-dlp could not download {url}: {e}");
                tell(&shared, Event::Note(format!("Couldn't download the video: {e}")));
            }
        }
    });
    if let Err(e) = spawned {
        return (503, http::error_json(&e.to_string()));
    }
    (202, "{\"ok\":true}".to_string())
}

/// Write exactly `len` bytes: those that came with the head, then the rest.
fn write_body(path: &Path, start: &[u8], stream: &mut impl Read, len: u64) -> std::io::Result<()> {
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    let first = start.len().min(len as usize);
    out.write_all(&start[..first])?;
    let rest = len - first as u64;
    let copied = std::io::copy(&mut stream.take(rest), &mut out)?;
    if copied != rest {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the file was cut short"));
    }
    out.flush()
}

/// The extension a file of this type is imported as, from its type, or
/// else its name. `None` for anything else.
pub(super) fn ext_for(content_type: &str, name: &str) -> Option<&'static str> {
    let mime = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let by_type = match mime.as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" | "image/pjpeg" => Some("jpg"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        "image/gif" => Some("gif"),
        "video/mp4" => Some("mp4"),
        "video/x-m4v" => Some("m4v"),
        "video/webm" => Some("webm"),
        "video/quicktime" => Some("mov"),
        "video/x-matroska" => Some("mkv"),
        _ => None,
    };
    by_type.or_else(|| {
        let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
        let known = crate::media::import::IMAGE_EXTS.iter().chain(crate::media::import::VIDEO_EXTS).chain(&["gif"]);
        known.copied().find(|k| *k == ext)
    })
}

/// A safe file name from what the page called it, ending in `ext`.
pub(super) fn file_name(name: &str, ext: &str) -> String {
    // Read by hand, not as a `Path`: on Windows "a:b" would be a drive.
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let stem = match base.rfind('.') {
        Some(i) if i > 0 => &base[..i],
        _ => base,
    };
    let mut clean: String = stem.chars().map(|c| if c.is_alphanumeric() || "-_. ".contains(c) { c } else { '_' }).take(80).collect();
    clean = clean.trim().trim_matches('.').to_string();
    if clean.is_empty() {
        clean = "from-browser".into();
    }
    format!("{clean}.{ext}")
}

/// Remove what is in `dir` (a run's leftovers), keeping `dir`.
fn clear_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let r = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        if let Err(err) = r {
            log::warn!("could not clear {}: {err}", p.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(text: &str) -> Request {
        http::read_head(&mut text.as_bytes()).unwrap()
    }

    #[test]
    fn only_the_extension_is_let_in() {
        let ok = req("GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:9\r\nX-OSN: 1\r\nOrigin: moz-extension://abc\r\n\r\n");
        assert!(admit(&ok, 9).is_ok());
        let chrome = req("GET /v1/status HTTP/1.1\r\nHost: 127.0.0.1:9\r\nX-OSN: 1\r\nOrigin: chrome-extension://abc\r\n\r\n");
        assert!(admit(&chrome, 9).is_ok());
        let page = req("POST /v1/pair HTTP/1.1\r\nHost: 127.0.0.1:9\r\nX-OSN: 1\r\nOrigin: https://evil.example\r\n\r\n");
        assert_eq!(admit(&page, 9).unwrap_err().0, 403);
        let preflight = req("OPTIONS /v1/media HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n");
        assert_eq!(admit(&preflight, 9).unwrap_err().0, 403);
        let plain = req("POST /v1/media HTTP/1.1\r\nHost: 127.0.0.1:9\r\n\r\n");
        assert_eq!(admit(&plain, 9).unwrap_err().0, 403);
        let rebound = req("GET /v1/status HTTP/1.1\r\nHost: evil.example:9\r\nX-OSN: 1\r\n\r\n");
        assert_eq!(admit(&rebound, 9).unwrap_err().0, 403);
    }

    #[test]
    fn files_are_typed_by_their_type_then_their_name() {
        assert_eq!(ext_for("image/jpeg", "x"), Some("jpg"));
        assert_eq!(ext_for("video/mp4; codecs=avc1", ""), Some("mp4"));
        assert_eq!(ext_for("application/octet-stream", "clip.WEBM"), Some("webm"));
        assert_eq!(ext_for("", "a.gif"), Some("gif"));
        assert_eq!(ext_for("image/avif", "a.avif"), None);
        assert_eq!(ext_for("text/html", "page.html"), None);
    }

    #[test]
    fn names_are_made_safe() {
        assert_eq!(file_name("GxY12abc.jpg", "jpg"), "GxY12abc.jpg");
        // Only the last part of a path is kept.
        assert_eq!(file_name("../../evil\\name.png", "png"), "name.png");
        assert_eq!(file_name("../../evil.png", "png"), "evil.png");
        assert_eq!(file_name("", "mp4"), "from-browser.mp4");
        assert_eq!(file_name("...", "gif"), "from-browser.gif");
        assert_eq!(file_name("a:b*c?.webp", "webp"), "a_b_c_.webp");
    }

    #[test]
    fn a_body_is_written_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("osn-body-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.bin");
        write_body(&p, b"abc", &mut &b"defgh"[..], 6).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"abcdef");
        assert!(write_body(&p, b"ab", &mut &b"c"[..], 6).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Find artist" through a real socket: the page, the next picture as
    /// a JPEG, an artist and a skip, then done; and none of it without
    /// the token.
    #[test]
    fn the_extension_works_through_find_artist() {
        let dir = std::env::temp_dir().join(format!("osn-queue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut tokens = Tokens::load_from(dir.join("browser-link.ron"));
        let token = tokens.add("Test", "");
        let port = {
            let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        let link = Link::start(port, egui::Context::default(), dir.join("incoming"), tokens);
        let ask = |method: &str, path: &str, extra: &str, token: &str| -> (String, Vec<u8>) {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let text = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-OSN: 1\r\nX-OSN-Token: {token}\r\n{extra}Content-Length: 0\r\n\r\n");
            s.write_all(text.as_bytes()).unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).unwrap();
            let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (String::from_utf8_lossy(&out[..split]).into_owned(), out[split + 4..].to_vec())
        };
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(40, 20, image::Rgba([200, 10, 10, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let png = std::sync::Arc::new(png);
        assert!(link.finding().is_none());
        link.find_artists(vec![(2, "a.png".into(), queue::Picture::Bytes(png.clone())), (2, "b.png".into(), queue::Picture::Bytes(png))]);
        assert_eq!(link.finding(), Some(Finding { answered: 0, total: 2, slide: 2, key: "a.png".into() }));
        // The page the browser opens needs no token, and says nothing.
        let (head, body) = ask("GET", "/v1/queue", "", "");
        assert!(head.contains("200 OK") && head.contains("text/html"), "{head}");
        assert!(String::from_utf8_lossy(&body).contains("On-Screen Notes extension"));
        assert!(ask("GET", "/v1/queue/next", "", "nope").0.contains("401"));
        let (_, next) = ask("GET", "/v1/queue/next", "", &token);
        let next = String::from_utf8(next).unwrap();
        assert!(next.starts_with("{\"done\":false,\"id\":"), "{next}");
        let id: u64 = next.split("\"id\":").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
        let (head, jpeg) = ask("GET", &format!("/v1/queue/{id}/picture"), "", &token);
        assert!(head.contains("image/jpeg"), "{head}");
        assert_eq!(image::load_from_memory(&jpeg).unwrap().width(), 40);
        assert!(ask("POST", &format!("/v1/queue/{id}/artist"), "", &token).0.contains("400"), "no name, no tag");
        let (head, _) = ask("POST", &format!("/v1/queue/{id}/artist"), "X-OSN-Author: %40Antin_Illust\r\nX-OSN-Site: X\r\n", &token);
        assert!(head.contains("200 OK"), "{head}");
        let ev = (0..200).find_map(|_| link.try_event().or_else(|| { std::thread::sleep(Duration::from_millis(10)); None }));
        match ev {
            Some(Event::Artist { slide, key, source }) => {
                assert_eq!((slide, key.as_str(), source.author.as_str(), source.site.as_str()), (2, "a.png", "Antin_Illust", "X"));
            }
            _ => panic!("no artist event"),
        }
        assert!(ask("POST", &format!("/v1/queue/{id}/artist"), "X-OSN-Author: x\r\n", &token).0.contains("404"), "answered once");
        let (_, next) = ask("GET", "/v1/queue/next", "", &token);
        let second: u64 = String::from_utf8(next).unwrap().split("\"id\":").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
        assert!(ask("POST", &format!("/v1/queue/{second}/skip"), "", &token).0.contains("200 OK"));
        let (_, done) = ask("GET", "/v1/queue/next", "", &token);
        assert_eq!(String::from_utf8(done).unwrap(), "{\"done\":true,\"tagged\":1,\"skipped\":1,\"total\":2}");
        assert!(link.finding().is_none());
        drop(link);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole way through a real socket: refused until paired, then
    /// the file lands in `incoming` and the UI hears of it.
    #[test]
    fn a_paired_extension_sends_a_picture() {
        let dir = std::env::temp_dir().join(format!("osn-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let port = {
            let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        let link = Link::start(port, egui::Context::default(), dir.join("incoming"), Tokens::load_from(dir.join("browser-link.ron")));
        assert!(link.status().starts_with("Listening"), "{}", link.status());
        let send = |text: &str, body: &[u8]| -> String {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(text.as_bytes()).unwrap();
            s.write_all(body).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let media = |token: &str| {
            format!(
                "POST /v1/media HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-OSN: 1\r\nX-OSN-Token: {token}\r\nContent-Type: image/png\r\nContent-Length: 4\r\nX-OSN-Name: pic%201.png\r\nX-OSN-Author: %40Antin_Illust\r\nX-OSN-Site: X\r\nX-OSN-Post: https%3A%2F%2Fx.com%2FAntin_Illust%2Fstatus%2F1\r\n\r\n"
            )
        };
        assert!(send(&media("nope"), b"\x89PNG").contains("401"));
        // Turned away with a big body still coming: the answer arrives
        // whole rather than as a reset connection.
        let big = vec![7u8; 4 << 20];
        let head = media("nope").replace("Content-Length: 4", &format!("Content-Length: {}", big.len()));
        assert!(send(&head, &big).contains("401 Unauthorized"));
        // Pairing waits on the UI: answer it from here.
        let asker = std::thread::spawn(move || {
            let text = format!("POST /v1/pair HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-OSN: 1\r\nX-OSN-Client: Firefox\r\nContent-Length: 0\r\n\r\n");
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(text.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        });
        let ev = (0..200).find_map(|_| link.try_event().or_else(|| { std::thread::sleep(Duration::from_millis(10)); None }));
        match ev {
            Some(Event::Pair { client, reply }) => {
                assert_eq!(client, "Firefox");
                reply.send(true).unwrap();
            }
            _ => panic!("no pair request"),
        }
        let answer = asker.join().unwrap();
        assert!(answer.contains("200 OK"), "{answer}");
        let token = answer.split("\"token\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
        // Tried again with the same id (its answer lost): taken once.
        let once = media(&token).replace("X-OSN-Site", "X-OSN-Send: abc-1\r\nX-OSN-Site");
        let ok = send(&once, b"\x89PNG");
        assert!(ok.contains("{\"ok\":true,\"sent\":"), "{ok}");
        assert_eq!(send(&once, b"\x89PNG"), ok, "the same answer again");
        let sent: u64 = ok.split("\"sent\":").nth(1).unwrap().trim_end_matches('}').parse().unwrap();
        let ev = (0..200).find_map(|_| link.try_event().or_else(|| { std::thread::sleep(Duration::from_millis(10)); None }));
        match ev {
            Some(Event::Media { path, source, .. }) => {
                assert_eq!(sent_number(&path), Some(sent), "the number names its file");
                assert_eq!(path.file_name().unwrap(), "pic 1.png");
                assert_eq!(std::fs::read(&path).unwrap(), b"\x89PNG");
                assert_eq!(source.author, "Antin_Illust");
                assert_eq!(source.site, "X");
                assert_eq!(source.post, "https://x.com/Antin_Illust/status/1");
            }
            _ => panic!("no media"),
        }
        assert!(next_event(&link).is_none(), "the second try isn't a second picture");
        let other = send(&media(&token).replace("X-OSN-Site", "X-OSN-Send: abc-2\r\nX-OSN-Site"), b"\x89PNG");
        assert!(other.contains("{\"ok\":true,\"sent\":") && other != ok, "{other}");
        assert!(matches!(next_event(&link), Some(Event::Media { .. })));
        assert!(link.status().contains("connected: Firefox"), "{}", link.status());
        drop(link);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn next_event(link: &Link) -> Option<Event> {
        (0..300).find_map(|_| link.try_event().or_else(|| { std::thread::sleep(Duration::from_millis(10)); None }))
    }

    /// Highlighted text and "is this artist on my slides?" through a real
    /// socket; the clipboard's picture, text and nothing as the app reads
    /// them (the real clipboard is the user's: not touched by tests).
    #[test]
    fn text_artists_and_the_clipboard_reach_the_app() {
        let dir = std::env::temp_dir().join(format!("osn-text-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut tokens = Tokens::load_from(dir.join("browser-link.ron"));
        let token = tokens.add("Test", "");
        let port = {
            let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        let link = Link::start(port, egui::Context::default(), dir.join("incoming"), tokens);
        let get_token = token.clone();
        let post = move |path: &str, extra: &str, body: &[u8]| -> String {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let head = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-OSN: 1\r\nX-OSN-Token: {token}\r\n{extra}Content-Length: {}\r\n\r\n", body.len());
            s.write_all(head.as_bytes()).unwrap();
            s.write_all(body).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };

        let ok = post("/v1/text", "X-OSN-Tags: quote%20anatomy\r\nX-OSN-Slide: 3\r\nX-OSN-Slide-Name: refs\r\nX-OSN-Page: https%3A%2F%2Fx.com%2Fa%2Fstatus%2F1\r\n", "Hands — ½ the work\nline two".as_bytes());
        assert!(ok.contains("{\"ok\":true}"), "{ok}");
        match next_event(&link) {
            Some(Event::Text { text, extra, page }) => {
                assert_eq!(page, "https://x.com/a/status/1");
                assert_eq!(text, "Hands — ½ the work\nline two");
                assert_eq!(extra.tags, vec!["quote".to_string(), "anatomy".to_string()]);
                assert_eq!(extra.slide, Some((3, "refs".to_string())));
            }
            _ => panic!("no text"),
        }
        assert!(post("/v1/text", "", b"  \n ").contains("400"), "nothing to put on");
        assert!(post("/v1/text", "X-OSN-Page: javascript%3Aalert(1)\r\n", b"x").contains("{\"ok\":true}"));
        assert!(matches!(next_event(&link), Some(Event::Text { page, .. }) if page.is_empty()), "only web pages are kept");

        // The UI answers from its own thread: here, a stand-in.
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/artist", "X-OSN-Author: %40Kaizin.Art\r\n", b""));
        let kaizin = ArtistInfo { name: "Kaizin.Art".into(), tag: "kaizin_art".into(), aliases: vec!["kzn".into()], objects: 12, slides: 3, never: false };
        match next_event(&link) {
            Some(Event::Artists { names, open, reply }) => {
                assert_eq!((names, open), (vec!["Kaizin.Art".to_string()], true));
                reply.send(Directory { artists: vec![kaizin.clone()], never: vec![], unread: 0 }).unwrap();
            }
            _ => panic!("no artist check"),
        }
        let answer = asker.join().unwrap();
        assert!(
            answer.ends_with("{\"found\":true,\"name\":\"Kaizin.Art\",\"tag\":\"kaizin_art\",\"aliases\":[\"kzn\"],\"objects\":12,\"slides\":3,\"never\":false,\"unread\":0}"),
            "{answer}"
        );
        assert!(post("/v1/artist", "", b"").contains("400"), "no name");
        // The extension says it first: nothing opens until asked.
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/artist", "X-OSN-Author: kaizin.art\r\nX-OSN-Open: 0\r\n", b""));
        match next_event(&link) {
            Some(Event::Artists { open, reply, .. }) => {
                assert!(!open);
                reply.send(Directory { artists: vec![kaizin.clone()], never: vec![], unread: 0 }).unwrap();
            }
            _ => panic!("no artist check"),
        }
        assert!(asker.join().unwrap().contains("\"found\":true"));
        // "Same artist as #kzn": linked, then what the app knows of it.
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/link-artist", "X-OSN-Author: %40Kaizin.Art\r\nX-OSN-Tag: %23kzn\r\n", b""));
        match next_event(&link) {
            Some(Event::LinkArtist { author, tag, reply }) => {
                assert_eq!((author.as_str(), tag.as_str()), ("Kaizin.Art", "kzn"));
                reply.send(Some(Directory { artists: vec![kaizin.clone()], never: vec![], unread: 1 })).unwrap();
            }
            _ => panic!("no link"),
        }
        assert!(asker.join().unwrap().ends_with("\"objects\":12,\"slides\":3,\"never\":false,\"unread\":1}"));
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/link-artist", "X-OSN-Author: a\r\nX-OSN-Tag: nope\r\n", b""));
        match next_event(&link) {
            Some(Event::LinkArtist { reply, .. }) => reply.send(None).unwrap(),
            _ => panic!("no link"),
        }
        assert!(asker.join().unwrap().contains("404"), "no such tag");
        assert!(post("/v1/link-artist", "X-OSN-Author: a\r\n", b"").contains("400"), "linked to what?");
        // The artists' tags, for the box that takes one.
        let get = move || -> String {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let head = format!("GET /v1/artist-tags HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-OSN: 1\r\nX-OSN-Token: {get_token}\r\n\r\n");
            s.write_all(head.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let asker = std::thread::spawn(get);
        match next_event(&link) {
            Some(Event::ArtistTags { reply }) => reply.send(TagList { tags: vec![("kaizin_art".into(), 12), ("Antin \"A\"".into(), 1)], unread: 2 }).unwrap(),
            _ => panic!("no tag list"),
        }
        assert!(asker.join().unwrap().ends_with("{\"tags\":[{\"tag\":\"kaizin_art\",\"objects\":12},{\"tag\":\"Antin \\\"A\\\"\",\"objects\":1}],\"unread\":2}"));
        // Many at once, for the browser to show; nothing opens.
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/artists", "X-OSN-Names: Kaizin.Art,%40artdaily,%20,bad%2Fname\r\n", b""));
        match next_event(&link) {
            Some(Event::Artists { names, open, reply }) => {
                assert_eq!(names, ["Kaizin.Art", "artdaily", "badname"]);
                assert!(!open);
                let daily = ArtistInfo { name: "artdaily".into(), never: true, ..Default::default() };
                reply.send(Directory { artists: vec![kaizin, daily], never: vec!["artdaily".into()], unread: 2 }).unwrap();
            }
            _ => panic!("no artists question"),
        }
        let answer = asker.join().unwrap();
        assert!(answer.contains("{\"found\":false,\"name\":\"artdaily\",\"tag\":\"\",\"aliases\":[],\"objects\":0,\"slides\":0,\"never\":true}],\"never\":[\"artdaily\"],\"unread\":2}"), "{answer}");
        // A reposter, and taking it back.
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/never", "X-OSN-Author: artdaily\r\nX-OSN-Undo: 1\r\n", b""));
        match next_event(&link) {
            Some(Event::Never { author, never, undo, reply }) => {
                assert_eq!((author.as_str(), never, undo), ("artdaily", true, true));
                reply.send(1).unwrap();
            }
            _ => panic!("no never"),
        }
        assert!(asker.join().unwrap().ends_with("{\"ok\":true,\"untagged\":1}"));
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/never", "X-OSN-Author: artdaily\r\nX-OSN-Never: 0\r\n", b""));
        match next_event(&link) {
            Some(Event::Never { never, undo, reply, .. }) => {
                assert!(!never && !undo);
                reply.send(0).unwrap();
            }
            _ => panic!("no never"),
        }
        asker.join().unwrap();
        // Who made a picture sent untagged, picked on Lens afterwards.
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/tag-sent", "X-OSN-Author: kaizin.art\r\nX-OSN-Site: Instagram\r\nX-OSN-Media: https%3A%2F%2Fcdn.example%2Fa.jpg\r\n", b""));
        match next_event(&link) {
            Some(Event::TagSent { source, sent, reply }) => {
                assert_eq!((source.author.as_str(), source.media.as_str(), sent), ("kaizin.art", "https://cdn.example/a.jpg", None));
                reply.send(false).unwrap();
            }
            _ => panic!("no tag-sent"),
        }
        assert!(asker.join().unwrap().contains("404"));
        assert!(post("/v1/tag-sent", "X-OSN-Author: x\r\n", b"").contains("400"), "which picture?");
        // Typed in the browser for a picture with no address (a frame, a
        // screenshot): known by the number the send was answered with.
        let ask = post.clone();
        let asker = std::thread::spawn(move || ask("/v1/tag-sent", "X-OSN-Author: kzn\r\nX-OSN-Sent: 7\r\n", b""));
        match next_event(&link) {
            Some(Event::TagSent { source, sent, reply }) => {
                assert_eq!((source.author.as_str(), sent), ("kzn", Some(7)));
                reply.send(true).unwrap();
            }
            _ => panic!("no tag-sent"),
        }
        assert!(asker.join().unwrap().ends_with("{\"ok\":true}"));

        // On a slide already: where, how many copies have no artist, and
        // who the others are tagged with.
        let mut png = Vec::new();
        image::RgbaImage::from_fn(32, 24, |x, y| image::Rgba([(x * 8) as u8, (y * 10) as u8, 90, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (ask, pic) = (post.clone(), png.clone());
        let asker = std::thread::spawn(move || ask("/v1/check", "Content-Type: image/png\r\n", &pic));
        match next_event(&link) {
            Some(Event::Check { reply, .. }) => reply
                .send(Copies { slides: vec![(2, "refs".into())], copies: 3, untagged: 1, tags: vec![vec!["kaizin_art".into(), "a\"b".into()], vec!["kzn".into()]] })
                .unwrap(),
            _ => panic!("no check"),
        }
        assert!(asker.join().unwrap().ends_with("{\"found\":[{\"index\":2,\"name\":\"refs\"}],\"copies\":3,\"untagged\":1,\"tags\":[[\"kaizin_art\",\"a\\\"b\"],[\"kzn\"]]}"));
        // "Show in app": the picture, and its print to find its one copy.
        let (ask, pic) = (post.clone(), png.clone());
        let asker = std::thread::spawn(move || ask("/v1/find", "Content-Type: image/png\r\n", &pic));
        match next_event(&link) {
            Some(Event::Find { path, print }) => {
                assert_eq!(path.file_name().unwrap(), "look-for.png");
                assert!(print.is_some());
            }
            _ => panic!("no find"),
        }
        assert!(asker.join().unwrap().ends_with("{\"ok\":true}"));
        // …so its copies are tagged with who posted it.
        let (ask, pic) = (post.clone(), png.clone());
        let asker = std::thread::spawn(move || ask("/v1/tag-copies", "X-OSN-Author: %40kaizin.art\r\nX-OSN-Site: Instagram\r\nX-OSN-Post: https%3A%2F%2Fwww.instagram.com%2Fp%2Fx%2F\r\n", &pic));
        match next_event(&link) {
            Some(Event::TagCopies { source, reply, .. }) => {
                assert_eq!((source.author.as_str(), source.site.as_str(), source.post.as_str()), ("kaizin.art", "Instagram", "https://www.instagram.com/p/x/"));
                reply.send(CopiesTagged { tag: "kaizin.art".into(), tagged: 2, locked: 1, never: false }).unwrap();
            }
            _ => panic!("no tag-copies"),
        }
        assert!(asker.join().unwrap().ends_with("{\"tag\":\"kaizin.art\",\"tagged\":2,\"locked\":1}"));
        let (ask, pic) = (post.clone(), png.clone());
        let asker = std::thread::spawn(move || ask("/v1/tag-copies", "X-OSN-Author: artdaily\r\n", &pic));
        match next_event(&link) {
            Some(Event::TagCopies { reply, .. }) => reply.send(CopiesTagged { never: true, ..Default::default() }).unwrap(),
            _ => panic!("no tag-copies"),
        }
        assert!(asker.join().unwrap().contains("409"), "never the artist");
        assert!(post("/v1/tag-copies", "", &png).contains("400"), "tagged with whom?");
        assert!(post("/v1/tag-copies", "X-OSN-Author: x\r\n", b"not a picture").contains("415"));

        let extra = Extra { tags: vec!["shot".into()], slide: None };
        let rgba = [255u8, 0, 0, 255].repeat(6);
        assert_eq!(deliver(Clip::Picture { width: 3, height: 2, rgba }, extra.clone(), &link.shared), (200, "{\"what\":\"picture\"}".to_string()));
        match next_event(&link) {
            Some(Event::Media { path, source, extra: got }) => {
                assert_eq!(path.file_name().unwrap(), "clipboard.png");
                assert!(path.starts_with(dir.join("incoming")));
                let img = image::open(&path).unwrap().to_rgba8();
                assert_eq!((img.width(), img.height(), img.get_pixel(2, 1).0), (3, 2, [255, 0, 0, 255]));
                assert_eq!(source, Source::default(), "from nowhere the app knows");
                assert_eq!(got, extra);
            }
            _ => panic!("no clipboard picture"),
        }
        assert_eq!(deliver(Clip::Text("note".into()), extra.clone(), &link.shared).1, "{\"what\":\"text\"}");
        assert!(matches!(next_event(&link), Some(Event::Text { text, page, .. }) if text == "note" && page.is_empty()));
        assert_eq!(deliver(Clip::Text(crate::app::CLIP_MARKER.into()), extra.clone(), &link.shared).1, "{\"what\":\"objects\"}");
        assert_eq!(deliver(Clip::Nothing, extra, &link.shared).1, "{\"what\":\"none\"}");
        assert!(link.try_event().is_none(), "nothing more for the app");
        drop(link);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A locked slide, or one that isn't there any more, is said so at
    /// once, for every kind of send, and nothing reaches the app.
    #[test]
    fn a_locked_slide_is_told_to_the_browser() {
        let dir = std::env::temp_dir().join(format!("osn-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut tokens = Tokens::load_from(dir.join("browser-link.ron"));
        let token = tokens.add("Test", "");
        let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        let link = Link::start(port, egui::Context::default(), dir.join("incoming"), tokens);
        let ask = |method: &str, path: &str, extra: &str, body: &[u8]| -> String {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-OSN: 1\r\nX-OSN-Token: {token}\r\n{extra}Content-Length: {}\r\n\r\n", body.len());
            s.write_all(head.as_bytes()).unwrap();
            s.write_all(body).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        // Before the app has drawn, nothing is known: not turned away.
        assert!(ask("GET", "/v1/target", "", b"").contains("200 OK"));

        let slides = [("", false), ("hands \"1\"", true), ("poses", false)];
        link.set_slides(0, &[0, 2], slides.iter().copied());
        let list = ask("GET", "/v1/slides", "", b"");
        assert!(list.contains("{\"active\":0,\"slides\":[{\"index\":0,\"name\":\"\",\"locked\":false},{\"index\":2,\"name\":\"poses\",\"locked\":false}],\"all\":["), "{list}");
        assert!(list.contains("{\"index\":1,\"name\":\"hands \\\"1\\\"\",\"locked\":true}"), "{list}");

        let to = |i: usize, name: &str| format!("X-OSN-Slide: {i}\r\nX-OSN-Slide-Name: {name}\r\n");
        let ok = ask("GET", "/v1/target", &to(2, "poses"), b"");
        assert!(ok.contains("200 OK") && ok.contains("\"index\":2"), "{ok}");
        // Moved since: found by its name.
        assert!(ask("GET", "/v1/target", &to(0, "poses"), b"").contains("\"index\":2"));
        let gone = ask("GET", "/v1/target", &to(1, "feet"), b"");
        assert!(gone.contains("404") && gone.contains("\"error\":\"slide 2 · feet isn't there any more\",\"gone\":true"), "{gone}");

        // Every way in, to a locked slide: 423, before its body is read.
        let locked = to(1, "hands%20%221%22");
        let big = vec![7u8; 3 << 20];
        for answer in [
            ask("GET", "/v1/target", &locked, b""),
            ask("POST", "/v1/media", &format!("{locked}Content-Type: image/png\r\nX-OSN-Name: a.png\r\n"), &big),
            ask("POST", "/v1/text", &locked, b"words"),
            ask("POST", "/v1/paste", &locked, b""),
            ask("POST", "/v1/link", &format!("{locked}X-OSN-Link: https%3A%2F%2Fx.com%2Fa%2Fstatus%2F1\r\n"), b""),
        ] {
            assert!(answer.contains("423 Locked") && answer.contains("\"locked\":true"), "{answer}");
            assert!(answer.contains("slide 2 · hands"), "{answer}");
        }
        // The open slide, locked meanwhile.
        link.set_slides(2, &[2], [("", false), ("a", false), ("poses", true)].iter().copied());
        assert!(ask("POST", "/v1/text", "", b"words").contains("slide 3 · poses is locked"));
        assert!(link.try_event().is_none(), "nothing reached the app");
        assert!(ask("POST", "/v1/text", &to(1, "a"), b"words").contains("200 OK"));
        assert!(matches!(next_event(&link), Some(Event::Text { .. })));
        drop(link);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
