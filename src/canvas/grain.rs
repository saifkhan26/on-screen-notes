//! Paper grain: a light texture on a drawing pad's paper (`canvas::pad`),
//! under the ink. Each pad has its own (`Shape::Raster::grain`, switched
//! and sized from the paper bar; `None` is none). It is only drawn: none
//! of it goes into the pad's pixels.
//!
//! Its size is in the pad's own pixels (`pad::unit_per_px`: the full
//! picture's, not the small preview a stored one keeps inline), as a
//! paint program's paper texture is, so it is as fine for its size on a
//! small pad as on a big one with as many pixels, and scales with the
//! pad.
//!
//! A grain has a texture (`Texture`): drawing paper's fine bumps, or the
//! plain weave of linen paper. Each is drawn from square tiles that
//! repeat without a seam, made in code (no file to ship), of fine
//! features only: with no large ones there is little for the eye to catch
//! repeating. Each texture is drawn twice (`Texture::layers`), the second
//! time a golden ratio bigger and shifted, so the two never line up again
//! on any pad. Further away smaller copies of a tile are used, each the
//! one above averaged down 2 × 2, as a GPU's mipmaps would be (egui's
//! wgpu backend makes none). Each texel is a shade from −1 (a dip,
//! darker) to 1 (a ridge, lighter), stored premultiplied as black or
//! white at that much alpha, so one texture drawn over the paper both
//! darkens and lightens it.

use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_1_SQRT_2, PI};
use std::sync::OnceLock;

/// A pad's grain: what it looks like, how big and how strong.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grain {
    /// The pad's pixels per texel of the tile's finest layer, before the
    /// texture's own layer sizes. In `SCALES`.
    pub scale: f32,
    /// How strongly it shows, 0..=1.
    pub strength: f32,
    /// What it looks like. Paper, the only one there was at first, is
    /// not written, so a pad with it saves as it did then.
    #[serde(skip_serializing_if = "Texture::is_paper")]
    pub texture: Texture,
}

/// What a grain looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Texture {
    /// Fine bumps, as on drawing paper.
    #[default]
    Paper,
    /// A fine plain weave, flecked, as on linen paper.
    Linen,
}

impl Texture {
    /// Every texture with its name, as the paper bar offers them.
    pub const ALL: [(Texture, &'static str); 2] = [(Texture::Paper, "Paper"), (Texture::Linen, "Linen")];

    fn is_paper(&self) -> bool {
        *self == Texture::Paper
    }

    /// How it is drawn.
    pub fn layers(self) -> &'static [Layer] {
        match self {
            Texture::Paper => &PAPER_LAYERS,
            Texture::Linen => &LINEN_LAYERS,
        }
    }
}

impl Grain {
    pub const DEFAULT: Self = Self { scale: 0.5, strength: 0.5, texture: Texture::Paper };

    /// Whether there is any grain to draw.
    pub fn shows(&self) -> bool {
        self.strength > 0.0 && self.scale > 0.0 && self.scale.is_finite()
    }
}

impl Default for Grain {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The sizes the paper bar offers, finest first.
pub const SCALES: std::ops::RangeInclusive<f32> = 0.25..=4.0;

/// Texels across a tile.
pub const TILE: usize = 512;

/// A tile and its smaller copies: 512, 256, 128, 64 and 32 across.
pub const LEVELS: usize = 5;

/// Alpha of a texel at shade ±1 and strength 1, all layers together.
pub const MAX_ALPHA: f32 = 0.45;

/// The tiles grain is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tile {
    /// Drawing paper's bumps.
    Paper,
    /// Linen's weave.
    Linen,
    /// A soft mottle, drawn over the weave to hide where it repeats.
    Mottle,
}

impl Tile {
    #[cfg(test)]
    pub const ALL: [Tile; 3] = [Tile::Paper, Tile::Linen, Tile::Mottle];

    /// Where it is in `ALL`.
    pub fn index(self) -> usize {
        self as usize
    }
}

/// One drawing of a tile over the paper.
pub struct Layer {
    /// The tile drawn.
    pub tile: Tile,
    /// Its texels' size, times the grain's `scale`.
    pub size: f32,
    /// Where the tile starts, in tiles.
    pub offset: [f32; 2],
    /// Its share of the grain's strength. A texture's weights' squares
    /// add up to 1, so all its layers are as strong as one.
    pub weight: f32,
}

/// The paper tile, then the same a golden ratio bigger: the two together
/// repeat nowhere near a pad's size.
const PAPER_LAYERS: [Layer; 2] = [
    Layer { tile: Tile::Paper, size: 1.0, offset: [0.0, 0.0], weight: FRAC_1_SQRT_2 },
    Layer { tile: Tile::Paper, size: 1.618_034, offset: [0.382, 0.709], weight: FRAC_1_SQRT_2 },
];

/// The weave, its texels half as big again as paper's (at the size
/// paper's grain starts at, a thread about 6 pixels across at 100 %),
/// then a light mottle a golden ratio bigger again: a second weave would
/// cross the first into a plaid, the mottle only breaks up where the
/// weave's tile repeats.
const LINEN_LAYERS: [Layer; 2] = [
    Layer { tile: Tile::Linen, size: 1.5, offset: [0.0, 0.0], weight: 0.975_500 },
    Layer { tile: Tile::Mottle, size: 1.5 * 1.618_034, offset: [0.382, 0.709], weight: 0.22 },
];

/// A level is used while its texels are at least this many pixels
/// across; smaller than that the next one down is.
const MIN_TEXEL_PX: f32 = 0.75;

/// Past the last level the grain fades out, gone at texels this small.
const GONE_TEXEL_PX: f32 = 0.3;

/// How one layer of grain `g` is drawn where a slide unit is `px_per_unit`
/// pixels (on screen, or in an image).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    /// The tile to draw.
    pub tile: Tile,
    /// The level of the tile to draw with.
    pub level: usize,
    /// Slide units per texel of the full-size tile.
    pub texel: f32,
    /// Where the tile starts, in its texels.
    pub offset: [f32; 2],
    /// Alpha at shade ±1, before the paper's own opacity.
    pub alpha: f32,
}

impl Plan {
    /// Slide units across one tile.
    pub fn tile_units(&self) -> f32 {
        self.texel * TILE as f32
    }

    /// Slide units per texel of the level drawn with.
    pub fn level_texel(&self) -> f32 {
        self.texel * (1u32 << self.level) as f32
    }
}

/// How to draw each layer of `g` on a pad whose pixels are `unit` slide
/// units (`pad::unit_per_px`), seen at `px_per_unit` pixels per slide
/// unit; layers too small to show are left out.
pub fn plan(g: &Grain, unit: f32, px_per_unit: f32) -> Vec<Plan> {
    if !g.shows() || !(unit > 0.0 && unit.is_finite()) {
        return Vec::new();
    }
    g.texture
        .layers()
        .iter()
        .filter_map(|l| {
            let texel = g.scale * l.size * unit;
            let (level, fade) = pick(texel * px_per_unit)?;
            let alpha = (g.strength.min(1.0) * MAX_ALPHA * l.weight * fade).clamp(0.0, 1.0);
            let offset = [l.offset[0] * TILE as f32, l.offset[1] * TILE as f32];
            (alpha > 0.0).then_some(Plan { tile: l.tile, level, texel, offset, alpha })
        })
        .collect()
}

/// The grain's lightening (above 0) or darkening (below) at `at`, slide
/// units from the paper's top-left corner: every layer of `plans`
/// sampled as a GPU would and added up.
pub fn shade_at(plans: &[Plan], at: [f32; 2]) -> f32 {
    plans
        .iter()
        .map(|p| {
            let k = (1u32 << p.level) as f32;
            let u = (at[0] / p.texel + p.offset[0]) / k;
            let v = (at[1] / p.texel + p.offset[1]) / k;
            levels(p.tile)[p.level].sample(u, v) * p.alpha
        })
        .sum()
}

/// One level of the tile.
pub struct Level {
    /// Texels across (and down).
    pub size: usize,
    /// Premultiplied RGBA: black or white at the shade's alpha.
    pub rgba: Vec<u8>,
}

impl Level {
    /// The shade (−1..=1) at texel `(x, y)`, wrapping round the tile.
    fn shade(&self, x: i64, y: i64) -> f32 {
        let n = self.size as i64;
        let i = (y.rem_euclid(n) * n + x.rem_euclid(n)) as usize * 4;
        let a = self.rgba[i + 3] as f32 / 255.0;
        if self.rgba[i] > 0 { a } else { -a }
    }

    /// Every texel's shade as one byte, row by row: −1..=1 to 0..=255, 0
    /// at 127.5. How a drawing pad's stroke grain reads the tile
    /// (`pad_gpu`).
    pub fn shade_bytes(&self) -> Vec<u8> {
        let n = self.size as i64;
        (0..n * n).map(|i| (127.5 + 127.5 * self.shade(i % n, i / n)).round().clamp(0.0, 255.0) as u8).collect()
    }

    /// The shade at `(u, v)` texels (texel centres at +0.5), blended
    /// between the four nearest as a GPU samples it.
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        let (x, y) = (u - 0.5, v - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let top = self.shade(x0, y0) * (1.0 - fx) + self.shade(x0 + 1, y0) * fx;
        let bottom = self.shade(x0, y0 + 1) * (1.0 - fx) + self.shade(x0 + 1, y0 + 1) * fx;
        top * (1.0 - fy) + bottom * fy
    }
}

/// A tile's levels, largest first. Made the first time they are asked
/// for (a few tens of milliseconds).
pub fn levels(tile: Tile) -> &'static [Level] {
    static MADE: [OnceLock<Vec<Level>>; 3] = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    MADE[tile.index()].get_or_init(|| {
        make_levels(match tile {
            Tile::Paper => paper_shades(),
            Tile::Linen => linen_shades(),
            Tile::Mottle => mottle_shades(),
        })
    })
}

/// Which level to draw with, and how much of the grain shows (1, or less
/// once even the last level's texels are too small to see), when the
/// largest level's texels are `texel_px` pixels across. `None` when none
/// of it would show.
pub fn pick(texel_px: f32) -> Option<(usize, f32)> {
    if !(texel_px > 0.0) {
        return None;
    }
    let mut k = 0;
    let mut px = texel_px;
    while px < MIN_TEXEL_PX && k + 1 < LEVELS {
        px *= 2.0;
        k += 1;
    }
    let fade = ((px - GONE_TEXEL_PX) / (MIN_TEXEL_PX - GONE_TEXEL_PX)).clamp(0.0, 1.0);
    (fade > 0.0).then_some((k, fade))
}

/// A seeded hash of a lattice point, 0..=1.
fn hash(x: u32, y: u32, seed: u32) -> f32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    h as f32 / u32::MAX as f32
}

/// Smooth value noise at texel `(x, y)` with lattice points every
/// `period` texels, wrapping round the tile (`period` divides `TILE`).
fn value_noise(x: usize, y: usize, period: usize, seed: u32) -> f32 {
    let cells = (TILE / period) as u32;
    let (fx, fy) = (x as f32 / period as f32, y as f32 / period as f32);
    let (x0, y0) = (fx.floor(), fy.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (ease(fx - x0), ease(fy - y0));
    let (x0, y0) = (x0 as u32 % cells, y0 as u32 % cells);
    let (x1, y1) = ((x0 + 1) % cells, (y0 + 1) % cells);
    let top = hash(x0, y0, seed) * (1.0 - u) + hash(x1, y0, seed) * u;
    let bottom = hash(x0, y1, seed) * (1.0 - u) + hash(x1, y1, seed) * u;
    top * (1.0 - v) + bottom * v
}

/// The paper tile's shades: a height field of small bumps, its tops
/// lighter and its hollows darker (curvature, the same every way round),
/// a touch of light from the top left so it reads as a surface, not as
/// dirt (more would streak it along the diagonal), and a little of the
/// height itself for the paper's uneven tone.
fn paper_shades() -> Vec<f32> {
    // (period in texels, weight). Periods divide TILE, so every octave
    // wraps. Nothing bigger than 16: a large blot would show the eye
    // where the tile repeats.
    const OCTAVES: [(usize, f32); 5] = [(1, 0.18), (2, 0.30), (4, 0.26), (8, 0.16), (16, 0.10)];
    let n = TILE;
    let mut height = vec![0.0f32; n * n];
    for (o, &(period, w)) in OCTAVES.iter().enumerate() {
        for y in 0..n {
            for x in 0..n {
                let v = if period == 1 { hash(x as u32, y as u32, 99) } else { value_noise(x, y, period, o as u32 + 1) };
                height[y * n + x] += (v - 0.5) * w;
            }
        }
    }
    let h = |x: usize, y: usize| height[(y % n) * n + (x % n)];
    let mut shade = vec![0.0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            // Slope towards the light (top left), wrapping at the edges.
            let (xl, xr, yu, yd) = ((x + n - 1) % n, (x + 1) % n, (y + n - 1) % n, (y + 1) % n);
            let lit = (h(xl, y) - h(xr, y)) + (h(x, yu) - h(x, yd));
            // Above the mean of its neighbours two texels out: the top of
            // a bump, not of a single texel.
            let (xl, xr, yu, yd) = ((x + n - 2) % n, (x + 2) % n, (y + n - 2) % n, (y + 2) % n);
            let top = 4.0 * h(x, y) - h(xl, y) - h(xr, y) - h(x, yu) - h(x, yd);
            shade[y * n + x] = lit * 1.6 + top * 0.3 + h(x, y) * 0.6;
        }
    }
    spread(&shade)
}

/// Texels from one linen thread to the next. Divides `TILE` an even
/// number of times, so the weave's checkerboard wraps.
const WEAVE: usize = 8;

/// The linen tile's shades: a plain weave, threads `WEAVE` texels apart,
/// each crossing showing the down (warp) or the across (weft) thread on
/// top, in a checkerboard. A thread on top is short streaks of fibre
/// along it, round across it and dipping where it goes under, and each
/// crossing has its own tone, which hides the grid's lines. Lights are
/// lifted, a fibre catching the light, so on pale paper it flecks
/// lighter as well as darker. No mottle: the mottle layer over it has
/// that, and here it would repeat with the tile.
fn linen_shades() -> Vec<f32> {
    let n = TILE;
    let fibre: Vec<f32> = (0..n * n).map(|i| hash((i % n) as u32, (i / n) as u32, 7) - 0.5).collect();
    let f = |x: usize, y: usize| fibre[(y % n) * n + (x % n)];
    // Each crossing's tone, less its four neighbours' mean: as much
    // between crossings, none drifting over many (a patch that would
    // show where the tile repeats).
    let cells = n / WEAVE;
    let raw = |i: usize, j: usize| hash((i % cells) as u32, (j % cells) as u32, 21);
    let crossing = |i: usize, j: usize| {
        let (l, r, u, d) = (i + cells - 1, i + 1, j + cells - 1, j + 1);
        raw(i, j) - (raw(l, j) + raw(r, j) + raw(i, u) + raw(i, d)) * 0.25
    };
    let (mut streak, mut thread, mut tone) = (vec![0.0f32; n * n], vec![0.0f32; n * n], vec![0.0f32; n * n]);
    for y in 0..n {
        for x in 0..n {
            let k = y * n + x;
            let (i, j) = (x / WEAVE, y / WEAVE);
            let warp = (i + j) % 2 == 0;
            let u = ((x % WEAVE) as f32 + 0.5) / WEAVE as f32;
            let v = ((y % WEAVE) as f32 + 0.5) / WEAVE as f32;
            let (across, along) = if warp { (u, v) } else { (v, u) };
            // Five texels of fibre along the thread on top.
            streak[k] = (0..5).map(|d| if warp { f(x, y + n + d - 2) } else { f(x + n + d - 2, y) }).sum();
            thread[k] = (PI * across).sin() * (1.0 - 0.5 * (PI * along).cos().powi(4));
            tone[k] = crossing(i, j);
        }
    }
    let (streak, thread, tone) = (standard(&streak), standard(&thread), standard(&tone));
    let mixed: Vec<f32> = (0..n * n).map(|k| streak[k] + thread[k] * 0.4 + tone[k] * 0.3).collect();
    let lifted: Vec<f32> = standard(&mixed).into_iter().map(|s| if s > 0.0 { s * 2.0 } else { s }).collect();
    spread(&lifted)
}

/// The mottle tile's shades: soft value noise, nothing bigger than 16
/// texels, no light on it (drawn big, a light would streak it).
fn mottle_shades() -> Vec<f32> {
    const OCTAVES: [(usize, f32); 4] = [(2, 0.2), (4, 0.35), (8, 0.35), (16, 0.3)];
    let n = TILE;
    let mut m = vec![0.0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            m[y * n + x] = OCTAVES.iter().map(|&(p, w)| (value_noise(x, y, p, 40 + p as u32) - 0.5) * w).sum();
        }
    }
    spread(&m)
}

/// `v` spread to −1..=1: a shade 2.5 standard deviations out is full.
fn spread(v: &[f32]) -> Vec<f32> {
    standard(v).into_iter().map(|s| (s / 2.5).clamp(-1.0, 1.0)).collect()
}

/// `v` moved and scaled to a mean of 0 and a standard deviation of 1.
fn standard(v: &[f32]) -> Vec<f32> {
    let mean = v.iter().sum::<f32>() / v.len() as f32;
    let sd = (v.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt().max(1e-6);
    v.iter().map(|s| (s - mean) / sd).collect()
}

/// A tile's levels from its full-size `shades`.
fn make_levels(mut shades: Vec<f32>) -> Vec<Level> {
    let mut size = TILE;
    let mut out = Vec::with_capacity(LEVELS);
    for k in 0..LEVELS {
        out.push(Level { size, rgba: to_rgba(&shades) });
        if k + 1 < LEVELS {
            let half = size / 2;
            let mut next = vec![0.0f32; half * half];
            for y in 0..half {
                for x in 0..half {
                    let at = |dx: usize, dy: usize| shades[(2 * y + dy) * size + 2 * x + dx];
                    next[y * half + x] = (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) * 0.25;
                }
            }
            shades = next;
            size = half;
        }
    }
    out
}

/// Shades as premultiplied RGBA: white over 0, black under it.
fn to_rgba(shades: &[f32]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(shades.len() * 4);
    for &s in shades {
        let a = (s.abs() * 255.0).round().clamp(0.0, 255.0) as u8;
        let c = if s > 0.0 { a } else { 0 };
        rgba.extend_from_slice(&[c, c, c, a]);
    }
    rgba
}

/// Paper colour `paper` (straight RGB) lightened (`amount` above 0) or
/// darkened (below) by that much, −1..=1.
pub fn shaded(paper: [u8; 3], amount: f32) -> [u8; 3] {
    let a = amount.abs().min(1.0);
    let to = if amount > 0.0 { 255.0 } else { 0.0 };
    paper.map(|c| (c as f32 * (1.0 - a) + to * a).round().clamp(0.0, 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every shade of a tile's full-size level, row by row.
    fn shades(tile: Tile) -> Vec<f32> {
        let l = &levels(tile)[0];
        (0..TILE * TILE).map(|i| l.shade((i % TILE) as i64, (i / TILE) as i64)).collect()
    }

    #[test]
    fn every_tile_repeats_without_a_seam() {
        for tile in Tile::ALL {
            let l = &levels(tile)[0];
            // Across the wrap, neighbours differ no more than they do inside.
            let step = |x0: i64, y0: i64, x1: i64, y1: i64| (l.shade(x0, y0) - l.shade(x1, y1)).abs();
            let n = TILE as i64;
            let (mut seam, mut inside) = (0.0, 0.0);
            for i in 0..n {
                seam += step(n - 1, i, n, i) + step(i, n - 1, i, n);
                inside += step(n / 2 - 1, i, n / 2, i) + step(i, n / 2 - 1, i, n / 2);
            }
            assert!(seam < inside * 1.25, "{tile:?}: seam {seam} vs inside {inside}");
            // Wrapping is real wrapping: texel n is texel 0.
            assert_eq!(l.shade(n, 3), l.shade(0, 3));
        }
    }

    #[test]
    fn shades_are_centred_and_use_the_range() {
        for tile in Tile::ALL {
            let s = shades(tile);
            let mean = s.iter().sum::<f32>() / s.len() as f32;
            assert!(mean.abs() < 0.03, "{tile:?}: mean {mean}");
            assert!(s.iter().any(|&v| v > 0.9) && s.iter().any(|&v| v < -0.9), "{tile:?}");
        }
    }

    #[test]
    fn the_tiles_have_no_large_blots() {
        // Averaged over 32 × 32 texels, the shade is near flat: nothing
        // big enough to show where the tile repeats. (The mottle is the
        // big soft one, drawn only to hide the weave's repeats.)
        for tile in [Tile::Paper, Tile::Linen] {
            let l = &levels(tile)[0];
            let block = 32usize;
            let mut worst = 0.0f32;
            for by in 0..TILE / block {
                for bx in 0..TILE / block {
                    let mut sum = 0.0;
                    for y in 0..block {
                        for x in 0..block {
                            sum += l.shade((bx * block + x) as i64, (by * block + y) as i64);
                        }
                    }
                    worst = worst.max((sum / (block * block) as f32).abs());
                }
            }
            assert!(worst < 0.08, "{tile:?}: a 32-texel block averages {worst}");
        }
    }

    /// How alike shades `(dx, dy)` texels apart are, −1..=1.
    fn alike(s: &[f32], dx: usize, dy: usize) -> f32 {
        let n = TILE;
        let at = |x: usize, y: usize| s[(y % n) * n + (x % n)];
        let (mut sum, mut sq) = (0.0f32, 0.0f32);
        for y in 0..n {
            for x in 0..n {
                sum += at(x, y) * at(x + dx, y + dy);
                sq += at(x, y) * at(x, y);
            }
        }
        sum / sq
    }

    #[test]
    fn linen_is_woven() {
        let s = shades(Tile::Linen);
        // A crossing two threads along is the same thread on top again,
        // so it is more like this one than one and a half threads along
        // is; the paper has no such beat.
        let (same, between) = (alike(&s, 2 * WEAVE, 0), alike(&s, 3 * WEAVE / 2, 0));
        assert!(same > between + 0.05, "two threads along {same}, one and a half {between}");
        let p = shades(Tile::Paper);
        assert!((alike(&p, 2 * WEAVE, 0) - alike(&p, 3 * WEAVE / 2, 0)).abs() < 0.05);
        // Its fibres run along the threads, down and across, more than
        // on the slant.
        let straight = (alike(&s, 0, 2) + alike(&s, 2, 0)) / 2.0;
        let slant = (alike(&s, 2, 2) + alike(&s, 2, TILE - 2)) / 2.0;
        assert!(straight > slant + 0.05, "straight {straight}, slant {slant}");
        // Lights lifted: more of it lighter than darker by a lot.
        let light = s.iter().filter(|&&v| v > 0.5).count();
        let dark = s.iter().filter(|&&v| v < -0.5).count();
        assert!(light > dark, "light {light}, dark {dark}");
    }

    #[test]
    fn each_level_is_half_the_one_above() {
        for tile in Tile::ALL {
            let ls = levels(tile);
            assert_eq!(ls.len(), LEVELS);
            for (k, l) in ls.iter().enumerate() {
                assert_eq!(l.size, TILE >> k);
                assert_eq!(l.rgba.len(), l.size * l.size * 4);
                // Premultiplied: colour never above alpha.
                assert!(l.rgba.chunks_exact(4).all(|p| p[0] <= p[3]));
            }
            // Averaged down: less contrast further away.
            let spread = |l: &Level| l.rgba.chunks_exact(4).map(|p| p[3] as f32).sum::<f32>() / (l.size * l.size) as f32;
            assert!(spread(&ls[2]) < spread(&ls[0]), "{tile:?}");
        }
    }

    #[test]
    fn far_away_picks_smaller_levels_then_fades() {
        assert_eq!(pick(1.0), Some((0, 1.0)));
        assert_eq!(pick(0.5), Some((1, 1.0)));
        assert_eq!(pick(0.2), Some((2, 1.0)));
        // Past the last level: fading, then gone.
        let last = MIN_TEXEL_PX / (1 << (LEVELS - 1)) as f32;
        let (k, fade) = pick(last * 0.8).unwrap();
        assert_eq!(k, LEVELS - 1);
        assert!(fade > 0.0 && fade < 1.0);
        assert_eq!(pick(last * 0.3), None);
        assert_eq!(pick(0.0), None);
        assert_eq!(pick(f32::NAN), None);
    }

    #[test]
    fn the_size_is_in_the_pads_pixels() {
        let g = Grain { scale: 2.0, strength: 1.0, ..Grain::DEFAULT };
        let layers = g.texture.layers();
        let p = plan(&g, 1.0, 1.0);
        assert_eq!(p.len(), layers.len());
        assert_eq!(p[0].texel, 2.0);
        assert_eq!(p[0].level, 0);
        assert!((p[1].texel - 2.0 * layers[1].size).abs() < 1e-6);
        // Zoomed out 8×: a smaller level, same texel size in slide units.
        let far = plan(&g, 1.0, 0.125);
        assert_eq!(far[0].level, 2);
        assert_eq!(far[0].level_texel(), 8.0);
        // A small pad, 8 pixels a slide unit, seen 8× closer: its texels
        // are as many pixels on screen as the big pad's above.
        let small = plan(&g, 0.125, 8.0);
        assert_eq!(small[0].texel, 0.25);
        assert_eq!((small[0].level, small[0].texel * 8.0), (0, 2.0));
        // Strength 0, too far to see, or a pad of no pixels: nothing drawn.
        assert!(plan(&Grain { strength: 0.0, ..g }, 1.0, 1.0).is_empty());
        assert!(plan(&g, 1.0, 1e-4).is_empty());
        assert!(plan(&g, 0.0, 1.0).is_empty());
        assert!(plan(&g, f32::INFINITY, 1.0).is_empty());
    }

    #[test]
    fn each_texture_draws_its_own_tiles() {
        let tiles = |texture| plan(&Grain { scale: 1.0, strength: 1.0, texture }, 1.0, 1.0).iter().map(|p| p.tile).collect::<Vec<_>>();
        assert_eq!(tiles(Texture::Paper), [Tile::Paper, Tile::Paper]);
        assert_eq!(tiles(Texture::Linen), [Tile::Linen, Tile::Mottle]);
    }

    #[test]
    fn layers_add_up_to_the_strength() {
        for (texture, _) in Texture::ALL {
            let g = Grain { scale: 1.0, strength: 1.0, texture };
            let total: f32 = plan(&g, 1.0, 1.0).iter().map(|p| p.alpha * p.alpha).sum::<f32>().sqrt();
            assert!((total - MAX_ALPHA).abs() < 1e-3, "{texture:?}: {total}");
        }
    }

    #[test]
    fn shading_lightens_and_darkens_the_paper() {
        assert_eq!(shaded([200, 100, 0], 0.0), [200, 100, 0]);
        assert_eq!(shaded([200, 100, 0], 0.5), [228, 178, 128]);
        assert_eq!(shaded([200, 100, 0], -0.5), [100, 50, 0]);
    }

    #[test]
    fn grain_reads_with_fields_left_out_or_unknown() {
        let g: Grain = ron::from_str("()").unwrap();
        assert_eq!(g, Grain::DEFAULT);
        // The switch the app kept here for a short while is ignored.
        let g: Grain = ron::from_str("(on:true,scale:2.0)").unwrap();
        assert_eq!(g, Grain { scale: 2.0, ..Grain::DEFAULT });
    }

    #[test]
    fn paper_grain_saves_as_it_did_before_textures() {
        let text = ron::to_string(&Grain::DEFAULT).unwrap();
        assert_eq!(text, "(scale:0.5,strength:0.5)");
        let linen = Grain { texture: Texture::Linen, ..Grain::DEFAULT };
        let text = ron::to_string(&linen).unwrap();
        assert!(text.contains("texture:Linen"), "{text}");
        assert_eq!(ron::from_str::<Grain>(&text).unwrap(), linen);
    }

    /// The grain at a few sizes over a big sheet, as PNGs to look at for
    /// repeats: `OSN_SNAP_DIR=… cargo test snapshot_grain -- --ignored`.
    #[test]
    #[ignore]
    fn snapshot_grain() {
        let Ok(dir) = std::env::var("OSN_SNAP_DIR") else { return };
        let paper = [246u8, 238, 220];
        let (w, h) = (1200u32, 900u32);
        // (scale, slide units per image pixel): fine grain seen zoomed out
        // is where a repeat would show most.
        let views: [(f32, f32); 5] = [(0.5, 1.0), (0.5, 2.0), (1.0, 1.0), (2.0, 1.0), (0.5, 0.25)];
        for (texture, name) in Texture::ALL {
            for &(scale, units) in &views {
                let mut img = image::RgbaImage::new(w, h);
                let plans = plan(&Grain { scale, strength: 0.5, texture }, 1.0, 1.0 / units);
                for y in 0..h {
                    for x in 0..w {
                        let at = [(x as f32 + 0.5) * units, (y as f32 + 0.5) * units];
                        let c = shaded(paper, shade_at(&plans, at));
                        img.put_pixel(x, y, image::Rgba([c[0], c[1], c[2], 255]));
                    }
                }
                let file = format!("grain-{name}-size{scale}-zoom{}.png", 1.0 / units);
                img.save(std::path::Path::new(&dir).join(file)).unwrap();
            }
        }
    }
}
