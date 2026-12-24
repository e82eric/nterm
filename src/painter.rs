use crate::ghostty_ffi::GpuFrame;
use crate::graphics::Context;
use egui_wgpu::wgpu;
use std::sync::Arc;

/// The pipeline that draws terminal frames into egui's pass, shared by every
/// pane through egui-wgpu's callback resources.
pub(crate) struct Compositor {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    smooth: wgpu::Sampler,
}

/// Per-draw values, as immediate data. Must match `Pane` in the shader and
/// fit in `crate::gpu::IMMEDIATE_SIZE`.
#[repr(C)]
#[derive(Clone, Copy)]
struct PaneImmediates {
    pane_size: [f32; 2],
    texture_scale: [f32; 2],
    background: [f32; 4],
    radius: f32,
    /// Above zero for a miniature: the frame is drawn smaller than it is.
    miniature: f32,
    _padding: [f32; 2],
}

const SHADER: &str = r#"
struct Pane {
    pane_size: vec2<f32>,
    texture_scale: vec2<f32>,
    background: vec4<f32>,
    radius: f32,
    miniature: f32,
}
var<immediate> pane: Pane;
@group(0) @binding(0) var terminal_texture: texture_2d<f32>;
@group(0) @binding(1) var terminal_sampler: sampler;
@group(0) @binding(2) var smooth_sampler: sampler;
struct Vertex { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0))[i];
    var out: Vertex;
    out.position = vec4(p, 0.0, 1.0);
    out.uv = vec2((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}
@fragment fn fs(in: Vertex) -> @location(0) vec4<f32> {
    let half = pane.pane_size * 0.5;
    let q = abs(in.uv * pane.pane_size - half) - (half - vec2(pane.radius));
    // Distance in pixels outside the rounded rectangle; pixels straddling
    // the edge are partly covered, so corners are antialiased.
    let distance = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - pane.radius;
    let coverage = clamp(0.5 - distance, 0.0, 1.0);
    if (coverage == 0.0) { discard; }
    let p = in.uv * pane.texture_scale;
    // Sample unconditionally: derivatives need uniform control flow.
    var c = textureSampleLevel(terminal_texture, terminal_sampler, p, 0.0);
    if (pane.miniature > 0.0) {
        // One pixel covers many of the frame's. Average sixteen smoothed
        // samples spread over what it covers, which holds to an eighth of
        // the size.
        let step = pane.texture_scale / pane.pane_size;
        var sum = vec4(0.0);
        for (var y = 0; y < 4; y++) {
            for (var x = 0; x < 4; x++) {
                let at = p + ((vec2(f32(x), f32(y)) + 0.5) / 4.0 - 0.5) * step;
                sum += textureSampleLevel(terminal_texture, smooth_sampler, at, 0.0);
            }
        }
        c = sum / 16.0;
    }
    // Colors are premultiplied, so coverage scales every channel.
    return select(c, pane.background, p.x >= 1.0 || p.y >= 1.0) * coverage;
}
"#;

impl Compositor {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Ghostty terminal composition"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Ghostty terminal composition"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Ghostty terminal composition"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: crate::gpu::IMMEDIATE_SIZE,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Ghostty terminal composition"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                // Frames cover what egui drew beneath, except at partly
                // covered corner pixels, which blend with it.
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        // Frames keep their pixel size while a pane resizes, so sampling is 1:1.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Ghostty terminal composition"),
            ..Default::default()
        });
        // A miniature is not.
        let smooth = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Ghostty terminal miniature"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            pipeline,
            layout,
            sampler,
            smooth,
        }
    }
}

/// A frame taken from Ghostty. Dropping it returns its texture to Ghostty's
/// pool, so drop it only after the egui frame that last sampled it has been
/// submitted.
pub(crate) struct Frame {
    context: Context,
    handle: usize,
    view: wgpu::TextureView,
    size: [u32; 2],
}

impl Frame {
    /// # Safety
    /// `frame` must have been taken from Ghostty, by a renderer that draws
    /// with `context`, and is this one's to release from now on.
    pub(crate) unsafe fn new(context: &Context, frame: GpuFrame) -> Self {
        let exported = unsafe { context.exported(frame.texture) };
        Self {
            context: context.clone(),
            handle: frame.texture,
            view: exported.view,
            size: exported.size,
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { self.context.release(self.handle) };
    }
}

pub(crate) struct TerminalPainter {
    context: Context,
    radius: f32,
    /// See `set_fill`.
    fill: Option<egui::Color32>,
    current: Option<Frame>,
    /// Bindings for `current`, created when first drawn.
    group: Option<wgpu::BindGroup>,
}

impl TerminalPainter {
    pub(crate) fn set_corner_radius(&mut self, radius: f32) {
        self.radius = radius;
    }

    /// What is past the frame where it is smaller than what it is drawn in.
    /// Until this says, the terminals' background.
    pub(crate) fn set_fill(&mut self, color: egui::Color32) {
        self.fill = Some(color);
    }

    pub(crate) fn new(context: &Context) -> Self {
        Self {
            context: context.clone(),
            radius: 0.0,
            fill: None,
            current: None,
            group: None,
        }
    }

    /// Show `frame` from now on. The frame it replaces was last sampled by an
    /// egui frame that has already been submitted, so it is released here.
    pub(crate) fn replace_frame(&mut self, frame: GpuFrame) {
        let frame = unsafe { Frame::new(&self.context, frame) };
        self.show(frame);
    }

    /// As `replace_frame`, for one that has an owner.
    pub(crate) fn show(&mut self, frame: Frame) {
        self.group = None;
        self.current = Some(frame);
    }

    /// The size of the frame shown and its bytes, for a context whose frames
    /// can be read: see `Context::readable`.
    pub(crate) fn read(&self) -> Option<([u32; 2], Vec<u8>)> {
        let frame = self.current.as_ref()?;
        Some((frame.size, unsafe { self.context.read(frame.handle) }))
    }

    pub(crate) fn destroy(&mut self) {
        self.group = None;
        self.current = None;
    }

    /// Draw the current frame over the callback's rectangle. `miniature` is
    /// the pane's size in pixels, for a drawing of the whole pane fitted to
    /// a smaller rectangle; without it the frame is drawn pixel for pixel.
    fn paint(
        &mut self,
        info: &egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        compositor: &Compositor,
        miniature: Option<[f32; 2]>,
    ) {
        let Some(frame) = &self.current else {
            return;
        };
        let viewport = info.viewport_in_pixels();
        let (width, height) = (viewport.width_px as f32, viewport.height_px as f32);
        let group = self.group.get_or_insert_with(|| {
            self.context
                .device()
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Ghostty terminal frame"),
                    layout: &compositor.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&frame.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&compositor.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&compositor.smooth),
                        },
                    ],
                })
        });
        let background = self.fill.unwrap_or_else(|| crate::colors::palette().background);
        let immediates = PaneImmediates {
            pane_size: [width, height],
            // A miniature shows as much of the frame as the pane does.
            texture_scale: frame_texture_scale(frame.size, miniature.unwrap_or([width, height])),
            background: [
                f32::from(background.r()) / 255.0,
                f32::from(background.g()) / 255.0,
                f32::from(background.b()) / 255.0,
                1.0,
            ],
            radius: match miniature {
                Some(_) => 0.0,
                None => self.radius.min(width.min(height) / 2.0),
            },
            miniature: if miniature.is_some() { 1.0 } else { 0.0 },
            _padding: [0.0; 2],
        };
        pass.set_pipeline(&compositor.pipeline);
        pass.set_bind_group(0, &*group, &[]);
        pass.set_immediates(0, as_bytes(&immediates));
        pass.draw(0..3, 0..1);
    }
}

fn as_bytes(value: &PaneImmediates) -> &[u8] {
    // PaneImmediates is plain f32 data without padding bytes.
    unsafe {
        std::slice::from_raw_parts(
            (value as *const PaneImmediates).cast::<u8>(),
            std::mem::size_of::<PaneImmediates>(),
        )
    }
}

/// Renderer frames arrive asynchronously. Sample the previous frame at its
/// original pixel size instead of stretching it during resize.
fn frame_texture_scale(frame: [u32; 2], viewport: [f32; 2]) -> [f32; 2] {
    [
        viewport[0].max(0.0) / frame[0].max(1) as f32,
        viewport[1].max(0.0) / frame[1].max(1) as f32,
    ]
}

pub(crate) type PaintCallback = Arc<dyn std::any::Any + Send + Sync>;

struct Callback {
    painter: Arc<egui::mutex::Mutex<TerminalPainter>>,
    /// See `TerminalPainter::paint`.
    miniature: Option<[f32; 2]>,
}

impl egui_wgpu::CallbackTrait for Callback {
    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(compositor) = resources.get::<Compositor>() {
            self.painter.lock().paint(&info, pass, compositor, self.miniature);
        }
    }
}

/// The paint callback that draws `painter`'s current frame. The caller sets
/// the rectangle when adding it to a painter.
pub(crate) fn callback(painter: Arc<egui::mutex::Mutex<TerminalPainter>>) -> PaintCallback {
    let callback = Callback { painter, miniature: None };
    egui_wgpu::Callback::new_paint_callback(egui::Rect::NOTHING, callback).callback
}

/// A paint callback that draws all of `painter`'s current frame, from a
/// pane `size` pixels large, scaled to fit the rectangle it is given.
pub(crate) fn miniature(
    painter: Arc<egui::mutex::Mutex<TerminalPainter>>,
    size: [u32; 2],
) -> PaintCallback {
    let callback = Callback { painter, miniature: Some([size[0] as f32, size[1] as f32]) };
    egui_wgpu::Callback::new_paint_callback(egui::Rect::NOTHING, callback).callback
}

#[cfg(test)]
mod tests {
    #[test]
    fn resizing_keeps_old_frame_pixels_at_the_same_size() {
        for viewport in [[400.0, 300.0], [800.0, 600.0], [1200.0, 900.0]] {
            let scale = super::frame_texture_scale([800, 600], viewport);
            // A texel at x=80/y=60 stays at that pixel position in every pane.
            assert!((0.1 / scale[0] * viewport[0] - 80.0).abs() < 0.001);
            assert!((0.1 / scale[1] * viewport[1] - 60.0).abs() < 0.001);
        }
    }

    #[test]
    fn immediates_fit_the_device_limit() {
        assert!(std::mem::size_of::<super::PaneImmediates>() as u32 <= crate::gpu::IMMEDIATE_SIZE);
        assert_eq!(std::mem::size_of::<super::PaneImmediates>() % 4, 0);
    }
}

/// What leaves the window's image clear where a page is to show through
/// it: see `crate::composition`. What was drawn there before is gone, and
/// what is drawn there after is over the page.
#[cfg(windows)]
pub(crate) struct Hole {
    pipeline: wgpu::RenderPipeline,
}

#[cfg(windows)]
impl Hole {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Web pane"),
            source: wgpu::ShaderSource::Wgsl(
                "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                    let p = array<vec2<f32>, 3>(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0))[i];
                    return vec4(p, 0.0, 1.0);
                }
                @fragment fn fs() -> @location(0) vec4<f32> { return vec4(0.0); }"
                    .into(),
            ),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Web pane"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                // Not blended with what is there: in its place.
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline }
    }
}

#[cfg(windows)]
struct HoleCallback;

#[cfg(windows)]
impl egui_wgpu::CallbackTrait for HoleCallback {
    fn paint(&self, _: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        if let Some(hole) = resources.get::<Hole>() {
            pass.set_pipeline(&hole.pipeline);
            pass.draw(0..3, 0..1);
        }
    }
}

/// Leave the window's image clear at `rect`, for a page to show there.
#[cfg(windows)]
pub(crate) fn hole(rect: egui::Rect) -> egui::Shape {
    egui::Shape::Callback(egui_wgpu::Callback::new_paint_callback(rect, HoleCallback))
}
