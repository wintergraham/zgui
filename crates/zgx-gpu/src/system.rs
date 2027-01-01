//! What a bug report says of the machine's graphics: every GPU adapter the
//! system has, and the one zgx draws with and how.

/// A GPU adapter of the system.
#[derive(Clone, Debug)]
pub struct Adapter {
    /// The adapter's name, as the system gives it.
    pub name: String,
    /// PCI vendor id (0 where the system gives none).
    pub vendor: u32,
    /// PCI device id (0 where the system gives none).
    pub device: u32,
    /// The driver's version, as the system reports it (empty if unknown).
    pub driver: String,
    /// "integrated", "discrete", "software", "virtual" or "unknown".
    pub kind: &'static str,
}

/// The adapter zgx draws with, and the paths it takes on it.
#[derive(Clone, Debug)]
pub struct InUse {
    /// The adapter, as its device describes it.
    pub adapter: Adapter,
    /// The graphics API: "Dx12", "Direct3D 11", "Metal", "Vulkan" or "Gl".
    pub backend: String,
    /// Uploads written in place in memory the CPU and GPU share.
    pub mapped_uploads: bool,
    /// Per-frame vertices written in place in a ring of buffers the GPU reads.
    pub vertex_ring: bool,
    /// The power preference the adapter was chosen for: "low" or "high"
    /// (Windows takes the high-performance GPU when the low-power one
    /// drives no display).
    pub power: &'static str,
    /// The environment switches set that decide the above, as `NAME=value`
    /// (`ZGX_GPU_POWER`, `ZGX_MAPPED_UPLOADS`, `ZGX_VERTEX_RING`).
    pub switches: Vec<String>,
    /// Windows: whether the last window made presents through a swap chain of
    /// zgx's own (dxgi_present.rs) rather than wgpu's. None elsewhere.
    pub own_swap_chain: Option<bool>,
}

static IN_USE: std::sync::Mutex<Option<InUse>> = std::sync::Mutex::new(None);

fn kind(device_type: wgpu::DeviceType) -> &'static str {
    match device_type {
        wgpu::DeviceType::IntegratedGpu => "integrated",
        wgpu::DeviceType::DiscreteGpu => "discrete",
        wgpu::DeviceType::Cpu => "software",
        wgpu::DeviceType::VirtualGpu => "virtual",
        wgpu::DeviceType::Other => "unknown",
    }
}

/// zgx made its device on `info`'s adapter.
pub(crate) fn chose(
    info: &wgpu::AdapterInfo,
    mapped_uploads: bool,
    vertex_ring: bool,
    power: wgpu::PowerPreference,
    switches: Vec<String>,
    with: Option<&str>,
) {
    let adapter = Adapter {
        name: info.name.clone(),
        vendor: info.vendor,
        device: info.device,
        driver: [info.driver.as_str(), info.driver_info.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        kind: kind(info.device_type),
    };
    SOFTWARE.store(
        on_processor(info),
        std::sync::atomic::Ordering::Relaxed,
    );
    let mut slot = IN_USE.lock().unwrap_or_else(|e| e.into_inner());
    let own_swap_chain = slot.as_ref().and_then(|used| used.own_swap_chain);
    *slot = Some(InUse {
        adapter,
        backend: with.map_or_else(|| format!("{:?}", info.backend), str::to_owned),
        mapped_uploads,
        vertex_ring,
        power: match power {
            wgpu::PowerPreference::HighPerformance => "high",
            _ => "low",
        },
        switches,
        own_swap_chain,
    });
}

/// A window's renderer presents through a swap chain of its own, or not.
#[cfg(windows)]
pub(crate) fn presenting(own_swap_chain: bool) {
    if let Some(used) = IN_USE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        used.own_swap_chain = Some(own_swap_chain);
    }
}

static SOFTWARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether zgx draws on the processor (WARP, lavapipe), as of the last device
/// it made: every frame then takes the time of several cores, so a host can
/// draw fewer (`FrameClock::set_max_rate`).
pub fn draws_in_software() -> bool {
    SOFTWARE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether an adapter is the processor. WARP's second entry (`is_software`)
/// doesn't say so, but has its name.
pub(crate) fn on_processor(info: &wgpu::AdapterInfo) -> bool {
    info.device_type == wgpu::DeviceType::Cpu
        || (info.vendor == 0x1414 && info.name.contains("Basic Render Driver"))
}

/// Windows: whether DXGI lists a GPU. Opens no device.
#[cfg(windows)]
pub(crate) fn lists_gpu() -> bool {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: Plain DXGI calls on objects made here; only read.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return false;
        };
        (0..)
            .map_while(|i| factory.EnumAdapters1(i).ok())
            .any(|adapter| adapter.GetDesc1().is_ok_and(|desc| !is_software(&desc)))
    }
}

/// Without a GPU, DXGI lists WARP twice, once claiming to be hardware.
#[cfg(windows)]
fn is_software(desc: &windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_DESC1) -> bool {
    use windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_FLAG_SOFTWARE;
    let len = desc
        .Description
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(desc.Description.len());
    let name = String::from_utf16_lossy(&desc.Description[..len]);
    desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
        || (desc.VendorId == 0x1414 && name.contains("Basic Render Driver"))
}

/// The adapter zgx draws with, once it made a device.
pub fn in_use() -> Option<InUse> {
    IN_USE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Windows: whether DXGI's first GPU for low power has no display attached
/// while its first for high performance has one: a desktop whose
/// processor's graphics are on beside the card its monitors are plugged
/// into. (A laptop's integrated GPU drives its panel; a GPU alone is first
/// for both.) Opens no device.
#[cfg(windows)]
pub(crate) fn low_power_gpu_drives_no_display() -> bool {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS,
        DXGI_GPU_PREFERENCE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1, IDXGIFactory6,
    };
    // SAFETY: Plain DXGI calls on objects made here; only read.
    unsafe {
        let Ok(factory) = CreateDXGIFactory2::<IDXGIFactory6>(DXGI_CREATE_FACTORY_FLAGS(0)) else {
            return false;
        };
        // The first GPU for `preference` (software never), with its LUID.
        let first = |preference: DXGI_GPU_PREFERENCE| {
            (0..)
                .map_while(|i| {
                    let adapter: IDXGIAdapter1 =
                        factory.EnumAdapterByGpuPreference(i, preference).ok()?;
                    Some(adapter)
                })
                .find_map(|adapter| {
                    let desc = adapter.GetDesc1().ok()?;
                    (!is_software(&desc)).then_some((adapter, desc.AdapterLuid))
                })
        };
        let (Some((low, low_luid)), Some((high, high_luid))) = (
            first(DXGI_GPU_PREFERENCE_MINIMUM_POWER),
            first(DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE),
        ) else {
            return false;
        };
        let same = (low_luid.LowPart, low_luid.HighPart) == (high_luid.LowPart, high_luid.HighPart);
        !same && low.EnumOutputs(0).is_err() && high.EnumOutputs(0).is_ok()
    }
}

/// What DXGI says of `adapter`. Opens no device.
#[cfg(windows)]
fn describe(adapter: &windows::Win32::Graphics::Dxgi::IDXGIAdapter1) -> Option<Adapter> {
    use windows::Win32::Graphics::Dxgi::{DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIDevice};
    use windows::core::Interface;
    // SAFETY: Reads a live adapter's description and its driver's version.
    let (desc, version) = unsafe {
        (
            adapter.GetDesc1().ok()?,
            adapter.CheckInterfaceSupport(&IDXGIDevice::IID),
        )
    };
    let len = (desc.Description.iter().position(|&c| c == 0)).unwrap_or(desc.Description.len());
    // The user-mode driver's version, in four 16-bit parts.
    let driver = version
        .map(|v| {
            let v = v as u64;
            let part = |shift: u32| (v >> shift) & 0xFFFF;
            format!("{}.{}.{}.{}", part(48), part(32), part(16), part(0))
        })
        .unwrap_or_default();
    Some(Adapter {
        name: String::from_utf16_lossy(&desc.Description[..len]),
        vendor: desc.VendorId,
        device: desc.DeviceId,
        driver,
        kind: if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            "software"
        } else if desc.DedicatedVideoMemory <= 512 << 20 {
            "integrated"
        } else {
            "discrete"
        },
    })
}
/// `describe` of an adapter as Direct3D 11 takes it.
#[cfg(d3d11)]
pub(crate) fn adapter_of(
    adapter: &windows::Win32::Graphics::Dxgi::IDXGIAdapter,
) -> Option<Adapter> {
    describe(&windows::core::Interface::cast(adapter).ok()?)
}

/// Every GPU adapter of the system, without opening a device on any (a
/// driver keeps memory for each one opened). Windows: DXGI's list, whose
/// kind is a guess from the adapter's own memory, since only a device says
/// for certain (the one zgx draws with: `in_use`).
#[cfg(windows)]
pub fn adapters() -> Vec<Adapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    let mut adapters = Vec::new();
    // SAFETY: Plain DXGI calls on objects made here; only read.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return adapters;
        };
        let mut index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            index += 1;
            if let Some(found) = describe(&adapter) {
                let own = adapter.GetDesc1().map_or(0, |desc| desc.DedicatedVideoMemory);
                adapters.push(Adapter {
                    name: format!("{} ({} MiB own memory)", found.name, own >> 20),
                    ..found
                });
            }
        }
    }
    adapters
}

/// Every GPU adapter of the system (Metal's devices; elsewhere wgpu's list).
#[cfg(not(windows))]
pub fn adapters() -> Vec<Adapter> {
    let backends = if cfg!(target_vendor = "apple") {
        wgpu::Backends::METAL
    } else {
        wgpu::Backends::VULKAN
    };
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backends;
    let instance = wgpu::Instance::new(descriptor);
    pollster::block_on(instance.enumerate_adapters(backends))
        .into_iter()
        .map(|adapter| {
            let info = adapter.get_info();
            Adapter {
                name: info.name,
                vendor: info.vendor,
                device: info.device,
                driver: [info.driver, info.driver_info]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                kind: kind(info.device_type),
            }
        })
        .collect()
}
