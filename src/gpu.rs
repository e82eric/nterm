//! The process-wide wgpu device. egui and every terminal renderer use the
//! same device and queue, so terminal frames are ordinary textures that egui
//! samples directly: there is no cross-device or cross-API sharing.
use egui_wgpu::wgpu;
use nfm_page_renderer::IMMEDIATE_SIZE;

/// The size of the blocks small textures and buffers share. See
/// `memory_hints` below.
const FRAME_FREE_BLOCK: u64 = 8 << 20;

pub(crate) struct SharedGpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// Serializes queue submissions with surface configuration and
    /// presentation. Resource creation and writes need no lock.
    pub submission: std::sync::Arc<std::sync::Mutex<()>>,
}

fn report(what: &str, why: &str) {
    crate::error_log::error("pane", what, why);
}

impl SharedGpu {
    /// Direct3D 12 on Windows and Vulkan elsewhere, unless WGPU_BACKEND
    /// overrides it. On Windows wgpu's DX12 swapchain stretches the previous
    /// image while a window resizes, which Vulkan's does not. But with
    /// NVIDIA's driver a Vulkan window held about a third more video memory,
    /// and the memory the driver keeps for itself grew further as windows
    /// were opened and resized.
    fn backends() -> wgpu::Backends {
        wgpu::Backends::from_env().unwrap_or(if cfg!(windows) {
            wgpu::Backends::DX12
        } else {
            wgpu::Backends::VULKAN
        })
    }

    pub fn new() -> Result<Self, String> {
        Self::with(Self::adapter)
    }

    /// One that draws in software where there is such an adapter, whatever else there
    /// is: pictures are the same with it on every machine.
    #[cfg(test)]
    pub(crate) fn software() -> Result<Self, String> {
        Self::with(|instance| Self::request(instance, true).or_else(|_| Self::adapter(instance)))
    }

    fn with(adapter: impl FnOnce(&wgpu::Instance) -> Result<wgpu::Adapter, String>) -> Result<Self, String> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = Self::backends();
        descriptor.flags = wgpu::InstanceFlags::from_build_config().with_env();
        // Windows has this one. By default wgpu looks for the other, `dxcompiler.dll`, in
        // every folder of PATH, and would run in nterm whatever has that name there.
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = adapter(&instance)?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            crate::error_log::warning(
                "graphics",
                "Rendering in software",
                &format!(
                    "No hardware {:?} adapter is available; using {}.",
                    info.backend, info.name
                ),
            );
        }
        if !adapter.features().contains(wgpu::Features::IMMEDIATES)
            || adapter.limits().max_immediate_size < IMMEDIATE_SIZE
        {
            return Err(format!(
                "{} does not support immediate data, which the terminal compositor needs",
                info.name
            ));
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Shared device"),
            required_features: wgpu::Features::IMMEDIATES,
            required_limits: wgpu::Limits {
                // Large windows need the adapter's full texture size.
                max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d,
                max_immediate_size: IMMEDIATE_SIZE,
                // On DX12 this sizes the shader-visible descriptor heap, which
                // is resident: the default million descriptors take 32 MiB.
                // Terminals and egui use a few hundred.
                max_non_sampler_bindings: 65_536,
                ..wgpu::Limits::default()
            },
            // The default reserves 64 MiB upload and 128 MiB device blocks,
            // far beyond a terminal's needs; upload blocks are resident.
            //
            // Device blocks are 8 MiB and no larger. A texture that does not
            // fit one gets memory of its own, which is given back when the
            // texture is dropped, and every frame of a pane larger than about
            // 1900x1100 is one of those. `MemoryUsage` grows its blocks to
            // 64 MiB and puts frames in them, and a block is kept for as long
            // as anything is in it: after a few resizes a window held as much
            // video memory in the gaps as in its textures.
            memory_hints: wgpu::MemoryHints::Manual {
                suballocated_device_memory_block_size: FRAME_FREE_BLOCK..FRAME_FREE_BLOCK,
            },
            ..Default::default()
        }))
        .map_err(|error| format!("create the graphics device: {error}"))?;
        device.on_uncaptured_error(std::sync::Arc::new(|error| {
            crate::error_log::error("graphics", "Graphics device error", &error.to_string());
        }));
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            submission: Default::default(),
        })
    }

    /// What draws rows on it.
    pub(crate) fn context(&self) -> nfm_line_renderer::Context {
        nfm_line_renderer::Context::new(self.device.clone(), self.queue.clone(), self.submission.clone(), report)
    }

    /// One whose frames can be read back.
    #[cfg(test)]
    pub(crate) fn readable_context(&self) -> nfm_line_renderer::Context {
        nfm_line_renderer::Context::readable(self.device.clone(), self.queue.clone(), self.submission.clone(), report)
    }

    /// Prefer a hardware adapter, falling back to a software one (WARP on
    /// Windows) where there is none, such as in a virtual machine.
    fn adapter(instance: &wgpu::Instance) -> Result<wgpu::Adapter, String> {
        Self::request(instance, false).or_else(|_| Self::request(instance, true))
    }

    fn request(instance: &wgpu::Instance, software: bool) -> Result<wgpu::Adapter, String> {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower),
            force_fallback_adapter: software,
            ..Default::default()
        }))
        .map_err(|error| format!("select a graphics adapter: {error}"))
    }
}
