//! GPU instance, adapter, device and queue.

use std::fmt;

/// Shown when no usable GPU adapter exists.
pub const NO_ADAPTER_HINT: &str = "no GPU adapter found. hills needs Vulkan (or another wgpu backend). \
     On Fedora: sudo dnf install vulkan-loader mesa-vulkan-drivers";

#[derive(Debug)]
pub enum GpuError {
    NoAdapter(wgpu::RequestAdapterError),
    Device(wgpu::RequestDeviceError),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::NoAdapter(e) => write!(f, "{NO_ADAPTER_HINT} ({e})"),
            GpuError::Device(e) => write!(f, "could not open the GPU device: {e}"),
        }
    }
}

impl std::error::Error for GpuError {}

pub struct Gpu {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// `POLYGON_MODE_LINE` is available (for the wireframe toggle).
    pub wireframe: bool,
}

/// A wgpu instance, configured from the `WGPU_*` environment variables.
pub fn instance(display: Option<Box<dyn wgpu::wgt::WgpuHasDisplayHandle>>) -> wgpu::Instance {
    let desc = match display {
        Some(d) => wgpu::InstanceDescriptor::new_with_display_handle_from_env(d),
        None => wgpu::InstanceDescriptor::new_without_display_handle_from_env(),
    };
    wgpu::Instance::new(desc)
}

impl Gpu {
    /// Picks an adapter (able to present to `surface`, if given) and opens
    /// a device on it.
    pub fn new(
        instance: wgpu::Instance,
        surface: Option<&wgpu::Surface>,
    ) -> Result<Self, GpuError> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: surface,
            ..Default::default()
        }))
        .map_err(GpuError::NoAdapter)?;
        let info = adapter.get_info();
        log::info!(
            "GPU: {} ({:?}, {:?})",
            info.name,
            info.backend,
            info.device_type
        );
        let wireframe = adapter
            .features()
            .contains(wgpu::Features::POLYGON_MODE_LINE);
        let required_features = if wireframe {
            wgpu::Features::POLYGON_MODE_LINE
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("hills"),
            required_features,
            required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(GpuError::Device)?;
        Ok(Self {
            adapter,
            device,
            queue,
            wireframe,
        })
    }
}
