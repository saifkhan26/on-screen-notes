//! The fade behind a selection or the media filter's highlights
//! (`ui::media_filter::fade`), drawn so that it darkens only what the
//! window has painted.
//!
//! Painted as plain black rectangles, the fade was itself something
//! painted on a see-through window: with the background opacity at 0 it
//! laid a dark tint over the desktop. Here each pixel's colour is scaled
//! down and its opacity left as it is. The window's pixels hold
//! premultiplied colour, so ink, pictures and the background tint darken
//! as before, a half see-through pixel darkens by its share, and an
//! empty one stays empty.
//!
//! Like `ink_gpu`, the pipeline is built for the render pass eframe sets
//! up by default: one sample per pixel and no depth buffer.

use crate::canvas::ink_gpu;
use eframe::egui_wgpu;
use eframe::wgpu;
use egui::{Pos2, Rect};
use std::sync::{Mutex, OnceLock};

/// How much the fade takes away, of 255.
pub const FADE: u8 = 150;

static GPU: OnceLock<wgpu::RenderPipeline> = OnceLock::new();

const SHADER: &str = "
@vertex
fn vs_main(@location(0) at: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(at, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, FADE);
}
";

fn shader_source() -> String {
    SHADER.replace("FADE", &format!("{:?}", f32::from(FADE) / 255.0))
}

/// Whether `paint` can draw: not in tests without a window, nor if the
/// pipeline failed to validate.
pub fn enabled() -> bool {
    GPU.get().is_some()
}

/// Build the pipeline.
pub fn init(rs: &egui_wgpu::RenderState) {
    rs.device.push_error_scope(wgpu::ErrorFilter::Validation);
    let pipeline = build(&rs.device, rs.target_format);
    if let Some(err) = ink_gpu::block_on(rs.device.pop_error_scope()) {
        log::warn!("the fade will tint what is behind the window: {err}");
        return;
    }
    let _ = GPU.set(pipeline);
}

fn build(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("fade"),
        source: wgpu::ShaderSource::Wgsl(shader_source().into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("fade"),
        bind_group_layouts: &[],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("fade"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: "vs_main",
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<[f32; 2]>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2],
            }],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState { count: 1, mask: !0, alpha_to_coverage_enabled: false },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: "fs_main",
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState {
                    // What is there, less the fade.
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    // As opaque as it was.
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview: None,
        cache: None,
    })
}

/// Fade what `painter` has painted so far inside `rects` (screen points,
/// not overlapping), in place in egui's paint order.
pub fn paint(painter: &egui::Painter, rects: Vec<Rect>) {
    if rects.is_empty() {
        return;
    }
    let cb = FadeCallback { rects, flip: ink_gpu::view_flip(), buffer: Mutex::new(None) };
    painter.add(egui::Shape::Callback(egui_wgpu::Callback::new_paint_callback(painter.clip_rect(), cb)));
}

struct FadeCallback {
    rects: Vec<Rect>,
    /// The view's flip when it was painted (`ink_gpu::set_view_flip`):
    /// egui's shapes are mirrored afterwards, callbacks mirror themselves.
    flip: Option<([bool; 2], [f32; 2])>,
    /// This draw's corners, made in `prepare`.
    buffer: Mutex<Option<wgpu::Buffer>>,
}

/// Two triangles for each rectangle, in clip space, on a screen of
/// `screen` points. Rectangles that share an edge get the very same
/// numbers for it, so no pixel between them is faded twice or missed.
fn corners(rects: &[Rect], flip: Option<([bool; 2], [f32; 2])>, screen: [f32; 2]) -> Vec<[f32; 2]> {
    let clip = |p: Pos2| {
        let mut q = [p.x, p.y];
        if let Some((ways, axis)) = flip {
            for k in 0..2 {
                if ways[k] {
                    q[k] = 2.0 * axis[k] - q[k];
                }
            }
        }
        [2.0 * q[0] / screen[0] - 1.0, 1.0 - 2.0 * q[1] / screen[1]]
    };
    rects
        .iter()
        .flat_map(|r| {
            let [a, b, c, d] = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(clip);
            [a, b, c, a, c, d]
        })
        .collect()
}

impl egui_wgpu::CallbackTrait for FadeCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        use wgpu::util::DeviceExt;
        let points = screen.size_in_pixels.map(|px| px as f32 / screen.pixels_per_point);
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("fade"),
            contents: bytemuck::cast_slice(&corners(&self.rects, self.flip, points)),
            usage: wgpu::BufferUsages::VERTEX,
        });
        *self.buffer.lock().unwrap_or_else(|e| e.into_inner()) = Some(buffer);
        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(pipeline) = GPU.get() else { return };
        let buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        let Some(buffer) = buffer.as_ref() else { return };
        // egui sets the viewport to the callback's rect; the corners are
        // worked out for the whole screen.
        let [w, h] = info.screen_size_px;
        pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..self.rects.len() as u32 * 6, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
    }

    #[test]
    fn shader_validates() {
        use wgpu::naga;
        let src = shader_source();
        let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{e:?}"));
    }

    #[test]
    fn corners_fill_the_screen_and_follow_a_flipped_view() {
        let box_of = |c: &[[f32; 2]]| {
            let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for p in c {
                b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
            }
            b
        };
        let screen = [200.0, 100.0];
        assert_eq!(box_of(&corners(&[r(0.0, 0.0, 200.0, 100.0)], None, screen)), [-1.0, -1.0, 1.0, 1.0]);
        // The top left quarter, then mirrored each way.
        let quarter = [r(0.0, 0.0, 100.0, 50.0)];
        let flip = |x, y| Some(([x, y], [100.0, 50.0]));
        assert_eq!(box_of(&corners(&quarter, None, screen)), [-1.0, 0.0, 0.0, 1.0]);
        assert_eq!(box_of(&corners(&quarter, flip(true, false), screen)), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(box_of(&corners(&quarter, flip(false, true), screen)), [-1.0, -1.0, 0.0, 0.0]);
    }

    /// On this machine's GPU: what is painted fades, by the share it is
    /// opaque, and an empty pixel stays empty, so the desktop behind the
    /// window is not tinted.
    #[test]
    fn only_what_is_painted_fades() {
        use wgpu::util::DeviceExt;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor { backends: wgpu::Backends::PRIMARY, ..Default::default() });
        let Some(adapter) = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            eprintln!("no GPU here; skipped");
            return;
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None)).expect("a device");
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let pipeline = build(&device, format);

        // Four pixels side by side: empty, white, half see-through white
        // (premultiplied), and white left out of the fade.
        let before: [[u8; 4]; 4] = [[0; 4], [255; 4], [128; 4], [255; 4]];
        let size = wgpu::Extent3d { width: 4, height: 1, depth_or_array_layers: 1 };
        let texture = device.create_texture_with_data(
            &queue,
            &wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&before),
        );
        // Two rectangles that meet in the middle of the faded pixels.
        let points = corners(&[r(0.0, 0.0, 2.0, 1.0), r(2.0, 0.0, 3.0, 1.0)], None, [4.0, 1.0]);
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&points),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let out = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let view = texture.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..points.len() as u32, 0..1);
        }
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::ImageCopyBuffer { buffer: &out, layout: wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None } },
            size,
        );
        queue.submit([enc.finish()]);
        out.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::Maintain::Wait);
        let data = out.slice(..).get_mapped_range();
        let px = |i: usize| [data[i * 4], data[i * 4 + 1], data[i * 4 + 2], data[i * 4 + 3]];
        let near = |got: [u8; 4], want: [u8; 4]| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1);
        assert_eq!(px(0), [0; 4], "nothing painted, nothing laid over the desktop");
        assert!(near(px(1), [105, 105, 105, 255]), "opaque white, as the black rectangles left it: {:?}", px(1));
        assert!(near(px(2), [53, 53, 53, 128]), "half see-through stays so: {:?}", px(2));
        assert_eq!(px(3), [255; 4], "outside the rectangles");
    }
}
