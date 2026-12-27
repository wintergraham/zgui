//! Windows: the shared device is on the adapter DXGI ranks first for low
//! power, the one wgpu would rank first, found without opening a device on
<<<<<<< HEAD
//! the others; a GPU always before software (WARP). Unless no display hangs
//! off that GPU and one does off DXGI's first for high performance (a
//! desktop's processor graphics beside the card its monitors are on): then
//! that one. With the repository's wgpu-hal, which exposes it
//! (`zgx_wgpu_hal_patched`, see build.rs).
#![cfg(all(windows, zgx_wgpu_hal_patched))]
||||||| d919995ea
//! the others; a GPU always before software (WARP). With the repository's
//! wgpu-hal, which exposes it (`zgx_wgpu_hal_patched`, see build.rs).
#![cfg(all(windows, zgx_wgpu_hal_patched))]
=======
//! the others; a GPU always before software (WARP). With the repository's
//! wgpu-hal, which exposes it (`zgx_wgpu_hal_patched`, see build.rs).
>>>>>>> v0.4.1
use windows::Win32::Graphics::Dxgi::*;

/// DXGI's first adapter for `preference`, a GPU before software: its name,
/// vendor and device ids, whether it is software, and whether a display
/// hangs off it.
fn first(preference: DXGI_GPU_PREFERENCE) -> (String, u32, u32, bool, bool) {
    // SAFETY: DXGI calls on objects made here, writing locals (as below).
    let factory: IDXGIFactory6 =
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
    let mut adapters: Vec<_> = (0..)
        .map_while(|i| {
            // SAFETY: as above.
            let adapter: IDXGIAdapter1 =
                unsafe { factory.EnumAdapterByGpuPreference(i, preference) }.ok()?;
            // SAFETY: as above.
            let desc = unsafe { adapter.GetDesc1() }.unwrap();
            let name = String::from_utf16_lossy(&desc.Description);
            let name = name.trim_end_matches('\0').to_string();
            // Without a GPU, DXGI lists WARP twice, once claiming to be
            // hardware (wgpu-hal leaves that one out).
            let software = DXGI_ADAPTER_FLAG(desc.Flags as i32)
                .contains(DXGI_ADAPTER_FLAG_SOFTWARE)
                || (desc.VendorId == 0x1414 && name.contains("Basic Render Driver"));
            // SAFETY: as above.
            let displays = unsafe { adapter.EnumOutputs(0) }.is_ok();
            Some((name, desc.VendorId, desc.DeviceId, software, displays))
        })
        .collect();
    adapters.sort_by_key(|adapter| adapter.3);
    adapters.remove(0)
}

fn assert_on(info: &wgpu::AdapterInfo, expected: (String, u32, u32, bool, bool)) {
    // Software only where there is no GPU.
    assert_eq!(info.device_type == wgpu::DeviceType::Cpu, expected.3);
    if !expected.3 {
        assert_eq!(
            (info.name.as_str(), info.vendor, info.device),
            (expected.0.as_str(), expected.1, expected.2)
        );
    }
}

/// The software adapter asked for (`WGPU_FORCE_FALLBACK_ADAPTER=1`).
fn forced() -> bool {
    std::env::var_os("WGPU_FORCE_FALLBACK_ADAPTER").is_some_and(|value| value == "1")
}

#[test]
fn the_device_is_on_dxgis_first_gpu_for_low_power_that_drives_a_display() {
    if std::env::var_os("ZGX_GPU_POWER").is_some() {
        return;
    }
    let info = zgx_gpu::GpuRenderer::new(8, 8).unwrap().adapter_info();
    if info.backend != wgpu::Backend::Dx12 || forced() {
        return;
    }
    assert_on(&info, first(DXGI_GPU_PREFERENCE_MINIMUM_POWER));
}

/// `WGPU_FORCE_FALLBACK_ADAPTER=1` puts the device on WARP even beside a
/// GPU, as a machine without one draws (CI's runners). Run again in a
/// process of its own with the variable set, where it isn't.
#[test]
fn a_forced_fallback_takes_warp() {
    if !forced() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_forced_fallback_takes_warp"])
            .env("WGPU_FORCE_FALLBACK_ADAPTER", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let info = zgx_gpu::GpuRenderer::new(8, 8).unwrap().adapter_info();
    if info.backend != wgpu::Backend::Dx12 {
        return;
    }
<<<<<<< HEAD
    let low = first(DXGI_GPU_PREFERENCE_MINIMUM_POWER);
    let high = first(DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE);
    let other = (low.1, low.2) != (high.1, high.2) || low.0 != high.0;
    let expected = if other && !low.3 && !low.4 && high.4 {
        high
    } else {
        low
    };
    assert_on(&info, expected);
||||||| d919995ea
    assert_on(&info, first(DXGI_GPU_PREFERENCE_MINIMUM_POWER));
=======
    assert_eq!(info.device_type, wgpu::DeviceType::Cpu, "{info:?}");
    assert_eq!(info.vendor, 0x1414, "{info:?}");
>>>>>>> v0.4.1
}

#[test]
fn high_performance_takes_dxgis_first_gpu_for_performance() {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::DX12;
    let instance = wgpu::Instance::new(descriptor);
    // SAFETY: the hal instance is only read (an adapter exposed from it).
    let Some(hal) = (unsafe { instance.as_hal::<wgpu::hal::api::Dx12>() }) else {
        return;
    };
    let exposed = hal
        .expose_preferred_adapter(wgpu::PowerPreference::HighPerformance)
        .unwrap();
    // SAFETY: exposed from this instance's own hal instance.
    let adapter = unsafe { instance.create_adapter_from_hal(exposed) };
    assert_on(
        &adapter.get_info(),
        first(DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE),
    );
}
