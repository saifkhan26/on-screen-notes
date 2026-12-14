//! Where the drawing changes in a video or GIF.
//!
//! Animation holds one drawing for two, three or more frames. `Drawings`
//! says where each one starts, so the playback bar can show how long the
//! one on screen is held and how many frames are left until the next,
//! and the drawing keys can jump from one to the next.
//!
//! Frames are compared as small grey pictures. Two copies of the same
//! drawing are never quite the same after video compression, and a slow
//! camera move shifts every pixel a little, so a difference only counts
//! above `QUIET` grey levels, and only the block that changed most is
//! looked at: a blink in one corner is a new drawing, faint noise
//! everywhere is not. The numbers were set on some 500 animation clips,
//! where held frames come out at almost exactly zero.

use super::ffmpeg::Tools;
use super::video_player::VideoInfo;
use crate::error::{anyhow, Context, Result};
use std::io::Read;
use std::ops::Range;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// Long side of the grey pictures compared.
const SIDE: u32 = 320;
/// Blocks are this many pixels square.
const BLOCK: usize = 8;
/// Grey levels two pixels may differ by and still count as the same.
const QUIET: u8 = 16;
/// Mean difference past `QUIET`, in the block that changed most, from
/// which a frame is a new drawing.
const NEW_DRAWING: f32 = 2.0;
/// A big change leaves a faint one behind (the encoder catching up on
/// the frame after it). Less than this share of the change next to it is
/// that, not a drawing.
const ECHO: f32 = 0.04;

/// Size frames of `native` size are compared at.
pub fn small_size(native: [u32; 2]) -> [u32; 2] {
    let scale = (f64::from(SIDE) / f64::from(native[0].max(native[1]).max(1))).min(1.0);
    native.map(|s| ((f64::from(s) * scale).round() as u32).max(1))
}

/// How much two grey pictures `width` pixels wide differ: the mean
/// difference past `QUIET` in the block that changed most.
fn change(a: &[u8], b: &[u8], width: usize) -> f32 {
    let mut most = 0u32;
    let mut sums = vec![0u32; width.div_ceil(BLOCK)];
    for (band_a, band_b) in a.chunks(width * BLOCK).zip(b.chunks(width * BLOCK)) {
        sums.fill(0);
        for (row_a, row_b) in band_a.chunks(width).zip(band_b.chunks(width)) {
            for (x, (p, q)) in row_a.iter().zip(row_b).enumerate() {
                sums[x / BLOCK] += u32::from(p.abs_diff(*q).saturating_sub(QUIET));
            }
        }
        most = most.max(sums.iter().copied().max().unwrap_or(0));
    }
    most as f32 / (BLOCK * BLOCK) as f32
}

/// Takes a clip's frames one by one, as small grey pictures.
#[derive(Default)]
pub struct Compare {
    last: Vec<u8>,
    /// `changes[i]`: how much frame `i + 1` differs from frame `i`.
    changes: Vec<f32>,
}

impl Compare {
    pub fn push(&mut self, grey: &[u8], width: usize) {
        if !self.last.is_empty() {
            self.changes.push(change(&self.last, grey, width.max(1)));
        }
        self.last.clear();
        self.last.extend_from_slice(grey);
    }

    /// `None` when no frame came.
    pub fn finish(self) -> Option<Drawings> {
        (!self.last.is_empty()).then(|| Drawings::from_changes(&self.changes))
    }
}

/// Where each drawing of a clip starts.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawings {
    /// First frame of each drawing, ascending. The first one is 0.
    starts: Vec<u64>,
    frames: u64,
}

impl Drawings {
    fn from_changes(changes: &[f32]) -> Self {
        let mut starts = vec![0];
        for (i, &c) in changes.iter().enumerate() {
            let before = i.checked_sub(1).map_or(0.0, |j| changes[j]);
            let after = changes.get(i + 1).copied().unwrap_or(0.0);
            if c >= NEW_DRAWING.max(ECHO * before.max(after)) {
                starts.push(i as u64 + 1);
            }
        }
        Self { starts, frames: changes.len() as u64 + 1 }
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Frames in the whole clip.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Which drawing `frame` shows.
    pub fn at(&self, frame: u64) -> usize {
        self.starts.partition_point(|s| *s <= frame).saturating_sub(1)
    }

    /// The frames drawing `k` is held for.
    pub fn held(&self, k: usize) -> Range<u64> {
        let end = self.starts.get(k + 1).copied().unwrap_or(self.frames);
        self.starts.get(k).copied().unwrap_or(end)..end
    }

    /// Frames from `frame` to the next drawing. `None` on the last one.
    pub fn next_in(&self, frame: u64) -> Option<u64> {
        self.starts.get(self.at(frame) + 1).map(|s| s - frame)
    }

    /// Frames to step from `frame` to the start of the drawing `by`
    /// drawings on (negative = back). Past either end it stops at the
    /// first or last drawing, or with `wrap` carries on from the other
    /// end.
    pub fn step(&self, frame: u64, by: i64, wrap: bool) -> i64 {
        let (at, n) = (self.at(frame) as i64, self.len() as i64);
        let to = if wrap { (at + by).rem_euclid(n) } else { (at + by).clamp(0, n - 1) };
        if by > 0 && to == at {
            return 0;
        }
        self.starts[to as usize] as i64 - frame as i64
    }
}

/// A video being read for its drawings, or read already. Shared by every
/// object showing the same file.
#[derive(Default)]
pub struct Scan {
    /// Empty while reading; `None` when the video could not be read.
    found: OnceLock<Option<Arc<Drawings>>>,
    stop: AtomicBool,
}

impl Scan {
    /// Read all of `path` on a background thread. Small grey frames on
    /// two decoder threads: some 30 times faster than playback, without
    /// starving whatever else is playing.
    pub fn start(tools: Tools, path: &Path, info: VideoInfo) -> Arc<Self> {
        let scan = Arc::new(Self::default());
        let (worker, path) = (Arc::clone(&scan), path.to_path_buf());
        let spawned = std::thread::Builder::new().name("osn-video-drawings".into()).spawn(move || {
            let found = read(&tools, &path, &info, &worker.stop).unwrap_or_else(|e| {
                log::warn!("finding the drawings of {} failed: {e:#}", path.display());
                None
            });
            let _ = worker.found.set(found.map(Arc::new));
        });
        if let Err(e) = spawned {
            log::warn!("could not start looking for drawings: {e}");
            let _ = scan.found.set(None);
        }
        scan
    }

    pub fn done(&self) -> bool {
        self.found.get().is_some()
    }

    pub fn drawings(&self) -> Option<&Arc<Drawings>> {
        self.found.get()?.as_ref()
    }

    /// Nobody shows the video any more: stop reading.
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn read(tools: &Tools, path: &Path, info: &VideoInfo, stop: &AtomicBool) -> Result<Option<Drawings>> {
    let [w, h] = small_size(info.size);
    let mut child = tools
        .ffmpeg_cmd()
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-threads", "2", "-i"])
        .arg(path)
        .args(["-map", &format!("0:{}", info.stream), "-an", "-sn", "-dn"])
        // The same `fps` filter as playback, so frame numbers agree.
        .args(["-vf", &format!("fps={}/{},scale={w}:{h}:flags=area,format=gray", info.fps[0], info.fps[1])])
        .args([if tools.has_fps_mode() { "-fps_mode" } else { "-vsync" }, "passthrough"])
        .args(["-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("starting ffmpeg")?;
    super::ffmpeg::kill_with_app(&child);
    let mut out = child.stdout.take().context("ffmpeg stdout")?;
    let mut frame = vec![0u8; w as usize * h as usize];
    let mut compare = Compare::default();
    while out.read_exact(&mut frame).is_ok() {
        if stop.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        compare.push(&frame, w as usize);
    }
    let status = child.wait().context("waiting for ffmpeg")?;
    let found = compare.finish();
    if found.is_none() {
        return Err(anyhow!("no frames ({status})"));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 40;

    /// A 40×24 white picture with a black 4×4 dot at `x`, every pixel
    /// `dim` levels darker.
    fn dot(x: usize, dim: u8) -> Vec<u8> {
        let mut p = vec![255 - dim; W * 24];
        for y in 10..14 {
            p[y * W + x..y * W + x + 4].fill(0);
        }
        p
    }

    fn drawings(frames: &[Vec<u8>]) -> Drawings {
        let mut c = Compare::default();
        for f in frames {
            c.push(f, W);
        }
        c.finish().unwrap()
    }

    #[test]
    fn held_drawings_are_one_whatever_the_noise() {
        // On twos, then a three; every other frame a little darker.
        let d = drawings(&[dot(0, 0), dot(0, 9), dot(8, 0), dot(8, 9), dot(20, 0), dot(20, 9), dot(20, 0), dot(30, 9)]);
        assert_eq!(d.starts, [0, 2, 4, 7]);
        assert_eq!((d.len(), d.held(2), d.held(3)), (4, 4..7, 7..8));
        assert_eq!([d.at(0), d.at(1), d.at(2), d.at(7), d.at(99)], [0, 0, 1, 3, 3]);
        assert_eq!([d.next_in(4), d.next_in(6), d.next_in(7)], [Some(3), Some(1), None]);
    }

    #[test]
    fn a_faint_change_beside_a_big_one_is_its_echo() {
        // 5 next to 200 is the encoder catching up; on its own it is a
        // small drawing.
        assert_eq!(Drawings::from_changes(&[0.0, 200.0, 5.0, 0.0, 5.0, 0.0]).starts, [0, 2, 5]);
        assert_eq!(Drawings::from_changes(&[]), Drawings { starts: vec![0], frames: 1 });
    }

    #[test]
    fn steps_land_on_the_first_frame_of_a_drawing() {
        let d = Drawings { starts: vec![0, 2, 5], frames: 8 };
        assert_eq!(d.step(0, 1, false), 2);
        assert_eq!(d.step(3, 1, false), 2);
        // Back goes to the drawing before, not the start of this one.
        assert_eq!(d.step(3, -1, false), -3);
        assert_eq!(d.step(7, -1, false), -5);
        // At the ends: stay, or carry on from the other end.
        assert_eq!([d.step(6, 1, false), d.step(6, 3, false), d.step(1, -1, false)], [0, 0, -1]);
        assert_eq!([d.step(6, 1, true), d.step(1, -1, true)], [-6, 4]);
        let one = Drawings { starts: vec![0], frames: 4 };
        assert_eq!([one.step(2, 1, true), one.step(2, 1, false)], [0, 0]);
    }

    #[test]
    fn compares_at_a_small_size_and_never_scales_up() {
        assert_eq!(small_size([1920, 1080]), [320, 180]);
        assert_eq!(small_size([1080, 1920]), [180, 320]);
        assert_eq!(small_size([240, 200]), [240, 200]);
        assert_eq!(small_size([4000, 2]), [320, 1]);
    }

    /// Needs ffmpeg: a generated clip on threes, read back.
    #[test]
    #[ignore]
    fn finds_the_holds_of_a_real_video() {
        let tools = super::super::ffmpeg::tools().expect("ffmpeg");
        let dir = std::env::temp_dir().join(format!("osn-drawings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("threes.mp4");
        let ok = tools
            .ffmpeg_cmd()
            .args(["-y", "-v", "error", "-f", "lavfi", "-i", "color=c=white:s=640x360:r=24:d=1.5", "-vf"])
            .arg("geq=lum='if(between(X,40+40*floor(N/3),70+40*floor(N/3))*between(Y,100,200),16,235)':cb=128:cr=128")
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(ok.success());
        let info = super::super::video_player::probe(&tools, &clip).unwrap();
        let scan = Scan::start(tools, &clip, info);
        for _ in 0..200 {
            if scan.done() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let d = scan.drawings().expect("read").clone();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(d.frames, 36);
        assert_eq!(d.starts, (0..12).map(|k| k * 3).collect::<Vec<u64>>());
    }

    /// Reads the video `OSN_TEST_VIDEO` and prints how long each drawing
    /// is held, to check against the eye.
    #[test]
    #[ignore]
    fn print_the_holds_of_a_video() {
        let Some(path) = std::env::var_os("OSN_TEST_VIDEO") else { return };
        let tools = super::super::ffmpeg::tools().expect("ffmpeg");
        let info = super::super::video_player::probe(&tools, Path::new(&path)).unwrap();
        let d = read(&tools, Path::new(&path), &info, &AtomicBool::new(false)).unwrap().unwrap();
        let held: Vec<u64> = (0..d.len()).map(|k| d.held(k).end - d.held(k).start).collect();
        println!("{} frames, {} drawings, held for {held:?}", d.frames, d.len());
    }
}
