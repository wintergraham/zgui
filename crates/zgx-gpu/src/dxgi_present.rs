//! Windows presentation through a swap chain of the renderer's own, whose
//! buffers are the retained frame (`ZGX_DXGI_PRESENT=0` presents through
//! wgpu's instead, for a release, to compare with).
//!
//! wgpu's swap chain discards a buffer's contents once shown, so presenting
//! through it means copying the whole retained frame into a buffer every
//! frame (`copy_present`): a copy, its barriers and a command list of its
//! own. A flip-sequential swap chain keeps what each buffer held, so the
//! retained frame can be the buffer itself, as macOS's surfaces are
//! (`layer_present`): each frame repaints what changed since that buffer was
//! last shown, presents the regions it changed (`Present1`'s dirty
//! rectangles, which the compositor composes alone), and copies nothing.
//!
//! The swap chain is made on wgpu's own Direct3D 12 queue and shown through
//! a DirectComposition visual of the window's, as wgpu's would be; wgpu's
//! surface stays unconfigured, made only to read the adapter's
//! capabilities. Its buffers are wrapped once as wgpu textures, which wgpu
//! tracks as any other: a frame moves its buffer to the present state
//! (`transition_resources`) before it is presented.
use crate::{FORMAT, GpuError, Scissor};
use windows::{
    Win32::{
        Foundation::{CloseHandle, DXGI_STATUS_OCCLUDED, HANDLE, HWND, RECT, WAIT_OBJECT_0},
        Graphics::{
            Direct3D12::{
                D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
                ID3D12Resource,
            },
            DirectComposition::{
                DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget,
                IDCompositionVisual,
            },
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_IGNORE, DXGI_ALPHA_MODE_PREMULTIPLIED,
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_DEVICE_HUNG,
                DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
                DXGI_ERROR_DRIVER_INTERNAL_ERROR, DXGI_PRESENT, DXGI_PRESENT_PARAMETERS,
                DXGI_PRESENT_TEST, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
                DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
                DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
                DXGI_USAGE_SHADER_INPUT, IDXGIFactory2, IDXGISwapChain2, IDXGISwapChain3,
            },
        },
        System::Threading::WaitForSingleObjectEx,
    },
    core::{IUnknown, Interface},
};

/// Buffers in the swap chain: one shown, one drawn (as wgpu's).
const BUFFERS: u32 = 2;
/// Frames queued ahead of the compositor before a frame waits to start.
const LATENCY: u32 = 2;
/// Presents not yet shown whose dirty rectangles are kept (`unseen_rects`);
/// any more and a present is whole.
const UNSEEN_KEPT: usize = 8;
/// Dirty rectangles in one present; any more and it is whole.
const MAX_DIRTY_RECTS: usize = 256;
/// `ZGX_DXGI_PRESENT_WHOLE`: each buffer presented whole, without dirty
/// rectangles. The compositor keeps its own copy of a window and takes only
/// the dirty rectangles from a present, so a buffer wrongly brought up to
/// date shows only when it reads one whole (as it may at any time); this
/// makes every present do so (`scripts/windows_present_probe.py`).
static WHOLE: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| zgx::env::var_os("ZGX_DXGI_PRESENT_WHOLE").is_some());

/// `ZGX_DXGI_NEVER_SHOWN=1`: take every present as never shown by the
/// compositor, to try the fall back to wgpu's swap chain (`never_shown`);
/// `0`: as shown, to keep this swap chain where the statistics never say so.
static NEVER_SHOWN: std::sync::LazyLock<Option<bool>> =
    std::sync::LazyLock::new(|| zgx::env::var_os("ZGX_DXGI_NEVER_SHOWN").map(|value| value != "0"));

/// Set once a buffer came back from being presented with other pixels than
/// it was given (`Watch`).
static ALTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether something outside zgx draws a filter into each buffer as it is
/// presented. A swap chain of the renderer's own keeps its buffers as the
/// retained frame, so what a frame doesn't repaint is filtered again at every
/// present: colors drift further each time, in rectangles where the damage
/// was, and a sharpening filter grows rings around every edge. wgpu's swap
/// chain is given the whole frame, from a target the filter never sees, for
/// each present.
///
/// NVIDIA's Game Filter (Freestyle) is known by its DLL, before a frame is
/// drawn: the driver loads it as it makes a device, for an app it filters and
/// only while the user has filters on (`FreestyleEnabled`; seen with driver
/// 32.0.16.2147): the overlay alone doesn't. A filter inside the driver
/// itself (Intel's Image Sharpening, say) has none, and is known by what it
/// does (`Watch`).
///
/// `ZGX_DXGI_FILTERED=<seconds>`: as if it turned up so long after the first
/// look, to try what a window then does.
pub(crate) fn filtered() -> bool {
    static PRETEND: std::sync::LazyLock<Option<std::time::Instant>> =
        std::sync::LazyLock::new(|| {
            let after = zgx::env::var("ZGX_DXGI_FILTERED").ok()?.parse().ok()?;
            Some(std::time::Instant::now() + std::time::Duration::from_secs(after))
        });
    if PRETEND.is_some_and(|from| std::time::Instant::now() >= from)
        || ALTERED.load(std::sync::atomic::Ordering::Relaxed)
    {
        return true;
    }
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    // SAFETY: Looks a loaded module up by name, and doesn't keep it.
    unsafe { GetModuleHandleW(windows::core::w!("NvCamera64.dll")) }.is_ok()
}

/// Whether DWM keeps `hwnd` out of sight (cloaked: on another virtual
/// desktop, or by its app), so that its presents aren't composed.
fn cloaked(hwnd: HWND) -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    let mut cloaked = 0u32;
    // SAFETY: Writes a u32 into a local of that size.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
}

/// Why Direct3D removed `device`'s device, if it did (None off Direct3D 12).
pub(crate) fn removed(device: &wgpu::Device) -> Option<String> {
    // SAFETY: Reads the raw device's removal state only; the guard is
    // dropped before wgpu is called again.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }?;
    unsafe { hal.raw_device().GetDeviceRemovedReason() }
        .err()
        .map(|error| error.to_string())
}

/// A buffer of the swap chain, as wgpu draws into and reads it.
pub(crate) struct Buffer {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    /// Reading it to bring another buffer up to date (copy_offset.wgsl).
    pub copy_source: std::cell::OnceCell<wgpu::BindGroup>,
}

/// Looks now and then at whether a presented buffer comes back as it was
/// given: strips of one are copied as it is presented, and again before the
/// next frame draws into it, and compared once the GPU is done with both.
/// Nothing in zgx draws into a buffer between the two, and flip-sequential
/// buffers keep what they held.
#[derive(Default)]
pub(crate) struct Watch {
    look: Option<Look>,
    /// Looks taken, and when the next one is.
    looks: u32,
    next: Option<std::time::Instant>,
}
struct Look {
    index: usize,
    /// The frame the buffer was presented with.
    frame: u64,
    strips: [wgpu::Origin3d; STRIPS],
    size: wgpu::Extent3d,
    given: wgpu::Buffer,
    /// What came back, once copied, and how many of the two can be read.
    back: Option<(wgpu::Buffer, std::sync::Arc<std::sync::atomic::AtomicU32>)>,
}
/// Strips a look compares, each `STRIP` pixels wide and as high as the
/// window: they cross text and icons wherever the window has them. Further
/// looks take others.
const STRIPS: usize = 4;
/// Its rows are the 256 bytes a copy's rows are a multiple of.
const STRIP: u32 = 64;
/// Between looks, only while frames are presented: often for a window's first
/// ones, then rarely, for a filter turned on later.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
const LOOK_LATER: std::time::Duration = std::time::Duration::from_secs(30);
const FIRST_LOOKS: u32 = 15;

impl Watch {
    /// The buffers go (a resize): what was copied of one says nothing.
    pub fn forget(&mut self) {
        self.look = None;
    }
    /// Buffer `index` is about to be presented with `frame`, all of it drawn
    /// by what `encoder` has so far.
    pub fn given(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        index: usize,
        frame: u64,
    ) {
        let now = std::time::Instant::now();
        let (width, height) = (texture.width(), texture.height());
        if self.look.is_some() || self.next.is_some_and(|next| now < next) || width < STRIP {
            return;
        }
        let every = if self.looks < FIRST_LOOKS {
            LOOK_EVERY
        } else {
            LOOK_LATER
        };
        self.next = Some(now + every);
        // Spread over the width, other places each time.
        let strips = std::array::from_fn(|i| {
            let at = f64::from(self.looks) * STRIPS as f64 + i as f64;
            let x = (at * 0.618_033_988_75).fract() * f64::from(width - STRIP);
            wgpu::Origin3d {
                x: x as u32,
                y: 0,
                z: 0,
            }
        });
        self.looks = self.looks.saturating_add(1);
        let size = wgpu::Extent3d {
            width: STRIP,
            height,
            depth_or_array_layers: 1,
        };
        self.look = Some(Look {
            index,
            frame,
            strips,
            size,
            given: copy_strips(device, encoder, texture, &strips, size),
            back: None,
        });
    }
    /// The next frame draws into buffer `index`, holding `held`, and hasn't
    /// yet.
    pub fn back(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        index: usize,
        held: Option<u64>,
    ) {
        use std::sync::atomic::Ordering;
        let Some(look) = &mut self.look else {
            return;
        };
        if let Some((back, ready)) = &look.back {
            if ready.load(Ordering::Acquire) < 2 {
                return;
            }
            let altered = *look.given.get_mapped_range(..) != *back.get_mapped_range(..);
            self.look = None;
            if altered && !ALTERED.swap(true, Ordering::Relaxed) {
                eprintln!("zgx: a presented buffer came back with other pixels than it was given");
            }
            return;
        }
        if look.index != index {
            return;
        }
        if held != Some(look.frame) {
            self.look = None;
            return;
        }
        // `ZGX_DXGI_FILTER=1`: a filter stood in for (tests/present_altered.rs).
        if zgx::env::var_os("ZGX_DXGI_FILTER").is_some() {
            let size = wgpu::Extent3d {
                width: texture.width(),
                height: 1,
                depth_or_array_layers: 1,
            };
            queue.write_texture(
                texture.as_image_copy(),
                &vec![0x5a; size.width as usize * 4],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size.width * 4),
                    rows_per_image: None,
                },
                size,
            );
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        let back = copy_strips(device, &mut encoder, texture, &look.strips, look.size);
        queue.submit([encoder.finish()]);
        let ready = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        for buffer in [&look.given, &back] {
            let ready = ready.clone();
            // Failed, the two are never both ready: this look says nothing,
            // and the renderer is being made again.
            buffer.map_async(wgpu::MapMode::Read, .., move |mapped| {
                if mapped.is_ok() {
                    ready.fetch_add(1, Ordering::Release);
                }
            });
        }
        look.back = Some((back, ready));
    }
}
/// `strips` of `texture`, each `size`, one after another in a buffer to read.
fn copy_strips(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    strips: &[wgpu::Origin3d; STRIPS],
    size: wgpu::Extent3d,
) -> wgpu::Buffer {
    // Copies start at multiples of 512 bytes.
    let strip = u64::from(STRIP * 4 * size.height).next_multiple_of(512);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("presented strips"),
        size: strip * STRIPS as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    for (i, &origin) in strips.iter().enumerate() {
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                origin,
                ..texture.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: strip * i as u64,
                    bytes_per_row: Some(STRIP * 4),
                    rows_per_image: None,
                },
            },
            size,
        );
    }
    buffer
}

/// What a swap chain presents on: wgpu's Direct3D 12 queue, or (d3d11_frame.rs)
/// a Direct3D 11 device.
enum Owner {
    /// wgpu's queue, which the swap chain presents on, and its device.
    D3d12 {
        queue: ID3D12CommandQueue,
        raw: ID3D12Device,
    },
    /// Direct3D 11 rotates a flip-model swap chain's buffers under their
    /// names: buffer 0 is always the one to draw, and of two, buffer 1 the
    /// one shown. `presents` counts them, standing in for Direct3D 12's
    /// buffer index (`current`); `views` are the two buffers', made with
    /// `buffers`.
    #[cfg(d3d11)]
    D3d11 {
        device: std::rc::Rc<crate::d3d11_frame::Device>,
        views: std::cell::RefCell<Option<[crate::d3d11_frame::Surface; 2]>>,
        presents: std::cell::Cell<usize>,
    },
}

impl Owner {
    /// `what` failed with `error`: a lost device when Direct3D says this one
    /// was removed (a driver timeout, TDR, or reset), or the error is one a
    /// removal returns, so the host makes a new renderer rather than closing
    /// the app. The swap chain sees a removal first: wgpu's own device-lost
    /// callback fires only at its next fence check.
    fn failure(&self, what: &str, error: windows::core::Error) -> GpuError {
        // SAFETY: Reads the device's removal state.
        let removed = match self {
            Self::D3d12 { raw, .. } => unsafe { raw.GetDeviceRemovedReason() },
            #[cfg(d3d11)]
            Self::D3d11 { device, .. } => unsafe { device.device.GetDeviceRemovedReason() },
        }
        .is_err();
        let lost = removed
            || [
                DXGI_ERROR_DEVICE_REMOVED,
                DXGI_ERROR_DEVICE_RESET,
                DXGI_ERROR_DEVICE_HUNG,
                DXGI_ERROR_DRIVER_INTERNAL_ERROR,
            ]
            .contains(&error.code());
        // The renderer made next draws with Direct3D 12.
        #[cfg(d3d11)]
        if let (true, Self::D3d11 { .. }) = (lost, self) {
            crate::d3d11_frame::give_up(
                &format!("Direct3D 11 lost its device ({what}: {error})"),
                true,
            );
        }
        if lost {
            GpuError::device_lost(&format!("{what}: {error}"))
        } else {
            GpuError(format!("{what}: {error}"))
        }
    }
}

/// Where a swap chain shows.
#[derive(Clone)]
pub(crate) enum Shown {
    /// Through a visual of its own over this window.
    Window(HWND),
    /// As the content of a visual of the caller's, whose device commits it
    /// (composition.rs): with Direct3D 12 wgpu's swap chain is that.
    #[cfg(all(d3d11, feature = "composition"))]
    Visual(IDCompositionVisual, IDCompositionDevice),
}

impl Shown {
    /// Whether DWM keeps its window out of sight (`cloaked`).
    fn cloaked(&self) -> bool {
        match self {
            Self::Window(hwnd) => cloaked(*hwnd),
            #[cfg(all(d3d11, feature = "composition"))]
            Self::Visual(..) => false,
        }
    }
}

/// The window's swap chain and the composition visual showing it.
pub(crate) struct Chain {
    owner: Owner,
    shown: Shown,
    swap_chain: IDXGISwapChain3,
    /// Signalled when a frame may start without queueing more than
    /// `LATENCY` frames ahead of the compositor.
    waitable: HANDLE,
    /// No buffer presented since it was made or resized, or the last present
    /// was occluded or failed: a present must cover all of it.
    whole: bool,
    /// The dirty rectangles of recent presents the compositor may not have
    /// shown yet, by present count; None for one presented whole
    /// (`unseen_rects`).
    unseen: std::collections::VecDeque<(u32, Option<Vec<RECT>>)>,
    /// Its buffers were handed out (`buffers`): a new size needs `resize`.
    wrapped: bool,
    /// Made with alpha (`new`'s `transparent`), to be made again alike.
    transparent: bool,
    /// Until the compositor reports a present of it shown (`never_shown`):
    /// presents made while the window could be seen, and when the first was.
    unshown: Option<(u32, Option<std::time::Instant>)>,
    /// Frames start without waiting for the compositor (`wait`): the plane
    /// drawn after a window whose own swap chain waited already
    /// (`GpuRenderer::present_unthrottled`).
    pub unthrottled: bool,
    // Kept alive while the swap chain is shown over a window.
    _composed: Option<(
        IDCompositionVisual,
        IDCompositionTarget,
        IDCompositionDevice,
    )>,
    /// Last, so it goes after the raw objects above: when it is the last of
    /// its device, wgpu unloads Direct3D with it, and releasing them after
    /// that calls code that is no longer there.
    device: wgpu::Device,
}

impl Chain {
    /// A swap chain `width` by `height` for `hwnd`, opaque unless
    /// `transparent`, on `device`'s queue.
    pub fn new(
        device: &wgpu::Device,
        hwnd: HWND,
        width: u32,
        height: u32,
        transparent: bool,
    ) -> Result<Self, GpuError> {
        // SAFETY: Reads the raw queue and device only; the guard is dropped before wgpu is
        // called again.
        let (queue, raw) = {
            let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }
                .ok_or_else(|| GpuError("not a Direct3D 12 device".into()))?;
            (hal.raw_queue().clone(), hal.raw_device().clone())
        };
        let creator: IUnknown = queue
            .cast()
            .map_err(|e| GpuError(format!("IUnknown: {e}")))?;
        Self::compose(
            device,
            Owner::D3d12 { queue, raw },
            &creator,
            Shown::Window(hwnd),
            width,
            height,
            transparent,
        )
    }
    /// `new` on a Direct3D 11 device (d3d11_frame.rs); `device` is wgpu's
    /// no-op one, which the buffers' handles are made on.
    #[cfg(d3d11)]
    pub fn new_d3d11(
        device: &wgpu::Device,
        d3d11: &std::rc::Rc<crate::d3d11_frame::Device>,
        shown: Shown,
        width: u32,
        height: u32,
        transparent: bool,
    ) -> Result<Self, GpuError> {
        let creator: IUnknown = d3d11
            .device
            .cast()
            .map_err(|e| GpuError(format!("IUnknown: {e}")))?;
        let owner = Owner::D3d11 {
            device: d3d11.clone(),
            views: Default::default(),
            presents: Default::default(),
        };
        Self::compose(device, owner, &creator, shown, width, height, transparent)
    }
    /// The swap chain made by `creator` (a queue or device of `owner`'s),
    /// shown as `shown` says.
    fn compose(
        device: &wgpu::Device,
        owner: Owner,
        creator: &IUnknown,
        shown: Shown,
        width: u32,
        height: u32,
        transparent: bool,
    ) -> Result<Self, GpuError> {
        let fail = |what: &str, error: windows::core::Error| owner.failure(what, error);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT | DXGI_USAGE_SHADER_INPUT,
            BufferCount: BUFFERS,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: if transparent {
                DXGI_ALPHA_MODE_PREMULTIPLIED
            } else {
                DXGI_ALPHA_MODE_IGNORE
            },
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
        };
        // SAFETY: Plain DXGI and DirectComposition calls on objects made
        // here; `shown` is the live window or visual the renderer presents to.
        unsafe {
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))
                .map_err(|e| fail("CreateDXGIFactory2", e))?;
            let swap_chain: IDXGISwapChain3 = factory
                .CreateSwapChainForComposition(creator, &desc, None)
                .map_err(|e| fail("CreateSwapChainForComposition", e))?
                .cast()
                .map_err(|e| fail("IDXGISwapChain3", e))?;
            let chain2: IDXGISwapChain2 =
                swap_chain.cast().map_err(|e| fail("IDXGISwapChain2", e))?;
            chain2
                .SetMaximumFrameLatency(LATENCY)
                .map_err(|e| fail("SetMaximumFrameLatency", e))?;
            let waitable = chain2.GetFrameLatencyWaitableObject();
            let composed = match &shown {
                Shown::Window(hwnd) => {
                    let dcomp: IDCompositionDevice = DCompositionCreateDevice(None)
                        .map_err(|e| fail("DCompositionCreateDevice", e))?;
                    let target = dcomp
                        .CreateTargetForHwnd(*hwnd, false)
                        .map_err(|e| fail("CreateTargetForHwnd", e))?;
                    let visual = dcomp.CreateVisual().map_err(|e| fail("CreateVisual", e))?;
                    visual
                        .SetContent(&swap_chain)
                        .map_err(|e| fail("SetContent", e))?;
                    target.SetRoot(&visual).map_err(|e| fail("SetRoot", e))?;
                    dcomp.Commit().map_err(|e| fail("Commit", e))?;
                    Some((visual, target, dcomp))
                }
                #[cfg(all(d3d11, feature = "composition"))]
                Shown::Visual(visual, device) => {
                    visual
                        .SetContent(&swap_chain)
                        .map_err(|e| fail("SetContent", e))?;
                    device.Commit().map_err(|e| fail("Commit", e))?;
                    None
                }
            };
            Ok(Self {
                device: device.clone(),
                owner,
                swap_chain,
                waitable,
                whole: true,
                unseen: Default::default(),
                wrapped: false,
                transparent,
                // (A caller's visual may be out of its tree, showing nothing.)
                unshown: composed.is_some().then_some((0, None)),
                unthrottled: false,
                shown,
                _composed: composed,
            })
        }
    }
    /// The swap chain's buffers, `width` by `height`, wrapped as wgpu
    /// textures. `release` them before `resize`, `remade` and the chain's
    /// drop.
    pub fn buffers(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<Vec<Buffer>, GpuError> {
        let mut buffers = Vec::new();
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // Direct3D 11: views of buffers 0 and 1 (see `Owner::D3d11`), and
        // handles of the shell's standing for them.
        #[cfg(d3d11)]
        if let Owner::D3d11 {
            device: d3d11,
            views,
            ..
        } = &self.owner
        {
            let surface = |index: u32| {
                // SAFETY: A buffer of the swap chain, released before it
                // resizes or goes (`release`).
                let texture = unsafe { self.swap_chain.GetBuffer(index) }
                    .map_err(|e| self.owner.failure(&format!("swap chain buffer {index}"), e))?;
                // Buffer 1 and on are read-only: sampled alone.
                crate::d3d11_frame::Surface::of(&d3d11.device, texture, index == 0, true)
            };
            *views.borrow_mut() = Some([surface(0)?, surface(1)?]);
            for _ in 0..BUFFERS {
                let texture = crate::texture(device, width, height, "window buffer");
                let view = texture.create_view(&Default::default());
                buffers.push(Buffer {
                    texture,
                    view,
                    copy_source: Default::default(),
                });
            }
            self.wrapped = true;
            return Ok(buffers);
        }
        for index in 0..BUFFERS {
            // SAFETY: A buffer of the swap chain, which outlives the wrapper:
            // its owner releases the wrappers before `resize` and the chain.
            let resource: ID3D12Resource = unsafe { self.swap_chain.GetBuffer(index) }
                .map_err(|e| self.owner.failure(&format!("swap chain buffer {index}"), e))?;
            // SAFETY: The swap chain made this texture in `FORMAT`, this size,
            // one mip level and sample, usable as a render target and read by
            // shaders (`DXGI_USAGE_SHADER_INPUT`) and copies. wgpu takes it as
            // initialized: a buffer not yet drawn is caught up whole
            // (`begin_layer_frame`) before it shows.
            let texture = unsafe {
                let raw = wgpu::hal::dx12::Device::texture_from_raw(
                    resource,
                    FORMAT,
                    wgpu::TextureDimension::D2,
                    size,
                    1,
                    1,
                );
                device.create_texture_from_hal::<wgpu::hal::api::Dx12>(
                    raw,
                    &wgpu::TextureDescriptor {
                        label: Some("window buffer"),
                        size,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING
                            | wgpu::TextureUsages::COPY_SRC
                            | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    },
                )
            };
            let view = texture.create_view(&Default::default());
            buffers.push(Buffer {
                texture,
                view,
                copy_source: Default::default(),
            });
        }
        self.wrapped = true;
        Ok(buffers)
    }
    /// Whether `buffers` were handed out at the current size.
    pub fn buffers_made(&self) -> bool {
        self.wrapped
    }
    /// Let go of `buffers`, the wrappers of this chain's buffers, before it
    /// resizes or goes. Each is destroyed, its views and bind groups with
    /// it, and freed once the GPU has finished with it, now: wgpu frees a
    /// texture merely dropped at its next upkeep, which can come after the
    /// swap chain went, and Direct3D (as Windows Server's is) raises an
    /// exception that ends the process when a buffer is released after its
    /// swap chain.
    pub fn release(&self, buffers: impl IntoIterator<Item = Buffer>) {
        for buffer in buffers {
            buffer.texture.destroy();
        }
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        // Direct3D 11: the views go, and the context lets go of whatever
        // it still binds of them.
        #[cfg(d3d11)]
        if let Owner::D3d11 { device, views, .. } = &self.owner {
            views.borrow_mut().take();
            // SAFETY: Unbinds everything; each frame binds what it draws with.
            unsafe { device.context.ClearState() };
            device.wait_idle();
        }
    }
    /// Direct3D 11: the views of the buffer to draw and the one shown
    /// (`Owner::D3d11`), once `buffers` made them.
    #[cfg(d3d11)]
    pub fn d3d11_views(&self) -> Option<std::cell::Ref<'_, [crate::d3d11_frame::Surface; 2]>> {
        let Owner::D3d11 { views, .. } = &self.owner else {
            return None;
        };
        std::cell::Ref::filter_map(views.borrow(), Option::as_ref).ok()
    }
    /// Resize the buffers, once every wrapper of them was `release`d; take
    /// the new ones from `buffers`.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), GpuError> {
        self.wait_idle();
        // SAFETY: No reference to the old buffers remains (`release`).
        unsafe {
            self.swap_chain.ResizeBuffers(
                BUFFERS,
                width,
                height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0),
            )
        }
        .map_err(|e| self.owner.failure("ResizeBuffers", e))?;
        self.whole = true;
        self.unseen.clear();
        #[cfg(d3d11)]
        if let Owner::D3d11 { presents, .. } = &self.owner {
            presents.set(0);
        }
        Ok(())
    }
    /// The buffer the next frame draws into.
    pub fn current(&self) -> usize {
        #[cfg(d3d11)]
        if let Owner::D3d11 { presents, .. } = &self.owner {
            return presents.get() % BUFFERS as usize;
        }
        // SAFETY: Reads the swap chain's index.
        unsafe { self.swap_chain.GetCurrentBackBufferIndex() as usize }
    }
    /// Wait, up to `timeout_ms`, until a frame may start without queueing
    /// too far ahead of the compositor. False on a timeout.
    pub fn wait(&self, timeout_ms: u32) -> bool {
        if self.unthrottled {
            return true;
        }
        // SAFETY: The swap chain's own waitable handle, alive with it.
        unsafe { WaitForSingleObjectEx(self.waitable, timeout_ms, true) == WAIT_OBJECT_0 }
    }
    /// Present the current buffer, `dirty` (physical pixels) the regions this
    /// frame changed (all of it before a buffer was first shown). False when
    /// the window can't be seen (minimized, or its display off).
    pub fn present(&mut self, dirty: &[Scissor]) -> Result<bool, GpuError> {
        let own: Vec<RECT> = dirty
            .iter()
            .filter(|(_, _, w, h)| *w > 0 && *h > 0)
            .map(|&(x, y, w, h)| RECT {
                left: x as i32,
                top: y as i32,
                right: (x + w) as i32,
                bottom: (y + h) as i32,
            })
            .collect();
        // Nothing changed: present it whole (an empty list means all of it,
        // and the frame was drawn for a reason; it is rare).
        let rects = if self.whole || *WHOLE || own.is_empty() {
            None
        } else {
            self.unseen_rects(&own)
        };
        let rects = rects.unwrap_or_default();
        let params = DXGI_PRESENT_PARAMETERS {
            DirtyRectsCount: rects.len() as u32,
            pDirtyRects: if rects.is_empty() {
                std::ptr::null_mut()
            } else {
                rects.as_ptr().cast_mut()
            },
            pScrollRect: std::ptr::null_mut(),
            pScrollOffset: std::ptr::null_mut(),
        };
        #[cfg(d3d11)]
        if let Owner::D3d11 { presents, .. } = &self.owner
            && crate::d3d11_frame::LOSE.is_some_and(|after| presents.get() as u32 >= after)
        {
            return Err(self
                .owner
                .failure("Present1", DXGI_ERROR_DEVICE_REMOVED.into()));
        }
        // SAFETY: `params` points at `rects`, alive across the call; sync
        // interval 0: a present replaces one the compositor has not taken.
        let result = unsafe { self.swap_chain.Present1(0, DXGI_PRESENT(0), &params) };
        if let Err(error) = result.ok() {
            // Whatever the compositor took of it, the next present is whole.
            self.whole = true;
            self.unseen.clear();
            return Err(self.owner.failure("Present1", error));
        }
        let occluded = result == DXGI_STATUS_OCCLUDED;
        #[cfg(d3d11)]
        if let Owner::D3d11 { presents, .. } = &self.owner {
            presents.set(presents.get() + 1);
        }
        // Occluded, the compositor may not have taken this present's dirty
        // rectangles (a minimized or covered window, a display asleep): the
        // first present seen again is whole, so nothing it holds of the
        // window is left from before.
        self.whole = occluded;
        // SAFETY: Reads the swap chain's count of presents, this one's.
        match unsafe { self.swap_chain.GetLastPresentCount() } {
            Ok(count) if !occluded => {
                // Its own rectangles (the earlier ones are on record), or
                // None when it was presented whole.
                self.unseen
                    .push_back((count, (!rects.is_empty()).then_some(own)));
                if self.unseen.len() > UNSEEN_KEPT {
                    self.unseen.pop_front();
                }
            }
            _ => self.unseen.clear(),
        }
        if !occluded {
            self.note_shown();
        }
        Ok(!occluded)
    }
    /// After a present the window could be seen for: whether the compositor
    /// has shown any of this swap chain's presents yet.
    fn note_shown(&mut self) {
        let Some((count, first)) = &mut self.unshown else {
            return;
        };
        let mut stats = windows::Win32::Graphics::Dxgi::DXGI_FRAME_STATISTICS::default();
        // SAFETY: Reads the swap chain's statistics into a local; they fail
        // until a present has shown.
        let shown = NEVER_SHOWN.map_or_else(
            || {
                unsafe { self.swap_chain.GetFrameStatistics(&mut stats) }.is_ok()
                    && stats.PresentCount > 0
            },
            |never| !never,
        );
        if shown {
            self.unshown = None;
        } else if !self.shown.cloaked() {
            *count += 1;
            first.get_or_insert_with(std::time::Instant::now);
        }
    }
    /// Presents the window could be seen for, and how long since the first,
    /// while the compositor has shown none of them: its visual isn't reaching
    /// the screen (the window keeps its background colour, whatever is
    /// presented or however it is resized). None once one has shown; no time
    /// while the window is cloaked or nothing was presented yet.
    pub fn never_shown(&mut self) -> Option<(u32, std::time::Duration)> {
        self.unshown?;
        // Shown since the last present (an idle window presents no more)?
        let mut stats = windows::Win32::Graphics::Dxgi::DXGI_FRAME_STATISTICS::default();
        // SAFETY: As in `note_shown`.
        if NEVER_SHOWN.is_none()
            && unsafe { self.swap_chain.GetFrameStatistics(&mut stats) }.is_ok()
            && stats.PresentCount > 0
        {
            self.unshown = None;
            return None;
        }
        let (count, first) = self.unshown?;
        // Cloaked, or nothing presented yet: no time counts.
        let since = match first {
            Some(first) if !self.shown.cloaked() => first.elapsed(),
            _ => std::time::Duration::ZERO,
        };
        Some((count, since))
    }
    /// The compositor shows its presents, by another way of telling than the
    /// statistics `never_shown` asks (which fail for good on some PCs).
    pub fn seen(&mut self) {
        self.unshown = None;
    }
    /// What the statistics `never_shown` asks answer, for its message.
    pub fn statistics(&self) -> String {
        let mut stats = windows::Win32::Graphics::Dxgi::DXGI_FRAME_STATISTICS::default();
        // SAFETY: As in `note_shown`.
        match unsafe { self.swap_chain.GetFrameStatistics(&mut stats) } {
            Ok(()) => format!("{} presents shown", stats.PresentCount),
            Err(error) => format!("none, {:#010x}", error.code().0),
        }
    }
    /// Whether the window still can't be seen, asked without presenting
    /// (`DXGI_PRESENT_TEST`, what DXGI gives a window that stopped drawing on
    /// an occluded present to find when to start again). None when the test
    /// itself failed.
    pub fn occluded(&self) -> Option<bool> {
        // SAFETY: A test present shows nothing and changes no buffer.
        let result = unsafe { self.swap_chain.Present(0, DXGI_PRESENT_TEST) };
        if result.is_err() {
            return None;
        }
        Some(result == DXGI_STATUS_OCCLUDED)
    }
    /// The dirty rectangles for a present that changed `own`: those and the
    /// rectangles of every earlier present the compositor has not shown yet.
    /// None (present it whole) when that is not known.
    ///
    /// At sync interval 0, a present the compositor has not taken by its
    /// next refresh is replaced by the one after it: scrolling Settings fast
    /// on an RTX 4070 Ti SUPER, a third of the presents were never shown, up
    /// to six in a row. A compositor that takes of the window only the shown
    /// present's dirty rectangles keeps whatever a replaced one changed as
    /// it last had it; that one showed the window right regardless, but a
    /// tester's showed rows scrolled away staying on screen and card edges
    /// repeating down the view while Settings scrolled, as this would.
    fn unseen_rects(&mut self, own: &[RECT]) -> Option<Vec<RECT>> {
        let mut stats = windows::Win32::Graphics::Dxgi::DXGI_FRAME_STATISTICS::default();
        // SAFETY: Reads the swap chain's statistics into a local, and its
        // count of presents. Both fail until a present has shown.
        let (shown, last) = unsafe {
            self.swap_chain.GetFrameStatistics(&mut stats).ok()?;
            (
                stats.PresentCount,
                self.swap_chain.GetLastPresentCount().ok()?,
            )
        };
        // Presents after the one last shown: each must be on record.
        self.unseen
            .retain(|(count, _)| (count.wrapping_sub(shown) as i32) > 0);
        let pending = last.wrapping_sub(shown) as usize;
        if pending > UNSEEN_KEPT || self.unseen.len() != pending {
            return None;
        }
        let mut rects = own.to_vec();
        for (_, unseen) in &self.unseen {
            rects.extend_from_slice(unseen.as_deref()?);
        }
        (rects.len() <= MAX_DIRTY_RECTS).then_some(rects)
    }
    /// The chain made again, opaque unless `transparent`, the size it was,
    /// once every wrapper of its buffers was `release`d. The old one, and
    /// the window's composition target with it, go first.
    pub fn remade(self, transparent: bool) -> Result<Self, GpuError> {
        // SAFETY: Reads the swap chain's description.
        let desc =
            unsafe { self.swap_chain.GetDesc1() }.map_err(|e| self.owner.failure("GetDesc1", e))?;
        self.again(desc.Width, desc.Height, transparent)
    }
    /// `remade` at another size.
    fn again(self, width: u32, height: u32, transparent: bool) -> Result<Self, GpuError> {
        let (device, shown, unthrottled) =
            (self.device.clone(), self.shown.clone(), self.unthrottled);
        #[cfg(d3d11)]
        if let Owner::D3d11 { device: d3d11, .. } = &self.owner {
            let d3d11 = d3d11.clone();
            drop(self);
            let mut chain = Self::new_d3d11(&device, &d3d11, shown, width, height, transparent)?;
            chain.unthrottled = unthrottled;
            return Ok(chain);
        }
        drop(self);
        #[allow(irrefutable_let_patterns)] // (without `composition`)
        let Shown::Window(hwnd) = shown else {
            unreachable!("wgpu's swap chain presents to a caller's visual with Direct3D 12")
        };
        let mut chain = Self::new(&device, hwnd, width, height, transparent)?;
        chain.unthrottled = unthrottled;
        Ok(chain)
    }
    /// Resize the buffers as `resize` does, or, when the swap chain refuses
    /// (DXGI_ERROR_INVALID_CALL: something still holds one of its buffers),
    /// make it again at the new size, as it was, rather than fail every
    /// frame after. Seen once leaving fullscreen after the device had been
    /// lost and the renderer made again (a driver update), which closed the
    /// app. A lost device still fails.
    pub fn resized(mut self, width: u32, height: u32) -> Result<Self, GpuError> {
        match self.resize(width, height) {
            Ok(()) => Ok(self),
            Err(error) if !error.is_device_lost() => {
                eprintln!("zgx: {error}; making the window's swap chain again");
                let transparent = self.transparent;
                self.again(width, height, transparent)
            }
            Err(error) => Err(error),
        }
    }
    /// Wait until the queue has run all it was given, presents included:
    /// wgpu waits for its own submissions alone, and a swap chain resized or
    /// released while a present of it is still queued raises an exception
    /// that ends the process on Windows Server's Direct3D (CI's runners).
    /// wgpu waits likewise for its own (`wait_for_present_queue_idle`).
    fn wait_idle(&self) {
        let (queue, raw) = match &self.owner {
            Owner::D3d12 { queue, raw } => (queue, raw),
            #[cfg(d3d11)]
            Owner::D3d11 { device, .. } => return device.wait_idle(),
        };
        // SAFETY: A fence of our own, signalled on wgpu's queue; a null
        // event makes SetEventOnCompletion wait until it is reached.
        unsafe {
            let Ok(fence) = raw.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) else {
                return;
            };
            if queue.Signal(&fence, 1).is_ok() && fence.GetCompletedValue() < 1 {
                let _ = fence.SetEventOnCompletion(1, HANDLE::default());
            }
        }
    }
    /// For `ZGX_PRESENT_LOG`'s frame statistics.
    pub fn swap_chain(&self) -> &IDXGISwapChain3 {
        &self.swap_chain
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        self.wait_idle();
        // SAFETY: The swap chain's waitable, closed once.
        let _ = unsafe { CloseHandle(self.waitable) };
    }
}
