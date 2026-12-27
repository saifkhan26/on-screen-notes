//! A drawing pad's pixels on the GPU while it is drawn on (`canvas::pad`).
//!
//! Three textures the picture's size:
//!   * the pad as it was before the stroke in hand;
//!   * the stroke: the pen's, the marker's and the eraser's stamps
//!     max-blended in, so a stroke never darkens where it crosses itself,
//!     however many stamps overlap; the pencil's and the airbrush's piled
//!     up, each over the last, so they build up as graphite and spray do.
//!     Half floats, so their light layers add up without banding;
//!   * what shows: the pad with the stroke on it, rebuilt only where new
//!     stamps fell. egui draws it in the picture's place
//!     (`OverlayCache::set_pad`), so pan, zoom, turn, mirror and the slide
//!     window all work as for any picture.
//!
//! A stroke can have paper grain in it (`pad::StrokeGrain`): the stamp
//! shader reads the grain tiles (one byte a texel, mipmapped, made once)
//! and pushes the stamp's edge in, and takes ink away, where the paper
//! dips. Fragments that lay nothing are discarded rather than blended:
//! the pass is bound by blending into the stroke buffer, so the pen's,
//! marker's and eraser's strokes cost about a third less than they did
//! before grain, with it or without (measured on an RTX 2060).
//!
//! At pen-up the stroke's rectangle of the pad is copied aside for undo
//! and what shows becomes the pad. Each frame's stamps are one draw call;
//! nothing comes back to the CPU until the pad is put away
//! (`start_read`). Blending is in the stored (sRGB) values, as egui
//! blends; egui samples the shown texture through an sRGB view, which
//! gives back exactly those values.

use crate::canvas::grain::{self, Tile};
use crate::canvas::pad::{self, Brush, Stamp, StrokeGrain};
use eframe::{egui_wgpu, wgpu};
use std::sync::{Arc, OnceLock};

/// What the textures hold: premultiplied RGBA, sRGB-encoded values.
const FMT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// How egui reads the shown one.
const SRGB: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// The stroke in hand: the same values, finer.
const STROKE_FMT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// GPU memory the undo steps of one pad may hold.
const UNDO_BUDGET: u64 = 256 << 20;

const STAMP_WGSL: &str = r#"
struct U {
  size: vec2<f32>, hard: f32, soft: f32,
  color: vec4<f32>,
  // Stroke grain (`pad::StrokeGrain`): amount (0 is none), edge share,
  // bite in pixels, tooth.
  grain: vec4<f32>,
  // Each layer: tile coordinates per pixel (x, y), then at pixel 0.
  layer0: vec4<f32>,
  layer1: vec4<f32>,
  // Each layer's weight, then its level.
  mix: vec4<f32>,
  // Contrast, the cap on how far an edge moves in (share of the radius).
  shape: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var tile0: texture_2d<f32>;
@group(0) @binding(2) var tile1: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct VOut {
  @builtin(position) pos: vec4<f32>,
  @location(0) local: vec2<f32>,
  @location(1) flow: f32,
  @location(2) r: f32,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, @location(0) c: vec2<f32>, @location(1) r: f32, @location(2) flow: f32) -> VOut {
  var corners = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0));
  let k = corners[vi];
  let p = c + k * (r + 1.5);
  var o: VOut;
  o.pos = vec4<f32>(p.x / u.size.x * 2.0 - 1.0, 1.0 - p.y / u.size.y * 2.0, 0.0, 1.0);
  o.local = k * (r + 1.5);
  o.flow = flow;
  o.r = r;
  return o;
}

// How deep a dip the paper is at pixel `p`, 0..1 (`StrokeGrain::dip_at`):
// the layers' shades (stored 0..1 for −1..1) weighted, dips only.
fn dip_at(p: vec2<f32>) -> f32 {
  let a = textureSampleLevel(tile0, samp, p * u.layer0.xy + u.layer0.zw, u.mix.z).r;
  let b = textureSampleLevel(tile1, samp, p * u.layer1.xy + u.layer1.zw, u.mix.w).r;
  let shade = (a * 2.0 - 1.0) * u.mix.x + (b * 2.0 - 1.0) * u.mix.y;
  return clamp(-shade * u.shape.x, 0.0, 1.0);
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
  let d = length(i.local);
  let inner = i.r * u.hard;
  let ramp = max(i.r + 0.5 - inner, 1.0);
  // Grain: a dip pushes the edge in (never out) and takes ink inside.
  var bite = 0.0;
  var tooth = 1.0;
  if (u.grain.x > 0.0) {
    let dip = dip_at(i.pos.xy);
    bite = min(u.grain.x * dip * (u.grain.y * ramp + u.grain.z), u.shape.y * i.r);
    tooth = 1.0 - u.grain.x * u.grain.w * dip;
  }
  var cov = clamp((i.r + 0.5 - d - bite) / ramp, 0.0, 1.0);
  if (u.soft > 0.5) {
    // The airbrush: an S-curve from the middle to the edge, round and
    // very soft, covering as much as the straight fade.
    cov = cov * cov * (3.0 - 2.0 * cov);
  }
  let a = cov * tooth * i.flow * u.color.a;
  // Nothing to lay: leave the pixel alone rather than blend nothing in.
  // The pen's, marker's and eraser's max-blend costs a third less so.
  if (a <= 0.0) {
    discard;
  }
  return vec4<f32>(u.color.rgb * a, a);
}
"#;

const COMPOSE_WGSL: &str = r#"
@group(0) @binding(0) var stroke_tex: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
  let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
  let y = f32(vi & 2u) * 2.0 - 1.0;
  return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
  return textureLoad(stroke_tex, vec2<i32>(p.xy), 0);
}
"#;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    size: [f32; 2],
    hard: f32,
    /// 1 for the airbrush's S-curve edge (`Look::soft`).
    soft: f32,
    color: [f32; 4],
    /// The stroke's grain (`StrokeGrain`): amount (0 for none), edge
    /// share, bite in pixels, tooth.
    grain: [f32; 4],
    /// Each layer's tile coordinates per pixel, then at pixel 0.
    layers: [[f32; 4]; 2],
    /// Each layer's weight, then its level.
    mix: [f32; 4],
    /// Contrast, edge cap.
    shape: [f32; 4],
}

struct Gpu {
    rs: egui_wgpu::RenderState,
    stamp_layout: wgpu::BindGroupLayout,
    compose_layout: wgpu::BindGroupLayout,
    /// Reads the grain tiles: repeating, smooth, at the level asked.
    grain_sampler: wgpu::Sampler,
    /// Stands in for a grain tile in a stroke with no grain.
    no_tile: wgpu::TextureView,
    /// Stamps into the stroke, the strongest winning.
    stamp: wgpu::RenderPipeline,
    /// Stamps into the stroke, each over the last (`Brush::builds_up`).
    stamp_pile: wgpu::RenderPipeline,
    /// The stroke over what shows.
    over: wgpu::RenderPipeline,
    /// What shows, cleared where the stroke covers it.
    clear: wgpu::RenderPipeline,
}

static GPU: OnceLock<Gpu> = OnceLock::new();

/// Build the pipelines once, from the device eframe draws with.
pub fn init(rs: &egui_wgpu::RenderState) {
    if GPU.get().is_some() {
        return;
    }
    let device = &rs.device;
    let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let grain_tile = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let stamp_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pad stamp"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            grain_tile(1),
            grain_tile(2),
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let grain_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("pad grain"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    });
    let no_tile = grain_texture(device, &rs.queue, "pad no grain", &[(1, vec![128])]).create_view(&Default::default());
    let compose_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pad compose"),
        entries: &[tex_entry(0)],
    });
    let stamp_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("pad stamp"),
        source: wgpu::ShaderSource::Wgsl(STAMP_WGSL.into()),
    });
    let compose_mod = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("pad compose"),
        source: wgpu::ShaderSource::Wgsl(COMPOSE_WGSL.into()),
    });
    let blend = |src, dst, op| wgpu::BlendComponent { src_factor: src, dst_factor: dst, operation: op };
    let pipeline = |label: &str, module: &wgpu::ShaderModule, layout: &wgpu::BindGroupLayout, buffers: &[wgpu::VertexBufferLayout], format: wgpu::TextureFormat, b: wgpu::BlendComponent| {
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[layout],
            push_constant_ranges: &[],
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module, entry_point: "vs", compilation_options: Default::default(), buffers },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: "fs",
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState { color: b, alpha: b }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        })
    };
    use wgpu::{BlendFactor as F, BlendOperation as Op};
    let instances = [wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Stamp>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32, 2 => Float32],
    }];
    let over_blend = blend(F::One, F::OneMinusSrcAlpha, Op::Add);
    let stamp = pipeline("pad stamp", &stamp_mod, &stamp_layout, &instances, STROKE_FMT, blend(F::One, F::One, Op::Max));
    let stamp_pile = pipeline("pad stamp pile", &stamp_mod, &stamp_layout, &instances, STROKE_FMT, over_blend);
    let over = pipeline("pad over", &compose_mod, &compose_layout, &[], FMT, over_blend);
    let clear = pipeline("pad clear", &compose_mod, &compose_layout, &[], FMT, blend(F::Zero, F::OneMinusSrcAlpha, Op::Add));

    let _ = GPU.set(Gpu { rs: rs.clone(), stamp_layout, compose_layout, grain_sampler, no_tile, stamp, stamp_pile, over, clear });
}

/// A grain tile on the GPU: one byte a texel (`grain::Level::shade_bytes`),
/// its levels as mipmaps. `levels` are (side, bytes), largest first.
fn grain_texture(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, levels: &[(u32, Vec<u8>)]) -> wgpu::Texture {
    let side = levels[0].0;
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (k, (n, bytes)) in levels.iter().enumerate() {
        queue.write_texture(
            wgpu::ImageCopyTexture { texture: &t, mip_level: k as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytes,
            wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(*n), rows_per_image: Some(*n) },
            wgpu::Extent3d { width: *n, height: *n, depth_or_array_layers: 1 },
        );
    }
    t
}

/// Grain tile `tile` on the GPU, made the first time a stroke takes it.
fn grain_tile(g: &Gpu, tile: Tile) -> &'static wgpu::TextureView {
    static MADE: [OnceLock<(wgpu::Texture, wgpu::TextureView)>; 3] = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
    &MADE[tile.index()]
        .get_or_init(|| {
            let levels: Vec<(u32, Vec<u8>)> = grain::levels(tile).iter().map(|l| (l.size as u32, l.shade_bytes())).collect();
            let t = grain_texture(&g.rs.device, &g.rs.queue, "pad grain", &levels);
            let view = t.create_view(&Default::default());
            (t, view)
        })
        .1
}

/// Make the grain tiles `textures` are drawn with, away from the UI
/// thread, so a stroke's first grain does not wait for them. Each is a
/// few tens of milliseconds, once.
pub fn warm_grain(textures: &[grain::Texture]) {
    let tiles: Vec<Tile> = textures.iter().flat_map(|t| t.layers().iter().map(|l| l.tile)).collect();
    std::thread::spawn(move || {
        for t in tiles {
            grain::levels(t);
        }
    });
}

/// Pads can be drawn on: the GPU is set up.
pub fn available() -> bool {
    GPU.get().is_some()
}

/// Largest picture side this GPU takes.
pub fn max_side() -> u32 {
    GPU.get().map_or(0, |g| g.rs.device.limits().max_texture_dimension_2d.min(pad::MAX_SIDE))
}

/// Let egui forget a shown texture. Call it a frame after the texture was
/// last drawn, never in the frame that drew it.
pub fn free_texture(id: egui::TextureId) {
    if let Some(g) = GPU.get() {
        g.rs.renderer.write().free_texture(&id);
    }
}

fn corner(t: &wgpu::Texture, x: u32, y: u32) -> wgpu::ImageCopyTexture<'_> {
    wgpu::ImageCopyTexture { texture: t, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All }
}

fn extent(r: [u32; 4]) -> wgpu::Extent3d {
    wgpu::Extent3d { width: r[2] - r[0], height: r[3] - r[1], depth_or_array_layers: 1 }
}

fn texture(device: &wgpu::Device, label: &str, w: u32, h: u32, srgb_view: bool) -> wgpu::Texture {
    texture_as(device, label, w, h, FMT, srgb_view)
}

fn texture_as(device: &wgpu::Device, label: &str, w: u32, h: u32, format: wgpu::TextureFormat, srgb_view: bool) -> wgpu::Texture {
    let view_formats: &[wgpu::TextureFormat] = if srgb_view { &[SRGB] } else { &[] };
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats,
    })
}

/// A rectangle of the pad as it was, for undo or redo.
struct Snap {
    rect: [u32; 4],
    tex: wgpu::Texture,
}

impl Snap {
    fn bytes(&self) -> u64 {
        (self.rect[2] - self.rect[0]) as u64 * (self.rect[3] - self.rect[1]) as u64 * 4
    }
}

/// One picture being drawn on.
pub struct Session {
    size: [u32; 2],
    pad: wgpu::Texture,
    display: wgpu::Texture,
    /// The stroke in hand (drawn through `stroke_view`; a lasso's cover
    /// is written into it directly).
    stroke: wgpu::Texture,
    stroke_view: wgpu::TextureView,
    display_view: wgpu::TextureView,
    tex_id: egui::TextureId,
    uniforms: wgpu::Buffer,
    instances: wgpu::Buffer,
    instance_cap: usize,
    /// Stamps with no grain.
    stamp_bg: wgpu::BindGroup,
    /// Stamps with grain, and the two tiles it reads (made again when a
    /// stroke's grain reads others).
    grain_bg: Option<([Tile; 2], wgpu::BindGroup)>,
    /// The stroke in hand has grain: its stamps draw with `grain_bg`.
    grained: bool,
    compose_bg: wgpu::BindGroup,
    pending: Vec<Stamp>,
    /// The end of the stroke in hand as it looks so far (`set_tail`).
    tail: Vec<Stamp>,
    /// `tail` is not what shows yet.
    tail_new: bool,
    /// The stroke in hand without its tail, where the tail is drawn: put
    /// back before more of the stroke is drawn. The texture is kept for
    /// the next one.
    under: Option<wgpu::Texture>,
    under_rect: Option<[u32; 4]>,
    /// What the stroke in hand has touched so far.
    stroke_rect: Option<[u32; 4]>,
    /// The stroke in hand clears to see-through (an eraser on a picture
    /// that has see-through parts).
    clearing: bool,
    /// The stroke in hand's stamps pile up (`Brush::builds_up`).
    pile: bool,
    /// The eraser paints white back: an opaque picture with no paper of
    /// its own. Otherwise it clears (a pad's paper shows through).
    pub erase_white: bool,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    /// Bumped by every stroke, undo and redo: whether the pixels changed.
    pub edits: u64,
}

/// Rows of a picture written to the GPU at a time. A write holds up every
/// other use of the GPU while it copies, the frame being drawn too: a
/// big picture in one go would be felt there.
const WRITE_ROWS: u32 = 128;

/// A picture on the GPU, ready to be drawn on once `show` gives it to
/// egui. Can be made on any thread: textures are made and written, but
/// nothing is submitted (the GPU's queue is the UI thread's, which also
/// presents on it).
pub struct Unshown {
    session: Session,
    /// It has pixels, still to be copied into what shows.
    filled: bool,
}

impl Unshown {
    /// Take `rgba` (straight, `w`×`h`; `None` for a new pad's clear
    /// pixels) for drawing; `has_paper` for a pad (paper behind its
    /// pixels). `None` without a GPU or for a picture too big for it.
    pub fn new(rgba: Option<Vec<u8>>, w: u32, h: u32, has_paper: bool) -> Option<Self> {
        let g = GPU.get()?;
        if w == 0 || h == 0 || w > max_side() || h > max_side() || rgba.as_ref().is_some_and(|p| p.len() != w as usize * h as usize * 4) {
            return None;
        }
        let device = &g.rs.device;
        let erase_white = !has_paper && rgba.as_deref().is_some_and(pad::is_opaque);
        let pad_tex = texture(device, "pad", w, h, false);
        let stroke = texture_as(device, "pad stroke", w, h, STROKE_FMT, false);
        let display = texture(device, "pad shown", w, h, true);
        let filled = rgba.is_some();
        // Clear pixels need no writing: wgpu's textures start clear.
        if let Some(mut rgba) = rgba {
            pad::premultiply(&mut rgba);
            let row = w as usize * 4;
            for (i, rows) in rgba.chunks(row * WRITE_ROWS as usize).enumerate() {
                let y = i as u32 * WRITE_ROWS;
                g.rs.queue.write_texture(
                    corner(&pad_tex, 0, y),
                    rows,
                    wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
                    extent([0, y, w, (y + WRITE_ROWS).min(h)]),
                );
            }
        }
        let stroke_view = stroke.create_view(&Default::default());
        let display_view = display.create_view(&Default::default());
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pad uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let instance_cap = 4096;
        let instances = instance_buffer(device, instance_cap);
        let stamp_bg = stamp_bind_group(g, &uniforms, [&g.no_tile, &g.no_tile]);
        let compose_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pad compose"),
            layout: &g.compose_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&stroke_view) }],
        });
        let session = Session {
            size: [w, h],
            pad: pad_tex,
            display,
            stroke,
            stroke_view,
            display_view,
            tex_id: egui::TextureId::default(),
            uniforms,
            instances,
            instance_cap,
            stamp_bg,
            grain_bg: None,
            grained: false,
            compose_bg,
            pending: Vec::new(),
            tail: Vec::new(),
            tail_new: false,
            under: None,
            under_rect: None,
            stroke_rect: None,
            clearing: false,
            pile: false,
            erase_white,
            undo: Vec::new(),
            redo: Vec::new(),
            edits: 0,
        };
        Some(Self { session, filled })
    }

    /// The picture, given to egui to draw. On the UI thread.
    pub fn show(self) -> Option<Session> {
        let g = GPU.get()?;
        let Self { mut session, filled } = self;
        let device = &g.rs.device;
        if filled {
            let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("pad open") });
            let [w, h] = session.size;
            enc.copy_texture_to_texture(corner(&session.pad, 0, 0), corner(&session.display, 0, 0), extent([0, 0, w, h]));
            g.rs.queue.submit(Some(enc.finish()));
        }
        let srgb = session.display.create_view(&wgpu::TextureViewDescriptor { format: Some(SRGB), ..Default::default() });
        session.tex_id = g.rs.renderer.write().register_native_texture(device, &srgb, wgpu::FilterMode::Linear);
        Some(session)
    }
}

impl Session {
    /// Open `rgba` (straight, `w`×`h`) for drawing, at once (`Unshown`).
    #[cfg(test)]
    pub fn new(rgba: Vec<u8>, w: u32, h: u32, has_paper: bool) -> Option<Self> {
        Unshown::new(Some(rgba), w, h, has_paper)?.show()
    }

    /// The pixels' size.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// What egui draws in the picture's place.
    pub fn texture_id(&self) -> egui::TextureId {
        self.tex_id
    }

    /// A stroke is in hand.
    pub fn drawing(&self) -> bool {
        self.stroke_rect.is_some() || !self.pending.is_empty()
    }

    /// Start a stroke with `brush` in `color` (straight sRGB RGBA), with
    /// paper grain `grain` in it (`None`: none).
    pub fn begin(&mut self, brush: Brush, color: [u8; 4], grain: Option<&StrokeGrain>) {
        let Some(g) = GPU.get() else { return };
        self.end();
        let look = brush.look();
        let rgba = match brush {
            // Paints white back, or clears (only its coverage counts).
            Brush::Eraser => [1.0, 1.0, 1.0, 1.0],
            _ => [color[0] as f32 / 255.0, color[1] as f32 / 255.0, color[2] as f32 / 255.0, color[3] as f32 / 255.0 * brush.alpha()],
        };
        self.clearing = brush == Brush::Eraser && !self.erase_white;
        self.pile = brush.builds_up();
        let mut u = Uniforms {
            size: [self.size[0] as f32, self.size[1] as f32],
            hard: look.hard,
            soft: if look.soft { 1.0 } else { 0.0 },
            color: rgba,
            grain: [0.0; 4],
            layers: [[0.0; 4]; 2],
            mix: [0.0; 4],
            shape: [pad::GRAIN_CONTRAST, pad::GRAIN_CAP, 0.0, 0.0],
        };
        self.grained = false;
        if let Some(sg) = grain.filter(|sg| sg.amount > 0.0) {
            if let Some(first) = sg.layers[0] {
                let second = sg.layers[1];
                let tiles = [first.tile, second.map_or(first.tile, |l| l.tile)];
                if self.grain_bg.as_ref().map(|(t, _)| *t) != Some(tiles) {
                    let bg = stamp_bind_group(g, &self.uniforms, [grain_tile(g, tiles[0]), grain_tile(g, tiles[1])]);
                    self.grain_bg = Some((tiles, bg));
                }
                u.grain = [sg.amount, pad::GRAIN_EDGE, sg.bite_px, pad::GRAIN_TOOTH];
                for (k, l) in sg.layers.iter().enumerate() {
                    if let Some(l) = l {
                        u.layers[k] = [l.scale[0], l.scale[1], l.offset[0], l.offset[1]];
                        u.mix[k] = l.weight;
                        u.mix[2 + k] = l.level as f32;
                    }
                }
                self.grained = true;
            }
        }
        g.rs.queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&u));
    }

    /// Stamps for the stroke in hand; drawn by the next `flush`.
    pub fn push(&mut self, stamps: &[Stamp]) {
        self.pending.extend_from_slice(stamps);
    }

    /// How the stroke in hand ends as it looks so far (`Walk::tail`), in
    /// place of what was given last; drawn by the next `flush`. Where the
    /// stroke is ended it stays.
    pub fn set_tail(&mut self, stamps: Vec<Stamp>) {
        if stamps != self.tail {
            self.tail = stamps;
            self.tail_new = true;
        }
    }

    /// Draw the stamps pushed since the last flush and the tail after
    /// them, and show them.
    pub fn flush(&mut self) {
        let Some(g) = GPU.get() else { return };
        if self.pending.is_empty() && !self.tail_new {
            return;
        }
        self.tail_new = false;
        let was = self.under_rect.take();
        let (more, tail) = (pad::bounds(&self.pending, self.size), pad::bounds(&self.tail, self.size));
        let Some(rect) = [was, more, tail].into_iter().flatten().reduce(|a, b| pad::union(Some(a), b)) else {
            self.pending.clear();
            return;
        };
        let device = &g.rs.device;
        let (n, all) = (self.pending.len() as u32, (self.pending.len() + self.tail.len()) as u32);
        self.pending.extend_from_slice(&self.tail);
        if self.pending.len() > self.instance_cap {
            self.instance_cap = self.pending.len().next_power_of_two();
            self.instances = instance_buffer(device, self.instance_cap);
        }
        g.rs.queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&self.pending));
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("pad stamps") });
        if let (Some(r), Some(under)) = (was, &self.under) {
            enc.copy_texture_to_texture(corner(under, 0, 0), corner(&self.stroke, r[0], r[1]), extent(r));
        }
        if more.is_some() {
            self.draw(g, &mut enc, 0..n);
        }
        if let Some(r) = tail {
            let (w, h) = (r[2] - r[0], r[3] - r[1]);
            let under = match self.under.take().filter(|t| t.width() >= w && t.height() >= h) {
                Some(t) => t,
                None => {
                    let side = |s: u32, max: u32| s.next_power_of_two().max(128).min(max);
                    texture_as(device, "pad stroke under", side(w, self.size[0]), side(h, self.size[1]), STROKE_FMT, false)
                }
            };
            enc.copy_texture_to_texture(corner(&self.stroke, r[0], r[1]), corner(&under, 0, 0), extent(r));
            self.under = Some(under);
            self.under_rect = Some(r);
            self.draw(g, &mut enc, n..all);
        }
        self.show(g, &mut enc, rect);
        g.rs.queue.submit(Some(enc.finish()));
        self.stroke_rect = Some(pad::union(self.stroke_rect, rect));
        self.pending.clear();
    }

    /// Draw `stamps` of the instance buffer onto the stroke in hand.
    fn draw(&self, g: &Gpu, enc: &mut wgpu::CommandEncoder, stamps: std::ops::Range<u32>) {
        let mut pass = render_pass(enc, &self.stroke_view, wgpu::LoadOp::Load);
        pass.set_pipeline(if self.pile { &g.stamp_pile } else { &g.stamp });
        let bg = match &self.grain_bg {
            Some((_, bg)) if self.grained => bg,
            _ => &self.stamp_bg,
        };
        pass.set_bind_group(0, bg, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.draw(0..6, stamps);
    }

    /// What shows in `rect`: the pad with the whole stroke on it.
    fn show(&self, g: &Gpu, enc: &mut wgpu::CommandEncoder, rect: [u32; 4]) {
        enc.copy_texture_to_texture(corner(&self.pad, rect[0], rect[1]), corner(&self.display, rect[0], rect[1]), extent(rect));
        let mut pass = render_pass(enc, &self.display_view, wgpu::LoadOp::Load);
        pass.set_scissor_rect(rect[0], rect[1], rect[2] - rect[0], rect[3] - rect[1]);
        pass.set_pipeline(if self.clearing { &g.clear } else { &g.over });
        pass.set_bind_group(0, &self.compose_bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Rub out the pad as the eraser does, by how much `cover` covers
    /// each pixel of `rect` (one byte a pixel, row by row, 255 = all, as
    /// `pad::cover` gives it): a lasso erase. One undo step. Ends a
    /// stroke in hand first.
    pub fn erase_cover(&mut self, rect: [u32; 4], cover: &[u8]) {
        let Some(g) = GPU.get() else { return };
        self.begin(Brush::Eraser, [0, 0, 0, 255], None);
        let [x0, y0, x1, y1] = rect;
        if x0 >= x1 || y0 >= y1 || x1 > self.size[0] || y1 > self.size[1] || cover.len() != ((x1 - x0) * (y1 - y0)) as usize {
            return;
        }
        // The stroke holds premultiplied white at the cover: as the
        // eraser's stamps leave it.
        let mut texels = Vec::with_capacity(cover.len() * 8);
        for &c in cover {
            let v = half::f16::from_f32(c as f32 / 255.0).to_le_bytes();
            for _ in 0..4 {
                texels.extend_from_slice(&v);
            }
        }
        g.rs.queue.write_texture(
            corner(&self.stroke, x0, y0),
            &texels,
            wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some((x1 - x0) * 8), rows_per_image: Some(y1 - y0) },
            extent(rect),
        );
        let mut enc = g.rs.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("pad lasso") });
        self.show(g, &mut enc, rect);
        g.rs.queue.submit(Some(enc.finish()));
        self.stroke_rect = Some(pad::union(self.stroke_rect, rect));
        self.end();
    }

    /// Finish the stroke in hand, its tail too: it becomes part of the
    /// pad, one undo step.
    pub fn end(&mut self) {
        let tail = std::mem::take(&mut self.tail);
        self.tail_new |= !tail.is_empty();
        self.pending.extend(tail);
        self.flush();
        let Some(g) = GPU.get() else { return };
        let Some(rect) = self.stroke_rect.take() else { return };
        let device = &g.rs.device;
        let snap = Snap { rect, tex: texture(device, "pad undo", rect[2] - rect[0], rect[3] - rect[1], false) };
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("pad commit") });
        enc.copy_texture_to_texture(corner(&self.pad, rect[0], rect[1]), corner(&snap.tex, 0, 0), extent(rect));
        enc.copy_texture_to_texture(corner(&self.display, rect[0], rect[1]), corner(&self.pad, rect[0], rect[1]), extent(rect));
        drop(render_pass(&mut enc, &self.stroke_view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)));
        g.rs.queue.submit(Some(enc.finish()));
        self.undo.push(snap);
        self.redo.clear();
        // Oldest steps go first once they hold too much.
        let mut held: u64 = self.undo.iter().map(Snap::bytes).sum();
        while held > UNDO_BUDGET && self.undo.len() > 1 {
            held -= self.undo.remove(0).bytes();
        }
        self.edits += 1;
    }

    /// Take back the last stroke (or redo). `false` when there is none,
    /// or a stroke is in hand.
    pub fn undo(&mut self, redo: bool) -> bool {
        let Some(g) = GPU.get() else { return false };
        if self.drawing() {
            return false;
        }
        let Some(snap) = (if redo { self.redo.pop() } else { self.undo.pop() }) else { return false };
        let r = snap.rect;
        let device = &g.rs.device;
        let now = Snap { rect: r, tex: texture(device, "pad undo", r[2] - r[0], r[3] - r[1], false) };
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("pad undo") });
        enc.copy_texture_to_texture(corner(&self.pad, r[0], r[1]), corner(&now.tex, 0, 0), extent(r));
        enc.copy_texture_to_texture(corner(&snap.tex, 0, 0), corner(&self.pad, r[0], r[1]), extent(r));
        enc.copy_texture_to_texture(corner(&snap.tex, 0, 0), corner(&self.display, r[0], r[1]), extent(r));
        g.rs.queue.submit(Some(enc.finish()));
        if redo { self.undo.push(now) } else { self.redo.push(now) }
        self.edits += 1;
        true
    }

    /// The pad's pixels, straight RGBA, `size()` big. Waits for the GPU.
    /// Ends a stroke in hand first.
    #[cfg(test)]
    pub fn read_pixels(&mut self) -> Option<Vec<u8>> {
        let back = self.start_read()?;
        back.wait().then(|| back.into_pixels())?
    }

    /// Start bringing the pad's pixels back from the GPU, as they are
    /// now (`Readback`). Ends a stroke in hand first.
    pub fn start_read(&mut self) -> Option<Readback> {
        self.end();
        let g = GPU.get()?;
        let [w, h] = self.size;
        let padded = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let device = &g.rs.device;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pad read back"),
            size: padded as u64 * h as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("pad read back") });
        enc.copy_texture_to_buffer(
            corner(&self.pad, 0, 0),
            wgpu::ImageCopyBuffer {
                buffer: &buffer,
                layout: wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) },
            },
            extent([0, 0, w, h]),
        );
        g.rs.queue.submit(Some(enc.finish()));
        let mapped = Arc::new(OnceLock::new());
        let done = Arc::clone(&mapped);
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = done.set(r.is_ok());
        });
        Some(Readback { buffer, size: self.size, padded, mapped })
    }
}

/// A pad's pixels on their way back from the GPU (`Session::start_read`).
pub struct Readback {
    buffer: wgpu::Buffer,
    size: [u32; 2],
    /// Bytes a row takes in `buffer`: wgpu pads rows to its alignment.
    padded: u32,
    /// Set once the copy is mapped: whether it can be read.
    mapped: Arc<OnceLock<bool>>,
}

impl Readback {
    /// Whether the wait is over, looking without waiting: `into_pixels`
    /// has the pixels, or never will.
    pub fn ready(&self) -> bool {
        if self.mapped.get().is_none() {
            if let Some(g) = GPU.get() {
                let _ = g.rs.device.poll(wgpu::Maintain::Poll);
            }
        }
        self.mapped.get().is_some()
    }

    /// Wait for the pixels; whether they could be read. On the UI thread
    /// only: a frame can't be submitted while another thread waits.
    pub fn wait(&self) -> bool {
        if let Some(g) = GPU.get() {
            // Another thread polling the same device (tests do) can be
            // the one that runs this copy's callback, a moment after our
            // own poll returns: poll again until it has.
            for _ in 0..1000 {
                if self.mapped.get().is_some() {
                    break;
                }
                let _ = g.rs.device.poll(wgpu::Maintain::Wait);
                std::thread::yield_now();
            }
        }
        self.mapped.get().copied().unwrap_or(false)
    }

    /// The pixels, straight RGBA, once `ready` or `wait` said they are
    /// back; `None` before, or if they could not be read. Copies them all,
    /// so best not on the UI thread.
    pub fn into_pixels(self) -> Option<Vec<u8>> {
        if self.mapped.get() != Some(&true) {
            return None;
        }
        let [w, h] = self.size;
        let row = (w * 4) as usize;
        let mut out = Vec::with_capacity(row * h as usize);
        {
            let data = self.buffer.slice(..).get_mapped_range();
            for y in 0..h as usize {
                let start = y * self.padded as usize;
                out.extend_from_slice(&data[start..start + row]);
            }
        }
        self.buffer.unmap();
        pad::unpremultiply(&mut out);
        Some(out)
    }
}

/// What the stamp shader reads: `uniforms`, and the grain tiles `tiles`.
fn stamp_bind_group(g: &Gpu, uniforms: &wgpu::Buffer, tiles: [&wgpu::TextureView; 2]) -> wgpu::BindGroup {
    g.rs.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pad stamp"),
        layout: &g.stamp_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(tiles[0]) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(tiles[1]) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&g.grain_sampler) },
        ],
    })
}

fn instance_buffer(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pad stamps"),
        size: (cap * std::mem::size_of::<Stamp>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn render_pass<'a>(enc: &'a mut wgpu::CommandEncoder, view: &'a wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'a> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The real pipelines on this machine's GPU, without a window. `None`
    /// (the test passes without checking) where there is no GPU.
    pub(crate) fn gpu() -> Option<()> {
        if GPU.get().is_some() {
            return Some(());
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::PRIMARY, ..Default::default() });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None)).ok()?;
        let renderer = egui_wgpu::Renderer::new(&device, wgpu::TextureFormat::Bgra8Unorm, None, 1, false);
        let rs = egui_wgpu::RenderState {
            adapter: std::sync::Arc::new(adapter),
            available_adapters: std::sync::Arc::new([]),
            device: std::sync::Arc::new(device),
            queue: std::sync::Arc::new(queue),
            target_format: wgpu::TextureFormat::Bgra8Unorm,
            renderer: std::sync::Arc::new(egui::mutex::RwLock::new(renderer)),
        };
        init(&rs);
        Some(())
    }

    fn at(px: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * w + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    fn line(walk: &mut pad::Walk, from: [f32; 2], to: [f32; 2], out: &mut Vec<Stamp>) {
        for k in 0..=20 {
            let f = k as f32 / 20.0;
            walk.step([from[0] + (to[0] - from[0]) * f, from[1] + (to[1] - from[1]) * f], 1.0, out);
        }
        walk.finish(out);
    }

    #[test]
    fn strokes_land_never_darken_themselves_and_undo() {
        if gpu().is_none() {
            eprintln!("no GPU here; skipped");
            return;
        }
        let (w, h) = (64u32, 48u32);
        let white = vec![255u8; (w * h * 4) as usize];
        let mut s = Session::new(white.clone(), w, h, false).expect("opens");
        assert!(s.erase_white);
        // A half-transparent pen stroke that crosses itself: an X.
        s.begin(Brush::Pen, [0, 0, 0, 128], None);
        let mut stamps = Vec::new();
        let mut walk = pad::Walk::new(Brush::Pen, 4.0, 1.0);
        line(&mut walk, [8.0, 8.0], [56.0, 40.0], &mut stamps);
        line(&mut walk, [56.0, 40.0], [56.0, 8.0], &mut stamps);
        line(&mut walk, [56.0, 8.0], [8.0, 40.0], &mut stamps);
        s.push(&stamps);
        s.end();
        let px = s.read_pixels().expect("reads back");
        // Ink on the line, paper away from it.
        let on = at(&px, w, 20, 16);
        let crossing = at(&px, w, 32, 24);
        assert!(on[0] < 160 && on[0] > 100, "{on:?}");
        assert_eq!(at(&px, w, 32, 2), [255, 255, 255, 255]);
        // Where the stroke crosses itself it is no darker.
        assert!(crossing[0].abs_diff(on[0]) <= 2, "{crossing:?} vs {on:?}");
        assert_eq!(on[3], 255, "paper stays opaque");

        // The eraser paints paper back.
        s.begin(Brush::Eraser, [0, 0, 0, 255], None);
        let mut stamps = Vec::new();
        let mut walk = pad::Walk::new(Brush::Eraser, 6.0, 1.0);
        line(&mut walk, [14.0, 12.0], [26.0, 20.0], &mut stamps);
        s.push(&stamps);
        s.end();
        let px = s.read_pixels().unwrap();
        assert_eq!(at(&px, w, 20, 16), [255, 255, 255, 255]);

        // Undo takes the eraser back, then the ink; redo brings the ink back.
        assert!(s.undo(false));
        assert_eq!(at(&s.read_pixels().unwrap(), w, 20, 16), on);
        assert!(s.undo(false));
        assert_eq!(s.read_pixels().unwrap(), white);
        assert!(!s.undo(false), "nothing left");
        assert!(s.undo(true));
        assert_eq!(at(&s.read_pixels().unwrap(), w, 20, 16), on);
        assert_eq!(s.edits, 5);
        free_texture(s.texture_id());
    }

    /// The end of a stroke still changes as the pen goes on. Shown at every
    /// step on the way, it leaves nothing behind.
    #[test]
    fn what_shows_of_a_strokes_end_is_replaced_as_the_pen_goes_on() {
        if gpu().is_none() {
            return;
        }
        let (w, h) = (220u32, 160u32);
        let pts: Vec<[f32; 2]> = (0..14).map(|k| k as f32 * 0.9).map(|a| [110.0 + 6.0 * a * a.cos(), 80.0 + 5.0 * a * a.sin()]).collect();
        for brush in [Brush::Pen, Brush::Pencil, Brush::Marker, Brush::Airbrush, Brush::Eraser] {
            let before: Vec<u8> = if brush == Brush::Eraser { [30, 60, 90, 255].repeat((w * h) as usize) } else { vec![0; (w * h * 4) as usize] };
            // Live, a frame a point, the end shown each time.
            let mut live = Session::new(before.clone(), w, h, true).expect("opens");
            live.begin(brush, [20, 20, 30, 255], None);
            let mut walk = pad::Walk::new(brush, 7.0, 1.0);
            for &q in &pts {
                let mut stamps = Vec::new();
                walk.step(q, 0.8, &mut stamps);
                live.push(&stamps);
                live.set_tail(walk.tail());
                live.flush();
            }
            // Ended, it is as it showed.
            live.end();
            // All at once.
            let mut whole = Session::new(before.clone(), w, h, true).expect("opens");
            whole.begin(brush, [20, 20, 30, 255], None);
            let mut walk = pad::Walk::new(brush, 7.0, 1.0);
            let mut stamps = Vec::new();
            for &q in &pts {
                walk.step(q, 0.8, &mut stamps);
            }
            walk.finish(&mut stamps);
            whole.push(&stamps);
            whole.end();
            let (a, b) = (live.read_pixels().unwrap(), whole.read_pixels().unwrap());
            let worst = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(worst <= Some(1), "{brush:?}: {worst:?}");
            assert!(a != before, "{brush:?} drew");
            // One undo step, all of it, and the next stroke has no end of
            // this one in it.
            assert_eq!(live.edits, 1);
            assert!(live.undo(false));
            assert_eq!(live.read_pixels().unwrap(), before, "{brush:?}");
            live.begin(brush, [20, 20, 30, 255], None);
            live.end();
            assert_eq!(live.edits, 2, "nothing drawn, nothing to undo");
            free_texture(live.texture_id());
            free_texture(whole.texture_id());
        }
    }

    /// As a pad is opened: taken up on another thread, in more writes than
    /// one, and what shows is what is drawn on.
    #[test]
    fn a_picture_taken_up_on_another_thread_is_whole() {
        if gpu().is_none() {
            return;
        }
        let (w, h) = (90u32, WRITE_ROWS * 2 + 37);
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i / w % 256) as u8, (i / w / 256) as u8, 255]).collect();
        let sent = px.clone();
        let made = std::thread::spawn(move || Unshown::new(Some(sent), w, h, false)).join().unwrap().expect("fits");
        let mut s = made.show().expect("shows");
        assert!(s.erase_white, "a picture with nothing see-through");
        assert_eq!(s.read_pixels().unwrap(), px);
        // What shows becomes the pad where a stroke ends: the same there.
        s.begin(Brush::Pen, [0, 0, 0, 255], None);
        s.push(&[Stamp { c: [45.0, 200.0], r: 2.0, flow: 1.0 }, Stamp { c: [45.0, 280.0], r: 2.0, flow: 1.0 }]);
        let got = s.read_pixels().unwrap();
        assert_eq!(at(&got, w, 45, 200), [0, 0, 0, 255]);
        assert_eq!(at(&got, w, 45, 240), at(&px, w, 45, 240));
        free_texture(s.texture_id());

        let mut new = Unshown::new(None, w, h, true).unwrap().show().unwrap();
        assert!(!new.erase_white && new.read_pixels().unwrap().iter().all(|&b| b == 0), "a new pad is clear");
        free_texture(new.texture_id());
        assert!(Unshown::new(Some(vec![0; 12]), w, h, true).is_none(), "not its pixels");
    }

    #[test]
    fn reading_back_a_pad_with_padded_rows_gives_its_pixels() {
        if gpu().is_none() {
            return;
        }
        let (w, h) = (70u32, 20u32); // A row that wgpu pads.
        let mut s = Session::new(vec![0u8; (w * h * 4) as usize], w, h, true).expect("opens");
        s.begin(Brush::Pen, [0, 0, 0, 255], None);
        s.push(&[Stamp { c: [10.0, 10.0], r: 4.0, flow: 1.0 }]);
        let got = s.read_pixels().expect("reads");
        assert_eq!(got.len(), (w * h * 4) as usize);
        assert_eq!(at(&got, w, 10, 10)[3], 255);
        assert_eq!(at(&got, w, 50, 10)[3], 0);
        free_texture(s.texture_id());
    }

    #[test]
    fn the_pencil_builds_up_and_darkens_a_little_with_pressure() {
        if gpu().is_none() {
            return;
        }
        let (w, h) = (96u32, 48u32);
        let mut s = Session::new(vec![0u8; (w * h * 4) as usize], w, h, true).expect("opens");
        // One pencil stroke along row `y`, each pass from one x to
        // another, at pressure `p`.
        fn draw(s: &mut Session, y: f32, passes: &[(f32, f32)], p: f32) {
            s.begin(Brush::Pencil, [0, 0, 0, 255], None);
            let mut walk = pad::Walk::new(Brush::Pencil, 4.0, 1.0);
            let mut stamps = Vec::new();
            for &(from, to) in passes {
                for k in 0..=40 {
                    walk.step([from + (to - from) * k as f32 / 40.0, y], p, &mut stamps);
                }
            }
            walk.finish(&mut stamps);
            s.push(&stamps);
            s.end();
        }
        draw(&mut s, 8.5, &[(8.0, 88.0)], 1.0);
        draw(&mut s, 20.5, &[(8.0, 88.0)], 0.1);
        let once = s.read_pixels().unwrap();
        let (firm, light) = (at(&once, w, 48, 8)[3], at(&once, w, 48, 20)[3]);
        // One firm pass lays about `PENCIL_PASS` of the colour; a light
        // one less, but never faint.
        let want = |pass: f32| (pass * 255.0).round() as u8;
        assert!(firm.abs_diff(want(pad::PENCIL_PASS)) <= 15, "{firm}");
        assert!(light.abs_diff(want(Brush::pencil_pass(0.1))) <= 15, "{light}");
        assert!(light < firm && light >= firm / 2, "{firm} vs {light}");
        // Pressure set the width too: the light line is thin.
        assert!(at(&once, w, 48, 11)[3] > 0);
        assert_eq!(at(&once, w, 48, 23)[3], 0);
        // Going over a line darkens it, in another stroke or the same one.
        draw(&mut s, 8.5, &[(8.0, 88.0)], 1.0);
        draw(&mut s, 32.5, &[(8.0, 88.0), (88.0, 8.0)], 1.0);
        let twice = s.read_pixels().unwrap();        assert!(at(&twice, w, 48, 8)[3] > firm + 30, "{} vs {firm}", at(&twice, w, 48, 8)[3]);
        assert!(at(&twice, w, 48, 32)[3] > firm + 30, "{} vs {firm}", at(&twice, w, 48, 32)[3]);
        free_texture(s.texture_id());
    }

    #[test]
    fn the_marker_is_see_through_and_darkens_only_under_a_new_stroke() {
        if gpu().is_none() {
            return;
        }
        let (w, h) = (96u32, 32u32);
        let mut s = Session::new(vec![0u8; (w * h * 4) as usize], w, h, true).expect("opens");
        // One stroke going over itself, back and forth.
        s.begin(Brush::Marker, [0, 0, 0, 255], None);
        let mut walk = pad::Walk::new(Brush::Marker, 4.0, 1.0);
        let mut stamps = Vec::new();
        line(&mut walk, [8.0, 16.0], [88.0, 16.0], &mut stamps);
        line(&mut walk, [88.0, 16.0], [8.0, 16.0], &mut stamps);
        s.push(&stamps);
        s.end();
        let once = at(&s.read_pixels().unwrap(), w, 48, 16)[3];
        let want = (pad::MARKER_ALPHA * 255.0).round() as u8;
        assert!(once.abs_diff(want) <= 3, "{once} vs {want}: one stroke never darkens itself");
        // A second stroke over it does.
        s.begin(Brush::Marker, [0, 0, 0, 255], None);
        let mut walk = pad::Walk::new(Brush::Marker, 4.0, 1.0);
        let mut stamps = Vec::new();
        line(&mut walk, [8.0, 16.0], [88.0, 16.0], &mut stamps);
        s.push(&stamps);
        s.end();
        let twice = at(&s.read_pixels().unwrap(), w, 48, 16)[3];
        assert!(twice > once + 50, "{twice} vs {once}");
        free_texture(s.texture_id());
    }

    #[test]
    fn the_airbrush_is_soft_and_builds_up() {
        if gpu().is_none() {
            return;
        }
        let (w, h) = (128u32, 64u32);
        let mut s = Session::new(vec![0u8; (w * h * 4) as usize], w, h, true).expect("opens");
        let spray = |s: &mut Session| {
            s.begin(Brush::Airbrush, [0, 0, 0, 255], None);
            let mut walk = pad::Walk::new(Brush::Airbrush, 16.0, 1.0);
            let mut stamps = Vec::new();
            line(&mut walk, [20.0, 32.0], [108.0, 32.0], &mut stamps);
            s.push(&stamps);
            s.end();
        };
        spray(&mut s);
        let px = s.read_pixels().unwrap();
        let mid = at(&px, w, 64, 32)[3];
        let want = (pad::AIRBRUSH_PASS * 255.0).round() as u8;
        assert!(mid.abs_diff(want) <= 15, "{mid} vs {want}");
        // Soft: it fades out towards its edge, with no hard rim.
        let (half_out, near_edge) = (at(&px, w, 64, 40)[3], at(&px, w, 64, 44)[3]);
        assert!(half_out < mid && near_edge < half_out && near_edge > 0, "{mid} {half_out} {near_edge}");
        spray(&mut s);
        assert!(at(&s.read_pixels().unwrap(), w, 64, 32)[3] > mid + 30, "a second pass builds it up");
        free_texture(s.texture_id());
    }

    #[test]
    fn a_lasso_rubs_out_what_it_covers_in_one_undo_step() {
        if gpu().is_none() {
            return;
        }
        let (w, h) = (64u32, 48u32);
        let ink = vec![255u8; (w * h * 4) as usize];
        let mut s = Session::new(ink.clone(), w, h, true).expect("opens");
        let (rect, cov) = pad::cover(&[[10.0, 10.0], [40.0, 10.0], [40.0, 30.0], [10.0, 30.0]], [w, h]).unwrap();
        s.erase_cover(rect, &cov);
        let px = s.read_pixels().unwrap();
        assert_eq!(at(&px, w, 20, 20)[3], 0, "inside: rubbed out");
        assert_eq!(at(&px, w, 50, 20), [255; 4], "outside: kept");
        assert_eq!(s.edits, 1);
        assert!(s.undo(false));
        assert_eq!(s.read_pixels().unwrap(), ink);
        free_texture(s.texture_id());
        // On an opaque picture with no paper it paints white back.
        let red: Vec<u8> = (0..w * h).flat_map(|_| [200, 0, 0, 255]).collect();
        let mut s = Session::new(red, w, h, false).expect("opens");
        s.erase_cover(rect, &cov);
        assert_eq!(at(&s.read_pixels().unwrap(), w, 20, 20), [255; 4]);
        free_texture(s.texture_id());
    }

    /// Every brush on paper, as PNGs to look at: a wavy stroke at rising
    /// pressure, then the same stroke crossed by a second one, (for the
    /// airbrush) a spot held still for a second, and the eraser through
    /// a band of the pen. Once with no grain, then with each paper grain
    /// in the strokes as well as under them.
    #[test]
    #[ignore = "writes PNGs to OSN_SNAP_DIR"]
    fn snapshot_brushes() {
        let Some(dir) = crate::ui::snapshot::out_dir() else { return };
        if gpu().is_none() {
            return;
        }
        let (w, h) = (900u32, 560u32);
        let looks = [
            ("brushes.png", None),
            ("brushes-grain-paper.png", Some(grain::Texture::Paper)),
            ("brushes-grain-linen.png", Some(grain::Texture::Linen)),
        ];
        for (file, texture) in looks {
            // A new pad's grain, a pixel a slide unit, as at 100 %.
            let paper_grain = texture.map(|texture| grain::Grain { texture, ..grain::Grain::DEFAULT });
            let sg = paper_grain.and_then(|g| StrokeGrain::on_pixels(&g, [1.0, 1.0], None, 0.7));
            let mut s = Session::new(vec![0u8; (w * h * 4) as usize], w, h, true).expect("opens");
            let brushes = [(Brush::Pen, [20, 20, 30, 255]), (Brush::Pencil, [20, 20, 30, 255]), (Brush::Marker, [230, 60, 40, 255]), (Brush::Airbrush, [40, 90, 220, 255])];
            for (row, (brush, color)) in brushes.into_iter().enumerate() {
                let y0 = 70.0 + row as f32 * 130.0;
                for pass in 0..2 {
                    s.begin(brush, color, sg.as_ref());
                    let mut walk = pad::Walk::new(brush, 14.0, 1.0);
                    let mut stamps = Vec::new();
                    for k in 0..=300 {
                        let t = k as f32 / 300.0;
                        let x = 30.0 + t * 520.0;
                        let y = y0 + if pass == 0 { (t * 9.0).sin() * 22.0 } else { 30.0 - t * 60.0 };
                        walk.step([x, y], if pass == 0 { 0.1 + 0.9 * t } else { 1.0 }, &mut stamps);
                    }
                    walk.finish(&mut stamps);
                    s.push(&stamps);
                    s.end();
                }
                if brush == Brush::Airbrush {
                    s.begin(brush, color, sg.as_ref());
                    let mut walk = pad::Walk::new(brush, 30.0, 1.0);
                    let mut stamps = Vec::new();
                    walk.step([700.0, y0], 1.0, &mut stamps);
                    for _ in 0..61 {
                        walk.hold(1.0 / 60.0, &mut stamps);
                    }
                    walk.step([800.0, y0], 1.0, &mut stamps);
                    walk.finish(&mut stamps);
                    s.push(&stamps);
                    s.end();
                }
                if brush == Brush::Pen {
                    // A wide band of the pen, and the eraser down through it.
                    s.begin(Brush::Pen, color, sg.as_ref());
                    let mut walk = pad::Walk::new(Brush::Pen, 24.0, 1.0);
                    let mut stamps = Vec::new();
                    line(&mut walk, [620.0, y0], [860.0, y0], &mut stamps);
                    s.push(&stamps);
                    s.end();
                    s.begin(Brush::Eraser, color, sg.as_ref());
                    let mut walk = pad::Walk::new(Brush::Eraser, 10.0, 1.0);
                    let mut stamps = Vec::new();
                    line(&mut walk, [700.0, y0 - 40.0], [780.0, y0 + 40.0], &mut stamps);
                    s.push(&stamps);
                    s.end();
                }
            }
            let mut img = image::RgbaImage::from_raw(w, h, s.read_pixels().unwrap()).unwrap();
            pad::on_grained_paper(&mut img, [246, 238, 220, 255], paper_grain, [w as f32, h as f32]);
            img.save(dir.join(file)).unwrap();
            free_texture(s.texture_id());
        }
    }

    /// One straight stroke of `brush` along a 160×64 pad, gone over
    /// `passes` times, with `grain` in it or none: its pixels.
    fn grain_stroke(brush: Brush, passes: usize, grain: Option<&StrokeGrain>) -> Vec<u8> {
        let (w, h) = (160u32, 64u32);
        let mut s = Session::new(vec![0u8; (w * h * 4) as usize], w, h, true).expect("opens");
        for _ in 0..passes {
            s.begin(brush, [0, 0, 0, 255], grain);
            let mut walk = pad::Walk::new(brush, 12.0, 1.0);
            let mut stamps = Vec::new();
            line(&mut walk, [16.0, 32.0], [144.0, 32.0], &mut stamps);
            s.push(&stamps);
            s.end();
        }
        let px = s.read_pixels().unwrap();
        free_texture(s.texture_id());
        px
    }

    #[test]
    fn grain_bites_a_stroke_inward_where_the_paper_dips() {
        if gpu().is_none() {
            return;
        }
        let w = 160u32;
        let g = grain::Grain { scale: 1.0, ..grain::Grain::DEFAULT };
        let sg = StrokeGrain::on_pixels(&g, [1.0, 1.0], None, 1.0).expect("grain");
        let (plain, grained) = (grain_stroke(Brush::Pen, 1, None), grain_stroke(Brush::Pen, 1, Some(&sg)));
        let (mut lost, mut kept, mut bitten, mut thinned) = ((0.0, 0), (0.0, 0), 0, 0);
        for y in 0..64 {
            for x in 0..w {
                let (p, q) = (at(&plain, w, x, y)[3], at(&grained, w, x, y)[3]);
                // Never out past the stroke as it is without grain.
                assert!(q <= p, "({x}, {y}): {q} over {p}");
                if p == 255 && q < 128 {
                    bitten += 1;
                }
                if p == 255 && q < 255 {
                    thinned += 1;
                }
                if p > 0 {
                    let d = sg.dip_at([x as f32 + 0.5, y as f32 + 0.5]);
                    let sum = if q < p { &mut lost } else { &mut kept };
                    sum.0 += d;
                    sum.1 += 1;
                }
            }
        }
        // The edge gives way in places, and inside takes less in the dips.
        assert!(bitten > 20, "{bitten} solid pixels bitten into");
        assert!(thinned > 300, "{thinned} solid pixels thinned");
        // Where ink was lost the paper dips (as the CPU reads it): the
        // GPU reads the grain where the paper is drawn.
        let (lost, kept) = (lost.0 / lost.1.max(1) as f32, kept.0 / kept.1.max(1) as f32);
        assert!(lost > kept + 0.2, "dips {lost} where lost, {kept} where kept");
    }

    #[test]
    fn the_pencil_fills_the_grain_pass_by_pass() {
        if gpu().is_none() {
            return;
        }
        let w = 160u32;
        let g = grain::Grain { scale: 1.0, ..grain::Grain::DEFAULT };
        // The middle of the line, away from its ends and edges.
        let middle = |px: &[u8]| -> Vec<u8> { (30..34).flat_map(|y| (40..120).map(move |x| (x, y))).map(|(x, y)| at(px, w, x, y)[3]).collect() };
        let spread = |v: &[u8]| v.iter().max().unwrap() - v.iter().min().unwrap();
        let plain = middle(&grain_stroke(Brush::Pencil, 1, None));
        assert!(spread(&plain) <= 3, "no grain: even, {}", spread(&plain));
        // Some grain: it shows, and going over the line fills the dips,
        // the lightest pixel most.
        let some = StrokeGrain::on_pixels(&g, [1.0, 1.0], None, 0.6).expect("grain");
        let once = middle(&grain_stroke(Brush::Pencil, 1, Some(&some)));
        let thrice = middle(&grain_stroke(Brush::Pencil, 3, Some(&some)));
        assert!(spread(&once) > 30, "grain shows: {}", spread(&once));
        let (lightest_once, lightest_thrice) = (*once.iter().min().unwrap(), *thrice.iter().min().unwrap());
        assert!(lightest_thrice > lightest_once + 40, "{lightest_once} -> {lightest_thrice}");
        // All of it: the deepest dips stay light, as on rough paper.
        let all = StrokeGrain::on_pixels(&g, [1.0, 1.0], None, 1.0).expect("grain");
        let thrice = middle(&grain_stroke(Brush::Pencil, 3, Some(&all)));
        assert!(spread(&thrice) > 100, "still grainy after three passes: {}", spread(&thrice));
    }

    #[test]
    fn the_eraser_clears_a_picture_with_see_through_parts() {
        if gpu().is_none() {
            return;
        }
        let (w, h) = (32u32, 32u32);
        let mut px = vec![200u8; (w * h * 4) as usize];
        px[3] = 0; // One see-through pixel: not paper.
        let mut s = Session::new(px.clone(), w, h, false).expect("opens");
        assert!(!s.erase_white);
        s.begin(Brush::Eraser, [0, 0, 0, 255], None);
        s.push(&[Stamp { c: [16.0, 16.0], r: 6.0, flow: 1.0 }]);
        s.end();
        let out = s.read_pixels().unwrap();
        assert_eq!(at(&out, w, 16, 16)[3], 0);
        assert_eq!(at(&out, w, 30, 30), [200, 200, 200, 200]);
        free_texture(s.texture_id());
        // A pad's pixels may be opaque, but its paper is its own: the
        // eraser clears there too, and the paper shows.
        let mut s = Session::new(vec![255u8; (w * h * 4) as usize], w, h, true).expect("opens");
        assert!(!s.erase_white);
        s.begin(Brush::Eraser, [0, 0, 0, 255], None);
        s.push(&[Stamp { c: [16.0, 16.0], r: 6.0, flow: 1.0 }]);
        s.end();
        assert_eq!(at(&s.read_pixels().unwrap(), w, 16, 16)[3], 0);
        free_texture(s.texture_id());
    }
}
