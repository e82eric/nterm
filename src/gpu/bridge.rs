//! Executes the Zig renderer's GPU operations (src/renderer/Wgpu.zig) on the
//! shared wgpu device. Handles passed to Zig are boxed `Resource`s; Zig's
//! renderers call `dispatch` concurrently, each from one thread at a time.
//!
//! Frames are rendered into textures pooled per frame target. A finished
//! frame is handed to egui as that texture, without a copy; the texture
//! returns to the pool when egui releases the frame. The queue orders every
//! submission, so neither side waits on the GPU: a pooled texture rendered
//! again after release is written by a submission that follows egui's read.
use super::SharedGpu;
use egui_wgpu::wgpu;
use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
use wgpu::util::DeviceExt as _;

/// Must match `driver_version` in src/renderer/Wgpu.zig.
const VERSION: u32 = 2;

/// Operations. Must match `Op` in src/renderer/Wgpu.zig.
mod op {
    pub const RELEASE: u32 = 0;
    pub const CREATE_BUFFER: u32 = 1;
    pub const WRITE_BUFFER: u32 = 2;
    pub const CREATE_TEXTURE: u32 = 3;
    pub const WRITE_TEXTURE: u32 = 4;
    pub const BEGIN_FRAME: u32 = 5;
    pub const DRAW: u32 = 6;
    pub const SUBMIT_FRAME: u32 = 7;
    pub const CREATE_PIPELINE: u32 = 8;
    pub const END_PASS: u32 = 9;
}

/// Zig's ImageTextureFormat.
const FORMAT_GRAY: usize = 0;
const FORMAT_BGRA: usize = 2;

/// Textures kept per frame target: one the host shows, one waiting to be
/// taken, and one being rendered. More are created if needed, then dropped.
const POOLED_TARGETS: usize = 3;

#[repr(C)]
pub(crate) struct Driver {
    version: u32,
    context: *mut c_void,
    call: unsafe extern "C" fn(*mut c_void, u32, *const [usize; 12]) -> usize,
}

/// The host side of the dispatch table. Clones share one table, whose
/// address stays valid while any clone lives.
#[derive(Clone)]
pub(crate) struct Context {
    core: Arc<Core>,
}

struct Core {
    driver: Driver,
    submission: Arc<Mutex<()>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    shader: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    dummy: wgpu::Buffer,
    dummy_texture: Texture,
    pipelines: Mutex<HashMap<(usize, wgpu::TextureFormat), wgpu::RenderPipeline>>,
    /// Bind groups for terminal pipelines, by the ids of their resources.
    /// Entries are removed when any of their resources is released.
    bind_groups: Mutex<HashMap<[u64; 5], wgpu::BindGroup>>,
    next_id: AtomicU64,
    /// What frame textures are used for.
    frame_usage: wgpu::TextureUsages,
    /// Made when something first draws with them: see `cells`.
    cells: OnceLock<super::cells::Pipelines>,
    /// The handles Zig or the host has yet to release.
    #[cfg(test)]
    live: Mutex<std::collections::HashSet<usize>>,
    /// The bytes of what each `Counted` is of.
    #[cfg(test)]
    counted: Mutex<HashMap<u64, u64>>,
}

// The table points into the Arc-owned Core. wgpu's device and queue are
// thread-safe, and per-frame encoders belong to one renderer thread.
unsafe impl Send for Core {}
unsafe impl Sync for Core {}

#[derive(Clone)]
pub(crate) struct Texture {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    source_format: usize,
}

/// A texture of a frame target's pool.
pub(super) struct Pooled {
    /// The view rendered to, in the target's format.
    render: wgpu::TextureView,
    /// The view the host samples: the stored bytes, without sRGB decoding,
    /// which is what the compositor writes to the window.
    sample: wgpu::TextureView,
}

pub(super) struct Target {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    /// A texture is free when the pool holds its only reference.
    pool: Mutex<Vec<Arc<Pooled>>>,
}

struct Step {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    vertices: u32,
    instances: u32,
}

/// Steps recorded for the current render pass, encoded together when the
/// pass ends.
struct Pass {
    view: wgpu::TextureView,
    clear: Option<wgpu::Color>,
    steps: Vec<Step>,
}

struct Frame {
    encoder: wgpu::CommandEncoder,
    /// The target's texture this frame renders into.
    output: Arc<Pooled>,
    target: usize,
    uniforms: Option<wgpu::Buffer>,
    pass: Option<Pass>,
    failed: bool,
}

enum Resource {
    Buffer {
        id: u64,
        buffer: wgpu::Buffer,
    },
    Texture {
        id: u64,
        texture: Texture,
    },
    Target(Target),
    Exported(Exported),
    /// By its kind: see `terminal_pipeline`.
    Pipeline(usize),
    Frame(Mutex<Frame>),
}

/// A finished frame, owned by the host until released.
pub(super) struct Exported {
    pub(super) frame: Arc<Pooled>,
    pub(super) size: [u32; 2],
}

/// A finished frame, borrowed from its resource for composition.
pub(crate) struct ExportedFrame {
    pub view: wgpu::TextureView,
    pub size: [u32; 2],
}

impl Context {
    pub(crate) fn new(gpu: &SharedGpu) -> Self {
        Self::with_frame_usage(gpu, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
    }

    fn with_frame_usage(gpu: &SharedGpu, frame_usage: wgpu::TextureUsages) -> Self {
        let d = &gpu.device;
        let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Ghostty terminal shaders"),
            source: wgpu::ShaderSource::Wgsl(include_str!("terminal.wgsl").into()),
        });
        let buffer_entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Ghostty terminal bindings"),
            entries: &[
                buffer_entry(0, wgpu::BufferBindingType::Uniform),
                buffer_entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
                buffer_entry(2, wgpu::BufferBindingType::Storage { read_only: true }),
                texture_entry(3),
                texture_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Ghostty terminal pipelines"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let core = Arc::new_cyclic(|core: &std::sync::Weak<Core>| Core {
            driver: Driver {
                version: VERSION,
                context: core.as_ptr() as *mut c_void,
                call: dispatch,
            },
            submission: gpu.submission.clone(),
            device: d.clone(),
            queue: gpu.queue.clone(),
            shader,
            layout,
            pipeline_layout,
            sampler: d.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            dummy: d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Ghostty empty binding"),
                contents: &[0; 256],
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::UNIFORM,
            }),
            dummy_texture: make_texture(d, 1, 1, FORMAT_GRAY, false),
            pipelines: Mutex::new(HashMap::new()),
            bind_groups: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            frame_usage,
            cells: OnceLock::new(),
            #[cfg(test)]
            live: Default::default(),
            #[cfg(test)]
            counted: Default::default(),
        });
        Self { core }
    }

    /// The dispatch table handed to Ghostty, which only the comparison screens have
    /// draw.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn driver(&self) -> *mut c_void {
        (&self.core.driver as *const Driver).cast_mut().cast()
    }

    /// Whether a texture can be of so many pixels. wgpu only logs one that is
    /// too large or has none, and then nothing in the window is drawn.
    pub(crate) fn fits(&self, [width, height]: [u32; 2]) -> Result<(), String> {
        let limit = self.device().limits().max_texture_dimension_2d;
        if width == 0 || height == 0 {
            return Err(format!("{width} by {height} pixels"));
        }
        if width.max(height) > limit {
            return Err(format!("{width} by {height} pixels, of {limit} at the most"));
        }
        Ok(())
    }

    pub(crate) fn device(&self) -> &wgpu::Device {
        &self.core.device
    }

    /// The texture of an exported frame.
    ///
    /// # Safety
    /// `handle` must be an exported frame that has not been released.
    pub(crate) unsafe fn exported(&self, handle: usize) -> ExportedFrame {
        match unsafe { resource(handle) } {
            Resource::Exported(Exported { frame, size }) => ExportedFrame {
                view: frame.sample.clone(),
                size: *size,
            },
            _ => panic!("Expected an exported frame"),
        }
    }

    /// Release an exported frame. Release it only after submitting
    /// every read of it: its texture may then be rendered again.
    ///
    /// # Safety
    /// `handle` must be an exported frame that has not been released.
    pub(crate) unsafe fn release(&self, handle: usize) {
        unsafe { release(&self.core, handle) };
    }
}

/// For what draws with wgpu itself.
impl Context {
    pub(super) fn queue(&self) -> &wgpu::Queue {
        &self.core.queue
    }

    pub(super) fn cells(&self) -> &super::cells::Pipelines {
        self.core.cells.get_or_init(|| super::cells::Pipelines::new(&self.core.device))
    }

    pub(super) fn acquire(&self, target: &Target) -> Arc<Pooled> {
        target.acquire(&self.core.device, self.core.frame_usage)
    }

    pub(super) fn submit(&self, commands: wgpu::CommandBuffer) {
        let _submission = self.core.submission.lock().unwrap_or_else(|e| e.into_inner());
        self.core.queue.submit([commands]);
    }

    /// Hand a frame out, to be given to `release`.
    pub(super) fn export(&self, frame: Exported) -> crate::ghostty_ffi::GpuFrame {
        let [width, height] = frame.size;
        crate::ghostty_ffi::GpuFrame { texture: boxed(&self.core, Resource::Exported(frame)), width, height }
    }
}

impl Pooled {
    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.render
    }
}

/// For looking at what was drawn.
#[cfg(test)]
impl Context {
    /// One whose frames can be read back.
    pub(crate) fn readable(gpu: &SharedGpu) -> Self {
        use wgpu::TextureUsages as Usage;
        Self::with_frame_usage(gpu, Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING | Usage::COPY_SRC)
    }

    /// The bytes of an exported frame, row by row, as RGBA.
    ///
    /// # Safety
    /// `handle` must be an exported frame that has not been released.
    pub(crate) unsafe fn read(&self, handle: usize) -> Vec<u8> {
        let Resource::Exported(Exported { frame, size: [width, height] }) = (unsafe { resource(handle) }) else {
            panic!("Expected an exported frame")
        };
        let row = width * 4;
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.core.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Ghostty frame bytes"),
            size: u64::from(stride) * u64::from(*height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.core.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            frame.render.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            },
            wgpu::Extent3d { width: *width, height: *height, depth_or_array_layers: 1 },
        );
        {
            let _submission = self.core.submission.lock().unwrap();
            self.core.queue.submit([encoder.finish()]);
        }
        buffer.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.unwrap());
        self.core.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = buffer.slice(..).get_mapped_range().unwrap();
        mapped.chunks_exact(stride as usize).flat_map(|line| &line[..row as usize]).copied().collect()
    }
}

#[cfg(test)]
impl Context {
    /// How many resources have yet to be released, how many bind groups are
    /// kept, and the bytes of the buffers and textures among them. What `cells`
    /// has is among them, each canvas and font as one.
    pub(crate) fn usage(&self) -> (usize, usize, u64) {
        let live = self.core.live.lock().unwrap();
        let bytes = live.iter().map(|handle| match unsafe { resource(*handle) } {
            Resource::Buffer { buffer, .. } => buffer.size(),
            Resource::Texture { texture, .. } => {
                let texel = if texture.source_format == FORMAT_GRAY { 1 } else { 4 };
                u64::from(texture.texture.width()) * u64::from(texture.texture.height()) * texel
            }
            Resource::Target(target) => {
                let frames = target.pool.lock().unwrap().len() as u64;
                frames * u64::from(target.width) * u64::from(target.height) * 4
            }
            _ => 0,
        });
        let counted = self.core.counted.lock().unwrap();
        (live.len() + counted.len(), self.core.bind_groups.lock().unwrap().len(), bytes.sum::<u64>() + counted.values().sum::<u64>())
    }

    pub(super) fn count(&self) -> Counted {
        let id = self.core.next_id.fetch_add(1, Ordering::Relaxed);
        self.core.counted.lock().unwrap().insert(id, 0);
        Counted(self.clone(), id)
    }
}

/// Something with resources that are not made by Ghostty: see `usage`.
#[cfg(test)]
pub(super) struct Counted(Context, u64);

#[cfg(test)]
impl Counted {
    pub(super) fn has(&self, bytes: u64) {
        self.0.core.counted.lock().unwrap().insert(self.1, bytes);
    }
}

#[cfg(test)]
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.core.counted.lock().unwrap().remove(&self.1);
    }
}

fn make_texture(
    d: &wgpu::Device,
    width: u32,
    height: u32,
    source_format: usize,
    srgb: bool,
) -> Texture {
    let format = match (source_format, srgb) {
        (FORMAT_GRAY, _) => wgpu::TextureFormat::R8Unorm,
        (FORMAT_BGRA, true) => wgpu::TextureFormat::Bgra8UnormSrgb,
        (FORMAT_BGRA, false) => wgpu::TextureFormat::Bgra8Unorm,
        (_, true) => wgpu::TextureFormat::Rgba8UnormSrgb,
        (_, false) => wgpu::TextureFormat::Rgba8Unorm,
    };
    let texture = d.create_texture(&wgpu::TextureDescriptor {
        label: Some("Ghostty texture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    Texture {
        texture,
        view,
        source_format,
    }
}

impl Target {
    /// Of one whose bytes are sRGB.
    pub(super) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    pub(super) fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> u64 {
        self.pool.lock().unwrap().len() as u64 * u64::from(self.width) * u64::from(self.height) * 4
    }

    pub(super) fn new(width: u32, height: u32, srgb: bool) -> Self {
        Self {
            width,
            height,
            format: if srgb {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            pool: Mutex::new(Vec::new()),
        }
    }

    /// A texture no exported frame holds, created if every one is in use.
    fn acquire(&self, device: &wgpu::Device, usage: wgpu::TextureUsages) -> Arc<Pooled> {
        let mut pool = self.pool.lock().unwrap();
        if let Some(free) = pool.iter().find(|t| Arc::strong_count(t) == 1) {
            return free.clone();
        }
        let sample_format = self.format.remove_srgb_suffix();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Ghostty frame"),
            size: wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage,
            view_formats: &[sample_format],
        });
        let pooled = Arc::new(Pooled {
            render: texture.create_view(&Default::default()),
            sample: texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(sample_format),
                ..Default::default()
            }),
        });
        pool.push(pooled.clone());
        // Drop surplus free textures once the host catches up.
        while pool.len() > POOLED_TARGETS {
            let Some(index) = pool
                .iter()
                .position(|t| Arc::strong_count(t) == 1 && !Arc::ptr_eq(t, &pooled))
            else {
                break;
            };
            pool.swap_remove(index);
        }
        pooled
    }
}

unsafe fn resource(handle: usize) -> &'static Resource {
    assert_ne!(handle, 0);
    unsafe { &*(handle as *const Resource) }
}

unsafe fn as_buffer(handle: usize) -> (u64, &'static wgpu::Buffer) {
    match unsafe { resource(handle) } {
        Resource::Buffer { id, buffer } => (*id, buffer),
        _ => panic!("Expected GPU buffer"),
    }
}

unsafe fn as_texture(handle: usize) -> (u64, &'static Texture) {
    match unsafe { resource(handle) } {
        Resource::Texture { id, texture } => (*id, texture),
        _ => panic!("Expected GPU texture"),
    }
}

fn boxed(_core: &Core, r: Resource) -> usize {
    let handle = Box::into_raw(Box::new(r)) as usize;
    #[cfg(test)]
    _core.live.lock().unwrap().insert(handle);
    handle
}

/// Take back what `boxed` gave out.
unsafe fn unboxed(_core: &Core, handle: usize) -> Box<Resource> {
    #[cfg(test)]
    assert!(_core.live.lock().unwrap().remove(&handle), "Released twice");
    unsafe { Box::from_raw(handle as *mut Resource) }
}

unsafe fn release(core: &Core, handle: usize) {
    let resource = unsafe { unboxed(core, handle) };
    if let Resource::Buffer { id, .. } | Resource::Texture { id, .. } = *resource {
        core.bind_groups
            .lock()
            .unwrap()
            .retain(|ids, _| !ids.contains(&id));
    }
}

fn color(ptr: usize) -> Option<wgpu::Color> {
    if ptr == 0 {
        return None;
    }
    let c = unsafe { &*(ptr as *const [f32; 4]) };
    Some(wgpu::Color {
        r: c[0] as f64,
        g: c[1] as f64,
        b: c[2] as f64,
        a: c[3] as f64,
    })
}

unsafe extern "C" fn dispatch(ctx: *mut c_void, op: u32, args: *const [usize; 12]) -> usize {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        execute(&*(ctx as *const Core), op, &*args)
    }))
    .unwrap_or_else(|_| {
        crate::error_log::error(
            "graphics",
            "Terminal render operation failed",
            &format!("operation {op}"),
        );
        0
    })
}

unsafe fn execute(core: &Core, op: u32, a: &[usize; 12]) -> usize {
    match op {
        op::RELEASE => {
            unsafe { release(core, a[0]) };
            1
        }
        op::CREATE_BUFFER => boxed(core, Resource::Buffer {
            id: core.next_id.fetch_add(1, Ordering::Relaxed),
            buffer: core.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Ghostty buffer"),
                size: a[0].max(256).next_multiple_of(16) as u64,
                usage: wgpu::BufferUsages::COPY_DST
                    | if a[1] != 0 {
                        wgpu::BufferUsages::UNIFORM
                    } else {
                        wgpu::BufferUsages::STORAGE
                    },
                mapped_at_creation: false,
            }),
        }),
        op::WRITE_BUFFER => {
            // Staged by the queue: Zig may reuse its memory immediately.
            core.queue
                .write_buffer(unsafe { as_buffer(a[0]).1 }, a[1] as u64, unsafe {
                    std::slice::from_raw_parts(a[2] as *const u8, a[3])
                });
            1
        }
        op::CREATE_TEXTURE => {
            let (width, height) = (a[0] as u32, a[1] as u32);
            if a[6] != 0 {
                return boxed(core, Resource::Target(Target::new(width, height, a[3] != 0)));
            }
            // wgpu only logs one that is too large, and then every frame that
            // samples it is lost.
            let limit = core.device.limits().max_texture_dimension_2d;
            if width.max(height) > limit {
                let detail = format!("{width} by {height} pixels, of {limit} at the most");
                crate::error_log::error("graphics", "A texture is too large", &detail);
                return 0;
            }
            let texture = make_texture(&core.device, width, height, a[2], a[3] != 0);
            if a[4] != 0 {
                unsafe { upload(core, &texture, 0, 0, a[0], a[1], a[4], a[5]) };
            }
            boxed(core, Resource::Texture {
                id: core.next_id.fetch_add(1, Ordering::Relaxed),
                texture,
            })
        }
        op::WRITE_TEXTURE => {
            unsafe { upload(core, as_texture(a[0]).1, a[1], a[2], a[3], a[4], a[5], a[6]) };
            1
        }
        op::BEGIN_FRAME => {
            let Resource::Target(target) = (unsafe { resource(a[0]) }) else {
                panic!("Expected frame target")
            };
            boxed(core, Resource::Frame(Mutex::new(Frame {
                encoder: core.device.create_command_encoder(&Default::default()),
                output: target.acquire(&core.device, core.frame_usage),
                target: a[0],
                uniforms: None,
                pass: None,
                failed: false,
            })))
        }
        op::DRAW | op::END_PASS => {
            let Resource::Frame(frame) = (unsafe { resource(a[0]) }) else {
                panic!("Expected frame")
            };
            let mut frame = frame.lock().unwrap();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                if op == op::DRAW {
                    draw(core, &mut frame, a);
                } else {
                    if frame.pass.is_none() {
                        // A pass without steps still clears its target.
                        if let Some(clear) = color(a[2]) {
                            let view = frame.output.render.clone();
                            frame.pass = Some(Pass {
                                view,
                                clear: Some(clear),
                                steps: Vec::new(),
                            });
                        }
                    }
                    end_pass(&mut frame);
                }
            }));
            if result.is_err() {
                frame.failed = true;
                return 0;
            }
            1
        }
        op::SUBMIT_FRAME => {
            let Resource::Frame(frame) = (unsafe { *unboxed(core, a[0]) }) else {
                panic!("Expected frame")
            };
            let mut frame = frame.into_inner().unwrap();
            end_pass(&mut frame);
            if frame.failed {
                return 0;
            }
            let commands = frame.encoder.finish();
            {
                let _submission = core.submission.lock().unwrap_or_else(|e| e.into_inner());
                core.queue.submit([commands]);
            }
            let Resource::Target(target) = (unsafe { resource(frame.target) }) else {
                panic!("Expected frame target")
            };
            boxed(core, Resource::Exported(Exported {
                frame: frame.output,
                size: [target.width, target.height],
            }))
        }
        op::CREATE_PIPELINE => boxed(core, Resource::Pipeline(a[0])),
        _ => panic!("Unknown terminal render operation {op}"),
    }
}

unsafe fn upload(
    core: &Core,
    t: &Texture,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    ptr: usize,
    len: usize,
) {
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
    let stride = w * if t.source_format == FORMAT_GRAY { 1 } else { 4 };
    assert_eq!(len, stride * h);
    let mut dest = t.texture.as_image_copy();
    dest.origin = wgpu::Origin3d {
        x: x as u32,
        y: y as u32,
        z: 0,
    };
    core.queue.write_texture(
        dest,
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(stride as u32),
            rows_per_image: Some(h as u32),
        },
        wgpu::Extent3d {
            width: w as u32,
            height: h as u32,
            depth_or_array_layers: 1,
        },
    );
}

/// Encode the recorded pass, if any, as one wgpu render pass.
fn end_pass(frame: &mut Frame) {
    let Some(pass) = frame.pass.take() else {
        return;
    };
    let mut encoded = frame
        .encoder
        .begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Ghostty terminal pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &pass.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: pass.clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    for step in &pass.steps {
        encoded.set_pipeline(&step.pipeline);
        encoded.set_bind_group(0, &step.group, &[]);
        encoded.draw(0..step.vertices, 0..step.instances);
    }
}

unsafe fn draw(core: &Core, frame: &mut Frame, a: &[usize; 12]) {
    let target = a[1];
    assert_eq!(target, frame.target, "Rendering to another frame's target");
    let Resource::Target(Target { format, .. }) = (unsafe { resource(target) }) else {
        panic!("Expected render target")
    };
    let Resource::Pipeline(kind) = (unsafe { resource(a[2]) }) else {
        panic!("Expected pipeline")
    };
    let (kind, format) = (*kind, *format);
    if a[3] != 0 {
        frame.uniforms = Some(unsafe { as_buffer(a[3]).1.clone() });
    }
    let uniforms_id = if a[3] != 0 {
        unsafe { as_buffer(a[3]).0 }
    } else {
        0
    };
    let uniforms = frame.uniforms.clone().expect("Frame has no uniforms");
    let (data_id, data) = if a[4] == 0 {
        (0, &core.dummy)
    } else {
        unsafe { as_buffer(a[4]) }
    };
    let (cells_id, cells) = if a[5] == 0 {
        (0, &core.dummy)
    } else {
        unsafe { as_buffer(a[5]) }
    };
    let (tex0_id, tex0) = if a[6] == 0 {
        (0, &core.dummy_texture)
    } else {
        unsafe { as_texture(a[6]) }
    };
    let (tex1_id, tex1) = if a[7] == 0 {
        (0, &core.dummy_texture)
    } else {
        unsafe { as_texture(a[7]) }
    };

    // A step that reuses the frame's uniforms has no id of its own; key
    // it by the buffer it reuses, which is the last one bound.
    let key = [uniforms_id, cells_id, data_id, tex0_id, tex1_id];
    let cacheable = uniforms_id != 0;
    let cached = cacheable
        .then(|| core.bind_groups.lock().unwrap().get(&key).cloned())
        .flatten();
    let group = cached.unwrap_or_else(|| {
        let group = core.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Ghostty terminal bindings"),
            layout: &core.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: cells.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: data.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&tex0.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&tex1.view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&core.sampler),
                },
            ],
        });
        if cacheable {
            core.bind_groups.lock().unwrap().insert(key, group.clone());
        }
        group
    });
    let pipeline = core
        .pipelines
        .lock()
        .unwrap()
        .entry((kind, format))
        .or_insert_with(|| terminal_pipeline(core, kind, format))
        .clone();

    // A step that clears begins a new pass.
    let clear = color(a[10]);
    if clear.is_some() {
        end_pass(frame);
    }
    if frame.pass.is_none() {
        frame.pass = Some(Pass {
            view: frame.output.render.clone(),
            clear,
            steps: Vec::new(),
        });
    }
    frame.pass.as_mut().unwrap().steps.push(Step {
        pipeline,
        group,
        vertices: a[8] as u32,
        instances: a[9] as u32,
    });
}

fn terminal_pipeline(
    core: &Core,
    kind: usize,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let (vertex, fragment) = match kind {
        0 => ("fullscreen", "background"),
        1 => ("fullscreen", "cells"),
        2 => ("text_vertex", "text_fragment"),
        3 => ("image_vertex", "image_fragment"),
        4 => ("fullscreen", "background_image"),
        _ => panic!("Invalid pipeline kind {kind}"),
    };
    let blend = kind != 0 && kind != 4;
    let strip = kind == 2 || kind == 3;
    core.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Ghostty terminal pipeline"),
            layout: Some(&core.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &core.shader,
                entry_point: Some(vertex),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: if strip {
                    wgpu::PrimitiveTopology::TriangleStrip
                } else {
                    wgpu::PrimitiveTopology::TriangleList
                },
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &core.shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: blend.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
}
