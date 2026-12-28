//! Per-frame vertex uploads (and the backdrop filters' records after them)
//! without GPU copies on unified-memory adapters.
//!
//! A copy (a Metal blit encoder) every frame costs an encoder switch and keeps
//! the driver's blit machinery (~110 MB on Apple GPUs) resident while anything
//! animates. With `MAPPABLE_PRIMARY_BUFFERS` the CPU writes vertex buffers
//! directly; each buffer is remapped once the GPU has finished reading it.
//! On macOS the buffers are shared memory the CPU writes in place, never
//! mapped through wgpu: mapping and unmapping one each frame cost more than
//! writing it. Direct3D 12 does the same with its upload heap, which may stay
//! mapped while the GPU reads it: each buffer is mapped once, for good (a
//! frame's Map, Unmap and wgpu's transitions out of and back into mapping
//! cost NVIDIA's driver and wgpu some 40 K cycles).
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// Buffers kept for reuse; more are only allocated while all are in flight.
const RING: usize = 4;
const MIN_BYTES: u64 = 4096;

struct Slot {
    buffer: wgpu::Buffer,
    capacity: u64,
    /// The CPU may write the buffer: mapped, or (written in place) the GPU
    /// has finished the submission that read it. Its own for each time the
    /// buffer is written (`Slot::written`): whoever lets go of one use late,
    /// or twice, can't let go of the next.
    mapped: Arc<AtomicBool>,
    /// Written for the coming submission; released once it completes.
    remap: bool,
    /// Written in place with a kept frame's quads first (`write_kept`):
    /// which (`KeptQuads::generation`), as of which patch, and how many
    /// bytes of them. A slot made again (grown, replaced, trimmed) holds
    /// none.
    holds: Option<(u64, u64, usize)>,
    /// macOS: the buffer's memory, written in place.
    #[cfg(target_os = "macos")]
    contents: std::ptr::NonNull<u8>,
    /// macOS: the buffer itself, for frames encoded with Metal directly.
    #[cfg(target_os = "macos")]
    metal: objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_metal::MTLBuffer>>,
    /// macOS: written for the direct frame about to be committed
    /// (`take_remap`), until `submitted_metal` says which that is.
    #[cfg(target_os = "macos")]
    taken: bool,
    /// macOS: the direct frame last committed reading it, numbered in the
    /// order they were, until it is written again.
    #[cfg(target_os = "macos")]
    reader: Option<(u64, crate::metal_frame::CommandBuffer)>,
    /// Windows: the buffer's upload-heap memory, mapped for good and written
    /// in place; None off Direct3D 12, mapped through wgpu each frame.
    #[cfg(windows)]
    contents: Option<std::ptr::NonNull<u8>>,
}
impl Slot {
    /// The buffer's memory when written in place, mapped for good.
    fn in_place(&self) -> Option<std::ptr::NonNull<u8>> {
        #[cfg(target_os = "macos")]
        return Some(self.contents);
        #[cfg(windows)]
        return self.contents;
        #[cfg(not(any(target_os = "macos", windows)))]
        None
    }
    /// It was just written, for the coming submission. A flag someone still
    /// holds for the last one (Metal's completion handler, which may run
    /// after the wait for its frame, or `metal_inflight_ready`) stays theirs:
    /// set for that frame once this one is written, it had the next write go
    /// over what the GPU had yet to draw.
    fn written(&mut self) {
        match Arc::get_mut(&mut self.mapped) {
            Some(mapped) => *mapped.get_mut() = false,
            None => self.mapped = Arc::new(AtomicBool::new(false)),
        }
        self.remap = true;
        #[cfg(target_os = "macos")]
        {
            self.reader = None;
        }
    }
}

pub(crate) struct MappedRing {
    device: wgpu::Device,
    queue: wgpu::Queue,
    slots: Vec<Slot>,
    /// The slot `write` filled last.
    last: usize,
    /// Direct frames committed so far (`Slot::reader`).
    #[cfg(target_os = "macos")]
    committed: u64,
}
/// Kept frames told apart (`KeptQuads::generation`); 0 is none.
static GENERATIONS: AtomicU64 = AtomicU64::new(1);
/// Patches a kept frame remembers the writes of (`KeptQuads`).
const CHANGES: usize = 8;
/// Draws in a row finding a kept frame as long after which its writes are
/// remembered again (`KeptQuads::drawn`).
const STEADY: u8 = 2;
/// What a kept frame's quads (lib.rs `Kept`: a window drawn whole, then
/// patched) have had written by its recent patches, so that a buffer
/// still holding them takes only what changed since (`write_kept`).
#[derive(Default)]
pub(crate) struct KeptQuads {
    /// Which kept frame: unique, or 0 for none.
    generation: u64,
    /// Patches since it was made.
    version: u64,
    /// The quads each of the `CHANGES` patches before this one wrote,
    /// oldest first.
    changes: std::collections::VecDeque<(u64, Vec<(u32, u32)>)>,
    /// And this one's (version `version`).
    writing: Vec<(u32, u32)>,
    /// Whether writes are remembered: not while its length changes from
    /// one frame drawn from it to the next (a splice mounting rows), when
    /// every buffer takes it whole anyway (`drawn`).
    tracking: bool,
    /// Its bytes when last drawn from, and how many draws in a row since
    /// found it as long.
    drawn_bytes: usize,
    steady: u8,
    /// On staging adapters, a glass frame's device buffer survives intervening
    /// frames drawn through the ordinary vertex buffer.
    staged: Option<Box<StagedQuads>>,
}

struct StagedQuads {
    buffer: wgpu::Buffer,
    held: Option<(u64, u64, usize)>,
}
impl KeptQuads {
    pub(crate) fn new() -> Self {
        Self {
            generation: GENERATIONS.fetch_add(1, Ordering::Relaxed),
            tracking: true,
            ..Default::default()
        }
    }
    /// A frame draws from it, `bytes` of its quads: writes stop being
    /// remembered when that differs from the last, and are remembered again,
    /// as a new kept frame no buffer holds, after `STEADY` draws in a row
    /// find it as long (a list mounting a row now and then keeps it off).
    pub(crate) fn drawn(&mut self, bytes: usize) {
        self.steady = match bytes == self.drawn_bytes {
            true => self.steady.saturating_add(1),
            false => 0,
        };
        self.drawn_bytes = bytes;
        if self.steady == 0 {
            self.tracking = false;
        } else if !self.tracking && self.steady >= STEADY {
            self.generation = GENERATIONS.fetch_add(1, Ordering::Relaxed);
            self.version = 0;
            self.changes.clear();
            self.writing.clear();
            self.tracking = true;
        }
    }
    pub(crate) fn staged_bytes(&self) -> usize {
        self.staged.as_ref().map_or(0, |s| s.buffer.size() as usize)
    }
    pub(crate) fn trim(&mut self) {
        self.staged = None;
    }
    /// Stage the changed instances into this kept frame's own device buffer.
    /// The encoder orders these copies before the draws that consume them.
    pub(crate) fn stage(
        &mut self,
        device: &wgpu::Device,
        belt: &mut wgpu::util::StagingBelt,
        encoder: &mut wgpu::CommandEncoder,
        bytes: &[u8],
        kept_bytes: usize,
        records: &[u8],
    ) -> (wgpu::Buffer, bool) {
        let needed = (bytes.len() + records.len()) as u64;
        let allocated = self
            .staged
            .as_ref()
            .is_none_or(|s| s.buffer.size() < needed);
        if allocated {
            self.staged = Some(Box::new(StagedQuads {
                buffer: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("kept backdrop vertices"),
                    size: needed.next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX
                        | wgpu::BufferUsages::COPY_DST
                        | wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }),
                held: None,
            }));
        }
        let staged = self.staged.as_ref().expect("allocated above");
        let buffer = staged.buffer.clone();
        // One staging copy, including the records at the end. Prefix quads
        // before the earliest patch already reside in this buffer.
        let start = staged
            .held
            .and_then(|(generation, version, len)| {
                if !self.tracking || generation != self.generation || len != kept_bytes {
                    return None;
                }
                let changed = self.since(version)?;
                Some(
                    changed
                        .map(|(at, _)| at as usize * size_of::<super::Quad>())
                        .min()
                        .unwrap_or(kept_bytes),
                )
            })
            .unwrap_or(0);
        let tail = &bytes[start..];
        if let Some(size) = wgpu::BufferSize::new((tail.len() + records.len()) as u64) {
            let mut view = belt.write_buffer(encoder, &buffer, start as u64, size);
            view.slice(..tail.len()).copy_from_slice(tail);
            view.slice(tail.len()..).copy_from_slice(records);
        }
        self.staged.as_mut().expect("allocated above").held =
            self.tracking
                .then_some((self.generation, self.version, kept_bytes));
        (buffer, allocated)
    }
    /// A patch begins: what it writes counts as one version (nothing to
    /// count while writes go unremembered).
    pub(crate) fn patch(&mut self) {
        if !self.tracking {
            return;
        }
        let mut spare = match self.changes.len() == CHANGES {
            true => self
                .changes
                .pop_front()
                .map(|(_, wrote)| wrote)
                .unwrap_or_default(),
            false => Vec::new(),
        };
        spare.clear();
        let wrote = std::mem::replace(&mut self.writing, spare);
        if self.version > 0 {
            self.changes.push_back((self.version, wrote));
        }
        self.version += 1;
    }
    /// This patch wrote quads `start..end` (one run with the last, when
    /// they meet: neighbouring items' writes copy at once).
    #[inline(always)]
    pub(crate) fn wrote(&mut self, start: u32, end: u32) {
        if !self.tracking {
            return;
        }
        match self.writing.last_mut() {
            Some(last) if last.1 == start => last.1 = end,
            _ => self.writing.push((start, end)),
        }
    }
    /// What a buffer written with its quads now holds of them, while its
    /// writes are remembered: which kept frame, as of which patch
    /// (d3d11_frame.rs's ring keeps it as `MappedRing` does).
    #[cfg(d3d11)]
    pub(crate) fn held(&self) -> Option<(u64, u64)> {
        (self.generation != 0 && self.tracking).then_some((self.generation, self.version))
    }
    /// The runs of quads written after `version`, if it is one it knows
    /// (no older than the patch before the first it remembers).
    pub(crate) fn since(&self, version: u64) -> Option<impl Iterator<Item = (u32, u32)> + '_> {
        // (The open patch's writes are remembered too.)
        let first = self
            .changes
            .front()
            .map_or(self.version, |(first, _)| *first);
        let known = first.saturating_sub(1);
        (known..=self.version).contains(&version).then(|| {
            self.changes
                .iter()
                .filter(move |(at, _)| *at > version)
                .flat_map(|(_, wrote)| wrote.iter().copied())
                .chain(
                    self.writing
                        .iter()
                        .copied()
                        .filter(move |_| self.version > version),
                )
        })
    }
}
impl MappedRing {
    pub(crate) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self {
            device: device.clone(),
            queue: queue.clone(),
            slots: Vec::new(),
            last: 0,
            #[cfg(target_os = "macos")]
            committed: 0,
        }
    }
    /// Copy `parts`, one after another, into a CPU-written vertex buffer
    /// and return it, ready for the GPU. The second value reports a new
    /// allocation.
    pub(crate) fn write_parts(&mut self, parts: &[&[u8]]) -> (wgpu::Buffer, bool) {
        let len = parts.iter().map(|part| part.len() as u64).sum::<u64>();
        let mut index = self.ready(len);
        if index.is_none() {
            // Deliver callbacks for frames the GPU has already finished.
            let _ = self.device.poll(wgpu::PollType::Poll);
            index = self.ready(len);
        }
        if index.is_none() && !self.has_room() {
            // Every buffer is in flight: wait for the GPU rather than grow.
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
            index = self.ready(len);
        }
        let allocated = index.is_none();
        let index = match index {
            Some(index) => index,
            None => {
                // Replace a too-small idle buffer instead of accumulating them.
                if let Some(small) = self
                    .slots
                    .iter()
                    .position(|slot| slot.mapped.load(Ordering::Acquire) && slot.capacity < len)
                {
                    self.slots.swap_remove(small);
                }
                let capacity = len.next_power_of_two().max(MIN_BYTES);
                self.slots.push(self.slot(capacity));
                self.slots.len() - 1
            }
        };
        let slot = &mut self.slots[index];
        if let Some(contents) = slot.in_place() {
            let mut at = 0;
            for part in parts {
                // SAFETY: `contents` is the buffer's mapped memory, alive with
                // the buffer (on macOS, with `slot.metal`), `capacity` bytes,
                // at least `len`, so every part fits from `at`; Rust holds no
                // other reference into it. The slot is ready: no submission
                // still reads it (`Slot::mapped`).
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        part.as_ptr(),
                        contents.as_ptr().add(at),
                        part.len(),
                    )
                };
                at += part.len();
            }
        } else {
            if len > 0 {
                let mut range = slot.buffer.slice(..len).get_mapped_range_mut();
                let mut at = 0;
                for part in parts {
                    range.slice(at..at + part.len()).copy_from_slice(part);
                    at += part.len();
                }
            }
            slot.buffer.unmap();
        }
        slot.written();
        slot.holds = None;
        self.last = index;
        (slot.buffer.clone(), allocated)
    }
    /// `write_parts`, where `parts[0]` begins with `kept_bytes` of kept
    /// frame `kept`'s quads (`unit` bytes each): into a ready buffer still
    /// holding them as of a patch `kept` remembers, only the quads written
    /// since and what follows them; otherwise all of it, the buffer then
    /// holding them. The buffer's bytes are those `write_parts` writes.
    pub(crate) fn write_kept(
        &mut self,
        parts: &[&[u8]],
        kept: &KeptQuads,
        kept_bytes: usize,
        unit: usize,
    ) -> (wgpu::Buffer, bool) {
        let len = parts.iter().map(|part| part.len() as u64).sum::<u64>();
        let holding = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| {
                slot.capacity >= len
                    && slot.in_place().is_some()
                    && slot.mapped.load(Ordering::Acquire)
                    && slot.holds.is_some_and(|(generation, version, bytes)| {
                        kept.generation != 0
                            && kept.tracking
                            && generation == kept.generation
                            && kept.since(version).is_some()
                            && bytes == kept_bytes
                    })
            })
            .max_by_key(|(_, slot)| slot.holds.map(|(_, version, _)| version))
            .map(|(index, _)| index);
        let (Some(index), Some(quads)) = (holding, parts.first()) else {
            let written = self.write_parts(parts);
            let slot = &mut self.slots[self.last];
            if kept.generation != 0 && kept.tracking && slot.in_place().is_some() {
                slot.holds = Some((kept.generation, kept.version, kept_bytes));
            }
            return written;
        };
        let slot = &mut self.slots[index];
        let contents = slot.in_place().expect("written in place");
        let since = slot.holds.map_or(0, |(_, version, _)| version);
        let copy = |from: usize, bytes: &[u8]| {
            // SAFETY: As `write_parts`: `contents` is the buffer's memory,
            // `capacity` bytes, at least `len`, and every write lies within
            // the parts' `len` bytes; the slot is ready (no submission
            // still reads it).
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bytes.as_ptr(),
                    contents.as_ptr().add(from),
                    bytes.len(),
                )
            };
        };
        for (start, end) in kept.since(since).expect("a version it knows") {
            let (from, to) = (start as usize * unit, end as usize * unit);
            copy(from, &quads[from..to.min(kept_bytes)]);
        }
        copy(kept_bytes, &quads[kept_bytes..]);
        let mut at = quads.len();
        for part in &parts[1..] {
            copy(at, part);
            at += part.len();
        }
        slot.written();
        slot.holds = Some((kept.generation, kept.version, kept_bytes));
        self.last = index;
        (slot.buffer.clone(), false)
    }
    /// The Metal buffer `write` filled last.
    #[cfg(target_os = "macos")]
    pub(crate) fn last_metal(&self) -> &objc2::runtime::ProtocolObject<dyn objc2_metal::MTLBuffer> {
        &self.slots[self.last].metal
    }
    /// Whether a frame can be written without waiting for one in flight: the
    /// ring can grow, or a buffer is idle (one too small is replaced).
    fn has_room(&self) -> bool {
        self.slots.len() < RING
            || (self.slots.iter()).any(|slot| slot.mapped.load(Ordering::Acquire))
    }
    /// Before writing a frame: with every buffer in flight, wait for the
    /// direct frame committed first of those reading them, and only that one.
    /// Frames after it, one the window server has yet to give a surface for
    /// among them, go on. Whether there is room now: not when no direct frame
    /// reads any (`write_parts` waits for wgpu's own).
    #[cfg(target_os = "macos")]
    pub(crate) fn make_room(&mut self) -> bool {
        use objc2_metal::{MTLCommandBuffer, MTLCommandBufferStatus};
        if self.has_room() {
            return true;
        }
        let oldest = (self.slots.iter())
            .filter_map(|slot| slot.reader.as_ref())
            .min_by_key(|(number, _)| *number);
        let Some((number, buffer)) = oldest.cloned() else {
            return false;
        };
        // (Its completion handler, on a thread of Metal's, may come later.)
        if !matches!(
            buffer.status(),
            MTLCommandBufferStatus::Completed | MTLCommandBufferStatus::Error
        ) {
            let started = std::time::Instant::now();
            buffer.waitUntilCompleted();
            zgx::profile::note(|| {
                format!(
                    "waited {:.1} ms for the GPU: every upload buffer in flight",
                    started.elapsed().as_secs_f64() * 1e3
                )
            });
        }
        for slot in &mut self.slots {
            if slot.reader.as_ref().is_some_and(|(n, _)| *n == number) {
                slot.reader = None;
                slot.mapped.store(true, Ordering::Release);
            }
        }
        true
    }
    /// Take the readiness flags of every slot written for the direct-Metal
    /// submission about to commit, so its completion handler releases them
    /// asynchronously once the GPU finishes reading them.
    #[cfg(target_os = "macos")]
    pub(crate) fn take_remap(&mut self) -> Vec<Arc<AtomicBool>> {
        let mut written = Vec::new();
        for slot in self.slots.iter_mut().filter(|slot| slot.remap) {
            slot.remap = false;
            slot.taken = true;
            written.push(slot.mapped.clone());
        }
        written
    }
    /// The direct frame reading the slots `take_remap` took is committed.
    #[cfg(target_os = "macos")]
    pub(crate) fn submitted_metal(&mut self, buffer: &crate::metal_frame::CommandBuffer) {
        self.committed += 1;
        for slot in self.slots.iter_mut().filter(|slot| slot.taken) {
            slot.taken = false;
            slot.reader = Some((self.committed, buffer.clone()));
        }
    }
    #[cfg(target_os = "macos")]
    fn slot(&self, capacity: u64) -> Slot {
        use objc2_metal::{MTLBuffer, MTLDevice, MTLResourceOptions};
        // SAFETY: The raw device only makes a buffer; nothing destroys it, and
        // the guard is dropped before wgpu is called again.
        let hal = unsafe { self.device.as_hal::<wgpu::hal::api::Metal>() }.expect("a Metal device");
        let raw = hal
            .raw_device()
            .newBufferWithLength_options(
                capacity as usize,
                MTLResourceOptions::StorageModeShared
                    | MTLResourceOptions::CPUCacheModeWriteCombined,
            )
            .expect("a shared vertex buffer");
        drop(hal);
        let contents = raw.contents().cast::<u8>();
        let metal = raw.clone();
        // SAFETY: Metal made this buffer on this device, `capacity` bytes long
        // (never zero: at least `MIN_BYTES`), usable as any buffer. wgpu takes
        // it as initialized: only bytes `write` filled are drawn from.
        let buffer = unsafe {
            let raw = wgpu::hal::metal::Device::buffer_from_raw(raw, capacity);
            self.device.create_buffer_from_hal::<wgpu::hal::api::Metal>(
                raw,
                &wgpu::BufferDescriptor {
                    label: Some("frame vertices"),
                    size: capacity,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                },
            )
        };
        Slot {
            buffer,
            capacity,
            mapped: Arc::new(AtomicBool::new(true)),
            remap: false,
            holds: None,
            contents,
            metal,
            taken: false,
            reader: None,
        }
    }
    #[cfg(not(target_os = "macos"))]
    fn slot(&self, capacity: u64) -> Slot {
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mapped frame vertices"),
            size: capacity,
            usage: wgpu::BufferUsages::MAP_WRITE
                | wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: true,
        });
        #[cfg(windows)]
        let contents = map_for_good(&self.device, &buffer, capacity);
        // Direct3D counts a resource's maps: unmapped through wgpu (which
        // takes the whole buffer as written), it stays mapped by the above.
        #[cfg(windows)]
        if contents.is_some() {
            buffer.unmap();
        }
        Slot {
            buffer,
            capacity,
            mapped: Arc::new(AtomicBool::new(true)),
            remap: false,
            holds: None,
            #[cfg(windows)]
            contents,
        }
    }
    /// Call after every submission: buffers written for it become writable
    /// again once the GPU completes it.
    pub(crate) fn submitted(&mut self) {
        let mut written = Vec::new();
        for slot in self.slots.iter_mut().filter(|slot| slot.remap) {
            slot.remap = false;
            let mapped = slot.mapped.clone();
            if slot.in_place().is_some() {
                written.push(mapped);
            } else {
                slot.buffer
                    .slice(..)
                    .map_async(wgpu::MapMode::Write, move |result| {
                        if result.is_ok() {
                            mapped.store(true, Ordering::Release);
                        }
                    });
            }
        }
        if !written.is_empty() {
            self.queue.on_submitted_work_done(move || {
                for ready in written {
                    ready.store(true, Ordering::Release);
                }
            });
        }
    }
    /// Drop buffers not in flight; in-flight ones are reused as usual.
    pub(crate) fn trim(&mut self) {
        self.slots
            .retain(|slot| !slot.mapped.load(Ordering::Acquire));
    }
    /// Buffers held.
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }
    pub(crate) fn bytes(&self) -> usize {
        self.slots.iter().map(|slot| slot.capacity as usize).sum()
    }
    /// Whether `buffer` is one of its own (not one it has let go): what a
    /// bind group made for it may still be drawn with.
    pub(crate) fn holds(&self, buffer: &wgpu::Buffer) -> bool {
        self.slots.iter().any(|slot| slot.buffer == *buffer)
    }
    fn ready(&self, len: u64) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.capacity >= len && slot.mapped.load(Ordering::Acquire))
            .min_by_key(|(_, slot)| slot.capacity)
            .map(|(index, _)| index)
    }
}

/// Windows: map `buffer` (`capacity` bytes, mapped by wgpu at creation) once
/// more through Direct3D 12, for as long as it lives; None off Direct3D 12.
#[cfg(windows)]
fn map_for_good(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    capacity: u64,
) -> Option<std::ptr::NonNull<u8>> {
    use wgpu::hal::Device as _;
    // SAFETY: The raw device and buffer only map the buffer; nothing destroys
    // either, and the guards are dropped before wgpu is called again.
    let hal_device = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }?;
    let hal_buffer = unsafe { buffer.as_hal::<wgpu::hal::api::Dx12>() }?;
    // SAFETY: A MAP_WRITE buffer lives in the upload heap, which may stay
    // mapped while the GPU reads it; mapped whole, and never unmapped: the
    // mapping ends with the buffer.
    unsafe { hal_device.map_buffer(&hal_buffer, 0..capacity) }
        .ok()
        .map(|mapping| mapping.ptr)
}

/// A small buffer filled at creation. Mapped adapters write it directly;
/// otherwise wgpu stages the contents with a copy.
pub(crate) fn init_buffer(
    device: &wgpu::Device,
    mapped: bool,
    label: &str,
    contents: &[u8],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    if !mapped {
        use wgpu::util::DeviceExt;
        return device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents,
            usage,
        });
    }
    let size = (contents.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::MAP_WRITE,
        mapped_at_creation: true,
    });
    let mut padded = contents.to_vec();
    padded.resize(size as usize, 0);
    buffer
        .slice(..)
        .get_mapped_range_mut()
        .copy_from_slice(&padded);
    buffer.unmap();
    buffer
}

/// macOS with unified memory: a sampled texture in shared memory, written by
/// the CPU in place (`write_texels`). No upload pass, so no command buffer of
/// its own: the driver keeps memory for as many command buffers as were ever
/// alive at once, for good. Made through the HAL, wgpu takes it as
/// initialized and never clears it first either. `levels`: its mip levels
/// (an image drawn smaller than it is held, `GpuRenderer::mip_image`).
#[cfg(target_os = "macos")]
pub(crate) fn shared_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    levels: u32,
    label: &str,
) -> wgpu::Texture {
    use objc2_metal::{
        MTLDevice, MTLPixelFormat, MTLStorageMode, MTLTextureDescriptor, MTLTextureType,
        MTLTextureUsage,
    };
    // SAFETY: The raw device only makes a texture; nothing destroys it, and
    // the guard is dropped before wgpu is called again.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }.expect("a Metal device");
    // SAFETY: A plain 2D texture descriptor of this size.
    let descriptor = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::BGRA8Unorm,
            width as usize,
            height as usize,
            false,
        )
    };
    descriptor.setUsage(MTLTextureUsage::ShaderRead);
    descriptor.setStorageMode(MTLStorageMode::Shared);
    // SAFETY: At most the levels a texture this size has (`mip_levels`).
    unsafe { descriptor.setMipmapLevelCount(levels as usize) };
    let metal = hal
        .raw_device()
        .newTextureWithDescriptor(&descriptor)
        .expect("a shared texture");
    drop(hal);
    // SAFETY: Metal made this texture on this device, in `FORMAT`, this size,
    // `levels` mip levels and one layer, readable by shaders as the
    // descriptor says; wgpu takes ownership of it. It takes it as initialized too: texels not
    // yet written are only ever read as pixels.
    unsafe {
        let raw = wgpu::hal::metal::Device::texture_from_raw(
            metal,
            crate::FORMAT,
            MTLTextureType::Type2D,
            1,
            levels,
            wgpu::hal::CopyExtent {
                width,
                height,
                depth: 1,
            },
        );
        device.create_texture_from_hal::<wgpu::hal::api::Metal>(
            raw,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )
    }
}

/// macOS: a texture copied into in parts and sampled straight after (a
/// backdrop reader's copy of what lies behind it), without the GPU's lossless
/// compression. On Apple GPUs draws sampling a compressed texture after a
/// blit into part of it, in order on one queue (behind a fence, even), now
/// and then read 16-pixel blocks of it as they were before the copy: cleared,
/// or the last frame's. Uncompressed, every read sees the copy. Made through
/// the HAL, wgpu takes it as initialized: the caller clears it (`written`).
#[cfg(target_os = "macos")]
pub(crate) fn uncompressed_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    label: &str,
) -> wgpu::Texture {
    use objc2_metal::{
        MTLDevice, MTLPixelFormat, MTLStorageMode, MTLTextureDescriptor, MTLTextureType,
        MTLTextureUsage,
    };
    // SAFETY: The raw device only makes a texture; nothing destroys it, and
    // the guard is dropped before wgpu is called again.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }.expect("a Metal device");
    // SAFETY: A plain 2D texture descriptor of this size.
    let descriptor = unsafe {
        MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::BGRA8Unorm,
            width.max(1) as usize,
            height.max(1) as usize,
            false,
        )
    };
    descriptor.setUsage(MTLTextureUsage::ShaderRead | MTLTextureUsage::RenderTarget);
    descriptor.setStorageMode(MTLStorageMode::Private);
    descriptor.setAllowGPUOptimizedContents(false);
    let metal = hal
        .raw_device()
        .newTextureWithDescriptor(&descriptor)
        .expect("an uncompressed texture");
    drop(hal);
    // SAFETY: Metal made this texture on this device, in `FORMAT`, this size,
    // one mip level and layer, readable by shaders and drawn into as the
    // descriptor says (copies need no usage); wgpu takes ownership of it.
    unsafe {
        let raw = wgpu::hal::metal::Device::texture_from_raw(
            metal,
            crate::FORMAT,
            MTLTextureType::Type2D,
            1,
            1,
            wgpu::hal::CopyExtent {
                width: width.max(1),
                height: height.max(1),
                depth: 1,
            },
        );
        device.create_texture_from_hal::<wgpu::hal::api::Metal>(
            raw,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: crate::FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        )
    }
}

/// Whether `texture`, made by `uncompressed_texture` or by wgpu, may be
/// compressed by the GPU.
#[cfg(target_os = "macos")]
pub(crate) fn may_compress(texture: &wgpu::Texture) -> bool {
    use objc2_metal::MTLTexture as _;
    // SAFETY: Only reads a property of the raw texture, which the guard keeps.
    let hal = unsafe { texture.as_hal::<wgpu::hal::api::Metal>() }.expect("a Metal texture");
    hal.raw_handle().allowGPUOptimizedContents()
}

/// Write premultiplied RGBA texels (reordered in place to the texture's
/// BGRA) to `(x, y, width, height)` of mip `level` of a `shared_texture`. No
/// submission may still read that region: the caller writes only cells no
/// submitted frame samples.
#[cfg(target_os = "macos")]
pub(crate) fn write_texels(
    texture: &wgpu::Texture,
    level: u32,
    (x, y, width, height): (u32, u32, u32, u32),
    rgba: &mut [u8],
) {
    use objc2_metal::{MTLOrigin, MTLRegion, MTLSize, MTLTexture};
    // Metal copies on the CPU, unchecked: these keep it in both buffers.
    assert_eq!(rgba.len() as u64, u64::from(width) * u64::from(height) * 4);
    assert!(
        level < texture.mip_level_count()
            && u64::from(x) + u64::from(width) <= u64::from((texture.width() >> level).max(1))
            && u64::from(y) + u64::from(height) <= u64::from((texture.height() >> level).max(1)),
        "texels within the texture"
    );
    // RGBA to the texture's BGRA: red and blue swapped a pixel a word.
    for pixel in rgba.as_chunks_mut::<4>().0 {
        *pixel = crate::bgra_to_rgba(u32::from_le_bytes(*pixel)).to_le_bytes();
    }
    // SAFETY: The raw texture is only written through; nothing destroys it.
    let hal = unsafe { texture.as_hal::<wgpu::hal::api::Metal>() }.expect("a Metal texture");
    let region = MTLRegion {
        origin: MTLOrigin {
            x: x as usize,
            y: y as usize,
            z: 0,
        },
        size: MTLSize {
            width: width as usize,
            height: height as usize,
            depth: 1,
        },
    };
    // SAFETY: A region within a level of a shared texture's bounds (asserted
    // above), of a BGRA8 texture, from `rgba` holding `height` rows of
    // `width * 4` bytes (asserted); the caller writes only cells no submitted
    // frame samples.
    unsafe {
        hal.raw_handle()
            .replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                region,
                level as usize,
                std::ptr::NonNull::from(&mut *rgba).cast(),
                (width * 4) as usize,
            )
    };
}

/// Copy `(x, y, width, height)` of one `shared_texture` to `to` in another,
/// on the CPU, as the texels are: what a GPU copy would do, for textures the
/// CPU writes in place (`write_texels`), which have no copy usage.
#[cfg(target_os = "macos")]
pub(crate) fn copy_texels(
    from: &wgpu::Texture,
    into: &wgpu::Texture,
    (x, y, width, height): (u32, u32, u32, u32),
    (to_x, to_y): (u32, u32),
) {
    use objc2_metal::{MTLOrigin, MTLRegion, MTLSize, MTLTexture};
    assert!(
        u64::from(x) + u64::from(width) <= u64::from(from.width())
            && u64::from(y) + u64::from(height) <= u64::from(from.height())
            && u64::from(to_x) + u64::from(width) <= u64::from(into.width())
            && u64::from(to_y) + u64::from(height) <= u64::from(into.height()),
        "texels within both textures"
    );
    let region = |x: u32, y: u32| MTLRegion {
        origin: MTLOrigin {
            x: x as usize,
            y: y as usize,
            z: 0,
        },
        size: MTLSize {
            width: width as usize,
            height: height as usize,
            depth: 1,
        },
    };
    let mut texels = vec![0_u8; (width * height * 4) as usize];
    // SAFETY: The raw textures are only read and written through; nothing
    // destroys them meanwhile.
    let from = unsafe { from.as_hal::<wgpu::hal::api::Metal>() }.expect("a Metal texture");
    // SAFETY: A region within the shared texture's bounds (asserted), of
    // BGRA8 texels, into `texels`, `height` rows of `width * 4` bytes; the
    // CPU wrote it, and no GPU work writes it.
    unsafe {
        from.raw_handle()
            .getBytes_bytesPerRow_fromRegion_mipmapLevel(
                std::ptr::NonNull::from(&mut *texels).cast(),
                (width * 4) as usize,
                region(x, y),
                0,
            )
    };
    drop(from);
    // SAFETY: as above, for the texture written: a new one no frame samples.
    let into = unsafe { into.as_hal::<wgpu::hal::api::Metal>() }.expect("a Metal texture");
    // SAFETY: A region within its bounds (asserted), from `texels`.
    unsafe {
        into.raw_handle()
            .replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                region(to_x, to_y),
                0,
                std::ptr::NonNull::from(&mut *texels).cast(),
                (width * 4) as usize,
            )
    };
}

/// Texture writes queued while building a frame: glyph cells, images and
/// rasterized canvases. A render pass per target texture draws them from a
/// CPU-mapped buffer, so uploads never open a transfer encoder.
/// Staging capacity kept between frames: steady glyph uploads fit it.
const STAGING_KEEP: usize = 256 * 1024;
#[derive(Default)]
pub(crate) struct TextureUploads {
    /// Per target: its texture and `[x, y, width, height]`, `[offset, 0, 0, 0]` pairs.
    targets: Vec<(wgpu::Texture, Vec<[u32; 4]>)>,
    pixels: Vec<u8>,
    pipeline: Option<wgpu::RenderPipeline>,
}
impl TextureUploads {
    /// Queue premultiplied RGBA8 texels for `(x, y, width, height)` of `target`.
    /// The queue keeps `target` alive until it is written.
    pub(crate) fn push(
        &mut self,
        target: &wgpu::Texture,
        (x, y, width, height): (u32, u32, u32, u32),
        rgba: &[u8],
    ) {
        debug_assert_eq!(rgba.len(), (width * height * 4) as usize);
        let offset = (self.pixels.len() / 4) as u32;
        self.pixels.extend_from_slice(rgba);
        let rects = match self
            .targets
            .iter_mut()
            .find(|(texture, _)| texture == target)
        {
            Some((_, rects)) => rects,
            None => {
                self.targets.push((target.clone(), Vec::new()));
                &mut self.targets.last_mut().expect("just pushed").1
            }
        };
        rects.push([x, y, width, height]);
        rects.push([offset, 0, 0, 0]);
    }
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }
    /// Record every queued write; returns the number of regions written.
    pub(crate) fn encode(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> usize {
        if self.targets.is_empty() {
            return 0;
        }
        let format = self.targets[0].0.format();
        let pipeline = self.pipeline.get_or_insert_with(|| {
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("texture upload"),
                source: wgpu::ShaderSource::Wgsl(wgsl!("texture_upload.wgsl").into()),
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("texture upload"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: crate::QUAD_STRIP,
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        let storage = wgpu::BufferUsages::STORAGE;
        let pixels = init_buffer(device, true, "texture upload pixels", &self.pixels, storage);
        let mut written = 0;
        for (texture, rects) in self.targets.drain(..) {
            debug_assert_eq!(texture.format(), format, "one upload pipeline format");
            let count = rects.len() / 2;
            written += count;
            // The shader maps texel rects to clip space with one size, so the
            // header carries both dimensions.
            let mut header = Vec::with_capacity(rects.len() + 1);
            header.push([texture.width(), texture.height(), 0, 0]);
            header.extend_from_slice(&rects);
            let rects = init_buffer(
                device,
                true,
                "texture upload rects",
                bytemuck::cast_slice(&header),
                storage,
            );
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("texture upload"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: rects.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: pixels.as_entire_binding(),
                    },
                ],
            });
            // Level 0 only: a render pass can't target a view of several
            // levels, and wgpu would reject the whole encoder, the glyph
            // atlas's writes too.
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                mip_level_count: Some(1),
                ..Default::default()
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("texture upload"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..4, 0..count as u32);
        }
        // A burst (a first frame's icons and glyphs) need not stay allocated.
        if self.pixels.capacity() > STAGING_KEEP {
            self.pixels = Vec::new();
        } else {
            self.pixels.clear();
        }
        written
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use objc2_metal::MTLCommandBuffer;

    /// A ring, and as many direct frames as it has buffers, each reading one,
    /// none committed to Metal yet.
    fn full() -> Option<(MappedRing, Vec<crate::metal_frame::CommandBuffer>)> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).ok()?;
        let mut ring = MappedRing::new(&device, &queue);
        let frames = (0..RING)
            .map(|_| {
                use objc2_metal::MTLCommandQueue;
                assert!(ring.make_room());
                ring.write_parts(&[&[1; 64]]);
                assert_eq!(ring.take_remap().len(), 1);
                // SAFETY: The raw queue only makes a command buffer.
                let hal = unsafe { queue.as_hal::<wgpu::hal::api::Metal>() }.expect("Metal");
                let buffer = hal.as_raw().commandBuffer().expect("a command buffer");
                ring.submitted_metal(&buffer);
                buffer
            })
            .collect();
        Some((ring, frames))
    }

    /// Only the first frame is ever committed: waiting for any other, as for
    /// all of them, would never end.
    #[test]
    fn a_full_ring_waits_for_its_oldest_frame_alone() {
        let Some((mut ring, frames)) = full() else {
            return;
        };
        assert!(!ring.has_room());
        frames[0].commit();
        assert!(ring.make_room());
        let first = ring.slots[0].buffer.clone();
        let (buffer, allocated) = ring.write_parts(&[&[2; 64]]);
        assert!(!allocated && buffer == first, "the first frame's buffer");
        assert!(!ring.has_room(), "the others are still read");
    }

    /// A direct frame's buffer, let go, written for the next frame, then let
    /// go for the first once more: the GPU has yet to read what was written.
    /// (A loop's first cells were lost so, `tests/baked_loops.rs`.)
    #[test]
    fn a_frame_let_go_twice_does_not_let_go_of_the_next() {
        let Some((mut ring, _)) = full() else {
            return;
        };
        ring.slots.truncate(1);
        let mapped = ring.slots[0].mapped.clone();
        mapped.store(true, Ordering::Release);
        let (first, allocated) = ring.write_parts(&[&[2; 64]]);
        assert!(!allocated, "its buffer again");
        mapped.store(true, Ordering::Release);
        let (next, allocated) = ring.write_parts(&[&[3; 64]]);
        assert!(allocated && next != first, "written over");
    }

    /// A buffer let go but too small for the next frame is replaced, with no
    /// wait for those still read.
    #[test]
    fn an_idle_buffer_too_small_is_replaced_without_a_wait() {
        let Some((mut ring, frames)) = full() else {
            return;
        };
        frames[0].commit();
        assert!(ring.make_room());
        let large = vec![3; ring.slots[0].capacity as usize + 1];
        assert!(ring.make_room());
        let (_, allocated) = ring.write_parts(&[&large]);
        assert!(allocated);
        assert_eq!(ring.slots.len(), RING);
    }
}
