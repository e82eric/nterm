//! The wgpu device as those who draw panes have it, and the frames that they
//! draw.
//!
//! Frames are rendered into textures pooled per target. A finished frame is
//! handed to egui as that texture, without a copy; the texture returns to the
//! pool when the frame is dropped. The queue orders every submission, so neither
//! side waits on the GPU: a pooled texture rendered again after that is written
//! by a submission that follows egui's read.
use super::SharedGpu;
use egui_wgpu::wgpu;
use std::sync::{Arc, Mutex, OnceLock};

/// Textures kept per target: one the host shows, one waiting to be taken, and
/// one being rendered. More are created if needed, then dropped.
const POOLED: usize = 3;

/// Clones share all of it.
#[derive(Clone)]
pub(crate) struct Context {
    core: Arc<Core>,
}

struct Core {
    submission: Arc<Mutex<()>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// What frame textures are used for.
    frame_usage: wgpu::TextureUsages,
    /// Made when something first draws with them: see `cells`.
    cells: OnceLock<super::cells::Pipelines>,
    /// The bytes of what each `Counted` is of, and the number of the next.
    #[cfg(test)]
    counted: Mutex<(std::collections::HashMap<u64, u64>, u64)>,
}

/// A texture of a target's pool.
pub(super) struct Pooled {
    /// The view rendered to, in the target's format.
    pub(super) render: wgpu::TextureView,
    /// The view the host samples: the stored bytes, without sRGB decoding,
    /// which is what the compositor writes to the window.
    sample: wgpu::TextureView,
}

/// What frames of one size are rendered to.
pub(super) struct Target {
    pub(super) size: [u32; 2],
    /// A texture is free when the pool holds its only reference.
    pool: Mutex<Vec<Arc<Pooled>>>,
}

/// A finished frame. Dropping it returns its texture to the pool of what drew it,
/// to be rendered again, so drop it only after the egui frame that last sampled
/// it has been submitted.
pub(crate) struct Frame {
    texture: Arc<Pooled>,
    pub(crate) size: [u32; 2],
    #[cfg(test)]
    _counted: Counted,
}

impl Frame {
    pub(crate) fn view(&self) -> &wgpu::TextureView {
        &self.texture.sample
    }
}

impl Context {
    pub(crate) fn new(gpu: &SharedGpu) -> Self {
        Self::with_frame_usage(gpu, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
    }

    fn with_frame_usage(gpu: &SharedGpu, frame_usage: wgpu::TextureUsages) -> Self {
        Self {
            core: Arc::new(Core {
                submission: gpu.submission.clone(),
                device: gpu.device.clone(),
                queue: gpu.queue.clone(),
                frame_usage,
                cells: OnceLock::new(),
                #[cfg(test)]
                counted: Default::default(),
            }),
        }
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

    pub(super) fn queue(&self) -> &wgpu::Queue {
        &self.core.queue
    }

    pub(super) fn cells(&self) -> &super::cells::Pipelines {
        self.core.cells.get_or_init(|| super::cells::Pipelines::new(&self.core.device))
    }

    pub(super) fn acquire(&self, target: &Target) -> Arc<Pooled> {
        target.acquire(&self.core.device, self.core.frame_usage)
    }

    fn submit(&self, commands: wgpu::CommandBuffer) {
        let _submission = self.core.submission.lock().unwrap_or_else(|e| e.into_inner());
        self.core.queue.submit([commands]);
    }

    /// Submit what renders to a texture of `target`, and give the frame that it is.
    pub(super) fn finish(&self, commands: wgpu::CommandBuffer, target: &Target, texture: Arc<Pooled>) -> Frame {
        self.submit(commands);
        Frame {
            texture,
            size: target.size,
            #[cfg(test)]
            _counted: self.count(),
        }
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

    /// The bytes of a frame, row by row, as RGBA.
    pub(crate) fn read(&self, frame: &Frame) -> Vec<u8> {
        let [width, height] = frame.size;
        let row = width * 4;
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.core.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Frame bytes"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.core.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            frame.texture.render.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.submit(encoder.finish());
        buffer.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.unwrap());
        self.core.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mapped = buffer.slice(..).get_mapped_range().unwrap();
        mapped.chunks_exact(stride as usize).flat_map(|line| &line[..row as usize]).copied().collect()
    }

    /// How many canvases, fonts and frames there are, and the bytes of the buffers
    /// and textures that they have.
    pub(crate) fn usage(&self) -> (usize, u64) {
        let counted = &self.core.counted.lock().unwrap().0;
        (counted.len(), counted.values().sum())
    }

    pub(super) fn count(&self) -> Counted {
        let (counted, next) = &mut *self.core.counted.lock().unwrap();
        *next += 1;
        counted.insert(*next, 0);
        Counted(self.clone(), *next)
    }
}

/// Something with resources of the GPU's: see `Context::usage`.
#[cfg(test)]
pub(super) struct Counted(Context, u64);

#[cfg(test)]
impl Counted {
    pub(super) fn has(&self, bytes: u64) {
        self.0.core.counted.lock().unwrap().0.insert(self.1, bytes);
    }
}

#[cfg(test)]
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.core.counted.lock().unwrap().0.remove(&self.1);
    }
}

impl Target {
    /// Of its frames, whose bytes are sRGB.
    pub(super) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    pub(super) fn new(size: [u32; 2]) -> Self {
        Self { size, pool: Mutex::new(Vec::new()) }
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> u64 {
        self.pool.lock().unwrap().len() as u64 * u64::from(self.size[0]) * u64::from(self.size[1]) * 4
    }

    /// A texture that no frame holds, created if every one is in use.
    fn acquire(&self, device: &wgpu::Device, usage: wgpu::TextureUsages) -> Arc<Pooled> {
        let mut pool = self.pool.lock().unwrap();
        if let Some(free) = pool.iter().find(|t| Arc::strong_count(t) == 1) {
            return free.clone();
        }
        let sample_format = Self::FORMAT.remove_srgb_suffix();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Frame"),
            size: wgpu::Extent3d { width: self.size[0], height: self.size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: Self::FORMAT,
            usage,
            view_formats: &[sample_format],
        });
        let pooled = Arc::new(Pooled {
            render: texture.create_view(&Default::default()),
            sample: texture.create_view(&wgpu::TextureViewDescriptor { format: Some(sample_format), ..Default::default() }),
        });
        pool.push(pooled.clone());
        // Drop surplus free textures once the host catches up.
        while pool.len() > POOLED {
            let Some(index) = pool.iter().position(|t| Arc::strong_count(t) == 1 && !Arc::ptr_eq(t, &pooled)) else {
                break;
            };
            pool.swap_remove(index);
        }
        pooled
    }
}
