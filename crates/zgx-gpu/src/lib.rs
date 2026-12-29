//! Damage-scissored retained GPU renderer for Vulkan (Linux) and Metal (macOS).
//! The output is premultiplied BGRA8 (read back as RGBA8). Text uses cosmic-text shaping and a bounded
//! GPU glyph atlas; stable text never reshapes on paint or compositor updates.
#![warn(missing_docs)]
/// `eprintln!` that drops a line stderr can't take instead of panicking:
/// an app may log to a file, and a full disk must not end it.
macro_rules! eprintln {
    ($($arg:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!(::std::io::stderr(), $($arg)*);
    }};
}
use cosmic_text::{Buffer, CacheKey, FontSystem, Metrics, SwashCache, SwashContent};
use rustc_hash::FxHashMap;
use std::{cell::RefCell, fmt, rc::Rc, sync::Arc};
use zgx::scene::{Color, NodeId, NodeKind, Rect, Scene};

#[cfg(all(windows, feature = "composition"))]
mod composition;
pub mod diagnostics;
#[cfg(windows)]
mod dxgi;
#[cfg(windows)]
mod dxgi_present;
mod effects;
mod font_cache;
#[cfg(target_os = "macos")]
#[doc(hidden)]
pub mod iosurface;
#[cfg(target_os = "macos")]
mod layer_present;
#[cfg(target_os = "macos")]
mod metal_frame;
#[cfg(target_os = "macos")]
mod native_surface;
mod planes;
pub mod present_log;
pub mod system;
mod surface;
mod upload;
#[cfg(target_os = "macos")]
mod warm;
/// Pauses the shaders compiling ahead while it's held (`warm::Hold`).
#[cfg(target_os = "macos")]
pub use warm::{hold as hold_compiles_ahead, Hold as CompilesAheadHeld};
pub use font_cache::{set_desktop_sans_serif, set_family_fallbacks, set_text_locale};
pub use surface::PresentationStatus;

/// The corner radius of find's marks behind text.
const MARK_RADIUS: f32 = 2.;
const MAX_ATLAS: u32 = 2048;
const INITIAL_ATLAS: u32 = 512;
/// An atlas that fills again within this many frames of its last recycle
/// doubles instead (see `render_flat`).
const ATLAS_THRASH_FRAMES: u64 = 600;
/// How long after its last resize a macOS layer keeps a third drawable.
#[cfg(target_os = "macos")]
const WIDE_DRAWABLES: std::time::Duration = std::time::Duration::from_secs(2);
/// SVG rasters up to this size (physical pixels) share the glyph atlas.
const ATLAS_IMAGE_MAX: u32 = 128;
/// Images up to this size get a mip chain (`mip_chain`): icons and avatars,
/// where a bilinear sample of the source alone reads soft drawn small.
const MIP_IMAGE_MAX: u32 = 512;
/// `pixels`'s mip chain as `(width, height, texels)` levels down to 1x1, each
/// a 2x2 box average of the one above (premultiplied RGBA in, so averaging
/// stays correct).
fn mip_chain(width: u32, height: u32, pixels: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let mut levels = vec![(width, height, pixels.to_vec())];
    loop {
        let &(width, height, ref source) = levels.last().unwrap();
        if width == 1 && height == 1 {
            break;
        }
        let (narrow, short) = ((width / 2).max(1), (height / 2).max(1));
        let mut texels = vec![0; (narrow * short * 4) as usize];
        for y in 0..short {
            // An odd size's levels floor its span: partition the texels so an
            // edge column or row still lands in the last output pixel.
            let (sy0, sy1) = (y * height / short, (y + 1) * height / short);
            for x in 0..narrow {
                let (sx0, sx1) = (x * width / narrow, (x + 1) * width / narrow);
                let mut sum = [0u32; 4];
                for sy in sy0..sy1 {
                    for sx in sx0..sx1 {
                        let i = ((sy * width + sx) * 4) as usize;
                        for channel in 0..4 {
                            sum[channel] += u32::from(source[i + channel]);
                        }
                    }
                }
                let n = (sx1 - sx0) * (sy1 - sy0);
                let o = ((y * narrow + x) * 4) as usize;
                for channel in 0..4 {
                    texels[o + channel] = (sum[channel] / n) as u8;
                }
            }
        }
        levels.push((narrow, short, texels));
    }
    levels.remove(0);
    levels
}
/// Where a `width` by `height` texel raster of a box goes at `scale` so each
/// texel covers one device pixel: centred on the box, its corner on a whole
/// device pixel. In logical units, as quads are.
fn snapped_raster(bounds: Rect, width: u32, height: u32, scale: f32) -> [f32; 4] {
    let corner = |start: f32, extent: f32, texels: u32| {
        ((start + extent * 0.5) * scale - texels as f32 * 0.5).round() / scale
    };
    [
        corner(bounds.x, bounds.width, width),
        corner(bounds.y, bounds.height, height),
        width as f32 / scale,
        height as f32 / scale,
    ]
}
/// Write straight-alpha `pixels` premultiplied (as `upload_image` does) into
/// the interior of a bordered atlas cell `width` + 2 texels wide.
fn premultiply_into_cell(cell: &mut [u8], pixels: &[u8], width: u32) {
    let row = width as usize * 4;
    for (y, source) in pixels.chunks_exact(row).enumerate() {
        let start = ((y + 1) * (width as usize + 2) + 1) * 4;
        for (texel, pixel) in cell[start..start + row]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(source.as_chunks::<4>().0)
        {
            let alpha = u16::from(pixel[3]);
            for channel in 0..3 {
                texel[channel] = ((u16::from(pixel[channel]) * alpha + 127) / 255) as u8;
            }
            texel[3] = pixel[3];
        }
    }
}
/// The retained target's format: BGRA, as window surfaces are on macOS and
/// X11, so presenting can be a plain copy (see `copy_present`). Readback
/// converts to RGBA.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
/// The backdrop blur atlas's format (see `atlas_texture`).
const BLUR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Why rendering failed, in words.
#[derive(Debug)]
pub struct GpuError(pub String);
impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for GpuError {}
/// What one frame's rendering did, for tests and diagnostics.
#[derive(Default, Debug, Clone, Copy)]
pub struct GpuStats {
    /// Draw calls encoded.
    pub draw_calls: usize,
    /// Encoded render passes, including repainted isolated layers; excludes presentation.
    pub render_passes: usize,
    /// Backdrop filter passes (up to three per batch of filters blurred together), included in render_passes.
    pub blur_passes: usize,
    /// Non-empty blur atlas slots planned across the frame's batches.
    pub blur_slots: usize,
    /// Atlas texels rendered across the blur's reduce, across and down passes.
    pub blur_texels: u64,
    /// Target pixels shaded when drawing blurred backdrops back.
    pub blur_output_pixels: u64,
    /// Quad instances drawn.
    pub instances: usize,
    /// Text nodes shaped (not reused from the cache).
    pub shaped_nodes: usize,
    /// Glyphs uploaded to the atlas.
    pub glyph_uploads: usize,
    /// Images uploaded to textures.
    pub image_uploads: usize,
    /// Images left out of the frame, their textures past the budget
    /// (`GpuRenderer::ensure_image`); the rest of it drew.
    pub images_dropped: usize,
    /// Native GPU imports/conversions, never CPU image uploads.
    pub native_surface_imports: usize,
    /// Native surfaces converted to a drawable format.
    pub native_surface_conversions: usize,
    /// Canvases and decorations rasterized.
    pub canvas_rasterizations: usize,
    /// Quads canvases drew instead of a raster (`canvas_quads`).
    pub canvas_quads: usize,
    /// SVGs rasterized.
    pub svg_rasterizations: usize,
    /// Times the instance geometry was rebuilt.
    pub geometry_rebuilds: usize,
    /// Paint items patched into the window as kept, in a frame that drew
    /// the rest as they were (see `render_kept`); 0 for a frame drawn from
    /// the scene's walk.
    pub patched_items: usize,
    /// Vertex buffers allocated or grown.
    pub vertex_buffer_allocations: usize,
    /// Physical pixels repainted.
    pub damaged_pixels: u64,
    /// Cached layers repainted.
    pub layer_repaints: usize,
    /// Cached layers composited without repainting.
    pub layer_cache_hits: usize,
    /// Layer textures allocated.
    pub layer_texture_allocations: usize,
    /// Scrolled regions shifted by copying instead of redrawn.
    pub scroll_copies: usize,
    /// Layer effect passes (content blurs and masks drawn anew; at most two
    /// a frame however many), included in render_passes.
    pub effect_passes: usize,
}
/// Retained allocation counters for diagnostics; excludes driver/font database allocations.
#[derive(Debug, Clone, Copy)]
pub struct DebugCacheStats {
    /// Text nodes whose shaping is cached.
    pub shaped_nodes: usize,
    /// Bytes of cached shaping.
    pub shaped_bytes: usize,
    /// Glyph quads cached with it.
    pub cached_quads: usize,
    /// Glyphs in the atlas.
    pub atlas_entries: usize,
    /// The atlas texture's bytes.
    pub atlas_bytes: usize,
    /// Glyph images in the rasterizer's cache.
    pub swash_images: usize,
    /// Glyph outlines in the rasterizer's cache.
    pub swash_outlines: usize,
    /// Image textures.
    pub image_textures: usize,
    /// Their bytes.
    pub image_bytes: usize,
    /// Bytes of rasterized canvases and decorations.
    pub canvas_raster_bytes: usize,
    /// Bytes of rasterized SVGs.
    pub svg_raster_bytes: usize,
    /// The vertex buffer's bytes (all of the ring's, `vertex_buffers`).
    pub vertex_buffer_bytes: usize,
    /// Vertex buffers held: one with a staging copy; up to four with
    /// vertices written in place, a ring of buffers in flight.
    pub vertex_buffers: usize,
    /// Cached layer textures.
    pub layer_textures: usize,
    /// Their bytes.
    pub layer_bytes: usize,
    /// Images drawn from a texture smaller than their pixels, which passed
    /// the device's largest texture or one image's share of the budget.
    pub images_fitted: usize,
    /// Images left out of a frame that drew the rest, their texture not made
    /// (`GpuRenderer::ensure_image`).
    pub images_dropped: usize,
}
const SHAPE_BUDGET: usize = 16 * 1024 * 1024;
/// Upper bound on cached shaped text nodes, relying primarily on `SHAPE_BUDGET`.
const MAX_SHAPED_NODES: usize = 16_384;
/// Shaping frames a cached word survives without being used.
const SHAPE_RUN_AGES: u64 = 2;
const VERTEX_BUDGET: usize = 32 * 1024 * 1024;
/// Image textures a renderer holds at once, each with its own bind group (a
/// view in Direct3D 12's fixed-size heap; see `GpuContext::create`).
const MAX_IMAGES: usize = 16_384;
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Quad {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    fade: [f32; 4],
    options: [f32; 4],
    shape: [f32; 4],
    border: [f32; 4],
    /// `x`: the index plus one of the clip region the quad lies in (its
    /// ancestors' rounded clips and edge fades, see `Region`), 0 for none.
    mask: [f32; 4],
}
const NO_MASK: [f32; 4] = [0.; 4];
/// A clip region quads share (`Region` in draw.wgsl): up to two rounded
/// boxes (x, y, width, height; a negative width for none) with their
/// corner radii, and a box (x0, y0, x1, y1) fading over bands at its edges
/// (top, right, bottom, left). In the target's logical units.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Region {
    round0: [f32; 4],
    radii0: [f32; 4],
    round1: [f32; 4],
    radii1: [f32; 4],
    fade_box: [f32; 4],
    fade: [f32; 4],
    /// Colour filters: an affine map of straight RGB, rows R, G, B, on
    /// where `tint[0]` is 1. `tint[1]` and `tint[2]`: the rounded boxes'
    /// feathers (`RoundRect::feather`), in lanes the record has anyway.
    color: [[f32; 4]; 3],
    tint: [f32; 4],
}
impl Region {
    /// A shader fill's uniforms as a record of the region table (`time`
    /// first, its `params` in the four lanes after; see `fill_source`).
    fn uniforms(uniforms: zgx::decoration::ShaderUniforms) -> Self {
        let [a, b, c, d] = uniforms.params;
        Self {
            round0: [uniforms.time, 0., 0., 0.],
            radii0: a,
            round1: b,
            radii1: c,
            fade_box: d,
            fade: [0.; 4],
            color: [[0.; 4]; 3],
            tint: [0.; 4],
        }
    }
    /// `item`'s, if it lies in one.
    fn of(item: &zgx::scene::PaintItem<'_>) -> Option<Self> {
        if item.mask().is_none()
            && item.rounded().iter().all(Option::is_none)
            && item.color().is_none()
        {
            return None;
        }
        let round = |clip: Option<zgx::scene::RoundRect>| match clip {
            Some(clip) => (
                [clip.rect.x, clip.rect.y, clip.rect.width, clip.rect.height],
                clip.radii,
            ),
            None => ([0., 0., -1., -1.], [0.; 4]),
        };
        let feather =
            |clip: Option<zgx::scene::RoundRect>| clip.map_or(0., |clip| clip.feather.points());
        let ((round0, radii0), (round1, radii1)) =
            (round(item.rounded()[0]), round(item.rounded()[1]));
        let (fade_box, fade) = item.mask().map_or(([0.; 4], [0.; 4]), |(rect, bands)| {
            (
                [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height],
                bands,
            )
        });
        Some(Self {
            round0,
            radii0,
            round1,
            radii1,
            fade_box,
            fade,
            color: item.color().unwrap_or_default(),
            tint: [
                if item.color().is_some() { 1. } else { 0. },
                feather(item.rounded()[0]),
                feather(item.rounded()[1]),
                0.,
            ],
        })
    }
}
/// The index (plus one) `region` has in `regions`, added if new; 0 for none.
/// Neighbouring items mostly share one (a list in a rounded card).
fn region_index(regions: &mut Vec<Region>, region: Option<Region>) -> f32 {
    let Some(region) = region else {
        return 0.;
    };
    if let Some(at) = regions.iter().rev().take(8).position(|r| *r == region) {
        return (regions.len() - at) as f32;
    }
    regions.push(region);
    regions.len() as f32
}
/// How a quad is drawn, where drawing is split (see `push_draw`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shading {
    /// Corners, borders, shadows, fades, masks or transforms: `shade`.
    Full,
    /// Colour, or colour times a texture sample: `basic`.
    Basic,
    /// An opaque flat colour: `basic` without blending, which reads every
    /// pixel it writes. Same pixels.
    Opaque,
    /// A shader fill (`FillShader`, by id): its pipeline, `shade` for
    /// whatever else the draw holds.
    Fill(u64),
    /// A cached layer composited through its layer shader
    /// (`zgx::scene::LayerShader`, by shader id): its pipeline, `shade` for
    /// the rest. Never batched with other shadings.
    Filter(u64),
    /// A cached layer blended with the backdrop (`zgx::scene::BlendMode`,
    /// its mode in `mask.z`): blend.wgsl's pipeline, reading a copy of the
    /// target under it, and replacing the target's pixels. Drawn alone, at
    /// the start of a pass (see `render_flat`).
    Blend,
    /// `Blend` through a layer shader (by shader id).
    FilterBlend(u64),
    /// An image drawn with an effect (`ImageEffect`): image_effects.wgsl's
    /// pipeline, compiled when one first draws, `shade` for whatever else
    /// the draw holds.
    ImageEffect,
    /// A canvas's polyline strokes (polyline.wgsl): their own pipeline,
    /// reading their points, never joined with another shading's quads.
    Polyline,
}
fn shading(quad: &Quad, scale: f32) -> Shading {
    // A panel with square corners and no border only antialiases its edges:
    // on whole device pixels, coverage is exactly what rasterizing gives.
    let whole = |value: f32| {
        let device = value * scale;
        (device - device.round()).abs() < 1e-3
    };
    let [x, y, width, height] = quad.rect;
    let square = quad.shape[3] > 0.5
        && quad.shape[0] <= 0.
        && quad.shape[1] <= 0.
        && quad.options[3] < 0.5
        && quad.rect == quad.fade
        && [x, y, x + width, y + height].into_iter().all(whole);
    // The basic shader computes what the full one does in the same order,
    // bit for bit, except for the coverage of a translucent square panel (an
    // extra divide and multiply): those stay full, so either shader draws the
    // same bytes.
    let plain = quad.options[0] == 0.
        && quad.options[2] < 0.5
        && quad.shape[2] <= 0.
        && (quad.shape[3] <= 0.5 || (square && quad.color[3] >= 1.))
        && quad.mask[0] <= 0.;
    if !plain {
        Shading::Full
    } else if quad.options[1] <= 0.5 && quad.color[3] >= 1. {
        Shading::Opaque
    } else {
        Shading::Basic
    }
}
/// The quad pipelines, each compiled on first use: a software rasterizer
/// compiles a pipeline into megabytes of code, and plain interfaces never
/// need the full shader there.
struct QuadPipelines {
    device: wgpu::Device,
    /// Their module (draw.wgsl), made with the first pipeline: a window
    /// whose frames Metal encodes directly (metal_frame.rs) needs none.
    shader: std::cell::OnceCell<wgpu::ShaderModule>,
    layout: wgpu::PipelineLayout,
    full: std::cell::OnceCell<wgpu::RenderPipeline>,
    full_clear: std::cell::OnceCell<wgpu::RenderPipeline>,
    basic: std::cell::OnceCell<wgpu::RenderPipeline>,
    basic_clear: std::cell::OnceCell<wgpu::RenderPipeline>,
    /// The quad pipelines' group layouts (texture, viewport), for the
    /// polyline layout.
    texture_layout: wgpu::BindGroupLayout,
    viewport_layout: wgpu::BindGroupLayout,
    polylines: std::cell::OnceCell<Polylines>,
}
/// The polyline strokes' module (draw.wgsl and polyline.wgsl), its layout
/// (the quads' groups, and their points as group 2) and its pipeline into
/// the retained target: made when a frame first draws one.
struct Polylines {
    module: wgpu::ShaderModule,
    points_layout: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    pipeline: wgpu::RenderPipeline,
}
impl QuadPipelines {
    /// The pipeline drawing quads of `shading`.
    fn get(&self, shading: Shading) -> &wgpu::RenderPipeline {
        let (cell, basic, blend) = match shading {
            Shading::Full
            | Shading::Fill(_)
            | Shading::Filter(_)
            | Shading::Blend
            | Shading::FilterBlend(_)
            | Shading::ImageEffect => (&self.full, false, true),
            Shading::Basic => (&self.basic, true, true),
            Shading::Opaque => (&self.basic_clear, true, false),
            Shading::Polyline => return &self.polylines().pipeline,
        };
        cell.get_or_init(|| {
            quad_pipeline(
                &self.device,
                self.shader(),
                &self.layout,
                blend,
                None,
                basic,
            )
        })
    }
    fn shader(&self) -> &wgpu::ShaderModule {
        self.shader.get_or_init(|| {
            self.device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("quads"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("draw.wgsl").into()),
                })
        })
    }
    fn polylines(&self) -> &Polylines {
        self.polylines.get_or_init(|| {
            let device = &self.device;
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("polylines"),
                source: wgpu::ShaderSource::Wgsl(polyline_source().into()),
            });
            let points_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("polyline points"),
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("polylines"),
                bind_group_layouts: &[
                    Some(&self.texture_layout),
                    Some(&self.viewport_layout),
                    Some(&points_layout),
                ],
                immediate_size: 0,
            });
            let pipeline = polyline_pipeline(device, &module, &layout, None, false);
            Polylines {
                module,
                points_layout,
                layout,
                pipeline,
            }
        })
    }
    /// The pipeline clearing a region to the background quad.
    fn clear(&self, basic: bool) -> &wgpu::RenderPipeline {
        if basic {
            self.get(Shading::Opaque)
        } else {
            self.full_clear.get_or_init(|| {
                quad_pipeline(
                    &self.device,
                    self.shader(),
                    &self.layout,
                    false,
                    None,
                    false,
                )
            })
        }
    }
}
/// Damage regions merge when their union adds at most half the smaller's
/// area and this many device pixels (see `merge_damage`): each region costs
/// its draws again, worth more GPU time than shading a 128×128 square.
const NEAR_PIXELS: f32 = 16_384.;
/// Damaged regions of at least this many device pixels draw opaque quads
/// without blending (see `encode_draws`).
const SPLIT_PIXELS: f32 = 32_768.;
/// Split a draw's quads into runs of one shading, in paint order, when
/// `split`. The full shader's size (the registers it holds) slows every pixel
/// it shades, on a GPU as on a software rasterizer: plain quads (backgrounds,
/// glyphs, bars) draw with the basic one.
/// A canvas's polyline strokes (when `polylines`) draw with their
/// own pipeline: their runs are draws of their own however the rest is.
#[inline(always)]
fn push_draw(
    draws: &mut Vec<Draw>,
    quads: &[Quad],
    draw: Draw,
    split: bool,
    polylines: bool,
    scale: f32,
    glyphs: Option<Shading>,
) {
    let split = split
        && draw.blur.is_none()
        && draw.layer.is_none()
        && !matches!(
            draw.shading,
            Shading::Fill(_)
                | Shading::Filter(_)
                | Shading::Blend
                | Shading::FilterBlend(_)
                | Shading::ImageEffect
        );
    if !(split || polylines) || draw.end <= draw.start {
        draws.push(draw);
        return;
    }
    // Quads of one shading, known already (a text's glyphs): one run.
    if let Some(shading) = glyphs.filter(|_| split && !polylines) {
        draws.push(Draw { shading, ..draw });
        return;
    }
    // A polyline stroke's quad holds its point count in `mask.z`.
    let kind_of = |quad: &Quad| match polylines && quad.mask[2] > 0. {
        true => Shading::Polyline,
        false if split => shading(quad, scale),
        false => draw.shading,
    };
    // Each run ends where the shading changes, so runs alternate shadings.
    let mut start = draw.start;
    while start < draw.end {
        let kind = kind_of(&quads[start as usize]);
        let mut end = start + 1;
        while end < draw.end && kind_of(&quads[end as usize]) == kind {
            end += 1;
        }
        // One run (the usual item): the draw's own bounds.
        let bounds = match (start, end) == (draw.start, draw.end) {
            true => draw.bounds,
            false => quad_bounds(&quads[start as usize..end as usize]),
        };
        draws.push(Draw {
            start,
            end,
            bounds,
            shading: kind,
            // A backdrop filter goes under the first run alone.
            blur: draw.blur.clone().filter(|_| start == draw.start),
            ..draw.clone()
        });
        start = end;
    }
}
fn texel_at(texture: &wgpu::Texture, x: u32, y: u32) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d { x, y, z: 0 },
        aspect: wgpu::TextureAspect::All,
    }
}
/// How much of a scroll view what draws over it may repaint for its scroll to
/// still be worth a copy (`copy_blocker`).
const STILL_SHARE: f32 = 0.5;
/// What keeps a scroll move from being a copy of the pixels drawn
/// (`copy_blocker`), for devtools' note on the frame (`zgx inspect frames`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum CopyBlocker {
    /// Nothing of the content paints in the clip.
    NoContent,
    /// Something not of the content paints between its items.
    Between(NodeId),
    /// A content item is masked, isolated (a layer) or blurred.
    Effect(NodeId),
    /// A node paints over the content and does not repaint this frame.
    Over(NodeId),
    /// What lies under the content shows through and does not repaint.
    Under(NodeId),
}
impl CopyBlocker {
    /// The note, its nodes as `zgx inspect tree` numbers them.
    fn describe(self, scene: &Scene) -> String {
        let node =
            |id: NodeId| format!("@{} ({})", id.number(), zgx::inspect::kind_name(scene, id));
        match self {
            Self::NoContent => "none of its content paints in its view".into(),
            Self::Between(id) => format!("{} paints between its content's items", node(id)),
            Self::Effect(id) => format!("{} in it is masked, a layer or blurred", node(id)),
            Self::Over(id) => format!(
                "{} draws over it, so moving its pixels would move that too (keep what draws \
                 over a scroll view outside its box)",
                node(id)
            ),
            Self::Under(id) => format!(
                "{} shows under it (give the scroll view an opaque fill of its own)",
                node(id)
            ),
        }
    }
}
/// Whether moving `scroll`'s pixels reproduces the frame (`None`), and what
/// keeps it from it otherwise: its content is one contiguous run of paint
/// items free of masks, layers and filters; beneath it the clip shows a
/// single opaque rectangle (or the window background); above it nothing
/// paints in the clip outside this frame's damage but what is small enough to
/// repaint (a fade along an edge, a button): those go to `over`, each where it
/// is and where the copy puts it.
fn copy_blocker(
    scene: &Scene,
    scroll: &zgx::scene::ScrollMove,
    damage: &[Rect],
    scale: f32,
    over: &mut Vec<Rect>,
) -> Option<CopyBlocker> {
    let clip = scroll.clip;
    let items = scene.layer_items_within(None, Some(&[clip]));
    let content = |item: &zgx::scene::PaintItem<'_>| scene.is_within(item.id, scroll.node);
    let Some(first) = items.iter().position(content) else {
        return Some(CopyBlocker::NoContent);
    };
    let last = items.iter().rposition(content).expect("found above");
    let paints = |item: &zgx::scene::PaintItem<'_>| -> Option<Rect> {
        // A box with no fill, border or shadow (what holds a popup when one
        // shows, over the whole page) draws nothing to move.
        if !zgx::native_view::paints(item) {
            return None;
        }
        if item.effects.opacity <= 0. {
            return None;
        }
        zgx::native_view::paint_bounds(item)
            .intersection(item.clip?)?
            .intersection(clip)
    };
    let repainted = |rect: Rect| {
        damage.iter().any(|d| {
            d.x <= rect.x
                && d.y <= rect.y
                && d.x + d.width >= rect.x + rect.width
                && d.y + d.height >= rect.y + rect.height
        })
    };
    for item in &items[first..=last] {
        if !content(item) {
            return Some(CopyBlocker::Between(item.id));
        }
        if item.mask().is_some() || item.isolated || item.effects.blur_radius > 0. {
            return Some(CopyBlocker::Effect(item.id));
        }
    }
    // What draws over it and holds still: repainted where it is and where the
    // copy puts it, unless that is much of the view anyway. Each on its own:
    // a fade along the foot lies in the strip scrolled in, which repaints, and
    // the copy still carried it up the view.
    let mut area = 0.;
    for item in &items[last + 1..] {
        let Some(rect) = paints(item) else {
            continue;
        };
        let moved = Rect::new(
            rect.x + scroll.dx,
            rect.y + scroll.dy,
            rect.width,
            rect.height,
        );
        let stale = [Some(rect), moved.intersection(clip)].into_iter().flatten();
        for rect in stale.filter(|rect| !repainted(*rect)) {
            if item.isolated || item.effects.blur_radius > 0. {
                return Some(CopyBlocker::Over(item.id));
            }
            if !over.contains(&rect) {
                area += rect.width * rect.height;
                over.push(rect);
            }
        }
        if area > clip.width * clip.height * STILL_SHARE {
            return Some(CopyBlocker::Over(item.id));
        }
    }
    // Content opaque across the whole clip (a list's rows) hides whatever
    // lies under it, before the move and after.
    let opaque = |item: &&zgx::scene::PaintItem<'_>| {
        matches!(item.kind, NodeKind::Quad(quad) | NodeKind::Panel { quad, .. }
            if quad.fill.3 == 255 && quad.radius <= 0. && quad.shadow.is_none() && quad.decoration.is_none())
            && item.effects.opacity >= 1.
            && item.effects.edge_fade <= 0.
    };
    if spans_cover(
        clip,
        items[first..=last].iter().filter(opaque).filter_map(paints),
        scale,
    ) {
        return None;
    }
    for item in items[..first].iter().rev() {
        let Some(rect) = paints(item) else {
            continue;
        };
        if let NodeKind::Quad(quad) | NodeKind::Panel { quad, .. } = item.kind
            && quad.fill.3 == 255
            && quad.radius <= 0.
            && quad.border_width <= 0.
            && quad.shadow.is_none()
            && quad.decoration.is_none()
            && item.effects.opacity >= 1.
            && item.effects.edge_fade <= 0.
            && item.mask().is_none()
            && !item.isolated
            && rect == clip
        {
            return None;
        }
        if !repainted(rect) {
            return Some(CopyBlocker::Under(item.id));
        }
    }
    None
}
/// What a copy of `scroll`'s pixels gets wrong where a rounded clip that
/// holds still as the content moves cuts it: the view's own, or an
/// ancestor's (a card's corners). The copy carries what shows outside that
/// clip off with the content (a border's arc stamped along the edge) and
/// covers it with content. Each cut corner's square, and where the view
/// reaches past the clip's box (content laid out wider than the card's
/// border leaves it: that edge's border, stamped as a line), the strip
/// beyond it; each where it is and where the copy puts it, to repaint.
/// `None` for a feathered clip, whose fade runs along every edge.
fn still_corners(scene: &Scene, scroll: &zgx::scene::ScrollMove, scale: f32) -> Option<Vec<Rect>> {
    let clip = scroll.clip;
    let holds = |outer: Rect| {
        const E: f32 = 1e-3;
        outer.x <= clip.x + E
            && outer.y <= clip.y + E
            && outer.x + outer.width >= clip.x + clip.width - E
            && outer.y + outer.height >= clip.y + clip.height - E
    };
    let mut cuts: Vec<Rect> = Vec::new();
    let mut push = |rect: Rect| {
        let moved = Rect::new(
            rect.x + scroll.dx,
            rect.y + scroll.dy,
            rect.width,
            rect.height,
        );
        for rect in [rect, moved]
            .into_iter()
            .filter_map(|r| r.intersection(clip))
        {
            if rect.width > 0. && rect.height > 0. && !cuts.contains(&rect) {
                cuts.push(rect);
            }
        }
    };
    let mut seen: Vec<zgx::scene::RoundRect> = Vec::new();
    let mut looked: Option<*const zgx::scene::PaintExtras> = None;
    for item in scene.layer_items_within(None, Some(&[clip])) {
        let Some(extras) = &item.extras else {
            continue;
        };
        // (A subtree shares its extras: looked at once.)
        if looked.is_some_and(|at| std::ptr::eq(at, &**extras))
            || !scene.is_within(item.id, scroll.node)
        {
            continue;
        }
        looked = Some(&**extras);
        // What clips the view and its children is the view's and its
        // ancestors', which hold still; deeper, a rounded clip around the
        // whole view is too. One smaller than the view is the content's own
        // (a row's corners) and moves with it.
        let child = item.id == scroll.node || scene.parent(item.id) == Some(scroll.node);
        for round in extras
            .rounded
            .iter()
            .flatten()
            .filter(|r| child || holds(r.rect))
        {
            if seen.contains(round) {
                continue;
            }
            seen.push(*round);
            if round.feather.points() > 0. {
                return None;
            }
            let r = round.rect;
            let [tl, tr, br, bl] = round.radii;
            for (x, y, radius) in [
                (r.x, r.y, tl),
                (r.x + r.width - tr, r.y, tr),
                (r.x + r.width - br, r.y + r.height - br, br),
                (r.x, r.y + r.height - bl, bl),
            ] {
                if radius > 0. {
                    push(Rect::new(x, y, radius, radius));
                }
            }
            // The clip past the box's edges, to whole pixels: a pixel the
            // edge crosses is the content's only in part.
            let (left, top) = ((r.x * scale).ceil() / scale, (r.y * scale).ceil() / scale);
            let right = ((r.x + r.width) * scale).floor() / scale;
            let bottom = ((r.y + r.height) * scale).floor() / scale;
            let (cr, cb) = (clip.x + clip.width, clip.y + clip.height);
            for strip in [
                Rect::new(clip.x, clip.y, clip.width, top - clip.y),
                Rect::new(clip.x, bottom, clip.width, cb - bottom),
                Rect::new(clip.x, clip.y, left - clip.x, clip.height),
                Rect::new(right, clip.y, cr - right, clip.height),
            ] {
                if strip.width > 0. && strip.height > 0. {
                    push(strip);
                }
            }
        }
    }
    Some(cuts)
}
/// Whether rectangles spanning `clip` side to side (or top to bottom) cover
/// it, meeting on whole device pixels: no seam lets anything beneath show.
fn spans_cover(clip: Rect, rects: impl Iterator<Item = Rect>, scale: f32) -> bool {
    let whole = |value: f32| ((value * scale) - (value * scale).round()).abs() < 1e-3;
    let (mut rows, mut columns) = (Vec::new(), Vec::new());
    for r in rects {
        let (right, bottom) = (r.x + r.width, r.y + r.height);
        if r.x <= clip.x && right >= clip.x + clip.width && whole(r.y) && whole(bottom) {
            rows.push((r.y, bottom));
        }
        if r.y <= clip.y && bottom >= clip.y + clip.height && whole(r.x) && whole(right) {
            columns.push((r.x, right));
        }
    }
    let covered = |mut spans: Vec<(f32, f32)>, start: f32, end: f32| {
        spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut reach = start;
        for (from, to) in spans {
            if from > reach {
                break;
            }
            reach = reach.max(to);
        }
        reach >= end
    };
    covered(rows, clip.y, clip.y + clip.height) || covered(columns, clip.x, clip.x + clip.width)
}
/// Positioned glyphs of laid-out runs; rich text takes each glyph's colour
/// from its run (it is shaped without colours, see `rich_buffer_raw`).
#[inline]
fn glyphs_of<'a>(
    glyphs: Vec<Glyph>,
    runs: impl Iterator<Item = cosmic_text::LayoutRun<'a>>,
    starts: &[usize],
    rich: Option<&zgx::rich_text::RichText>,
    scale: f32,
) -> Vec<Glyph> {
    match rich {
        // Glyphs come mostly in their run's order: the run of the last one
        // is tried first, and searched for (`run_at`) only when it isn't
        // this one's (runs cover the text in order, `RichText::new`).
        Some(rich) => {
            let mut current = 0;
            styled_glyphs(glyphs, runs, scale, |line, glyph| {
                let byte = starts[line] + glyph.start;
                if !rich.runs()[current].range.contains(&byte) {
                    current = text::run_at(rich, byte);
                }
                (current, Some(rich.runs()[current].color))
            })
        }
        None => styled_glyphs(glyphs, runs, scale, |_, glyph| {
            (
                0,
                glyph
                    .color_opt
                    .map(|c| zgx::scene::Color(c.r(), c.g(), c.b(), c.a())),
            )
        }),
    }
}
/// `glyphs_of`, each glyph's run and colour from `style` (given its line).
fn styled_glyphs<'a>(
    mut glyphs: Vec<Glyph>,
    runs: impl Iterator<Item = cosmic_text::LayoutRun<'a>>,
    scale: f32,
    mut style: impl FnMut(usize, &cosmic_text::LayoutGlyph) -> (usize, Option<zgx::scene::Color>),
) -> Vec<Glyph> {
    for run in runs {
        // Most texts are one line: one allocation at its size.
        glyphs.reserve(run.glyphs.len());
        for glyph in run.glyphs {
            let p = glyph.physical((0., 0.), scale);
            let (run_index, color) = style(run.line_i, glyph);
            glyphs.push(Glyph {
                key: p.cache_key,
                color,
                run: run_index,
                x: p.x as f32,
                // Each line's baseline on a whole device pixel too.
                y: p.y as f32 + (run.line_y * scale).round(),
            });
        }
    }
    glyphs
}
/// A pixel rectangle: x, y, width, height.
type Scissor = (u32, u32, u32, u32);
/// A scroll copy's destination and the offset of its source.
type ScrollCopy = (Scissor, (i32, i32));
/// For each damage region, the index of the topmost quad that paints every
/// pixel of the region opaque: a plain solid rectangle (no texture, radius,
/// border, shadow, fade, mask or transform) at full alpha, unclipped over the
/// region's scissor. Nothing drawn before it, including the clear, can show.
/// 0 when no quad qualifies.
fn occluded_from(
    quads: &[Quad],
    draws: &[Draw],
    regions: &[(Rect, Scissor)],
    scale: f32,
) -> Vec<u32> {
    let covers = |outer: Rect, inner: Rect| {
        outer.x <= inner.x
            && outer.y <= inner.y
            && outer.x + outer.width >= inner.x + inner.width
            && outer.y + outer.height >= inner.y + inner.height
    };
    let plain = |q: &Quad| {
        q.color[3] >= 1.
            && q.options == [0.; 4]
            && q.shape[0] <= 0.
            && q.shape[1] <= 0.
            && q.shape[2] <= 0.
            && q.mask == NO_MASK
    };
    regions
        .iter()
        .map(|(_, (x, y, w, h))| {
            // The pixels the scissor lets through, in logical units.
            let pixels = Rect::new(
                *x as f32 / scale,
                *y as f32 / scale,
                *w as f32 / scale,
                *h as f32 / scale,
            );
            for draw in draws.iter().rev() {
                if draw.image.is_some()
                    || draw.layer.is_some()
                    || draw.blur.is_some()
                    || !covers(draw.bounds, pixels)
                    || !covers(draw.clip, pixels)
                {
                    continue;
                }
                for index in (draw.start..draw.end).rev() {
                    let q = &quads[index as usize];
                    let rect = Rect::new(q.rect[0], q.rect[1], q.rect[2], q.rect[3]);
                    if plain(q) && covers(rect, pixels) {
                        return index;
                    }
                }
            }
            0
        })
        .collect()
}
#[derive(Clone)]
struct Glyph {
    key: CacheKey,
    color: Option<zgx::scene::Color>,
    /// The rich run it was shaped from, to recolour paint-only changes.
    run: usize,
    x: f32,
    y: f32,
}
/// A text's cached quad, in its own place: its box, atlas cell, colour and
/// paint (corner radius, glyph flag, colour glyph flag, rounded-background
/// flag). The rest of
/// the GPU `Quad` is the same for every one of a text's and is made where it
/// is placed (`render_flat`): half the bytes cached, copied and read.
#[derive(Clone, Copy)]
struct TextQuad {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    paint: [f32; 4],
}
/// A kept text's quads at `x`, `y`, each coloured by `color`.
fn place_text_quads(
    quads: &mut Vec<Quad>,
    source: &[TextQuad],
    x: f32,
    y: f32,
    fade: [f32; 4],
    edge_fade: f32,
    mut color: impl FnMut(&TextQuad) -> [f32; 4],
) {
    quads.extend(source.iter().map(|cached| Quad {
        rect: [
            cached.rect[0] + x,
            cached.rect[1] + y,
            cached.rect[2],
            cached.rect[3],
        ],
        uv: cached.uv,
        color: color(cached),
        fade,
        options: [edge_fade, cached.paint[1], 0., 0.],
        shape: [cached.paint[0], 0., 0., cached.paint[3]],
        border: [0.; 4],
        mask: NO_MASK,
    }));
}
/// What a glyph's coverage becomes in the atlas. On Windows, the curve
/// DirectWrite's text has, as Chrome and the rest of the system draw it:
/// coverage through a display gamma, then its enhanced contrast. zgx blends
/// in sRGB space with plain coverage, which left its text thinner, lighter
/// and softer than the same font at the same size beside it in a web page
/// (ASK-2): light text on a dark ground most of all. Elsewhere coverage is
/// kept as it is: macOS draws its own text that way, and its displays'
/// scale hides the difference.
///
/// `ZGX_TEXT_GAMMA` and `ZGX_TEXT_CONTRAST` override the two on Windows, to
/// compare against another app's text on a given display.
fn mask_curve() -> &'static [u8; 256] {
    static CURVE: std::sync::OnceLock<[u8; 256]> = std::sync::OnceLock::new();
    CURVE.get_or_init(|| {
        let (gamma, contrast) = if cfg!(windows) {
            let env = |name: &str, default: f32| {
                std::env::var(name)
                    .ok()
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite() && *v > 0.)
                    .unwrap_or(default)
            };
            (
                env("ZGX_TEXT_GAMMA", TEXT_GAMMA),
                env("ZGX_TEXT_CONTRAST", TEXT_CONTRAST),
            )
        } else {
            (1., 0.)
        };
        std::array::from_fn(|i| {
            let a = (i as f32 / 255.).powf(1. / gamma);
            let a = a * (contrast + 1.) / (a * contrast + 1.);
            (a * 255.).round().clamp(0., 255.) as u8
        })
    })
}
/// Windows' text curve (`mask_curve`): matched by eye and by stem darkness
/// to Chromium's DirectWrite text of the same font and size.
const TEXT_GAMMA: f32 = 1.5;
const TEXT_CONTRAST: f32 = 0.7;
struct Shaped {
    rich: Option<Arc<zgx::rich_text::RichText>>,
    text_options: zgx::text_layout::TextOptions,
    decorations: Vec<text::RichDecoration>,
    font: zgx::text_layout::FontStyle,
    text: Arc<str>,
    size: f32,
    width: f32,
    height: f32,
    /// Device pixels per logical pixel the glyphs were placed at: a layer's
    /// raster scale differs from the window's.
    scale: f32,
    glyphs: Vec<Glyph>,
    quads: Vec<TextQuad>,
    /// Whether `quads` holds a colour glyph, which keeps its own colours:
    /// other text takes one colour for all its quads.
    color_glyphs: bool,
    atlas_epoch: u64,
    last_used: u64,
    /// The prepared text these glyphs were laid out from, kept while drawn.
    prepared: Option<u64>,
}
impl Shaped {
    fn bytes(&self) -> usize {
        self.rich
            .as_ref()
            .map_or(self.text.len(), |r| r.storage_bytes())
            + self.font.storage_bytes()
            + self.decorations.capacity() * std::mem::size_of::<text::RichDecoration>()
            + self.glyphs.capacity() * std::mem::size_of::<Glyph>()
            // (Charged as the GPU quads they are placed as: the cache keeps
            // as many shapes as when it held those.)
            + self.quads.capacity() * std::mem::size_of::<Quad>()
    }
}
/// The atlas's key: cosmic-text's, losslessly, with its scalar fields
/// packed into words so it hashes and compares in a few operations.
/// Four-byte aligned, its table's buckets are the size of those holding
/// cosmic-text's key.
#[derive(Clone, Copy, PartialEq, Eq)]
struct AtlasKey {
    font: cosmic_text::fontdb::ID,
    words: [u32; 4],
}
impl From<CacheKey> for AtlasKey {
    fn from(key: CacheKey) -> Self {
        // Bins take 2 bits each (4 variants), the glyph, weight and optical
        // size 16 each: 52 bits.
        let glyph = (key.x_bin as u64)
            | ((key.y_bin as u64) << 2)
            | (u64::from(key.glyph_id) << 4)
            | (u64::from(key.font_weight.0) << 20)
            | (u64::from(key.font_optical) << 36);
        Self {
            font: key.font_id,
            words: [
                key.font_size_bits,
                key.flags.bits(),
                glyph as u32,
                (glyph >> 32) as u32,
            ],
        }
    }
}
impl std::hash::Hash for AtlasKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.font, state);
        state.write_u64(u64::from(self.words[0]) | (u64::from(self.words[1]) << 32));
        state.write_u64(u64::from(self.words[2]) | (u64::from(self.words[3]) << 32));
    }
}
#[derive(Clone, Copy)]
struct AtlasEntry {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    left: i32,
    top: i32,
    /// Its cell holds its colours (an emoji), which the text's colour must
    /// not tint, rather than coverage.
    color: bool,
}
struct LayerCache {
    texture: wgpu::Texture,
    bind: wgpu::BindGroup,
    bounds: Rect,
    revision: u64,
    root_origin: (f32, f32),
    bytes: usize,
    /// The content's extent in texture coordinates.
    uv: [f32; 2],
    /// Its raster scale over the device's, as steps of √2 (`raster_step`).
    step: i32,
    /// Promoted by a local transform rather than isolation: kept a while
    /// once back at identity (`LAYER_PARK_FRAMES`).
    transformed: bool,
    /// The frame (`GpuRenderer::layer_frame`) it was last a layer in.
    used: u64,
    /// No longer a layer, kept for its pixels.
    parked: bool,
}
/// Frames a transformed layer's texture outlives its transform, so an
/// animation passing through identity finds its pixels again instead of
/// repainting into a new allocation. The scene keeps counting the node's
/// layer revision meanwhile, so the pixels are known current.
const LAYER_PARK_FRAMES: u64 = 60;
/// The coarsest a layer renders (`step_scale`: 1/65536 of the device's).
const MIN_LAYER_STEP: i32 = -32;
/// Raster scales a layer renders at, in √2 steps from the device's: half
/// to four times. Beyond, a texture grows faster than detail shows.
const RASTER_STEPS: std::ops::RangeInclusive<i32> = -2..=4;
/// The raster step for content magnified `magnification` times: the
/// nearest √2 step, kept while within three quarters of a step of
/// `current`, so a scale animation re-renders a layer once per step it
/// crosses rather than every frame, and never back and forth at a boundary.
fn raster_step(magnification: f32, current: Option<i32>) -> i32 {
    if !(magnification.is_finite() && magnification > 0.) {
        return current.unwrap_or(0);
    }
    let level = 2. * magnification.log2();
    let step = match current {
        Some(step) if (level - step as f32).abs() < 0.75 => step,
        _ => level.round() as i32,
    };
    step.clamp(*RASTER_STEPS.start(), *RASTER_STEPS.end())
}
/// The least isolated layers' textures may hold in all.
const MIN_LAYER_BUDGET: usize = 64 << 20;
/// What isolated layers' textures may hold in all for a window of `width` ×
/// `height` device pixels: room for about four window-sized layers (a big
/// window at 2x is ~34 MB each), never under `MIN_LAYER_BUDGET`.
fn layer_budget(width: u32, height: u32) -> usize {
    MIN_LAYER_BUDGET.max(4 * width as usize * height as usize * 4)
}
fn step_scale(step: i32) -> f32 {
    std::f32::consts::SQRT_2.powi(step)
}
/// A whole window's paint as `render_flat` made it, kept to patch where
/// the scene repaints (`render_kept`): its quads and draws, and where each
/// item's lie.
struct Kept {
    quads: Vec<Quad>,
    draws: Vec<Draw>,
    clips: Vec<Region>,
    items: Vec<KeptItem>,
    /// Each node's first item (a border pass follows it).
    by_node: FxHashMap<NodeId, u32>,
    /// The scene's last flush it was brought up to date with.
    flushes: u64,
    /// What it was drawn for: the scene's nodes and identity, the atlas
    /// its glyphs lie in, and the target.
    revision: u64,
    fade_revision: u64,
    plane: Option<planes::PlaneState>,
    identity: u64,
    atlas_epoch: u64,
    viewport: Rect,
    scale: f32,
    background: Color,
    /// Whether a frame has patched it yet.
    patched: bool,
    /// What its quads' patches wrote, for a vertex buffer still holding
    /// them to take only that (`MappedRing::write_kept`).
    upload: upload::KeptQuads,
    /// How many of its quads lie in paint order (as kept, or spliced):
    /// texts outgrowing their room move past them, to its end, where a
    /// subtree's quads no longer lie together.
    ordered: u32,
}
/// What `render_flat` makes: a frame (`FRAME`, or the kept frame when
/// `draw_made`), or items' quads and draws alone, with where each
/// item's lie (`PATCH`: no frame begins, nothing is drawn), to patch a kept
/// frame with or, `record`ing, to keep. Frames drawn as usual run a loop
/// with nothing of keeping in it, so what it calls inlines as before.
const FRAME: u8 = 0;
const PATCH: u8 = 2;
/// One paint item's place in a `Kept`.
struct KeptItem {
    id: NodeId,
    inherited: zgx::scene::Inherited,
    /// Its quads: `len` of them, from `start`, in room for `room`. A text's
    /// value grows into spare quads after its own, kept empty (zero-sized,
    /// drawing nothing): a batch of draws in turn spans them.
    start: u32,
    len: u32,
    room: u32,
    /// Its draws: those of its quads' shadings, in turn.
    draws: std::ops::Range<u32>,
    /// A plain box's clip and compositing, to patch a move of it alone.
    boxed: Option<KeptBox>,
    /// The item after its subtree's (its own, its descendants' and its
    /// border pass): the run a splice replaces.
    end: u32,
}
/// Where each of `items`' subtrees ends (`KeptItem::end`), numbered from
/// `base`: items in paint order, each node's descendants after it and its
/// border pass after them.
fn subtree_ends(scene: &Scene, items: &mut [KeptItem], base: u32) {
    let mut open: Vec<(NodeId, usize)> = Vec::new();
    for at in 0..items.len() {
        let id = items[at].id;
        let after = base + at as u32;
        if open.iter().any(|&(node, _)| node == id) {
            // Its border pass closes it.
            while let Some((node, first)) = open.pop() {
                items[first].end = after + u32::from(node == id);
                if node == id {
                    break;
                }
            }
            items[at].end = after + 1;
            continue;
        }
        let parent = scene.parent(id);
        while let Some(&(node, first)) = open.last()
            && Some(node) != parent
        {
            items[first].end = after;
            open.pop();
        }
        open.push((id, at));
    }
    let after = base + items.len() as u32;
    for (_, first) in open {
        items[first].end = after;
    }
}
/// Paint that changes without the scene marking its node: a native
/// surface shows each frame its source gives it.
fn changes_unmarked(kind: &NodeKind) -> bool {
    #[cfg(target_os = "macos")]
    if matches!(kind, NodeKind::NativeSurface(_)) {
        return true;
    }
    let _ = kind;
    false
}
/// The share of the window a frame's damage covers from which it is drawn
/// from the window as kept (`render_kept`): sending every item's quads as
/// they are costs about 30 instructions an item, making a damaged one again
/// about 1,500.
const KEPT_SHARE: f32 = 0.1;
/// Frames in a row a kept window would have patched and drawn from (leaves
/// alone repainting, over `KEPT_SHARE` of it) after which a window that
/// lost its kept frame keeps one again (`render_once`): one alone may be a
/// change's last, and keeping costs a whole frame.
const KEEP_AGAIN: u8 = 2;
/// Kept frames lost in a row before they patched once, after which a frame
/// drawn whole keeps none (`GpuRenderer::unpatched_keeps`).
const UNPATCHED_KEEPS: u8 = 2;
/// The share of a kept window's items its spliced subtrees may hold
/// (`render_kept`): past it, walking them again costs more than drawing
/// the frame as usual.
const SPLICE_SHARE: f32 = 0.25;
/// The share of a window a frame's damage must cover for its repainted
/// subtrees to be spliced (`render_kept`): below it, drawing the frame as
/// usual walks less.
const SPLICE_DAMAGE: f32 = 0.5;
/// A plain box (`plain_box`) as `patch_box` makes it: what it paints, its
/// box, its clip and how it composites.
#[derive(Clone, Copy)]
struct PlainBox<'a> {
    kind: &'a NodeKind,
    bounds: Rect,
    clip: Option<Rect>,
    opacity: f32,
    edge_fade: f32,
}
impl<'a> PlainBox<'a> {
    fn of(item: &zgx::scene::PaintItem<'a>) -> Self {
        PlainBox {
            kind: item.kind,
            bounds: item.bounds,
            clip: item.clip,
            opacity: item.effects.opacity,
            edge_fade: item.effects.edge_fade,
        }
    }
}
/// What a kept box (a plain `Quad` or `Panel`) keeps to be patched when
/// layout alone moved or resized it: its clip (its parent's) and how it
/// composites, which only a repaint of more than its box changes.
#[derive(Clone, Copy)]
struct KeptBox {
    clip: Option<Rect>,
    opacity: f32,
    edge_fade: f32,
}
impl KeptBox {
    /// `item`'s, if it is one; `plain`: whether it is a plain box.
    fn of(item: &zgx::scene::PaintItem<'_>, plain: bool) -> Option<Self> {
        let boxed = matches!(item.kind, NodeKind::Quad(_) | NodeKind::Panel { .. });
        (boxed && plain).then_some(KeptBox {
            clip: item.clip,
            opacity: item.effects.opacity,
            edge_fade: item.effects.edge_fade,
        })
    }
}
/// Whether `kind` paints as a plain box would (`plain_box`): a box without
/// decoration, shadows or a pass over its content.
#[inline(always)]
fn plain_quad(kind: &NodeKind) -> bool {
    matches!(kind, NodeKind::Quad(style) | NodeKind::Panel { quad: style, .. }
        if style.decoration.is_none() && style.shadows().is_empty() && !style.paints_over())
}
/// Whether `item` is a box `render_kept` makes alone (`patch_box`): a
/// flat colour, or a box without decoration, shadows or a pass over its
/// content, drawn flat (no layer, filter, clip region or fade mask).
#[inline(always)]
fn plain_box(item: &zgx::scene::PaintItem<'_>) -> bool {
    let plain = match item.kind {
        NodeKind::Rect(_) => true,
        NodeKind::Quad(style) | NodeKind::Panel { quad: style, .. } => {
            style.decoration.is_none() && style.shadows().is_empty() && !style.paints_over()
        }
        _ => false,
    };
    plain
        && !item.isolated
        && !item.border_pass
        && item.effects.blur_radius <= 0.
        && item.matrix().is_none()
        && item.mask().is_none()
        && item.rounded().iter().all(Option::is_none)
        && item.color().is_none()
}
/// A flat colour's quad over `fade` (a box's place), as it shows.
#[inline(always)]
fn rect_quad(color: Color, fade: [f32; 4], effects: zgx::scene::Effects) -> Quad {
    Quad {
        rect: fade,
        uv: [0.; 4],
        color: rgba(color, effects.opacity),
        fade,
        options: [effects.edge_fade, 0., 0., 0.],
        shape: [0.; 4],
        border: [0.; 4],
        mask: NO_MASK,
    }
}
/// A box's quad with no decoration: its fill, corner radius and border
/// (none when drawn by its border pass, `later`), before `push_panel`.
#[inline(always)]
fn plain_panel_quad(
    style: &zgx::scene::QuadStyle,
    fade: [f32; 4],
    opacity: f32,
    edge_fade: f32,
    later: bool,
) -> Quad {
    let border = match later {
        true => 0.,
        false => style.border_width.max(0.),
    };
    Quad {
        rect: fade,
        uv: [0.; 4],
        color: rgba(style.fill, opacity),
        fade,
        options: [edge_fade, 0., 0., 0.],
        shape: [style.radius.max(0.), border, 0., 1.],
        border: rgba(style.border_color, opacity),
        mask: NO_MASK,
    }
}
/// When `clip` only culls whole quads of those from `start`, apply it on
/// the CPU and draw under the viewport, so a change of clip never splits a
/// batch: neighbouring text, icons and rows become one draw. Quads it
/// would cut and transformed quads keep the scissor. The draw's clip, and
/// the kept quads' bounds when culled here.
#[inline(always)]
fn cull_on_cpu(
    quads: &mut Vec<Quad>,
    start: usize,
    clip: Rect,
    viewport: Rect,
    scale: f32,
) -> (Rect, Option<Rect>) {
    let limit = snap_out(clip, scale);
    // One pass: each quad inside the clip, outside it, or cut.
    let (mut cut, mut outside, mut kept) = (false, false, None::<Rect>);
    for quad in &quads[start..] {
        if quad.options[2] >= 0.5 {
            cut = true;
            break;
        }
        let rect = quad_rect(quad);
        if rect_inside(rect, limit) {
            kept = Some(kept.map_or(rect, |bounds| bounds.union(rect)));
        } else if rect_outside(rect, limit) {
            outside = true;
        } else {
            cut = true;
            break;
        }
    }
    if cut {
        return (clip, None);
    }
    if outside {
        let mut kept = start;
        for index in start..quads.len() {
            if inside(&quads[index], limit) {
                quads[kept] = quads[index];
                kept += 1;
            }
        }
        quads.truncate(kept);
    }
    (viewport, Some(kept.unwrap_or_default()))
}
/// `cull_on_cpu` of a text's glyphs alone (`glyphs_alone`): untransformed
/// quads of sizes never negative, each its own rectangle (`quad_rect`),
/// tested and joined as such in one pass.
#[inline(always)]
fn cull_glyphs(
    quads: &mut Vec<Quad>,
    start: usize,
    clip: Rect,
    viewport: Rect,
    scale: f32,
) -> (Rect, Option<Rect>) {
    let limit = snap_out(clip, scale);
    let (mut outside, mut kept) = (false, None::<Rect>);
    for quad in &quads[start..] {
        let [x, y, width, height] = quad.rect;
        if quad.options[2] >= 0.5 || width < 0. || height < 0. {
            return cull_on_cpu(quads, start, clip, viewport, scale);
        }
        // (As `quad_rect` has it: a zero size's sign dropped.)
        let rect = Rect::new(x, y, width.abs(), height.abs());
        if rect_inside(rect, limit) {
            kept = Some(kept.map_or(rect, |bounds| bounds.union(rect)));
        } else if rect_outside(rect, limit) {
            outside = true;
        } else {
            return (clip, None);
        }
    }
    if outside {
        let mut kept = start;
        for index in start..quads.len() {
            if inside(&quads[index], limit) {
                quads[kept] = quads[index];
                kept += 1;
            }
        }
        quads.truncate(kept);
    }
    (viewport, Some(kept.unwrap_or_default()))
}
/// Close the open item range (`render_flat`'s `item_ranges`): its quads'
/// count, its room (`pad`: a text's spare quads, added empty) and where
/// its draws end.
fn close_range(
    quads: &mut Vec<Quad>,
    draws: &[Draw],
    ranges: &mut [(u32, u32, u32, u32, u32)],
    pad: bool,
) {
    let Some(open) = ranges.last_mut().filter(|range| range.4 == u32::MAX) else {
        return;
    };
    let made = quads.len() as u32 - open.0;
    let room = made + if pad { text_room(made) } else { 0 };
    quads.resize((open.0 + room) as usize, bytemuck::Zeroable::zeroed());
    *open = (open.0, made, room, open.3, draws.len() as u32);
}
/// Frames in a row a kept window would have patched (`would_patch`), read
/// up to `flushes` and content `revision`; after a second in a row it
/// wouldn't, the scene's repaints go unread for `skip` frames (one, then
/// twice as many each time, up to 32), so that flushes stop keeping them
/// where nothing patches.
#[derive(Default)]
struct Patchable {
    run: u8,
    flushes: u64,
    revision: u64,
    skip: u8,
    backoff: u8,
    /// A kept frame was given up since one last drew from it, its splices
    /// walking too much of it (`SPLICE_SHARE`): frames repainting more than
    /// leaves don't count as frames that would patch until one does.
    refused: bool,
}
/// The items a frame loop leaves (`render_flat`, which may return early),
/// dropped out of line: their drop inlined at each of its exits grows the
/// loop, which then costs every frame more instructions (measured: 0.5%).
struct LeftItems<'a, T>(&'a mut std::vec::IntoIter<T>);
impl<T> Drop for LeftItems<'_, T> {
    #[inline(never)]
    fn drop(&mut self) {
        self.0.by_ref().for_each(drop);
    }
}
/// Spare quads a text that changes (one a kept frame patched) keeps for
/// its value to grow into, past its own: few, as a batch drawing the kept
/// frame spans them (empty, they still cost the GPU), and a text
/// outgrowing them moves to the kept frame's end (`render_kept`).
fn text_room(glyphs: u32) -> u32 {
    (glyphs / 4).max(2)
}
/// `map.get(key)`, or in a patch (`PATCH`) the same through `entry`: the
/// frame loop stays the one caller of each map's `get` (and of its search,
/// which `get_mut` shares), inlined there.
#[inline(always)]
fn get_in<'a, const MODE: u8, K: Eq + std::hash::Hash + Clone, V>(
    map: &'a mut FxHashMap<K, V>,
    key: &K,
) -> Option<&'a V> {
    match MODE {
        PATCH => match map.entry(key.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => Some(entry.into_mut()),
            std::collections::hash_map::Entry::Vacant(_) => None,
        },
        _ => map.get(key),
    }
}
/// `map.insert(key, value)`, or in a patch (`PATCH`) the same through
/// `entry`: the frame loop stays the one caller of each map's `insert`.
#[inline(always)]
fn insert_in<const MODE: u8, K: Eq + std::hash::Hash, V>(
    map: &mut FxHashMap<K, V>,
    key: K,
    value: V,
) {
    match MODE {
        PATCH => {
            map.entry(key).insert_entry(value);
        }
        _ => {
            map.insert(key, value);
        }
    }
}
impl GpuStats {
    /// Add what `made` made (shaped, uploaded, rasterized) in a pass that
    /// drew nothing.
    fn add_made(&mut self, made: &GpuStats) {
        self.shaped_nodes += made.shaped_nodes;
        self.glyph_uploads += made.glyph_uploads;
        self.image_uploads += made.image_uploads;
        self.images_dropped += made.images_dropped;
        self.canvas_rasterizations += made.canvas_rasterizations;
        self.canvas_quads += made.canvas_quads;
        self.svg_rasterizations += made.svg_rasterizations;
        self.geometry_rebuilds += made.geometry_rebuilds;
    }
}
/// A backdrop filter's bounds, effects, corner radii and directional fade (`Draw::blur`).
type Backdrop = (Rect, zgx::scene::Effects, [f32; 4], zgx::scene::BlurFade);
#[derive(Clone)]
struct Draw {
    /// How its quads are drawn; set by `push_draw`.
    shading: Shading,
    /// A backdrop filter: its bounds, effects and corner radii. Boxed: few
    /// draws have one, and a frame copies every draw a few times.
    blur: Option<Box<Backdrop>>,
    start: u32,
    end: u32,
    clip: Rect,
    /// Union of this draw's quads: nothing outside it is ever touched.
    bounds: Rect,
    image: Option<u64>,
    layer: Option<NodeId>,
}
/// A frame's damage, encoded at presentation so it can be drawn into the
/// next retained target and the drawable in one pass (see `present_single_pass`).
struct Deferred {
    vertices: wgpu::Buffer,
    draws: Vec<Draw>,
    regions: Vec<(Rect, (u32, u32, u32, u32))>,
    viewport: Option<wgpu::BindGroup>,
    /// The last filter's vertical half, drawn before `draws`.
    blur: Option<VerticalBlur>,
    /// Clear each region first. False for the tail after a backdrop filter:
    /// the passes before it already cleared and drew the regions.
    clear: bool,
    /// No two regions share a pixel (`merge_damage`), so every clear can
    /// precede every draw without redrawing an overlap twice.
    disjoint: bool,
    /// Per region, the first quad to draw (see `occluded_from`).
    first: Vec<u32>,
    /// Draw into the drawable alone, leaving the retained target as it was
    /// (the next frame then repaints everything): the window changed whole
    /// this frame and the last, so the target is likely to be repainted whole
    /// again before any of it is reused. Saves writing every pixel twice.
    direct: bool,
    /// The polyline strokes' points (group 2), if it draws any.
    points: Option<wgpu::BindGroup>,
}
/// A batch of backdrop filters' last step: each blur drawn back over the
/// original pixels, one draw per filter and damaged output (see
/// `GpuRenderer::blur`).
struct VerticalBlur {
    bind: wgpu::BindGroup,
    /// The filter (its index in the batch) and output of each draw.
    draws: Vec<(u32, Scissor)>,
    /// Drawn with `BlurPipelines::mix` (else over a copy of each area).
    mixed: bool,
}
/// The blur drawn back by dual-source blending: the blur scaled by how much
/// of it shows, and that amount for the target's share.
pub(crate) const BLUR_MIX: &str = "struct Mixed { @location(0) @blend_src(0) color:vec4<f32>, @location(0) @blend_src(1) amount:vec4<f32> }
@fragment fn fs_mix(v:Vertex)->Mixed{let b=blurs[v.index];let a0=amount(b,v.p.xy);if a0<=0.{return Mixed(vec4(0.),vec4(0.));}let blend=blurred(b,v.p.xy);let a=a0*blend.weight;return Mixed(blend.color*a,vec4(a));}";
/// A filter's header in `blur.wgsl` (`Blur`).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlurRecord {
    bounds: [f32; 4],
    effect: [f32; 4],
    area: [f32; 4],
    shape: [f32; 4],
    ramp: [f32; 4],
    slots: [u32; 4],
}
/// A slot of the blur atlas (`Slot` in `blur.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct SlotRecord {
    atlas: [f32; 4],
    region: [f32; 4],
    owner: [u32; 4],
}
/// A batch of backdrop filters planned for the atlas (`GpuRenderer::plan_blur`).
struct BlurPlan {
    blurs: Vec<BlurRecord>,
    /// Each slot with its size in texels and whether it is blurred (else a
    /// copy of an area).
    slots: Vec<(SlotRecord, (u32, u32), bool)>,
    /// Per-pass slot draws: `(slot_index, atlas_scissor, needs_reduce, blurred)`.
    /// A slot with a dead interior hole splits into up to four perimeter strips;
    /// factor-1 blurred slots skip `reduce` and sample the target directly in `across`.
    slot_draws: Vec<(u32, Scissor, bool, bool)>,
    /// The filter and output of each draw back.
    draws: Vec<(u32, Scissor)>,
    mixed: bool,
}
/// A backdrop filter a damaged region reaches: its bounds and clip, the
/// outputs it draws, its effects and corner radii.
struct Filter {
    bounds: Rect,
    clip: Rect,
    outputs: Vec<Rect>,
    effects: zgx::scene::Effects,
    corners: [f32; 4],
    fade: zgx::scene::BlurFade,
}
/// Backdrop blur pipelines (blur.wgsl): average each area down into its
/// atlas slots, blur them across and down at that size, then draw them back
/// over the target, mixed by dual-source blending (`mix`) where the device
/// has it, else over a copy of the area's pixels, into the target or, at
/// presentation, the target and a drawable of `both`'s format.
#[derive(Clone)]
struct BlurPipelines {
    shader: wgpu::ShaderModule,
    /// Shared by every pipeline so one bind group layout serves each.
    layout: wgpu::BindGroupLayout,
    linear: wgpu::Sampler,
    reduce: wgpu::RenderPipeline,
    across: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    vertical: wgpu::RenderPipeline,
    mix: Option<wgpu::RenderPipeline>,
    both: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
}
impl BlurPipelines {
    fn new(device: &wgpu::Device) -> Self {
        // Dual-source blending needs the WGSL extension enabled for the whole
        // module, which only devices with the feature accept.
        let dual = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING);
        let source = if dual {
            format!(
                "enable dual_source_blending;\n{}\n{BLUR_MIX}",
                include_str!("blur.wgsl")
            )
        } else {
            include_str!("blur.wgsl").to_owned()
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("backdrop blur"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let records = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop blur"),
            entries: &[
                texture(0),
                texture(1),
                records(2),
                records(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline = |entry, format| {
            let target = Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            });
            Self::pipeline(device, &shader, Some(&layout), entry, &[target])
        };
        let (reduce, across, down, vertical) = (
            pipeline("fs_reduce", BLUR_FORMAT),
            pipeline("fs_across", BLUR_FORMAT),
            pipeline("fs_down", BLUR_FORMAT),
            pipeline("fs", FORMAT),
        );
        // Bilinear: each sample averages up to four texels (see blur.wgsl).
        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("backdrop blur"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        // out = blur * amount + target * (1 - amount), every channel.
        let mix = dual.then(|| {
            let component = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                operation: wgpu::BlendOperation::Add,
            };
            let target = Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: Some(wgpu::BlendState {
                    color: component,
                    alpha: component,
                }),
                write_mask: wgpu::ColorWrites::ALL,
            });
            Self::pipeline(device, &shader, Some(&layout), "fs_mix", &[target])
        });
        Self {
            shader,
            layout,
            linear,
            reduce,
            across,
            down,
            vertical,
            mix,
            both: None,
        }
    }
    fn pipeline(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        layout: Option<&wgpu::BindGroupLayout>,
        entry: &str,
        targets: &[Option<wgpu::ColorTargetState>],
    ) -> wgpu::RenderPipeline {
        let layout = layout.map(|layout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("vertical blur"),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            })
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("backdrop blur"),
            layout: layout.as_ref(),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets,
            }),
            multiview_mask: None,
            cache: None,
        })
    }
    /// The pipeline drawing `blur` back over the target.
    fn drawing(&self, blur: &VerticalBlur) -> &wgpu::RenderPipeline {
        match &self.mix {
            Some(mix) if blur.mixed => mix,
            _ => &self.vertical,
        }
    }
    /// The vertical pipeline writing the target and a `format` drawable.
    fn both(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> &wgpu::RenderPipeline {
        if self.both.as_ref().is_none_or(|(f, _)| *f != format) {
            let target = |format| {
                Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })
            };
            let pipeline = Self::pipeline(
                device,
                &self.shader,
                Some(&self.layout),
                "fs_both",
                &[target(FORMAT), target(format)],
            );
            self.both = Some((format, pipeline));
        }
        &self.both.as_ref().expect("created above").1
    }
}
/// Backdrop filters' scratch: two atlases at least the size a batch's slots
/// need, the blur passes rendering from one into the other.
struct BlurScratch {
    atlas: [wgpu::Texture; 2],
}
/// The spare retained target with the views and bind groups it needs.
struct Retained {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    copy_bind: Option<wgpu::BindGroup>,
    blit_bind: Option<wgpu::BindGroup>,
}
/// Pipelines writing the retained target and a drawable of `format` at once.
struct SinglePass {
    format: wgpu::TextureFormat,
    copy: wgpu::RenderPipeline,
    /// Into the next retained target and the drawable.
    both: PickedPipelines,
    /// Into the drawable alone (`Deferred::direct`).
    direct: PickedPipelines,
}
/// A surface of the renderer's own a window presents through.
#[cfg(target_os = "macos")]
type OwnSurface = layer_present::Buffer;
#[cfg(windows)]
type OwnSurface = dxgi_present::Buffer;
/// Presentation through surfaces of the renderer's own, which keep what they
/// held: macOS's (`layer_present`) and Windows' swap chain
/// (`dxgi_present`).
#[cfg(target_os = "macos")]
struct BaseStrip {
    /// Device-pixel rectangle in the full window: `(x, y, width, height)`.
    px: (u32, u32, u32, u32),
    /// Logical rectangle in the renderer's coordinate space (`px / scale`).
    rect: Rect,
    buffers: Vec<(OwnSurface, Option<u64>)>,
    shown: Option<usize>,
    current: Option<usize>,
    frame: u64,
    history: std::collections::VecDeque<(u64, Vec<Scissor>)>,
    changed: Vec<Scissor>,
    catch_up: Vec<Scissor>,
    fresh: bool,
    kept: Option<Box<Kept>>,
    pending_encoder: Option<wgpu::CommandEncoder>,
    pending_submission: Option<wgpu::SubmissionIndex>,
    metal_inflight: Option<metal_frame::CommandBuffer>,
}

#[cfg(target_os = "macos")]
impl BaseStrip {
    fn new(px: (u32, u32, u32, u32), rect: Rect) -> Self {
        Self {
            px,
            rect,
            buffers: Vec::new(),
            shown: None,
            current: None,
            frame: 0,
            history: std::collections::VecDeque::new(),
            changed: Vec::new(),
            catch_up: Vec::new(),
            fresh: true,
            kept: None,
            pending_encoder: None,
            pending_submission: None,
            metal_inflight: None,
        }
    }
    fn presented(&mut self, index: usize) {
        self.frame += 1;
        let frame = self.frame;
        self.buffers[index].1 = Some(frame);
        self.shown = Some(index);
        let changed = std::mem::take(&mut self.changed);
        self.history.push_back((frame, changed));
        if self.history.len() > LAYER_HISTORY {
            self.history.pop_front();
        }
    }
}

/// Partition `(0, 0, width, height) \ hole` into up to 4 disjoint device-pixel
/// strips (Top, Bottom, Left, Right). Snaps `hole` strictly inward to whole
/// device pixels and returns `None` unless the hole removes at least 50% of the
/// window's pixels.
#[cfg(any(target_os = "macos", test))]
fn compute_base_strips(
    hole: Rect,
    width: u32,
    height: u32,
    scale: f32,
) -> Option<Vec<((u32, u32, u32, u32), Rect)>> {
    if width == 0 || height == 0 || !scale.is_finite() || scale <= 0. {
        return None;
    }
    let hx0 = ((hole.x * scale).ceil() as i64).clamp(0, width as i64) as u32;
    let hy0 = ((hole.y * scale).ceil() as i64).clamp(0, height as i64) as u32;
    let hx1 = (((hole.x + hole.width) * scale).floor() as i64).clamp(hx0 as i64, width as i64) as u32;
    let hy1 = (((hole.y + hole.height) * scale).floor() as i64).clamp(hy0 as i64, height as i64) as u32;
    let hw = hx1.saturating_sub(hx0);
    let hh = hy1.saturating_sub(hy0);
    let hole_px = hw as u64 * hh as u64;
    let total_px = width as u64 * height as u64;
    if hole_px * 2 < total_px {
        return None;
    }
    let to_rect = |(x, y, w, h): (u32, u32, u32, u32)| {
        Rect::new(
            x as f32 / scale,
            y as f32 / scale,
            w as f32 / scale,
            h as f32 / scale,
        )
    };
    let mut out = Vec::with_capacity(4);
    if hy0 > 0 {
        let px = (0, 0, width, hy0);
        out.push((px, to_rect(px)));
    }
    if hy1 < height {
        let px = (0, hy1, width, height - hy1);
        out.push((px, to_rect(px)));
    }
    if hx0 > 0 && hy1 > hy0 {
        let px = (0, hy0, hx0, hy1 - hy0);
        out.push((px, to_rect(px)));
    }
    if hx1 < width && hy1 > hy0 {
        let px = (hx1, hy0, width - hx1, hy1 - hy0);
        out.push((px, to_rect(px)));
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(own_surfaces)]
#[derive(Default)]
struct LayerPresent {
    #[cfg(target_os = "macos")]
    layer: Option<layer_present::Layer>,
    /// Windows: the swap chain whose buffers are the surfaces.
    #[cfg(windows)]
    chain: Option<dxgi_present::Chain>,
    /// Windows: whether its buffers come back as they were presented.
    #[cfg(windows)]
    watch: dxgi_present::Watch,
    /// Surfaces, each with the frame it holds (None: none yet).
    buffers: Vec<(OwnSurface, Option<u64>)>,
    /// The surface the layer shows: the last presented frame.
    shown: Option<usize>,
    /// The surface the next frame draws into (the retained target).
    current: Option<usize>,
    /// Frames presented so far.
    frame: u64,
    /// Pixels each recent frame changed, oldest first.
    history: std::collections::VecDeque<(u64, Vec<Scissor>)>,
    /// Pixels the frame being drawn changes so far.
    changed: Vec<Scissor>,
    /// Regions the current surface takes from the shown one before the
    /// frame draws (`begin_layer_frame`).
    catch_up: Vec<Scissor>,
    /// Disjoint base-plane strips around an opaque native view (`set_base_hole`).
    #[cfg(target_os = "macos")]
    strips: Vec<BaseStrip>,
    /// Queued strip layout transition, applied at the next `render` so the old
    /// frame remains visible until the new tiles swap atomically in `present_layer`.
    #[cfg(target_os = "macos")]
    pending_strips: Option<Vec<((u32, u32, u32, u32), Rect)>>,
    /// The currently active opaque hole, if strip mode is active.
    #[cfg(target_os = "macos")]
    base_hole: Option<Rect>,
    /// The host's requested opaque hole (`set_base_hole`), re-applied once any
    /// temporary blocker (such as a base-plane backdrop blur) ends.
    #[cfg(target_os = "macos")]
    desired_hole: Option<Rect>,
    /// Frames come at the display's full rate (`GpuRenderer::set_full_rate`):
    /// a third surface is kept for them, and the layer queues them.
    #[cfg(target_os = "macos")]
    full_rate: bool,
    /// Since full-rate frames stopped, until when the video layer stays
    /// (`VIDEO_LINGER`); `None` while they come, or once it went.
    #[cfg(target_os = "macos")]
    video_until: Option<std::time::Instant>,
    /// When the window last changed size. Frames show on the plain layer
    /// until `RESIZE_SETTLE` after it (`Layer::show_plain`).
    #[cfg(target_os = "macos")]
    resized_at: Option<std::time::Instant>,
    /// The layer to present into instead of the window's (an overlay plane).
    #[cfg(target_os = "macos")]
    host: Option<objc2::rc::Retained<objc2_quartz_core::CALayer>>,
    /// Frames show on the plain layer until then (`present_plain_for`), or
    /// always (`plain_only`): they change in the caller's transaction.
    #[cfg(target_os = "macos")]
    plain_until: Option<std::time::Instant>,
    #[cfg(target_os = "macos")]
    plain_only: bool,
    /// Native views share the window (`present_with_native_views`): frames
    /// show on the plain layer, in the transaction that moves them.
    #[cfg(target_os = "macos")]
    with_natives: bool,
}
#[cfg(own_surfaces)]
impl LayerPresent {
    /// Whether a scroll can copy from the shown surface: there is one, it
    /// holds the newest frame presented, and it isn't the surface the next
    /// frame draws into (Windows: the swap chain's back buffer, which a
    /// present that didn't flip leaves the same). Otherwise what scrolls
    /// repaints.
    fn holds_last_shown(&self) -> bool {
        let Some(shown) = self.shown else {
            return false;
        };
        #[cfg(windows)]
        if self.chain.as_ref().is_none_or(|chain| chain.current() == shown) {
            return false;
        }
        self.buffers.get(shown).is_some_and(|(_, held)| *held == Some(self.frame))
    }
    /// What surface `index` lacks of the latest frame before a frame draws
    /// into it: the changes of every frame since the one it holds (all of it
    /// once those are no longer kept); none when the frame repaints
    /// everything (`whole`) or it holds the latest.
    fn catch_up_for(&self, index: usize, whole: bool, width: u32, height: u32) -> Vec<Scissor> {
        let held = self.buffers[index].1;
        let latest = self.shown.and_then(|shown| self.buffers[shown].1);
        catch_up(&self.history, held, latest, whole, (width, height))
    }
    /// Surface `index` was shown: it holds the newest frame, whose changes
    /// join the history.
    fn presented(&mut self, index: usize) {
        self.frame += 1;
        let frame = self.frame;
        self.buffers[index].1 = Some(frame);
        self.shown = Some(index);
        let changed = std::mem::take(&mut self.changed);
        self.history.push_back((frame, changed));
        if self.history.len() > LAYER_HISTORY {
            self.history.pop_front();
        }
    }
}
/// What a surface holding frame `held` lacks of frame `latest` (the one
/// shown), from `history`, the changes of recent frames: see
/// `LayerPresent::catch_up_for`. All of a `size` surface once the frames
/// after `held` are no longer kept.
#[cfg(own_surfaces)]
fn catch_up(
    history: &std::collections::VecDeque<(u64, Vec<Scissor>)>,
    held: Option<u64>,
    latest: Option<u64>,
    whole: bool,
    (width, height): (u32, u32),
) -> Vec<Scissor> {
    match (whole, latest) {
        (true, _) | (false, None) => Vec::new(),
        (false, Some(latest)) if held == Some(latest) => Vec::new(),
        (false, Some(_)) => match held {
            // The changes of every frame since the one it holds.
            Some(held) if history.front().is_some_and(|(f, _)| *f <= held + 1) => history
                .iter()
                .filter(|(frame, _)| *frame > held)
                .flat_map(|(_, changed)| changed.iter().copied())
                .collect(),
            _ => vec![(0, 0, width, height)],
        },
    }
}
#[cfg(all(test, own_surfaces))]
mod catch_up_tests {
    use super::catch_up;
    #[test]
    fn a_surface_takes_the_changes_since_the_frame_it_holds() {
        let history: std::collections::VecDeque<_> = [
            (3, vec![(0, 0, 4, 4)]),
            (4, vec![(10, 0, 4, 4)]),
            (5, vec![(20, 0, 4, 4), (30, 0, 2, 2)]),
        ]
        .into();
        let size = (100, 50);
        // Two frames behind: the changes of 4 and 5.
        assert_eq!(
            catch_up(&history, Some(3), Some(5), false, size),
            [(10, 0, 4, 4), (20, 0, 4, 4), (30, 0, 2, 2)]
        );
        // Holding the shown frame, or drawn whole: nothing to take.
        assert!(catch_up(&history, Some(5), Some(5), false, size).is_empty());
        assert!(catch_up(&history, Some(3), Some(5), true, size).is_empty());
        // None shown yet: the frame draws whole.
        assert!(catch_up(&history, None, None, false, size).is_empty());
        // Never drawn, or behind what the history keeps: all of it.
        assert_eq!(
            catch_up(&history, None, Some(5), false, size),
            [(0, 0, 100, 50)]
        );
        assert_eq!(
            catch_up(&history, Some(1), Some(5), false, size),
            [(0, 0, 100, 50)]
        );
        // Just inside it: the frame after the one held is the oldest kept.
        assert_eq!(
            catch_up(&history, Some(2), Some(5), false, size).len(),
            4,
            "frames 3, 4 and 5"
        );
    }
}
/// Windows: the swap chain's buffers go before the chain they are of
/// (`dxgi_present::Chain::release`).
#[cfg(windows)]
impl Drop for LayerPresent {
    fn drop(&mut self) {
        if let Some(chain) = &self.chain {
            chain.release(self.buffers.drain(..).map(|(buffer, _)| buffer));
        }
    }
}
#[cfg(target_os = "macos")]
impl LayerPresent {
    /// For `ZGX_PRESENT_LOG`: which plane this presents.
    fn plane(&self) -> &'static str {
        if self.plain_only { "overlay" } else { "base" }
    }
    /// Per surface, whether the layer may still show it: the one on screen
    /// and any queued after it. Without word from the layer, the two latest.
    fn busy(&self) -> Vec<bool> {
        let displayed = self.layer.as_ref().and_then(|layer| layer.displayed());
        let on_screen = displayed.and_then(|id| {
            self.buffers
                .iter()
                .find(|(buffer, _)| buffer.surface.id() == id)
                .and_then(|(_, frame)| *frame)
        });
        let latest = self.frame;
        self.buffers
            .iter()
            .map(|(_, held)| match (held, on_screen) {
                (None, _) => false,
                (Some(held), Some(on_screen)) => *held >= on_screen,
                (Some(held), None) => held + 2 > latest,
            })
            .collect()
    }
}
/// Surfaces a window presents through at most: one on screen, one queued,
/// and one drawn.
#[cfg(target_os = "macos")]
const LAYER_BUFFERS: usize = 3;
/// Frames of changes kept to bring a surface up to date (older ones copy all).
#[cfg(own_surfaces)]
const LAYER_HISTORY: usize = 8;
/// How long after a size change frames keep to the plain layer, so a live
/// resize's frames land with its window sizes before queueing resumes.
#[cfg(target_os = "macos")]
const RESIZE_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);
/// `ZGX_PRESENT_VIDEO`: frames at the display's full rate are queued on a
/// video layer (`AVSampleBufferDisplayLayer`) instead of shown as the plain
/// layer's tiles, as they were until tiles were measured better (2026-10-25,
/// animate at 120 Hz: CPU 4.84% → 4.03%, memory 253 → 242 MB, the 99th
/// percentile frame interval 20.6 → 17.7 ms, and 13.6 ms with the host
/// aligning frames to refreshes; GPU power and the window server's GPU the
/// same). Kept for a release, to compare with.
#[cfg(target_os = "macos")]
static VIDEO_AT_FULL_RATE: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| zgx::env::var_os("ZGX_PRESENT_VIDEO").is_some());
/// `ZGX_PRESENT_ORDER=0`: the GPU wait runs before the pacing handover
/// (`before_present`), as presents did, instead of overlapping it.
#[cfg(target_os = "macos")]
static WAIT_OVERLAPS_PACING: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| zgx::env::var_os("ZGX_PRESENT_ORDER").is_none_or(|v| v != "0"));
/// `ZGX_GPU_WARM=0`: the first input after a window idled (`trim`) no longer
/// wakes the GPU ahead of its frame (`GpuRenderer::warm_up`). Measured
/// (2026-10-26, the mail example after idle, 8 gestures a cell): the first
/// frame's present 6.7 → 1.7 ms, the second frame's time and the CPU and
/// instructions per frame shown, at rest and animating, unchanged.
#[cfg(target_os = "macos")]
static WARM_AFTER_IDLE: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| zgx::env::var_os("ZGX_GPU_WARM").is_none_or(|v| v != "0"));
/// `ZGX_DXGI_PRESENT=0`: a Windows window presents through wgpu's swap
/// chain, copying the retained frame into it each frame, as it did until
/// its own was measured better (2026-10-26, RTX 4090, against wgpu's:
/// app GPU 33 to 45% less in animate, vlist, lab, 12% in heavy; the
/// compositor's GPU 16% less in animate and its CPU 7 to 25% less; cycles
/// a frame 2 to 5% fewer; startup to the first text 346 → 280 ms). Kept
/// for a release, to compare with.
#[cfg(windows)]
static DXGI_PRESENT: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| zgx::env::var_os("ZGX_DXGI_PRESENT").is_none_or(|v| v != "0"));
/// Cleared by `stop_own_swap_chains`: windows made from then on present
/// through wgpu's swap chain.
#[cfg(windows)]
static OWN_CHAINS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Windows: present windows made from now on through wgpu's swap chain, not
/// one of the renderer's own shown through DirectComposition, for the rest of
/// the run (as `ZGX_DXGI_PRESENT=0`). For a machine whose compositor never
/// showed the own one's presents (`GpuRenderer::presents_never_shown`).
pub fn stop_own_swap_chains() {
    #[cfg(windows)]
    OWN_CHAINS.store(false, std::sync::atomic::Ordering::Relaxed);
}
/// How long the video layer outlasts full-rate frames (`LayerPresent::video_until`).
#[cfg(target_os = "macos")]
const VIDEO_LINGER: std::time::Duration = std::time::Duration::from_secs(1);
/// A pass's pipelines for each shading, and the one clearing a region.
struct PickedPipelines {
    full: wgpu::RenderPipeline,
    clear: wgpu::RenderPipeline,
    basic: wgpu::RenderPipeline,
    opaque: wgpu::RenderPipeline,
    /// Made when a frame first draws polylines (`picks`).
    polyline: std::cell::OnceCell<wgpu::RenderPipeline>,
}
impl PickedPipelines {
    /// Its pipelines, the polyline one made first if `make` and `polylines`.
    fn picks(&self, polylines: bool, make: impl FnOnce() -> wgpu::RenderPipeline) -> Picks<'_> {
        Picks {
            full: &self.full,
            clear: &self.clear,
            basic: &self.basic,
            opaque: &self.opaque,
            polyline: polylines.then(|| self.polyline.get_or_init(make)),
        }
    }
}
/// Pipelines for each shading, and the one clearing a region (see
/// `GpuRenderer::encode_damage`).
#[derive(Clone, Copy)]
struct Picks<'p> {
    full: &'p wgpu::RenderPipeline,
    clear: &'p wgpu::RenderPipeline,
    basic: &'p wgpu::RenderPipeline,
    opaque: &'p wgpu::RenderPipeline,
    /// For frames drawing polylines.
    polyline: Option<&'p wgpu::RenderPipeline>,
}
impl<'p> Picks<'p> {
    fn get(&self, shading: Shading) -> &'p wgpu::RenderPipeline {
        match shading {
            Shading::Full
            | Shading::Fill(_)
            | Shading::Filter(_)
            | Shading::Blend
            | Shading::FilterBlend(_)
            | Shading::ImageEffect => self.full,
            Shading::Basic => self.basic,
            Shading::Opaque => self.opaque,
            Shading::Polyline => self.polyline.expect("made for a frame with polylines"),
        }
    }
}
/// A run of draws encoded as one instanced call.
struct Batch {
    rect: Rect,
    source: (Option<u64>, Option<NodeId>),
    shading: Shading,
    start: u32,
    end: u32,
    /// Device pixels its draws cover, and of them those drawn with a
    /// costlier shader than their own (see `merged_shading`).
    pixels: f32,
    promoted: f32,
}
/// Device pixels a batch may draw with a costlier shader than they need, to
/// join neighbours of another shading into one draw call: a draw costs the
/// driver thousands of instructions, shading a small area costs little.
/// Blending opaque quads costs the GPU little more.
const PROMOTED_PIXELS: f32 = 16_384.;
/// As `PROMOTED_PIXELS`, into the full shader, whose cost per pixel is a
/// multiple of the basic one's: at 16K a batch, text promoted beside its
/// rounded panels raised the heavy dashboard's GPU cycles 5 to 8%. Icons,
/// dots and chips still join. (An early return in `shade` for plain quads,
/// computing `basic`'s colour, does not make promotion cheap: the cost is
/// the full shader's registers and flat varyings, which a branch keeps,
/// and the test slowed the quads that need it. Measured: headless GPU time
/// per frame, heavy stream +3.5% with promotion, heavy both's own +1.3%.)
const PROMOTED_FULL_PIXELS: f32 = 1024.;
/// The shading drawing both `a` and `b`, if one can: the full shader draws
/// every basic quad, and blending every opaque one, to the same bytes (see
/// `shading`). Shader fills and image effects keep their own pipelines.
fn merged_shading(a: Shading, b: Shading) -> Option<Shading> {
    let cost = |shading| match shading {
        Shading::Opaque => Some(0),
        Shading::Basic => Some(1),
        Shading::Full => Some(2),
        Shading::Fill(_)
        | Shading::Filter(_)
        | Shading::Blend
        | Shading::FilterBlend(_)
        | Shading::ImageEffect
        | Shading::Polyline => None,
    };
    Some(if cost(a)? >= cost(b)? { a } else { b })
}
fn quad_bounds(quads: &[Quad]) -> Rect {
    quads
        .iter()
        .map(quad_rect)
        .reduce(|a, b| a.union(b))
        .unwrap_or_default()
}
/// A quad's rectangle. Bands of a split panel measure back from its far
/// edge (`push_panel`): a negative width or height.
fn quad_rect(quad: &Quad) -> Rect {
    let [x, y, w, h] = quad.rect;
    let rect = Rect::new(x.min(x + w), y.min(y + h), w.abs(), h.abs());
    if quad.options[2] < 0.5 {
        return rect;
    }
    // Transformed (an affine image or layer): where its corners land.
    let [a, c, b, d] = quad.shape;
    let [tx, ty, ..] = quad.border;
    zgx::affine::Affine { a, b, c, d, tx, ty }.bounds(rect)
}
/// Shapes using exactly the same font selection and line metrics as the renderer.
pub fn measure_text(
    fonts: &mut FontSystem,
    text: &str,
    size: f32,
    width: Option<f32>,
) -> (f32, f32) {
    text::ShapedText::new(fonts, text, size, width).size()
}
/// The GPU an interface draws on: the integrated one of a machine with two,
/// which keeps a laptop's discrete GPU asleep. Windows: unless no display
/// hangs off that one and one does off the high-performance GPU, as on a
/// desktop whose processor's graphics are on beside the card its monitors
/// are plugged into (`system::low_power_gpu_drives_no_display`): the
/// interface then drew on a GPU of two compute units, every frame copied
/// across to the card showing it (most likely what a Ryzen 7900X beside an
/// RX 9070 XT did, with wrong and mirrored glyphs and stray blocks while
/// typing, and a driver timeout). `ZGX_GPU_POWER=low` or `high` decides
/// instead.
fn power_preference() -> wgpu::PowerPreference {
    match zgx::env::var("ZGX_GPU_POWER").as_deref() {
        Ok("low") => return wgpu::PowerPreference::LowPower,
        Ok("high") => return wgpu::PowerPreference::HighPerformance,
        _ => {}
    }
    #[cfg(windows)]
    if system::low_power_gpu_drives_no_display() {
        return wgpu::PowerPreference::HighPerformance;
    }
    wgpu::PowerPreference::LowPower
}
/// `ZGX_<name>=0` or `1` (any other value: on), if set.
fn switch(name: &str) -> Option<bool> {
    zgx::env::var_os(name).map(|value| value != "0")
}
/// `ZGX_GPU_SOFTWARE=1`: Windows draws on WARP, Direct3D 12's software
/// rasterizer, and opens no device on a GPU, so no GPU driver runs in the
/// process. For a machine whose driver is suspected (a host sets it before
/// any thread starts).
#[cfg(windows)]
fn software_only() -> bool {
    switch("ZGX_GPU_SOFTWARE").unwrap_or(false)
}
#[cfg(windows)]
thread_local! {
    static GPU_REQUIRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Run `make` with contexts it makes on this thread failing where only
/// software would draw (Windows' WARP), unless `ZGX_GPU_SOFTWARE` asks for it:
/// for a host that would rather try again than draw on the processor.
#[cfg(windows)]
pub fn requiring_gpu<T>(make: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            GPU_REQUIRED.set(self.0);
        }
    }
    let _restore = Restore(GPU_REQUIRED.replace(true));
    make()
}
/// The adapter DXGI ranks first for `power`, a GPU before software, with a
/// device opened on it alone (none when Direct3D 12 isn't the instance's
/// backend). wgpu's
/// `request_adapter` opens a Direct3D 12 device on every adapter to rank them,
/// and each driver keeps its memory after the device is released: 20 MiB for
/// a second adapter (an indirect display's) on an NVIDIA machine.
/// With crates.io's wgpu-hal, which lacks it (`zgx_wgpu_hal_patched`, see
/// build.rs), none: `request_adapter` ranks the adapters.
#[cfg(all(windows, not(zgx_wgpu_hal_patched)))]
fn preferred_dx12_adapter(_: &wgpu::Instance, _: wgpu::PowerPreference) -> Option<wgpu::Adapter> {
    None
}
#[cfg(all(windows, zgx_wgpu_hal_patched))]
fn preferred_dx12_adapter(
    instance: &wgpu::Instance,
    power: wgpu::PowerPreference,
) -> Option<wgpu::Adapter> {
    // SAFETY: the hal instance is only read (DXGI's adapters listed, one
    // exposed), never destroyed or changed.
    let hal = unsafe { instance.as_hal::<wgpu::hal::api::Dx12>() }?;
    let exposed = if software_only() || inject::gpu_closed() {
        hal.expose_software_adapter()?
    } else {
        hal.expose_preferred_adapter(power)?
    };
    // SAFETY: the adapter was exposed from this instance's own hal instance.
    Some(unsafe { instance.create_adapter_from_hal(exposed) })
}
/// Keep the shaders FXC compiles in the user's local app data between
/// launches (`vendor/wgpu-hal/ZGX_PATCH.md`): a window's first frame
/// compiled its pipelines' shaders every launch, 45 ms of a 280 ms start.
#[cfg(all(windows, zgx_wgpu_hal_patched))]
fn keep_compiled_shaders() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(|local| std::path::PathBuf::from(local).join("zgx\\shaders"));
        wgpu::hal::dx12::set_shader_cache_dir(dir);
    });
}
#[cfg(not(all(windows, zgx_wgpu_hal_patched)))]
fn keep_compiled_shaders() {}
/// What a `GpuContext` holds that another thread can make (`GpuContext::prepare`).
struct Prepared {
    lost: Arc<std::sync::Mutex<Option<String>>>,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
    fonts: font_cache::PreparedFonts,
    texture_layout: wgpu::BindGroupLayout,
    viewport_layout: wgpu::BindGroupLayout,
    quad_layout: wgpu::PipelineLayout,
    linear_sampler: wgpu::Sampler,
    linear_mipmap_sampler: wgpu::Sampler,
    mapped_uploads: bool,
    vertex_ring: bool,
    fills: Arc<FillCache>,
    layer_fills: Arc<FillCache>,
    /// The pipelines compiled ahead (warm.rs).
    #[cfg(target_os = "macos")]
    ahead: warm::Owner,
}
/// Set by `first_frame_unseen`, cleared by `frames_seen`.
#[cfg(target_os = "macos")]
static FRAMES_UNSEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The frames a window presents from now are out of sight (macOS) until
/// `frames_seen`: the host keeps that window transparent meanwhile, so they
/// are handed over without waiting for the GPU to finish them. The first
/// frame's wait was the longest of a launch (130 to 140 ms in a VM, though
/// the GPU had little to do), and the second's then waited behind it, all on
/// the main thread, before the host could go on. Only a window's first
/// frames (`UNSEEN_FRAMES`): a host that never says they're seen still gets
/// its waits after those.
pub fn first_frame_unseen() {
    #[cfg(target_os = "macos")]
    FRAMES_UNSEEN.store(true, std::sync::atomic::Ordering::Relaxed);
}
/// The window `first_frame_unseen` was for shows: its frames wait for the
/// GPU again.
pub fn frames_seen() {
    #[cfg(target_os = "macos")]
    FRAMES_UNSEEN.store(false, std::sync::atomic::Ordering::Relaxed);
}
#[cfg(target_os = "macos")]
const UNSEEN_FRAMES: u64 = 16;
/// The context `GpuContext::prepare_early` started making, for the first
/// `prepare_in_background` to take.
static EARLY: std::sync::Mutex<Option<PendingGpuContext>> = std::sync::Mutex::new(None);
/// A `GpuContext` being made on another thread (`GpuContext::prepare_in_background`).
pub struct PendingGpuContext(Option<std::thread::JoinHandle<Result<Prepared, GpuError>>>);
impl PendingGpuContext {
    /// The context, once made: waits for it if it is not done yet. Errors
    /// as `GpuContext::new` does (no thread to make it on: a `GpuError` too).
    pub fn join(self) -> Result<GpuContext, GpuError> {
        let handle = self
            .0
            .ok_or_else(|| GpuError("no thread to make the GPU context on".into()))?;
        let prepared = handle
            .join()
            .map_err(|_| GpuError("making the GPU context panicked".into()))??;
        Ok(GpuContext::finish(prepared))
    }
}
/// Shared native GPU device, pipelines, and font database. Clone this cheaply for
/// additional windows; render targets/atlases remain owned by each renderer.
#[derive(Clone)]
pub struct GpuContext {
    inner: Rc<GpuContextInner>,
}
struct GpuContextInner {
    /// Why the device was lost (driver reset, removal, `debug_lose_device`):
    /// set from wgpu's callback, from any thread.
    lost: Arc<std::sync::Mutex<Option<String>>>,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
    fonts: Rc<RefCell<FontSystem>>,
    /// Shaped text shared by layout measurement and every renderer.
    text_cache: Rc<RefCell<prepared::TextCache>>,
    quads: QuadPipelines,
    /// Bind group layouts of the quad pipelines: texture and sampler, viewport.
    texture_layout: wgpu::BindGroupLayout,
    viewport_layout: wgpu::BindGroupLayout,
    /// Shared linear samplers reused across atlas, layer, and image bind groups.
    linear_sampler: wgpu::Sampler,
    linear_mipmap_sampler: wgpu::Sampler,
    /// Vertex and small uniform uploads are CPU-mapped instead of copied
    /// (memory the CPU and GPU share).
    mapped_uploads: bool,
    /// Per-frame vertices are CPU-written in a ring of buffers the GPU reads
    /// (`upload::MappedRing`): with unified memory, and on Direct3D 12.
    vertex_ring: bool,
    /// For dual-output (single-pass presentation) pipelines.
    quad_layout: wgpu::PipelineLayout,
    /// Shader fills' pipelines by their source, compiled ahead by
    /// `compile_made_fills` or in the frame that first needs one.
    fills: Arc<FillCache>,
    /// Layer shaders' pipelines, as `fills`.
    layer_fills: Arc<FillCache>,
    /// Blended layers' pipelines by their layer shader's source (empty:
    /// plain), each compiled in the frame that first needs it.
    blends: FillCache,
    /// The device's backdrop pipelines. Each renderer adds its own drawable format.
    #[cfg(windows)]
    blur: Arc<std::sync::OnceLock<BlurPipelines>>,
    /// The pipelines compiled ahead (warm.rs), kept with the context.
    #[cfg(target_os = "macos")]
    #[allow(dead_code)]
    ahead: warm::Owner,
}
/// Shader fill pipelines on one device, by source (`None`: it doesn't
/// compile). A pipeline is the same for every window and every shader made
/// from the same source: the scripts loaded again make the same fills.
#[derive(Default)]
struct FillCache(std::sync::Mutex<FxHashMap<Arc<str>, Option<wgpu::RenderPipeline>>>);
impl FillCache {
    fn get(&self, source: &str) -> Option<Option<wgpu::RenderPipeline>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).get(source).cloned()
    }
    fn insert(&self, source: Arc<str>, pipeline: Option<wgpu::RenderPipeline>) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(source, pipeline);
    }
}
impl Drop for FillCache {
    fn drop(&mut self) {
        zgx::decoration::made_shaders::wake();
    }
}
/// A shader fill's pipeline from its source, if it compiles.
fn compile_fill(device: &wgpu::Device, layout: &wgpu::PipelineLayout, user: &str) -> Option<wgpu::RenderPipeline> {
    let source = fill_source(user);
    fill_validates(&source).then(|| {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shader fill"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        fill_pipeline(device, &module, layout, "zgx_fill")
    })
}
/// A layer shader's pipeline from its source, if it compiles.
fn compile_layer_fill(device: &wgpu::Device, layout: &wgpu::PipelineLayout, user: &str) -> Option<wgpu::RenderPipeline> {
    let source = filter_source(user);
    fill_validates(&source).then(|| {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("layer shader"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        fill_pipeline(device, &module, layout, "zgx_filter")
    })
}
/// Compile every shader fill the scripts make, as they make them, on
/// threads of their own: a fill's first frame then finds its pipeline ready
/// instead of compiling it (70 to 450 ms on Direct3D 12, about 120 ms on
/// Metal with no shader cache) while the window waits. A launch makes a
/// dozen or more at once, so `FILL_THREADS` compile beside each other. On
/// macOS they queue with the rest compiled ahead (warm.rs), layer shaders
/// first (for `prepare_filter`, in `layers`), then the fills, then the
/// fills for frames encoded with Metal directly (`metal_frame::warm_fill`).
/// Ends once the context is gone.
/// Compile and drop a blended layer shader (`zgx_filter_blended`) so
/// `ZGX_SHADER_RECORD` captures its MSL without pinning a wgpu pipeline.
#[cfg(target_os = "macos")]
fn compile_blended_layer_fill(
    device: &wgpu::Device,
    texture_layout: &wgpu::BindGroupLayout,
    viewport_layout: &wgpu::BindGroupLayout,
    user: &str,
) {
    let source = filter_source(user);
    if !fill_validates(&source) {
        return;
    }
    let backdrop = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("record blend backdrop"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("record blended layers"),
        bind_group_layouts: &[Some(texture_layout), Some(viewport_layout), Some(&backdrop)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("record blended layer shader"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let _ = blend_pipeline(device, &module, &layout, "zgx_filter_blended");
}

/// Under `ZGX_SHADER_RECORD` (build-time `ship-shaders.py` only), compile and
/// immediately drop all wgpu built-in shader pipelines so every fallback MSL
/// library is precompiled into the app bundle with zero runtime memory cost.
#[cfg(target_os = "macos")]
fn record_builtin_wgpu_shaders(
    device: &wgpu::Device,
    texture_layout: &wgpu::BindGroupLayout,
    viewport_layout: &wgpu::BindGroupLayout,
    quad_layout: &wgpu::PipelineLayout,
    ahead: &warm::Kept,
) {
    let (d, tl, vl, ql) = (
        device.clone(),
        texture_layout.clone(),
        viewport_layout.clone(),
        quad_layout.clone(),
    );
    ahead.spawn(warm::Priority::Later, move || {
        let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("record quads"),
            source: wgpu::ShaderSource::Wgsl(include_str!("draw.wgsl").into()),
        });
        let _ = quad_pipeline(&d, &shader, &ql, true, None, false);
        let _ = quad_pipeline(&d, &shader, &ql, false, None, false);
        let _ = quad_pipeline(&d, &shader, &ql, true, None, true);
        let _ = quad_pipeline(&d, &shader, &ql, false, None, true);
        let _ = copy_offset_pipeline(&d);
        let _ = blit_pipeline(&d, FORMAT, false);
        let _ = blit_pipeline(&d, wgpu::TextureFormat::Bgra8UnormSrgb, false);
        let poly_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("record polylines"),
            source: wgpu::ShaderSource::Wgsl(polyline_source().into()),
        });
        let points_layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("record polyline points"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let poly_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("record polylines"),
            bind_group_layouts: &[Some(&tl), Some(&vl), Some(&points_layout)],
            immediate_size: 0,
        });
        let _ = polyline_pipeline(&d, &poly_mod, &poly_layout, None, false);
        let img_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("record image effects"),
            source: wgpu::ShaderSource::Wgsl(image_effect_source().into()),
        });
        let _ = fill_pipeline(&d, &img_mod, &ql, "zgx_image_effect");
        let backdrop = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("record blend backdrop"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let blend_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("record blend"),
            bind_group_layouts: &[Some(&tl), Some(&vl), Some(&backdrop)],
            immediate_size: 0,
        });
        let blend_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("record blend"),
            source: wgpu::ShaderSource::Wgsl(blend_source().into()),
        });
        let _ = blend_pipeline(&d, &blend_mod, &blend_layout, "zgx_blended");
        let ns_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("record native surface"),
            source: wgpu::ShaderSource::Wgsl(include_str!("native_surface.wgsl").into()),
        });
        let _ = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("record native surface"),
            layout: None,
            module: &ns_mod,
            entry_point: Some("convert"),
            compilation_options: Default::default(),
            cache: None,
        });
        let up_mod = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("record texture upload"),
            source: wgpu::ShaderSource::Wgsl(include_str!("texture_upload.wgsl").into()),
        });
        let _ = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("record texture upload"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &up_mod,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: QUAD_STRIP,
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &up_mod,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        None::<()>
    });
    let (d, tl) = (device.clone(), texture_layout.clone());
    ahead.spawn(warm::Priority::Later, move || {
        let _ = BlurPipelines::new(&d);
        let _ = effects::EffectPipelines::new(&d, &tl);
        None::<()>
    });
}

fn compile_made_fills(
    device: wgpu::Device,
    layout: wgpu::PipelineLayout,
    cache: std::sync::Weak<FillCache>,
    layers: std::sync::Weak<FillCache>,
    #[cfg(target_os = "macos")] texture_layout: wgpu::BindGroupLayout,
    #[cfg(target_os = "macos")] viewport_layout: wgpu::BindGroupLayout,
    #[cfg(target_os = "macos")] ahead: warm::Kept,
) {
    let alive = cache.clone();
    #[cfg(target_os = "macos")]
    let compile = {
        let record = warm::recording_shaders();
        move |source: Arc<str>, layer: bool| {
            let _ = (&cache, &layers);
            // On macOS, frames are encoded directly with Metal (`MetalFrame`),
            // which only uses `MTLRenderPipelineState` and drops naga IR right
            // away. Compiling wgpu `RenderPipeline`s eagerly here pinned ~17 MB
            // of naga IR inside `wgpu-core`'s `RenderPipeline._shader_modules`
            // for unused fills/layer shaders; any wgpu fallback compiles lazily
            // on demand (`prepare_fill` / `prepare_filter`).
            // Under `ZGX_SHADER_RECORD` (build-time `ship-shaders.py` only),
            // compile and immediately drop every wgpu variant too so all
            // `.metallib` libraries ship with zero runtime memory cost.
            if layer {
                if record {
                    let (d, l, tl, vl, s) = (
                        device.clone(),
                        layout.clone(),
                        texture_layout.clone(),
                        viewport_layout.clone(),
                        source,
                    );
                    ahead.spawn(warm::Priority::Layers, move || {
                        let _ = compile_layer_fill(&d, &l, &s);
                        compile_blended_layer_fill(&d, &tl, &vl, &s);
                        None::<()>
                    });
                }
                return;
            }
            metal_frame::warm_fill(&device, source.clone(), &ahead);
            if record {
                let (d, l) = (device.clone(), layout.clone());
                ahead.spawn(warm::Priority::Fills, move || {
                    let _ = compile_fill(&d, &l, &source);
                    None::<()>
                });
            }
        }
    };
    #[cfg(not(target_os = "macos"))]
    let compile = {
        let (send, receive) = std::sync::mpsc::channel::<(Arc<str>, bool)>();
        let receive = Arc::new(std::sync::Mutex::new(receive));
        for _ in 0..FILL_THREADS {
            let layers = layers.clone();
            let (device, layout, cache, receive) = (
                device.clone(),
                layout.clone(),
                cache.clone(),
                receive.clone(),
            );
            let _ = std::thread::Builder::new()
                .name("zgx shader fills".into())
                .spawn(move || {
                    loop {
                        let next = receive.lock().unwrap_or_else(|e| e.into_inner()).recv();
                        let Ok((source, layer)) = next else { return };
                        let cache = if layer { &layers } else { &cache };
                        let Some(cache) = cache.upgrade() else { return };
                        if cache.get(&source).is_none() {
                            let compile = if layer { compile_layer_fill } else { compile_fill };
                            cache.insert(source.clone(), compile(&device, &layout, &source));
                        }
                    }
                });
        }
        let cache = cache.clone();
        move |source: Arc<str>, layer: bool| {
            if (!layer || cfg!(windows)) && cache.strong_count() > 0 {
                let _ = send.send((source, layer));
            }
        }
    };
    let _ = std::thread::Builder::new()
        .name("zgx shader fills".into())
        .spawn(move || {
            let mut seen = 0;
            let mut sent = std::collections::HashSet::new();
            loop {
                let made = zgx::decoration::made_shaders::wait_after(seen, || {
                    alive.strong_count() == 0
                });
                seen += made.len();
                for (source, layer) in made {
                    if sent.insert((source.clone(), layer)) {
                        compile(source, layer);
                    }
                }
                if alive.strong_count() == 0 {
                    return;
                }
            }
        });
}
/// Threads compiling shader fills ahead (`compile_made_fills`), but on
/// macOS (warm.rs).
#[cfg(not(target_os = "macos"))]
const FILL_THREADS: usize = 4;
const UNPRESENTABLE: &str = "the GPU presents nothing to the window";
/// Linux: contexts made from now on draw on the processor (Mesa's lavapipe).
static SOFTWARE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Linux: make every later context on a software driver, for a system whose
/// GPU drivers offer a window a surface and then refuse it a swap chain (some
/// hybrid NVIDIA laptops, under Xwayland): nothing would ever draw there.
/// `ZGX_GPU_SOFTWARE=1` starts so. Whether it wasn't on already.
pub fn draw_in_software() -> bool {
    !SOFTWARE.swap(true, std::sync::atomic::Ordering::Relaxed)
        && switch("ZGX_GPU_SOFTWARE") != Some(true)
}
impl GpuContext {
    /// A context on the system's GPU, found without a window.
    pub fn new() -> Result<Self, GpuError> {
        Self::create(None)
    }
    fn create(window: Option<Arc<winit::window::Window>>) -> Result<Self, GpuError> {
        Ok(Self::finish(Self::prepare(window)?))
    }
    /// Start making a context on another thread (the device, its pipelines
    /// and the system fonts take a few milliseconds), to take with
    /// `PendingGpuContext::join` once a window needs it. Found without a
    /// window: a host that knows any adapter can draw to its windows (macOS)
    /// starts this while its windows are still being made.
    pub fn prepare_in_background() -> PendingGpuContext {
        if let Some(early) = EARLY.lock().unwrap_or_else(|e| e.into_inner()).take() {
            return early;
        }
        PendingGpuContext(
            std::thread::Builder::new()
                .name("zgx GPU setup".into())
                .spawn(|| Self::prepare(None))
                .ok(),
        )
    }
    /// Start making the context the first window will take
    /// (`prepare_in_background` takes it) now, at the very start of a
    /// launch, rather than once the event loop runs: the device and the
    /// pipelines compiled ahead (warm.rs) are then ready while the app is
    /// still starting. Once only; a context nothing takes is never used.
    pub fn prepare_early() {
        let mut early = EARLY.lock().unwrap_or_else(|e| e.into_inner());
        if early.is_none() {
            *early = Some(PendingGpuContext(
                std::thread::Builder::new()
                    .name("zgx GPU setup".into())
                    .spawn(|| Self::prepare(None))
                    .ok(),
            ));
        }
    }
    /// What a context is made of that can be made on any thread.
    fn prepare(window: Option<Arc<winit::window::Window>>) -> Result<Prepared, GpuError> {
        // Avoid initializing secondary graphics stacks merely to enumerate
        // adapters. On Linux this can create an unused EGL driver and worker
        // pool even when Vulkan is selected; macOS uses Metal. Windows uses
        // Direct3D 12 alone: it presents through DXGI's flip model, which the
        // compositor schedules, and leaves no Vulkan driver loaded beside it
        // (on NVIDIA, three quarters of the idle CPU and 18 MiB of working
        // set). Vulkan, with the `vulkan` feature, stands in only where
        // Direct3D 12 has no adapter. On Linux, GL stands in where no Vulkan
        // driver is (VMs and older GPUs without one): made only then, so a
        // Vulkan system loads no EGL.
        let attempts: &[wgpu::Backends] = if cfg!(all(windows, feature = "vulkan")) {
            &[wgpu::Backends::DX12, wgpu::Backends::VULKAN]
        } else if cfg!(windows) {
            &[wgpu::Backends::DX12]
        } else if cfg!(target_os = "linux") {
            &[wgpu::Backends::PRIMARY, wgpu::Backends::GL]
        } else {
            &[wgpu::Backends::PRIMARY]
        };
        let software = cfg!(target_os = "linux")
            && (SOFTWARE.load(std::sync::atomic::Ordering::Relaxed)
                || switch("ZGX_GPU_SOFTWARE") == Some(true));
        keep_compiled_shaders();
        let power = power_preference();
        let mut found = Err(GpuError("no graphics backend".into()));
        for &backends in attempts {
            let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
            descriptor.backends = backends;
            // Windows: swap chains present through a DirectComposition
            // visual, whose alpha the compositor blends (transparent and
            // glass windows), where a window's own swap chain is opaque.
            descriptor.backend_options.dx12.presentation_system =
                wgpu::Dx12SwapchainKind::DxgiFromVisual;
            descriptor.flags = instance_flags(descriptor.flags, !cfg!(debug_assertions));
            // EGL draws to the window's display, which it must be given.
            if backends == wgpu::Backends::GL
                && let Some(window) = &window
            {
                descriptor = descriptor.with_display_handle(Box::new(window.clone()));
            }
            let instance = wgpu::Instance::new(descriptor.with_env());
            // No driver for these backends: the next.
            let surface = match window
                .clone()
                .map(|window| instance.create_surface(window))
                .transpose()
            {
                Ok(surface) => surface,
                Err(error) => {
                    found = Err(GpuError(error.to_string()));
                    continue;
                }
            };
            #[cfg(windows)]
            let preferred = preferred_dx12_adapter(&instance, power).filter(|adapter| {
                surface
                    .as_ref()
                    .is_none_or(|surface| adapter.is_surface_supported(surface))
            });
            #[cfg(not(windows))]
            let preferred = None;
            let adapter = match preferred {
                Some(adapter) => Ok(adapter),
                None => {
                    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                        power_preference: power,
                        compatible_surface: surface.as_ref(),
                        // Linux's software flag, or WARP on Windows when asked
                        // (`software_only`) if the hal above couldn't pick it.
                        #[cfg(windows)]
                        force_fallback_adapter: software || software_only(),
                        #[cfg(not(windows))]
                        force_fallback_adapter: software,
                    }))
                }
            };
            // An adapter that presents to the window in no format draws
            // nothing there (Mesa's Vulkan, to a window of an X visual of 16
            // or 30 bits, which zgx's own windows no longer take): the next
            // backend, as where there is no driver, rather than a panic.
            let adapter = adapter
                .map_err(|e| GpuError(e.to_string()))
                .and_then(|adapter| match &surface {
                    Some(surface) if surface.get_capabilities(&adapter).formats.is_empty() => Err(
                        GpuError(format!("{backends:?} presents to the window in no format")),
                    ),
                    _ => Ok(adapter),
                });
            found = adapter.map(|adapter| (instance, adapter));
            if found.is_ok() {
                break;
            }
        }
        let (instance, adapter) = found?;
        let info = adapter.get_info();
        #[cfg(windows)]
        if GPU_REQUIRED.get() && !software_only() && system::on_processor(&info) {
            return Err(GpuError("only software opened".into()));
        }
        diagnostics::opened(&info);
        // CPU-written vertex buffers avoid a GPU copy per frame; only worth it
        // where CPU and GPU share memory.
        let mappable = adapter
            .features()
            .contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
        // Not on Direct3D 12 (an integrated GPU's glyph and image writes
        // drawn from upload-heap buffers, and vertices in a ring mapped
        // behind wgpu's tracking): never measured worth it there, and the one
        // path an AMD desktop drawing on its processor's graphics took that
        // other Windows machines don't (wrong glyphs, a driver timeout).
        // `ZGX_MAPPED_UPLOADS=1` or `0` decides instead.
        let mapped_uploads = mappable
            && switch("ZGX_MAPPED_UPLOADS").unwrap_or(
                info.device_type == wgpu::DeviceType::IntegratedGpu
                    && info.backend != wgpu::Backend::Dx12,
            );
        // Direct3D 12 also takes vertices written in place, in upload-heap
        // buffers the GPU reads directly (as Direct3D 11's dynamic buffers
        // are): a frame then needs no staging copy, and no command list for
        // it, each of which costs NVIDIA's driver some 30 K cycles. Measured
        // on an RTX 4090: 0.7 to 3.3% fewer cycles a frame, the GPU's time
        // the same. Textures and uniforms keep their copies. Only on NVIDIA,
        // where it was measured and is known good: the CPU writes memory the
        // GPU reads behind wgpu's tracking. Other drivers, integrated ones
        // too, take wgpu's staging copy. (An RX 9070 XT machine's wrong
        // glyphs, once blamed on this, stayed with the ring off there: that
        // machine most likely drew on its processor's graphics,
        // `power_preference`.)
        // `ZGX_VERTEX_RING=1` or `0` decides instead
        // (`ZGX_DX12_VERTEX_RING`, its older name, too). macOS writes images
        // and glyphs in place exactly where its vertices are (`write_texels`,
        // `shared_texture`): there the ring follows mapped uploads.
        let ring_switch = switch("ZGX_VERTEX_RING").or_else(|| switch("ZGX_DX12_VERTEX_RING"));
        let vertex_ring = mappable
            && if cfg!(target_os = "macos") {
                mapped_uploads && ring_switch != Some(false)
            } else if info.backend == wgpu::Backend::Dx12 {
                ring_switch.unwrap_or(info.vendor == 0x10DE)
            } else {
                ring_switch.unwrap_or(mapped_uploads)
            };
        let mapped_uploads = mapped_uploads && (vertex_ring || !cfg!(target_os = "macos"));
        let switches: Vec<String> = [
            "ZGX_GPU_POWER",
            "ZGX_MAPPED_UPLOADS",
            "ZGX_VERTEX_RING",
            "ZGX_DX12_VERTEX_RING",
        ]
        .into_iter()
        .filter_map(|name| {
            let value = zgx::env::var_os(name)?;
            Some(format!("{name}={}", value.to_string_lossy()))
        })
        .collect();
        system::chose(&info, mapped_uploads, vertex_ring, power, switches);
        zgx::profile::mark("GPU adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("zgx shared device"),
            // Mapped uploads draw from mapped storage buffers too (`init_buffer`).
            required_features: if vertex_ring || mapped_uploads {
                wgpu::Features::MAPPABLE_PRIMARY_BUFFERS
            } else {
                wgpu::Features::empty()
            } | (adapter.features() & wgpu::Features::DUAL_SOURCE_BLENDING),
            required_limits: wgpu::Limits {
                // Direct3D 12 makes its shader-visible view heap this large, in
                // write-combined memory: 30 MiB at the default million, 2 MiB
                // here. An image holds one view and a window holds at most
                // `MAX_IMAGES`: windows share the device, and four at their
                // budget still fit beside their other bind groups.
                max_non_sampler_bindings: if cfg!(windows) {
                    1 << 16
                } else {
                    wgpu::Limits::default().max_non_sampler_bindings
                },
                // GL (Linux's fallback) asks no more than older GPUs give,
                // with the textures as large as this one makes.
                ..if info.backend == wgpu::Backend::Gl {
                    wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits())
                } else {
                    Default::default()
                }
            },
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| GpuError(e.to_string()))?;
        // A lost device (a driver reset, a GPU removed) fails what follows
        // instead of panicking, as wgpu's default handler does: renders
        // then return `GpuError::is_device_lost`, and the host makes a new
        // renderer. Other errors are logged; a validation error is a bug,
        // which still panics in debug builds. Set before the first
        // submission below: a device made while memory is short (after a
        // game took it, ASK-821) fails that one too.
        let lost: Arc<std::sync::Mutex<Option<String>>> = Arc::default();
        {
            let lost = lost.clone();
            device.set_device_lost_callback(move |reason, message| {
                let mut slot = lost.lock().unwrap_or_else(|p| p.into_inner());
                if slot.is_none() {
                    diagnostics::device_lost();
                    if message.is_empty() {
                        eprintln!("zgx: the GPU device was lost ({reason:?})");
                    } else {
                        eprintln!("zgx: the GPU device was lost ({reason:?}): {message}");
                    }
                    *slot = Some(if message.is_empty() {
                        format!("{reason:?}")
                    } else {
                        message
                    });
                }
            });
        }
        {
            let lost = lost.clone();
            device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
                if lost.lock().map_or(true, |lost| lost.is_some()) {
                    return;
                }
                if cfg!(debug_assertions) && matches!(error, wgpu::Error::Validation { .. }) {
                    panic!("wgpu: {error}");
                }
                eprintln!("zgx: GPU error: {error}");
            }));
        }
        // wgpu clears a buffer of its own while creating the device and holds
        // that command buffer until the first submission. Finish it before
        // the context is used (below), so it is never alive beside a frame's:
        // Metal keeps memory for as many command buffers as were ever alive
        // at once, for good.
        queue.submit([]);
        let (texture_layout, viewport_layout, quad_layout) = create_quad_pipelines(&device);
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shared linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let linear_mipmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shared linear mipmap"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        #[cfg(target_os = "macos")]
        let ahead = {
            let ahead = warm::start(&device, &quad_layout);
            if warm::recording_shaders() {
                record_builtin_wgpu_shaders(
                    &device,
                    &texture_layout,
                    &viewport_layout,
                    &quad_layout,
                    &ahead.0,
                );
            }
            ahead
        };
        // The scripts make their fills meanwhile (the first window's load).
        let fills = Arc::new(FillCache::default());
        let layer_fills = Arc::new(FillCache::default());
        compile_made_fills(
            device.clone(),
            quad_layout.clone(),
            Arc::downgrade(&fills),
            Arc::downgrade(&layer_fills),
            #[cfg(target_os = "macos")]
            texture_layout.clone(),
            #[cfg(target_os = "macos")]
            viewport_layout.clone(),
            #[cfg(target_os = "macos")]
            ahead.0.clone(),
        );
        zgx::profile::mark("GPU device and pipelines");
        let fonts = font_cache::prepare_system_fonts();
        zgx::profile::mark("system fonts");
        // Waited for last: a first submission took 100 to 400 ms to complete
        // in a VM, the shaders compiling ahead meanwhile (`warm::start`).
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        zgx::profile::mark("GPU device idle");
        Ok(Prepared {
            lost,
            instance,
            adapter,
            device,
            queue,
            info,
            fonts,
            texture_layout,
            viewport_layout,
            quad_layout,
            linear_sampler,
            linear_mipmap_sampler,
            mapped_uploads,
            vertex_ring,
            fills,
            layer_fills,
            #[cfg(target_os = "macos")]
            ahead,
        })
    }
    /// The context of what `prepare` made, on the thread that uses it.
    fn finish(prepared: Prepared) -> Self {
        let Prepared {
            lost,
            instance,
            adapter,
            device,
            queue,
            info,
            fonts,
            texture_layout,
            viewport_layout,
            quad_layout,
            linear_sampler,
            linear_mipmap_sampler,
            mapped_uploads,
            vertex_ring,
            fills,
            layer_fills,
            #[cfg(target_os = "macos")]
            ahead,
        } = prepared;
        let fonts = font_cache::finish_system_fonts(fonts);
        let quads = QuadPipelines {
            device: device.clone(),
            shader: Default::default(),
            layout: quad_layout.clone(),
            full: Default::default(),
            full_clear: Default::default(),
            basic: Default::default(),
            basic_clear: Default::default(),
            texture_layout: texture_layout.clone(),
            viewport_layout: viewport_layout.clone(),
            polylines: Default::default(),
        };
        // D3D12 can synchronously write its shader cache in CreatePipelineState.
        // Prepare the blur passes before the first tab transition needs them.
        #[cfg(windows)]
        let blur = {
            let ready = Arc::new(std::sync::OnceLock::new());
            let (slot, device) = (ready.clone(), device.clone());
            let _ = std::thread::Builder::new()
                .name("zgx blur".into())
                .spawn(move || {
                    let _ = slot.set(BlurPipelines::new(&device));
                });
            ready
        };
        Self {
            inner: Rc::new(GpuContextInner {
                lost,
                instance,
                adapter,
                device,
                queue,
                info,
                fonts: Rc::new(RefCell::new(fonts)),
                text_cache: Default::default(),
                quads,
                texture_layout,
                viewport_layout,
                linear_sampler,
                linear_mipmap_sampler,
                quad_layout,
                mapped_uploads,
                vertex_ring,
                fills,
                layer_fills,
                blends: FillCache::default(),
                #[cfg(windows)]
                blur,
                #[cfg(target_os = "macos")]
                ahead,
            }),
        }
    }
    /// Why its device was lost, once it is: every renderer on it then
    /// fails with `GpuError::is_device_lost`, and a new context is needed.
    pub fn lost(&self) -> Option<String> {
        self.inner
            .lost
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
    /// Whether it draws on the processor.
    pub fn is_software(&self) -> bool {
        system::on_processor(&self.inner.info)
    }
    /// Windows: whether it draws on the processor though the system lists a
    /// GPU and `ZGX_GPU_SOFTWARE` didn't ask for that: made while a driver was
    /// resetting or being updated, when only WARP opened.
    #[cfg(windows)]
    pub fn could_use_gpu(&self) -> bool {
        self.is_software() && !software_only() && system::lists_gpu()
    }
    /// Lose the device, as a driver reset would: for tests of recovery.
    pub fn debug_lose_device(&self) {
        self.inner.device.destroy();
        let _ = self.inner.device.poll(wgpu::PollType::Poll);
        let mut lost = self.inner.lost.lock().unwrap_or_else(|p| p.into_inner());
        lost.get_or_insert_with(|| "destroyed for a test".into());
    }
    /// The largest texture side its device makes, in pixels: renderer
    /// targets and layers are kept within it.
    pub fn max_texture_dimension(&self) -> u32 {
        self.inner.device.limits().max_texture_dimension_2d
    }
    /// Whether `other` is this context (a clone of it), on the same device.
    pub fn shares_device(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
    /// The font system its renderers shape and draw text with.
    pub fn text_system(&self) -> Rc<RefCell<FontSystem>> {
        self.inner.fonts.clone()
    }
    /// Prepared (shaped once) rich text, shared with the renderers.
    pub fn text_cache(&self) -> Rc<RefCell<prepared::TextCache>> {
        self.inner.text_cache.clone()
    }
}
const TEXTURE_BUDGET: &str = "texture budget: ";
/// Failures to inject into the next frames a renderer draws, to test how an
/// app recovers. Debug builds only: in a release build these do nothing.
pub mod inject {
    use std::sync::atomic::{AtomicU32, Ordering};
    static FRAME_FAILURES: AtomicU32 = AtomicU32::new(0);
    static DEVICE_LOSSES: AtomicU32 = AtomicU32::new(0);
    /// The next `count` frames drawn (by any renderer) fail with a plain
    /// `GpuError`, as a driver's or a bug's would.
    pub fn fail_frames(count: u32) {
        if cfg!(debug_assertions) {
            FRAME_FAILURES.store(count, Ordering::Relaxed);
        }
    }
    /// The next frame drawn loses its renderer's device, as a driver reset would.
    pub fn lose_device() {
        if cfg!(debug_assertions) {
            DEVICE_LOSSES.store(1, Ordering::Relaxed);
        }
    }
    static GPU_CLOSED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    /// Windows: for `time`, a new context finds no GPU that opens, only WARP,
    /// though the system lists one, as while a driver resets.
    pub fn close_gpu(time: std::time::Duration) {
        if cfg!(debug_assertions) {
            *GPU_CLOSED.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(std::time::Instant::now() + time);
        }
    }
    #[cfg(all(windows, zgx_wgpu_hal_patched))]
    pub(crate) fn gpu_closed() -> bool {
        cfg!(debug_assertions)
            && GPU_CLOSED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_some_and(|until| std::time::Instant::now() < until)
    }
    #[cfg(debug_assertions)]
    pub(crate) fn take(renderer: &super::GpuRenderer) -> Option<super::GpuError> {
        let take = |count: &AtomicU32| {
            count
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
                .is_ok()
        };
        if take(&DEVICE_LOSSES) {
            renderer.context.debug_lose_device();
        }
        take(&FRAME_FAILURES).then(|| super::GpuError("injected frame failure (debug)".into()))
    }
}
/// A target `width` by `height` the device can make: at least a pixel (a
/// minimized window reports none), at most its largest texture (a window
/// spanning several high-density displays can pass it). Past it the window
/// shows its frame stretched, where a target too large fails every frame.
fn target_size(device: &wgpu::Device, width: u32, height: u32) -> (u32, u32) {
    let max = device.limits().max_texture_dimension_2d.max(1);
    (width.clamp(1, max), height.clamp(1, max))
}
/// How a window renderer presents, for `diagnostics`.
fn presentation(own_surfaces: bool, config: &wgpu::SurfaceConfiguration) -> String {
    let through = if own_surfaces {
        "a swap chain of zgx's own"
    } else {
        "wgpu's surface"
    };
    format!(
        "{through}, {:?}, {:?} alpha, {:?}",
        config.format, config.alpha_mode, config.present_mode
    )
}
impl GpuError {
    /// The device was lost (`GpuContext::lost`): `reason` says why.
    pub fn device_lost(reason: &str) -> Self {
        Self(format!("GPU device lost: {reason}"))
    }
    /// Whether the device was lost: drop the renderer and make another on
    /// a new context.
    pub fn is_device_lost(&self) -> bool {
        self.0.starts_with("GPU device lost")
    }
    /// A frame wants more textures than the budget allows: `what` says which.
    pub fn over_texture_budget(what: &str) -> Self {
        Self(format!("{TEXTURE_BUDGET}{what}"))
    }
    /// Whether only this frame failed: the renderer is still good, and a later
    /// frame draws once what is visible fits.
    pub fn is_over_texture_budget(&self) -> bool {
        self.0.starts_with(TEXTURE_BUDGET)
    }
    /// Whether the GPU took the window's surface but makes no swap chain on
    /// it (Linux; see `draw_in_software`).
    pub fn is_unpresentable(&self) -> bool {
        self.0 == UNPRESENTABLE
    }
    /// Whether a window's surface can't be drawn with the context's adapter
    /// (make a context for that window instead).
    pub fn is_surface_incompatible(&self) -> bool {
        self.0 == "surface is incompatible with the shared GPU adapter"
    }
}
/// Draws a [`zgx::scene::Scene`] with wgpu (Metal, Direct3D 12 or Vulkan),
/// repainting only its damage, to an offscreen target or a window.
pub struct GpuRenderer {
    context: GpuContext,
    scene_identity: Option<u64>,
    /// Scene content revision the per-node caches were last pruned at.
    pruned_revision: Option<u64>,
    pruned_images: Option<u64>,
    /// The last render's still-open encoder. Present records its blit into it,
    /// so a frame is one command buffer and one submission. Flushed before
    /// anything that rewrites buffers or textures the commands read.
    pending: RefCell<Option<wgpu::CommandEncoder>>,
    /// Viewport uniforms by logical size (f32 bits). Each is written once at
    /// creation; layers and the window switch between them per pass.
    viewports: FxHashMap<(u32, u32, u32), (wgpu::Buffer, wgpu::BindGroup)>,
    /// Bound as the clip regions of frames without any (`Region`).
    no_regions: wgpu::Buffer,
    /// The raster each canvas, decoration or SVG node currently draws. A
    /// resized or restyled node gets a new raster; the old texture goes at
    /// once instead of waiting for a structural prune.
    node_images: FxHashMap<NodeId, u64>,
    /// Gradient ramps (see `axis_gradient`) by their stops, and the ramp
    /// each node draws, so a ramp lives while a node shows it.
    ramps: FxHashMap<RampKey, Arc<zgx::image::ImageData>>,
    node_ramps: FxHashMap<NodeId, RampKey>,
    /// SVG sources that failed to draw, reported once each.
    failed_svgs: rustc_hash::FxHashSet<u64>,
    /// A canvas or decoration that won't raster was said to (once).
    failed_canvas_logged: bool,
    /// The viewport of the target currently being rendered.
    viewport_bind: Option<wgpu::BindGroup>,
    /// Reused upload memory for per-frame vertices; `write_buffer` would
    /// allocate and free a staging buffer every frame.
    belt: RefCell<wgpu::util::StagingBelt>,
    /// Replaces the belt for vertices on unified-memory adapters and on
    /// Direct3D 12.
    mapped: Option<RefCell<upload::MappedRing>>,
    /// The CPU and GPU share memory: textures and small uniforms are written
    /// in place too (`texture_uploads`), not copied.
    unified: bool,
    /// Texture writes awaiting the next render's upload passes (mapped adapters).
    texture_uploads: upload::TextureUploads,
    instance: wgpu::Instance,
    window: Option<Arc<winit::window::Window>>,
    /// A surface of the caller's, not a winit window's (`for_raw_surface`).
    raw: Option<(wgpu::rwh::RawDisplayHandle, wgpu::rwh::RawWindowHandle)>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
    surface: Option<wgpu::Surface<'static>>,
    /// DXGI's account of shown presents (`ZGX_PRESENT_LOG`).
    #[cfg(windows)]
    dxgi_stats: dxgi::PresentStats,
    /// Windows: the alpha mode of a swap chain that lets what is behind
    /// show, for a window made opaque whose background at the first frame
    /// does (`match_background`): DXGI keeps a swap chain's alpha mode for
    /// its life.
    #[cfg(windows)]
    translucent_alpha: wgpu::CompositeAlphaMode,
    /// Whether the first frame's background was checked against the swap
    /// chain's alpha.
    #[cfg(windows)]
    background_matched: bool,
    /// The caller's visual the surface presents into (composition.rs).
    #[cfg(all(windows, feature = "composition"))]
    composition: Option<composition::Target>,
    config: Option<wgpu::SurfaceConfiguration>,
    width: u32,
    height: u32,
    scale: f32,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    /// Single-pass presentation alternates two retained targets: each frame
    /// copies `target` and draws its damage into `spare` and the drawable in
    /// one render pass, then swaps. Two passes (damage, then a present blit)
    /// cost a second Metal command buffer per frame. Dropped by `trim`.
    spare: Option<Retained>,
    /// Bind group sampling `target` for the single-pass copy; swapped with
    /// the spare's so neither is rebuilt per frame.
    target_copy_bind: Option<wgpu::BindGroup>,
    deferred: RefCell<Option<Deferred>>,
    single_pass: Option<SinglePass>,
    /// Non-sRGB view format of the drawable. Through it, drawing directly
    /// stores the same bytes the present blit would for opaque windows (whose
    /// pixels all have alpha 1, so post-multiplied presentation is a no-op).
    single_pass_format: Option<wgpu::TextureFormat>,
    /// Rendering an isolated layer's texture, never presented directly.
    in_layer: bool,
    /// The present blit converts to straight alpha (see `unpremultiplies`).
    /// Single-pass presentation then only matches for opaque windows.
    present_unpremultiplies: bool,
    /// Present by copying the retained target into the drawable: same
    /// format, no alpha conversion. A copy is a memcpy for a software
    /// rasterizer, where a full-window shader pass costs as much as drawing.
    copy_present: bool,
    /// Frames whose damage was drawn by `present_single_pass`.
    single_pass_frames: u64,
    /// Frames presented to the drawable alone (`Deferred::direct`).
    direct_frames: u64,
    /// Frames encoded with Metal directly (`render_direct`).
    metal_frames: u64,
    /// Passes waking the GPU for input after idling (`warm_up`).
    warms: u64,
    /// Work encoded at presentation (single-pass frames), reported with the
    /// next `render`'s statistics.
    present_stats: GpuStats,
    /// Quads use the shader their features need (see `push_draw`).
    split_shading: bool,
    /// A text partly in its clip makes quads for its visible lines alone
    /// (`debug_cull_glyphs`).
    cull_glyphs: bool,
    bind: wgpu::BindGroup,
    blit: Option<wgpu::RenderPipeline>,
    blit_bind: Option<wgpu::BindGroup>,
    atlas: wgpu::Texture,
    atlas_size: u32,
    entries: FxHashMap<AtlasKey, Option<AtlasEntry>>,
    cursor: (u32, u32, u32),
    fonts: Rc<RefCell<FontSystem>>,
    text_cache: Rc<RefCell<prepared::TextCache>>,
    swash: SwashCache,
    layers: FxHashMap<NodeId, LayerCache>,
    /// Counts rendered frames, to age parked layers (`LAYER_PARK_FRAMES`).
    layer_frame: u64,
    layer_origin: (f32, f32),
    shapes: FxHashMap<NodeId, Shaped>,
    /// For text the prepared cache doesn't lay out, a node shaped from each
    /// of its inputs (hashed: see `render_flat`), to copy rather than shape.
    shaped_like: FxHashMap<u64, NodeId>,
    shaped_bytes: usize,
    fresh: bool,
    /// Consecutive presented frames whose damage covered the window.
    whole_frames: u32,
    /// The scene flush the retained target was last rendered from.
    rendered_serial: Option<u64>,
    /// Scroll copies for the next root frame: destination pixel rectangle
    /// and the source offset (see `scroll_copies`).
    copies: Vec<ScrollCopy>,
    atlas_epoch: u64,
    frame: u64,
    vertices: wgpu::Buffer,
    vertex_capacity: usize,
    frame_quads: Vec<Quad>,
    /// The points of the frame's polyline strokes (polyline.wgsl), kept for
    /// their allocation.
    frame_points: Vec<[f32; 2]>,
    /// The window's last whole paint, while only leaves repaint
    /// (`render_kept`).
    kept: Option<Box<Kept>>,
    /// What keeping the window up to date did in a frame drawn as usual.
    patch_stats: GpuStats,
    /// Whether the last frame patched the window as kept (`render_kept`):
    /// one that can't is drawn whole, to keep patching after it.
    patched: bool,
    /// While no frame is kept, how many in a row a kept one would have
    /// patched (`would_patch`).
    patchable: Patchable,
    /// Kept frames in a row lost before they patched once (`render_once`):
    /// past `UNPATCHED_KEEPS`, a frame drawn whole keeps none.
    unpatched_keeps: u8,
    /// Where each item's quads and draws lay in a frame made to keep or
    /// patch (`render_flat`): first quad, quads, room, first draw, draws' end.
    item_ranges: Vec<(u32, u32, u32, u32, u32)>,
    /// A kept frame's clip regions, while it is patched (`PATCH`).
    patch_clips: Vec<Region>,
    /// A plain box's quads and draws as `patch_box` makes them, kept for
    /// their room.
    box_quads: Vec<Quad>,
    box_draws: Vec<Draw>,
    /// While a frame draws from the kept frame: what its quads' patches
    /// wrote, and their bytes, leading the frame's (`render_kept`).
    kept_upload: Option<(upload::KeptQuads, usize)>,
    /// And how many of its quads lie in paint order (`Kept::ordered`).
    kept_ordered: u32,
    /// Texts a kept frame patched (at most `SHAPED_LIKE`): the ones a kept
    /// frame gives spare room to grow into (`text_room`).
    changed_texts: rustc_hash::FxHashSet<NodeId>,
    /// Whether the frame's quads, draws, polyline points and clips
    /// (`patch_clips`) are made already, for the next frame to draw as
    /// they are.
    draw_made: bool,
    /// The frame's draws, kept for their allocation.
    frame_draws: Vec<Draw>,
    /// How many quads and draws frames have used lately (`keep_room`).
    frame_peaks: (usize, usize),
    /// The quads of the lines of a text partly in its clip, made each frame
    /// (see `render_flat`), kept for their allocation.
    visible_glyphs: Vec<TextQuad>,
    background: Color,
    /// Image textures: each bound for the quads, its size in bytes, and,
    /// where the CPU wrote its texels, the texture (see `render_direct`).
    images: FxHashMap<u64, (wgpu::BindGroup, usize, Option<wgpu::Texture>)>,
    /// Last `image_frame` each image ID was used in, for LRU eviction when
    /// approaching `IMAGE_BUDGET` or `MAX_IMAGES`.
    image_used: FxHashMap<u64, u64>,
    /// Monotonic counter incremented once per `render_once` to stamp image use.
    image_frame: u64,
    /// Images uploaded smaller than their pixels (`fit_texture`), and images
    /// left out of a frame (`ensure_image`), counted for tests and reports.
    images_fitted: usize,
    images_dropped: usize,
    /// When `ensure_image` last said it left one out.
    image_dropped_logged: Option<std::time::Instant>,
    /// A frame left an image out: the next repaints the whole window.
    redraw_dropped: bool,
    #[cfg(target_os = "macos")]
    native_surfaces: Option<native_surface::SurfaceCache>,
    /// The next present joins the Core Animation transaction that resized the layer.
    #[cfg(target_os = "macos")]
    transaction_present: bool,
    /// Until when the layer keeps a third drawable after a resize (see
    /// `widen_drawables`).
    #[cfg(target_os = "macos")]
    wide_until: Option<std::time::Instant>,
    /// Presentation through surfaces of the renderer's own (layer_present.rs,
    /// dxgi_present.rs).
    #[cfg(own_surfaces)]
    layer_present: Option<LayerPresent>,
    /// Pipelines for frames encoded with Metal directly (`render_direct`);
    /// `None` inside if they could not be built.
    #[cfg(target_os = "macos")]
    metal_frame: std::cell::OnceCell<Option<metal_frame::MetalFrame>>,
    /// A directly encoded frame, committed, not yet presented.
    #[cfg(target_os = "macos")]
    metal_inflight: RefCell<Option<metal_frame::CommandBuffer>>,
    /// Directly encoded frames already scheduled & presented, kept until the
    /// GPU completes them to harvest GPU timings and bound in-flight depth.
    #[cfg(target_os = "macos")]
    metal_submitted: RefCell<std::collections::VecDeque<metal_frame::CommandBuffer>>,
    /// A wgpu layer submission committed ahead of `present_layer` so base and
    /// overlay execute concurrently before synchronization.
    #[cfg(target_os = "macos")]
    pending_submission: RefCell<Option<wgpu::SubmissionIndex>>,
    /// Trimmed, and nothing drawn since: the next input wakes the GPU
    /// (`warm_up`).
    #[cfg(target_os = "macos")]
    idle: bool,
    /// How long the GPU took to run the last direct frame (`take_gpu_time`).
    #[cfg(target_os = "macos")]
    gpu_time: std::cell::Cell<Option<std::time::Duration>>,
    /// The viewport uniform `select_viewport` chose last, for direct frames.
    #[cfg(target_os = "macos")]
    viewport_values: [f32; 4],
    /// Shifted texel copies drawn in a render pass (copy_offset.wgsl).
    #[cfg(own_surfaces)]
    copy_offset: Option<wgpu::RenderPipeline>,
    canvases: canvas::CanvasCache,
    svgs: svg::SvgCache,
    /// Small untransformed SVG rasters packed into the glyph atlas by image
    /// id, so icons batch with text instead of binding a texture each.
    image_cells: FxHashMap<u64, (u32, u32)>,
    /// Frame of the last atlas recycle, to detect thrashing.
    atlas_recycled_at: u64,
    /// Compiled on the first backdrop filter.
    blur_pipelines: Option<BlurPipelines>,
    /// Backdrop blur scratch, shared by the window and every isolated layer.
    blur_scratch: Option<BlurScratch>,
    /// Blurred and masked layers' slots (effects.rs), made with the first.
    effects: Option<effects::EffectAtlas>,
    effect_pipelines: Option<effects::EffectPipelines>,
    /// Slots the next `render_flat` draws before compositing them.
    effect_jobs: Vec<effects::Job>,
    /// What isolated layers' textures may hold in all (`layer_budget`), set
    /// from the window's size each frame.
    layer_budget: usize,
    /// A layer too large to draw at any scale was said to be.
    unrasterizable_logged: bool,
    /// Shader fills' pipelines by shader id (`None`: it failed to compile),
    /// and the shaders, for frames drawn with Metal directly.
    fill_pipelines: FxHashMap<u64, Option<wgpu::RenderPipeline>>,
    /// The image effects' pipeline (image_effects.wgsl), made when an image
    /// first draws with one.
    image_effect_pipeline: std::cell::OnceCell<wgpu::RenderPipeline>,
    fill_shaders: FxHashMap<u64, Arc<zgx::decoration::FillShader>>,
    /// Layer shaders' pipelines by shader id (`None`: it failed to compile).
    filter_pipelines: FxHashMap<u64, Option<wgpu::RenderPipeline>>,
    /// Blended layers' pipelines (blend.wgsl): `BLEND_PLAIN`'s, and each
    /// layer shader's by its id (`None`: it failed to compile).
    blend_pipelines: FxHashMap<u64, Option<wgpu::RenderPipeline>>,
    /// Their group 2 (the backdrop) and layout, made with the first.
    blend_layouts: std::cell::OnceCell<(wgpu::BindGroupLayout, wgpu::PipelineLayout)>,
    /// Copies of the target under blended layers, one per target size
    /// (the window's, each layer's), with their bind groups.
    backdrops: FxHashMap<(u32, u32), (wgpu::Texture, wgpu::BindGroup)>,
    /// The presentation plane drawn around native views (planes.rs).
    plane: Option<planes::PlaneState>,
    /// Active strip sub-rect when rendering base-plane strips (`render_base_strips`).
    strip_rect: Option<Rect>,
    /// True while inside `render_base_strips` so per-strip passes skip scene-level
    /// pruning/cleanup already run once for the frame.
    in_strip_pass: bool,
    /// Full window dimensions while `self.width`/`self.height` temporarily hold a strip's.
    full_size_override: Option<(u32, u32)>,
}
impl GpuRenderer {
    /// An offscreen renderer `width` by `height` physical pixels, on a context
    /// of its own.
    pub fn new(width: u32, height: u32) -> Result<Self, GpuError> {
        let context = GpuContext::new()?;
        Self::create(None, width, height, &context)
    }
    /// A renderer for `window`, on a context made for it, at its size and
    /// scale.
    pub fn for_window(window: Arc<winit::window::Window>) -> Result<Self, GpuError> {
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let context = GpuContext::create(Some(window.clone()))?;
        let mut renderer = Self::create(Some(window), size.width, size.height, &context)?;
        renderer.set_scale_factor(scale);
        Ok(renderer)
    }
    /// Its context, to share with other renderers.
    pub fn context(&self) -> GpuContext {
        self.context.clone()
    }
    /// Whether it draws on `context`'s device. A renderer kept beside one
    /// made again for a lost device (an overlay, a popup's) is left on the
    /// dead device, failing every frame, until it is made again too.
    pub fn is_on(&self, context: &GpuContext) -> bool {
        self.context.shares_device(context)
    }
    /// An offscreen renderer `width` by `height` physical pixels on `context`.
    pub fn new_with_context(
        width: u32,
        height: u32,
        context: &GpuContext,
    ) -> Result<Self, GpuError> {
        Self::create(None, width, height, context)
    }
    /// A renderer for `window` on `context`, at its size and scale.
    pub fn for_window_with_context(
        window: Arc<winit::window::Window>,
        context: &GpuContext,
    ) -> Result<Self, GpuError> {
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let mut renderer = Self::create(Some(window), size.width, size.height, context)?;
        renderer.set_scale_factor(scale);
        Ok(renderer)
    }
    /// A renderer for `window` (on `context`, else a context made for it), at
    /// its size and scale, told whether the window is `transparent` (shows
    /// what is behind it where nothing is drawn). On Windows an opaque
    /// window's swap chain is opaque, so the compositor copies its frames
    /// rather than blending each over what lies behind (7 to 14% of its GPU
    /// time a frame); `for_window` and `for_window_with_context` make swap
    /// chains with alpha.
    pub fn for_window_with_transparency(
        window: Arc<winit::window::Window>,
        context: Option<&GpuContext>,
        transparent: bool,
    ) -> Result<Self, GpuError> {
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let owned;
        let context = match context {
            Some(context) => context,
            None => {
                owned = GpuContext::create(Some(window.clone()))?;
                &owned
            }
        };
        let surface = context
            .inner
            .instance
            .create_surface(window.clone())
            .map_err(|e| GpuError(e.to_string()))?;
        let mut renderer = Self::create_on(
            Some(window),
            Some(surface),
            size.width,
            size.height,
            context,
            transparent,
            true,
        )?;
        renderer.set_scale_factor(scale);
        Ok(renderer)
    }
    /// A renderer presenting to a surface of the caller's, not a winit
    /// window's (a Wayland popup's `wl_surface`), `width` by `height`
    /// physical pixels at `scale`, on `context`.
    ///
    /// # Safety
    ///
    /// `display` and `window` are live objects a surface can be made on (a
    /// `wl_display` and a `wl_surface` of it, say), and stay so until the
    /// renderer is dropped: it makes its surface from them again whenever
    /// the surface is lost (`wgpu::SurfaceTargetUnsafe::RawHandle`'s
    /// requirements, for each surface).
    pub unsafe fn for_raw_surface(
        display: wgpu::rwh::RawDisplayHandle,
        window: wgpu::rwh::RawWindowHandle,
        width: u32,
        height: u32,
        scale: f32,
        context: &GpuContext,
    ) -> Result<Self, GpuError> {
        // SAFETY: the caller keeps the handles valid while the renderer,
        // and so the surface, lives. The instance was made without a display
        // handle, so `display` need not match one.
        let surface = unsafe {
            context
                .inner
                .instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(display),
                    raw_window_handle: window,
                })
        }
        .map_err(|e| GpuError(e.to_string()))?;
        let mut renderer =
            Self::create_on(None, Some(surface), width, height, context, true, false)?;
        renderer.raw = Some((display, window));
        renderer.set_scale_factor(scale);
        Ok(renderer)
    }
    fn create(
        window: Option<Arc<winit::window::Window>>,
        width: u32,
        height: u32,
        context: &GpuContext,
    ) -> Result<Self, GpuError> {
        let surface = window
            .clone()
            .map(|window| context.inner.instance.create_surface(window))
            .transpose()
            .map_err(|e| GpuError(e.to_string()))?;
        Self::create_on(window, surface, width, height, context, true, true)
    }
    /// `create` presenting to `surface` (none: offscreen), with alpha where
    /// the window may be `transparent` (else opaque, on Windows). `own`:
    /// `surface` is `window`'s alone, so on Windows it may present through a
    /// swap chain of its own instead (not into a caller's visual).
    fn create_on(
        window: Option<Arc<winit::window::Window>>,
        surface: Option<wgpu::Surface<'static>>,
        width: u32,
        height: u32,
        context: &GpuContext,
        transparent: bool,
        #[cfg_attr(not(windows), allow(unused))] own: bool,
    ) -> Result<Self, GpuError> {
        let instance = context.inner.instance.clone();
        let device = context.inner.device.clone();
        let queue = context.inner.queue.clone();
        let adapter = &context.inner.adapter;
        let info = context.inner.info.clone();
        if surface
            .as_ref()
            .is_some_and(|surface| !adapter.is_surface_supported(surface))
        {
            return Err(GpuError(
                "surface is incompatible with the shared GPU adapter".into(),
            ));
        }
        let (width, height) = target_size(&device, width, height);
        // Windows: a swap chain of the renderer's own, whose buffers are the
        // retained frame (dxgi_present.rs); wgpu's surface then stays
        // unconfigured. Without one, wgpu's.
        #[cfg(windows)]
        let own_chain = window
            .as_ref()
            .filter(|_| {
                own && *DXGI_PRESENT
                    && OWN_CHAINS.load(std::sync::atomic::Ordering::Relaxed)
                    && !dxgi_present::filtered()
                    && info.backend == wgpu::Backend::Dx12
            })
            .and_then(|window| {
                use wgpu::rwh::HasWindowHandle;
                let wgpu::rwh::RawWindowHandle::Win32(handle) =
                    window.window_handle().ok()?.as_raw()
                else {
                    return None;
                };
                let hwnd = windows::Win32::Foundation::HWND(handle.hwnd.get() as *mut _);
                dxgi_present::Chain::new(&device, hwnd, width, height, transparent)
                    .inspect_err(|e| {
                        eprintln!("zgx: no swap chain of its own ({e}): presenting through wgpu's")
                    })
                    .ok()
            });
        #[cfg(windows)]
        let own_surfaces = own_chain.is_some();
        #[cfg(windows)]
        if window.is_some() {
            system::presenting(own_surfaces);
        }
        #[cfg(not(windows))]
        let own_surfaces = false;
        let mut translucent_alpha = wgpu::CompositeAlphaMode::Auto;
        #[cfg(target_os = "linux")]
        let mut unpresentable = false;
        let config = surface.as_ref().map(|s| {
            let mut c = s
                .get_default_config(adapter, width, height)
                .expect("supported surface");
            let caps = s.get_capabilities(adapter);
            translucent_alpha = [
                wgpu::CompositeAlphaMode::PreMultiplied,
                wgpu::CompositeAlphaMode::PostMultiplied,
                wgpu::CompositeAlphaMode::Inherit,
                wgpu::CompositeAlphaMode::Opaque,
            ]
            .into_iter()
            .find(|mode| caps.alpha_modes.contains(mode))
            .unwrap_or(c.alpha_mode);
            // Windows: the compositor blends a swap chain with alpha over
            // what lies behind every frame, opaque or not.
            c.alpha_mode = if cfg!(windows)
                && !transparent
                && caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque)
            {
                wgpu::CompositeAlphaMode::Opaque
            } else {
                translucent_alpha
            };
            c.present_mode = wgpu::PresentMode::AutoVsync;
            // Windows: a present replaces one the compositor has not taken
            // yet (DXGI's flip model at sync interval 0 composes the newest,
            // without tearing), so input drawn between refreshes shows on
            // the next; frames are paced by the compositor's clock instead.
            if cfg!(windows) && caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
                c.present_mode = wgpu::PresentMode::Mailbox;
            }
            // Two drawables: measured no frame-rate or CPU cost against three
            // on Apple silicon, and one fewer window-sized buffer (~13 MB at
            // 5K) while animating. Resizing keeps a third (`widen_drawables`).
            // Windows keeps the default two: its presents replace one another
            // (above), and a second within a refresh must not wait for the
            // compositor to take the first.
            if cfg!(target_os = "macos") {
                c.desired_maximum_frame_latency = 1;
            }
            // The retained target already holds sRGB-encoded bytes, which the
            // compositor reads the same from either format. A non-sRGB drawable
            // takes them as they are, where an sRGB one needs a per-frame
            // aliasing view and cannot be framebuffer-only.
            let plain = c.format.remove_srgb_suffix();
            if caps.formats.contains(&plain) {
                c.format = plain;
            } else if c.format.is_srgb() {
                c.view_formats = vec![plain];
            }
            // Off macOS, where drawables must stay framebuffer-only to be
            // cheap, present by copy when the surface allows it.
            if !cfg!(target_os = "macos")
                && c.format == FORMAT
                && !unpremultiplies(&c)
                && caps.usages.contains(wgpu::TextureUsages::COPY_DST)
            {
                c.usage |= wgpu::TextureUsages::COPY_DST;
            }
            if !own_surfaces {
                #[cfg(target_os = "linux")]
                let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                s.configure(&device, &c);
                #[cfg(target_os = "linux")]
                if let Some(error) = pollster::block_on(scope.pop()) {
                    eprintln!(
                        "zgx: {} can't present to the window: {error}",
                        context.inner.info.name
                    );
                    unpresentable = true;
                }
            }
            c
        });
        #[cfg(target_os = "linux")]
        if unpresentable {
            return Err(GpuError(UNPRESENTABLE.into()));
        }
        #[cfg(not(windows))]
        let _ = translucent_alpha;
        if let Some(c) = &config {
            diagnostics::presenting(presentation(own_surfaces, c));
        }
        let copy_present = !own_surfaces
            && config
                .as_ref()
                .is_some_and(|c| c.usage.contains(wgpu::TextureUsages::COPY_DST));
        // A window on macOS presents surfaces of its own (see `LayerPresent`),
        // and on Windows with its own swap chain.
        let layer_presenting = own_surfaces
            || (cfg!(target_os = "macos")
                && config.is_some()
                && info.backend == wgpu::Backend::Metal);
        // Single-pass presentation writes the drawable in a non-sRGB format,
        // storing the retained target's bytes unchanged, exactly what the
        // present blit produces for opaque pixels.
        let single_pass_format = config
            .as_ref()
            .filter(|_| !layer_presenting)
            .map(|c| c.format.remove_srgb_suffix());
        // Presenting surfaces of its own, each frame draws into one of them
        // (`begin_layer_frame`): a window-sized target would only be dropped,
        // and the driver keeps the memory it held.
        let target = if layer_presenting {
            texture(&device, 1, 1, 1, "retained output placeholder")
        } else {
            texture(&device, width, height, 1, "retained output")
        };
        let view = target.create_view(&Default::default());
        #[cfg(target_os = "macos")]
        if !layer_presenting {
            written(&device, &queue, &view);
        }
        let atlas = sampled_texture(
            &device,
            context.inner.mapped_uploads,
            1,
            1,
            1,
            "lazy glyph atlas placeholder",
        );
        let split_shading = true;
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("atlas"),
            layout: &context.inner.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &atlas.create_view(&Default::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&context.inner.linear_sampler),
                },
            ],
        });
        let present_unpremultiplies = config.as_ref().is_some_and(unpremultiplies);
        // Presenting surfaces of its own, the target is never blitted (and a
        // blit bind group would keep the first one alive).
        let blit = config
            .as_ref()
            .filter(|_| !layer_presenting)
            .map(|c| blit_pipeline(&device, c.format, unpremultiplies(c)));
        let blit_bind = blit.as_ref().map(|p| blit_group(&device, p, &view));
        let vertices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("retained frame vertices"),
            size: 4096,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        Ok(Self {
            context: context.clone(),
            #[cfg(windows)]
            dxgi_stats: Default::default(),
            #[cfg(windows)]
            translucent_alpha,
            #[cfg(windows)]
            background_matched: false,
            #[cfg(all(windows, feature = "composition"))]
            composition: None,
            scene_identity: None,
            pruned_revision: None,
            pruned_images: None,
            pending: RefCell::new(None),
            viewports: FxHashMap::default(),
            no_regions: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("no clip regions"),
                size: std::mem::size_of::<Region>() as u64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            node_images: FxHashMap::default(),
            ramps: FxHashMap::default(),
            node_ramps: FxHashMap::default(),
            failed_svgs: Default::default(),
            failed_canvas_logged: false,
            viewport_bind: None,
            belt: RefCell::new(wgpu::util::StagingBelt::new(device.clone(), 256 * 1024)),
            mapped: context
                .inner
                .vertex_ring
                .then(|| RefCell::new(upload::MappedRing::new(&device, &queue))),
            unified: context.inner.mapped_uploads,
            texture_uploads: Default::default(),
            instance,
            window,
            raw: None,
            device,
            queue,
            info,
            surface,
            config,
            width,
            height,
            scale: 1.,
            target,
            view,
            split_shading,
            cull_glyphs: true,
            bind,
            blit,
            blit_bind,
            spare: None,
            target_copy_bind: None,
            deferred: RefCell::new(None),
            single_pass: None,
            single_pass_format,
            #[cfg(target_os = "macos")]
            layer_present: layer_presenting.then(LayerPresent::default),
            #[cfg(windows)]
            layer_present: own_chain.map(|chain| {
                let mut present = LayerPresent::default();
                present.chain = Some(chain);
                present
            }),
            #[cfg(target_os = "macos")]
            metal_frame: Default::default(),
            #[cfg(target_os = "macos")]
            metal_inflight: RefCell::new(None),
            #[cfg(target_os = "macos")]
            metal_submitted: RefCell::new(std::collections::VecDeque::new()),
            #[cfg(target_os = "macos")]
            pending_submission: RefCell::new(None),
            #[cfg(target_os = "macos")]
            idle: false,
            #[cfg(target_os = "macos")]
            gpu_time: std::cell::Cell::new(None),
            #[cfg(target_os = "macos")]
            viewport_values: [0.; 4],
            #[cfg(own_surfaces)]
            copy_offset: None,
            in_layer: false,
            present_unpremultiplies,
            copy_present,
            single_pass_frames: 0,
            direct_frames: 0,
            metal_frames: 0,
            warms: 0,
            present_stats: GpuStats::default(),
            atlas,
            atlas_size: 1,
            entries: FxHashMap::default(),
            cursor: (0, 0, 0),
            fonts: context.text_system(),
            text_cache: context.text_cache(),
            swash: SwashCache::new(),
            layers: FxHashMap::default(),
            layer_frame: 0,
            layer_origin: (0., 0.),
            shapes: FxHashMap::default(),
            shaped_like: FxHashMap::default(),
            shaped_bytes: 0,
            fresh: true,
            whole_frames: 0,
            rendered_serial: None,
            copies: Vec::new(),
            atlas_epoch: 1,
            frame: 0,
            vertices,
            vertex_capacity: 4096,
            frame_quads: Vec::new(),
            frame_points: Vec::new(),
            kept: None,
            patch_stats: GpuStats::default(),
            patched: false,
            patchable: Patchable::default(),
            unpatched_keeps: 0,
            item_ranges: Vec::new(),
            patch_clips: Vec::new(),
            box_quads: Vec::new(),
            kept_upload: None,
            kept_ordered: 0,
            changed_texts: Default::default(),
            box_draws: Vec::new(),
            draw_made: false,
            frame_draws: Vec::new(),
            frame_peaks: (0, 0),
            visible_glyphs: Vec::new(),
            background: Color(0, 0, 0, 0),
            images: FxHashMap::default(),
            image_used: FxHashMap::default(),
            image_frame: 0,
            images_fitted: 0,
            images_dropped: 0,
            image_dropped_logged: None,
            redraw_dropped: false,
            #[cfg(target_os = "macos")]
            native_surfaces: None,
            #[cfg(target_os = "macos")]
            transaction_present: false,
            #[cfg(target_os = "macos")]
            wide_until: None,
            canvases: Default::default(),
            svgs: Default::default(),
            blur_pipelines: None,
            image_cells: FxHashMap::default(),
            // As if last recycled long ago: the first fill recycles.
            atlas_recycled_at: 0_u64.wrapping_sub(ATLAS_THRASH_FRAMES),
            blur_scratch: None,
            effects: None,
            effect_pipelines: None,
            effect_jobs: Vec::new(),
            layer_budget: MIN_LAYER_BUDGET,
            unrasterizable_logged: false,
            fill_pipelines: FxHashMap::default(),
            filter_pipelines: FxHashMap::default(),
            blend_pipelines: FxHashMap::default(),
            blend_layouts: std::cell::OnceCell::new(),
            backdrops: FxHashMap::default(),
            image_effect_pipeline: Default::default(),
            fill_shaders: FxHashMap::default(),
            plane: None,
            strip_rect: None,
            in_strip_pass: false,
            full_size_override: None,
        })
    }
    /// Bytes the native device reports as allocated (Metal only), including
    /// driver-owned resources that the cache counters cannot see.
    pub fn debug_device_allocated_bytes(&self) -> Option<u64> {
        #[cfg(target_os = "macos")]
        {
            use objc2_metal::MTLDevice;
            // SAFETY: The raw device is only queried; nothing destroys it.
            let metal = unsafe { self.device.as_hal::<wgpu::hal::api::Metal>() }?;
            Some(metal.raw_device().currentAllocatedSize() as u64)
        }
        #[cfg(not(target_os = "macos"))]
        None
    }
    /// What its caches hold now.
    pub fn debug_cache_stats(&self) -> DebugCacheStats {
        DebugCacheStats {
            shaped_nodes: self.shapes.len(),
            shaped_bytes: self.shapes.values().map(Shaped::bytes).sum(),
            cached_quads: self.shapes.values().map(|s| s.quads.len()).sum(),
            atlas_entries: self.entries.len(),
            atlas_bytes: (self.atlas_size * self.atlas_size * 4) as usize,
            swash_images: self.swash.image_cache.len(),
            swash_outlines: self.swash.outline_command_cache.len(),
            image_textures: self.images.len(),
            image_bytes: self.images.values().map(|i| i.1).sum(),
            canvas_raster_bytes: self.canvases.bytes(),
            svg_raster_bytes: self.svgs.bytes(),
            vertex_buffer_bytes: self.vertex_capacity,
            vertex_buffers: self.mapped.as_ref().map_or(1, |ring| ring.borrow().len()),
            layer_textures: self.layers.len(),
            layer_bytes: self.layers.values().map(|l| l.bytes).sum(),
            images_fitted: self.images_fitted,
            images_dropped: self.images_dropped,
        }
    }
    /// Match the swap chain's alpha mode to `self.background.3` (opaque when
    /// 255, translucent otherwise), switching both ways (`Opaque <-> PreMultiplied`)
    /// whenever opacity changes: DXGI keeps a swap chain's alpha mode for its
    /// life, so changing it remakes the swap chain.
    #[cfg(windows)]
    fn match_background(&mut self) -> Result<(), GpuError> {
        if std::mem::replace(&mut self.background_matched, true) {
            return Ok(());
        }
        let Some(config) = &self.config else {
            return Ok(());
        };
        let want_opaque = self.background.3 == 255;
        let is_opaque = config.alpha_mode == wgpu::CompositeAlphaMode::Opaque;
        if want_opaque == is_opaque {
            return Ok(());
        }
        let target_mode = if want_opaque {
            let supports_opaque = self.layer_present.is_some()
                || self.surface.as_ref().is_some_and(|s| {
                    s.get_capabilities(&self.context.inner.adapter)
                        .alpha_modes
                        .contains(&wgpu::CompositeAlphaMode::Opaque)
                });
            if !supports_opaque {
                return Ok(());
            }
            wgpu::CompositeAlphaMode::Opaque
        } else {
            self.translucent_alpha
        };
        if let Some(config) = &mut self.config {
            if config.alpha_mode == target_mode {
                return Ok(());
            }
            config.alpha_mode = target_mode;
            self.present_unpremultiplies = unpremultiplies(config);
            diagnostics::presenting(presentation(self.layer_present.is_some(), config));
        }
        // Flush any open commands referencing old swap-chain buffers before
        // releasing or recreating the swap chain.
        self.flush_pending();
        // Its own swap chain is made again with the new alpha mode, before a
        // buffer of it becomes the target (`begin_layer_frame`).
        if let Some(present) = &mut self.layer_present
            && let Some(chain) = present.chain.take()
        {
            self.target = texture(&self.device, 1, 1, 1, "retained output placeholder");
            self.view = self.target.create_view(&Default::default());
            self.target_copy_bind = None;
            present.current = None;
            present.changed.clear();
            present.catch_up.clear();
            chain.release(present.buffers.drain(..).map(|(buffer, _)| buffer));
            present.shown = None;
            present.history.clear();
            present.chain = Some(chain.remade(!want_opaque)?);
            self.fresh = true;
            return Ok(());
        }
        // The old swap chain, and the window's composition target with it,
        // go before the new one is made.
        self.surface = None;
        surface::SurfaceSource::recreate(self)?;
        surface::SurfaceSource::configure(self);
        self.fresh = true;
        Ok(())
    }
    /// Whether its window's swap chain presents opaque (the compositor
    /// ignores its alpha). None offscreen.
    pub fn presents_opaque(&self) -> Option<bool> {
        (self.config.as_ref()).map(|c| c.alpha_mode == wgpu::CompositeAlphaMode::Opaque)
    }
    /// The colour the target clears to where nothing is drawn.
    pub fn set_background(&mut self, color: Color) {
        if self.background != color {
            self.background = color;
            self.fresh = true;
            #[cfg(windows)]
            {
                self.background_matched = false;
            }
        }
    }
    /// The GPU adapter it renders with.
    pub fn adapter_info(&self) -> wgpu::AdapterInfo {
        self.info.clone()
    }
    /// The font system it shapes and draws text with.
    pub fn text_system(&self) -> Rc<RefCell<FontSystem>> {
        self.fonts.clone()
    }
    /// Prepared rich text shared with layout measurement.
    pub fn text_cache(&self) -> Rc<RefCell<prepared::TextCache>> {
        self.text_cache.clone()
    }
    /// Install this renderer's text services on `scene`: native shaping,
    /// and measurement from the prepared text it draws from, so layout and
    /// drawing break lines identically. Call `Ui::refresh_text_geometry`
    /// afterwards for a scene with mounted text.
    pub fn install_text(&self, scene: &mut Scene) {
        install_text(scene, &self.text_system(), &self.text_cache());
    }
    /// Physical pixels per logical point (at least 0.1; 1 if not finite).
    pub fn set_scale_factor(&mut self, scale: f32) {
        let scale = if scale.is_finite() {
            scale.max(0.1)
        } else {
            1.
        };
        if self.presents() {
            diagnostics::scaled(scale);
        }
        if self.scale != scale {
            self.flush_pending();
            self.recycle_atlas();
            self.scale = scale;
            self.layers.clear();
            self.shapes.clear();
            self.shaped_bytes = 0;
            self.fresh = true;
        }
    }
    /// Whether the size changed.
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        let (width, height) = target_size(&self.device, width, height);
        if (width, height) == (self.width, self.height) {
            return false;
        }
        #[cfg(own_surfaces)]
        if let Some(present) = &mut self.layer_present {
            present.current = None;
            present.changed.clear();
            present.catch_up.clear();
            #[cfg(target_os = "macos")]
            {
                present.resized_at = Some(std::time::Instant::now());
                present.strips.clear();
                present.pending_strips = None;
                present.base_hole = None;
                present.desired_hole = None;
            }
        }
        self.flush_pending();
        // Layers stay: what they hold changes with layout (their revision),
        // not with the window's size. (Clearing them made a live resize
        // allocate and paint every layer, blurs and all, at every step.)
        // Scratch grows on demand; release it when the window shrinks a lot.
        if self.blur_scratch.as_ref().is_some_and(|scratch| {
            scratch
                .atlas
                .iter()
                .any(|texture| texture.width() > width * 2 || texture.height() > height * 2)
        }) {
            self.blur_scratch = None;
        }
        self.width = width;
        self.height = height;
        self.spare = None;
        self.target_copy_bind = None;
        self.backdrops.clear();
        // A surface of the renderer's own becomes the target
        // (`begin_layer_frame`), resized there on Windows.
        #[cfg(own_surfaces)]
        let layered = self.layer_present.is_some();
        #[cfg(not(own_surfaces))]
        let layered = false;
        let (target_width, target_height) = if layered { (1, 1) } else { (width, height) };
        self.target = texture(
            &self.device,
            target_width,
            target_height,
            1,
            "retained output",
        );
        self.view = self.target.create_view(&Default::default());
        #[cfg(target_os = "macos")]
        if self.layer_present.is_none() {
            written(&self.device, &self.queue, &self.view);
        }
        // Windows presenting through its own swap chain resizes it now, as
        // the window changes size (a swap chain left at the old size shows
        // black beyond it until the next frame), and leaves wgpu's surface
        // unconfigured. The target no longer holds an old buffer (above).
        #[cfg(windows)]
        if let Some(present) = &mut self.layer_present
            && let Some(chain) = present.chain.take()
        {
            chain.release(present.buffers.drain(..).map(|(buffer, _)| buffer));
            present.shown = None;
            present.history.clear();
            match chain.resized(width, height) {
                Ok(mut chain) => {
                    match chain.buffers(&self.device, width, height) {
                        Ok(buffers) => {
                            present.buffers = buffers.into_iter().map(|b| (b, None)).collect()
                        }
                        // The next frame tries again (`begin_layer_frame`).
                        Err(error) => eprintln!("zgx: {error}"),
                    }
                    present.chain = Some(chain);
                }
                // Lost with its device: the next frame fails as lost
                // (`begin_layer_frame`), and the host makes a new renderer.
                Err(error) => eprintln!("zgx: {error}"),
            }
        }
        let own_chain = cfg!(windows) && layered;
        if !own_chain && let (Some(s), Some(c)) = (&self.surface, &mut self.config) {
            c.width = width;
            c.height = height;
            s.configure(&self.device, c);
        }
        // AppKit shows the resized layer when its transaction commits. A
        // drawable presented outside it lands a frame late, so the window
        // briefly shows stretched or empty content.
        #[cfg(target_os = "macos")]
        {
            self.set_transaction_present(true);
            self.widen_drawables();
        }
        self.blit_bind = self
            .blit
            .as_ref()
            .map(|p| blit_group(&self.device, p, &self.view));
        self.fresh = true;
        true
    }
    /// Render as `render`, without counting `damage` among what the frame
    /// changed: a repaint for comparison (`ZGX_DAMAGE_CHECK`) must leave
    /// later frames to bring their surfaces up to date as they otherwise would.
    pub fn render_uncounted(
        &mut self,
        scene: &Scene,
        damage: &[Rect],
    ) -> Result<GpuStats, GpuError> {
        #[cfg(own_surfaces)]
        let changed = self
            .layer_present
            .as_ref()
            .map(|present| present.changed.clone());
        let stats = self.render(scene, damage);
        #[cfg(own_surfaces)]
        if let (Some(present), Some(changed)) = (self.layer_present.as_mut(), changed) {
            present.changed = changed;
        }
        stats
    }
    /// Set or clear an opaque interior hole (window logical coordinates) on the
    /// base plane so macOS backs only the visible chrome strips around an opaque
    /// native view instead of a full-window IOSurface. Returns `true` when the
    /// strip layout changed and the caller should include full-window damage so
    /// the new surfaces draw and swap in the same Core Animation transaction.
    pub fn set_base_hole(&mut self, #[allow(unused)] hole: Option<Rect>) -> bool {
        #[cfg(target_os = "macos")]
        {
            let Some(present) = self.layer_present.as_mut() else {
                return false;
            };
            if present.plain_only {
                return false;
            }
            let desired = hole
                .and_then(|h| compute_base_strips(h, self.width, self.height, self.scale))
                .unwrap_or_default();
            let same_px = |a: &[((u32, u32, u32, u32), Rect)], b: &[((u32, u32, u32, u32), Rect)]| {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0)
            };
            let current_px: Vec<((u32, u32, u32, u32), Rect)> = match &present.pending_strips {
                Some(pending) => pending.clone(),
                None => present.strips.iter().map(|s| (s.px, s.rect)).collect(),
            };
            present.desired_hole = hole;
            if same_px(&current_px, &desired) {
                return false;
            }
            present.pending_strips = Some(desired);
            return true;
        }
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// Whether any base-plane backdrop blur or non-normal blend mode touches `hole`.
    #[cfg(target_os = "macos")]
    fn base_hole_blocked(&self, scene: &Scene, hole: Rect) -> bool {
        if scene
            .visible_blur_bounds()
            .iter()
            .any(|(rect, _)| rect.intersects(hole))
        {
            return true;
        }
        let mut items = scene.layer_items_within(None, Some(&[hole]));
        self.plane_filter(&mut items);
        items.iter().any(|item| {
            item.isolated && scene.blend(item.id) != zgx::scene::BlendMode::Normal
        })
    }

    /// Draw `scene`'s `damage` (logical rectangles) to the target, and report
    /// what it did.
    pub fn render(&mut self, scene: &Scene, damage: &[Rect]) -> Result<GpuStats, GpuError> {
        #[cfg(target_os = "macos")]
        {
            self.idle = false;
        }
        #[cfg(debug_assertions)]
        if let Some(error) = inject::take(self) {
            return Err(error);
        }
        let presented = std::mem::take(&mut self.present_stats);
        // The last frame left an image out: this one tries it again, over
        // the whole window (only what changed would miss where it goes).
        let whole;
        let damage = if std::mem::take(&mut self.redraw_dropped) {
            whole = [scene.bounds(scene.root())];
            &whole[..]
        } else {
            damage
        };
        #[cfg(target_os = "macos")]
        let use_strips = {
            let desired_hole = self
                .layer_present
                .as_ref()
                .filter(|p| !p.plain_only)
                .and_then(|p| p.desired_hole);
            let blocked = desired_hole.is_some_and(|hole| self.base_hole_blocked(scene, hole));
            if let Some(present) = self.layer_present.as_mut()
                && !present.plain_only
            {
                if blocked {
                    if !present.strips.is_empty() || present.pending_strips.is_some() {
                        present.pending_strips = Some(Vec::new());
                    }
                } else if present.pending_strips.is_none()
                    && present.strips.is_empty()
                    && let Some(hole) = desired_hole
                    && let Some(desired) = compute_base_strips(hole, self.width, self.height, self.scale)
                {
                    present.pending_strips = Some(desired);
                }
                if let Some(new_layout) = present.pending_strips.take() {
                    if new_layout.is_empty() {
                        if !present.strips.is_empty() {
                            present.strips.clear();
                            present.base_hole = None;
                            self.fresh = true;
                            present_log::log(|| "base-strips off -> full".into());
                        }
                    } else {
                        let mut old = std::mem::take(&mut present.strips);
                        let mut next = Vec::with_capacity(new_layout.len());
                        for (px, rect) in new_layout {
                            if let Some(pos) = old.iter().position(|s| s.px == px) {
                                let mut kept = old.swap_remove(pos);
                                kept.rect = rect;
                                next.push(kept);
                            } else {
                                next.push(BaseStrip::new(px, rect));
                            }
                        }
                        present.strips = next;
                        present.base_hole = desired_hole;
                        let strip_bytes: u64 = present
                            .strips
                            .iter()
                            .map(|s| s.px.2 as u64 * s.px.3 as u64 * 4)
                            .sum();
                        present_log::log(|| {
                            format!(
                                "base-strips on count={} bytes={:.2}MiB (full={:.2}MiB)",
                                present.strips.len(),
                                strip_bytes as f64 / 1048576.0,
                                (self.width as u64 * self.height as u64 * 4) as f64 / 1048576.0,
                            )
                        });
                    }
                }
                !present.strips.is_empty()
            } else {
                false
            }
        };
        #[cfg(not(target_os = "macos"))]
        let use_strips = false;
        let rendered = {
            let _span = zgx::profile::span(zgx::profile::Phase::Paint);
            #[cfg(target_os = "macos")]
            if use_strips {
                self.render_base_strips(scene, damage)
            } else {
                self.render_inner(scene, damage)
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = use_strips;
                self.render_inner(scene, damage)
            }
        };
        let mut stats = rendered.map_err(|error| self.failed(error))?;
        if stats.shaped_nodes > 0 {
            // Words shaped by measurement or this frame are reused by the next
            // shaping frames (streaming text repeats nearly all of them, and a
            // changing value most of its words); ones unused a few shaping
            // frames go, and the table shrinks after a burst, so the cache
            // stays the size of visible text (see `ShapeRunCache::trim`).
            self.fonts.borrow_mut().shape_run_cache.trim(SHAPE_RUN_AGES);
            // Prepared text likewise: what is drawn, and a little of the rest.
            let mut cache = self.text_cache.borrow_mut();
            if cache.needs_trim() {
                cache.trim(self.shapes.values().filter_map(|shaped| shaped.prepared));
            }
        }
        stats.draw_calls += presented.draw_calls;
        stats.instances += presented.instances;
        // Offscreen, drawing is the whole frame; a window's ends once it
        // shows (`present_with_notify`), its wait for the GPU and for its
        // point in a refresh counted in it, not in the next.
        if !self.presents() {
            zgx::profile::frame();
        }
        Ok(stats)
    }
    /// Whether frames are shown (a window's surface, or surfaces of its
    /// own), so `present_with_notify` ends them.
    fn presents(&self) -> bool {
        #[cfg(own_surfaces)]
        if self.layer_present.is_some() {
            return true;
        }
        self.surface.is_some()
    }
    fn render_inner(&mut self, scene: &Scene, damage: &[Rect]) -> Result<GpuStats, GpuError> {
        if let Some(reason) = self.context.lost() {
            return Err(GpuError::device_lost(&reason));
        }
        loop {
            match self.render_once(scene, damage) {
                Err(error)
                    if error.0 == "glyph atlas capacity exceeded in one frame"
                        && self.atlas_size < MAX_ATLAS =>
                {
                    self.reset_atlas((self.atlas_size * 2).min(MAX_ATLAS))
                }
                // More glyphs than the largest atlas holds in one frame: that
                // frame is skipped (the next recycles the atlas first), not
                // the app closed.
                Err(error)
                    if error.0 == "glyph atlas capacity exceeded in one frame"
                        || error.0 == "glyph metadata exceeds 8192 entries in one frame" =>
                {
                    return Err(GpuError::over_texture_budget(&error.0));
                }
                result => return result,
            }
        }
    }
    /// Render dirty base-plane strips around an opaque native view, reusing the
    /// single renderer's glyph atlas, `MetalFrame`, vertex ring, and layer cache.
    #[cfg(target_os = "macos")]
    fn render_base_strips(&mut self, scene: &Scene, damage: &[Rect]) -> Result<GpuStats, GpuError> {
        if let Some(reason) = self.context.lost() {
            return Err(GpuError::device_lost(&reason));
        }
        let (full_w, full_h) = (self.width, self.height);
        self.layer_budget = layer_budget(full_w, full_h);
        self.flush_pending();
        let stale = std::mem::take(&mut self.effect_jobs);
        self.forget_effects(&stale);
        if self.scene_identity != Some(scene.identity()) {
            self.scene_identity = Some(scene.identity());
            self.layers.clear();
            self.shapes.clear();
            self.node_images.clear();
            self.shaped_bytes = 0;
            self.fresh = true;
            self.pruned_revision = None;
            self.pruned_images = None;
        }
        if self.pruned_revision != Some(scene.prune_revision()) {
            self.pruned_revision = Some(scene.prune_revision());
            self.prune(scene);
        }
        let frame = self.layer_frame;
        self.layers.retain(|id, cache| {
            cache.parked = scene.contains(*id) && !scene.is_layer(*id);
            scene.contains(*id)
                && (!cache.parked || cache.transformed && frame - cache.used < LAYER_PARK_FRAMES)
        });
        if let Some(atlas) = &mut self.effects {
            let layers = &self.layers;
            atlas
                .slots
                .retain(|id, _| layers.get(id).is_some_and(|cache| !cache.parked));
            if atlas.slots.is_empty() && frame - atlas.used >= LAYER_PARK_FRAMES {
                self.effects = None;
                self.images.remove(&effects::EFFECT_ATLAS);
            }
        }
        let full_origin = self.layer_origin;
        let full_fresh = std::mem::take(&mut self.fresh);
        let full_kept = self.kept.take();
        let mut strips = {
            let present = self.layer_present.as_mut().expect("strip mode");
            std::mem::take(&mut present.strips)
        };
        let saved_full = {
            let present = self.layer_present.as_mut().expect("strip mode");
            (
                std::mem::take(&mut present.buffers),
                present.shown.take(),
                present.current.take(),
                present.frame,
                std::mem::take(&mut present.history),
                std::mem::take(&mut present.changed),
                std::mem::take(&mut present.catch_up),
            )
        };
        let mut total = GpuStats::default();
        let mut err: Option<GpuError> = None;
        self.in_strip_pass = true;
        self.full_size_override = Some((full_w, full_h));
        for strip in &mut strips {
            if full_fresh {
                strip.fresh = true;
            }
            let strip_damage: Vec<Rect> = if strip.fresh {
                vec![strip.rect]
            } else {
                damage
                    .iter()
                    .filter_map(|d| d.intersection(strip.rect))
                    .collect()
            };
            if strip_damage.is_empty() {
                continue;
            }
            {
                let present = self.layer_present.as_mut().expect("strip mode");
                std::mem::swap(&mut present.buffers, &mut strip.buffers);
                std::mem::swap(&mut present.shown, &mut strip.shown);
                std::mem::swap(&mut present.current, &mut strip.current);
                std::mem::swap(&mut present.frame, &mut strip.frame);
                std::mem::swap(&mut present.history, &mut strip.history);
                std::mem::swap(&mut present.changed, &mut strip.changed);
                std::mem::swap(&mut present.catch_up, &mut strip.catch_up);
            }
            self.width = strip.px.2;
            self.height = strip.px.3;
            self.layer_origin = (strip.rect.x, strip.rect.y);
            self.strip_rect = Some(strip.rect);
            self.fresh = strip.fresh;
            self.kept = strip.kept.take();
            if let Some(prev) = strip.pending_encoder.take() {
                *self.pending.get_mut() = Some(prev);
            }
            let res = self.render_inner(scene, &strip_damage);
            strip.fresh = self.fresh;
            strip.kept = self.kept.take();
            if let Some(cmd) = self.metal_inflight.borrow_mut().take() {
                strip.metal_inflight = Some(cmd);
            }
            if let Some(enc) = self.pending.get_mut().take() {
                strip.pending_encoder = Some(enc);
            }
            {
                let present = self.layer_present.as_mut().expect("strip mode");
                std::mem::swap(&mut present.buffers, &mut strip.buffers);
                std::mem::swap(&mut present.shown, &mut strip.shown);
                std::mem::swap(&mut present.current, &mut strip.current);
                std::mem::swap(&mut present.frame, &mut strip.frame);
                std::mem::swap(&mut present.history, &mut strip.history);
                std::mem::swap(&mut present.changed, &mut strip.changed);
                std::mem::swap(&mut present.catch_up, &mut strip.catch_up);
            }
            match res {
                Ok(stats) => {
                    total.draw_calls += stats.draw_calls;
                    total.render_passes += stats.render_passes;
                    total.blur_passes += stats.blur_passes;
                    total.blur_slots += stats.blur_slots;
                    total.blur_texels += stats.blur_texels;
                    total.blur_output_pixels += stats.blur_output_pixels;
                    total.instances += stats.instances;
                    total.damaged_pixels += stats.damaged_pixels;
                    total.geometry_rebuilds += stats.geometry_rebuilds;
                    total.glyph_uploads += stats.glyph_uploads;
                    total.image_uploads += stats.image_uploads;
                    total.images_dropped += stats.images_dropped;
                    total.native_surface_imports += stats.native_surface_imports;
                    total.native_surface_conversions += stats.native_surface_conversions;
                    total.canvas_rasterizations += stats.canvas_rasterizations;
                    total.canvas_quads += stats.canvas_quads;
                    total.svg_rasterizations += stats.svg_rasterizations;
                    total.shaped_nodes += stats.shaped_nodes;
                    total.vertex_buffer_allocations += stats.vertex_buffer_allocations;
                    total.layer_repaints += stats.layer_repaints;
                    total.layer_cache_hits += stats.layer_cache_hits;
                    total.layer_texture_allocations += stats.layer_texture_allocations;
                    total.scroll_copies += stats.scroll_copies;
                    total.effect_passes += stats.effect_passes;
                    total.patched_items += stats.patched_items;
                }
                Err(e) => {
                    err = Some(e);
                    break;
                }
            }
        }
        self.width = full_w;
        self.height = full_h;
        self.layer_origin = full_origin;
        self.strip_rect = None;
        self.in_strip_pass = false;
        self.full_size_override = None;
        self.fresh = false;
        self.kept = full_kept;
        {
            let present = self.layer_present.as_mut().expect("strip mode");
            present.buffers = saved_full.0;
            present.shown = saved_full.1;
            present.current = saved_full.2;
            present.frame = saved_full.3;
            present.history = saved_full.4;
            present.changed = saved_full.5;
            present.catch_up = saved_full.6;
            present.strips = strips;
        }
        match err {
            Some(e) => Err(e),
            None => Ok(total),
        }
    }

    fn render_once(&mut self, scene: &Scene, damage: &[Rect]) -> Result<GpuStats, GpuError> {
        let (budget_w, budget_h) = self.full_size_override.unwrap_or((self.width, self.height));
        self.layer_budget = layer_budget(budget_w, budget_h);
        if !self.in_strip_pass {
            // A frame deferred but never presented draws into the retained target
            // before this one prunes images or layers it may reference.
            self.flush_pending();
            // Effect jobs a failed frame planned and never drew name layers
            // this frame may have dropped: their slots draw again when wanted.
            let stale = std::mem::take(&mut self.effect_jobs);
            self.forget_effects(&stale);
            if self.scene_identity != Some(scene.identity()) {
                self.scene_identity = Some(scene.identity());
                self.layers.clear();
                self.shapes.clear();
                self.node_images.clear();
                self.shaped_bytes = 0;
                self.fresh = true;
                self.pruned_revision = None;
                self.pruned_images = None;
            }
            // Appending rows cannot leave stale per-node caches.
            if self.pruned_revision != Some(scene.prune_revision()) {
                self.pruned_revision = Some(scene.prune_revision());
                self.prune(scene);
            }
            let frame = self.layer_frame;
            self.layers.retain(|id, cache| {
                cache.parked = scene.contains(*id) && !scene.is_layer(*id);
                scene.contains(*id)
                    && (!cache.parked || cache.transformed && frame - cache.used < LAYER_PARK_FRAMES)
            });
            if let Some(atlas) = &mut self.effects {
                let layers = &self.layers;
                atlas
                    .slots
                    .retain(|id, _| layers.get(id).is_some_and(|cache| !cache.parked));
                // Unwanted a while, the atlas goes; the next effect makes another.
                if atlas.slots.is_empty() && frame - atlas.used >= LAYER_PARK_FRAMES {
                    self.effects = None;
                    self.images.remove(&effects::EFFECT_ATLAS);
                }
            }
        }
        // Scroll moves this frame can copy; the rest repaint their clip.
        let mut edges = Vec::new();
        let (copies, repaint) = match self.plane_offset() {
            // An overlay plane's surface repaints what scrolls.
            Some(_) => (Vec::new(), self.plane_scrolled(scene)),
            None => self.scroll_copies(scene, damage, &mut edges),
        };
        self.copies = copies;
        let extended;
        let damage = if repaint.is_empty() {
            damage
        } else {
            extended = [damage, &repaint].concat();
            &extended[..]
        };
        // An overlay plane draws in its own box's space.
        let local;
        let damage = match self.plane_damage(damage) {
            Some(within) => {
                local = within;
                &local[..]
            }
            None => damage,
        };
        if damage.is_empty() && !self.fresh && self.copies.is_empty() {
            return Ok(GpuStats::default());
        }
        self.image_frame = self.image_frame.wrapping_add(1);
        // Visit only subtrees that paint inside the damage the frame will
        // actually repaint. When visible backdrop blurs exist, expand the
        // cull regions by any intersecting blur rects (`blur_damage`) so
        // subtrees behind a touched blur are visited while unrelated regions
        // stay culled.
        let viewport = Rect::new(
            0.,
            0.,
            self.width as f32 / self.scale,
            self.height as f32 / self.scale,
        );
        // A popup window's renderer walks its root's subtree alone.
        let start = self.plane_popup();
        let mut visible_blurs = match start {
            Some(root) if !scene.popup_has_backdrop_blur(root) => Vec::new(),
            _ => scene.visible_blur_bounds(),
        };
        let blur = match start {
            Some(root) => scene.popup_has_backdrop_blur(root),
            None => !visible_blurs.is_empty(),
        };
        if blur
            && let Some((ox, oy)) = self.plane_offset()
        {
            for (rect, _) in &mut visible_blurs {
                rect.x -= ox;
                rect.y -= oy;
            }
        }
        let merged = (!self.fresh && (start.is_none() || !blur)).then(|| {
            let mut regions = if blur {
                blur_damage(damage, &visible_blurs, viewport, self.scale)
            } else {
                merge_damage(damage, viewport, self.scale)
            };
            // Merging a one-pixel side with the exposed strip it touches
            // would turn their L-shaped union back into the entire view.
            if !edges.is_empty() {
                repaint_edges(&mut regions, edges, self.scale, self.width, self.height);
            }
            regions
        });
        let blur_touched = blur
            && merged.as_ref().is_none_or(|regions| {
                regions
                    .iter()
                    .any(|region| visible_blurs.iter().any(|(b, _)| region.intersects(*b)))
            });
        if blur_touched || self.fresh {
            self.kept = None;
        }
        if start.is_some_and(|root| !scene.contains(root)) {
            return Ok(GpuStats::default());
        }
        // Only leaves repainted since the window was drawn whole: their
        // instances patched in place, the rest drawn as they were.
        let unpatched = self.kept.as_ref().is_some_and(|kept| !kept.patched);
        if !blur_touched
            && let Some(regions) = &merged
            && let Some(stats) = self.render_kept(scene, damage, regions, viewport)?
        {
            self.unpatched_keeps = 0;
            self.patchable.refused = false;
            if let Some(kept) = &mut self.kept {
                kept.patched = true;
            }
            self.patched = true;
            self.rendered_serial = Some(scene.flush_serial());
            return Ok(stats);
        }
        // A kept frame lost before it patched once (one kept each frame a
        // fling repaints whole, lost to the next): after a few, frames drawn
        // whole keep none until frames in a row would patch.
        // (Still kept: patched, drawn as usual for its little damage.)
        match &mut self.kept {
            None if unpatched => {
                self.unpatched_keeps = self.unpatched_keeps.saturating_add(1);
            }
            Some(kept) if merged.is_some() => {
                kept.patched = true;
                self.unpatched_keeps = 0;
            }
            _ => {}
        }
        // Kept up to date, drawn as usual this frame (little damage).
        let maintained = self.kept.is_some();
        let was_patched = std::mem::replace(&mut self.patched, maintained);
        // Lost (a change it couldn't patch, before it had patched): kept
        // again once a few frames in a row show it would patch.
        let patchable = match (&merged, maintained) {
            (Some(regions), false) => self.would_patch(scene, regions, viewport),
            _ => 0,
        };
        // A frame that would patch: the next drawn whole keeps again.
        if patchable > 0 {
            self.unpatched_keeps = 0;
        }
        // Drawn whole and kept to patch from: a frame whole anyway (the
        // first, a full repaint), one after a patched frame, so that
        // patching goes on after a change it can't patch, or one after
        // frames it would have patched.
        let keep = !maintained
            && start.is_none()
            && !self.in_layer
            && !self.atlas_filling()
            && (!blur_touched || self.fresh)
            && (self.fresh
                || was_patched
                || patchable >= KEEP_AGAIN
                || self.unpatched_keeps < UNPATCHED_KEEPS
                    && damage.iter().any(|d| {
                        d.x <= 0.
                            && d.y <= 0.
                            && d.x + d.width >= viewport.width
                            && d.y + d.height >= viewport.height
                    }));
        if !maintained {
            self.kept = None;
        }
        let mut inherited = Vec::new();
        let (items, merged) = match &merged {
            _ if keep => (
                scene.layer_items_recorded(&mut inherited),
                merged.map(|_| vec![viewport]),
            ),
            Some(regions) => (
                scene.layer_items_within(start, Some(&self.plane_world(regions))),
                merged,
            ),
            None => (scene.layer_items(start), merged),
        };
        // Around native views, only this plane's paint (planes.rs).
        if keep && self.divided() {
            self.filter_inherited(&items, &mut inherited);
        }
        let items = self.plane_items(items);
        let mut layer_stats = GpuStats::default();
        self.layer_frame += 1;
        for item in &items {
            if item.isolated && item.effects.opacity > 0. {
                self.prepare_layer(scene, item.id, 1., &mut layer_stats)?;
            }
        }
        self.prepare_effects(scene, &items)?;
        // Kept only if every item draws flat (no layer, no effect) from
        // what the scene marks when it changes.
        let keep = keep
            && self.effect_jobs.is_empty()
            && items
                .iter()
                .all(|item| !item.isolated && !changes_unmarked(item.kind));
        let mut stats = match keep {
            true => self.render_keeping(scene, items, inherited, damage, merged, viewport)?,
            false => self.render_flat::<FRAME>(scene, items, damage, merged, false)?,
        };
        stats.add_made(&std::mem::take(&mut self.patch_stats));
        self.rendered_serial = Some(scene.flush_serial());
        stats.layer_repaints = layer_stats.layer_repaints;
        stats.layer_cache_hits = layer_stats.layer_cache_hits;
        stats.layer_texture_allocations = layer_stats.layer_texture_allocations;
        stats.damaged_pixels += layer_stats.damaged_pixels;
        stats.draw_calls += layer_stats.draw_calls;
        stats.render_passes += layer_stats.render_passes;
        stats.blur_passes += layer_stats.blur_passes;
        stats.blur_slots += layer_stats.blur_slots;
        stats.blur_texels += layer_stats.blur_texels;
        stats.blur_output_pixels += layer_stats.blur_output_pixels;
        stats.effect_passes += layer_stats.effect_passes;
        stats.instances += layer_stats.instances;
        stats.shaped_nodes += layer_stats.shaped_nodes;
        stats.glyph_uploads += layer_stats.glyph_uploads;
        stats.image_uploads += layer_stats.image_uploads;
        stats.images_dropped += layer_stats.images_dropped;
        stats.native_surface_imports += layer_stats.native_surface_imports;
        stats.native_surface_conversions += layer_stats.native_surface_conversions;
        stats.canvas_rasterizations += layer_stats.canvas_rasterizations;
        stats.svg_rasterizations += layer_stats.svg_rasterizations;
        stats.geometry_rebuilds += layer_stats.geometry_rebuilds;
        stats.vertex_buffer_allocations += layer_stats.vertex_buffer_allocations;
        Ok(stats)
    }
    /// Drop cached shapes, canvases, SVGs and textures of nodes that are gone.
    fn prune(&mut self, scene: &Scene) {
        self.node_images.retain(|id, _| scene.contains(*id));
        self.node_ramps.retain(|id, _| scene.contains(*id));
        let shown: std::collections::HashSet<&RampKey> = self.node_ramps.values().collect();
        self.ramps.retain(|key, _| shown.contains(key));
        self.shapes.retain(|id, _| {
            scene.contains(*id)
                && matches!(
                    scene.kind(*id),
                    NodeKind::Text { .. } | NodeKind::RichText { .. }
                )
        });
        if !self.shaped_like.is_empty() {
            self.shaped_like.retain(|_, id| scene.contains(*id));
        }
        self.shaped_bytes = self.shapes.values().map(Shaped::bytes).sum();
        self.canvases.retain(scene);
        self.svgs.retain(scene);
        // Mounting ordinary rows never retires a texture. Keep pruning
        // the per-node caches above independently of the image walk.
        if self.pruned_images == Some(scene.image_revision()) {
            return;
        }
        self.pruned_images = Some(scene.image_revision());
        if !self.images.is_empty() {
            let mut live_images: std::collections::HashSet<u64> = scene.image_ids().collect();
            live_images.extend(self.canvases.image_ids());
            live_images.extend(self.ramps.values().map(|ramp| ramp.id()));
            live_images.extend(self.svgs.image_ids());
            // Effect layers' atlas and masks.
            live_images.insert(effects::EFFECT_ATLAS);
            live_images.extend(
                self.layers
                    .keys()
                    .filter(|id| scene.contains(**id))
                    .filter_map(|id| scene.mask(*id).map(|mask| mask.image.id())),
            );
            #[cfg(target_os = "macos")]
            if let Some(cache) = &mut self.native_surfaces {
                cache.retain(&live_images);
            }
            self.images.retain(|id, _| live_images.contains(id));
            self.image_used.retain(|id, _| live_images.contains(id));
            if let Some(effects) = &mut self.effects {
                effects.retain_masks(&live_images);
            }
        }
    }
    /// Bring `id`'s layer texture up to date. `magnification`: how much its
    /// parent's content is magnified on screen (by transformed ancestors);
    /// with its own scale, it picks the raster scale (`raster_step`).
    fn prepare_layer(
        &mut self,
        scene: &Scene,
        id: NodeId,
        magnification: f32,
        stats: &mut GpuStats,
    ) -> Result<(), GpuError> {
        let revision = scene.layer_revision(id);
        let root = scene.bounds(id);
        let local = scene.local_transform(id);
        // Parked a while once it has none (`LAYER_PARK_FRAMES`).
        let transformed =
            !local.is_identity() || scene.filter_blur(id) > 0. || scene.mask(id).is_some();
        let magnification = magnification * local.magnification();
        let current = self.layers.get(&id).map(|cache| cache.step);
        let mut step = raster_step(magnification, current);
        let frame = self.layer_frame;
        if let Some(cache) = self.layers.get_mut(&id)
            && cache.revision == revision
            && cache.step == step
        {
            cache.bounds.x += root.x - cache.root_origin.0;
            cache.bounds.y += root.y - cache.root_origin.1;
            cache.root_origin = (root.x, root.y);
            cache.transformed = transformed;
            cache.used = frame;
            cache.parked = false;
            stats.layer_cache_hits += 1;
            return Ok(());
        }
        let content = scene.layer_bounds(id);
        let limit = self.device.limits().max_texture_dimension_2d;
        // Magnified past what the texture limits or the budget allow, a
        // layer renders at the finest scale that fits. One larger than a
        // texture or the budget at the device's scale (a strip of thousands
        // of rows, say) renders coarser instead of failing every frame.
        let pixels = |step: i32| {
            let scale = self.scale * step_scale(step);
            (content.width + 2. / scale) * scale * (content.height + 2. / scale) * scale
        };
        // Its texels at most, as made below: the content's, a texel of
        // border each side, and one more where its origin goes on the grid.
        let fits = |step: i32| {
            let scale = self.scale * step_scale(step);
            let (width, height) = (content.width * scale + 4., content.height * scale + 4.);
            width <= limit as f32
                && height <= limit as f32
                && width * height * 4. <= self.layer_budget as f32
        };
        while (step > 0 && (!fits(step) || pixels(step) * 4. > 16. * 1024. * 1024.))
            || (step > MIN_LAYER_STEP && !fits(step))
        {
            step -= 1;
        }
        let device_scale = self.scale;
        // Placed by layout alone (no translation on it or above it, no
        // transform), its texels go on the raster grid: text inside snaps to
        // the texture's pixels, so an origin between device pixels would draw
        // every glyph resampled, soft. Translated layers keep their exact
        // origin, so a cached one moved by a fraction draws as a fresh one would.
        let translated = std::iter::once(id).chain(scene.ancestors(id)).any(|node| {
            let t = scene.transform(node);
            t.x != 0. || t.y != 0.
        });
        // Its scale, bounds and texels at `step`.
        let place = |step: i32| {
            let scale = device_scale * step_scale(step);
            // A transparent texel border lets linear sampling preserve fractional
            // translation coverage (and smooth a rotated layer's edges) instead
            // of clamping opaque edge pixels.
            let bounds = content.expand(1. / scale);
            let bounds = if transformed || translated {
                bounds
            } else {
                let (x, y) = ((bounds.x * scale).floor() / scale, (bounds.y * scale).floor() / scale);
                Rect::new(x, y, bounds.x + bounds.width - x, bounds.y + bounds.height - y)
            };
            let width = (bounds.width * scale).ceil().max(1.) as u32;
            let height = (bounds.height * scale).ceil().max(1.) as u32;
            let bounds = Rect::new(bounds.x, bounds.y, width as f32 / scale, height as f32 / scale);
            (scale, bounds, width, height)
        };
        let (scale, bounds, width, height) = place(step);
        // Too large for a texture at any scale (or not finite): it draws
        // nothing, rather than failing every frame (`render_flat` skips an
        // isolated item with no layer).
        if !fits(step) || width > limit || height > limit {
            self.layers.remove(&id);
            if !std::mem::replace(&mut self.unrasterizable_logged, true) {
                eprintln!("zgx: a layer of {content:?} is too large to draw at any scale");
            }
            return Ok(());
        }
        let bytes = width as usize * height as usize * 4;
        let mut items = scene.layer_items(Some(id));
        self.plane_filter(&mut items);
        for item in &items {
            if item.isolated && item.effects.opacity > 0. {
                self.prepare_layer(scene, item.id, magnification, stats)?;
            }
        }
        let budget = self.layer_budget;
        let mut existing = self.layers.get(&id).map_or(0, |l| l.bytes);
        let mut used: usize = self.layers.values().map(|l| l.bytes).sum();
        let over = |count: usize, used: usize, existing: usize, known: bool| {
            (!known && count >= 1024) || used - existing + bytes > budget
        };
        if over(
            self.layers.len(),
            used,
            existing,
            self.layers.contains_key(&id),
        ) {
            // Parked layers give way first.
            self.layers
                .retain(|other, _| *other == id || scene.is_layer(*other));
            existing = self.layers.get(&id).map_or(0, |l| l.bytes);
            used = self.layers.values().map(|l| l.bytes).sum();
        }
        if used - existing + bytes > budget {
            // Then any this frame hasn't drawn (yet): one drawn later in it
            // renders again.
            self.layers
                .retain(|other, cache| *other == id || cache.used == frame);
            existing = self.layers.get(&id).map_or(0, |l| l.bytes);
            used = self.layers.values().map(|l| l.bytes).sum();
        }
        if !self.layers.contains_key(&id) && self.layers.len() >= 1024 {
            return Err(GpuError::over_texture_budget(
                "isolated layers exceed 1024 texture limit",
            ));
        }
        // Still over with what this frame draws (several window-sized layers
        // on a 5K display): this one still renders at its own scale, over the
        // budget, rather than the frame failing, and every frame after it
        // while the layers stay (ASK-400: the window stopped repainting).
        // Rendering it coarser into the room left made the window a smear
        // that stayed blurred (0.1.6).
        let room = budget.saturating_sub(used - existing);
        if bytes > room && !std::mem::replace(&mut self.unrasterizable_logged, true) {
            eprintln!(
                "zgx: isolated layers exceed the {} MiB budget; drawing over it",
                budget >> 20
            );
        }
        // Its effect layers' jobs, for the `render_flat` just below: planned
        // once nothing can fail before it takes them (`render_once`).
        self.prepare_effects(scene, &items)?;
        // Animated layers change size every frame: round allocations up and
        // reuse any texture that fits without wasting more than half of it.
        let (alloc_w, alloc_h) = (
            width.next_multiple_of(64).min(limit),
            height.next_multiple_of(64).min(limit),
        );
        let existing = self.layers.remove(&id);
        let (texture, bind) = if let Some(cache) = existing.filter(|cache| {
            let (w, h) = (cache.texture.width(), cache.texture.height());
            w >= width
                && h >= height
                && u64::from(w) * u64::from(h) <= 2 * u64::from(alloc_w) * u64::from(alloc_h)
        }) {
            (cache.texture, cache.bind)
        } else {
            let texture = texture(&self.device, alloc_w, alloc_h, 1, "isolated subtree");
            let bind = self.texture_bind(
                &texture.create_view(&Default::default()),
                "isolated subtree",
            );
            stats.layer_texture_allocations += 1;
            (texture, bind)
        };
        let bytes = texture.width() as usize * texture.height() as usize * 4;
        // The content occupies the top-left corner; the quad samples just that.
        let uv = [
            width as f32 / texture.width() as f32,
            height as f32 / texture.height() as f32,
        ];
        let view = texture.create_view(&Default::default());
        let target = std::mem::replace(&mut self.target, texture);
        let old_view = std::mem::replace(&mut self.view, view);
        let old_size = (self.width, self.height);
        self.width = self.target.width();
        self.height = self.target.height();
        let background = self.background;
        self.background = Color(0, 0, 0, 0);
        let fresh = self.fresh;
        self.fresh = true;
        // Everything inside draws at the layer's raster scale: glyphs,
        // canvases and nested layers rasterize as finely as it shows.
        self.scale = scale;
        let mut local = items;
        zgx::scene::translate_items(&mut local, -bounds.x, -bounds.y);
        // Nested layer images remain world-positioned in their cache; pass the offset
        // separately so the same texture can be composed into any ancestor layer.
        let old_origin = self.layer_origin;
        self.layer_origin = (bounds.x, bounds.y);
        let in_layer = std::mem::replace(&mut self.in_layer, true);
        // `fresh` repaints the whole texture, slack included, so an earlier
        // larger frame never bleeds into sampling at the content's edge.
        let result = self.render_flat::<FRAME>(
            scene,
            local,
            &[Rect::new(0., 0., bounds.width, bounds.height)],
            None,
            false,
        );
        self.in_layer = in_layer;
        self.layer_origin = old_origin;
        let texture = std::mem::replace(&mut self.target, target);
        let _view = std::mem::replace(&mut self.view, old_view);
        self.width = old_size.0;
        self.height = old_size.1;
        self.scale = device_scale;
        self.background = background;
        self.fresh = fresh;
        let result = result?;
        stats.draw_calls += result.draw_calls;
        stats.render_passes += result.render_passes;
        stats.blur_passes += result.blur_passes;
        stats.blur_slots += result.blur_slots;
        stats.blur_texels += result.blur_texels;
        stats.blur_output_pixels += result.blur_output_pixels;
        stats.effect_passes += result.effect_passes;
        stats.instances += result.instances;
        stats.shaped_nodes += result.shaped_nodes;
        stats.glyph_uploads += result.glyph_uploads;
        stats.image_uploads += result.image_uploads;
        stats.images_dropped += result.images_dropped;
        stats.canvas_rasterizations += result.canvas_rasterizations;
        stats.svg_rasterizations += result.svg_rasterizations;
        stats.geometry_rebuilds += result.geometry_rebuilds;
        stats.vertex_buffer_allocations += result.vertex_buffer_allocations;
        stats.layer_repaints += 1;
        stats.damaged_pixels += result.damaged_pixels;
        // An image left out of it (`ensure_image`): kept as drawn, but with a revision no scene has, so the next
        // frame paints the layer again and tries the image again.
        let revision = if result.images_dropped > 0 { u64::MAX } else { revision };
        self.layers.insert(
            id,
            LayerCache {
                texture,
                bind,
                bounds,
                revision,
                root_origin: (root.x, root.y),
                bytes,
                uv,
                step,
                transformed,
                used: frame,
                parked: false,
            },
        );
        Ok(())
    }
    fn select_viewport(&mut self, width: f32, height: f32) {
        let key = (width.to_bits(), height.to_bits(), self.scale.to_bits());
        if !self.viewports.contains_key(&key) {
            // Layer sizes come and go; keep the map small.
            if self.viewports.len() >= 32 {
                self.viewports.clear();
            }
            let buffer = upload::init_buffer(
                &self.device,
                self.unified,
                "viewport",
                // Logical size, and device pixels per logical pixel.
                bytemuck::cast_slice(&[width, height, self.scale, 0.]),
                wgpu::BufferUsages::UNIFORM,
            );
            let bind = self.viewport_group(&buffer, self.no_regions.as_entire_binding());
            self.viewports.insert(key, (buffer, bind));
        }
        self.viewport_bind = self.viewports.get(&key).map(|(_, bind)| bind.clone());
        #[cfg(target_os = "macos")]
        {
            self.viewport_values = [width, height, self.scale, 0.];
        }
    }
    /// The pipeline drawing `shading` if a shader fill's or the image
    /// effects', once compiled.
    fn fill_pipeline(&self, shading: Shading) -> Option<&wgpu::RenderPipeline> {
        match shading {
            Shading::Fill(id) => self.fill_pipelines.get(&id)?.as_ref(),
            Shading::Filter(id) => self.filter_pipelines.get(&id)?.as_ref(),
            Shading::Blend => self.blend_pipelines.get(&BLEND_PLAIN)?.as_ref(),
            Shading::FilterBlend(id) => self.blend_pipelines.get(&id)?.as_ref(),
            Shading::ImageEffect => self.image_effect_pipeline.get(),
            _ => None,
        }
    }
    /// Compile the image effects' pipeline if not yet.
    fn prepare_image_effects(&self) {
        self.image_effect_pipeline.get_or_init(|| {
            let module = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("image effects"),
                    source: wgpu::ShaderSource::Wgsl(image_effect_source().into()),
                });
            fill_pipeline(
                &self.device,
                &module,
                &self.context.inner.quad_layout,
                "zgx_image_effect",
            )
        });
    }
    /// Compile `shader`'s pipeline if new; whether it can draw.
    fn prepare_fill(&mut self, shader: &Arc<zgx::decoration::FillShader>) -> bool {
        if let Some(compiled) = self.fill_pipelines.get(&shader.id()) {
            return compiled.is_some();
        }
        // On macOS, direct Metal frames (`render_direct`) compile fills via
        // `MetalFrame` (using shipped `.metallib` binaries when available) and
        // never touch wgpu's `fill_pipelines`. Avoid eagerly compiling a wgpu
        // `RenderPipeline` here, because wgpu pins the full naga IR module for
        // the pipeline's lifetime; compile lazily only if a frame falls back
        // to the wgpu path below.
        #[cfg(target_os = "macos")]
        if self.layer_present.is_some()
            && self
                .metal_frame
                .get_or_init(|| metal_frame::MetalFrame::new(&self.device, &self.queue).ok())
                .as_ref()
                .is_some_and(|frame| frame.fills(shader))
        {
            self.fill_shaders.insert(shader.id(), shader.clone());
            return true;
        }
        self.compile_wgpu_fill(shader)
    }
    /// Compile `shader`'s wgpu pipeline (used on non-macOS and on macOS wgpu
    /// fallback frames).
    fn compile_wgpu_fill(&mut self, shader: &Arc<zgx::decoration::FillShader>) -> bool {
        if let Some(compiled) = self.fill_pipelines.get(&shader.id()) {
            return compiled.is_some();
        }
        // Compiled ahead (`compile_made_fills`), or by another window or an
        // earlier shader with the same source; else now.
        let fills = &self.context.inner.fills;
        let pipeline = fills.get(shader.source()).unwrap_or_else(|| {
            let pipeline = compile_fill(&self.device, &self.context.inner.quad_layout, shader.source());
            fills.insert(shader.source().into(), pipeline.clone());
            pipeline
        });
        self.fill_shaders.insert(shader.id(), shader.clone());
        self.fill_pipelines.insert(shader.id(), pipeline);
        self.fill_pipelines[&shader.id()].is_some()
    }
    /// Compile layer shader `shader`'s pipeline if new; whether it can draw.
    fn prepare_filter(&mut self, shader: &zgx::decoration::FillShader) -> bool {
        if let Some(compiled) = self.filter_pipelines.get(&shader.id()) {
            return compiled.is_some();
        }
        // Compiled ahead or by another window, as `prepare_fill`'s; else now.
        let layers = &self.context.inner.layer_fills;
        let pipeline = layers.get(shader.source()).unwrap_or_else(|| {
            let pipeline = compile_layer_fill(&self.device, &self.context.inner.quad_layout, shader.source());
            layers.insert(shader.source().into(), pipeline.clone());
            pipeline
        });
        self.filter_pipelines.insert(shader.id(), pipeline);
        self.filter_pipelines[&shader.id()].is_some()
    }
    /// The blended layers' group 2 (the backdrop) and pipeline layout.
    fn blend_layouts(&self) -> &(wgpu::BindGroupLayout, wgpu::PipelineLayout) {
        self.blend_layouts.get_or_init(|| {
            let backdrop = self
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("blend backdrop"),
                    entries: &[wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    }],
                });
            let layout = self
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("blended layers"),
                    bind_group_layouts: &[
                        Some(&self.context.inner.texture_layout),
                        Some(&self.context.inner.viewport_layout),
                        Some(&backdrop),
                    ],
                    immediate_size: 0,
                });
            (backdrop, layout)
        })
    }
    /// Compile the blended layers' pipeline, plain or through layer shader
    /// `shader`, if new; whether it can draw.
    fn prepare_blend(&mut self, shader: Option<&zgx::decoration::FillShader>) -> bool {
        let key = shader.map_or(BLEND_PLAIN, |shader| shader.id());
        if let Some(compiled) = self.blend_pipelines.get(&key) {
            return compiled.is_some();
        }
        // Compiled by another window; else now.
        let user = shader.map_or("", |shader| shader.source());
        if let Some(pipeline) = self.context.inner.blends.get(user) {
            self.blend_pipelines.insert(key, pipeline);
            return self.blend_pipelines[&key].is_some();
        }
        let (source, entry) = match shader {
            Some(shader) => (filter_source(shader.source()), "zgx_filter_blended"),
            None => (blend_source(), "zgx_blended"),
        };
        let pipeline = fill_validates(&source).then(|| {
            let module = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("blended layer"),
                    source: wgpu::ShaderSource::Wgsl(source.into()),
                });
            let (_, layout) = self.blend_layouts();
            blend_pipeline(&self.device, &module, layout, entry)
        });
        self.context.inner.blends.insert(user.into(), pipeline.clone());
        self.blend_pipelines.insert(key, pipeline);
        self.blend_pipelines[&key].is_some()
    }
    /// The backdrop for the current target (`target`'s size): made once
    /// per size, its bind group with it.
    fn backdrop(&mut self) -> &(wgpu::Texture, wgpu::BindGroup) {
        let size = (self.target.width(), self.target.height());
        if !self.backdrops.contains_key(&size) {
            let texture = texture(&self.device, size.0, size.1, 1, "blend backdrop");
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("blend backdrop"),
                layout: &self.blend_layouts().0,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(
                        &texture.create_view(&Default::default()),
                    ),
                }],
            });
            self.backdrops.insert(size, (texture, bind));
        }
        &self.backdrops[&size]
    }
    /// Group 1 of the quad pipelines: the viewport `uniform` and `regions`.
    fn viewport_group(
        &self,
        uniform: &wgpu::Buffer,
        regions: wgpu::BindingResource<'_>,
    ) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewport"),
            layout: &self.context.inner.viewport_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: regions,
                },
            ],
        })
    }
    fn texture_bind(&self, view: &wgpu::TextureView, label: &str) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.context.inner.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.context.inner.linear_sampler),
                },
            ],
        })
    }
    /// Frames in a row, this one included, whose changes a kept window
    /// would have patched and drawn from: leaves alone repainting (no
    /// composite change, nothing mounted or removed), over `KEPT_SHARE` of
    /// the window, with no flush unread between them.
    fn would_patch(&mut self, scene: &Scene, regions: &[Rect], viewport: Rect) -> u8 {
        let last = &mut self.patchable;
        if last.skip > 0 {
            last.skip -= 1;
            last.run = 0;
            return 0;
        }
        let (covered, repaints) = scene.repaints();
        let area = |r: &Rect| r.width * r.height;
        // (Flushes unread since, while skipping: read again from the next.)
        let read = *covered.start() == last.flushes + 1;
        // (Repainted subtrees and nodes mounted or removed are spliced;
        // since a splice walked too much, only leaves alone, patched in
        // place.)
        let patches = read
            && !repaints.is_empty()
            && regions.iter().map(area).sum::<f32>() >= KEPT_SHARE * area(&viewport)
            && (!last.refused
                || last.revision == scene.content_revision()
                    && repaints.iter().all(|&(id, flags)| {
                        flags & zgx::scene::repaint::COMPOSITE == 0
                            && scene.contains(id)
                            && scene.children(id).is_empty()
                    }));
        (last.run, last.skip, last.backoff) = match (read, patches) {
            (_, true) => (last.run.saturating_add(1), 0, 0),
            (false, false) => (0, 0, last.backoff),
            (true, false) => (0, last.backoff, (last.backoff * 2).clamp(1, 32)),
        };
        (last.flushes, last.revision) = (*covered.end(), scene.content_revision());
        last.run
    }
    /// Whether the glyph atlas is filling up: the next frame drawn as usual
    /// recycles it.
    #[inline(always)]
    fn atlas_filling(&self) -> bool {
        self.cursor.1 + self.cursor.2 > self.atlas_size * 3 / 4 || self.entries.len() >= 8192
    }
    /// Draw `items`, the window's whole paint as the walk found them with
    /// what they `inherited`, and keep it to patch: their quads and draws
    /// made with where each item's lie (`render_flat::<PATCH>`), then drawn
    /// as made.
    fn render_keeping(
        &mut self,
        scene: &Scene,
        items: Vec<zgx::scene::PaintItem<'_>>,
        inherited: Vec<zgx::scene::Inherited>,
        damage: &[Rect],
        merged: Option<Vec<Rect>>,
        viewport: Rect,
    ) -> Result<GpuStats, GpuError> {
        let ids: Vec<NodeId> = items.iter().map(|item| item.id).collect();
        let boxed: Vec<Option<KeptBox>> = items
            .iter()
            .map(|item| match item.kind {
                // (Only boxes keep one: no other item is weighed.)
                NodeKind::Quad(_) | NodeKind::Panel { .. } => KeptBox::of(item, plain_box(item)),
                _ => None,
            })
            .collect();
        self.patch_clips.clear();
        let made =
            self.render_flat::<PATCH>(scene, items, &[viewport], Some(vec![viewport]), true)?;
        let ranges = std::mem::take(&mut self.item_ranges);
        // Not shader fills or polylines, whose uniforms and points change
        // without the scene marking their nodes.
        self.draw_made = true;
        if ranges.len() != ids.len()
            || inherited.len() != ids.len()
            || !self.frame_points.is_empty()
            || self.frame_draws.iter().any(|draw| {
                matches!(
                    draw.shading,
                    Shading::Fill(_)
                        | Shading::Filter(_)
                        | Shading::Blend
                        | Shading::FilterBlend(_)
                        | Shading::Polyline
                )
            })
        {
            self.item_ranges = ranges;
            let mut drawn = self.render_flat::<FRAME>(scene, Vec::new(), damage, merged, false)?;
            drawn.add_made(&made);
            return Ok(drawn);
        }
        let len = self.frame_quads.len();
        let draws = self.frame_draws.clone();
        let clips = self.patch_clips.clone();
        let mut drawn = self.render_flat::<FRAME>(scene, Vec::new(), damage, merged, false)?;
        drawn.add_made(&made);
        let mut quads = std::mem::take(&mut self.frame_quads);
        // (Any copies a layer frame catches up with come after.)
        quads.truncate(len);
        let items: Vec<KeptItem> = ids
            .into_iter()
            .zip(inherited)
            .zip(&ranges)
            .zip(boxed)
            .map(
                |(((id, inherited), &(start, len, room, first, end)), boxed)| KeptItem {
                    id,
                    inherited,
                    start,
                    len,
                    room,
                    draws: first..end,
                    boxed,
                    end: 0,
                },
            )
            .collect();
        let mut items = items;
        subtree_ends(scene, &mut items, 0);
        let mut by_node = FxHashMap::default();
        for (index, item) in items.iter().enumerate().rev() {
            by_node.insert(item.id, index as u32);
        }
        self.item_ranges = ranges;
        self.kept = Some(Box::new(Kept {
            quads,
            draws,
            clips,
            items,
            by_node,
            flushes: *scene.repaints().0.end(),
            revision: scene.content_revision(),
            fade_revision: scene.fade_revision(),
            plane: self.plane.clone(),
            identity: scene.identity(),
            atlas_epoch: self.atlas_epoch,
            viewport,
            scale: self.scale,
            background: self.background,
            patched: false,
            upload: upload::KeptQuads::new(),
            ordered: len as u32,
        }));
        Ok(drawn)
    }
    /// Draw the window as it was kept, where the scene repainted only
    /// leaves since: each one's instances made again (`render_flat::<PATCH>`,
    /// as a frame makes them) into its place, every other item's as they
    /// were. Only the repainted items are visited (the scene names them),
    /// not the window's. `None` when it can't: then the frame is drawn as
    /// usual.
    // Out of line: once a frame, and its loops over the repainted items then
    // compile alone, whatever `render_once` around it holds.
    #[inline(never)]
    fn render_kept(
        &mut self,
        scene: &Scene,
        damage: &[Rect],
        regions: &[Rect],
        viewport: Rect,
    ) -> Result<Option<GpuStats>, GpuError> {
        let Some(mut kept) = self.kept.take() else {
            return Ok(None);
        };
        let (covered, repaints) = scene.repaints();
        // Kept while the scene and target are those it was drawn for, and
        // the atlas keeps its glyphs where they were.
        // (Nodes mounted or removed lie in subtrees spliced below.)
        if *covered.start() != kept.flushes + 1
            || kept.identity != scene.identity()
            || kept.atlas_epoch != self.atlas_epoch
            || kept.viewport != viewport
            || kept.scale != self.scale
            || kept.background != self.background
            || self.fresh
            || kept.plane != self.plane
            || self.in_layer
            || !self.effect_jobs.is_empty()
            || kept.fade_revision != scene.fade_revision()
            || self.atlas_filling()
        {
            return Ok(self.recycle_kept(*kept));
        }
        // Keep images referenced by the kept frame stamped for this frame so
        // LRU eviction during subtree splices cannot evict them.
        for draw in &kept.draws {
            if let Some(id) = draw.image {
                self.image_used.insert(id, self.image_frame);
            }
        }
        // (What this frame's patches write counts as one version of it.)
        kept.upload.patch();
        // The repainted items, worked out alone from what they inherited,
        // with their places: only leaves, painting as many items as before
        // (a box painting over what it holds has a border pass after it).
        let mut items = Vec::new();
        let mut places = Vec::new();
        // Plain boxes, made into their places as they are found
        // (`patch_box`), as `render_flat` makes them: whether all fit.
        let (mut boxes, mut boxes_fit) = (0, true);
        let (mut box_quads, mut box_draws) = (
            std::mem::take(&mut self.box_quads),
            std::mem::take(&mut self.box_draws),
        );
        // Subtrees repainted (a container, a composite change, a changed
        // list of children, a node not worked out alone): each walked again
        // whole from what its root inherited and spliced over the items it
        // had (`splice`). Kept items of removed nodes and mounted nodes not
        // kept must lie in one.
        let mut splices: Vec<(usize, usize, NodeId)> = Vec::new();
        let (mut leaving, mut entering) = (Vec::new(), Vec::new());
        for &(id, flags) in repaints {
            let first = kept.by_node.get(&id).map(|&first| first as usize);
            if !scene.contains(id) {
                leaving.extend(first);
                continue;
            }
            let Some(first) = first else {
                entering.push(id);
                continue;
            };
            if flags & (zgx::scene::repaint::COMPOSITE | zgx::scene::repaint::CHILDREN) != 0
                || !scene.children(id).is_empty()
                || changes_unmarked(scene.kind(id))
            {
                splices.push((first, kept.items[first].end as usize, id));
                continue;
            }
            // A kept box layout alone moved or resized (`BOX_ONLY`): the same
            // paint and compositing at its new box, without working its item
            // out.
            if self.plane_offset().is_none()
                && flags & zgx::scene::repaint::BOX_ONLY != 0
                && let Some(boxed) = kept.items[first].boxed
                && kept.items.get(first + 1).is_none_or(|next| next.id != id)
            {
                let (bounds, kind) = scene.box_in(id, &kept.items[first].inherited);
                if plain_quad(kind) {
                    boxes += 1;
                    if self.patch_box_moved(&mut kept, first, bounds, boxed.clip, viewport) {
                        continue;
                    }
                    let parts = PlainBox {
                        kind,
                        bounds,
                        clip: boxed.clip,
                        opacity: boxed.opacity,
                        edge_fade: boxed.edge_fade,
                    };
                    boxes_fit = boxes_fit
                        && self.patch_box(
                            &mut kept,
                            first,
                            parts,
                            viewport,
                            &mut box_quads,
                            &mut box_draws,
                        );
                    continue;
                }
            }
            let over = matches!(scene.kind(id),
                NodeKind::Quad(quad) | NodeKind::Panel { quad, .. } if quad.paints_over());
            let count = 1 + usize::from(over);
            if kept.items[first..]
                .iter()
                .take_while(|item| item.id == id)
                .count()
                != count
            {
                splices.push((first, kept.items[first].end as usize, id));
                continue;
            }
            for place in first..first + count {
                let Some(mut item) = scene.item_in(id, &kept.items[place].inherited) else {
                    splices.push((first, kept.items[first].end as usize, id));
                    break;
                };
                if let Some((x, y)) = self.plane_offset() {
                    zgx::scene::translate_items(std::slice::from_mut(&mut item), -x, -y);
                }
                let plain = plain_box(&item);
                kept.items[place].boxed = KeptBox::of(&item, plain);
                if plain {
                    boxes += 1;
                    boxes_fit = boxes_fit
                        && self.patch_box(
                            &mut kept,
                            place,
                            PlainBox::of(&item),
                            viewport,
                            &mut box_quads,
                            &mut box_draws,
                        );
                } else {
                    items.push(item);
                    places.push(place);
                }
            }
        }
        // Outermost first, nested ones dropped.
        splices.sort_unstable_by_key(|&(first, _, _)| first);
        splices.dedup_by(|inner, outer| inner.0 < outer.1);
        let spliced = |place: usize| {
            let at = splices.partition_point(|&(first, _, _)| first <= place);
            at > 0 && place < splices[at - 1].1
        };
        // Drawn from the kept frame only with damage over `KEPT_SHARE` of
        // the window: kept up to date otherwise only where that is cheap
        // (leaves alone).
        let area = |r: &Rect| r.width * r.height;
        let from_kept = regions.iter().map(area).sum::<f32>() >= KEPT_SHARE * area(&viewport);
        // Walked again, a subtree costs about what drawing it as usual does,
        // and drawing from the kept frame about what drawing half the window
        // does: spliced only while the subtrees are a small part of the
        // window and the damage most of it.
        let walked: usize = splices.iter().map(|&(first, end, _)| end - first).sum();
        let splices_pay = walked as f32 <= SPLICE_SHARE * kept.items.len() as f32
            && regions.iter().map(area).sum::<f32>() >= SPLICE_DAMAGE * area(&viewport);
        // (Such frames count as frames that wouldn't patch: keeping again
        // backs off, `would_patch`.)
        if !splices.is_empty() && !splices_pay {
            self.patchable.refused = true;
        }
        // A filtered-out parent breaks the contiguous subtree ranges.
        // Overlay records also need the plane translation on every item.
        if (!splices.is_empty()
            && (!from_kept || !splices_pay || self.divided() || self.plane_offset().is_some()))
            || !leaving.iter().all(|&place| spliced(place))
            || !entering.iter().all(|&id| {
                splices
                    .iter()
                    .any(|&(_, _, root)| scene.is_within(id, root))
            })
        {
            (self.box_quads, self.box_draws) = (box_quads, box_draws);
            return Ok(self.recycle_kept(*kept));
        }
        if !splices.is_empty() {
            let mut keeps = places.iter().map(|&place| !spliced(place));
            items.retain(|_| keeps.next().unwrap());
            places.retain(|&place| !spliced(place));
        }
        // (Plain boxes alone, as a bound colour's: nothing for it to make.)
        let mut stats = GpuStats::default();
        if !items.is_empty() {
            self.patch_clips = std::mem::take(&mut kept.clips);
            stats =
                self.render_flat::<PATCH>(scene, items, &[viewport], Some(vec![viewport]), false)?;
            kept.clips = std::mem::take(&mut self.patch_clips);
        } else {
            // (As a patch of no items leaves them.)
            self.item_ranges.clear();
            self.frame_points.clear();
        }
        let ranges = std::mem::take(&mut self.item_ranges);
        // Into their places, unless one grew past its room, drew more draws
        // or polylines (whose points a kept frame doesn't hold).
        // A text outgrowing its room moves to the kept frame's end: its
        // draws keep their places among the others, so it paints where it
        // did; its quads alone lie elsewhere. (A text's quads, textured,
        // never hide a region whole: `occluded_from` skips none for it.)
        let moves = |item: &KeptItem, len: u32| {
            len > item.room && matches!(scene.kind(item.id), NodeKind::Text { .. })
        };
        let fits = self.frame_points.is_empty()
            && ranges.len() == places.len()
            && ranges
                .iter()
                .zip(&places)
                .all(|(&(_, len, _, first, end), &place)| {
                    let item = &kept.items[place];
                    (len <= item.room || moves(item, len))
                        && end - first == item.draws.end - item.draws.start
                });
        if fits {
            for (&(start, len, _, first, end), &place) in ranges.iter().zip(&places) {
                let item = &mut kept.items[place];
                if matches!(scene.kind(item.id), NodeKind::Text { .. }) {
                    if self.changed_texts.len() >= SHAPED_LIKE {
                        self.changed_texts.clear();
                    }
                    self.changed_texts.insert(item.id);
                }
                if len > item.room {
                    // Emptied where it was; at the end, with room again.
                    let old = item.start as usize..(item.start + item.len) as usize;
                    kept.upload.wrote(item.start, item.start + item.len);
                    kept.quads[old].fill(bytemuck::Zeroable::zeroed());
                    let room = len + text_room(len);
                    (item.start, item.len, item.room) = (kept.quads.len() as u32, 0, room);
                    kept.quads.resize(
                        kept.quads.len() + room as usize,
                        bytemuck::Zeroable::zeroed(),
                    );
                }
                kept.upload
                    .wrote(item.start, item.start + len.max(item.len));
                let (at, made) = (item.start as usize, len as usize);
                kept.quads[at..at + made]
                    .copy_from_slice(&self.frame_quads[start as usize..(start + len) as usize]);
                // What a longer value left past this one's, emptied.
                if made < item.len as usize {
                    kept.quads[at + made..at + item.len as usize]
                        .fill(bytemuck::Zeroable::zeroed());
                }
                item.len = len;
                for (to, draw) in
                    (item.draws.start..).zip(&self.frame_draws[first as usize..end as usize])
                {
                    kept.draws[to as usize] = Draw {
                        start: draw.start - start + item.start,
                        end: draw.end - start + item.start,
                        ..draw.clone()
                    };
                }
            }
            stats.patched_items = places.len();
        }
        self.item_ranges = ranges;
        (self.box_quads, self.box_draws) = (box_quads, box_draws);
        let fits = fits && boxes_fit;
        if fits {
            stats.patched_items += boxes;
        }
        if !fits {
            // Drawn as usual, reporting what was made.
            stats.patched_items = 0;
            self.patch_stats = stats;
            return Ok(self.recycle_kept(*kept));
        }
        // (A subtree's quads lie together only until a text moves: kept
        // again, laid out in order.)
        if !splices.is_empty() && kept.quads.len() as u32 != kept.ordered {
            stats.patched_items = 0;
            self.patch_stats = stats;
            return Ok(self.recycle_kept(*kept));
        }
        if !splices.is_empty() {
            match self.splice(scene, &mut kept, &splices, viewport)? {
                Some(made) => {
                    kept.ordered = kept.quads.len() as u32;
                    stats.add_made(&made);
                    stats.patched_items += made.patched_items;
                }
                None => {
                    stats.patched_items = 0;
                    self.patch_stats = stats;
                    return Ok(self.recycle_kept(*kept));
                }
            }
        }
        kept.revision = scene.content_revision();
        kept.flushes = *covered.end();
        // Drawn from it when the damage covers enough of the window that
        // making each damaged item again costs more than sending all of
        // them as they are; otherwise drawn as usual, and kept up to date.
        let area = |r: &Rect| r.width * r.height;
        if regions.iter().map(area).sum::<f32>() < KEPT_SHARE * area(&viewport) {
            self.kept = Some(kept);
            stats.patched_items = 0;
            self.patch_stats = stats;
            return Ok(None);
        }
        let len = kept.quads.len();
        std::mem::swap(&mut self.frame_quads, &mut kept.quads);
        // Its draws lent too, unless a frame may be deferred to its present
        // (`Deferred`), which takes them.
        let (lent, draws) = (self.single_pass_format.is_none(), kept.draws.len());
        match lent {
            true => std::mem::swap(&mut self.frame_draws, &mut kept.draws),
            false => self.frame_draws.clone_from(&kept.draws),
        }
        self.patch_clips.clone_from(&kept.clips);
        self.frame_points.clear();
        self.draw_made = true;
        // Its quads lead the frame's: a vertex buffer still holding them
        // takes only what was written since.
        kept.upload.drawn(len * size_of::<Quad>());
        self.kept_ordered = kept.ordered;
        self.kept_upload = Some((std::mem::take(&mut kept.upload), len * size_of::<Quad>()));
        let drawn =
            self.render_flat::<FRAME>(scene, Vec::new(), damage, Some(regions.to_vec()), false);
        kept.upload = self
            .kept_upload
            .take()
            .map(|(upload, _)| upload)
            .unwrap_or_default();
        std::mem::swap(&mut self.frame_quads, &mut kept.quads);
        kept.quads.truncate(len);
        if lent {
            std::mem::swap(&mut self.frame_draws, &mut kept.draws);
            kept.draws.truncate(draws);
        }
        let mut drawn = drawn?;
        drawn.patched_items = stats.patched_items;
        drawn.add_made(&stats);
        self.kept = Some(kept);
        Ok(Some(drawn))
    }
    /// A kept frame given up: its quads' room goes back to the frame's,
    /// which keeping had taken (the next frame would grow it again from
    /// nothing). `None`, for `render_kept` to return.
    /// Whether `text`'s node is one a kept frame patched (`changed_texts`).
    fn changes(&self, text: Option<NodeId>) -> bool {
        text.is_some_and(|id| self.changed_texts.contains(&id))
    }
    fn recycle_kept(&mut self, kept: Kept) -> Option<GpuStats> {
        let mut quads = kept.quads;
        if quads.capacity() > self.frame_quads.capacity() {
            quads.clear();
            self.frame_quads = quads;
        }
        None
    }
    /// Move kept plain box `place`, drawn as one quad, to `bounds` (layout
    /// alone moved or resized it, `BOX_ONLY`): its quad's colours, corners
    /// and border are what the same style and compositing made, so only
    /// its box and what follows from it are made again (its shading, its
    /// cull against `clip`, its draw), as `patch_box` makes them. False,
    /// with nothing changed, unless it is drawn as one quad before and
    /// after: then `patch_box` makes it.
    fn patch_box_moved(
        &self,
        kept: &mut Kept,
        place: usize,
        bounds: Rect,
        clip: Option<Rect>,
        viewport: Rect,
    ) -> bool {
        let kept_item = &kept.items[place];
        if kept_item.len != 1 || kept_item.draws.end - kept_item.draws.start != 1 {
            return false;
        }
        let at = kept_item.start as usize;
        let mut quad = kept.quads[at];
        // (Made whole and untransformed: its box is its rectangle and fade.)
        if quad.rect != quad.fade || quad.options[2] >= 0.5 {
            return false;
        }
        let fade = [bounds.x, bounds.y, bounds.width, bounds.height];
        (quad.rect, quad.fade) = (fade, fade);
        // (A flat colour's quad isn't split; a box's is, past a size.)
        if quad.shape[3] > 0.5 && !panel_whole(&quad, self.split_shading) {
            return false;
        }
        let Some(clip) = clip
            .unwrap_or(viewport)
            .intersection(viewport)
            .filter(|clip| viewport.intersects(*clip) && viewport.intersects(bounds))
        else {
            return false;
        };
        let rect = quad_rect(&quad);
        let limit = snap_out(clip, self.scale);
        if rect_outside(rect, limit) {
            return false;
        }
        kept.quads[at] = quad;
        kept.upload.wrote(at as u32, at as u32 + 1);
        let draw = &mut kept.draws[kept_item.draws.start as usize];
        draw.shading = match self.split_shading {
            true => shading(&quad, self.scale),
            false => Shading::Full,
        };
        draw.clip = match rect_inside(rect, limit) {
            true => viewport,
            false => clip,
        };
        draw.bounds = rect;
        true
    }
    /// Make plain box `item`'s quads and draws (`plain_box`), as
    /// `render_flat::<PATCH>` makes them, into its place in `kept`: false
    /// if they don't fit there (more quads than its room, other draws).
    fn patch_box(
        &self,
        kept: &mut Kept,
        place: usize,
        boxed: PlainBox<'_>,
        viewport: Rect,
        quads: &mut Vec<Quad>,
        draws: &mut Vec<Draw>,
    ) -> bool {
        quads.clear();
        draws.clear();
        let PlainBox {
            kind,
            bounds,
            clip,
            opacity,
            edge_fade,
        } = boxed;
        let clip = clip.unwrap_or(viewport).intersection(viewport);
        if let Some(clip) = clip.filter(|_| opacity > 0.) {
            let painted = match kind {
                NodeKind::Quad(style) | NodeKind::Panel { quad: style, .. } => {
                    style.paint_bounds(bounds)
                }
                _ => bounds,
            };
            if viewport.intersects(clip) && viewport.intersects(painted) {
                let fade = [bounds.x, bounds.y, bounds.width, bounds.height];
                match kind {
                    NodeKind::Rect(color) => quads.push(rect_quad(
                        *color,
                        fade,
                        zgx::scene::Effects {
                            opacity,
                            edge_fade,
                            ..Default::default()
                        },
                    )),
                    NodeKind::Quad(style) | NodeKind::Panel { quad: style, .. } => push_panel(
                        quads,
                        plain_panel_quad(style, fade, opacity, edge_fade, false),
                        self.scale,
                        self.split_shading,
                    ),
                    _ => unreachable!("a plain box"),
                }
                // One quad, not culled whole (the usual box): its draw as
                // `cull_on_cpu` and `push_draw` make it, written into place.
                if let [quad] = quads[..]
                    && quad.options[2] < 0.5
                    && let rect = quad_rect(&quad)
                    && let limit = snap_out(clip, self.scale)
                    && !rect_outside(rect, limit)
                {
                    let kept_item = &mut kept.items[place];
                    if kept_item.room == 0 || kept_item.draws.end - kept_item.draws.start != 1 {
                        return false;
                    }
                    kept.upload
                        .wrote(kept_item.start, kept_item.start + kept_item.len.max(1));
                    let at = kept_item.start as usize;
                    kept.quads[at] = quad;
                    // What a longer value left past this one's, emptied.
                    if kept_item.len > 1 {
                        kept.quads[at + 1..at + kept_item.len as usize]
                            .fill(bytemuck::Zeroable::zeroed());
                    }
                    kept_item.len = 1;
                    kept.draws[kept_item.draws.start as usize] = Draw {
                        shading: match self.split_shading {
                            true => shading(&quad, self.scale),
                            false => Shading::Full,
                        },
                        layer: None,
                        blur: None,
                        start: at as u32,
                        end: at as u32 + 1,
                        clip: match rect_inside(rect, limit) {
                            true => viewport,
                            false => clip,
                        },
                        bounds: rect,
                        image: None,
                    };
                    return true;
                }
                let (draw_clip, culled) = cull_on_cpu(quads, 0, clip, viewport, self.scale);
                if !quads.is_empty() {
                    let draw = Draw {
                        shading: Shading::Full,
                        layer: None,
                        blur: None,
                        start: 0,
                        end: quads.len() as u32,
                        clip: draw_clip,
                        bounds: culled.unwrap_or_else(|| quad_bounds(quads)),
                        image: None,
                    };
                    push_draw(
                        draws,
                        quads,
                        draw,
                        self.split_shading,
                        false,
                        self.scale,
                        None,
                    );
                }
            }
        }
        let kept_item = &mut kept.items[place];
        let len = quads.len() as u32;
        if len > kept_item.room || draws.len() as u32 != kept_item.draws.end - kept_item.draws.start
        {
            return false;
        }
        kept.upload
            .wrote(kept_item.start, kept_item.start + len.max(kept_item.len));
        let at = kept_item.start as usize;
        kept.quads[at..at + quads.len()].copy_from_slice(quads);
        // What a longer value left past this one's, emptied.
        if len < kept_item.len {
            kept.quads[at + quads.len()..at + kept_item.len as usize]
                .fill(bytemuck::Zeroable::zeroed());
        }
        kept_item.len = len;
        for (to, draw) in (kept_item.draws.start..).zip(draws.drain(..)) {
            kept.draws[to as usize] = Draw {
                start: draw.start + kept_item.start,
                end: draw.end + kept_item.start,
                ..draw
            };
        }
        true
    }
    /// Walk each of `splices`' subtrees again (`first` and `end` of its
    /// items in `kept`, and its root) from what its root inherited, make
    /// their items (`render_flat::<PATCH>`, recording as a kept frame does)
    /// and put them over the old ones, moving what follows. `None` when
    /// they can't be kept (a layer, an effect, a shader fill or polyline):
    /// then the frame is drawn as usual.
    fn splice(
        &mut self,
        scene: &Scene,
        kept: &mut Kept,
        splices: &[(usize, usize, NodeId)],
        viewport: Rect,
    ) -> Result<Option<GpuStats>, GpuError> {
        let mut walked = Vec::new();
        let mut inherited = Vec::new();
        let mut counts = Vec::with_capacity(splices.len());
        let mut out = Vec::new();
        for &(first, _, root) in splices {
            let items = scene.layer_items_from(root, &kept.items[first].inherited, &mut out);
            if out.len() != items.len()
                || items
                    .iter()
                    .any(|item| item.isolated || changes_unmarked(item.kind))
            {
                return Ok(None);
            }
            counts.push(items.len());
            walked.extend(items);
            inherited.append(&mut out);
        }
        let ids: Vec<NodeId> = walked.iter().map(|item| item.id).collect();
        self.patch_clips = std::mem::take(&mut kept.clips);
        let made =
            self.render_flat::<PATCH>(scene, walked, &[viewport], Some(vec![viewport]), true)?;
        kept.clips = std::mem::take(&mut self.patch_clips);
        let ranges = std::mem::take(&mut self.item_ranges);
        let keeps = ranges.len() == ids.len()
            && self.frame_points.is_empty()
            && !self.frame_draws.iter().any(|draw| {
                matches!(
                    draw.shading,
                    Shading::Fill(_)
                        | Shading::Filter(_)
                        | Shading::Blend
                        | Shading::FilterBlend(_)
                        | Shading::Polyline
                )
            });
        if !keeps {
            self.item_ranges = ranges;
            return Ok(None);
        }
        // Each splice's items, numbered where they were made.
        let mut ids = ids.into_iter();
        let mut inherited = inherited.into_iter();
        let mut made_items: Vec<Vec<KeptItem>> = Vec::with_capacity(splices.len());
        let mut at = 0;
        for &count in &counts {
            let new: Vec<KeptItem> = ranges[at..at + count]
                .iter()
                .map(|&(start, len, room, first, end)| KeptItem {
                    id: ids.next().expect("an item"),
                    inherited: inherited.next().expect("an item"),
                    start,
                    len,
                    room,
                    draws: first..end,
                    boxed: None,
                    end: 0,
                })
                .collect();
            made_items.push(new);
            at += count;
        }
        // The nodes whose items were spliced over, and whether any splice
        // changed how many items there are: if none did, only the spliced
        // items are found again by node (`by_node`).
        let mut replaced = Vec::new();
        let mut renumbered = false;
        let mut shifted_from = u32::MAX;
        // Last first: what a splice moves lies after it, spliced already.
        for (&(first, end, _), mut new) in splices.iter().zip(made_items).rev() {
            let old = &kept.items[first..end];
            replaced.extend(old.iter().map(|item| item.id));
            let quads_from = old[0].start;
            let quads_to = old.last().map_or(quads_from, |item| item.start + item.room);
            let draws_from = old[0].draws.start;
            let draws_to = old.last().map_or(draws_from, |item| item.draws.end);
            // The new items' quads and draws, where they were made.
            let (made_from, made_to) = match (new.first(), new.last()) {
                (Some(a), Some(b)) => (a.start, b.start + b.room),
                _ => (0, 0),
            };
            let (made_draws_from, made_draws_to) = match (new.first(), new.last()) {
                (Some(a), Some(b)) => (a.draws.start, b.draws.end),
                _ => (0, 0),
            };
            kept.quads.splice(
                quads_from as usize..quads_to as usize,
                self.frame_quads[made_from as usize..made_to as usize]
                    .iter()
                    .copied(),
            );
            let moved = |at: u32| at - made_from + quads_from;
            kept.draws.splice(
                draws_from as usize..draws_to as usize,
                self.frame_draws[made_draws_from as usize..made_draws_to as usize]
                    .iter()
                    .map(|draw| Draw {
                        start: moved(draw.start),
                        end: moved(draw.end),
                        ..draw.clone()
                    }),
            );
            let quad_shift = (made_to - made_from) as i64 - (quads_to - quads_from) as i64;
            // Written over: its own quads, or from them on when what
            // follows moves.
            match quad_shift {
                0 => kept.upload.wrote(quads_from, quads_to),
                _ => shifted_from = shifted_from.min(quads_from),
            }
            let draw_shift =
                (made_draws_to - made_draws_from) as i64 - (draws_to - draws_from) as i64;
            let item_shift = new.len() as i64 - (end - first) as i64;
            let shift = |value: &mut u32, by: i64| *value = (*value as i64 + by) as u32;
            for item in &mut new {
                item.start = moved(item.start);
                item.draws = item.draws.start - made_draws_from + draws_from
                    ..item.draws.end - made_draws_from + draws_from;
            }
            subtree_ends(scene, &mut new, first as u32);
            renumbered |= item_shift != 0;
            // What follows moves; the subtrees holding this one end later.
            // (Nothing, when it is as long as what it replaces.)
            if (quad_shift, draw_shift, item_shift) != (0, 0, 0) {
                for item in &mut kept.items[end..] {
                    shift(&mut item.start, quad_shift);
                    shift(&mut item.draws.start, draw_shift);
                    shift(&mut item.draws.end, draw_shift);
                    shift(&mut item.end, item_shift);
                }
                for item in &mut kept.items[..first] {
                    if item.end as usize >= end {
                        shift(&mut item.end, item_shift);
                    }
                }
                let moved_from = draws_from as usize + (made_draws_to - made_draws_from) as usize;
                for draw in &mut kept.draws[moved_from..] {
                    shift(&mut draw.start, quad_shift);
                    shift(&mut draw.end, quad_shift);
                }
            }
            kept.items.splice(first..end, new);
        }
        if shifted_from != u32::MAX {
            kept.upload.wrote(shifted_from, kept.quads.len() as u32);
        }
        // (Each node's first item: a box's border pass comes after it.)
        if renumbered {
            kept.by_node.clear();
            for (index, item) in kept.items.iter().enumerate().rev() {
                kept.by_node.insert(item.id, index as u32);
            }
        } else {
            for id in replaced {
                kept.by_node.remove(&id);
            }
            for &(first, end, _) in splices {
                for index in (first..end).rev() {
                    kept.by_node.insert(kept.items[index].id, index as u32);
                }
            }
        }
        self.item_ranges = ranges;
        let mut made = made;
        made.patched_items = counts.iter().sum();
        Ok(Some(made))
    }
    /// `merged`: `damage` merged into regions already (`merge_damage`).
    fn render_flat<const MODE: u8>(
        &mut self,
        scene: &Scene,
        items: Vec<zgx::scene::PaintItem<'_>>,
        damage: &[Rect],
        merged: Option<Vec<Rect>>,
        record: bool,
    ) -> Result<GpuStats, GpuError> {
        let mut stats = GpuStats::default();
        // Made already (a kept frame, patched, or one made to keep): drawn
        // as it is (it holds its background).
        let made = MODE != PATCH && std::mem::take(&mut self.draw_made);
        let copies = if self.in_layer || self.fresh || MODE == PATCH {
            Vec::new()
        } else {
            std::mem::take(&mut self.copies)
        };
        // Effect slots `prepare_effects` planned for these items: drawn
        // before anything composites them.
        let effect_jobs = match MODE {
            PATCH => Vec::new(),
            _ => std::mem::take(&mut self.effect_jobs),
        };
        if damage.is_empty() && !self.fresh && copies.is_empty() {
            self.forget_effects(&effect_jobs);
            return Ok(stats);
        }
        // Earlier commands read the vertex and uniform buffers rewritten below.
        if MODE != PATCH {
            self.flush_pending();
        }
        let viewport = Rect::new(
            0.,
            0.,
            self.width as f32 / self.scale,
            self.height as f32 / self.scale,
        );
        if MODE != PATCH {
            // A device lost since the frame began fails the frame here, as
            // `render_inner` does before it: a viewport buffer made on it is
            // invalid, and filling it panicked in wgpu (`get_mapped_range`,
            // after a driver reset as a window resized: Ask's ASK-550).
            if let Some(reason) = self.context.lost() {
                return Err(GpuError::device_lost(&reason));
            }
            self.select_viewport(viewport.width, viewport.height);
        }
        // Whether the scene's own damage covers the window (not a repaint
        // forced by a stale target): see `Deferred::direct`.
        let whole = damage.iter().any(|d| {
            d.x <= 0.
                && d.y <= 0.
                && d.x + d.width >= viewport.width
                && d.y + d.height >= viewport.height
        });
        let has_blur = if made {
            self.frame_draws.iter().any(|draw| draw.blur.is_some())
        } else {
            items
                .iter()
                .any(|item| item.effects.opacity > 0. && item.effects.blur_radius > 0.)
        };
        // Reconstruct every sampled backdrop pixel before replaying filters. A
        // dependency can reach another filter, so expand to a fixed point.
        let damage = if self.fresh {
            vec![viewport]
        } else if let Some(merged) = merged {
            merged
        } else if MODE != PATCH && has_blur {
            backdrop_damage(scene, &items, damage, viewport, self.scale)
                .unwrap_or_else(|| merge_damage(damage, viewport, self.scale))
        } else {
            merge_damage(damage, viewport, self.scale)
        };
        if damage.is_empty() && copies.is_empty() {
            self.forget_effects(&effect_jobs);
            return Ok(stats);
        }
        if MODE != PATCH {
            self.frame = self.frame.wrapping_add(1);
        }
        // (A kept frame's glyphs stay where they are: patching it gave way
        // before the atlas filled, `render_kept`.)
        if MODE != PATCH && !made && self.atlas_filling() {
            // Filling again soon after the last recycle means the visible
            // working set does not fit: grow rather than re-rasterize every
            // glyph and icon each time it fills.
            let thrashing = self.frame.wrapping_sub(self.atlas_recycled_at) < ATLAS_THRASH_FRAMES;
            if thrashing && self.atlas_size < MAX_ATLAS && self.entries.len() < 8192 {
                self.reset_atlas((self.atlas_size * 2).min(MAX_ATLAS));
            } else {
                self.recycle_atlas();
            }
            self.atlas_recycled_at = self.frame;
        }
        let mut quads = std::mem::take(&mut self.frame_quads);
        if !made {
            quads.clear();
        }
        if !made && (MODE != PATCH || record) {
            quads.push(Quad {
                rect: [0., 0., viewport.width, viewport.height],
                uv: [0.; 4],
                color: rgba(self.background, 1.),
                fade: [0.; 4],
                options: [0.; 4],
                shape: [0.; 4],
                border: [0.; 4],
                mask: NO_MASK,
            });
        }
        let mut points = std::mem::take(&mut self.frame_points);
        if !made {
            points.clear();
        }
        let mut draws = std::mem::take(&mut self.frame_draws);
        // The clip regions quads lie in (`Quad::mask`): a kept frame's, to
        // patch it, or those of a frame made already.
        let mut clips: Vec<Region> = match MODE {
            PATCH => std::mem::take(&mut self.patch_clips),
            _ if made => std::mem::take(&mut self.patch_clips),
            _ => Vec::new(),
        };
        if !made {
            draws.clear();
        }
        // To keep or patch: where each item's quads and draws lie, noted as
        // the next begins (an item may end anywhere in the loop's body).
        let mut ranges = match MODE {
            PATCH => std::mem::take(&mut self.item_ranges),
            _ => Vec::new(),
        };
        ranges.clear();
        // The open range's text, if one: its spare room, if it changes.
        let mut text = None;
        let mut items = items.into_iter();
        let items = LeftItems(&mut items);
        for item in items.0.by_ref() {
            if MODE == PATCH {
                close_range(
                    &mut quads,
                    &draws,
                    &mut ranges,
                    record && self.changes(text),
                );
                ranges.push((quads.len() as u32, 0, 0, draws.len() as u32, u32::MAX));
                text = matches!(item.kind, NodeKind::Text { .. }).then_some(item.id);
            }
            // Retained hidden subtrees must not allocate textures, shape text,
            // or trigger filters until their effective opacity is visible.
            if item.effects.opacity <= 0. {
                continue;
            }
            let node_clip = if !item.isolated
                && matches!(item.kind, NodeKind::Text { .. } | NodeKind::RichText { .. })
            {
                item.clip
                    .unwrap_or(viewport)
                    .intersection(item.bounds)
                    .unwrap_or_default()
            } else {
                item.clip.unwrap_or(viewport)
            };
            let Some(clip) = node_clip.intersection(viewport) else {
                continue;
            };
            // An isolated item's layer, as `prepare_layer` left it: none for
            // one too large to draw at any scale, which draws nothing.
            let layer_bounds = match item.isolated {
                true => match self.layers.get(&item.id) {
                    Some(layer) => Some(layer.bounds),
                    None => continue,
                },
                false => None,
            };

            // A transformed layer's matrix, from this target's origin.
            let matrix = item.projective().map(|matrix| {
                use zgx::affine::{Affine, Projective};
                let (x, y) = self.layer_origin;
                Projective::from(Affine::translation(x, y))
                    .then(matrix)
                    .then(Projective::from(Affine::translation(-x, -y)))
            });
            // A layer composited through its layer shader, once that compiles.
            let filter = item
                .isolated
                .then(|| scene.layer_shader(item.id))
                .flatten()
                .and_then(|layer| Some((layer.shader.clone()?, layer.uniforms)))
                .filter(|(shader, _)| self.prepare_filter(shader));
            // And blended with its backdrop, once that compiles.
            let blend = item
                .isolated
                .then(|| scene.blend(item.id))
                .filter(|mode| *mode != zgx::scene::BlendMode::Normal)
                .filter(|_| self.prepare_blend(filter.as_ref().map(|(shader, _)| &**shader)));
            // Blurred or masked: composited from its effect slot.
            let effect = (item.isolated
                && (item.effects.filter_blur > 0. || scene.mask(item.id).is_some()))
            .then(|| self.effect_slot(item.id))
            .flatten();
            if !damage.iter().any(|d| {
                d.intersects(clip)
                    && d.intersects(if let Some(b) = layer_bounds {
                        let b = Rect::new(
                            b.x - self.layer_origin.0,
                            b.y - self.layer_origin.1,
                            b.width,
                            b.height,
                        );
                        let b = effect.map_or(b, |slot| b.expand(slot.spread));
                        matrix.map_or(b, |matrix| matrix.bounds(b))
                    } else if let NodeKind::Quad(style) | NodeKind::Panel { quad: style, .. } =
                        item.kind
                    {
                        style.paint_bounds(item.bounds)
                    } else if let NodeKind::Svg(svg) = item.kind {
                        svg.paint_bounds(item.bounds)
                    } else if let NodeKind::Image(image) = item.kind {
                        image.paint_bounds(item.bounds)
                    } else {
                        item.bounds
                    })
            }) {
                continue;
            }
            let start = quads.len() as u32;
            // A shader fill's draw uses its pipeline.
            let mut fill_shading = None;
            if item.isolated
                && let Some(layer) = self.layers.get(&item.id)
            {
                let bounds = Rect::new(
                    layer.bounds.x - self.layer_origin.0,
                    layer.bounds.y - self.layer_origin.1,
                    layer.bounds.width,
                    layer.bounds.height,
                );
                let (bounds, uv) = match (effect, &self.effects) {
                    (Some(slot), Some(atlas)) => slot.composite(bounds, atlas.size()),
                    _ => (bounds, [0., 0., layer.uv[0], layer.uv[1]]),
                };
                // Transformed: the quad's corners move in the vertex shader,
                // as an affine image's; edge fades stay in its own frame. In
                // perspective (`options.z` 2), divided by `w` there too.
                let m = matrix.unwrap_or_default();
                let projective = matrix.is_some_and(|m| m.affine().is_none());
                quads.push(Quad {
                    rect: [bounds.x, bounds.y, bounds.width, bounds.height],
                    uv,
                    color: [1., 1., 1., item.effects.opacity],
                    fade: [
                        item.bounds.x,
                        item.bounds.y,
                        item.bounds.width,
                        item.bounds.height,
                    ],
                    options: [
                        item.effects.edge_fade,
                        2.,
                        match (matrix.is_some(), projective) {
                            (_, true) => 2.,
                            (true, false) => 1.,
                            (false, false) => 0.,
                        },
                        0.,
                    ],
                    shape: match matrix {
                        Some(_) => [m.a, m.c, m.b, m.d],
                        None => [0.; 4],
                    },
                    border: match (matrix, projective) {
                        (Some(_), true) => [m.tx, m.ty, m.px, m.py],
                        (Some(_), false) => [m.tx, m.ty, 0., 0.],
                        (None, _) => [0.; 4],
                    },
                    mask: [
                        region_index(&mut clips, Region::of(&item)),
                        filter.as_ref().map_or(0., |(_, uniforms)| {
                            region_index(&mut clips, Some(Region::uniforms(*uniforms)))
                        }),
                        blend.map_or(0., |mode| mode as u8 as f32),
                        0.,
                    ],
                });
                draws.push(Draw {
                    shading: match (&filter, blend) {
                        (Some((shader, _)), Some(_)) => Shading::FilterBlend(shader.id()),
                        (None, Some(_)) => Shading::Blend,
                        (Some((shader, _)), None) => Shading::Filter(shader.id()),
                        (None, None) => Shading::Full,
                    },
                    start,
                    end: quads.len() as u32,
                    clip,
                    bounds: quad_bounds(&quads[start as usize..]),
                    // Effect layers sample the effect atlas, and batch.
                    image: effect.map(|_| effects::EFFECT_ATLAS),
                    layer: effect.is_none().then_some(item.id),
                    blur: (item.effects.blur_radius > 0.).then(|| {
                        Box::new((
                            item.bounds,
                            item.effects,
                            blur_corners(item.kind, item.bounds),
                            scene.blur_fade(item.id),
                        ))
                    }),
                });
                continue;
            }
            let bounds = item.bounds;
            let fade = [bounds.x, bounds.y, bounds.width, bounds.height];
            let mut canvas_image = None;
            // A canvas drawn as quads clips them to its box, as its raster is.
            let mut canvas_clip = None;
            // And its polyline strokes, if any, drawn apart (`push_draw`).
            let mut polylines = false;
            // And a text whose quads are its glyphs alone (no selection, no
            // decorations): drawn with one shading (`push_draw`).
            let mut glyphs_alone = false;
            match item.kind {
                NodeKind::Canvas(canvas) => {
                    if bounds.width <= 0. || bounds.height <= 0. {
                        continue;
                    }
                    // A grid under its drawing (a board's dots), clipped to
                    // its box: marks placed by the grid's view, none drawn.
                    if scene.has_grid_fills()
                        && let Some(grid) = scene.grid_fill(item.id)
                    {
                        grid_quads(grid, bounds, item.effects.opacity, &mut quads);
                        canvas_clip = Some(bounds);
                    }
                    let view = scene.canvas_view(item.id);
                    // Its own opacity and edge fade apply to it as a whole:
                    // drawn in quads, each would take them alone.
                    if item.effects.opacity >= 1.
                        && item.effects.edge_fade <= 0.
                        && let Some(drawn) =
                            canvas_quads(canvas, (bounds.x, bounds.y), view, &mut points)
                    {
                        if let Some(old) = self.node_images.remove(&item.id) {
                            self.images.remove(&old);
                        }
                        self.canvases.forget(item.id);
                        for quad in drawn {
                            match quad {
                                CanvasQuad::Fill(quad) => {
                                    push_panel(&mut quads, quad, self.scale, self.split_shading)
                                }
                                CanvasQuad::Ring(quad) => quads.push(quad),
                                CanvasQuad::Polyline(quad) => {
                                    polylines = true;
                                    quads.push(quad)
                                }
                            }
                        }
                        canvas_clip = Some(bounds);
                        stats.canvas_quads += quads.len() - start as usize;
                    } else {
                        let before = self.canvases.rasterizations();
                        let (width, height, scale) = (bounds.width, bounds.height, self.scale);
                        let raster = self.canvas_texture(item.id, &mut stats, |cache| {
                            cache.get_viewed(item.id, canvas, view, width, height, scale)
                        })?;
                        stats.canvas_rasterizations +=
                            (self.canvases.rasterizations() - before) as usize;
                        if let Some(id) = raster {
                            canvas_image = Some(id);
                            quads.push(Quad {
                                rect: fade,
                                uv: [0., 0., 1., 1.],
                                color: [1., 1., 1., item.effects.opacity],
                                fade,
                                options: [item.effects.edge_fade, 2., 0., 0.],
                                shape: [0.; 4],
                                border: [0.; 4],
                                mask: NO_MASK,
                            });
                        }
                    }
                }
                NodeKind::Rect(color) => quads.push(rect_quad(*color, fade, item.effects)),
                NodeKind::Quad(style) | NodeKind::Panel { quad: style, .. } => {
                    // More shadows than a panel draws: the content's fault,
                    // not the frame's, so it alone shows nothing.
                    if style.shadows().len() > 32 {
                        if !std::mem::replace(&mut self.failed_canvas_logged, true) {
                            eprintln!("zgx: a panel doesn't draw: it has over 32 shadows");
                        }
                        continue;
                    }
                    // A solid border (any widths per side, any radii) is a
                    // ring the quad shader draws; dashed ones rasterize with
                    // the fill.
                    let ring = style.has_border()
                        && style.decoration.as_ref().is_none_or(|detail| {
                            detail.border_style == zgx::decoration::BorderStyle::Solid
                        });
                    let (opacity, edge_fade) = (item.effects.opacity, item.effects.edge_fade);
                    if item.border_pass {
                        // Its border alone, over what it holds, and its outline.
                        if ring && style.border_over {
                            quads.push(ring_quad(style, bounds, opacity, edge_fade));
                        }
                        if let Some(outline) = style.outline.filter(|o| o.visible()) {
                            quads.push(outline_quad(&outline, style, bounds, opacity, edge_fade));
                        }
                    } else {
                        for shadow in style.shadows() {
                            let core = bounds.expand(shadow.spread.max(0.));
                            let core = Rect::new(
                                core.x + shadow.offset.x,
                                core.y + shadow.offset.y,
                                core.width,
                                core.height,
                            );
                            // Three sigmas out (`blur_radius` is the sigma).
                            let outer = core.expand(shadow.blur_radius.max(0.) * 3.);
                            quads.push(Quad {
                                rect: [outer.x, outer.y, outer.width, outer.height],
                                // The shader rebuilds the element's own box from
                                // the shadow's offset and spread, to paint only
                                // outside it, as CSS does.
                                uv: [shadow.offset.x, shadow.offset.y, 0., 0.],
                                color: rgba(shadow.color, item.effects.opacity),
                                fade: [core.x, core.y, core.width, core.height],
                                options: [0., 0., 0., 1.],
                                shape: [
                                    style.radius + shadow.spread.max(0.),
                                    0.,
                                    shadow.blur_radius.max(0.001),
                                    shadow.spread.max(0.),
                                ],
                                border: decoration::shadow_corners(
                                    style,
                                    core.width,
                                    core.height,
                                    shadow.spread.max(0.),
                                ),
                                mask: NO_MASK,
                            });
                        }
                        // Drawn by its border pass instead (`border_over`).
                        let later = style.border_over && ring;
                        // Per-corner radii over a flat fill need no raster: the
                        // quad shader draws per-corner rounded rects, and their
                        // solid borders as rings. Gradients, patterns and
                        // dashes still rasterize.
                        let flat_fill = style.decoration.as_deref().and_then(|detail| {
                            let fill = match &detail.background {
                                // An image or shader paints over the fill colour.
                                None
                                | Some(
                                    zgx::decoration::Background::Image { .. }
                                    | zgx::decoration::Background::Shader(_)
                                    | zgx::decoration::Background::ShadedImage { .. },
                                ) => style.fill,
                                Some(zgx::decoration::Background::Brush(
                                    zgx::canvas::Brush::Solid(color),
                                )) => *color,
                                Some(_) => return None,
                            };
                            (!style.has_border() || ring).then_some(fill)
                        });
                        if let Some(fill) = flat_fill {
                            if let Some(old) = self.node_images.remove(&item.id) {
                                self.images.remove(&old);
                            }
                            push_panel(
                                &mut quads,
                                Quad {
                                    rect: fade,
                                    uv: [0.; 4],
                                    color: rgba(fill, opacity),
                                    fade,
                                    options: [edge_fade, 0., 0., 1.],
                                    shape: [0., 0., 0., 1.],
                                    border: decoration::shadow_corners(
                                        style,
                                        bounds.width,
                                        bounds.height,
                                        0.,
                                    ),
                                    mask: NO_MASK,
                                },
                                self.scale,
                                self.split_shading,
                            );
                            if let Some(zgx::decoration::Background::Image { image, fit }) = style
                                .decoration
                                .as_deref()
                                .and_then(|d| d.background.as_ref())
                                && let Some(quad) =
                                    background_quad(image, *fit, style, bounds, opacity, edge_fade)
                                && self.ensure_image(image, &mut stats)
                            {
                                quads.push(quad);
                                canvas_image = Some(image.id());
                            }
                            // A shader fill, and the image it samples (`zgx_image`) if
                            // any: bound as the draw's texture, as an image's is.
                            let shaded = match style
                                .decoration
                                .as_deref()
                                .and_then(|d| d.background.as_ref())
                            {
                                Some(zgx::decoration::Background::Shader(shader)) => {
                                    Some((shader, None))
                                }
                                Some(zgx::decoration::Background::ShadedImage {
                                    shader,
                                    image,
                                }) => Some((shader, Some(image))),
                                _ => None,
                            };
                            if let Some((shader, image)) = shaded
                                && self.prepare_fill(shader)
                                && image.is_none_or(|image| self.ensure_image(image, &mut stats))
                            {
                                if let Some(image) = image {
                                    canvas_image = Some(image.id());
                                }
                                let uniforms = Region::uniforms(scene.shader_uniforms(item.id));
                                let record = region_index(&mut clips, Some(uniforms));
                                quads.push(Quad {
                                    rect: fade,
                                    uv: [0.; 4],
                                    color: [1., 1., 1., opacity],
                                    fade,
                                    options: [edge_fade, 0., 0., 1.],
                                    shape: [0., 0., 0., 1.],
                                    border: decoration::shadow_corners(
                                        style,
                                        bounds.width,
                                        bounds.height,
                                        0.,
                                    ),
                                    mask: [0., record, 0., 0.],
                                });
                                fill_shading = Some(Shading::Fill(shader.id()));
                            }
                            // (A shader fill shades this item's quads: no insets over it.)
                            if fill_shading.is_none() {
                                quads.extend(inset_quads(style, bounds, opacity, edge_fade));
                            }
                            if ring && !later {
                                quads.push(ring_quad(style, bounds, opacity, edge_fade));
                            }
                        } else if let Some((key, uv)) = (!style.has_border() || ring)
                            .then(|| axis_gradient(style, bounds))
                            .flatten()
                        {
                            // A gradient along one axis: a ramp texture
                            // stretched over the box (its corners cut by the
                            // quad shader), not a raster of the whole box.
                            if let Some(old) = self.node_images.remove(&item.id) {
                                self.images.remove(&old);
                            }
                            let ramp = match get_in::<MODE, _, _>(&mut self.ramps, &key) {
                                Some(ramp) => ramp.clone(),
                                None => {
                                    let ramp = Arc::new(ramp_image(&key)?);
                                    self.ramps.insert(key.clone(), ramp.clone());
                                    ramp
                                }
                            };
                            insert_in::<MODE, _, _>(&mut self.node_ramps, item.id, key);
                            if self.ensure_image(&ramp, &mut stats) {
                            canvas_image = Some(ramp.id());
                            quads.push(Quad {
                                rect: fade,
                                uv,
                                color: [1., 1., 1., opacity],
                                fade,
                                options: [edge_fade, 2., 0., 1.],
                                shape: [0., 0., 0., 1.],
                                border: decoration::shadow_corners(
                                    style,
                                    bounds.width,
                                    bounds.height,
                                    0.,
                                ),
                                mask: NO_MASK,
                            });
                            }
                            quads.extend(inset_quads(style, bounds, opacity, edge_fade));
                            if ring && !later {
                                quads.push(ring_quad(style, bounds, opacity, edge_fade));
                            }
                        } else if style.decoration.is_some()
                            && bounds.width > 0.
                            && bounds.height > 0.
                        {
                            // Its border left to the border pass, when it has one.
                            let drawn = match later {
                                true => std::borrow::Cow::Owned(zgx::scene::QuadStyle {
                                    border_width: 0.,
                                    decoration: style.decoration.as_deref().map(|detail| {
                                        Arc::new(zgx::decoration::Decoration {
                                            border_widths: None,
                                            ..detail.clone()
                                        })
                                    }),
                                    ..style.clone()
                                }),
                                false => std::borrow::Cow::Borrowed(style),
                            };
                            let before = self.canvases.rasterizations();
                            let (width, height, scale) = (bounds.width, bounds.height, self.scale);
                            let raster = self.canvas_texture(item.id, &mut stats, |cache| {
                                cache.get_decoration(item.id, &drawn, width, height, scale)
                            })?;
                            stats.canvas_rasterizations +=
                                (self.canvases.rasterizations() - before) as usize;
                            if let Some(id) = raster {
                                canvas_image = Some(id);
                                quads.push(Quad {
                                    rect: fade,
                                    uv: [0., 0., 1., 1.],
                                    color: [1., 1., 1., opacity],
                                    fade,
                                    options: [edge_fade, 2., 0., 0.],
                                    shape: [0.; 4],
                                    border: [0.; 4],
                                    mask: NO_MASK,
                                });
                            }
                        } else {
                            push_panel(
                                &mut quads,
                                plain_panel_quad(style, fade, opacity, edge_fade, later),
                                self.scale,
                                self.split_shading,
                            );
                        }
                    }
                }
                NodeKind::Svg(svg) => {
                    if svg.paint_bounds(bounds).width <= 0. || svg.paint_bounds(bounds).height <= 0.
                    {
                        continue;
                    }
                    let before = self.svgs.rasterizations();
                    // An SVG that won't draw (bad markup, too large) shows
                    // nothing; it is the content's fault, not the frame's.
                    let image =
                        match self
                            .svgs
                            .get_mask(item.id, svg, bounds.width, bounds.height, self.scale)
                        {
                            Ok(image) => image,
                            Err(error) => {
                                if self.failed_svgs.insert(svg.source_id()) {
                                    eprintln!("zgx: an SVG doesn't draw: {}", error.0);
                                }
                                continue;
                            }
                        };
                    stats.svg_rasterizations += (self.svgs.rasterizations() - before) as usize;
                    // Nodes share SVG rasters: `prune` releases their textures
                    // once no node shows them (a new source prunes).
                    let transform = image.paint_transform(bounds);
                    let transformed = image.transform() != zgx::affine::Affine::IDENTITY;
                    // Icon-sized rasters live in the glyph atlas and batch with
                    // text; larger ones keep a texture of their own.
                    let uv =
                        if image.width() <= ATLAS_IMAGE_MAX && image.height() <= ATLAS_IMAGE_MAX {
                            let (x, y) = match self.image_cells.get(&image.id()) {
                                Some(cell) => *cell,
                                None => {
                                    let (width, height) = (image.width(), image.height());
                                    let cell = self.atlas_cell(width, height, |rgba| {
                                        premultiply_into_cell(rgba, image.pixels(), width);
                                    })?;
                                    self.image_cells.insert(image.id(), cell);
                                    stats.image_uploads += 1;
                                    cell
                                }
                            };
                            let atlas = self.atlas_size as f32;
                            [
                                x as f32 / atlas,
                                y as f32 / atlas,
                                image.width() as f32 / atlas,
                                image.height() as f32 / atlas,
                            ]
                        } else {
                            if !self.ensure_image(&image, &mut stats) {
                                continue;
                            }
                            canvas_image = Some(image.id());
                            [0., 0., 1., 1.]
                        };
                    // Its raster texel for device pixel, as a glyph's: the
                    // raster is its box rounded up to whole device pixels,
                    // and drawn over the box itself it was stretched a
                    // fraction and, at a fractional scale (125%, 150%) or on
                    // a box off the device pixel grid, sampled between its
                    // texels: every stroke a soft two-pixel smear (ASK-2).
                    // Centred on its box, on whole device pixels instead.
                    let rect = if transformed {
                        fade
                    } else {
                        snapped_raster(bounds, image.width(), image.height(), self.scale)
                    };
                    let color = match svg.tint() {
                        Some(c) => [
                            c.0 as f32 / 255.,
                            c.1 as f32 / 255.,
                            c.2 as f32 / 255.,
                            (c.3 as f32 / 255.) * item.effects.opacity,
                        ],
                        None => [1., 1., 1., item.effects.opacity],
                    };
                    quads.push(Quad {
                        rect,
                        uv,
                        color,
                        fade,
                        options: [
                            item.effects.edge_fade,
                            2.,
                            if transformed { 1. } else { 0. },
                            0.,
                        ],
                        shape: if transformed {
                            [transform.a, transform.c, transform.b, transform.d]
                        } else {
                            [0.; 4]
                        },
                        border: if transformed {
                            [transform.tx, transform.ty, 0., 0.]
                        } else {
                            [0.; 4]
                        },
                        mask: NO_MASK,
                    });
                }
                #[cfg(target_os = "macos")]
                NodeKind::NativeSurface(frame) => {
                    // (Never kept, so never patched: `changes_unmarked`.)
                    // One that can't be shown (past the budget or the texture
                    // size, a frame CoreVideo won't give) is left out.
                    if MODE != PATCH {
                        if self.images.contains_key(&frame.id()) {
                            self.image_used.insert(frame.id(), self.image_frame);
                        } else if let Err(error) = self.import_surface(frame, &mut stats) {
                            self.image_dropped(&error, &mut stats);
                            continue;
                        }
                    }
                    canvas_image = Some(frame.id());
                    quads.push(Quad {
                        rect: fade,
                        uv: [0., 0., 1., 1.],
                        color: [1., 1., 1., item.effects.opacity],
                        fade,
                        options: [item.effects.edge_fade, 2., 0., 0.],
                        shape: [0.; 4],
                        border: [0.; 4],
                        mask: NO_MASK,
                    });
                }
                NodeKind::Image(image) => {
                    if image.paint_bounds(bounds).width <= 0.
                        || image.paint_bounds(bounds).height <= 0.
                    {
                        continue;
                    }
                    if !self.ensure_image(image, &mut stats) {
                        continue;
                    }
                    let transform = image.paint_transform(bounds);
                    let transformed = image.transform() != zgx::affine::Affine::IDENTITY;
                    // An effect: its own quad, drawn with its own pipeline.
                    if !matches!(image.effect(), zgx::image::ImageEffect::Plain) {
                        let reveal = scene.shader_uniforms(item.id).params;
                        let (opacity, edge) = (item.effects.opacity, item.effects.edge_fade);
                        quads.push(image_effect_quad(
                            image, transform, opacity, edge, fade, reveal,
                        ));
                        self.prepare_image_effects();
                        fill_shading = Some(Shading::ImageEffect);
                    } else {
                        // Images have no procedural border/shape. Reuse those
                        // attribute lanes rather than growing every glyph instance.
                        quads.push(Quad {
                            rect: fade,
                            uv: [0., 0., 1., 1.],
                            color: [1., 1., 1., item.effects.opacity],
                            fade,
                            options: [
                                item.effects.edge_fade,
                                2.,
                                if transformed { 1. } else { 0. },
                                0.,
                            ],
                            shape: if transformed {
                                [transform.a, transform.c, transform.b, transform.d]
                            } else {
                                [0.; 4]
                            },
                            border: if transformed {
                                [transform.tx, transform.ty, 0., 0.]
                            } else {
                                [0.; 4]
                            },
                            mask: NO_MASK,
                        });
                    }
                }
                kind @ (NodeKind::Text { .. } | NodeKind::RichText { .. }) => {
                    let rich = match kind {
                        NodeKind::RichText { text } => Some(text.clone()),
                        _ => None,
                    };
                    let rich_content = rich.as_ref().map(|r| r.text_arc());
                    let (text, color, font_size) = match kind {
                        NodeKind::Text {
                            text,
                            color,
                            font_size,
                        } => (text, *color, *font_size),
                        NodeKind::RichText { .. } => (
                            rich_content.as_ref().unwrap(),
                            zgx::scene::Color(255, 255, 255, 255),
                            16.,
                        ),
                        _ => unreachable!(),
                    };
                    // Text no size can draw draws nothing; the rest of the frame does.
                    if !font_size.is_finite() || font_size <= 0. {
                        continue;
                    }
                    // Colour-only rich changes (fades, highlights) keep glyph
                    // positions: recolour the cached shape instead of re-shaping.
                    if let (Some(new), Some(shaped)) = (&rich, self.shapes.get_mut(&item.id))
                        && let Some(old) = &shaped.rich
                        && !Arc::ptr_eq(old, new)
                        && old.same_shape(new)
                        && shaped.width == bounds.width
                        && shaped.height == bounds.height
                        && shaped.text_options == item.text_options
                        && shaped.font == *item.font
                    {
                        for glyph in &mut shaped.glyphs {
                            glyph.color = Some(new.runs()[glyph.run].color);
                        }
                        for decoration in &mut shaped.decorations {
                            decoration.color = decoration.color_in(new);
                        }
                        shaped.rich = Some(new.clone());
                        shaped.atlas_epoch = self.atlas_epoch.wrapping_sub(1);
                    }
                    let stale = self.shapes.get(&item.id).is_none_or(|s| {
                        s.rich != rich
                            || s.text_options != item.text_options
                            || s.text != *text
                            || s.font != *item.font
                            || s.size != font_size
                            || s.width != bounds.width
                            || s.height != bounds.height
                            || s.scale != self.scale
                    });
                    // A shape made this frame, held here until placed: into
                    // the map once, not in and out again to place it.
                    let mut fresh = None;
                    if stale {
                        // The old shape's glyphs and quads hold the new one's:
                        // a changed value is as many allocations fewer.
                        let (mut spare_glyphs, mut spare_quads) = (Vec::new(), Vec::new());
                        if let Some(old) = self.shapes.remove(&item.id) {
                            self.shaped_bytes -= old.bytes();
                            (spare_glyphs, spare_quads) = (old.glyphs, old.quads);
                            spare_glyphs.clear();
                            spare_quads.clear();
                        }
                        let mut fonts = self.fonts.borrow_mut();
                        // Default-option rich text: the prepared lines layout
                        // measured with, laid out at this width, no reshaping.
                        let prepared = rich
                            .as_ref()
                            .filter(|rich| prepared::TextCache::handles(rich));
                        let plain = rich.is_none()
                            && item.text_options == Default::default()
                            && prepared::TextCache::handles_plain(text, font_size);
                        // Text the prepared cache doesn't lay out (with clamping
                        // or an ellipsis): another node's shape of the same
                        // inputs, copied rather than shaped again (a list moved
                        // by a row shows in each what the next showed).
                        let content = (!plain && prepared.is_none()).then(|| {
                            use std::hash::{Hash, Hasher};
                            let mut hasher = rustc_hash::FxHasher::default();
                            text.hash(&mut hasher);
                            font_size.to_bits().hash(&mut hasher);
                            bounds.width.to_bits().hash(&mut hasher);
                            bounds.height.to_bits().hash(&mut hasher);
                            hasher.finish()
                        });
                        let twin = content
                            .and_then(|content| self.shaped_like.get(&content))
                            .and_then(|id| self.shapes.get(id))
                            .filter(|twin| {
                                twin.text == *text
                                    && twin.size == font_size
                                    && twin.width == bounds.width
                                    && twin.height == bounds.height
                                    && twin.scale == self.scale
                                    && twin.text_options == item.text_options
                                    && twin.font == *item.font
                                    && twin.rich == rich
                            })
                            .map(|twin| {
                                spare_glyphs.extend_from_slice(&twin.glyphs);
                                let placed = twin.atlas_epoch == self.atlas_epoch;
                                if placed {
                                    spare_quads.extend_from_slice(&twin.quads);
                                }
                                (twin.decorations.clone(), placed.then_some(twin.atlas_epoch))
                            });
                        let b = if let Some((decorations, epoch)) = twin {
                            Err((std::mem::take(&mut spare_glyphs), decorations, None, epoch))
                        } else if plain {
                            let mut cache = self.text_cache.borrow_mut();
                            let laid = cache.layout_plain(
                                &mut fonts,
                                text,
                                font_size,
                                item.font,
                                Some(bounds.width),
                            );
                            // Plain text has one run: no line starts to find it by.
                            let glyphs = glyphs_of(
                                std::mem::take(&mut spare_glyphs),
                                laid.runs(Some(bounds.height)),
                                &[],
                                None,
                                self.scale,
                            );
                            let underlines = item.font.underline.map_or_else(Vec::new, |line| {
                                text::plain_underlines(
                                    laid.runs(Some(bounds.height)),
                                    font_size,
                                    line,
                                )
                            });
                            Err((glyphs, underlines, Some(laid.key()), None))
                        } else if let Some(rich) = prepared {
                            let mut cache = self.text_cache.borrow_mut();
                            let laid = cache.layout(&mut fonts, rich, Some(bounds.width));
                            let starts = laid.line_starts();
                            let glyphs = glyphs_of(
                                std::mem::take(&mut spare_glyphs),
                                laid.runs(Some(bounds.height)),
                                &starts,
                                Some(rich),
                                self.scale,
                            );
                            let decorations = text::rich_decorations_in(
                                laid.runs(Some(bounds.height)),
                                &starts,
                                rich,
                            );
                            Err((glyphs, decorations, Some(laid.key()), None))
                        } else if let Some(rich) = &rich {
                            Ok(text::rich_buffer(
                                &mut fonts,
                                rich,
                                Some(bounds.width),
                                Some(bounds.height),
                            ))
                        } else if item.text_options != Default::default() {
                            Ok(text::display_buffer(
                                &mut fonts,
                                text,
                                item.font,
                                font_size,
                                Some(bounds.width),
                                Some(bounds.height),
                                item.text_options,
                            ))
                        } else {
                            let mut b = Buffer::new_empty(Metrics::new(
                                font_size.max(1.),
                                item.font.line_height.resolve(font_size),
                            ));
                            b.lines = text::spare_lines();
                            b.set_size(text::wrap_width(Some(bounds.width)), Some(bounds.height));
                            text::set_buffer_text(
                                &mut fonts,
                                &mut b,
                                text,
                                item.font,
                                font_size.max(1.),
                            );
                            b.shape_until_scroll(&mut fonts, false);
                            Ok(b)
                        };
                        let (glyphs, decorations, prepared, epoch) = match b {
                            Err(made) => made,
                            Ok(b) => {
                                let glyphs = glyphs_of(
                                    std::mem::take(&mut spare_glyphs),
                                    b.layout_runs(),
                                    &text::line_starts(&b),
                                    rich.as_deref(),
                                    self.scale,
                                );
                                let decorations = match (&rich, item.font.underline) {
                                    (Some(rich), _) => text::rich_decorations(&b, rich),
                                    (None, Some(line)) => {
                                        text::plain_underlines(b.layout_runs(), font_size, line)
                                    }
                                    (None, None) => Vec::new(),
                                };
                                text::recycle_lines(b.lines);
                                (glyphs, decorations, None, None)
                            }
                        };
                        let shaped = Shaped {
                            decorations,
                            rich: rich.clone(),
                            text_options: item.text_options,
                            font: item.font.clone(),
                            text: text.clone(),
                            size: font_size,
                            width: bounds.width,
                            height: bounds.height,
                            scale: self.scale,
                            glyphs,
                            // (A twin's quads, if it had them placed.)
                            color_glyphs: spare_quads.iter().any(|quad| quad.paint[2] > 0.5),
                            quads: spare_quads,
                            atlas_epoch: epoch.unwrap_or(0),
                            last_used: self.frame,
                            prepared,
                        };
                        fresh = Some(shaped);
                        stats.shaped_nodes += 1;
                        if let Some(content) = content {
                            if self.shaped_like.len() >= SHAPED_LIKE {
                                self.shaped_like.clear();
                            }
                            insert_in::<MODE, _, _>(&mut self.shaped_like, content, item.id);
                        }
                    }
                    let snap = |value: f32| (value * self.scale).round() / self.scale;
                    let (x, y) = (snap(bounds.x), snap(bounds.y));
                    // Partly outside its clip (a long document scrolled in a
                    // view): its lines that reach the clip, as quads made this
                    // frame (`visible_glyphs`), rather than every glyph's.
                    // (Its box against its clip and the viewport, not their
                    // intersection with it: an edge worked out again can be
                    // a rounding off the box's.)
                    let holds = |outer: Rect| {
                        outer.x <= bounds.x
                            && outer.y <= bounds.y
                            && outer.x + outer.width >= bounds.x + bounds.width
                            && outer.y + outer.height >= bounds.y + bounds.height
                    };
                    // Find's marks, under the selection: rounded a little,
                    // as a browser's.
                    let marks = scene.text_marks(item.id);
                    quads.extend(marks.iter().map(|m| {
                        let rect = [
                            bounds.x + m.rect.x,
                            bounds.y + m.rect.y,
                            m.rect.width,
                            m.rect.height,
                        ];
                        Quad {
                            rect,
                            uv: [0.; 4],
                            color: rgba(m.color, item.effects.opacity),
                            fade: rect,
                            options: [item.effects.edge_fade, 0., 0., 0.],
                            shape: [MARK_RADIUS, 0., 0., 1.],
                            border: [0.; 4],
                            mask: NO_MASK,
                        }
                    }));
                    // A text selection, under the glyphs; rounded, its box
                    // rides in `fade`, as a rounded run background's does.
                    let highlight = scene.text_highlight(item.id);
                    if let Some(highlight) = highlight {
                        quads.extend(highlight.rects.iter().map(|r| {
                            let rect = [bounds.x + r.x, bounds.y + r.y, r.width, r.height];
                            let rounded = highlight.radius > 0.;
                            Quad {
                                rect,
                                uv: [0.; 4],
                                color: rgba(highlight.color, item.effects.opacity),
                                fade: if rounded { rect } else { fade },
                                options: [item.effects.edge_fade, 0., 0., 0.],
                                shape: if rounded {
                                    [highlight.radius, 0., 0., 1.]
                                } else {
                                    [0.; 4]
                                },
                                border: [0.; 4],
                                mask: NO_MASK,
                            }
                        }));
                    }
                    // Its selected glyphs, in the selected-text colour.
                    let selected = highlight.filter(|h| h.text_color.is_some());
                    // On whole device pixels, as a browser draws text: an
                    // atlas bitmap drawn a fraction off is sampled between
                    // its texels, and a hinted one-pixel stroke (a minus
                    // sign) turns into two rows at half strength.
                    // Plain text's one colour, worked out once for its glyphs.
                    let plain_color = rgba(color, item.effects.opacity);
                    // Its quads from the shape's, placed and coloured.
                    // (One extend, written straight into the room it makes: a
                    // push a glyph would check that room each time.)
                    let place = |quads: &mut Vec<Quad>, source: &[TextQuad], color_glyphs: bool| {
                        // Plain and unselected: one colour, chosen once.
                        if selected.is_none() && rich.is_none() && !color_glyphs {
                            place_text_quads(
                                quads,
                                source,
                                x,
                                y,
                                fade,
                                item.effects.edge_fade,
                                |_| plain_color,
                            );
                        } else {
                            place_text_quads(
                                quads,
                                source,
                                x,
                                y,
                                fade,
                                item.effects.edge_fade,
                                |cached| {
                                    let own_colors = cached.paint[2] > 0.5;
                                    let recolor = selected
                                        .filter(|_| cached.paint[1] > 0.5 && !own_colors)
                                        .and_then(|h| {
                                            h.glyph_color(
                                                cached.rect[0] + cached.rect[2] * 0.5,
                                                cached.rect[1] + cached.rect[3] * 0.5,
                                            )
                                        });
                                    if let Some(color) = recolor {
                                        rgba(color, item.effects.opacity)
                                    } else if own_colors && rich.is_none() {
                                        [1., 1., 1., plain_color[3]]
                                    } else if rich.is_some() {
                                        [
                                            cached.color[0],
                                            cached.color[1],
                                            cached.color[2],
                                            cached.color[3] * item.effects.opacity,
                                        ]
                                    } else {
                                        plain_color
                                    }
                                },
                            );
                        }
                    };
                    // Its shape as it was, inside its clip and with the atlas it
                    // was placed in: its quads, borrowed where they are kept.
                    let whole =
                        !self.cull_glyphs || (holds(viewport) && item.clip.is_none_or(holds));
                    if whole
                        && let Some(mut shaped) =
                            fresh.take_if(|shaped| shaped.atlas_epoch == self.atlas_epoch)
                    {
                        // (A twin's, placed in this atlas already.)
                        place(&mut quads, &shaped.quads, shaped.color_glyphs);
                        glyphs_alone = marks.is_empty()
                            && highlight.is_none()
                            && shaped.decorations.is_empty();
                        shaped.last_used = self.frame;
                        self.shaped_bytes += shaped.bytes();
                        self.shapes.insert(item.id, shaped);
                    } else if whole
                        && fresh.is_none()
                        && let Some(shaped) = self.shapes.get_mut(&item.id)
                        && shaped.atlas_epoch == self.atlas_epoch
                    {
                        place(&mut quads, &shaped.quads, shaped.color_glyphs);
                        glyphs_alone = marks.is_empty()
                            && highlight.is_none()
                            && shaped.decorations.is_empty();
                        shaped.last_used = self.frame;
                    } else {
                        let mut shaped = match fresh {
                            Some(shaped) => shaped,
                            None => {
                                let shaped = self.shapes.remove(&item.id).unwrap();
                                self.shaped_bytes -= shaped.bytes();
                                shaped
                            }
                        };
                        let partial = self.cull_glyphs
                            && !(holds(viewport) && item.clip.is_none_or(holds))
                            && self.visible_lines(
                                &shaped,
                                clip.y - y,
                                clip.height,
                                font_size,
                                &mut stats,
                            )?;
                        if !partial && shaped.atlas_epoch != self.atlas_epoch {
                            shaped.quads.clear();
                            shaped.color_glyphs = false;
                            shaped.quads.extend(
                                shaped
                                    .decorations
                                    .iter()
                                    .filter(|d| d.background)
                                    .map(rich_decoration_quad),
                            );
                            shaped.quads.reserve(shaped.glyphs.len());
                            for glyph in &shaped.glyphs {
                                if let Some(a) = self.glyph::<MODE>(glyph.key, &mut stats)? {
                                    shaped.quads.push(TextQuad {
                                        rect: [
                                            (glyph.x + a.left as f32) / self.scale,
                                            (glyph.y - a.top as f32) / self.scale,
                                            a.width as f32 / self.scale,
                                            a.height as f32 / self.scale,
                                        ],
                                        uv: [
                                            a.x as f32 / self.atlas_size as f32,
                                            a.y as f32 / self.atlas_size as f32,
                                            a.width as f32 / self.atlas_size as f32,
                                            a.height as f32 / self.atlas_size as f32,
                                        ],
                                        color: glyph_color(glyph.color, a.color),
                                        paint: glyph_paint(a.color),
                                    });
                                    shaped.color_glyphs |= a.color;
                                }
                            }
                            shaped.quads.extend(
                                shaped
                                    .decorations
                                    .iter()
                                    .filter(|d| !d.background)
                                    .map(rich_decoration_quad),
                            );
                            shaped.atlas_epoch = self.atlas_epoch;
                            stats.geometry_rebuilds += 1;
                        }
                        let visible = std::mem::take(&mut self.visible_glyphs);
                        if partial {
                            let color_glyphs = visible.iter().any(|quad| quad.paint[2] > 0.5);
                            place(&mut quads, &visible, color_glyphs);
                        } else {
                            place(&mut quads, &shaped.quads, shaped.color_glyphs);
                        }
                        glyphs_alone = marks.is_empty()
                            && highlight.is_none()
                            && shaped.decorations.is_empty();
                        self.visible_glyphs = visible;
                        shaped.last_used = self.frame;
                        let bytes = shaped.bytes();
                        if bytes <= SHAPE_BUDGET {
                            if self.shapes.len() >= MAX_SHAPED_NODES
                                || self.shaped_bytes + bytes > SHAPE_BUDGET
                            {
                                // Batch-evict oldest entries down to ~75% of budget
                                // instead of an O(N) min_by_key scan on every insert.
                                let target_bytes =
                                    (SHAPE_BUDGET / 4 * 3).min(SHAPE_BUDGET.saturating_sub(bytes));
                                let target_count = MAX_SHAPED_NODES / 4 * 3;
                                let mut by_age: Vec<(u64, NodeId)> = self
                                    .shapes
                                    .iter()
                                    .map(|(&id, s)| (s.last_used, id))
                                    .collect();
                                by_age.sort_unstable_by_key(|(last_used, _)| *last_used);
                                for (_, id) in by_age {
                                    if self.shapes.len() <= target_count
                                        && self.shaped_bytes <= target_bytes
                                    {
                                        break;
                                    }
                                    if let Some(removed) = self.shapes.remove(&id) {
                                        self.shaped_bytes =
                                            self.shaped_bytes.saturating_sub(removed.bytes());
                                    }
                                }
                            }
                            self.shaped_bytes += bytes;
                            self.shapes.insert(item.id, shaped);
                        }
                    }
                }
                NodeKind::Container(_) => {}
            }
            // A canvas drawn as quads: clipped to its box.
            let clip = match canvas_clip.map(|canvas: Rect| clip.intersection(canvas)) {
                None => clip,
                Some(Some(inside)) => inside,
                Some(None) => {
                    quads.truncate(start as usize);
                    continue;
                }
            };
            // Inside rounded clips or a `fade_edges` container: cut and faded
            // in the shader.
            let region = region_index(&mut clips, Region::of(&item));
            if region > 0. {
                // Rounded clips alone leave flat fills uncut away from their
                // corners: there the full shader (which the mask needs)
                // gives way to the flat one.
                let unmasked = (item.mask().is_none() && item.color().is_none())
                    .then(|| unrounded(&item.rounded(), self.scale))
                    .flatten();
                for quad in quads.split_off(start as usize) {
                    push_clipped(&mut quads, quad, region, unmasked);
                }
            }
            // When the clip only culls whole quads, apply it on the CPU and
            // draw under the viewport, so a change of clip never splits a
            // batch: neighbouring text, icons and rows become one draw. Quads
            // it would cut, transformed quads and filters keep the scissor.
            // (The kept quads' bounds, when the clip culls on the CPU.)
            let (draw_clip, culled_bounds) = match item.effects.blur_radius <= 0. {
                true if glyphs_alone => {
                    cull_glyphs(&mut quads, start as usize, clip, viewport, self.scale)
                }
                true => cull_on_cpu(&mut quads, start as usize, clip, viewport, self.scale),
                false => (clip, None),
            };
            if quads.len() as u32 > start || item.effects.blur_radius > 0. {
                let draw = Draw {
                    shading: fill_shading.unwrap_or(Shading::Full),
                    layer: None,
                    blur: (item.effects.blur_radius > 0.).then(|| {
                        Box::new((
                            bounds,
                            item.effects,
                            blur_corners(item.kind, item.bounds),
                            scene.blur_fade(item.id),
                        ))
                    }),
                    start,
                    end: quads.len() as u32,
                    clip: draw_clip,
                    bounds: culled_bounds.unwrap_or_else(|| quad_bounds(&quads[start as usize..])),
                    image: if let Some(image) = canvas_image {
                        Some(image)
                    } else if let NodeKind::Image(image) = item.kind {
                        Some(image.id())
                    } else {
                        None
                    },
                };
                let split = self.split_shading;
                // A glyph's quad (`glyph_quad`) is plain unless faded or in a
                // clip region, and textured: one shading for all of them.
                let glyphs =
                    glyphs_alone.then_some(match item.effects.edge_fade != 0. || region > 0. {
                        true => Shading::Full,
                        false => Shading::Basic,
                    });
                push_draw(
                    &mut draws, &quads, draw, split, polylines, self.scale, glyphs,
                );
            }
        }
        if MODE == PATCH {
            close_range(
                &mut quads,
                &draws,
                &mut ranges,
                record && self.changes(text),
            );
            self.item_ranges = ranges;
            self.frame_quads = quads;
            self.frame_draws = draws;
            self.frame_points = points;
            self.patch_clips = clips;
            return Ok(stats);
        }
        // Effect passes' quads ride in the frame's vertex buffer.
        let effect_first = quads.len() as u32;
        quads.extend(Self::effect_quads(&effect_jobs));
        // The surface this frame draws into, when presenting through the
        // layer: shown surfaces stay as they are.
        #[cfg(own_surfaces)]
        let shown = if self.in_layer {
            None
        } else {
            self.begin_layer_frame(self.fresh || whole)?;
            self.layer_present
                .as_ref()
                .and_then(|present| present.shown)
        };
        #[cfg(not(own_surfaces))]
        let shown: Option<usize> = None;
        let regions: Vec<(Rect, (u32, u32, u32, u32))> = damage
            .iter()
            .filter_map(|region| {
                scissor(*region, self.scale, self.width, self.height).map(|s| (*region, s))
            })
            .collect();
        for (_, (_, _, w, h)) in &regions {
            stats.damaged_pixels += u64::from(*w) * u64::from(*h);
        }
        // What this frame changes in the retained target, for surfaces that
        // must catch up later (`begin_layer_frame`).
        #[cfg(own_surfaces)]
        if !self.in_layer
            && let Some(present) = &mut self.layer_present
        {
            present.changed.extend(regions.iter().map(|(_, s)| *s));
            present.changed.extend(copies.iter().map(|(s, _)| *s));
        }
        // What the surface lacks: changes since it was last shown that this
        // frame doesn't repaint, and scrolled content; both drawn from the
        // shown surface at the start of the frame's first pass, as instances
        // after the frame's quads.
        #[cfg(own_surfaces)]
        let mut catch_up = shown.and_then(|shown| {
            let (bind, draws) = self.catch_up_draws(shown, &copies, &regions)?;
            stats.scroll_copies += copies.len();
            let start = quads.len() as u32;
            quads.extend(draws.into_iter().map(|((x, y, w, h), (dx, dy))| Quad {
                rect: [x as f32, y as f32, w as f32, h as f32],
                uv: [dx as f32, dy as f32, 0., 0.],
                ..bytemuck::Zeroable::zeroed()
            }));
            Some((bind, start..quads.len() as u32))
        });
        let needed = quads.len() * std::mem::size_of::<Quad>();
        if needed > VERTEX_BUDGET {
            return Err(GpuError::over_texture_budget(
                "frame geometry exceeds 32 MiB budget",
            ));
        }
        // A clean filter elsewhere in the retained target needs no replay and
        // must not force every unrelated quad into its own render pass.
        let has_damaged_blur = has_blur
            && draws.iter().any(|draw| {
                draw.blur.as_deref().is_some_and(|&(bounds, _, _, fade)| {
                    let Some(active) = fade.active_bounds(bounds) else {
                        return false;
                    };
                    damage.iter().any(|region| {
                        region
                            .intersection(draw.clip)
                            .and_then(|rect| rect.intersection(active))
                            .and_then(|output| scissor(output, self.scale, self.width, self.height))
                            .is_some()
                    })
                })
            });
        // The part of a filter's output inside `region`, if it reaches it.
        let filtered = |draw: &Draw, region: &Rect| {
            let &(bounds, _, _, fade) = draw.blur.as_deref()?;
            let active = fade.active_bounds(bounds)?;
            region.intersection(draw.clip)?.intersection(active)
        };
        // A filter samples everything painted before it, so the filters a
        // damaged region reaches end passes. A filter joins the batch before
        // it when nothing drawn since that batch's first filter shares any
        // device pixel with its sampled area (its backdrop is complete there
        // already): the batch blurs together and draws back at its start, in
        // one split. It may also sit on another filter of the batch whose blur
        // alone reaches it, at most half as wide there (a frosted pill on a
        // softly blurred edge): it then blurs the backdrop under that blur,
        // which differs from blurring the blur by under an eighth of its
        // radius. Between splits, every region shares one pass: a scissor per
        // region, draws batched within it.
        let mut batches: Vec<(usize, Vec<usize>)> = Vec::new();
        if has_damaged_blur {
            let to_scissor = |rect: Rect| scissor(rect, self.scale, self.width, self.height);
            let scissors_overlap = |a: Scissor, b: Scissor| {
                a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
            };
            // What a draw paints in device pixels: its quads and, for a
            // filter, its active blur output.
            let reaches = |draw: &Draw, area_px: Scissor| {
                let blur = draw.blur.as_deref().and_then(|&(bounds, _, _, fade)| {
                    fade.active_bounds(bounds)?.intersection(draw.clip)
                });
                [draw.bounds.intersection(draw.clip), blur]
                    .into_iter()
                    .flatten()
                    .filter_map(to_scissor)
                    .any(|painted| scissors_overlap(painted, area_px))
            };
            for i in 0..draws.len() {
                let draw = &draws[i];
                if !regions
                    .iter()
                    .any(|(region, _)| filtered(draw, region).is_some())
                {
                    continue;
                }
                let Some(&(bounds, effects, _, fade)) = draw.blur.as_deref() else {
                    continue;
                };
                let area = fade
                    .sample_bounds(bounds, effects.blur_radius, self.scale)
                    .and_then(|sampled| sampled.intersection(draw.clip));
                let joins = area
                    .and_then(|area| Some((area, to_scissor(area)?)))
                    .zip(batches.last())
                    .is_some_and(|((area, area_px), (start, filters))| {
                        (*start..i).all(|k| {
                            let before = &draws[k];
                            let quads_hit = before
                                .bounds
                                .intersection(before.clip)
                                .and_then(to_scissor)
                                .is_some_and(|q| scissors_overlap(q, area_px));
                            !reaches(before, area_px)
                                || filters.contains(&k)
                                    && !quads_hit
                                    && before.blur.as_deref().is_some_and(
                                        |&(under, beneath, _, beneath_fade)| {
                                            2. * peak_blur(under, &beneath, beneath_fade, area)
                                                <= effects.blur_radius
                                        },
                                    )
                        })
                    });
                match batches.last_mut() {
                    Some((_, filters)) if joins => filters.push(i),
                    _ => batches.push((i, vec![i])),
                }
            }
        }
        // Polyline strokes read their points (group 2, or Metal's `POINTS`).
        let polylines = draws.iter().any(|draw| draw.shading == Shading::Polyline);
        // Frames of quads (images the CPU wrote, layer composites, nothing
        // else recorded, any filters mixed by dual-source blending) skip
        // wgpu: see `metal_frame`. Layers repainted this frame were submitted
        // to the queue by `flush_pending` above, so they land first: a frame
        // animating only layer transforms is a single direct pass.
        #[cfg(target_os = "macos")]
        if !self.in_layer
            && self.mapped.is_some()
            && self.texture_uploads.is_empty()
            && self.pending.get_mut().is_none()
            && (shown.is_some() || copies.is_empty())
            && (self.layer_present.is_some() || self.surface.is_none())
            && self.single_pass_format.is_none()
            && draws.iter().all(|draw| {
                draw.layer.is_none_or(|id| self.layers.contains_key(&id))
                    && draw.image.is_none_or(|id| {
                        self.images.get(&id).is_some_and(|image| image.2.is_some())
                    })
            })
            && (batches.is_empty()
                || self
                    .device
                    .features()
                    .contains(wgpu::Features::DUAL_SOURCE_BLENDING))
            // Shader fills and polylines compiled for Metal too.
            && (!polylines
                || self
                    .metal_frame
                    .get_or_init(|| metal_frame::MetalFrame::new(&self.device, &self.queue).ok())
                    .as_ref()
                    .is_some_and(|frame| frame.polylines()))
            && draws.iter().all(|draw| match draw.shading {
                Shading::Fill(id) => self.fill_shaders.get(&id).is_some_and(|shader| {
                    self.metal_frame
                        .get_or_init(|| metal_frame::MetalFrame::new(&self.device, &self.queue).ok())
                        .as_ref()
                        .is_some_and(|frame| frame.fills(shader))
                }),
                Shading::ImageEffect => self
                    .metal_frame
                    .get_or_init(|| metal_frame::MetalFrame::new(&self.device, &self.queue).ok())
                    .as_ref()
                    .is_some_and(|frame| frame.image_effects()),
                // Layer shaders and blend modes take the wgpu path.
                Shading::Filter(_) | Shading::Blend | Shading::FilterBlend(_) => false,
                _ => true,
            })
            && effect_jobs.iter().all(|job| {
                job.mask
                    .is_none_or(|id| self.images.get(&id).is_some_and(|image| image.2.is_some()))
            })
            && self
                .metal_frame
                .get_or_init(|| metal_frame::MetalFrame::new(&self.device, &self.queue).ok())
                .as_ref()
                .is_some_and(|frame| {
                    (batches.is_empty() || frame.blurs())
                        && (effect_jobs.is_empty() || frame.effects())
                })
        {
            let catch_up = catch_up.map(|(_, instances)| instances);
            let effects = (&effect_jobs[..], effect_first);
            let strokes = polylines.then_some(&points[..]);
            let stats = self.render_direct(
                quads, draws, &regions, &batches, catch_up, shown, effects, &clips, strokes, stats,
            );
            self.frame_points = points;
            return Ok(stats);
        }
        #[cfg(target_os = "macos")]
        zgx::profile::note(|| {
            let mut why = Vec::new();
            let mut say = |here: bool, what: &str| here.then(|| why.push(what.to_string()));
            say(self.in_layer, "a layer's own frame");
            say(self.mapped.is_none(), "no mapped buffers");
            say(!self.texture_uploads.is_empty(), "textures to upload");
            say(self.pending.get_mut().is_some(), "wgpu work pending");
            say(shown.is_none() && !copies.is_empty(), "a scroll copy");
            say(self.layer_present.is_none() && self.surface.is_some(), "wgpu's surface");
            say(self.single_pass_format.is_some(), "a single-pass surface");
            for draw in &draws {
                let what = match draw.shading {
                    Shading::Filter(_) => "a layer shader",
                    Shading::Blend => "a blend mode",
                    Shading::FilterBlend(_) => "a layer shader with a blend mode",
                    _ => continue,
                };
                why.push(format!("{what} at {:?}", draw.bounds));
            }
            format!("drawn through wgpu, not straight to Metal: {}", why.join(", "))
        });
        #[cfg(target_os = "macos")]
        for draw in &draws {
            if let Shading::Fill(id) = draw.shading
                && !self.fill_pipelines.contains_key(&id)
                && let Some(shader) = self.fill_shaders.get(&id).cloned()
            {
                self.compile_wgpu_fill(&shader);
            }
        }
        let mut encoder = self.device.create_command_encoder(&Default::default());
        // Glyphs rasterized while building this frame land before any pass
        // samples them. Counted as glyph uploads, not scene render passes.
        self.texture_uploads.encode(&self.device, &mut encoder);
        // Scrolled with surfaces of its own, the copies are drawn below.
        if shown.is_none() && !copies.is_empty() {
            let spare = self.spare_texture();
            for ((x, y, w, h), (sx, sy)) in &copies {
                let extent = wgpu::Extent3d {
                    width: *w,
                    height: *h,
                    depth_or_array_layers: 1,
                };
                let (from_x, from_y) = ((*x as i32 + sx) as u32, (*y as i32 + sy) as u32);
                encoder.copy_texture_to_texture(
                    texel_at(&self.target, from_x, from_y),
                    texel_at(&spare, *x, *y),
                    extent,
                );
                encoder.copy_texture_to_texture(
                    texel_at(&spare, *x, *y),
                    texel_at(&self.target, *x, *y),
                    extent,
                );
                stats.scroll_copies += 1;
            }
        }
        // Every batch of filters planned now: their records ride in the
        // frame's vertex buffer after the quads, and the atlas fits them all.
        let plans: Vec<Option<BlurPlan>> = batches
            .iter()
            .map(|(_, members)| self.plan_blur(&batch_filters(&draws, &regions, members)))
            .collect();
        let bytes: &[u8] = bytemuck::cast_slice(&quads);
        let align = self.device.limits().min_storage_buffer_offset_alignment as usize;
        // Each part at an aligned offset in the buffer.
        let mut records = Vec::new();
        let mut record = |part: &[u8]| {
            let at = (bytes.len() + records.len()).next_multiple_of(align);
            records.resize(at - bytes.len(), 0);
            records.extend_from_slice(part);
            (at as u64, part.len() as u64)
        };
        // The clip regions too, bound with the viewport for this frame.
        let region_range = (!clips.is_empty()).then(|| record(bytemuck::cast_slice(&clips)));
        // The polyline strokes' points too, bound as group 2 where drawn.
        let points_range = polylines.then(|| record(bytemuck::cast_slice(&points)));
        let ranges: Vec<Option<[(u64, u64); 2]>> = plans
            .iter()
            .map(|plan| {
                let plan = plan.as_ref()?;
                let slots: Vec<SlotRecord> = plan.slots.iter().map(|slot| slot.0).collect();
                Some([
                    record(bytemuck::cast_slice(&plan.blurs)),
                    record(bytemuck::cast_slice(&slots)),
                ])
            })
            .collect();
        let needed = bytes.len() + records.len();
        let vertices = if let Some(mapped) = &mut self.mapped {
            let mapped = mapped.get_mut();
            let parts = [bytes, &records];
            let (vertices, allocated) = match &self.kept_upload {
                Some((kept, kept_bytes)) => {
                    mapped.write_kept(&parts, kept, *kept_bytes, size_of::<Quad>())
                }
                None => mapped.write_parts(&parts),
            };
            stats.vertex_buffer_allocations += usize::from(allocated);
            self.vertex_capacity = mapped.bytes();
            vertices
        } else {
            if needed > self.vertex_capacity {
                self.vertex_capacity = needed.next_power_of_two();
                self.vertices = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("retained frame vertices"),
                    size: self.vertex_capacity as u64,
                    usage: wgpu::BufferUsages::VERTEX
                        | wgpu::BufferUsages::COPY_DST
                        | wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                });
                stats.vertex_buffer_allocations += 1;
            }
            let vertices = self.vertices.clone();
            let mut view = self.belt.get_mut().write_buffer(
                &mut encoder,
                &vertices,
                0,
                wgpu::BufferSize::new(needed as u64).expect("background quad"),
            );
            view.slice(..bytes.len()).copy_from_slice(bytes);
            view.slice(bytes.len()..).copy_from_slice(&records);
            drop(view);
            self.belt.get_mut().finish();
            vertices
        };
        if let Some((offset, size)) = region_range {
            let uniform = self
                .viewports
                .get(&(
                    viewport.width.to_bits(),
                    viewport.height.to_bits(),
                    self.scale.to_bits(),
                ))
                .map(|(uniform, _)| uniform.clone())
                .expect("selected above");
            let regions = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &vertices,
                offset,
                size: wgpu::BufferSize::new(size),
            });
            self.viewport_bind = Some(self.viewport_group(&uniform, regions));
        }
        let points_bind = points_range.map(|(offset, size)| {
            let polylines = self.context.inner.quads.polylines();
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("polyline points"),
                layout: &polylines.points_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &vertices,
                        offset,
                        size: wgpu::BufferSize::new(size),
                    }),
                }],
            })
        });
        self.encode_effects(
            &mut encoder,
            &vertices,
            &effect_jobs,
            effect_first,
            &mut stats,
        );
        // The pass splits at each batch of backdrop filters (blurred between
        // passes) and at each blended layer a region reaches (the target
        // under it copied between passes, for it to read): `Some(batch)` or
        // `None`, by draw.
        let mut cuts: Vec<(usize, Option<usize>)> = batches
            .iter()
            .enumerate()
            .map(|(batch, (start, _))| (*start, Some(batch)))
            .chain((0..draws.len()).filter_map(|i| {
                let draw = &draws[i];
                (matches!(draw.shading, Shading::Blend | Shading::FilterBlend(_))
                    && regions
                        .iter()
                        .any(|(region, _)| region.intersects(draw.bounds)))
                .then_some((i, None))
            }))
            .collect();
        // A filter's blur before a blend at the same draw.
        cuts.sort_by_key(|&(draw, batch)| (draw, batch.is_none()));
        let splits: Vec<usize> = cuts.iter().map(|(draw, _)| *draw).collect();
        // The window's own frame can be drawn at presentation in the same pass
        // as the drawable (`present_single_pass`). With damaged filters, only
        // the draws after the last one wait: everything before it must land
        // in the target for the filter to sample.
        // Under the topmost opaque quad covering a whole region, nothing shows:
        // skip the clear and every quad below it. Filters sample what lies
        // beneath them, so frames that replay one draw everything.
        let first = if splits.is_empty() {
            occluded_from(&quads, &draws, &regions, self.scale)
        } else {
            vec![0; regions.len()]
        };
        // Shader fills and image effects have no pipelines writing two
        // targets at once.
        let defer = !self.in_layer
            && !draws.iter().any(|draw| {
                matches!(
                    draw.shading,
                    Shading::Fill(_)
                        | Shading::Filter(_)
                        | Shading::Blend
                        | Shading::FilterBlend(_)
                        | Shading::ImageEffect
                )
            })
            && (!self.present_unpremultiplies || self.background.3 == 255)
            && self.single_pass_format.is_some()
            && !self.copy_present
            && copies.is_empty();
        if !defer && !self.in_layer {
            // Drawn into the target now: no streak of drawable-only frames.
            self.whole_frames = 0;
        }
        let mut from = 0;
        // Each batch of filters is drawn back at the start of the pass after
        // its blur passes; each blended layer draws first in the pass after
        // its backdrop's copy (the draw, and the copy's bind group).
        let mut vertical = None;
        let mut backdrop: Option<(usize, wgpu::BindGroup)> = None;
        for (segment, end) in splits.iter().copied().chain([draws.len()]).enumerate() {
            if defer && end == draws.len() {
                stats.render_passes += 1;
                let blur = vertical.take();
                let direct = whole && self.whole_frames > 0 && segment == 0 && blur.is_none();
                self.whole_frames = if whole {
                    self.whole_frames.saturating_add(1)
                } else {
                    0
                };
                *self.deferred.get_mut() = Some(Deferred {
                    vertices: vertices.clone(),
                    draws: draws.split_off(from),
                    regions,
                    viewport: self.viewport_bind.clone(),
                    blur,
                    clear: segment == 0,
                    disjoint: !has_blur,
                    first,
                    direct,
                    points: points_bind.clone(),
                });
                break;
            }
            if segment == 0 || end > from {
                stats.render_passes += 1;
                let label = ["damage 0", "damage 1", "damage 2", "damage 3"][segment.min(3)];
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                #[cfg(own_surfaces)]
                if let Some((bind, instances)) = catch_up.take() {
                    pass.set_pipeline(self.copy_offset.as_ref().expect("made with the draws"));
                    pass.set_bind_group(0, &bind, &[]);
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.draw(0..4, instances);
                    stats.draw_calls += 1;
                }
                if let Some(blur) = vertical.take() {
                    let pipeline = self
                        .blur_pipelines
                        .as_ref()
                        .expect("filtered")
                        .drawing(&blur);
                    Self::encode_vertical(&mut pass, pipeline, &blur, &mut stats);
                }
                pass.set_vertex_buffer(0, vertices.slice(..));
                pass.set_bind_group(0, &self.bind, &[]);
                pass.set_bind_group(1, self.viewport_bind.as_ref(), &[]);
                if let Some(points) = &points_bind {
                    pass.set_bind_group(2, points, &[]);
                }
                let quads = &self.context.inner.quads;
                for (index, (region, (x, y, w, h))) in regions.iter().enumerate() {
                    pass.set_scissor_rect(*x, *y, *w, *h);
                    let first = first[index];
                    if segment == 0 && first == 0 {
                        pass.set_pipeline(quads.clear(self.split_shading));
                        pass.set_bind_group(0, &self.bind, &[]);
                        pass.draw(0..4, 0..1);
                        stats.draw_calls += 1;
                    }
                    let mut rest = &draws[from..end];
                    if let Some((at, bind)) = &backdrop
                        && *at == from
                        && let Some(draw) = rest.first()
                    {
                        self.encode_blended(&mut pass, *region, draw, bind, &mut stats);
                        if let Some(points) = &points_bind {
                            pass.set_bind_group(2, points, &[]);
                        }
                        rest = &rest[1..];
                    }
                    self.encode_draws(
                        &mut pass,
                        &|shading| {
                            self.fill_pipeline(shading)
                                .unwrap_or_else(|| quads.get(shading))
                        },
                        *region,
                        rest,
                        first,
                        &mut stats,
                    );
                }
            }
            if segment == cuts.len() {
                break;
            }
            match cuts[segment] {
                (_, Some(batch)) => {
                    vertical =
                        plans[batch]
                            .as_ref()
                            .zip(ranges[batch])
                            .and_then(|(plan, ranges)| {
                                self.blur(&mut encoder, plan, &vertices, ranges, &mut stats)
                            });
                }
                (at, None) => {
                    backdrop = Some((at, self.copy_backdrop(&mut encoder, &draws[at], &regions)));
                }
            }
            // The first filtered draw's own quads open the next pass.
            from = end;
        }
        *self.pending.get_mut() = Some(encoder);
        self.fresh = false;
        keep_room(&mut quads, &mut self.frame_peaks.0);
        keep_room(&mut draws, &mut self.frame_peaks.1);
        self.frame_quads = quads;
        self.frame_points = points;
        // (A kept frame's, lent: given back as they are.)
        if self.kept_upload.is_none() {
            draws.clear();
        }
        self.frame_draws = draws;
        Ok(stats)
    }
    /// Record this frame with Metal directly (`metal_frame`): the pass the
    /// wgpu path records for a frame of plain draws, committed at once.
    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn render_direct(
        &mut self,
        mut quads: Vec<Quad>,
        mut draws: Vec<Draw>,
        regions: &[(Rect, Scissor)],
        batches: &[(usize, Vec<usize>)],
        catch_up: Option<std::ops::Range<u32>>,
        shown: Option<usize>,
        (effect_jobs, effect_first): (&[effects::Job], u32),
        clips: &[Region],
        points: Option<&[[f32; 2]]>,
        mut stats: GpuStats,
    ) -> GpuStats {
        let _span = zgx::profile::span(zgx::profile::Phase::Encode);
        let quads_bytes = quads.len() * size_of::<Quad>();
        let clips_bytes: &[u8] = bytemuck::cast_slice(clips);
        let points_bytes: &[u8] = points.map_or(&[][..], bytemuck::cast_slice);
        // `Quad` (128 B) and `Region` (160 B) are both 16-byte aligned, so
        // packing `[quads, clips, points]` into `MappedRing` keeps both clip
        // regions and polyline points aligned with zero per-frame allocations.
        let clips_range = (!clips_bytes.is_empty()).then_some((quads_bytes, clips_bytes.len()));
        let points_range =
            (!points_bytes.is_empty()).then_some((quads_bytes + clips_bytes.len(), points_bytes.len()));
        let vertices = {
            use objc2::Message;
            let mapped = self
                .mapped
                .as_mut()
                .expect("checked by the caller")
                .get_mut();
            let parts = [bytemuck::cast_slice(&quads), clips_bytes, points_bytes];
            let (_, allocated) = match &self.kept_upload {
                Some((kept, bytes)) => mapped.write_kept(&parts, kept, *bytes, size_of::<Quad>()),
                None => mapped.write_parts(&parts),
            };
            stats.vertex_buffer_allocations += usize::from(allocated);
            self.vertex_capacity = mapped.bytes();
            mapped.last_metal().retain()
        };
        self.whole_frames = 0;
        // As `render`'s wgpu passes: a split at each batch of filters.
        let first = if batches.is_empty() {
            occluded_from(&quads, &draws, regions, self.scale)
        } else {
            vec![0; regions.len()]
        };
        // Every batch planned first: the atlas then fits them all.
        let plans: Vec<_> = batches
            .iter()
            .map(|(_, members)| {
                let plan = self.plan_blur(&batch_filters(&draws, regions, members))?;
                let slots: Vec<SlotRecord> = plan.slots.iter().map(|slot| slot.0).collect();
                let reduce_rects: Vec<(u32, Scissor)> = plan
                    .slot_draws
                    .iter()
                    .filter(|&&(_, _, reduce, _)| reduce)
                    .map(|&(index, scissor, _, _)| (index, scissor))
                    .collect();
                let blur_rects: Vec<(u32, Scissor)> = plan
                    .slot_draws
                    .iter()
                    .filter(|&&(_, _, _, blur)| blur)
                    .map(|&(index, scissor, _, _)| (index, scissor))
                    .collect();
                Some((plan, slots, reduce_rects, blur_rects))
            })
            .collect();
        let committed = {
            let frame = self
                .metal_frame
                .get()
                .and_then(Option::as_ref)
                .expect("checked by the caller");
            // Metal's textures, each HAL guard dropped before the next is
            // taken (wgpu's lock is not reentrant).
            let raw = |texture: &wgpu::Texture| {
                use objc2::Message;
                // SAFETY: The raw texture is retained for a command buffer (which
                // retains it too), never destroyed; the guard is dropped at once.
                unsafe { texture.as_hal::<wgpu::hal::api::Metal>() }
                    .expect("a Metal texture")
                    .raw_handle()
                    .retain()
            };
            // The retained target: through the layer, this frame's surface.
            let (target, atlas) = (raw(&self.target), raw(&self.atlas));
            let blur_atlas = self
                .blur_scratch
                .as_ref()
                .filter(|_| plans.iter().any(Option::is_some))
                .map(|scratch| scratch.atlas.each_ref().map(raw));
            // Effect slots drawn first, each pass of them into its atlas.
            let effect_passes = self.metal_effect_passes(effect_jobs, effect_first, &raw);
            for pass in &effect_passes {
                stats.render_passes += 1;
                stats.effect_passes += 1;
                stats.draw_calls += pass.draws.len();
            }
            let mut pass = frame.begin(
                &target,
                &vertices,
                self.viewport_values,
                clips_range,
                points_range,
                &effect_passes,
            );
            let present = self.layer_present.as_ref();
            if let (Some(instances), Some(present), Some(shown)) = (catch_up, present, shown) {
                pass.texture(&present.buffers[shown].0.metal);
                pass.copies(frame, instances);
                stats.draw_calls += 1;
            }
            pass.texture(&atlas);
            let clear = if self.split_shading {
                Shading::Basic
            } else {
                Shading::Full
            };
            // The image or layer the quads sample (neither: the glyph atlas).
            let mut sampled = (None, None);
            let splits = batches.iter().map(|(start, _)| *start);
            let mut from = 0;
            // The batch drawn back at the start of the pass after its blur.
            let mut blurred = None;
            for (segment, end) in splits.chain([draws.len()]).enumerate() {
                if let Some((plan, slots)) = blurred.take() {
                    let plan: &BlurPlan = plan;
                    let records = metal_frame::BlurRecords {
                        blurs: bytemuck::cast_slice(&plan.blurs),
                        slots: bytemuck::cast_slice(slots),
                    };
                    let blur = blur_atlas.as_ref().expect("planned");
                    pass.mixes(frame, &blur[0], &records, &plan.draws);
                    stats.draw_calls += plan.draws.len();
                    stats.blur_output_pixels += plan
                        .draws
                        .iter()
                        .map(|(_, (_, _, w, h))| u64::from(*w) * u64::from(*h))
                        .sum::<u64>();
                }
                for (index, (region, region_scissor)) in regions.iter().enumerate() {
                    pass.scissor(*region_scissor);
                    if segment == 0 && first[index] == 0 {
                        pass.quads(frame, clear, true, 0..1);
                        stats.draw_calls += 1;
                    }
                    self.batches(*region, &draws[from..end], first[index], |batch| {
                        let Some(rect) = scissor(batch.rect, self.scale, self.width, self.height)
                        else {
                            return;
                        };
                        if batch.source != sampled {
                            let texture = match batch.source {
                                (Some(image), _) => {
                                    self.images.get(&image).and_then(|image| image.2.as_ref())
                                }
                                (None, Some(layer)) => {
                                    self.layers.get(&layer).map(|layer| &layer.texture)
                                }
                                (None, None) => None,
                            };
                            match texture {
                                Some(texture) => pass.texture(&raw(texture)),
                                None => pass.texture(&atlas),
                            }
                            sampled = batch.source;
                        }
                        pass.scissor(rect);
                        pass.quads(frame, batch.shading, false, batch.start..batch.end);
                        stats.draw_calls += 1;
                        stats.instances += (batch.end - batch.start) as usize;
                    });
                }
                let Some(Some((plan, slots, reduce_rects, blur_rects))) = plans.get(segment) else {
                    from = end;
                    continue;
                };
                let records = metal_frame::BlurRecords {
                    blurs: bytemuck::cast_slice(&plan.blurs),
                    slots: bytemuck::cast_slice(slots),
                };
                let blur = blur_atlas.as_ref().expect("planned");
                pass.blur(
                    frame,
                    &target,
                    [&blur[0], &blur[1]],
                    &records,
                    reduce_rects,
                    blur_rects,
                );
                pass.resume(&target);
                pass.texture(&atlas);
                sampled = (None, None);
                let active_slots = plan
                    .slots
                    .iter()
                    .filter(|(_, (w, h), _)| *w > 0 && *h > 0)
                    .count();
                let reduce_draws = reduce_rects.iter().filter(|(_, r)| r.2 > 0 && r.3 > 0).count();
                let blur_draws = blur_rects.iter().filter(|(_, r)| r.2 > 0 && r.3 > 0).count();
                let reduce_texels: u64 = reduce_rects
                    .iter()
                    .map(|(_, r)| u64::from(r.2) * u64::from(r.3))
                    .sum();
                let blur_texels: u64 = blur_rects
                    .iter()
                    .map(|(_, r)| u64::from(r.2) * u64::from(r.3))
                    .sum();
                let passes = 2 + usize::from(!reduce_rects.is_empty());
                stats.draw_calls += reduce_draws + 2 * blur_draws;
                stats.blur_slots += active_slots;
                stats.blur_texels += reduce_texels + 2 * blur_texels;
                stats.render_passes += passes + 1;
                stats.blur_passes += passes;
                blurred = Some((plan, slots));
                from = end;
            }
            let _span = zgx::profile::span(zgx::profile::Phase::Submit);
            pass.commit()
        };
        if let Some(mapped) = self.mapped.as_mut() {
            mapped.get_mut().submitted_metal(&committed);
        }
        *self.metal_inflight.get_mut() = Some(committed);
        #[cfg(target_os = "macos")]
        present_log::log(|| "gpu committed".into());
        self.metal_frames += 1;
        stats.render_passes += 1;
        self.fresh = false;
        keep_room(&mut quads, &mut self.frame_peaks.0);
        keep_room(&mut draws, &mut self.frame_peaks.1);
        self.frame_quads = quads;
        // (A kept frame's, lent: given back as they are.)
        if self.kept_upload.is_none() {
            draws.clear();
        }
        self.frame_draws = draws;
        stats
    }
    /// Harvest GPU timings and release completed direct Metal frames without
    /// blocking the main thread.
    #[cfg(target_os = "macos")]
    fn poll_direct_completed(&self) {
        use objc2_metal::{MTLCommandBuffer, MTLCommandBufferStatus};
        let mut submitted = self.metal_submitted.borrow_mut();
        while let Some(front) = submitted.front() {
            if !matches!(
                front.status(),
                MTLCommandBufferStatus::Completed | MTLCommandBufferStatus::Error
            ) {
                break;
            }
            let cmd = submitted.pop_front().expect("front checked");
            let ran = cmd.GPUEndTime() - cmd.GPUStartTime();
            if ran > 0. {
                self.gpu_time
                    .set(Some(std::time::Duration::from_secs_f64(ran)));
            }
        }
        drop(submitted);
        if let Some(mapped) = &self.mapped {
            mapped.borrow_mut().poll_metal();
        }
    }
    /// Wait for an unpresented directly encoded frame (`render_direct`) to
    /// complete, and harvest any already-completed presented frames.
    #[cfg(target_os = "macos")]
    fn finish_direct(&self) -> bool {
        use objc2_metal::MTLCommandBuffer;
        let Some(buffer) = self.metal_inflight.borrow_mut().take() else {
            self.poll_direct_completed();
            return false;
        };
        buffer.waitUntilCompleted();
        #[cfg(target_os = "macos")]
        present_log::log(|| {
            format!(
                "gpu kernel {:.6} to {:.6} ran {:.6} to {:.6}",
                buffer.kernelStartTime(),
                buffer.kernelEndTime(),
                buffer.GPUStartTime(),
                buffer.GPUEndTime()
            )
        });
        let ran = buffer.GPUEndTime() - buffer.GPUStartTime();
        self.gpu_time
            .set((ran > 0.).then(|| std::time::Duration::from_secs_f64(ran)));
        self.poll_direct_completed();
        if let Some(mapped) = &self.mapped {
            mapped.borrow_mut().completed();
        }
        true
    }
    /// Wait for every directly encoded frame (unpresented and already
    /// presented) to complete on the GPU: required before CPU readback or
    /// tearing down buffers.
    #[cfg(target_os = "macos")]
    fn finish_all_direct(&self) {
        use objc2_metal::MTLCommandBuffer;
        self.finish_direct();
        let mut submitted = self.metal_submitted.borrow_mut();
        while let Some(cmd) = submitted.pop_front() {
            cmd.waitUntilCompleted();
            let ran = cmd.GPUEndTime() - cmd.GPUStartTime();
            if ran > 0. {
                self.gpu_time
                    .set(Some(std::time::Duration::from_secs_f64(ran)));
            }
        }
        drop(submitted);
        if let Some(mapped) = &self.mapped {
            mapped.borrow_mut().completed();
        }
    }
    /// The spare retained texture (single-pass presentation's other target),
    /// created at the window's size if needed.
    fn spare_texture(&mut self) -> wgpu::Texture {
        if self
            .spare
            .as_ref()
            .is_none_or(|t| t.texture.width() != self.width || t.texture.height() != self.height)
        {
            let texture = texture(&self.device, self.width, self.height, 1, "retained output");
            let view = texture.create_view(&Default::default());
            self.spare = Some(Retained {
                texture,
                view,
                copy_bind: None,
                blit_bind: None,
            });
        }
        self.spare.as_ref().expect("created above").texture.clone()
    }
    /// Split the last flush's scroll moves into pixel copies this frame can
    /// apply and clips it must repaint instead. A copy is exact only when the
    /// retained target holds the previous flush, the shift lands on whole
    /// pixels, and within the clip nothing but the content
    /// changes position: whatever lies under it is hidden by one opaque
    /// rectangle, and anything over it is repainted anyway.
    fn scroll_copies(
        &self,
        scene: &Scene,
        damage: &[Rect],
        edges: &mut Vec<Scissor>,
    ) -> (Vec<ScrollCopy>, Vec<Rect>) {
        let serial = scene.flush_serial();
        let mut copies = Vec::new();
        let mut repaint = Vec::new();
        // On Apple GPUs a process's first texture blit makes the driver hold
        // over 100 MB of graphics memory (see vendor/wgpu-hal/ZGX_PATCH.md):
        // repaint there, unless presenting surfaces of its own, which copy
        // by drawing from the shown surface. That holds the previous flush
        // only once it was presented.
        #[cfg(own_surfaces)]
        let copyable = match self.layer_present.as_ref() {
            Some(present) => present.current.is_none() && present.holds_last_shown(),
            None => !cfg!(target_os = "macos"),
        };
        #[cfg(not(own_surfaces))]
        let copyable = true;
        for scroll in scene.scroll_moves() {
            if scroll.serial != serial {
                continue;
            }
            let whole = |value: f32| {
                let scaled = value * self.scale;
                ((scaled - scaled.round()).abs() < 1e-3).then_some(scaled.round() as i32)
            };
            let pixels = (|| {
                let clip = scroll.clip.intersection(Rect::new(
                    0.,
                    0.,
                    self.width as f32 / self.scale,
                    self.height as f32 / self.scale,
                ))?;
                // Only pixels fully inside the view are safe at BOTH
                // positions. The exposed strip is already rounded outwards.
                let x = (clip.x * self.scale).ceil() as i32;
                let y = (clip.y * self.scale).ceil() as i32;
                let right = ((clip.x + clip.width) * self.scale).floor() as i32;
                let bottom = ((clip.y + clip.height) * self.scale).floor() as i32;
                let (dx, dy) = (whole(scroll.dx)?, whole(scroll.dy)?);
                // Destination: the clip minus the exposed strip; source: the
                // same pixels before the move.
                let (x0, x1) = (x.max(x + dx), right.min(right + dx));
                let (y0, y1) = (y.max(y + dy), bottom.min(bottom + dy));
                (x0 < x1 && y0 < y1 && x0 >= 0 && y0 >= 0).then(|| {
                    (
                        (x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32),
                        (-dx, -dy),
                        (x as u32, y as u32, (right - x) as u32, (bottom - y) as u32),
                    )
                })
            })();
            // Why it repaints, for devtools (`zgx inspect frames`).
            let mut over = Vec::new();
            let refused: Result<_, fn(&Scene) -> String> = match pixels {
                _ if !zgx::switches::SCROLL_COPY.on() => {
                    Err(|_| "switched off (zgx inspect switch scroll_copy on)".into())
                }
                None => Err(|_| "its move falls between device pixels or no whole pixels overlap".into()),
                Some(_) if !copyable && cfg!(windows) => Err(|_| {
                    "the shown buffer may not hold the last frame (not presented yet, or the swap \
                     chain didn't flip)"
                        .into()
                }),
                Some(_) if !copyable => Err(|_| {
                    "the window presents through the system's surface, whose first copy holds \
                     100 MB of graphics memory (macOS), or its shown surface doesn't hold the last \
                     frame"
                        .into()
                }),
                Some(_) if self.fresh => {
                    Err(|_| "the window's pixels are new (a first frame, a resize)".into())
                }
                Some(_) if self.rendered_serial != Some(serial - 1) => {
                    Err(|_| "the frame before it was not drawn".into())
                }
                Some(copy) => Ok(copy),
            };
            match refused {
                Ok((dest, offset, inner)) => match copy_blocker(scene, scroll, damage, self.scale, &mut over) {
                    None => match still_corners(scene, scroll, self.scale) {
                        Some(corners) => {
                            zgx::profile::note(|| {
                                format!("scroll @{} copied its pixels", scroll.node.number())
                            });
                            copies.push((dest, offset));
                            if let Some(outer) = scissor(scroll.clip, self.scale, self.width, self.height)
                                && outer != inner
                            {
                                scissor_minus(outer, inner, edges);
                            }
                            repaint.extend(corners);
                            repaint.append(&mut over);
                        }
                        None => {
                            zgx::profile::note(|| {
                                format!(
                                    "scroll @{} repainted its view: a feathered clip fades \
                                     around it",
                                    scroll.node.number()
                                )
                            });
                            repaint.push(scroll.clip);
                        }
                    },
                    Some(blocker) => {
                        zgx::profile::note(|| {
                            format!(
                                "scroll @{} repainted its view: {}",
                                scroll.node.number(),
                                blocker.describe(scene)
                            )
                        });
                        repaint.push(scroll.clip);
                    }
                },
                Err(why) => {
                    zgx::profile::note(|| {
                        format!(
                            "scroll @{} repainted its view: {}",
                            scroll.node.number(),
                            why(scene)
                        )
                    });
                    repaint.push(scroll.clip);
                }
            }
        }
        (copies, repaint)
    }
    /// Submit commands recorded by the last render, if any.
    fn flush_pending(&self) {
        #[cfg(target_os = "macos")]
        {
            self.finish_direct();
            if let Some(submission) = self.pending_submission.borrow_mut().take() {
                let _ = self.device.poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: None,
                });
            }
        }
        let Some(mut pending) = self.pending.borrow_mut().take() else {
            return;
        };
        // Not presented (skipped, hidden or read back): draw it the two-pass
        // way so the retained target is complete.
        if let Some(deferred) = self.deferred.borrow_mut().take() {
            let mut pass = pending.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("damage"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            let mut stats = GpuStats::default();
            if let Some(blur) = &deferred.blur {
                let pipeline = self
                    .blur_pipelines
                    .as_ref()
                    .expect("filtered")
                    .drawing(blur);
                Self::encode_vertical(&mut pass, pipeline, blur, &mut stats);
            }
            let quads = &self.context.inner.quads;
            let picks = Picks {
                full: quads.get(Shading::Full),
                clear: quads.clear(false),
                basic: quads.get(Shading::Basic),
                opaque: quads.get(Shading::Opaque),
                polyline: deferred
                    .points
                    .is_some()
                    .then(|| quads.get(Shading::Polyline)),
            };
            self.encode_damage(&mut pass, &deferred, picks, &mut stats);
        }
        self.queue.submit([pending.finish()]);
        self.belt.borrow_mut().recall();
        self.submitted();
        if let Some(mapped) = &self.mapped {
            mapped.borrow_mut().submitted();
        }
    }
    fn submitted(&self) {
        #[cfg(target_os = "macos")]
        if let Some(cache) = &self.native_surfaces {
            cache.submitted();
        }
    }
    /// The polyline pipeline for single-pass presentation to `format`:
    /// into the retained target too, or the drawable `alone`.
    fn polyline_drawing(&self, format: wgpu::TextureFormat, alone: bool) -> wgpu::RenderPipeline {
        let polylines = self.context.inner.quads.polylines();
        polyline_pipeline(
            &self.device,
            &polylines.module,
            &polylines.layout,
            Some(format),
            alone,
        )
    }
    /// Clear and redraw every damaged region of a deferred frame.
    fn encode_damage(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame: &Deferred,
        picks: Picks<'_>,
        stats: &mut GpuStats,
    ) {
        pass.set_vertex_buffer(0, frame.vertices.slice(..));
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_bind_group(1, frame.viewport.as_ref(), &[]);
        if let Some(points) = &frame.points {
            pass.set_bind_group(2, points, &[]);
        }
        let (clear, quads) = (picks.clear, picks.full);
        let pick = |shading| picks.get(shading);
        let first = |index: usize| frame.first.get(index).copied().unwrap_or(0);
        if !frame.clear {
            pass.set_pipeline(quads);
            for (index, (region, (x, y, w, h))) in frame.regions.iter().enumerate() {
                pass.set_scissor_rect(*x, *y, *w, *h);
                self.encode_draws(pass, &pick, *region, &frame.draws, first(index), stats);
            }
            return;
        }
        if frame.disjoint {
            // One pipeline switch per phase instead of two per region; many
            // small animations each damage a region of their own.
            pass.set_pipeline(clear);
            for (index, (_, (x, y, w, h))) in frame.regions.iter().enumerate() {
                if first(index) == 0 {
                    pass.set_scissor_rect(*x, *y, *w, *h);
                    pass.draw(0..4, 0..1);
                    stats.draw_calls += 1;
                }
            }
            pass.set_pipeline(quads);
            for (index, (region, _)) in frame.regions.iter().enumerate() {
                self.encode_draws(pass, &pick, *region, &frame.draws, first(index), stats);
            }
            return;
        }
        for (index, (region, (x, y, w, h))) in frame.regions.iter().enumerate() {
            pass.set_scissor_rect(*x, *y, *w, *h);
            if first(index) == 0 {
                pass.set_pipeline(clear);
                pass.set_bind_group(0, &self.bind, &[]);
                pass.draw(0..4, 0..1);
                stats.draw_calls += 1;
            }
            pass.set_pipeline(quads);
            self.encode_draws(pass, &pick, *region, &frame.draws, first(index), stats);
        }
    }
    /// One render pass per frame: copy the retained image into the spare
    /// target and `output`, then redraw the damage into both, and swap. Every
    /// pixel matches the two-pass route because `output`'s format needs no
    /// conversion (see `single_pass_format`).
    fn present_single_pass(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &Deferred,
        output: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
        if self.single_pass.as_ref().is_none_or(|p| p.format != format) {
            let inner = &self.context.inner;
            let shader = self
                .device
                .create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("single-pass copy"),
                    source: wgpu::ShaderSource::Wgsl(include_str!("copy_both.wgsl").into()),
                });
            let copy = self
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("single-pass copy"),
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
                        targets: &[Some(FORMAT.into()), Some(format.into())],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
            self.target_copy_bind = None;
            if let Some(spare) = &mut self.spare {
                spare.copy_bind = None;
            }
            let both = |blend, basic| {
                quad_pipeline(
                    &self.device,
                    inner.quads.shader(),
                    &inner.quad_layout,
                    blend,
                    Some(format),
                    basic,
                )
            };
            let direct = |blend, basic| {
                drawable_pipeline(
                    &self.device,
                    inner.quads.shader(),
                    &inner.quad_layout,
                    blend,
                    format,
                    basic,
                )
            };
            self.single_pass = Some(SinglePass {
                format,
                copy,
                both: PickedPipelines {
                    full: both(true, false),
                    clear: both(false, false),
                    basic: both(true, true),
                    opaque: both(false, true),
                    polyline: Default::default(),
                },
                direct: PickedPipelines {
                    full: direct(true, false),
                    clear: direct(false, false),
                    basic: direct(true, true),
                    opaque: direct(false, true),
                    polyline: Default::default(),
                },
            });
        }
        if !frame.regions.is_empty() {
            self.single_pass_frames += 1;
        }
        let polylines = frame.points.is_some();
        let clear = wgpu::Operations {
            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            store: wgpu::StoreOp::Store,
        };
        let attachment = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: clear,
            })
        };
        // A frame that clears and redraws the whole target keeps none of the
        // last one: nothing is copied, so it is drawn into the target itself
        // (or the drawable alone, `direct`) and needs no spare.
        let redrawn = frame.clear
            && frame.regions.iter().any(|(_, (x, y, w, h))| {
                (*x, *y) == (0, 0) && *w >= self.width && *h >= self.height
            });
        if frame.direct || redrawn {
            let pipelines = self.single_pass.as_ref().expect("created above");
            let mut stats = GpuStats::default();
            {
                let both = [attachment(&self.view), attachment(output)];
                let alone = [attachment(output)];
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("frame"),
                    color_attachments: if frame.direct { &alone } else { &both },
                    ..Default::default()
                });
                let picks = if frame.direct {
                    pipelines
                        .direct
                        .picks(polylines, || self.polyline_drawing(format, true))
                } else {
                    pipelines
                        .both
                        .picks(polylines, || self.polyline_drawing(format, false))
                };
                self.encode_damage(&mut pass, frame, picks, &mut stats);
            }
            self.present_stats.draw_calls += stats.draw_calls;
            self.present_stats.instances += stats.instances;
            if frame.direct {
                // The target still holds an earlier frame: the next render
                // repaints everything.
                self.fresh = true;
                self.direct_frames += 1;
            }
            return;
        }
        if self
            .spare
            .as_ref()
            .is_none_or(|t| t.texture.width() != self.width || t.texture.height() != self.height)
        {
            let texture = texture(&self.device, self.width, self.height, 1, "retained output");
            let view = texture.create_view(&Default::default());
            self.spare = Some(Retained {
                texture,
                view,
                copy_bind: None,
                blit_bind: None,
            });
        }
        if frame.blur.is_some() {
            let device = &self.device;
            let blur = self.blur_pipelines.as_mut().expect("filtered");
            blur.both(device, format);
        }
        let pipelines = self.single_pass.as_ref().expect("created above");
        let previous = self
            .target_copy_bind
            .get_or_insert_with(|| blit_group(&self.device, &pipelines.copy, &self.view))
            .clone();
        let spare = self.spare.take().expect("created above");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
                color_attachments: &[attachment(&spare.view), attachment(output)],
                ..Default::default()
            });
            pass.set_pipeline(&pipelines.copy);
            pass.set_bind_group(0, &previous, &[]);
            pass.draw(0..3, 0..1);
            let mut stats = GpuStats::default();
            if let Some(blur) = &frame.blur {
                let both = self.blur_pipelines.as_ref().and_then(|b| b.both.as_ref());
                let (_, pipeline) = both.expect("created above");
                Self::encode_vertical(&mut pass, pipeline, blur, &mut stats);
            }
            let picks = pipelines
                .both
                .picks(polylines, || self.polyline_drawing(format, false));
            self.encode_damage(&mut pass, frame, picks, &mut stats);
            self.present_stats.draw_calls += stats.draw_calls + 1;
            self.present_stats.instances += stats.instances;
        }
        // The spare now holds this frame; the old target becomes the spare,
        // keeping its view and bind groups for when it is drawn into again.
        let Retained {
            texture,
            view,
            copy_bind,
            blit_bind,
        } = spare;
        let old = Retained {
            texture: std::mem::replace(&mut self.target, texture),
            view: std::mem::replace(&mut self.view, view),
            copy_bind: std::mem::replace(&mut self.target_copy_bind, copy_bind),
            blit_bind: std::mem::replace(&mut self.blit_bind, blit_bind),
        };
        self.spare = Some(old);
        if self.blit_bind.is_none() {
            self.blit_bind = self
                .blit
                .as_ref()
                .map(|p| blit_group(&self.device, p, &self.view));
        }
    }
    /// Encode `draws` clipped to `region`. Consecutive draws sharing a
    /// texture and clip become one instanced call; their quads are contiguous,
    /// so paint order holds. A draw entirely outside the region may be folded
    /// into a batch: the scissor discards its quads.
    /// Copy what the target holds under blended `draw`, within `regions`,
    /// into the backdrop for its size; the backdrop's bind group.
    fn copy_backdrop(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        draw: &Draw,
        regions: &[(Rect, Scissor)],
    ) -> wgpu::BindGroup {
        let under = draw.bounds.intersection(draw.clip);
        let area = regions
            .iter()
            .filter_map(|(region, _)| region.intersection(under?))
            .reduce(Rect::union);
        let copied = area.and_then(|area| scissor(area, self.scale, self.width, self.height));
        let target = self.target.clone();
        let (texture, bind) = self.backdrop();
        if let Some((x, y, width, height)) = copied {
            let at = |texture| wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            };
            encoder.copy_texture_to_texture(
                at(&target),
                at(texture),
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        bind.clone()
    }
    /// Draw blended `draw` (a layer's composite) within `region`, reading
    /// the backdrop `bind`: its own pipeline, replacing the target's pixels.
    fn encode_blended(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        region: Rect,
        draw: &Draw,
        bind: &wgpu::BindGroup,
        stats: &mut GpuStats,
    ) {
        let Some(pipeline) = self.fill_pipeline(draw.shading) else {
            return;
        };
        let Some((x, y, w, h)) = region
            .intersection(draw.clip)
            .and_then(|rect| rect.intersection(draw.bounds))
            .and_then(|rect| scissor(rect, self.scale, self.width, self.height))
        else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_scissor_rect(x, y, w, h);
        pass.set_bind_group(
            0,
            draw.image.and_then(|id| self.images.get(&id)).map_or_else(
                || {
                    draw.layer
                        .and_then(|id| self.layers.get(&id))
                        .map_or(&self.bind, |l| &l.bind)
                },
                |entry| &entry.0,
            ),
            &[],
        );
        pass.set_bind_group(2, bind, &[]);
        pass.draw(0..4, draw.start..draw.end);
        stats.draw_calls += 1;
        stats.instances += (draw.end - draw.start) as usize;
    }
    fn encode_draws<'p>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &dyn Fn(Shading) -> &'p wgpu::RenderPipeline,
        region: Rect,
        draws: &[Draw],
        first: u32,
        stats: &mut GpuStats,
    ) {
        // The pipeline set on `pass`: the caller's, until a batch sets one.
        let mut current = None;
        self.batches(region, draws, first, |batch| {
            self.encode_batch(pass, pipelines, &mut current, batch, stats)
        });
    }
    /// The draws within `region` from instance `first` on, as batches:
    /// consecutive draws sharing a clip, texture source and shading join.
    fn batches(&self, region: Rect, draws: &[Draw], first: u32, emit: impl FnMut(Batch)) {
        match self.kept_upload.is_some() {
            true => self.batches_of::<true>(region, draws, first, emit),
            false => self.batches_of::<false>(region, draws, first, emit),
        }
    }
    /// `batches`, of the kept frame's draws (`KEPT`) or a frame's.
    #[inline(always)]
    fn batches_of<const KEPT: bool>(
        &self,
        region: Rect,
        draws: &[Draw],
        first: u32,
        mut emit: impl FnMut(Batch),
    ) {
        let mut batch: Option<Batch> = None;
        // Skipping blending pays for its extra draws only over many pixels:
        // a small region (a scrolled-in strip) blends plain quads in one draw.
        let pixels = region.width * region.height * self.scale * self.scale;
        let unblended = pixels >= SPLIT_PIXELS;
        for draw in draws {
            let shading = match draw.shading {
                Shading::Opaque if !unblended => Shading::Basic,
                // Drawn alone, after their backdrop's copy (`encode_blended`).
                Shading::Blend | Shading::FilterBlend(_) => continue,
                shading => shading,
            };
            if !region.intersects(draw.bounds) || draw.end <= draw.start.max(first) {
                continue;
            }
            let start = draw.start.max(first);
            let Some(rect) = region.intersection(draw.clip) else {
                if let Some(done) = batch.take() {
                    emit(done);
                }
                continue;
            };
            let source = (draw.image, draw.layer);
            let pixels = draw
                .bounds
                .intersection(rect)
                .map_or(0., |covered| covered.width * covered.height)
                * self.scale
                * self.scale;
            if let Some(open) = &mut batch
                && open.rect == rect
                && open.source == source
                // From the kept frame, the instances it would span to this
                // draw (draws outside `region`, a kept text's spare room),
                // set up by the GPU to be scissored away: under
                // `SKIPPED_SPLIT` (past it, a draw call costs less), and only
                // below those in paint order (past them lie texts moved
                // there, painted elsewhere in order).
                && (!KEPT
                    || start == open.end
                    || start > open.end
                        && start - open.end < SKIPPED_SPLIT
                        && draw.end <= self.kept_ordered)
            {
                // Another shading joins when what it promotes (quads drawn
                // with a costlier shader than theirs) stays small.
                let merged = match open.shading == shading {
                    true => Some((shading, open.promoted)),
                    false => match merged_shading(open.shading, shading) {
                        Some(merged) => {
                            let promoted = if merged == open.shading {
                                open.promoted
                            } else {
                                open.pixels
                            } + if merged == shading { 0. } else { pixels };
                            let budget = match merged {
                                Shading::Full => PROMOTED_FULL_PIXELS,
                                _ => PROMOTED_PIXELS,
                            };
                            (promoted <= budget).then_some((merged, promoted))
                        }
                        None => None,
                    },
                };
                if let Some((merged, promoted)) = merged {
                    open.shading = merged;
                    open.promoted = promoted;
                    open.pixels += pixels;
                    open.end = draw.end;
                    continue;
                }
            }
            if let Some(done) = batch.take() {
                emit(done);
            }
            batch = Some(Batch {
                rect,
                source,
                shading,
                start,
                end: draw.end,
                pixels,
                promoted: 0.,
            });
        }
        if let Some(done) = batch.take() {
            emit(done);
        }
    }
    fn encode_batch<'p>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        pipelines: &dyn Fn(Shading) -> &'p wgpu::RenderPipeline,
        current: &mut Option<Shading>,
        batch: Batch,
        stats: &mut GpuStats,
    ) {
        let Some((x, y, w, h)) = scissor(batch.rect, self.scale, self.width, self.height) else {
            return;
        };
        if *current != Some(batch.shading) {
            pass.set_pipeline(pipelines(batch.shading));
            *current = Some(batch.shading);
        }
        pass.set_scissor_rect(x, y, w, h);
        let (image, layer) = batch.source;
        pass.set_bind_group(
            0,
            image.and_then(|id| self.images.get(&id)).map_or_else(
                || {
                    layer
                        .and_then(|id| self.layers.get(&id))
                        .map_or(&self.bind, |l| &l.bind)
                },
                |entry| &entry.0,
            ),
            &[],
        );
        pass.draw(0..4, batch.start..batch.end);
        stats.draw_calls += 1;
        stats.instances += (batch.end - batch.start) as usize;
    }
    /// Plan a batch of backdrop filters (see blur.wgsl): each one's levels
    /// as slots of the atlas, packed, the atlas grown to hold them.
    fn plan_blur(&mut self, filters: &[Filter]) -> Option<BlurPlan> {
        // Mixed over the target by dual-source blending, unless drawn at
        // presentation into two targets at once (which it cannot be): then a
        // copy of each area's pixels to mix with.
        let mixed = self
            .device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
            && self.single_pass_format.is_none();
        let scale = self.scale;
        let mut blurs = Vec::new();
        // Each slot with its size in texels and whether it is blurred (else
        // a copy of an area), plus an optional slot-local dead interior hole
        // skipped by scissoring in reduce/across/down.
        let mut slots: Vec<(SlotRecord, (u32, u32), bool)> = Vec::new();
        let mut slot_holes: Vec<Option<Scissor>> = Vec::new();
        let mut draws = Vec::new();
        for filter in filters {
            let Some((ax, ay, aw, ah)) = filter
                .bounds
                .intersection(filter.clip)
                .and_then(|area| scissor(area, scale, self.width, self.height))
            else {
                continue;
            };
            let index = blurs.len() as u32;
            let active = filter.fade.active_bounds(filter.bounds);
            let before = draws.len();
            draws.extend(
                filter
                    .outputs
                    .iter()
                    .filter_map(|output| {
                        let clipped = match active {
                            Some(active) => output.intersection(active)?,
                            None => return None,
                        };
                        scissor(clipped, scale, self.width, self.height)
                    })
                    .map(|output| (index, output)),
            );
            if draws.len() == before {
                continue;
            }
            let sigma = (filter.effects.blur_radius * scale).clamp(0.1, 64.);
            let area = [ax as f32, ay as f32, (ax + aw) as f32, (ay + ah) as f32];
            let bounds = [
                filter.bounds.x * scale,
                filter.bounds.y * scale,
                filter.bounds.width * scale,
                filter.bounds.height * scale,
            ];
            let edges = [
                bounds[0],
                bounds[1],
                bounds[0] + bounds[2],
                bounds[1] + bounds[3],
            ];
            enum FadePlan {
                Uniform,
                Sides([f32; 4]),
                From {
                    side: zgx::scene::BlurSide,
                    start: f32,
                    end: f32,
                },
            }
            let (mode, ramp, plan_kind) = match filter.fade {
                zgx::scene::BlurFade::None => {
                    let fade = (filter.effects.edge_fade * scale).clamp(0., 1e6);
                    if fade > 0. {
                        (0_u32, [fade; 4], FadePlan::Sides([fade; 4]))
                    } else {
                        (0_u32, [0.; 4], FadePlan::Uniform)
                    }
                }
                zgx::scene::BlurFade::Sides(s) => {
                    let s = s.map(|v| (v * scale).clamp(0., 1e6));
                    if s.iter().any(|&v| v > 0.) {
                        (0_u32, s, FadePlan::Sides(s))
                    } else {
                        (0_u32, [0.; 4], FadePlan::Uniform)
                    }
                }
                zgx::scene::BlurFade::From { side, start, end } => {
                    let extent = match side {
                        zgx::scene::BlurSide::Top | zgx::scene::BlurSide::Bottom => bounds[3],
                        zgx::scene::BlurSide::Left | zgx::scene::BlurSide::Right => bounds[2],
                    };
                    let (start_px, end_px) =
                        zgx::scene::BlurFade::resolve_range(start, end, extent);
                    if end_px <= 0. {
                        draws.truncate(before);
                        continue;
                    }
                    let span = end_px - start_px;
                    if span <= 0. {
                        // Outputs are already clipped to d <= end_px, where blur is full.
                        (0_u32, [0.; 4], FadePlan::Uniform)
                    } else {
                        let inv = 1. / span;
                        let ramp = match side {
                            zgx::scene::BlurSide::Top => [0., -inv, (edges[1] + end_px) * inv, 0.],
                            zgx::scene::BlurSide::Bottom => {
                                [0., inv, (end_px - edges[3]) * inv, 0.]
                            }
                            zgx::scene::BlurSide::Left => [-inv, 0., (edges[0] + end_px) * inv, 0.],
                            zgx::scene::BlurSide::Right => [inv, 0., (end_px - edges[2]) * inv, 0.],
                        };
                        (
                            1_u32,
                            ramp,
                            FadePlan::From {
                                side,
                                start: start_px,
                                end: end_px,
                            },
                        )
                    }
                }
            };
            let progressive = !matches!(plan_kind, FadePlan::Uniform);
            // Sigma, and under a ramp, each halving of it down to 2 px (below
            // which the backdrop shows through, the blur all but invisible).
            let full_levels: Vec<f32> = if progressive {
                std::iter::successors(Some(sigma), |s| (s / 2. >= 2.).then_some(s / 2.)).collect()
            } else {
                vec![sigma]
            };
            let full_n = full_levels.len();
            // Compute each level's tight active pixel region (and optional dead
            // interior hole for multi-side fades), then trim unused octaves.
            let mut level_regions = Vec::with_capacity(full_n);
            for k in 0..full_n {
                let region = if full_n == 1 {
                    match active {
                        Some(act) => {
                            let r = [
                                (act.x * scale).max(area[0]),
                                (act.y * scale).max(area[1]),
                                ((act.x + act.width) * scale).min(area[2]),
                                ((act.y + act.height) * scale).min(area[3]),
                            ];
                            (r[0] < r[2] && r[1] < r[3]).then_some((r, None))
                        }
                        None => None,
                    }
                } else {
                    let at = |octaves: i32| 2_f32.powi(-octaves).sqrt();
                    let near_t = if k + 1 == full_n {
                        0.
                    } else {
                        at(k as i32 + 1)
                    };
                    let far_t = if k == 0 {
                        f32::INFINITY
                    } else {
                        at(k as i32 - 1)
                    };
                    match plan_kind {
                        FadePlan::Uniform => Some((area, None)),
                        FadePlan::Sides(s) => band_sides(area, edges, s, near_t, far_t),
                        FadePlan::From { side, start, end } => {
                            band_from(area, edges, side, start, end, near_t, far_t)
                                .map(|r| (r, None))
                        }
                    }
                };
                level_regions.push(region);
            }
            let Some(first_used) = level_regions.iter().position(Option::is_some) else {
                draws.truncate(before);
                continue;
            };
            let last_used = level_regions
                .iter()
                .rposition(Option::is_some)
                .expect("at least one used");
            let levels = &full_levels[first_used..=last_used];
            let regions_used = &level_regions[first_used..=last_used];
            let first = slots.len() as u32;
            for (&level, &region_info) in levels.iter().zip(regions_used.iter()) {
                // Blurred where sigma spans 1.5 to 3 texels: a 16 px blur on a
                // 2x display (sigma 32) runs at an eighth of the size (4
                // texels), sigma 4 at half. Below sigma 3, the full size.
                let factor = (level / 1.5).log2().floor().clamp(0., 3.).exp2();
                let reach = ((3. * level / factor).ceil() + 1.) * factor;
                let lo = |v: f32, base: f32| match plan_kind {
                    FadePlan::From { .. } => base + ((v - base).max(0.) / factor).floor() * factor,
                    _ => v.max(base).floor(),
                };
                let [x0, y0, x1, y1] =
                    region_info.map_or([area[0], area[1], area[0], area[1]], |(r, _)| {
                        [
                            lo(r[0] - reach, area[0]),
                            lo(r[1] - reach, area[1]),
                            (r[2] + reach).min(area[2]).ceil(),
                            (r[3] + reach).min(area[3]).ceil(),
                        ]
                    });
                let size = (
                    ((x1 - x0) / factor).ceil() as u32,
                    ((y1 - y0) / factor).ceil() as u32,
                );
                // Exclude the interior hole shrunk by the filter's full tap
                // support when it saves meaningful texels.
                let hole = region_info.and_then(|(_, hole)| {
                    let h = hole?;
                    let pad = (3. * level / factor).ceil() as u32 + 2;
                    let dx0 = ((h[0] - x0) / factor).ceil().max(0.) as u32 + pad;
                    let dy0 = ((h[1] - y0) / factor).ceil().max(0.) as u32 + pad;
                    let dx1 = (((h[2] - x0) / factor).floor().max(0.) as u32)
                        .saturating_sub(pad)
                        .min(size.0);
                    let dy1 = (((h[3] - y0) / factor).floor().max(0.) as u32)
                        .saturating_sub(pad)
                        .min(size.1);
                    if dx0 < dx1 && dy0 < dy1 && u64::from(dx1 - dx0) * u64::from(dy1 - dy0) >= 4096
                    {
                        Some((dx0, dy0, dx1 - dx0, dy1 - dy0))
                    } else {
                        None
                    }
                });
                slots.push((
                    SlotRecord {
                        atlas: [0., 0., size.0 as f32, size.1 as f32],
                        region: [x0, y0, factor, level / factor],
                        owner: [index, 0, 0, 0],
                    },
                    size,
                    true,
                ));
                slot_holes.push(hole);
            }
            let original = if mixed {
                u32::MAX
            } else {
                slots.push((
                    SlotRecord {
                        atlas: [0., 0., aw as f32, ah as f32],
                        region: [area[0], area[1], 1., 0.],
                        owner: [index, 0, 0, 0],
                    },
                    (aw, ah),
                    false,
                ));
                slot_holes.push(None);
                slots.len() as u32 - 1
            };
            let last_level_sigma = if !progressive {
                0.
            } else if last_used + 1 == full_n {
                *levels.last().expect("one level")
            } else if levels.len() == 1 {
                0.
            } else {
                1e-6
            };
            blurs.push(BlurRecord {
                bounds,
                effect: [filter.effects.opacity, levels[0], sigma, last_level_sigma],
                area,
                shape: filter.corners.map(|radius| radius * scale),
                ramp,
                slots: [first, levels.len() as u32, original, mode],
            });
        }
        if blurs.is_empty() {
            return None;
        }
        // Shelves as wide as the target, tallest slots first.
        let mut order: Vec<usize> = (0..slots.len()).collect();
        order.sort_by_key(|&k| std::cmp::Reverse(slots[k].1.1));
        let shelf_width = slots.iter().map(|slot| slot.1.0).fold(self.width, u32::max);
        let (mut x, mut y, mut shelf, mut width) = (0, 0, 0, 1);
        for k in order {
            let (w, h) = slots[k].1;
            if x + w > shelf_width {
                (x, y, shelf) = (0, y + shelf, 0);
            }
            slots[k].0.atlas[0] = x as f32;
            slots[k].0.atlas[1] = y as f32;
            x += w;
            shelf = shelf.max(h);
            width = width.max(x);
        }
        let height = (y + shelf).max(1);
        // Grown in steps so a slowly growing panel does not reallocate
        // every frame.
        let limit = self.device.limits().max_texture_dimension_2d;
        if width > limit || height > limit {
            return None;
        }
        let atlas = self.blur_scratch.take().map(|scratch| scratch.atlas);
        let atlas = [0, 1].map(|i| match &atlas {
            Some(atlas) if atlas[i].width() >= width && atlas[i].height() >= height => {
                atlas[i].clone()
            }
            current => {
                let (current_w, current_h) = current
                    .as_ref()
                    .map_or((0, 0), |a| (a[i].width(), a[i].height()));
                let grow = |want: u32, have: u32| want.max(have).next_multiple_of(64).min(limit);
                atlas_texture(
                    &self.device,
                    grow(width, current_w),
                    grow(height, current_h),
                )
            }
        });
        let mut slot_draws = Vec::with_capacity(slots.len());
        let mut pieces = Vec::new();
        for (k, ((record, (w, h), blurred), hole)) in slots.iter().zip(&slot_holes).enumerate() {
            if *w == 0 || *h == 0 {
                continue;
            }
            let (ax, ay) = (record.atlas[0] as u32, record.atlas[1] as u32);
            let rect = (ax, ay, *w, *h);
            // Copy slots (!blurred) always need reduce; factor-1 blurred slots
            // read the target directly in `fs_across` and skip reduce.
            let reduce = !*blurred || record.region[2] > 1.5;
            if let Some(&(dx0, dy0, dw, dh)) = hole.as_ref() {
                pieces.clear();
                scissor_minus(rect, (ax + dx0, ay + dy0, dw, dh), &mut pieces);
                for &piece in &pieces {
                    slot_draws.push((k as u32, piece, reduce, *blurred));
                }
            } else {
                slot_draws.push((k as u32, rect, reduce, *blurred));
            }
        }
        self.blur_scratch = Some(BlurScratch { atlas });
        Some(BlurPlan {
            blurs,
            slots,
            slot_draws,
            draws,
            mixed,
        })
    }
    /// Blur a batch of backdrop filters (see `plan_blur`): the reduce,
    /// across and down passes, every slot of the batch drawn in each. Its
    /// records lie in `buffer` (offset and size of the filters', then the
    /// slots').
    fn blur(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        plan: &BlurPlan,
        buffer: &wgpu::Buffer,
        ranges: [(u64, u64); 2],
        stats: &mut GpuStats,
    ) -> Option<VerticalBlur> {
        let BlurPlan {
            slots,
            slot_draws,
            draws,
            mixed,
            ..
        } = plan;
        let mixed = *mixed;
        if self.blur_pipelines.is_none() {
            #[cfg(windows)]
            let ready = self.context.inner.blur.get().cloned();
            #[cfg(not(windows))]
            let ready = None;
            self.blur_pipelines = Some(ready.unwrap_or_else(|| BlurPipelines::new(&self.device)));
        }
        let atlas = &self.blur_scratch.as_ref().expect("planned").atlas;
        let views = atlas
            .each_ref()
            .map(|texture| texture.create_view(&Default::default()));
        let records = |(offset, size): (u64, u64)| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset,
                size: wgpu::BufferSize::new(size),
            })
        };
        let pipelines = self.blur_pipelines.as_ref().expect("created above");
        // Binding 1 goes unread except by the copy mix, but may never be the
        // pass's own target.
        let bind = |source: &wgpu::TextureView, other: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("backdrop blur"),
                layout: &pipelines.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(other),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: records(ranges[0]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: records(ranges[1]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::Sampler(&pipelines.linear),
                    },
                ],
            })
        };
        // Whole-area passes: what any output draws depends on the area alone,
        // so a partly damaged filter matches a fresh frame. Copies land in
        // the first atlas with the averages and stay there.
        let copies = slots.iter().any(|slot| !slot.2);
        let has_reduce = slot_draws.iter().any(|&(_, _, reduce, _)| reduce);
        let mut blur_passes = 0usize;
        if has_reduce {
            let group = bind(&self.view, &views[1]);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("blur reduce"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &views[0],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipelines.reduce);
            pass.set_bind_group(0, &group, &[]);
            for &(k, (x, y, w, h), reduce, _) in slot_draws {
                if !reduce || w == 0 || h == 0 {
                    continue;
                }
                pass.set_scissor_rect(x, y, w, h);
                pass.draw(0..3, k..k + 1);
                stats.draw_calls += 1;
                stats.blur_texels += u64::from(w) * u64::from(h);
            }
            blur_passes += 1;
        }
        let passes = [
            (
                "blur across",
                &pipelines.across,
                bind(&views[0], &self.view),
                &views[1],
                false,
            ),
            (
                "blur down",
                &pipelines.down,
                bind(&views[1], &views[1]),
                &views[0],
                copies,
            ),
        ];
        for (label, pipeline, group, target, keep) in &passes {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if *keep {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            for &(k, (x, y, w, h), _, blurred) in slot_draws {
                if !blurred || w == 0 || h == 0 {
                    continue;
                }
                pass.set_scissor_rect(x, y, w, h);
                pass.draw(0..3, k..k + 1);
                stats.draw_calls += 1;
                stats.blur_texels += u64::from(w) * u64::from(h);
            }
            blur_passes += 1;
        }
        stats.blur_slots += slots.iter().filter(|(_, (w, h), _)| *w > 0 && *h > 0).count();
        stats.render_passes += blur_passes;
        stats.blur_passes += blur_passes;
        Some(VerticalBlur {
            bind: bind(&views[0], &views[0]),
            draws: draws.clone(),
            mixed,
        })
    }
    /// Draw a batch of filters back over the target, at the start of the
    /// pass that follows their blur passes.
    fn encode_vertical(
        pass: &mut wgpu::RenderPass<'_>,
        pipeline: &wgpu::RenderPipeline,
        blur: &VerticalBlur,
        stats: &mut GpuStats,
    ) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &blur.bind, &[]);
        for &(index, (x, y, width, height)) in &blur.draws {
            pass.set_scissor_rect(x, y, width, height);
            pass.draw(0..3, index..index + 1);
            stats.draw_calls += 1;
            stats.blur_output_pixels += u64::from(width) * u64::from(height);
        }
    }
    /// Record `id` as `node`'s raster, dropping the texture it replaces.
    fn retire_node_image(&mut self, node: NodeId, id: u64) {
        if let Some(old) = self.node_images.insert(node, id)
            && old != id
        {
            self.images.remove(&old);
            self.image_used.remove(&old);
        }
    }
    /// The texture of `node`'s canvas raster, uploaded if it is new; the
    /// cache then keeps no pixels. A lost texture rasterizes again.
    /// `node`'s raster's image, uploaded if new. None for one that won't
    /// raster (an invalid gradient, a raster over its budget): the
    /// content's fault, not the frame's, so it alone shows nothing. Only
    /// the upload fails the frame (over the image budget).
    fn canvas_texture(
        &mut self,
        node: NodeId,
        stats: &mut GpuStats,
        mut raster: impl FnMut(&mut canvas::CanvasCache) -> Result<canvas::Raster, GpuError>,
    ) -> Result<Option<u64>, GpuError> {
        let mut rasterize = |this: &mut Self| match raster(&mut this.canvases) {
            Ok(found) => Some(found),
            Err(error) => {
                if !std::mem::replace(&mut this.failed_canvas_logged, true) {
                    eprintln!("zgx: a canvas or decoration doesn't draw: {}", error.0);
                }
                None
            }
        };
        let Some(mut found) = rasterize(self) else {
            return Ok(None);
        };
        self.retire_node_image(node, found.id);
        if self.images.contains_key(&found.id) {
            self.image_used.insert(found.id, self.image_frame);
        } else {
            if found.pixels.is_none() {
                self.canvases.forget(node);
                let Some(fresh) = rasterize(self) else {
                    return Ok(None);
                };
                found = fresh;
            }
            let Some(pixels) = found.pixels else {
                debug_assert!(false, "a fresh raster without pixels");
                return Ok(None);
            };
            if !self.ensure_image(&pixels, stats) {
                return Ok(None);
            }
        }
        self.canvases.uploaded(node);
        Ok(Some(found.id))
    }
    /// Evict least-recently-used images not used in the current frame until
    /// `needed_bytes` and `needed_slots` fit within `IMAGE_BUDGET` and
    /// `MAX_IMAGES` (or no evictable images remain).
    fn evict_images_for(&mut self, needed_bytes: usize, needed_slots: usize) {
        let mut total_bytes: usize = self.images.values().map(|e| e.1).sum();
        if total_bytes + needed_bytes <= IMAGE_BUDGET
            && self.images.len() + needed_slots <= MAX_IMAGES
        {
            return;
        }
        let current = self.image_frame;
        let mut candidates: Vec<(u64, u64, usize)> = self
            .images
            .iter()
            .filter_map(|(&id, entry)| {
                if id == effects::EFFECT_ATLAS {
                    return None;
                }
                let last = self.image_used.get(&id).copied().unwrap_or(0);
                // Never evict an image already referenced by the current frame.
                (last != current).then_some((last, id, entry.1))
            })
            .collect();
        // Oldest last-used first; break ties by larger texture first.
        candidates.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| b.2.cmp(&a.2)));
        for (_, id, bytes) in candidates {
            if total_bytes + needed_bytes <= IMAGE_BUDGET
                && self.images.len() + needed_slots <= MAX_IMAGES
            {
                break;
            }
            self.images.remove(&id);
            self.image_used.remove(&id);
            total_bytes = total_bytes.saturating_sub(bytes);
        }
    }
    /// Whether `image` can be drawn, its texture made now if it had none.
    /// One that can't be made (the frame's images past their budget) is left
    /// out of this frame, which draws the rest, and the next frame repaints
    /// the whole window to bring it back once it fits: one image never fails
    /// a frame. Said at most every few seconds.
    fn ensure_image(&mut self, image: &zgx::image::ImageData, stats: &mut GpuStats) -> bool {
        if self.images.contains_key(&image.id()) {
            self.image_used.insert(image.id(), self.image_frame);
            return true;
        }
        match self.upload_image(image) {
            Ok(()) => {
                self.image_used.insert(image.id(), self.image_frame);
                stats.image_uploads += 1;
                true
            }
            Err(error) => {
                self.image_dropped(&error, stats);
                false
            }
        }
    }
    /// An image (or native surface) is left out of this frame for `error`:
    /// the next frame repaints the window to try it again.
    fn image_dropped(&mut self, error: &GpuError, stats: &mut GpuStats) {
        self.images_dropped += 1;
        stats.images_dropped += 1;
        self.redraw_dropped = true;
        let now = std::time::Instant::now();
        if self
            .image_dropped_logged
            .is_none_or(|at| now.duration_since(at).as_secs() >= 5)
        {
            self.image_dropped_logged = Some(now);
            eprintln!("zgx: an image is left out of the frame: {error}");
        }
    }
    /// Import a CoreVideo `frame` for drawing, as `upload_image` uploads an image.
    #[cfg(target_os = "macos")]
    fn import_surface(
        &mut self,
        frame: &std::rc::Rc<zgx::native_surface::NativeSurface>,
        stats: &mut GpuStats,
    ) -> Result<(), GpuError> {
        let bytes = frame.width() as usize
            * frame.height() as usize
            * if frame.format() == zgx::native_surface::SurfaceFormat::Bgra {
                4
            } else {
                6
            };
        self.evict_images_for(bytes, 1);
        if bytes + self.images.values().map(|e| e.1).sum::<usize>() > IMAGE_BUDGET {
            return Err(GpuError::over_texture_budget(
                "visible image and native surface textures exceed 160 MiB",
            ));
        }
        if self.native_surfaces.is_none() {
            self.native_surfaces = Some(native_surface::SurfaceCache::new(
                &self.device,
                &self.queue,
            )?);
        }
        let Some(cache) = self.native_surfaces.as_mut() else {
            return Ok(());
        };
        cache.import(frame.clone())?;
        stats.native_surface_imports += 1;
        stats.native_surface_conversions += usize::from(
            frame.format() == zgx::native_surface::SurfaceFormat::Nv12FullRange,
        );
        let view = cache.texture(frame.id()).create_view(&Default::default());
        let bytes = cache.bytes(frame.id());
        let bind = self.texture_bind(&view, "native CoreVideo frame");
        self.images.insert(frame.id(), (bind, bytes, None));
        self.image_used.insert(frame.id(), self.image_frame);
        Ok(())
    }
    fn upload_image(&mut self, image: &zgx::image::ImageData) -> Result<(), GpuError> {
        let limit = self.device.limits().max_texture_dimension_2d;
        // The budget first, at the size it will be uploaded: an image dropped for it is tried again each frame, and
        // copying a huge one only to drop it would be most of that frame.
        let (fit_w, fit_h) = fitted_size(image.width(), image.height(), limit, MAX_IMAGE_TEXELS);
        let texels = fit_w as usize * fit_h as usize * 4;
        let estimate = if fit_w.max(fit_h) <= MIP_IMAGE_MAX { texels + texels / 3 } else { texels };
        self.evict_images_for(estimate, 1);
        if estimate + self.images.values().map(|entry| entry.1).sum::<usize>() > IMAGE_BUDGET {
            return Err(GpuError::over_texture_budget(
                "visible image textures exceed the 160 MiB budget",
            ));
        }
        if self.images.len() >= MAX_IMAGES {
            return Err(GpuError::over_texture_budget(&format!(
                "visible images exceed the budget of {MAX_IMAGES}"
            )));
        }
        let mut pixels = image.pixels().to_vec();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            // Opaque pixels (most of a window's snapshot) are as they are.
            if pixel[3] == 255 {
                continue;
            }
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
        // Larger than the device makes a texture (a full-page screenshot,
        // a decoration rastered over a very tall box: Metal stops at 16384)
        // or than one image may take of the budget: drawn from a smaller
        // texture, its aspect kept, instead of failing the frame. Draws
        // sample it by fractions of the image, so they don't change.
        let (width, height, mut pixels) =
            fit_texture(image.width(), image.height(), pixels, limit, MAX_IMAGE_TEXELS);
        if (width, height) != (image.width(), image.height()) {
            if self.images_fitted == 0 {
                eprintln!(
                    "zgx: an image of {}x{} is drawn from a {width}x{height} texture, past the GPU's limit or its share of the budget",
                    image.width(),
                    image.height()
                );
            }
            self.images_fitted += 1;
        }
        // A mip chain costs a third of the texels again, and turns shrinking
        // past 2x from bilinear blur into trilinear sampling: how a favicon
        // drawn at 16pt keeps its edge on a 2x screen. Worth it for images
        // this small; a window snapshot's chain is real memory for mip levels
        // no draw ever reaches.
        let mips = if width.max(height) <= MIP_IMAGE_MAX {
            mip_chain(width, height, &pixels)
        } else {
            Vec::new()
        };
        let bytes = pixels.len() + mips.iter().map(|level| level.2.len()).sum::<usize>();
        let texture = sampled_texture(
            &self.device,
            self.unified,
            width,
            height,
            1 + mips.len() as u32,
            "image",
        );
        self.write_texels(&texture, (0, 0, width, height), &mut pixels);
        for (index, (width, height, mut texels)) in mips.into_iter().enumerate() {
            self.write_mip(&texture, index as u32 + 1, width, height, &mut texels);
        }
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image"),
            layout: &self.context.inner.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &texture.create_view(&Default::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(
                        &self.context.inner.linear_mipmap_sampler,
                    ),
                },
            ],
        });
        self.images.insert(image.id(), (bind, bytes, Some(texture)));
        Ok(())
    }
    /// Write premultiplied RGBA texels to `(x, y, width, height)` of a
    /// `sampled_texture`, which no submitted frame samples there.
    fn write_texels(
        &mut self,
        target: &wgpu::Texture,
        (x, y, width, height): (u32, u32, u32, u32),
        rgba: &mut [u8],
    ) {
        #[cfg(target_os = "macos")]
        if self.mapped.is_some() {
            upload::write_texels(target, (x, y, width, height), 0, rgba);
            return;
        }
        if self.unified {
            self.texture_uploads
                .push(target, (x, y, width, height), rgba);
        } else {
            // A copy keeps bytes as they are: in `FORMAT`'s order, BGRA (an
            // upload pass writes colours, which the target stores in its own).
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: target,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    /// Write premultiplied RGBA texels to mip `level` of a `sampled_texture`:
    /// the whole level, uploaded fresh like level 0 is.
    fn write_mip(
        &mut self,
        target: &wgpu::Texture,
        level: u32,
        width: u32,
        height: u32,
        rgba: &mut [u8],
    ) {
        #[cfg(target_os = "macos")]
        if self.mapped.is_some() {
            upload::write_texels(target, (0, 0, width, height), level, rgba);
            return;
        }
        // A copy keeps bytes as they are: in `FORMAT`'s order, BGRA.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: target,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }
    /// Start the glyph atlas over: every glyph and icon cell (`entries`,
    /// `image_cells`) given up together, so the next to take a cell never
    /// draws over one still listed. On macOS with CPU-shared textures, swap to
    /// a fresh atlas texture (`reset_atlas`) so in-flight GPU work keeps
    /// reading the old texture without stalling the main thread.
    fn recycle_atlas(&mut self) {
        if cfg!(target_os = "macos") && self.mapped.is_some() {
            self.reset_atlas(self.atlas_size);
            return;
        }
        self.entries.clear();
        self.image_cells.clear();
        self.atlas_epoch = self.atlas_epoch.wrapping_add(1);
        self.cursor = (0, 0, 0);
    }
    fn reset_atlas(&mut self, size: u32) {
        self.atlas = sampled_texture(&self.device, self.unified, size, size, 1, "glyph atlas");
        self.atlas_size = size;
        self.bind = self.texture_bind(&self.atlas.create_view(&Default::default()), "glyph atlas");
        self.entries.clear();
        self.image_cells.clear();
        self.cursor = (0, 0, 0);
        self.atlas_epoch = self.atlas_epoch.wrapping_add(1);
    }
    /// Make `visible_glyphs` the quads of `shaped`'s lines that can reach
    /// the band `top` to `top + height` (from its origin, logical points),
    /// if that leaves out most of its glyphs; whether it did. Out of line:
    /// what the per-glyph loops of `render_flat` hold stays small.
    #[inline(never)]
    fn visible_lines(
        &mut self,
        shaped: &Shaped,
        top: f32,
        height: f32,
        font_size: f32,
        stats: &mut GpuStats,
    ) -> Result<bool, GpuError> {
        // Lines are laid out downward: glyph baselines (device pixels from
        // its top) never decrease. Glyphs reach past their line by less
        // than `reach`.
        let largest = shaped.rich.as_ref().map_or(font_size, |rich| {
            rich.runs()
                .iter()
                .map(|run| run.font_size)
                .fold(font_size, f32::max)
        });
        let reach = 3. * largest;
        let (top, bottom) = (top - reach, top + height + reach);
        let glyphs = &shaped.glyphs;
        let first = glyphs.partition_point(|g| g.y < top * self.scale);
        let end = glyphs
            .partition_point(|g| g.y <= bottom * self.scale)
            .max(first);
        // Worth it when it leaves out most of its glyphs: a label cut by an
        // edge copies its kept quads, as before.
        if (end - first) * 2 >= glyphs.len() {
            return Ok(false);
        }
        let mut visible = std::mem::take(&mut self.visible_glyphs);
        visible.clear();
        let lines = |quad: &TextQuad| quad.rect[1] + quad.rect[3] >= top && quad.rect[1] <= bottom;
        let decorations = |background: bool| {
            shaped
                .decorations
                .iter()
                .filter(move |d| d.background == background)
                .map(rich_decoration_quad)
                .filter(lines)
        };
        visible.extend(decorations(true));
        for glyph in &glyphs[first..end] {
            // As `glyph`, through another lookup: `glyph` keeps its one caller.
            let size = f32::from_bits(glyph.key.font_size_bits);
            // Larger than the atlas rasters (text over 2048 device pixels):
            // left out, as a glyph with no outline is, not the frame failed.
            if !size.is_finite() || size > MAX_ATLAS as f32 {
                continue;
            }
            let entry = match self.entries.get_mut(&AtlasKey::from(glyph.key)) {
                Some(entry) => *entry,
                None => self.raster_glyph(glyph.key, stats)?,
            };
            if let Some(entry) = entry {
                visible.push(glyph_quad(glyph, entry, self.scale, self.atlas_size));
            }
        }
        visible.extend(decorations(false));
        self.visible_glyphs = visible;
        Ok(true)
    }
    #[inline(always)]
    fn glyph<const MODE: u8>(
        &mut self,
        key: CacheKey,
        stats: &mut GpuStats,
    ) -> Result<Option<AtlasEntry>, GpuError> {
        let size = f32::from_bits(key.font_size_bits);
        if !size.is_finite() || size > MAX_ATLAS as f32 {
            return Ok(None);
        }
        if let Some(entry) = get_in::<MODE, _, _>(&mut self.entries, &AtlasKey::from(key)) {
            return Ok(*entry);
        }
        self.raster_glyph(key, stats)
    }
    /// `glyph`'s miss: rasterize `key` into the atlas. Out of line, and
    /// `glyph`, the per-glyph lookup, has one caller: inlined there.
    #[inline(never)]
    fn raster_glyph(
        &mut self,
        key: CacheKey,
        stats: &mut GpuStats,
    ) -> Result<Option<AtlasEntry>, GpuError> {
        if self.entries.len() >= 8192 {
            return Err(GpuError(
                "glyph metadata exceeds 8192 entries in one frame".into(),
            ));
        }
        // A colour glyph has one image wherever it falls between pixels: its
        // cell, under the key with no subpixel offset, serves all four bins.
        let whole = CacheKey {
            x_bin: cosmic_text::SubpixelBin::Zero,
            y_bin: cosmic_text::SubpixelBin::Zero,
            ..key
        };
        if let Some(Some(entry)) = self.entries.get(&AtlasKey::from(whole))
            && entry.color
        {
            let entry = *entry;
            self.entries.insert(AtlasKey::from(key), Some(entry));
            return Ok(Some(entry));
        }
        let Some(image) = self
            .swash
            .get_image_uncached(&mut self.fonts.borrow_mut(), key)
        else {
            self.entries.insert(AtlasKey::from(key), None);
            return Ok(None);
        };
        let color = image.content == SwashContent::Color;
        let p = image.placement;
        if p.width == 0 || p.height == 0 {
            self.entries.insert(AtlasKey::from(key), None);
            return Ok(None);
        }
        let cell_width = p.width + 2;
        let (x, y) = self.atlas_cell(p.width, p.height, |rgba| {
            let row_start = |row: u32| ((row + 1) * cell_width + 1) as usize * 4;
            match image.content {
                SwashContent::Mask => {
                    let curve = mask_curve();
                    for (row, alphas) in image.data.chunks_exact(p.width as usize).enumerate() {
                        let start = row_start(row as u32);
                        for (texel, alpha) in
                            rgba[start..].as_chunks_mut::<4>().0.iter_mut().zip(alphas)
                        {
                            texel.copy_from_slice(&[255, 255, 255, curve[*alpha as usize]]);
                        }
                    }
                }
                SwashContent::Color => {
                    let bytes = p.width as usize * 4;
                    for (row, texels) in image.data.chunks_exact(bytes).enumerate() {
                        let start = row_start(row as u32);
                        rgba[start..start + bytes].copy_from_slice(texels);
                    }
                }
                SwashContent::SubpixelMask => {
                    let bytes = p.width as usize * 4;
                    for (row, pixels) in image.data.chunks_exact(bytes).enumerate() {
                        let start = row_start(row as u32);
                        for (texel, pixel) in rgba[start..]
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(pixels.as_chunks::<4>().0)
                        {
                            texel.copy_from_slice(&[
                                255,
                                255,
                                255,
                                pixel[0].max(pixel[1]).max(pixel[2]),
                            ]);
                        }
                    }
                }
            }
        })?;
        let entry = AtlasEntry {
            x,
            y,
            width: p.width,
            height: p.height,
            left: p.left,
            top: p.top,
            color,
        };
        self.entries.insert(AtlasKey::from(key), Some(entry));
        if color {
            self.entries.insert(AtlasKey::from(whole), Some(entry));
        }
        stats.glyph_uploads += 1;
        Ok(Some(entry))
    }
    /// Reserve a `width`×`height` atlas cell with a transparent 1-texel border
    /// and upload it; `fill` writes the bordered RGBA cell. Returns the
    /// interior's origin. Linear sampling at fractional positions reads one
    /// texel past the content, and a recycled atlas is not cleared, so shared
    /// gutters could otherwise hold stale texels.
    fn atlas_cell(
        &mut self,
        width: u32,
        height: u32,
        fill: impl FnOnce(&mut [u8]),
    ) -> Result<(u32, u32), GpuError> {
        if self.atlas_size == 1 {
            self.reset_atlas(INITIAL_ATLAS);
        }
        let (cell_width, cell_height) = (width + 2, height + 2);
        if self.cursor.0 + cell_width > self.atlas_size {
            self.cursor.0 = 0;
            self.cursor.1 += self.cursor.2;
            self.cursor.2 = 0;
        }
        if self.cursor.1 + cell_height > self.atlas_size || cell_width > self.atlas_size {
            return Err(GpuError(
                "glyph atlas capacity exceeded in one frame".into(),
            ));
        }
        let mut rgba = vec![0; (cell_width * cell_height * 4) as usize];
        fill(&mut rgba);
        let atlas = self.atlas.clone();
        self.write_texels(
            &atlas,
            (self.cursor.0, self.cursor.1, cell_width, cell_height),
            &mut rgba,
        );
        let origin = (self.cursor.0 + 1, self.cursor.1 + 1);
        self.cursor.0 += cell_width;
        self.cursor.2 = self.cursor.2.max(cell_height);
        Ok(origin)
    }
    /// Present the retained target. Use `present_with_status` when scheduling retries.
    pub fn present(&mut self) -> Result<(), GpuError> {
        self.present_with_status().map(|_| ())
    }
    /// Present without discarding whether native acquisition skipped this frame.
    pub fn present_with_status(&mut self) -> Result<PresentationStatus, GpuError> {
        self.present_with_notify(|| {})
    }
    /// The copies bringing the current surface up to date from the one shown
    /// (`buffers[shown]`): the changes since it was last shown, less what `regions`
    /// repaint and `copies` cover this frame, then the scroll `copies`.
    #[cfg(own_surfaces)]
    fn catch_up_draws(
        &mut self,
        shown: usize,
        copies: &[ScrollCopy],
        regions: &[(Rect, Scissor)],
    ) -> Option<(wgpu::BindGroup, Vec<ScrollCopy>)> {
        let mut missing = self
            .layer_present
            .as_mut()
            .map(|present| std::mem::take(&mut present.catch_up))
            .unwrap_or_default();
        let mut rest = Vec::new();
        // Whatever this frame repaints or copies over needs nothing first.
        let cuts = regions
            .iter()
            .map(|(_, s)| *s)
            .chain(copies.iter().map(|(s, _)| *s));
        for cut in cuts {
            for rect in missing.drain(..) {
                scissor_minus(rect, cut, &mut rest);
            }
            std::mem::swap(&mut missing, &mut rest);
        }
        // Frames often change the same places: draw each pixel once where
        // one rectangle holds another.
        missing
            .sort_unstable_by_key(|&(_, _, w, h)| std::cmp::Reverse(u64::from(w) * u64::from(h)));
        let mut kept: Vec<Scissor> = Vec::with_capacity(missing.len());
        for rect in missing {
            if !kept.iter().any(|&outer| scissor_holds(outer, rect)) {
                kept.push(rect);
            }
        }
        if kept.is_empty() && copies.is_empty() {
            return None;
        }
        let pipeline = self.copy_offset.get_or_insert_with(|| copy_offset_pipeline(&self.device));
        // Made once per surface: it is the source every other frame.
        let source = &self.layer_present.as_ref()?.buffers[shown].0;
        let bind = source
            .copy_source
            .get_or_init(|| {
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("shifted copy source"),
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&source.view),
                    }],
                })
            })
            .clone();
        let draws = kept
            .into_iter()
            .map(|rect| (rect, (0, 0)))
            .chain(copies.iter().copied())
            .collect();
        Some((bind, draws))
    }
    /// Make a surface the retained target for the frame about to draw,
    /// unless one is: one the window server is done with, with the regions it
    /// lacks of the last frame queued to copy from the shown surface (none
    /// when `whole`: the frame repaints everything).
    #[cfg(target_os = "macos")]
    fn begin_layer_frame(&mut self, whole: bool) -> Result<(), GpuError> {
        let (width, height) = (self.width, self.height);
        let Some(present) = self.layer_present.as_mut() else {
            return Ok(());
        };
        if present.current.is_some() {
            return Ok(());
        }
        if present
            .buffers
            .iter()
            .any(|(b, _)| (b.texture.width(), b.texture.height()) != (width, height))
        {
            // Resized: the layer keeps showing the old surface until the next.
            present.buffers.clear();
            present.shown = None;
            present.history.clear();
        }
        // Certainly free: not the latest, no use beyond the layer's own
        // record of it, and no direct Metal write still running on it. The
        // most recent of them holds the frame nearest this one.
        let idle = |present: &LayerPresent| -> Vec<usize> {
            let mut idle: Vec<usize> = (0..present.buffers.len())
                .filter(|&i| {
                    Some(i) != present.shown
                        && present.buffers[i].0.surface.use_count() <= 1
                        && !present.buffers[i].0.gpu_busy()
                })
                .collect();
            idle.sort_by_key(|&i| std::cmp::Reverse(present.buffers[i].1));
            idle
        };
        let budget = if present.full_rate { LAYER_BUFFERS } else { 2 };
        let mut free = idle(present);
        // Slower again: the third surface goes once free.
        if present.buffers.len() > budget
            && free.len() > 1
            && let Some(&spare) = free.last()
        {
            present.buffers.remove(spare);
            if let Some(shown) = &mut present.shown
                && *shown > spare
            {
                *shown -= 1;
            }
            free = idle(present);
        }
        // None: ask the layer which it no longer shows nor queues (it holds a
        // surface a while after showing the next; that one is free).
        let pick = |present: &LayerPresent| {
            let busy = present.busy();
            (0..present.buffers.len())
                .filter(|&i| {
                    Some(i) != present.shown && !busy[i] && !present.buffers[i].0.gpu_busy()
                })
                .max_by_key(|&i| present.buffers[i].1)
        };
        let mut index = free.first().copied().or_else(|| pick(present));
        // Input bursts can outpace a double-buffered overlay too. Borrow
        // the third slot until two surfaces are idle again.
        if index.is_none() && present.buffers.len() < LAYER_BUFFERS {
            present.buffers.push((
                layer_present::Buffer::new(&self.device, width, height)?,
                None,
            ));
            index = Some(present.buffers.len() - 1);
            present_log::log(|| {
                format!(
                    "new-surface count={} budget={budget}",
                    present.buffers.len()
                )
            });
        }
        // Even the third surface is queued (video playback). As on
        // resize, let the compositor retain the old surface and start with
        // an empty one. Never sleep on the event thread or draw into a
        // busy surface. Keep the shown slot as the catch-up source.
        let index = match index {
            Some(index) => index,
            None => {
                let oldest = (0..present.buffers.len())
                    .filter(|&i| Some(i) != present.shown)
                    .min_by_key(|&i| present.buffers[i].1)
                    .expect("more than one surface");
                present.buffers[oldest] = (
                    layer_present::Buffer::new(&self.device, width, height)?,
                    None,
                );
                // Drop the backed-up video queue at this handoff. The
                // old displayed id no longer names a slot, so a following
                // frame could otherwise mistake queued surfaces for idle.
                present.plain_until = Some(std::time::Instant::now() + VIDEO_LINGER);
                present_log::log(|| format!("{} replaced busy surface {oldest}", present.plane()));
                oldest
            }
        };
        let held = present.buffers[index].1;
        let latest = present.shown.and_then(|shown| present.buffers[shown].1);
        present.catch_up = present.catch_up_for(index, whole, width, height);
        // How many areas the surface copies from the one shown before the
        // frame draws (`catch_up_draws` takes them as it renders).
        present_log::log(|| {
            format!(
                "{} draw whole={whole} held={held:?} latest={latest:?} catch_up={}",
                present.plane(),
                present.catch_up.len()
            )
        });
        let buffer = &present.buffers[index].0;
        buffer.wait_gpu();
        self.target = buffer.texture.clone();
        self.view = buffer.view.clone();
        present.current = Some(index);
        Ok(())
    }
    /// Submit any pending wgpu layer command encoder ahead of `present_layer`
    /// so base and overlay layers execute concurrently on the GPU before
    /// pacing and synchronization. Direct Metal frames are already committed
    /// during `render`.
    #[cfg(target_os = "macos")]
    pub fn submit_layer_frame(&mut self) {
        if let Some(present) = self.layer_present.as_mut()
            && !present.strips.is_empty()
        {
            let mut encoders = Vec::new();
            for (i, strip) in present.strips.iter_mut().enumerate() {
                if strip.current.is_some()
                    && strip.metal_inflight.is_none()
                    && strip.pending_submission.is_none()
                    && let Some(enc) = strip.pending_encoder.take()
                {
                    encoders.push((i, enc));
                }
            }
            if !encoders.is_empty() {
                for (i, enc) in encoders {
                    let submission = self.queue.submit([enc.finish()]);
                    self.layer_present.as_mut().unwrap().strips[i].pending_submission =
                        Some(submission);
                }
                self.belt.get_mut().recall();
                self.submitted();
                if let Some(mapped) = self.mapped.as_mut() {
                    mapped.get_mut().submitted();
                }
            }
            return;
        }
        if self
            .layer_present
            .as_ref()
            .is_none_or(|present| present.current.is_none())
        {
            return;
        }
        if self.metal_inflight.borrow().is_some() || self.pending_submission.borrow().is_some() {
            return;
        }
        let Some(encoder) = self.pending.get_mut().take() else {
            return;
        };
        let submission = self.queue.submit([encoder.finish()]);
        self.belt.get_mut().recall();
        self.submitted();
        if let Some(mapped) = self.mapped.as_mut() {
            mapped.get_mut().submitted();
        }
        *self.pending_submission.get_mut() = Some(submission);
    }
    /// Show the retained frame (the current surface) through the layer.
    #[cfg(target_os = "macos")]
    fn present_layer(
        &mut self,
        before_present: impl FnOnce(),
    ) -> Result<PresentationStatus, GpuError> {
        let mut present = self.layer_present.take().expect("layer presenting");
        if present.layer.is_none()
            && let Some(host) = &present.host
        {
            present.layer = Some(layer_present::Layer::attach(host));
        }
        if present.layer.is_none() {
            let surface = self.surface.as_ref().expect("a window surface");
            // SAFETY: Only the surface's layer is used; nothing destroys it.
            let hal = unsafe { surface.as_hal::<wgpu::hal::api::Metal>() }
                .ok_or_else(|| GpuError("not a Metal surface".into()))?;
            present.layer = Some(layer_present::Layer::attach(&hal.render_layer().lock()));
        }
        if !present.strips.is_empty() {
            let any_drawn = present.strips.iter().any(|s| s.current.is_some());
            if !any_drawn && present.buffers.is_empty() {
                self.layer_present = Some(present);
                return Ok(PresentationStatus::Presented);
            }
            let mut submissions: Vec<Option<wgpu::SubmissionIndex>> =
                vec![None; present.strips.len()];
            let mut submitted_any = false;
            for (i, strip) in present.strips.iter_mut().enumerate() {
                if strip.current.is_none() {
                    continue;
                }
                if strip.metal_inflight.is_some() {
                    continue;
                }
                if let Some(sub) = strip.pending_submission.take() {
                    submissions[i] = Some(sub);
                } else if let Some(enc) = strip.pending_encoder.take() {
                    submissions[i] = Some(self.queue.submit([enc.finish()]));
                    submitted_any = true;
                }
            }
            if submitted_any {
                self.belt.get_mut().recall();
                self.submitted();
                if let Some(mapped) = self.mapped.as_mut() {
                    mapped.get_mut().submitted();
                }
            }
            before_present();
            for (i, strip) in present.strips.iter_mut().enumerate() {
                let Some(index) = strip.current.take() else {
                    continue;
                };
                if let Some(cmd) = strip.metal_inflight.take() {
                    *self.metal_inflight.borrow_mut() = Some(cmd);
                }
                let scheduled_cmd = self.wait_submission(submissions[i].take(), strip.frame);
                if let Some(cmd) = scheduled_cmd {
                    *strip.buffers[index].0.inflight.borrow_mut() = Some(cmd);
                }
                strip.presented(index);
            }
            // Release any prior full-window buffers now that all strip tiles are ready to swap in.
            if !present.buffers.is_empty() {
                present.buffers.clear();
                present.shown = None;
                present.current = None;
                present.history.clear();
                self.target = texture(&self.device, 1, 1, 1, "retained output placeholder");
                self.view = self.target.create_view(&Default::default());
                self.target_copy_bind = None;
            }
            let opaque = self.background.3 == 255;
            let layer = present.layer.as_mut().expect("attached above");
            let shown_tiles: Vec<((u32, u32, u32, u32), &layer_present::Buffer)> = present
                .strips
                .iter()
                .filter_map(|s| s.shown.map(|idx| (s.px, &s.buffers[idx].0)))
                .collect();
            layer.show_strips(self.width, self.height, &shown_tiles, opaque);
            let keep_ids: Vec<u32> = present
                .strips
                .iter()
                .flat_map(|s| s.buffers.iter().map(|(b, _)| b.surface.id()))
                .collect();
            layer.keep(keep_ids.into_iter());
            self.layer_present = Some(present);
            return Ok(PresentationStatus::Presented);
        }
        let Some(index) = present.current.take() else {
            // Nothing drawn since: the shown frame stands.
            self.layer_present = Some(present);
            return Ok(PresentationStatus::Presented);
        };
        // Direct Metal frames are already committed; wgpu frames may have been
        // submitted ahead via `submit_layer_frame` (base + overlay concurrency).
        let direct = self.metal_inflight.borrow().is_some();
        let submission = if direct {
            None
        } else if let Some(submission) = self.pending_submission.get_mut().take() {
            Some(submission)
        } else {
            let encoder = self
                .pending
                .get_mut()
                .take()
                .unwrap_or_else(|| self.device.create_command_encoder(&Default::default()));
            let submission = self.queue.submit([encoder.finish()]);
            self.belt.get_mut().recall();
            self.submitted();
            if let Some(mapped) = self.mapped.as_mut() {
                mapped.get_mut().submitted();
            }
            Some(submission)
        };
        // A window's first frame that no one sees (`first_frame_unseen`) is
        // handed over without waiting for the GPU: the next frame's wait
        // covers it.
        let unwaited = present.frame < UNSEEN_FRAMES
            && FRAMES_UNSEEN.load(std::sync::atomic::Ordering::Relaxed);
        let scheduled_cmd = if !*WAIT_OVERLAPS_PACING && !unwaited {
            self.wait_submission(submission.clone(), present.frame)
        } else {
            None
        };
        let paced_at = std::time::Instant::now();
        before_present();
        let gpu_waited_at = std::time::Instant::now();
        let scheduled_cmd = if unwaited {
            let cmd = self.metal_inflight.borrow_mut().take();
            if let Some(buffer) = &cmd {
                self.metal_submitted.borrow_mut().push_back(buffer.clone());
            }
            cmd
        } else if *WAIT_OVERLAPS_PACING {
            self.wait_submission(submission, present.frame)
        } else {
            scheduled_cmd
        };
        if let Some(cmd) = scheduled_cmd {
            *present.buffers[index].0.inflight.borrow_mut() = Some(cmd);
        }
        present_log::log(|| {
            format!(
                "present frame={} pacing {:.2} ms gpu-wait {:.2} ms",
                present.frame + 1,
                gpu_waited_at.duration_since(paced_at).as_secs_f64() * 1e3,
                gpu_waited_at.elapsed().as_secs_f64() * 1e3
            )
        });
        let plane = present.plane();
        let opaque = self.background.3 == 255;
        let plain = present
            .resized_at
            .is_some_and(|at| at.elapsed() < RESIZE_SETTLE)
            || present.plain_only
            // Every frame is a tile of the plain layer, at the display's
            // full rate too (`layer_present::Layer`), unless the video
            // layer is asked for (`ZGX_PRESENT_VIDEO`).
            || !*VIDEO_AT_FULL_RATE
            // With the video layer: slower frames than the display's (a
            // 30 fps shimmer, a clock) are still the plain layer's, as the
            // video layer queues frames on threads of its own, a cost worth
            // paying only for a full rate. It stays a second after one, so
            // a pause in a scroll does not drop and rebuild it.
            || (!present.full_rate
                && present
                    .video_until
                    .is_none_or(|until| std::time::Instant::now() >= until))
            || present.with_natives
            || present
                .plain_until
                .is_some_and(|until| std::time::Instant::now() < until);
        present_log::log(|| {
            format!(
                "{} present frame={} index={index} held={:?} path={} full_rate={} opaque={opaque}",
                plane,
                present.frame + 1,
                present.buffers[index].1,
                if plain { "plain" } else { "show" },
                present.full_rate,
            )
        });
        let layer = present.layer.as_mut().expect("attached above");
        let buffer = &present.buffers[index].0;
        if plain {
            layer.show_plain(buffer, opaque);
        } else {
            layer.show(buffer, opaque, present.full_rate);
        }
        layer.keep(
            present
                .buffers
                .iter()
                .map(|(buffer, _)| buffer.surface.id()),
        );
        present.presented(index);
        self.layer_present = Some(present);
        Ok(PresentationStatus::Presented)
    }
    /// Synchronize the frame's submission ahead of handing its IOSurface to
    /// Core Animation. Direct Metal frames only need `waitUntilScheduled()` so
    /// the kernel attaches the IOSurface write fence before `CATransaction`
    /// commits — WindowServer waits on that fence in hardware without stalling
    /// the main thread on `waitUntilCompleted()`. Per-slot `MappedRing` and
    /// `LayerPresent::Buffer` tracking prevent premature buffer reuse, and
    /// `metal_submitted` bounds in-flight depth to at most 2 frames.
    #[cfg(target_os = "macos")]
    fn wait_submission(
        &mut self,
        submission: Option<wgpu::SubmissionIndex>,
        frame: u64,
    ) -> Option<metal_frame::CommandBuffer> {
        if let Some(submission) = submission {
            let _ = self.device.poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            });
            None
        } else {
            use objc2_metal::MTLCommandBuffer;
            let cmd = self.metal_inflight.borrow_mut().take();
            if let Some(buffer) = &cmd {
                buffer.waitUntilScheduled();
                let mut submitted = self.metal_submitted.borrow_mut();
                submitted.push_back(buffer.clone());
                drop(submitted);
                self.poll_direct_completed();
                // Bound GPU pipelining to at most 2 in-flight direct frames so
                // heavy frames apply backpressure without queuing latency.
                let mut submitted = self.metal_submitted.borrow_mut();
                while submitted.len() > 2 {
                    if let Some(oldest) = submitted.pop_front() {
                        drop(submitted);
                        oldest.waitUntilCompleted();
                        let ran = oldest.GPUEndTime() - oldest.GPUStartTime();
                        if ran > 0. {
                            self.gpu_time
                                .set(Some(std::time::Duration::from_secs_f64(ran)));
                        }
                        if let Some(mapped) = &self.mapped {
                            mapped.borrow_mut().poll_metal();
                        }
                        submitted = self.metal_submitted.borrow_mut();
                    }
                }
            }
            // wgpu still frees what was dropped once its own work is done.
            if frame.is_multiple_of(64) {
                let _ = self.device.poll(wgpu::PollType::Poll);
            }
            cmd
        }
    }
    /// Make the swap chain's current buffer the retained target for the
    /// frame about to draw, unless one is: once the compositor lets a frame
    /// start (the swap chain's waitable), with the regions it lacks of the
    /// last frame queued to copy from the shown buffer (none when `whole`).
    #[cfg(windows)]
    fn begin_layer_frame(&mut self, whole: bool) -> Result<(), GpuError> {
        // No swap chain: it went with its device as the window resized
        // (`resize`), or couldn't be made again. A new renderer makes one.
        let gone = || GpuError::device_lost("the window's swap chain is gone");
        let (width, height) = (self.width, self.height);
        if !self.background_matched {
            self.match_background()?;
        }
        let Some(present) = self.layer_present.as_ref() else {
            return Ok(());
        };
        if present.current.is_some() {
            return Ok(());
        }
        if present
            .buffers
            .first()
            .is_none_or(|(b, _)| (b.texture.width(), b.texture.height()) != (width, height))
        {
            // Made or resized: buffers of the window's size. The target may
            // be one of the old ones; it lets go first.
            self.target = texture(&self.device, 1, 1, 1, "retained output placeholder");
            self.view = self.target.create_view(&Default::default());
            self.target_copy_bind = None;
            let present = self.layer_present.as_mut().expect("presenting");
            let mut chain = present.chain.take().ok_or_else(gone)?;
            present.watch.forget();
            chain.release(present.buffers.drain(..).map(|(buffer, _)| buffer));
            present.shown = None;
            present.history.clear();
            if chain.buffers_made() {
                chain = chain.resized(width, height)?;
            }
            let chain = present.chain.insert(chain);
            present.buffers = chain
                .buffers(&self.device, width, height)?
                .into_iter()
                .map(|buffer| (buffer, None))
                .collect();
        }
        let present = self.layer_present.as_mut().expect("presenting");
        let chain = present.chain.as_ref().ok_or_else(gone)?;
        let started = std::time::Instant::now();
        let ready = chain.wait(1000);
        let index = chain.current();
        if !ready || started.elapsed().as_micros() > 500 {
            present_log::log(|| {
                format!(
                    "dxgi acquire index={index} waited_us={} ready={ready}",
                    started.elapsed().as_micros()
                )
            });
        }
        let (buffer, held) = &present.buffers[index];
        present
            .watch
            .back(&self.device, &self.queue, &buffer.texture, index, *held);
        present.catch_up = present.catch_up_for(index, whole, width, height);
        present_log::log(|| {
            format!(
                "dxgi draw whole={whole} held={:?} catch_up={}",
                present.buffers[index].1,
                present.catch_up.len()
            )
        });
        let buffer = &present.buffers[index].0;
        self.target = buffer.texture.clone();
        self.view = buffer.view.clone();
        present.current = Some(index);
        Ok(())
    }
    /// Whether this renderer presents through its own retained DXGI flip
    /// swap chain on Windows and has already presented at least one frame.
    #[cfg(windows)]
    pub fn has_retained_swap_chain(&self) -> bool {
        self.layer_present
            .as_ref()
            .is_some_and(|present| present.chain.is_some() && present.shown.is_some())
    }
    /// Whether the window still can't be seen, asked of its swap chain
    /// without presenting. None when it can't be asked (no swap chain of its
    /// own, or the test failed): draw a frame to find out.
    #[cfg(windows)]
    pub fn presentation_occluded(&self) -> Option<bool> {
        self.layer_present.as_ref()?.chain.as_ref()?.occluded()
    }
    /// Whether the window still can't be seen. None: draw a frame to find out.
    #[cfg(not(windows))]
    pub fn presentation_occluded(&self) -> Option<bool> {
        None
    }
    /// Windows, a swap chain of its own: presents made while the window
    /// could be seen and how long since the first, while the compositor has
    /// shown none of them. None once one has shown, or elsewhere.
    pub fn presents_never_shown(&mut self) -> Option<(u32, std::time::Duration)> {
        #[cfg(windows)]
        return self.layer_present.as_mut()?.chain.as_mut()?.never_shown();
        #[cfg(not(windows))]
        None
    }
    /// Windows: presenting through a swap chain of its own while a driver's
    /// filter draws into what is presented (`dxgi_present::filtered`), which
    /// would filter the retained frame over and over. A renderer made now
    /// presents through wgpu's instead.
    pub fn presents_filtered(&self) -> bool {
        #[cfg(windows)]
        return self.layer_present.is_some() && dxgi_present::filtered();
        #[cfg(not(windows))]
        false
    }
    /// Show the retained frame (the swap chain's current buffer), the
    /// regions it changed as the present's dirty rectangles.
    #[cfg(windows)]
    fn present_layer(
        &mut self,
        before_present: impl FnOnce(),
    ) -> Result<PresentationStatus, GpuError> {
        let Some(index) = self
            .layer_present
            .as_mut()
            .and_then(|present| present.current.take())
        else {
            // Nothing drawn since: the shown frame stands.
            return Ok(PresentationStatus::Presented);
        };
        let mut encoder = self
            .pending
            .get_mut()
            .take()
            .unwrap_or_else(|| self.device.create_command_encoder(&Default::default()));
        {
            let present = self.layer_present.as_mut().expect("presenting");
            let texture = &present.buffers[index].0.texture;
            present.watch.given(
                &self.device,
                &mut encoder,
                texture,
                index,
                present.frame + 1,
            );
            // Presented, a buffer is in the common state the compositor reads.
            encoder.transition_resources(
                std::iter::empty(),
                std::iter::once(wgpu::TextureTransition {
                    texture: &present.buffers[index].0.texture,
                    selector: None,
                    state: wgpu::TextureUses::PRESENT,
                }),
            );
        }
        self.queue.submit([encoder.finish()]);
        self.belt.get_mut().recall();
        self.submitted();
        if let Some(mapped) = self.mapped.as_mut() {
            mapped.get_mut().submitted();
        }
        before_present();
        let present = self.layer_present.as_mut().expect("presenting");
        present_log::log(|| {
            format!(
                "dxgi present frame={} index={index} held={:?} dirty={}",
                present.frame + 1,
                present.buffers[index].1,
                present.changed.len()
            )
        });
        let chain = present.chain.as_mut().expect("a swap chain");
        let seen = chain.present(&present.changed)?;
        if chain.current() == index {
            present_log::log(|| format!("dxgi present index={index} didn't flip (seen={seen})"));
        }
        self.dxgi_stats.presented_chain(chain.swap_chain());
        // The buffer holds the frame either way: the swap chain's index says
        // which the next draws into.
        present.presented(index);
        Ok(if seen {
            PresentationStatus::Presented
        } else {
            PresentationStatus::Occluded
        })
    }
    /// Whether a frame drawn into the renderer's own surfaces waits to be
    /// presented (`present` then shows it; without one it does nothing).
    #[cfg(target_os = "macos")]
    pub fn frame_pending(&self) -> bool {
        self.layer_present
            .as_ref()
            .is_some_and(|present| present.current.is_some())
    }
    /// The frame its layer shows (a popup window's), for an image of it (a
    /// drag image): width and height in pixels, then premultiplied BGRA rows.
    /// Waits for the GPU to finish it.
    #[cfg(target_os = "macos")]
    pub fn shown_pixels(&self) -> Option<(u32, u32, Vec<u8>)> {
        let frame = self.shown_frame()?;
        // Direct frames are waited for before they are shown; wgpu's here.
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        frame.read(0, 0, u32::MAX, u32::MAX)
    }
    /// The surface its layer shows now, to read a region of later
    /// (`ShownFrame::read`): what the window last showed. Holding it keeps
    /// only that surface, which the renderer does not draw into while it is
    /// shown; take a new one after each frame.
    #[cfg(target_os = "macos")]
    pub fn shown_frame(&self) -> Option<ShownFrame> {
        let present = self.layer_present.as_ref()?;
        if !present.strips.is_empty() {
            let tiles = present
                .strips
                .iter()
                .filter_map(|strip| {
                    let (buffer, _) = strip.buffers.get(strip.shown?)?;
                    let inflight = if buffer.gpu_busy() {
                        buffer.inflight.borrow().clone()
                    } else {
                        None
                    };
                    Some((strip.px.0, strip.px.1, buffer.surface.clone(), inflight))
                })
                .collect();
            return Some(ShownFrame {
                kind: ShownKind::Strips {
                    width: self.width,
                    height: self.height,
                    tiles,
                },
            });
        }
        let (buffer, _) = present.buffers.get(present.shown?)?;
        let inflight = if buffer.gpu_busy() {
            buffer.inflight.borrow().clone()
        } else {
            None
        };
        Some(ShownFrame {
            kind: ShownKind::Single {
                surface: buffer.surface.clone(),
                inflight,
            },
        })
    }
    /// How long the GPU took to run the frame last presented, when it was
    /// encoded with Metal directly: the frame's own work, plus however long
    /// other work on the GPU (the window server's compositing, other apps)
    /// held it up. Taken: `None` until another such frame presents.
    #[cfg(target_os = "macos")]
    pub fn take_gpu_time(&mut self) -> Option<std::time::Duration> {
        self.poll_direct_completed();
        self.gpu_time.take()
    }
    /// Whether frames come at the display's full rate (animating or
    /// scrolling). On macOS they may keep a third surface, when the window
    /// server still holds both others as the next frame starts (with
    /// `ZGX_PRESENT_VIDEO`, the video layer's queue does); slower frames make
    /// do with two. Elsewhere ignored.
    pub fn set_full_rate(&mut self, #[allow(unused)] full: bool) {
        #[cfg(target_os = "macos")]
        if let Some(present) = &mut self.layer_present {
            if present.full_rate && !full {
                present.video_until = Some(std::time::Instant::now() + VIDEO_LINGER);
            } else if full {
                present.video_until = None;
            }
            present.full_rate = full;
        }
    }
    /// Encode plain frames with Metal directly (the default on macOS) or
    /// always through wgpu: for comparing the two. Elsewhere ignored.
    #[doc(hidden)]
    pub fn set_direct_metal(&mut self, #[allow(unused)] enabled: bool) {
        #[cfg(target_os = "macos")]
        {
            self.finish_all_direct();
            self.flush_pending();
            self.metal_frame = if enabled {
                Default::default()
            } else {
                std::cell::OnceCell::from(None)
            };
        }
    }
    /// Notify the native host immediately before committing an acquired frame.
    /// Skipped acquisition never invokes the callback, so Wayland hosts do not
    /// wait for a frame callback on a surface commit that never happened.
    pub fn present_with_notify(
        &mut self,
        before_present: impl FnOnce(),
    ) -> Result<PresentationStatus, GpuError> {
        let status = {
            let _span = zgx::profile::span(zgx::profile::Phase::Present);
            self.present_frame(before_present)
        };
        // The frame is done once shown (see `render`).
        if self.presents() {
            zgx::profile::frame();
        }
        match &status {
            Ok(PresentationStatus::Presented) => diagnostics::presented(true),
            Ok(PresentationStatus::Occluded) => diagnostics::presented(false),
            Ok(_) => {}
            Err(error) => diagnostics::failed(&error.0),
        }
        status.map_err(|error| {
            // A surface of its own whose present failed holds a frame no
            // record says it does: the next is drawn whole.
            #[cfg(own_surfaces)]
            if self.layer_present.is_some() {
                self.fresh = true;
            }
            self.failed(error)
        })
    }
    /// A frame that failed with `error`. A frame left part drawn in a surface
    /// of its own (its regions counted as changed and its catch-up taken,
    /// `render_flat`) is drawn whole next. A lost device is reported as one
    /// even before wgpu's callback says so: a removal (a driver timeout)
    /// shows first as some other failure, which would close the app.
    fn failed(&mut self, error: GpuError) -> GpuError {
        #[cfg(own_surfaces)]
        if self
            .layer_present
            .as_ref()
            .is_some_and(|present| present.current.is_some())
        {
            self.fresh = true;
        }
        if error.is_device_lost() {
            return error;
        }
        if let Some(reason) = self.context.lost() {
            return GpuError::device_lost(&format!("{reason} ({})", error.0));
        }
        #[cfg(windows)]
        if let Some(reason) = dxgi_present::removed(&self.device) {
            return GpuError::device_lost(&format!("{reason} ({})", error.0));
        }
        error
    }
    fn present_frame(
        &mut self,
        before_present: impl FnOnce(),
    ) -> Result<PresentationStatus, GpuError> {
        if let Some(reason) = self.context.lost() {
            return Err(GpuError::device_lost(&reason));
        }
        #[cfg(own_surfaces)]
        if self.layer_present.is_some() {
            return self.present_layer(before_present);
        }
        if self.surface.is_none() {
            return Ok(PresentationStatus::Offscreen);
        }
        let frame = match surface::acquire(self)? {
            surface::Acquired::Frame(frame) => frame,
            surface::Acquired::Skipped(status) => {
                // The retained target must still be complete for the retry.
                self.flush_pending();
                return Ok(status);
            }
        };
        let mut encoder = self
            .pending
            .get_mut()
            .take()
            .unwrap_or_else(|| self.device.create_command_encoder(&Default::default()));
        if let Some(deferred) = self.deferred.get_mut().take() {
            let format = self
                .single_pass_format
                .expect("deferred only with a view format");
            let raw = frame.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(format),
                ..Default::default()
            });
            self.present_single_pass(&mut encoder, &deferred, &raw, format);
        } else if self.copy_present {
            encoder.copy_texture_to_texture(
                self.target.as_image_copy(),
                frame.texture.as_image_copy(),
                self.target.size(),
            );
        } else {
            let view = frame.texture.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(self.blit.as_ref().unwrap());
            pass.set_bind_group(0, self.blit_bind.as_ref().unwrap(), &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        self.belt.get_mut().recall();
        self.submitted();
        if let Some(mapped) = self.mapped.as_mut() {
            mapped.get_mut().submitted();
        }
        before_present();
        frame.present();
        #[cfg(windows)]
        if let Some(surface) = &self.surface {
            self.dxgi_stats.presented(surface);
        }
        // Transactional presents block on scheduling; keep them to resizes.
        #[cfg(target_os = "macos")]
        self.set_transaction_present(false);
        #[cfg(target_os = "macos")]
        if self
            .wide_until
            .is_some_and(|until| std::time::Instant::now() >= until)
        {
            self.narrow_drawables();
            // Free the third drawable now rather than when the pool turns over.
            self.release_drawables();
        }
        Ok(PresentationStatus::Presented)
    }
    /// Release memory that only animation needs: filter scratch textures,
    /// idle vertex buffers and, on macOS, Core Animation's pool of window-sized
    /// drawables (two of three, ~13 MB each at 5K). The window keeps showing
    /// its last frame; the next frame recreates whatever it uses. Call when a
    /// window has stopped presenting for a while.
    pub fn trim(&mut self) {
        present_log::log(|| {
            #[cfg(target_os = "macos")]
            let plane = self.layer_present.as_ref().map_or("none", |p| p.plane());
            #[cfg(not(target_os = "macos"))]
            let plane = "none";
            format!("{plane} trim")
        });
        #[cfg(target_os = "macos")]
        self.finish_all_direct();
        self.flush_pending();
        self.blur_scratch = None;
        self.backdrops.clear();
        // A frame's quads and draws: the next frame makes them again.
        self.frame_quads = Vec::new();
        self.frame_points = Vec::new();
        self.frame_draws = Vec::new();
        self.visible_glyphs = Vec::new();
        self.frame_peaks = (0, 0);
        // Effect slots draw again from their layers when next damaged.
        self.effects = None;
        self.images.remove(&effects::EFFECT_ATLAS);
        self.spare = None;
        self.layers.retain(|_, cache| !cache.parked);
        // Shrink peak vertex buffer and reset staging belt so Intel/AMD/NVIDIA
        // GPUs do not permanently pin peak staging/vertex VRAM.
        if self.vertices.size() > 64 * 1024 {
            self.vertices = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("retained frame vertices"),
                size: 4096,
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            });
            if self.mapped.is_none() {
                self.vertex_capacity = 4096;
            }
        }
        self.belt = RefCell::new(wgpu::util::StagingBelt::new(
            self.device.clone(),
            256 * 1024,
        ));
        // Idle: only the shown surface is needed; the next frame makes another.
        #[cfg(target_os = "macos")]
        if let Some(present) = &mut self.layer_present {
            if !present.strips.is_empty() {
                let mut keep_ids = Vec::with_capacity(present.strips.len());
                for strip in &mut present.strips {
                    if strip.current.is_none()
                        && let Some(shown) = strip.shown
                    {
                        let kept = strip.buffers.swap_remove(shown);
                        strip.buffers = vec![kept];
                        strip.shown = Some(0);
                    }
                    for (buf, _) in &strip.buffers {
                        keep_ids.push(buf.surface.id());
                    }
                }
                if let Some(layer) = &mut present.layer {
                    layer.keep(keep_ids.into_iter());
                }
                self.target = texture(&self.device, 1, 1, 1, "retained output placeholder");
                self.view = self.target.create_view(&Default::default());
                self.target_copy_bind = None;
            } else if present.current.is_none()
                && let Some(shown) = present.shown
            {
                let kept = present.buffers.swap_remove(shown);
                present.buffers = vec![kept];
                present.shown = Some(0);
                if let Some(layer) = &mut present.layer {
                    layer.rest(&present.buffers[0].0);
                    layer.keep(std::iter::once(present.buffers[0].0.surface.id()));
                }
            }
        }
        // Poll before `mapped.trim()` so completed GPU callbacks mark the last
        // `MappedRing` slot droppable, and poll again after dropping transient
        // resources so wgpu-core releases D3D12/Vulkan/Metal heaps at idle.
        let _ = self.device.poll(wgpu::PollType::Poll);
        if let Some(mapped) = &mut self.mapped {
            let mapped = mapped.get_mut();
            mapped.trim();
            self.vertex_capacity = mapped.bytes();
        }
        let _ = self.device.poll(wgpu::PollType::Poll);
        // Word shapes kept for the next frame, and the table they peaked in
        // (streaming fills it): the next frame shapes what it needs again.
        self.fonts.borrow_mut().shape_run_cache = Default::default();
        // CPU glyph rasters are already uploaded to the GPU atlas; drop the
        // swash cache at idle (re-rasterized only if evicted from the atlas).
        self.swash = SwashCache::new();
        #[cfg(target_os = "macos")]
        {
            wgpu::hal::metal::purge_shared_libraries();
            metal_frame::purge_translate_cache();
            self.narrow_drawables();
            self.release_drawables();
            self.idle = true;
        }
    }
    /// Release all IOSurface backing buffers when an overlay plane is hidden:
    /// nothing displays the layer until it becomes live again (`repaint_all`).
    #[cfg(target_os = "macos")]
    pub fn drop_surfaces(&mut self) {
        // Already dropped on the live -> hidden transition. Subsequent
        // idle trims need neither a new placeholder texture nor a GPU poll.
        if self.layer_present.as_ref().is_none_or(|p| p.buffers.is_empty()) {
            return;
        }
        self.trim();
        if let Some(present) = &mut self.layer_present
            && present.current.is_none()
        {
            if let Some(layer) = &mut present.layer {
                layer.keep(std::iter::empty());
            }
            present.buffers.clear();
            present.shown = None;
            present.history.clear();
            present.catch_up.clear();
            self.target = texture(&self.device, 1, 1, 1, "retained output placeholder");
            self.view = self.target.create_view(&Default::default());
            self.target_copy_bind = None;
            self.fresh = true;
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
    }
    /// Release additional GPU memory when a window has been hidden, minimized,
    /// or occluded for a grace period: trims transient buffers plus drops the
    /// kept-frame cache, all isolated layer textures, and backdrop copies.
    pub fn trim_hidden(&mut self) {
        self.trim();
        self.kept = None;
        self.kept_upload = None;
        self.kept_ordered = 0;
        self.layers.clear();
        self.backdrops.clear();
        let _ = self.device.poll(wgpu::PollType::Poll);
    }
    /// Input arrived: if the window idled (`trim`) and has drawn nothing
    /// since, wake the GPU now with a trivial pass, committed without
    /// waiting, so the frame the input makes need not wait for it to wake.
    /// On macOS, unless `ZGX_GPU_WARM=0`; elsewhere nothing.
    #[doc(hidden)]
    pub fn warm_up(&mut self) {
        #[cfg(target_os = "macos")]
        if *WARM_AFTER_IDLE
            && std::mem::take(&mut self.idle)
            && let Some(Some(frame)) = self.metal_frame.get()
        {
            present_log::log(|| "warm".into());
            frame.warm();
            self.warms += 1;
        }
    }
    #[cfg(target_os = "macos")]
    fn release_drawables(&mut self) {
        let Some(surface) = &self.surface else {
            return;
        };
        // SAFETY: Only the surface's layer is used; nothing destroys it.
        let Some(hal) = (unsafe { surface.as_hal::<wgpu::hal::api::Metal>() }) else {
            return;
        };
        let layer = hal.render_layer().lock();
        // Changing drawableSize discards pooled drawables; restoring it at once
        // leaves the configuration and the displayed contents untouched.
        // SAFETY: `drawableSize` is a CGSize property of CAMetalLayer.
        unsafe {
            let size: objc2_core_foundation::CGSize = objc2::msg_send![&**layer, drawableSize];
            let nudged = objc2_core_foundation::CGSize::new(size.width, size.height + 1.);
            let _: () = objc2::msg_send![&**layer, setDrawableSize: nudged];
            let _: () = objc2::msg_send![&**layer, setDrawableSize: size];
        }
    }
    /// A resized layer holds its transactional drawable until the window
    /// server shows the new frame size, up to a second later. With two
    /// drawables the next frame waits that long for one (every step of a
    /// drag resize would stall): keep a third until resizing settles.
    #[cfg(target_os = "macos")]
    fn widen_drawables(&mut self) {
        // Each resize configures the surface, which restores two.
        self.set_drawable_count(3);
        self.wide_until = Some(std::time::Instant::now() + WIDE_DRAWABLES);
    }
    #[cfg(target_os = "macos")]
    fn narrow_drawables(&mut self) {
        if self.wide_until.take().is_some() {
            self.set_drawable_count(2);
        }
    }
    #[cfg(target_os = "macos")]
    fn set_drawable_count(&self, count: usize) {
        let Some(surface) = &self.surface else {
            return;
        };
        // SAFETY: Only the surface's layer is used; nothing destroys it.
        let Some(hal) = (unsafe { surface.as_hal::<wgpu::hal::api::Metal>() }) else {
            return;
        };
        let layer = hal.render_layer().lock();
        // SAFETY: `maximumDrawableCount` is an NSUInteger property of CAMetalLayer.
        let _: () = unsafe { objc2::msg_send![&**layer, setMaximumDrawableCount: count] };
    }
    #[cfg(target_os = "macos")]
    fn set_transaction_present(&mut self, enabled: bool) {
        if self.transaction_present == enabled {
            return;
        }
        let Some(surface) = &self.surface else {
            return;
        };
        // SAFETY: Only the surface's layer is used; nothing destroys it.
        let Some(hal) = (unsafe { surface.as_hal::<wgpu::hal::api::Metal>() }) else {
            return;
        };
        let layer = hal.render_layer().lock();
        // SAFETY: `presentsWithTransaction` is a BOOL property of CAMetalLayer.
        let _: () = unsafe { objc2::msg_send![&**layer, setPresentsWithTransaction: enabled] };
        self.transaction_present = enabled;
    }
    /// Frames whose damage was drawn in the same pass as presentation.
    /// Frames presented to the drawable alone, the retained target untouched.
    pub fn debug_direct_frames(&self) -> u64 {
        self.direct_frames
    }
    /// Frames drawn in one pass with their presentation.
    pub fn debug_single_pass_frames(&self) -> u64 {
        self.single_pass_frames
    }
    /// Frames encoded with Metal directly rather than through wgpu (macOS).
    pub fn debug_metal_frames(&self) -> u64 {
        self.metal_frames
    }
    /// Wait for any pending GPU work to complete, harvesting its timing.
    #[doc(hidden)]
    pub fn debug_finish(&self) {
        self.flush_pending();
    }
    /// Frames drawn through a stencil of their damage: none, as frames no
    /// longer draw so (kept for 0.1.0's callers).
    #[deprecated(
        since = "0.1.1",
        note = "frames no longer draw through a stencil: always 0"
    )]
    #[doc(hidden)]
    pub fn debug_stamped_frames(&self) -> u64 {
        0
    }
    /// Test hook kept for 0.1.0's callers: frames no longer draw through a
    /// stencil, so it does nothing.
    #[deprecated(
        since = "0.1.1",
        note = "frames no longer draw through a stencil: does nothing"
    )]
    #[doc(hidden)]
    pub fn debug_stencil(&mut self, _stencil: bool) {}
    /// Passes that woke the GPU for input after idling (`warm_up`).
    #[doc(hidden)]
    pub fn debug_warms(&self) -> u64 {
        self.warms
    }
    /// Test hook: a renderer presenting through surfaces of its own, as a
    /// window's does, into `host` (a layer of the caller's), without a
    /// window: `width` by `height` pixels.
    #[cfg(target_os = "macos")]
    #[doc(hidden)]
    pub fn debug_for_layer(
        host: objc2::rc::Retained<objc2_quartz_core::CALayer>,
        width: u32,
        height: u32,
    ) -> Result<Self, GpuError> {
        let context = GpuContext::new()?;
        let mut renderer = Self::create(None, width, height, &context)?;
        if renderer.info.backend != wgpu::Backend::Metal {
            return Err(GpuError(
                "layer presentation needs the Metal backend".into(),
            ));
        }
        renderer.layer_present = Some(LayerPresent {
            host: Some(host),
            plain_only: true,
            ..Default::default()
        });
        Ok(renderer)
    }
    /// Test hook: `debug_for_layer` into a layer of its own, shown nowhere.
    #[cfg(target_os = "macos")]
    #[doc(hidden)]
    pub fn debug_presenting(width: u32, height: u32) -> Result<Self, GpuError> {
        Self::debug_for_layer(objc2_quartz_core::CALayer::new(), width, height)
    }
    /// Test hook: draw plain quads with the basic shader, or every quad with
    /// the full shader.
    pub fn debug_split_shading(&mut self, split: bool) {
        self.split_shading = split;
    }
    /// Test hook: make quads for the lines of a text partly in its clip
    /// alone (the default), or for all of them.
    pub fn debug_cull_glyphs(&mut self, cull: bool) {
        self.cull_glyphs = cull;
    }
    /// Test hook: treat an offscreen `Bgra8Unorm` texture as the drawable, so
    /// single-pass presentation runs without a window.
    pub fn debug_enable_single_pass(&mut self) {
        self.single_pass_format = Some(wgpu::TextureFormat::Bgra8Unorm);
        self.present_unpremultiplies = !cfg!(target_os = "macos");
    }
    /// Test hook: present into a fresh offscreen drawable configured like a
    /// window (`Bgra8UnormSrgb`, non-opaque) and return its
    /// bytes in RGBA order. Single-pass renderers draw the pending frame
    /// through a non-sRGB view; others use the present blit, as on screen.
    pub fn debug_present_offscreen(&mut self) -> Result<Vec<u8>, GpuError> {
        let srgb = wgpu::TextureFormat::Bgra8UnormSrgb;
        let drawable = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen drawable"),
            size: wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: srgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[wgpu::TextureFormat::Bgra8Unorm],
        });
        let mut encoder = self
            .pending
            .get_mut()
            .take()
            .unwrap_or_else(|| self.device.create_command_encoder(&Default::default()));
        if let Some(frame) = self.deferred.get_mut().take() {
            let raw = drawable.create_view(&wgpu::TextureViewDescriptor {
                format: Some(wgpu::TextureFormat::Bgra8Unorm),
                ..Default::default()
            });
            self.present_single_pass(&mut encoder, &frame, &raw, wgpu::TextureFormat::Bgra8Unorm);
        } else {
            let pipeline = blit_pipeline(&self.device, srgb, !cfg!(target_os = "macos"));
            let bind = blit_group(&self.device, &pipeline, &self.view);
            let view = drawable.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        self.submitted();
        if let Some(mapped) = self.mapped.as_mut() {
            mapped.get_mut().submitted();
        }
        let mut pixels = self.read_texture(&drawable)?;
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(pixels)
    }
    /// The target's pixels, RGBA, a row at a time.
    pub fn readback(&self) -> Result<Vec<u8>, GpuError> {
        if let Some(reason) = self.context.lost() {
            return Err(GpuError::device_lost(&reason));
        }
        #[cfg(target_os = "macos")]
        self.finish_all_direct();
        self.flush_pending();
        self.read_texture(&self.target)
    }
    fn read_texture(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, GpuError> {
        let stride = (self.width * 4).div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(stride) * u64::from(self.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| GpuError(e.to_string()))?;
        rx.recv()
            .map_err(|e| GpuError(e.to_string()))?
            .map_err(|e| GpuError(e.to_string()))?;
        let mapped = buffer.get_mapped_range(..);
        let mut pixels = Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in mapped.chunks(stride as usize) {
            pixels.extend_from_slice(&row[..self.width as usize * 4]);
        }
        // Retained textures are BGRA (see `FORMAT`); callers read RGBA.
        if texture.format() == wgpu::TextureFormat::Bgra8Unorm {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        drop(mapped);
        buffer.unmap();
        Ok(pixels)
    }
}
/// The most bytes of image textures (and native surfaces) one frame may
/// show. A window's own snapshot swept off it over a capture of its page
/// is two window-sized pictures: on a 5K display's large window, about
/// 46 MB and 34 MB, which with the window's other images passed 64 MiB and
/// failed every frame of the sweep. Only what shows is kept.
const IMAGE_BUDGET: usize = 160 * 1024 * 1024;
/// The most texels one image's texture has: half the budget, so one image
/// never fills it alone (a larger one is drawn from a smaller texture,
/// `fit_texture`). A 6K display's whole-window snapshot (6016 by 3384) fits.
const MAX_IMAGE_TEXELS: usize = IMAGE_BUDGET / 2 / 4;
/// The smallest whole factor that shrinks `width` by `height` to fit a texture of at most `limit` a side and
/// `max_texels` in all (1: it fits).
fn fit_factor(width: u32, height: u32, limit: u32, max_texels: usize) -> u32 {
    let limit = limit.max(1);
    let fits = |factor: u32| {
        let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
        w <= limit && h <= limit && (w as usize) * (h as usize) <= max_texels.max(1)
    };
    if fits(1) {
        return 1;
    }
    let mut factor = width.max(height).div_ceil(limit).max(2);
    while !fits(factor) {
        factor += 1;
    }
    factor
}
/// The size `fit_texture` makes a `width` by `height` image.
fn fitted_size(width: u32, height: u32, limit: u32, max_texels: usize) -> (u32, u32) {
    let factor = fit_factor(width, height, limit, max_texels);
    (width.div_ceil(factor), height.div_ceil(factor))
}
/// `pixels`, premultiplied RGBA8 `width` by `height`, made to fit a texture
/// of at most `limit` texels a side and `max_texels` in all: averaged down
/// by the smallest whole factor that fits, its aspect kept (within a texel).
/// Returned as they are when they fit already.
fn fit_texture(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    limit: u32,
    max_texels: usize,
) -> (u32, u32, Vec<u8>) {
    let factor = fit_factor(width, height, limit, max_texels);
    if factor == 1 {
        return (width, height, pixels);
    }
    let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
    let mut out = vec![0u8; w as usize * h as usize * 4];
    let stride = width as usize * 4;
    for oy in 0..h {
        let (y0, y1) = (oy * factor, ((oy + 1) * factor).min(height));
        for ox in 0..w {
            let (x0, x1) = (ox * factor, ((ox + 1) * factor).min(width));
            let mut sum = [0u32; 4];
            for y in y0..y1 {
                let row = &pixels[y as usize * stride..][x0 as usize * 4..x1 as usize * 4];
                for texel in row.as_chunks::<4>().0 {
                    for channel in 0..4 {
                        sum[channel] += u32::from(texel[channel]);
                    }
                }
            }
            let count = (y1 - y0) * (x1 - x0);
            let at = (oy as usize * w as usize + ox as usize) * 4;
            for channel in 0..4 {
                out[at + channel] = ((sum[channel] + count / 2) / count) as u8;
            }
        }
    }
    (w, h, out)
}
/// A frame a window showed (`GpuRenderer::shown_frame`), its pixels
/// readable while it is held.
#[cfg(target_os = "macos")]
pub struct ShownFrame {
    kind: ShownKind,
}
#[cfg(target_os = "macos")]
enum ShownKind {
    Single {
        surface: objc2_core_foundation::CFRetained<objc2_io_surface::IOSurfaceRef>,
        /// Direct Metal command buffer that wrote this surface, if still in flight
        /// when `shown_frame()` was taken: waited on before CPU readback.
        inflight: Option<metal_frame::CommandBuffer>,
    },
    Strips {
        width: u32,
        height: u32,
        tiles: Vec<(
            u32,
            u32,
            objc2_core_foundation::CFRetained<objc2_io_surface::IOSurfaceRef>,
            Option<metal_frame::CommandBuffer>,
        )>,
    },
}
#[cfg(target_os = "macos")]
impl ShownFrame {
    /// The region `x, y, width, height` (pixels, from its top left, clipped
    /// to it) as premultiplied BGRA rows, with its size; `None` for a region
    /// outside it.
    pub fn read(&self, x: u32, y: u32, width: u32, height: u32) -> Option<(u32, u32, Vec<u8>)> {
        use objc2_metal::MTLCommandBuffer;
        match &self.kind {
            ShownKind::Single { surface, inflight } => {
                if let Some(cmd) = inflight {
                    cmd.waitUntilCompleted();
                }
                let surface = objc2_core_foundation::CFRetained::as_ptr(surface)
                    .as_ptr()
                    .cast::<std::ffi::c_void>()
                    .cast_const();
                // SAFETY: a live surface (held), BGRA. It was shown, so the GPU
                // finished drawing it.
                unsafe {
                    iosurface::with_pixels(surface, |bytes, full_w, full_h, stride| {
                        let (x, y) = (x as usize, y as usize);
                        let w = (width as usize).min(full_w.saturating_sub(x));
                        let h = (height as usize).min(full_h.saturating_sub(y));
                        (w > 0 && h > 0).then(|| {
                            let mut pixels = Vec::with_capacity(w * h * 4);
                            for row in y..y + h {
                                pixels.extend_from_slice(&bytes[row * stride + x * 4..][..w * 4]);
                            }
                            (w as u32, h as u32, pixels)
                        })
                    })
                    .flatten()
                }
            }
            ShownKind::Strips {
                width: full_w,
                height: full_h,
                tiles,
            } => {
                let (rx, ry) = (x as usize, y as usize);
                let rw = (width as usize).min((*full_w as usize).saturating_sub(rx));
                let rh = (height as usize).min((*full_h as usize).saturating_sub(ry));
                if rw == 0 || rh == 0 {
                    return None;
                }
                let mut pixels = vec![0u8; rw * rh * 4];
                for (tx, ty, surface, inflight) in tiles {
                    if let Some(cmd) = inflight {
                        cmd.waitUntilCompleted();
                    }
                    let (tx, ty) = (*tx as usize, *ty as usize);
                    let surface = objc2_core_foundation::CFRetained::as_ptr(surface)
                        .as_ptr()
                        .cast::<std::ffi::c_void>()
                        .cast_const();
                    // SAFETY: live BGRA IOSurface held by `self`, waited for above.
                    unsafe {
                        let _ = iosurface::with_pixels(surface, |bytes, tw, th, stride| {
                            let ix0 = rx.max(tx);
                            let iy0 = ry.max(ty);
                            let ix1 = (rx + rw).min(tx + tw);
                            let iy1 = (ry + rh).min(ty + th);
                            if ix0 >= ix1 || iy0 >= iy1 {
                                return;
                            }
                            let copy_bytes = (ix1 - ix0) * 4;
                            for row in iy0..iy1 {
                                let src_off = (row - ty) * stride + (ix0 - tx) * 4;
                                let dst_off = ((row - ry) * rw + (ix0 - rx)) * 4;
                                pixels[dst_off..dst_off + copy_bytes]
                                    .copy_from_slice(&bytes[src_off..src_off + copy_bytes]);
                            }
                        });
                    }
                }
                Some((rw as u32, rh as u32, pixels))
            }
        }
    }
}
/// `rect` less `cut`, as up to four rectangles pushed to `out`.
/// The widest a filter of `bounds` and `effects` blurs anywhere in `area`:
/// its radius, less under an edge fade (as blur.wgsl's `sigma`).
fn peak_blur(
    bounds: Rect,
    effects: &zgx::scene::Effects,
    fade: zgx::scene::BlurFade,
    area: Rect,
) -> f32 {
    let peak_axis = |lo: f32, hi: f32, a: f32, b: f32, from: f32, to: f32| {
        if a <= 0. && b <= 0. {
            1.
        } else if a > 0. && b <= 0. {
            ((to - lo) / a).clamp(0., 1.)
        } else if b > 0. && a <= 0. {
            ((hi - from) / b).clamp(0., 1.)
        } else {
            let at = (lo + (hi - lo) * a / (a + b)).clamp(from, to);
            ((at - lo) / a).min((hi - at) / b).clamp(0., 1.)
        }
    };
    let t = match fade {
        zgx::scene::BlurFade::None => {
            if effects.edge_fade <= 0. {
                return effects.blur_radius;
            }
            let f = effects.edge_fade;
            peak_axis(
                bounds.x,
                bounds.x + bounds.width,
                f,
                f,
                area.x,
                area.x + area.width,
            )
            .min(peak_axis(
                bounds.y,
                bounds.y + bounds.height,
                f,
                f,
                area.y,
                area.y + area.height,
            ))
        }
        zgx::scene::BlurFade::Sides([top, right, bottom, left]) => peak_axis(
            bounds.x,
            bounds.x + bounds.width,
            left,
            right,
            area.x,
            area.x + area.width,
        )
        .min(peak_axis(
            bounds.y,
            bounds.y + bounds.height,
            top,
            bottom,
            area.y,
            area.y + area.height,
        )),
        zgx::scene::BlurFade::From { side, start, end } => {
            let (extent, d_min) = match side {
                zgx::scene::BlurSide::Top => (bounds.height, (area.y - bounds.y).max(0.)),
                zgx::scene::BlurSide::Bottom => (
                    bounds.height,
                    (bounds.y + bounds.height - (area.y + area.height)).max(0.),
                ),
                zgx::scene::BlurSide::Left => (bounds.width, (area.x - bounds.x).max(0.)),
                zgx::scene::BlurSide::Right => (
                    bounds.width,
                    (bounds.x + bounds.width - (area.x + area.width)).max(0.),
                ),
            };
            let (start_px, end_px) = zgx::scene::BlurFade::resolve_range(start, end, extent);
            if end_px <= 0. || d_min >= end_px {
                0.
            } else if end_px <= start_px {
                1.
            } else {
                ((end_px - d_min) / (end_px - start_px)).clamp(0., 1.)
            }
        }
    };
    effects.blur_radius * t * t
}
/// A batch's filters (draws `members`), each with the parts of its output
/// the damaged `regions` reach.
fn batch_filters(draws: &[Draw], regions: &[(Rect, Scissor)], members: &[usize]) -> Vec<Filter> {
    members
        .iter()
        .map(|&i| {
            let draw = &draws[i];
            let &(bounds, effects, corners, fade) = draw.blur.as_deref().expect("batched filter");
            Filter {
                bounds,
                clip: draw.clip,
                outputs: regions
                    .iter()
                    .filter_map(|(region, _)| region.intersection(draw.clip)?.intersection(bounds))
                    .collect(),
                effects,
                corners,
                fade,
            }
        })
        .collect()
}
/// The strip of `area` whose directional ramp `t = clamp((end - d) / (end - start), 0, 1)`
/// lies in `[near_t, far_t]` (where `d` is distance inward from `side`).
fn band_from(
    area: [f32; 4],
    edges: [f32; 4],
    side: zgx::scene::BlurSide,
    start: f32,
    end: f32,
    near_t: f32,
    far_t: f32,
) -> Option<[f32; 4]> {
    let span = end - start;
    let d_min = if !far_t.is_finite() {
        0.
    } else {
        (end - span * far_t).max(0.)
    };
    let d_max = if near_t <= 0. {
        end
    } else {
        (end - span * near_t).max(0.)
    };
    if d_max <= d_min {
        return None;
    }
    let strip = match side {
        zgx::scene::BlurSide::Top => [edges[0], edges[1] + d_min, edges[2], edges[1] + d_max],
        zgx::scene::BlurSide::Bottom => [edges[0], edges[3] - d_max, edges[2], edges[3] - d_min],
        zgx::scene::BlurSide::Left => [edges[0] + d_min, edges[1], edges[0] + d_max, edges[3]],
        zgx::scene::BlurSide::Right => [edges[2] - d_max, edges[1], edges[2] - d_min, edges[3]],
    };
    let r = [
        area[0].max(strip[0]),
        area[1].max(strip[1]),
        area[2].min(strip[2]),
        area[3].min(strip[3]),
    ];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}
/// The bounding box (and optional interior hole) of the part of `area` whose
/// per-side normalised fade depth lies in `[near_t, far_t]` for `sides`
/// (`[top, right, bottom, left]`).
fn band_sides(
    area: [f32; 4],
    edges: [f32; 4],
    sides: [f32; 4],
    near_t: f32,
    far_t: f32,
) -> Option<([f32; 4], Option<[f32; 4]>)> {
    let inset = |t: f32| {
        [
            edges[0] + sides[3] * t,
            edges[1] + sides[0] * t,
            edges[2] - sides[1] * t,
            edges[3] - sides[2] * t,
        ]
    };
    let meet = |a: [f32; 4], b: [f32; 4]| {
        let r = [
            a[0].max(b[0]),
            a[1].max(b[1]),
            a[2].min(b[2]),
            a[3].min(b[3]),
        ];
        (r[0] < r[2] && r[1] < r[3]).then_some(r)
    };
    let within = meet(area, inset(near_t))?;
    let Some(hole) = far_t.is_finite().then(|| meet(within, inset(far_t))).flatten() else {
        return Some((within, None));
    };
    // `within` less `hole`: the strips above, below and beside it.
    let bbox = [
        [within[0], within[1], within[2], hole[1]],
        [within[0], hole[3], within[2], within[3]],
        [within[0], hole[1], hole[0], hole[3]],
        [hole[2], hole[1], within[2], hole[3]],
    ]
    .into_iter()
    .filter(|s| s[0] < s[2] && s[1] < s[3])
    .reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })?;
    Some((bbox, Some(hole)))
}
/// Repaint fractional scroll edges except where normal damage already
/// paints them. Subtract in pixels so a shared edge cannot leave a gap.
fn repaint_edges(
    regions: &mut Vec<Rect>,
    mut edges: Vec<Scissor>,
    scale: f32,
    width: u32,
    height: u32,
) {
    let mut rest = Vec::new();
    for cut in regions.iter().filter_map(|r| scissor(*r, scale, width, height)) {
        for edge in edges.drain(..) {
            scissor_minus(edge, cut, &mut rest);
        }
        std::mem::swap(&mut edges, &mut rest);
    }
    regions.extend(edges.into_iter().map(|(x, y, w, h)| {
        Rect::new(x as f32 / scale, y as f32 / scale, w as f32 / scale, h as f32 / scale)
    }));
}

fn scissor_minus(rect: Scissor, cut: Scissor, out: &mut Vec<Scissor>) {
    let (x, y, right, bottom) = (rect.0, rect.1, rect.0 + rect.2, rect.1 + rect.3);
    let (cx, cy, cr, cb) = (cut.0, cut.1, cut.0 + cut.2, cut.1 + cut.3);
    if cx >= right || cr <= x || cy >= bottom || cb <= y {
        out.push(rect);
        return;
    }
    // Full-width bands above and below the cut, then its sides between.
    if cy > y {
        out.push((x, y, rect.2, cy - y));
    }
    if cb < bottom {
        out.push((x, cb, rect.2, bottom - cb));
    }
    let (top, low) = (cy.max(y), cb.min(bottom));
    if cx > x {
        out.push((x, top, cx - x, low - top));
    }
    if cr < right {
        out.push((cr, top, right - cr, low - top));
    }
}
/// Whether `outer` contains `inner`.
#[cfg_attr(not(own_surfaces), allow(dead_code))]
fn scissor_holds(outer: Scissor, inner: Scissor) -> bool {
    outer.0 <= inner.0
        && outer.1 <= inner.1
        && outer.0 + outer.2 >= inner.0 + inner.2
        && outer.1 + outer.3 >= inner.1 + inner.3
}
/// A texture draws sample and the CPU writes (glyph cells, images): with
/// `cpu_writes` on macOS, in shared memory written in place
/// (`upload::shared_texture`).
/// Keep `vec`'s room for the frames to come (its length is what this one
/// used), unless a spike left it more than twice what frames have used
/// lately (`peak`, which follows the length up at once and down a 64th a
/// frame) and it holds more than 64 KB: a frame of a long page scrolled past
/// keeps none of it.
fn keep_room<T>(vec: &mut Vec<T>, peak: &mut usize) {
    *peak = vec.len().max(*peak - *peak / 64);
    if vec.capacity() > 2 * *peak && vec.capacity() * std::mem::size_of::<T>() > 64 << 10 {
        vec.shrink_to(*peak);
    }
}
fn sampled_texture(
    device: &wgpu::Device,
    #[allow(unused)] cpu_writes: bool,
    width: u32,
    height: u32,
    mip_levels: u32,
    label: &str,
) -> wgpu::Texture {
    #[cfg(target_os = "macos")]
    if cpu_writes {
        return upload::shared_texture(device, width, height, mip_levels, label);
    }
    texture(device, width, height, mip_levels, label)
}
/// Clear a new target through wgpu, so wgpu knows it is written: frames drawn
/// with Metal directly (`render_direct`) write it behind wgpu's back, and wgpu
/// zeroes a texture it has never written on that texture's first use.
#[cfg(target_os = "macos")]
fn written(device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView) {
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("new target"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    queue.submit([encoder.finish()]);
}
/// A backdrop blur atlas: half floats, so averaging down and blurring in
/// steps adds no 8-bit banding to smooth frost.
fn atlas_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("backdrop blur"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: BLUR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}
fn texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    mip_levels: u32,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: mip_levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}
/// A glyph's quad from its atlas entry, from its text's origin. Inlined
/// into the loops building a text's quads: called, its return copied each
/// glyph's quad again.
#[inline(always)]
fn glyph_quad(glyph: &Glyph, a: AtlasEntry, scale: f32, atlas_size: u32) -> TextQuad {
    TextQuad {
        rect: [
            (glyph.x + a.left as f32) / scale,
            (glyph.y - a.top as f32) / scale,
            a.width as f32 / scale,
            a.height as f32 / scale,
        ],
        uv: [
            a.x as f32 / atlas_size as f32,
            a.y as f32 / atlas_size as f32,
            a.width as f32 / atlas_size as f32,
            a.height as f32 / atlas_size as f32,
        ],
        color: glyph_color(glyph.color, a.color),
        paint: glyph_paint(a.color),
    }
}
/// A glyph quad's colour: a colour glyph takes only the text's alpha, its
/// texels multiplied by white.
#[inline]
fn glyph_color(color: Option<zgx::scene::Color>, own_colors: bool) -> [f32; 4] {
    let color = color.map_or([0.; 4], |c| rgba(c, 1.));
    if own_colors {
        [1., 1., 1., color[3]]
    } else {
        color
    }
}
#[inline]
fn glyph_paint(own_colors: bool) -> [f32; 4] {
    [0., 1., if own_colors { 1. } else { 0. }, 0.]
}
fn rich_decoration_quad(d: &text::RichDecoration) -> TextQuad {
    let rect = [d.bounds.x, d.bounds.y, d.bounds.width, d.bounds.height];
    TextQuad {
        rect,
        color: rgba(d.color, 1.),
        uv: [0.; 4],
        // A rounded background (an inline code chip): a rounded rect.
        paint: if d.radius > 0. {
            [d.radius, 0., 0., 1.]
        } else {
            [0.; 4]
        },
    }
}
/// A shader fill's module: the quad shader (draw.wgsl), the `FillInput` its
/// `fill` takes, the user's source and the fragment entry `zgx_fill`, which
/// shades a quad carrying uniforms (`mask.y`: their record in the region
/// table, plus one) with `fill`'s colour and the rest as `shade` does.
pub(crate) fn fill_source(user: &str) -> String {
    format!(
        "{}\nstruct FillInput {{ p:vec2<f32>, size:vec2<f32>, time:f32, scale:f32, params:array<vec4<f32>,4> }}
// The node's image (`Background::ShadedImage`), straight alpha, at `uv` (0
// to 1 across the box). Without one it reads whatever texture the draw has.
fn zgx_image(uv:vec2<f32>)->vec4<f32> {{
 let t=textureSampleLevel(atlas,tex_sampler,uv,0.);
 return select(vec4(0.),vec4(t.rgb/t.a,t.a),t.a>0.);
}}\n{user}\n{}",
        include_str!("draw.wgsl"),
        "@fragment fn zgx_fill(input:Out)->@location(0) vec4<f32> {
 if input.mask.y<.5 {return shade(input);}
 let u=regions[u32(input.mask.y)-1u]; var v=input;
 let point=select(v.position.xy/viewport.z,v.point,v.options.z>0.5);
 let c=fill(FillInput(point-v.fade.xy,v.fade.zw,u.round0.x,viewport.z,array<vec4<f32>,4>(u.radii0,u.round1,u.radii1,u.fade_box)));
 v.color=vec4(c.rgb,c.a*v.color.a);
 return shade(v);
}"
    )
}
/// A layer shader's module (`zgx::scene::LayerShader`): the quad shader,
/// the `LayerInput` its `layer` takes, `zgx_sample`, the user's source and
/// the fragment entry `zgx_filter`, which passes the layer's texel under a
/// layer's composite quad (`mask.y`: its uniforms' record, plus one) through
/// `layer` and shades the result as `shade` does. The quad's `fade` is the
/// node's box and `point` its untransformed position, so `p` is the node's.
pub(crate) fn filter_source(user: &str) -> String {
    format!(
        "{}\n{}\nstruct LayerInput {{ color:vec4<f32>, p:vec2<f32>, size:vec2<f32>, time:f32, scale:f32, params:array<vec4<f32>,4> }}\n{}\n{user}\n{}",
        include_str!("draw.wgsl"),
        include_str!("blend.wgsl"),
        "var<private> zgx_frame:vec4<f32>;
// The layer's straight-alpha pixel at logical `p` from the node's top-left.
fn zgx_sample(p:vec2<f32>)->vec4<f32> {
 let uv=zgx_frame.xy+p*zgx_frame.zw;
 let t=textureSampleLevel(atlas,tex_sampler,uv,0.);
 return select(vec4(0.),vec4(t.rgb/t.a,t.a),t.a>0.);
}",
        "fn zgx_filtered(input:Out)->vec4<f32> {
 var v=input;
 let point=select(v.position.xy/viewport.z,v.point,v.options.z>0.5);
 // The texture's uv per logical point of the node (the quad maps one
 // linearly to the other), so `zgx_sample` reaches any p: from the
 // screen derivatives of both, taken before any branch.
 let du=mat2x2(dpdx(v.uv),dpdy(v.uv)); let dp=mat2x2(dpdx(point),dpdy(point));
 let det=dp[0].x*dp[1].y-dp[1].x*dp[0].y;
 let inverse=mat2x2(vec2(dp[1].y,-dp[0].y),vec2(-dp[1].x,dp[0].x))*(1./select(det,1e-6,abs(det)<1e-12));
 let k=du*inverse;
 if v.mask.y<.5 {return shade(v);}
 let u=regions[u32(v.mask.y)-1u];
 let p=point-v.fade.xy;
 // The shader runs over the node's box; the layer's margin past it (its
 // resampling edge, overflow) composites as painted.
 if any(p<vec2(0.))||any(p>=v.fade.zw) {return shade(v);}
 zgx_frame=vec4(v.uv-vec2(k[0].x,k[1].y)*p,k[0].x,k[1].y);
 let c=clamp(layer(LayerInput(zgx_sample(p),p,v.fade.zw,u.round0.x,viewport.z,array<vec4<f32>,4>(u.radii0,u.round1,u.radii1,u.fade_box))),vec4(0.),vec4(1.));
 return shade_texel(v,vec4(c.rgb*c.a,c.a),true);
}
@fragment fn zgx_filter(input:Out)->@location(0) vec4<f32> { return zgx_filtered(input); }
@fragment fn zgx_filter_blended(input:Out)->@location(0) vec4<f32> {
 return zgx_blend(zgx_filtered(input),zgx_beneath(input.position),u32(input.mask.z));
}"
    )
}
/// The key of the blended layers' plain pipeline in `blend_pipelines`
/// (layer shaders' ids count up from 1).
const BLEND_PLAIN: u64 = 0;
/// The blended layers' module: the quad shader, blend.wgsl, and the
/// fragment entry `zgx_blended`, which shades a layer's composite quad as
/// `shade` does and blends it with the backdrop under it by `mask.z`.
pub(crate) fn blend_source() -> String {
    format!(
        "{}\n{}\n{}",
        include_str!("draw.wgsl"),
        include_str!("blend.wgsl"),
        "@fragment fn zgx_blended(input:Out)->@location(0) vec4<f32> {
 return zgx_blend(shade(input),zgx_beneath(input.position),u32(input.mask.z));
}"
    )
}
/// Checks a layer shader's source (the user's part) as the renderer will
/// compile it, as `check_fill_shader` does a fill's.
pub fn check_layer_shader(user: &str) -> Result<(), String> {
    check_module(user, filter_source)
}
/// Checks a shader fill's source (the user's part, as `FillShader` holds
/// it) as the renderer will compile it: `Err` reads like a compiler
/// message, with lines counted in `user`, for an app or script to show.
pub fn check_fill_shader(user: &str) -> Result<(), String> {
    check_module(user, fill_source)
}
/// Checks shaders on another thread from here on, for an app whose shaders
/// ship with it and were checked as it was developed: `check_fill_shader` and
/// `check_layer_shader` return at once, and one that doesn't compile is
/// reported on stderr instead. Parsing and validating takes a millisecond or
/// more each, on the thread an app's scripts load on.
/// The worker exits after 2 s idle so its naga validation heap is reclaimed,
/// and respawns on demand if another shader arrives later.
pub fn check_shaders_in_background() {
    BACKGROUND_CHECKS_ON.store(true, std::sync::atomic::Ordering::Release);
}
static BACKGROUND_CHECKS_ON: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static BACKGROUND_CHECKS: std::sync::Mutex<
    Option<std::sync::mpsc::Sender<(String, fn(&str) -> String)>>,
> = std::sync::Mutex::new(None);

fn spawn_shader_check_worker() -> Option<std::sync::mpsc::Sender<(String, fn(&str) -> String)>> {
    let (queue, jobs) = std::sync::mpsc::channel::<(String, fn(&str) -> String)>();
    std::thread::Builder::new()
        .name("zgx shader checks".into())
        .spawn(move || {
            loop {
                match jobs.recv_timeout(std::time::Duration::from_secs(2)) {
                    Ok((user, module)) => {
                        if let Err(error) = check_module_now(&user, module) {
                            eprintln!("zgx: a shader does not compile: {error}");
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        let mut slot = BACKGROUND_CHECKS.lock().unwrap_or_else(|e| e.into_inner());
                        // Recheck under the sender lock, but never run a shader
                        // check while the UI is blocked from queueing more.
                        let Ok((user, module)) = jobs.try_recv() else {
                            *slot = None;
                            break;
                        };
                        drop(slot);
                        if let Err(error) = check_module_now(&user, module) {
                            eprintln!("zgx: a shader does not compile: {error}");
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok()
        .map(|_| queue)
}

/// Checks `user` in the module `module` builds around it, now or on the
/// thread `check_shaders_in_background` started.
fn check_module(user: &str, module: fn(&str) -> String) -> Result<(), String> {
    if BACKGROUND_CHECKS_ON.load(std::sync::atomic::Ordering::Acquire) {
        let mut slot = BACKGROUND_CHECKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(queue) = slot.as_ref()
            && queue.send((user.to_owned(), module)).is_ok()
        {
            return Ok(());
        }
        if let Some(queue) = spawn_shader_check_worker() {
            let sent = queue.send((user.to_owned(), module)).is_ok();
            *slot = Some(queue);
            if sent {
                return Ok(());
            }
        }
    }
    check_module_now(user, module)
}
fn check_module_now(user: &str, module: fn(&str) -> String) -> Result<(), String> {
    let source = module(user);
    // Lines before the user's code in the module `module` builds.
    let template = module("\u{1}");
    let before = template[..template.find('\u{1}').unwrap_or(0)]
        .matches('\n')
        .count();
    let place = |location: Option<wgpu::naga::SourceLocation>| match location {
        Some(at) if at.line_number as usize > before => {
            format!("line {}: ", at.line_number as usize - before)
        }
        Some(_) => "in zgx's part of the module (a reserved name?): ".to_owned(),
        None => String::new(),
    };
    let module = wgpu::naga::front::wgsl::parse_str(&source)
        .map_err(|e| format!("{}{}", place(e.location(&source)), e.message()))?;
    wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map(|_| ())
    .map_err(|e| format!("{}{}", place(e.location(&source)), e.as_inner()))
}
/// Whether `source` (a shader fill's whole module) is valid WGSL. The ones
/// that are stay known by hash: each is asked about by a thread compiling
/// ahead and again by every window's first frame with it, and parsing one
/// takes milliseconds.
pub(crate) fn fill_validates(source: &str) -> bool {
    static VALID: std::sync::Mutex<std::collections::BTreeSet<(u64, usize)>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let key = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        source.hash(&mut hasher);
        (hasher.finish(), source.len())
    };
    if VALID.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
        return true;
    }
    let valid = validates(source);
    if valid {
        VALID.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
    }
    valid
}
fn validates(source: &str) -> bool {
    let Ok(module) = wgpu::naga::front::wgsl::parse_str(source) else {
        return false;
    };
    wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .is_ok()
}
/// A background `image` placed in `bounds` as `fit` has it (centred), the
/// part inside them, cut to `style`'s rounded corners (the quad shader's
/// per-corner shape over the box, whatever part of it the image covers).
/// A gradient ramp: its stops (offsets and colours, as bits) and whether
/// it runs down (a column of texels) or across (a row).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RampKey {
    vertical: bool,
    stops: Vec<(u32, [u8; 4])>,
}
/// Texels in a ramp: smooth to the eye at any size, as the texture is
/// sampled linearly between them.
const RAMP: u32 = 256;
/// `style`'s linear gradient, when it runs straight down or across `bounds`
/// (any other angle rasterizes): its ramp and the texture coordinates that
/// stretch the ramp's ends to the gradient's (padded past them by the
/// sampler's clamping).
#[inline(always)]
fn axis_gradient(style: &zgx::scene::QuadStyle, bounds: Rect) -> Option<(RampKey, [f32; 4])> {
    use zgx::{canvas::Point, decoration::Background};
    let (w, h) = (bounds.width, bounds.height);
    if !(w > 0. && h > 0.) {
        return None;
    }
    let (start, end, stops) = match style.decoration.as_deref()?.background.as_ref()? {
        Background::Linear { angle, stops } => {
            // As `decoration::canvas` places them.
            let (sin, cos) = angle.sin_cos();
            let half = (w * cos.abs() + h * sin.abs()) * 0.5;
            (
                Point::new(w * 0.5 - cos * half, h * 0.5 - sin * half),
                Point::new(w * 0.5 + cos * half, h * 0.5 + sin * half),
                stops,
            )
        }
        Background::Brush(zgx::canvas::Brush::Linear { start, end, stops }) => {
            (*start, *end, stops)
        }
        _ => return None,
    };
    if stops.len() < 2
        || stops.len() > 64
        || stops
            .iter()
            .any(|s| !s.offset.is_finite() || !(0. ..=1.).contains(&s.offset))
        || stops.windows(2).any(|p| p[1].offset < p[0].offset)
    {
        return None;
    }
    let vertical = (start.x - end.x).abs() <= 1e-3;
    let horizontal = (start.y - end.y).abs() <= 1e-3;
    let (from, to, extent) = match (vertical, horizontal) {
        (true, false) => (start.y, end.y, h),
        (false, true) => (start.x, end.x, w),
        _ => return None,
    };
    let span = to - from;
    if !span.is_finite() || span.abs() < 1e-3 {
        return None;
    }
    // Offset 0 at the first texel's centre, 1 at the last's.
    let texel = |t: f32| (0.5 + t * (RAMP - 1) as f32) / RAMP as f32;
    let (a, b) = (texel(-from / span), texel((extent - from) / span));
    let uv = if vertical {
        [0., a, 1., b - a]
    } else {
        [a, 0., b - a, 1.]
    };
    let stops = stops
        .iter()
        .map(|s| {
            (
                s.offset.to_bits(),
                [s.color.0, s.color.1, s.color.2, s.color.3],
            )
        })
        .collect();
    Some((RampKey { vertical, stops }, uv))
}
/// A ramp's texels: the stops interpolated with premultiplied alpha (as
/// CSS gradients are, and rasters, see `canvas::premultiplied_stops`),
/// padded with the end colours.
fn ramp_image(key: &RampKey) -> Result<zgx::image::ImageData, GpuError> {
    let stops: Vec<(f32, [f32; 4])> = key
        .stops
        .iter()
        .map(|&(offset, [r, g, b, a])| {
            let alpha = a as f32 / 255.;
            (
                f32::from_bits(offset),
                [
                    r as f32 * alpha,
                    g as f32 * alpha,
                    b as f32 * alpha,
                    a as f32,
                ],
            )
        })
        .collect();
    let mut pixels = Vec::with_capacity(RAMP as usize * 4);
    for i in 0..RAMP {
        let t = i as f32 / (RAMP - 1) as f32;
        let next = stops.iter().position(|s| s.0 > t).unwrap_or(stops.len());
        let c = match next {
            0 => stops[0].1,
            n if n == stops.len() => stops[n - 1].1,
            n => {
                let ((t0, c0), (t1, c1)) = (stops[n - 1], stops[n]);
                let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1. };
                std::array::from_fn(|k| c0[k] + (c1[k] - c0[k]) * f)
            }
        };
        // Images hold straight colour (their upload premultiplies).
        let alpha = c[3] / 255.;
        let straight = |v: f32| if alpha > 0. { v / alpha } else { 0. };
        pixels.extend(
            [straight(c[0]), straight(c[1]), straight(c[2]), c[3]]
                .map(|v| v.round().clamp(0., 255.) as u8),
        );
    }
    let (width, height) = if key.vertical { (1, RAMP) } else { (RAMP, 1) };
    zgx::image::ImageData::new(width, height, pixels).map_err(|e| GpuError(e.into()))
}
fn background_quad(
    image: &zgx::image::ImageData,
    fit: zgx::style::ObjectFit,
    style: &zgx::scene::QuadStyle,
    bounds: Rect,
    opacity: f32,
    edge_fade: f32,
) -> Option<Quad> {
    use zgx::style::ObjectFit;
    let (source_w, source_h) = (image.width() as f32, image.height() as f32);
    if bounds.width <= 0. || bounds.height <= 0. {
        return None;
    }
    let (horizontal, vertical) = (bounds.width / source_w, bounds.height / source_h);
    let (width, height) = match fit {
        ObjectFit::Fill => (bounds.width, bounds.height),
        ObjectFit::None => (source_w, source_h),
        fit => {
            let scale = match fit {
                ObjectFit::Cover => horizontal.max(vertical),
                ObjectFit::ScaleDown => horizontal.min(vertical).min(1.),
                _ => horizontal.min(vertical),
            };
            (source_w * scale, source_h * scale)
        }
    };
    let placed = Rect::new(
        bounds.x + (bounds.width - width) / 2.,
        bounds.y + (bounds.height - height) / 2.,
        width,
        height,
    );
    let shown = placed.intersection(bounds)?;
    let fade = [bounds.x, bounds.y, bounds.width, bounds.height];
    Some(Quad {
        rect: [shown.x, shown.y, shown.width, shown.height],
        uv: [
            (shown.x - placed.x) / width,
            (shown.y - placed.y) / height,
            shown.width / width,
            shown.height / height,
        ],
        color: [1., 1., 1., opacity],
        fade,
        options: [edge_fade, 2., 0., 1.],
        shape: [0., 0., 0., 1.],
        border: decoration::shadow_corners(style, bounds.width, bounds.height, 0.),
        mask: NO_MASK,
    })
}
/// `outline` around a box of `style` at `bounds`: a ring of its width
/// between the box grown by its offset and by its offset and width, each
/// rounded corner grown alike (square ones stay square).
#[inline(always)]
fn outline_quad(
    outline: &zgx::scene::Outline,
    style: &zgx::scene::QuadStyle,
    bounds: Rect,
    opacity: f32,
    edge_fade: f32,
) -> Quad {
    let outer = outline.outer(bounds);
    let grown = outline.offset + outline.width;
    let corners =
        decoration::shadow_corners(style, bounds.width, bounds.height, 0.).map(|radius| {
            if radius > 0. {
                (radius + grown).max(0.)
            } else {
                0.
            }
        });
    let width = (outline.width.max(0.) * 16.).round().min(4095.);
    let fade = [outer.x, outer.y, outer.width, outer.height];
    Quad {
        rect: fade,
        uv: [0.; 4],
        color: rgba(outline.color, opacity),
        fade,
        options: [edge_fade, 0., 0., 1.],
        shape: [width + 4096. * width, -1., width + 4096. * width, 1.],
        border: corners,
        mask: NO_MASK,
    }
}
/// What a canvas draws as quads (`canvas_quads`): fills (pushed as panels),
/// rings and polyline strokes, in order.
enum CanvasQuad {
    Fill(Quad),
    Ring(Quad),
    Polyline(Quad),
}
/// How many segments a pixel of a polyline stroke may have in its reach
/// (`zgx_polyline`'s loop): denser strokes rasterize.
const POLYLINE_REACH_SEGMENTS: usize = 32;
/// A polyline stroke's quad (polyline.wgsl), its points added to `points`:
/// a subpath of straight lines whose x never decreases (or never
/// increases: drawn the other way), as a sparkline's or a chart's, each
/// pixel finding its segments by a search. `None` for anything else.
fn polyline_quad(
    subpath: &[zgx::canvas::Segment],
    style: &zgx::canvas::Stroke,
    color: Color,
    origin: (f32, f32),
    zoom: f32,
    points: &mut Vec<[f32; 2]>,
) -> Option<Quad> {
    use zgx::canvas::{LineCap, LineJoin, Segment};
    let mut line: Vec<[f32; 2]> = Vec::with_capacity(subpath.len());
    for (k, segment) in subpath.iter().enumerate() {
        let point = match (k, segment) {
            (0, Segment::Move(p)) | (1.., Segment::Line(p)) => p,
            _ => return None,
        };
        let point = [point.x * zoom + origin.0, point.y * zoom + origin.1];
        if !point.iter().all(|v| v.is_finite()) {
            return None;
        }
        // A repeated point adds nothing to the outline but a join's corner.
        if line.last() != Some(&point) {
            line.push(point);
        }
    }
    if line.len() < 2 {
        return None;
    }
    if line.windows(2).all(|w| w[1][0] <= w[0][0]) {
        line.reverse();
    }
    if !line.windows(2).all(|w| w[1][0] >= w[0][0]) {
        return None;
    }
    let half = style.width * zoom / 2.;
    let limit = match style.join {
        LineJoin::Miter => style.miter_limit.max(1.),
        _ => 1.,
    };
    // As far as its pixels lie from its points: a miter's tip, a square
    // cap's corner, and the antialiased edge (as the shader reckons it).
    let reach = half * limit.max(1.42) + 1.;
    // Every pixel searches its reach: the points within any span of twice
    // it, and one segment either side, are at most the loop's.
    let mut end = 0;
    for (k, point) in line.iter().enumerate() {
        end = end.max(k);
        while end < line.len() && line[end][0] < point[0] + 2. * reach + 1. {
            end += 1;
        }
        if end - k + 1 > POLYLINE_REACH_SEGMENTS {
            return None;
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for [x, y] in &line {
        (x0, y0, x1, y1) = (x0.min(*x), y0.min(*y), x1.max(*x), y1.max(*y));
    }
    let bounds = Rect::new(x0, y0, x1 - x0, y1 - y0).expand(reach);
    let first = points.len();
    points.extend_from_slice(&line);
    let cap = match style.cap {
        LineCap::Butt => 0.,
        LineCap::Square => 1.,
        LineCap::Round => 2.,
    };
    let join = match style.join {
        LineJoin::Miter => 0.,
        LineJoin::Bevel => 1.,
        LineJoin::Round => 2.,
    };
    let rect = [bounds.x, bounds.y, bounds.width, bounds.height];
    Some(Quad {
        rect,
        uv: [0.; 4],
        color: rgba(color, 1.),
        fade: rect,
        options: [0.; 4],
        shape: [0.; 4],
        border: [half, cap, join, limit],
        mask: [0., first as f32 + 1., line.len() as f32, 0.],
    })
}
/// A grid fill's marks over a canvas's box (`bounds`), as plain quads.
fn grid_quads(grid: &zgx::scene::GridFill, bounds: Rect, opacity: f32, quads: &mut Vec<Quad>) {
    let color = rgba(grid.color, opacity);
    quads.extend(grid.marks(bounds).into_iter().map(|r| {
        let rect = [r.x, r.y, r.width, r.height];
        Quad {
            rect,
            uv: [0.; 4],
            color,
            fade: rect,
            options: [0.; 4],
            shape: [0.; 4],
            border: [0.; 4],
            mask: NO_MASK,
        }
    }));
}
/// A canvas at `origin`, under `view` (its pan and zoom), drawn as quads,
/// when each of its commands is a solid
/// fill or stroke of a simple shape (`Path::shape`) the quad shader draws
/// as a rasterizer would: a rectangle, its corners rounded or not, a circle,
/// a line along an axis. No raster is made or uploaded, and moving or
/// scaling what it draws costs its quads alone. `None` for anything else
/// (curves, ellipses that aren't circles, gradients, patterns, dashes,
/// clips), which rasterizes as before.
fn canvas_quads(
    canvas: &zgx::canvas::Canvas,
    origin: (f32, f32),
    view: zgx::scene::CanvasView,
    points: &mut Vec<[f32; 2]>,
) -> Option<Vec<CanvasQuad>> {
    let mark = points.len();
    let quads = canvas_quads_of(canvas, origin, view, points);
    if quads.is_none() {
        points.truncate(mark);
    }
    quads
}
fn canvas_quads_of(
    canvas: &zgx::canvas::Canvas,
    origin: (f32, f32),
    view: zgx::scene::CanvasView,
    points: &mut Vec<[f32; 2]>,
) -> Option<Vec<CanvasQuad>> {
    use zgx::canvas::{Brush, Draw, LineCap, LineJoin, Segment, Shape};
    let mut out = Vec::with_capacity(canvas.commands().len());
    // The view scales what it draws about the box's origin, then moves it:
    // shapes stay shapes, only placed and sized as they show.
    let zoom = view.scale;
    let origin = (origin.0 + view.x, origin.1 + view.y);
    let at = |r: Rect| {
        Rect::new(
            r.x * zoom + origin.0,
            r.y * zoom + origin.1,
            r.width * zoom,
            r.height * zoom,
        )
    };
    // A box given by a corner and a negative size, the other way round.
    let positive = |r: Rect| {
        Rect::new(
            r.x.min(r.x + r.width),
            r.y.min(r.y + r.height),
            r.width.abs(),
            r.height.abs(),
        )
    };
    // Its pixels reach past its box by its antialiased edge: a quad shades
    // the pixels whose centres it covers, and a shape starting a quarter of
    // a pixel in would lose the quarter-covered pixel before it.
    let reach = |r: Rect| {
        let r = r.expand(1.);
        [r.x, r.y, r.width, r.height]
    };
    // A filled box with corners rounded by `radius`: the panel fill.
    let fill = |r: Rect, radius: f32, color: Color| {
        CanvasQuad::Fill(Quad {
            rect: reach(r),
            uv: [0.; 4],
            color: rgba(color, 1.),
            fade: [r.x, r.y, r.width, r.height],
            options: [0., 0., 0., 1.],
            shape: [0., 0., 0., 1.],
            border: [radius; 4],
            mask: NO_MASK,
        })
    };
    for command in canvas.commands() {
        match command {
            Draw::Fill {
                path,
                brush: Brush::Solid(color),
                ..
            } => match path.shape()? {
                Shape::Rect { rect, radius } => {
                    let rect = positive(rect);
                    out.push(fill(at(rect), radius * zoom, *color));
                }
                Shape::Ellipse { rect } if rect.width == rect.height => {
                    let rect = positive(rect);
                    out.push(fill(at(rect), rect.width * zoom / 2., *color));
                }
                Shape::Ellipse { .. } => return None,
                // A line has no inside.
                Shape::Line { .. } => {}
            },
            Draw::Stroke {
                path,
                brush: Brush::Solid(color),
                style,
            } if style.dash.is_empty() && style.width > 0. && style.width * zoom < 255. => {
                let half = style.width / 2.;
                // As it shows: the stroke scales with what it outlines.
                let (width, shown_half) = (style.width * zoom, style.width * zoom / 2.);
                let Some(shape) = path.shape() else {
                    // Each subpath a polyline stroke.
                    let segments = path.segments();
                    let mut start = 0;
                    while start < segments.len() {
                        let end = segments[start + 1..]
                            .iter()
                            .position(|s| matches!(s, Segment::Move(_)))
                            .map_or(segments.len(), |at| start + 1 + at);
                        let quad = polyline_quad(
                            &segments[start..end],
                            style,
                            *color,
                            origin,
                            zoom,
                            points,
                        )?;
                        out.push(CanvasQuad::Polyline(quad));
                        start = end;
                    }
                    continue;
                };
                match shape {
                    // A ring as wide as the line, half outside the outline.
                    shape @ (Shape::Rect { .. } | Shape::Ellipse { .. }) => {
                        let (rect, radius) = match shape {
                            Shape::Rect { rect, radius } => (positive(rect), radius),
                            Shape::Ellipse { rect } if rect.width == rect.height => {
                                (positive(rect), rect.width.abs() / 2.)
                            }
                            _ => return None,
                        };
                        // Square corners join as the stroke asks: a miter
                        // (within its limit) stays square, a round join
                        // rounds by half the width, a bevel cuts them.
                        let outer = match (radius > 0., style.join) {
                            (true, _) => radius * zoom + shown_half,
                            (false, LineJoin::Round) => shown_half,
                            (false, LineJoin::Miter)
                                if style.miter_limit >= std::f32::consts::SQRT_2 =>
                            {
                                0.
                            }
                            (false, _) => return None,
                        };
                        let box_ = at(rect).expand(shown_half);
                        let side = (width * 16.).round();
                        let fade = [box_.x, box_.y, box_.width, box_.height];
                        out.push(CanvasQuad::Ring(Quad {
                            rect: reach(box_),
                            uv: [0.; 4],
                            color: rgba(*color, 1.),
                            fade,
                            options: [0., 0., 0., 1.],
                            shape: [side + 4096. * side, -1., side + 4096. * side, 1.],
                            border: [outer; 4],
                            mask: NO_MASK,
                        }));
                    }
                    // Along an axis, a line is a box as wide as it is, its
                    // ends as its caps say.
                    Shape::Line { from, to } if from.x == to.x || from.y == to.y => {
                        let reach = match style.cap {
                            LineCap::Butt => 0.,
                            LineCap::Square | LineCap::Round => half,
                        };
                        let (x0, x1) = (from.x.min(to.x), from.x.max(to.x));
                        let (y0, y1) = (from.y.min(to.y), from.y.max(to.y));
                        let rect = if from.y == to.y {
                            Rect::new(x0 - reach, y0 - half, x1 - x0 + 2. * reach, style.width)
                        } else {
                            Rect::new(x0 - half, y0 - reach, style.width, y1 - y0 + 2. * reach)
                        };
                        if rect.width <= 0. || rect.height <= 0. {
                            continue;
                        }
                        let radius = if style.cap == LineCap::Round {
                            shown_half
                        } else {
                            0.
                        };
                        out.push(fill(at(rect), radius, *color));
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    Some(out)
}
/// `style`'s border alone at `bounds`: a ring of its side widths (top,
/// right, bottom, left) inside its rounded box (`draw.wgsl`'s ring mode,
/// two widths a lane in 16ths of a pixel, up to 255 px).
fn ring_quad(style: &zgx::scene::QuadStyle, bounds: Rect, opacity: f32, edge_fade: f32) -> Quad {
    let sides = style.border_sides();
    let width = |value: f32| match value.is_finite() {
        true => (value.max(0.) * 16.).round().min(4095.),
        false => 0.,
    };
    let fade = [bounds.x, bounds.y, bounds.width, bounds.height];
    Quad {
        rect: fade,
        uv: [0.; 4],
        color: rgba(style.border_color, opacity),
        fade,
        options: [edge_fade, 0., 0., 1.],
        shape: [
            width(sides.top) + 4096. * width(sides.right),
            -1.,
            width(sides.bottom) + 4096. * width(sides.left),
            1.,
        ],
        border: decoration::shadow_corners(style, bounds.width, bounds.height, 0.),
        mask: NO_MASK,
    }
}
/// A box's inset shadows (`Decoration::inset_shadows`), each a ring inside
/// it as wide on each side as the shadow's offset pushes it (and its spread
/// all round), in the shadow's colour, cut to the box's corners.
fn inset_quads(
    style: &zgx::scene::QuadStyle,
    bounds: Rect,
    opacity: f32,
    edge_fade: f32,
) -> impl Iterator<Item = Quad> + '_ {
    let shadows = style
        .decoration
        .as_deref()
        .and_then(|d| d.inset_shadows.as_deref())
        .unwrap_or(&[]);
    shadows.iter().filter(|s| s.color.3 > 0).map(move |s| {
        let spread = s.spread.max(0.);
        let width = |value: f32| match value.is_finite() {
            true => ((value.max(0.) + spread) * 16.).round().min(4095.),
            false => 0.,
        };
        let (x, y) = (s.offset.x, s.offset.y);
        let fade = [bounds.x, bounds.y, bounds.width, bounds.height];
        Quad {
            rect: fade,
            uv: [0.; 4],
            color: rgba(s.color, opacity),
            fade,
            options: [edge_fade, 0., 0., 1.],
            shape: [
                width(y) + 4096. * width(-x),
                -1.,
                width(-y) + 4096. * width(x),
                1.,
            ],
            border: decoration::shadow_corners(style, bounds.width, bounds.height, 0.),
            mask: NO_MASK,
        }
    })
}
fn rgba(c: Color, opacity: f32) -> [f32; 4] {
    [
        c.0 as f32 / 255.,
        c.1 as f32 / 255.,
        c.2 as f32 / 255.,
        c.3 as f32 / 255. * opacity,
    ]
}
/// Quads into the retained target, or with `drawable` also into a second,
/// presentation target in the same pass (`fs_both`).
/// The full quad shader drawing into a drawable of `format` alone
/// (`Deferred::direct`).
fn drawable_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    blend: bool,
    format: wgpu::TextureFormat,
    basic: bool,
) -> wgpu::RenderPipeline {
    let all = wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4,3=>Float32x4,4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Float32x4];
    let basic_attributes = [all[0], all[1], all[2], all[4]];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("quads to the drawable"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(if basic { "vs_basic" } else { "vs" }),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 128,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: if basic { &basic_attributes } else { &all },
            }],
        },
        primitive: QUAD_STRIP,
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(if basic { "fs_basic" } else { "fs" }),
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
fn quad_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    blend: bool,
    drawable: Option<wgpu::TextureFormat>,
    basic: bool,
) -> wgpu::RenderPipeline {
    let blend = blend.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
    let all = wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4,3=>Float32x4,4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Float32x4];
    // `basic` reads rect, uv, colour and options only.
    let basic_attributes = [all[0], all[1], all[2], all[4]];
    let target = |format| {
        Some(wgpu::ColorTargetState {
            format,
            blend,
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    let targets = [target(FORMAT), drawable.and_then(target)];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("quads"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(if basic { "vs_basic" } else { "vs" }),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 128,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: if basic { &basic_attributes } else { &all },
            }],
        },
        primitive: QUAD_STRIP,
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            // Single-pass presentation draws with the full shader alone.
            entry_point: Some(match (basic, drawable.is_some()) {
                (true, true) => "fs_basic_both",
                (true, false) => "fs_basic",
                (false, true) => "fs_both",
                (false, false) => "fs",
            }),
            compilation_options: Default::default(),
            targets: if drawable.is_some() {
                &targets
            } else {
                &targets[..1]
            },
        }),
        multiview_mask: None,
        cache: None,
    })
}
/// The pipeline copying a frame's missing regions from the one shown
/// before (`catch_up_draws`): a window's second frame is the first to need
/// it, so it is compiled ahead too (warm.rs).
pub(crate) fn copy_offset_pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("shifted copy"),
        source: wgpu::ShaderSource::Wgsl(include_str!("copy_offset.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("shifted copy"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            // A quad's rect (device pixels) and uv (the shift).
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Quad>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4],
            }],
        },
        primitive: QUAD_STRIP,
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(FORMAT.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}
/// A shader fill's pipeline, or the image effects': quads blended over the
/// target, `module`'s `entry` shading them (`zgx_fill`, see `fill_source`;
/// `zgx_image_effect`, see `image_effect_source`).
fn fill_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    entry: &str,
) -> wgpu::RenderPipeline {
    let all = wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4,3=>Float32x4,4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Float32x4];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("shader fill"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 128,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &all,
            }],
        },
        primitive: QUAD_STRIP,
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
/// A blended layer's pipeline (`prepare_blend`): its quad replaces the
/// target's pixels with the blend of the layer and the backdrop it read.
fn blend_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    entry: &str,
) -> wgpu::RenderPipeline {
    let all = wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4,3=>Float32x4,4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Float32x4];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("blended layer"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 128,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &all,
            }],
        },
        primitive: QUAD_STRIP,
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
/// An image's quad drawn with its effect (image_effects.wgsl): the image's
/// lanes, its effect's size in the texture lane (premultiplied, `2 + size`),
/// characters theirs in `options.w` (-1: its positive values are per-corner
/// radii) and their reveal (their node's shader parameters) in the colour,
/// white for any image, and `border.zw`: no lane more for any quad.
#[cold]
#[inline(never)]
fn image_effect_quad(
    image: &zgx::image::ImageData,
    transform: zgx::affine::Affine,
    opacity: f32,
    edge_fade: f32,
    fade: [f32; 4],
    reveal: [[f32; 4]; 4],
) -> Quad {
    let transformed = image.transform() != zgx::affine::Affine::IDENTITY;
    let characters = matches!(image.effect(), zgx::image::ImageEffect::Characters(_));
    let ([front, band, ragged, _], [dx, dy, _, _]) = match characters {
        true => (reveal[0], reveal[1]),
        false => ([1.; 4], [0.; 4]),
    };
    Quad {
        rect: fade,
        uv: [0., 0., 1., 1.],
        color: [front, band, ragged, opacity],
        fade,
        options: [
            edge_fade,
            2. + image.effect().size(),
            if transformed { 1. } else { 0. },
            if characters { -1. } else { 0. },
        ],
        shape: match transformed {
            true => [transform.a, transform.c, transform.b, transform.d],
            false => [0.; 4],
        },
        border: match transformed {
            true => [transform.tx, transform.ty, dx, dy],
            false => [0., 0., dx, dy],
        },
        mask: NO_MASK,
    }
}
/// The image effects' module: the quad shader (draw.wgsl), whose vertex
/// stage, clip regions and shading they share, and image_effects.wgsl.
pub(crate) fn image_effect_source() -> String {
    format!(
        "{}\n{}",
        include_str!("draw.wgsl"),
        include_str!("image_effects.wgsl")
    )
}
/// The polyline strokes' module: the quad shader (draw.wgsl), whose vertex
/// stage and clip regions they share, and polyline.wgsl.
fn polyline_source() -> String {
    format!(
        "{}\n{}",
        include_str!("draw.wgsl"),
        include_str!("polyline.wgsl")
    )
}
/// The polyline strokes' pipeline: into the retained target, with
/// `drawable` also into that in the same pass (`fs_polyline_both`), or into
/// it `alone` (`Deferred::direct`).
fn polyline_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    drawable: Option<wgpu::TextureFormat>,
    alone: bool,
) -> wgpu::RenderPipeline {
    let all = wgpu::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4,3=>Float32x4,4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Float32x4];
    let target = |format| {
        Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    let targets = match (drawable, alone) {
        (Some(format), true) => vec![target(format)],
        (Some(format), false) => vec![target(FORMAT), target(format)],
        (None, _) => vec![target(FORMAT)],
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("polylines"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 128,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &all,
            }],
        },
        primitive: QUAD_STRIP,
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(if targets.len() == 2 {
                "fs_polyline_both"
            } else {
                "fs_polyline"
            }),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}
/// Whether presentation must convert premultiplied pixels to straight alpha.
/// wgpu reports Metal layers as "post-multiplied" merely because they are not
/// opaque, but Core Animation composites `CAMetalLayer` contents as
/// premultiplied (measured: straight 50% red over black shows twice as bright).
fn unpremultiplies(config: &wgpu::SurfaceConfiguration) -> bool {
    config.alpha_mode == wgpu::CompositeAlphaMode::PostMultiplied && !cfg!(target_os = "macos")
}
fn blit_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    post_alpha: bool,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("present"),
        source: wgpu::ShaderSource::Wgsl(
            (format!(
                "const OUTPUT_SRGB:bool={};\nconst POST_ALPHA:bool={};\n{}",
                format.is_srgb(),
                post_alpha,
                include_str!("blit.wgsl")
            ))
            .into(),
        ),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("present"),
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
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
fn blit_group(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("present"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}
/// `r` grown to whole physical pixels, as `scissor` rounds it.
fn snap_out(r: Rect, scale: f32) -> Rect {
    let x = (r.x * scale).floor() / scale;
    let y = (r.y * scale).floor() / scale;
    let right = ((r.x + r.width) * scale).ceil() / scale;
    let bottom = ((r.y + r.height) * scale).ceil() / scale;
    Rect::new(x, y, right - x, bottom - y)
}
/// Whether `quad` lies entirely within `clip`.
fn inside(quad: &Quad, clip: Rect) -> bool {
    rect_inside(quad_rect(quad), clip)
}
/// Whether a quad covering `rect` lies entirely within `clip`.
fn rect_inside(rect: Rect, clip: Rect) -> bool {
    let Rect {
        x,
        y,
        width: w,
        height: h,
    } = rect;
    x >= clip.x && y >= clip.y && x + w <= clip.x + clip.width && y + h <= clip.y + clip.height
}
/// Whether a quad covering `rect` lies entirely outside `clip`.
fn rect_outside(rect: Rect, clip: Rect) -> bool {
    let Rect {
        x,
        y,
        width: w,
        height: h,
    } = rect;
    x + w <= clip.x || y + h <= clip.y || x >= clip.x + clip.width || y >= clip.y + clip.height
}
/// A backdrop filter's corner radii (top-left, top-right, bottom-right,
/// bottom-left): a rounded panel blurs only inside its own curve.
fn blur_corners(kind: &NodeKind, bounds: Rect) -> [f32; 4] {
    match kind {
        NodeKind::Panel { quad, .. } | NodeKind::Quad(quad) => {
            decoration::shadow_corners(quad, bounds.width, bounds.height, 0.)
        }
        _ => [0.; 4],
    }
}
fn scissor(r: Rect, scale: f32, width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let x = (r.x * scale).floor().max(0.) as u32;
    let y = (r.y * scale).floor().max(0.) as u32;
    let right = ((r.x + r.width) * scale).ceil().min(width as f32) as u32;
    let bottom = ((r.y + r.height) * scale).ceil().min(height as f32) as u32;
    (right > x && bottom > y).then(|| (x, y, right - x, bottom - y))
}
fn backdrop_damage(
    scene: &Scene,
    items: &[zgx::scene::PaintItem<'_>],
    damage: &[Rect],
    viewport: Rect,
    scale: f32,
) -> Option<Vec<Rect>> {
    let dependencies: Vec<_> = items
        .iter()
        .filter_map(|item| {
            if item.effects.opacity <= 0. || item.effects.blur_radius <= 0. {
                return None;
            }
            let sampled = scene
                .blur_fade(item.id)
                .sample_bounds(item.bounds, item.effects.blur_radius, scale)?;
            let output = sampled
                .intersection(item.clip.unwrap_or(viewport))?
                .intersection(viewport)?;
            Some((output, item.effects.blur_radius))
        })
        .collect();
    (!dependencies.is_empty()).then(|| blur_damage(damage, &dependencies, viewport, scale))
}
// Each activated filter contributes its complete clipped output and sampling
// halo. Bounding merges may touch previously unrelated filters; rescan until
// all such dependencies are included. Each filter activates at most once.
fn blur_damage(damage: &[Rect], filters: &[(Rect, f32)], viewport: Rect, scale: f32) -> Vec<Rect> {
    let mut regions = merge_damage(damage, viewport, scale);
    let mut dependencies: Vec<_> = filters
        .iter()
        .filter_map(|(output, _radius)| {
            let width = (viewport.width * scale).round() as u32;
            let height = (viewport.height * scale).round() as u32;
            let output = output.intersection(viewport)?;
            // A filter samples only its own visible pixels, so damage
            // anywhere in them re-blurs all of them, and nothing beyond.
            let (x, y, w, h) = scissor(output, scale, width, height)?;
            let (left, top, right, bottom) = (x, y, x + w, y + h);
            let dependency = Rect::new(
                left as f32 / scale,
                top as f32 / scale,
                (right - left) as f32 / scale,
                (bottom - top) as f32 / scale,
            );
            Some((dependency, false))
        })
        .collect();
    loop {
        let mut changed = false;
        for (dependency, processed) in &mut dependencies {
            if !*processed && regions.iter().any(|region| region.intersects(*dependency)) {
                regions.push(*dependency);
                regions = merge_damage(&regions, viewport, scale);
                *processed = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    regions
}
fn rounded_damage(rect: Rect, viewport: Rect, scale: f32) -> Option<Rect> {
    let rect = rect.intersection(viewport)?;
    let x = (rect.x * scale).floor() / scale;
    let y = (rect.y * scale).floor() / scale;
    Some(Rect::new(
        x,
        y,
        ((rect.x + rect.width) * scale).ceil() / scale - x,
        ((rect.y + rect.height) * scale).ceil() / scale - y,
    ))
}
/// Push a panel quad. An opaque one with rounded corners or a border paints
/// exactly its fill colour away from its edges (in `shade`: past the corner
/// radius, the border and the antialiasing band of at most two device
/// pixels): that interior goes as a flat opaque quad, drawn unblended so the
/// GPU skips shading whatever it covers, and only the four bands around it
/// need the distance field and blending. Every band keeps the
/// panel's own outer edges (the right and bottom ones measured back from the
/// far edge), so the same pixels are covered and antialiased; the seams
/// between pieces lie on whole device pixels, where rounding cannot move a
/// pixel centre across them.
fn push_panel(quads: &mut Vec<Quad>, quad: Quad, scale: f32, split: bool) {
    if panel_whole(&quad, split) {
        quads.push(quad);
        return;
    }
    let radius = if quad.options[3] > 0.5 {
        quad.border.iter().copied().fold(0., f32::max)
    } else {
        quad.shape[0]
    };
    let band = radius.max(quad.shape[1] + 1.).max(0.) + 1.;
    let [x, y, width, height] = quad.rect;
    let (right, bottom) = (x + width, y + height);
    // The interior, on device pixels inside the bands.
    let (left, top) = (
        ((x + band) * scale).ceil() / scale,
        ((y + band) * scale).ceil() / scale,
    );
    let (inner_right, inner_bottom) = (
        ((right - band) * scale).floor() / scale,
        ((bottom - band) * scale).floor() / scale,
    );
    let (inner_width, inner_height) = (inner_right - left, inner_bottom - top);
    if inner_width <= 0. || inner_height <= 0. || inner_width * inner_height < PANEL_INTERIOR {
        quads.push(quad);
        return;
    }
    for rect in [
        [x, y, width, top - y],
        [x, bottom, width, inner_bottom - bottom],
        [x, top, left - x, inner_height],
        [right, top, inner_right - right, inner_height],
    ] {
        quads.push(Quad { rect, ..quad });
    }
    // Last, and opaque: drawn without blending, it hides what lies beneath
    // (the GPU skips shading fragments an opaque one covers), as the whole
    // panel's blended shader could not.
    let interior = [left, top, inner_width, inner_height];
    quads.push(Quad {
        rect: interior,
        fade: interior,
        options: [0.; 4],
        shape: [0.; 4],
        border: [0.; 4],
        ..quad
    });
}
/// Whether `push_panel` draws `quad` whole, known before its bands are
/// worked out: the interior lies inside the box, so a box under
/// `PANEL_INTERIOR` has none large enough.
#[inline(always)]
fn panel_whole(quad: &Quad, split: bool) -> bool {
    !split
        || quad.color[3] < 1.
        || quad.options[..3] != [0.; 3]
        || quad.shape[2] > 0.
        || quad.shape[3] <= 0.5
        || quad.rect != quad.fade
        || quad.rect[2] * quad.rect[3] < PANEL_INTERIOR
}
/// Where `rounded`'s corners cut nothing: the rows of its boxes below the
/// top corners and above the bottom ones, on whole device pixels. There the
/// clip covers every pixel whose centre lies in its boxes (`rounded` in
/// draw.wgsl: at least half a pixel inside an edge, full coverage), and
/// `PaintItem::clip` still cuts at their straight edges.
fn unrounded(rounded: &zgx::scene::RoundedClip, scale: f32) -> Option<Rect> {
    let mut out: Option<Rect> = None;
    for clip in rounded.iter().flatten() {
        // A feathered clip fades every edge: nothing inside it is uncut.
        if clip.feather.points() > 0. {
            return None;
        }
        let [tl, tr, br, bl] = clip.radii;
        let r = clip.rect;
        let top = r.y + tl.max(tr);
        let band = Rect::new(r.x, top, r.width, r.y + r.height - br.max(bl) - top);
        if band.width <= 0. || band.height <= 0. {
            return None;
        }
        out = Some(match out {
            None => band,
            Some(o) => o.intersection(band)?,
        });
    }
    let r = out?;
    let (left, top) = ((r.x * scale).ceil() / scale, (r.y * scale).ceil() / scale);
    let (right, bottom) = (
        ((r.x + r.width) * scale).floor() / scale,
        ((r.y + r.height) * scale).floor() / scale,
    );
    (right > left && bottom > top).then(|| Rect::new(left, top, right - left, bottom - top))
}
/// Push a quad inside rounded clip region `region`. A flat fill (a panel's
/// interior, see `push_panel`) reaching into `unmasked` goes as that part
/// without the mask, so it draws with the flat shader, and the bands around
/// it with the mask; seams lie on whole device pixels.
fn push_clipped(quads: &mut Vec<Quad>, quad: Quad, region: f32, unmasked: Option<Rect>) {
    let mut masked = quad;
    masked.mask[0] = region;
    let flat = quad.mask == NO_MASK
        && quad.options == [0.; 4]
        && quad.shape == [0.; 4]
        && quad.border == [0.; 4]
        && quad.rect == quad.fade
        && quad.rect[2] > 0.
        && quad.rect[3] > 0.;
    let Some(center) = unmasked
        .filter(|_| flat)
        .and_then(|safe| quad_rect(&quad).intersection(safe))
        .filter(|c| c.width * c.height >= PANEL_INTERIOR)
    else {
        quads.push(masked);
        return;
    };
    let [x, y, width, height] = quad.rect;
    let (right, bottom) = (x + width, y + height);
    let (c_right, c_bottom) = (center.x + center.width, center.y + center.height);
    for rect in [
        [x, y, width, center.y - y],
        [x, c_bottom, width, bottom - c_bottom],
        [x, center.y, center.x - x, center.height],
        [c_right, center.y, right - c_right, center.height],
    ] {
        if rect[2] > 0. && rect[3] > 0. {
            quads.push(Quad {
                rect,
                fade: rect,
                ..masked
            });
        }
    }
    let rect = [center.x, center.y, center.width, center.height];
    quads.push(Quad {
        rect,
        fade: rect,
        ..quad
    });
}
/// Nodes `shaped_like` remembers at most by what they show: past it, it
/// starts again.
const SHAPED_LIKE: usize = 4096;

/// Instances between draws for a region (of draws outside it, or empty
/// spare room) past which a batch from the kept frame ends rather than
/// spanning them (`batches`): holding the window's every draw, a batch
/// would otherwise take blocks of rows the damage misses. (A frame drawn
/// as usual holds what its damage reaches alone.)
const SKIPPED_SPLIT: u32 = 32;
/// Panels split only with an interior of at least this many logical pixels:
/// below, five quads cost more than shading one.
const PANEL_INTERIOR: f32 = 1024.;
/// Quads draw as four-vertex triangle strips, one per instance.
pub(crate) const QUAD_STRIP: wgpu::PrimitiveState = wgpu::PrimitiveState {
    topology: wgpu::PrimitiveTopology::TriangleStrip,
    strip_index_format: None,
    front_face: wgpu::FrontFace::Ccw,
    cull_mode: None,
    unclipped_depth: false,
    polygon_mode: wgpu::PolygonMode::Fill,
    conservative: false,
};
/// Regions a frame draws at most: each draws every batch it touches again.
const MAX_REGIONS: usize = 16;
/// Damage in at most `MAX_REGIONS` groups, each the bounds of its members:
/// rectangles sharing a cell of a grid, the finest of cells doubling from 16
/// that leaves few enough.
// Out of line: inlined, it grew `merge_damage`'s other paths (scroll's).
#[inline(never)]
fn cluster_damage(damage: &[Rect], viewport: Rect) -> Vec<Rect> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    // A grid's groups, or `None` if it leaves too many (counted as they
    // join, so a grid the search discards makes no bounds).
    let groups = |cell: f32| -> Option<Vec<Rect>> {
        let columns = (viewport.width / cell).ceil().max(1.) as usize;
        let rows = (viewport.height / cell).ceil().max(1.) as usize;
        let mut owner = vec![usize::MAX; columns * rows];
        let mut parent: Vec<usize> = (0..damage.len()).collect();
        let mut count = damage.len();
        for (i, r) in damage.iter().enumerate() {
            // The root of `i`'s group: `i` until a cell joins it to another,
            // then that one's root (each join keeps it a root).
            let mut group = i;
            let first =
                |value: f32, count: usize| ((value / cell).floor().max(0.) as usize).min(count);
            let end =
                |value: f32, count: usize| ((value / cell).ceil().max(0.) as usize).min(count);
            for row in first(r.y, rows)..end(r.y + r.height, rows) {
                for column in first(r.x, columns)..end(r.x + r.width, columns) {
                    let slot = &mut owner[row * columns + column];
                    if *slot == usize::MAX {
                        *slot = i;
                    } else {
                        let other = root(&mut parent, *slot);
                        count -= usize::from(group != other);
                        parent[group] = other;
                        group = other;
                    }
                }
            }
        }
        if count > MAX_REGIONS && cell < viewport.width.max(viewport.height) {
            return None;
        }
        let mut bounds: Vec<Option<Rect>> = vec![None; damage.len()];
        for (i, r) in damage.iter().enumerate() {
            let group = &mut bounds[root(&mut parent, i)];
            *group = Some(group.map_or(*r, |g| g.union(*r)));
        }
        Some(bounds.into_iter().flatten().collect())
    };
    // Coarser cells only merge groups, so the answer is the finest cell that
    // fits. A frame's damage is much like the last one's: search from the
    // cell that fitted last time instead of from 16 (a dashboard changing
    // everywhere doubled five or six times every frame).
    thread_local! {
        static LAST: std::cell::Cell<f32> = const { std::cell::Cell::new(16.) };
    }
    let mut cell = LAST.get().max(16.);
    let mut found = groups(cell);
    if found.is_some() {
        while cell > 16. {
            let finer = groups(cell / 2.);
            if finer.is_none() {
                break;
            }
            cell /= 2.;
            found = finer;
        }
    } else {
        loop {
            cell *= 2.;
            found = groups(cell);
            if found.is_some() {
                break;
            }
        }
    }
    LAST.set(cell);
    // A cell as large as the viewport always fits.
    found.expect("a grid fits")
}
fn merge_damage(damage: &[Rect], viewport: Rect, scale: f32) -> Vec<Rect> {
    // Each region redraws every batch it touches: nearby small ones (the
    // dots of a spinner) are fewer draws as one, for a few more pixels. The
    // pixels gained are bounded by the smaller region, so a large region
    // doesn't swallow every small one in reach, growing as it goes.
    let area = |r: Rect| r.width * r.height * scale * scale;
    let close = |a: Rect, b: Rect| {
        let (a, b) = (area(a), area(b));
        a + b + a.min(b) * 0.5 + NEAR_PIXELS
    };
    let close = |a: Rect, b: Rect| a.intersects(b) || area(a.union(b)) <= close(a, b);
    let mut regions: Vec<Rect> = Vec::new();
    let rounded: Vec<Rect>;
    let damage = if damage.len() > MAX_REGIONS {
        rounded = cluster_damage(damage, viewport);
        &rounded[..]
    } else {
        damage
    };
    for r in damage {
        let Some(mut r) = rounded_damage(*r, viewport, scale) else {
            continue;
        };
        let mut i = 0;
        while i < regions.len() {
            if close(regions[i], r) {
                r = r.union(regions.swap_remove(i));
                i = 0;
            } else {
                i += 1;
            }
        }
        regions.push(r);
    }
    regions
}

/// Text shaping and measurement without a GPU: what a renderer installs on
/// a scene (`GpuRenderer::install_text`), for laying out what is never drawn
/// (measuring a scene's update, layout and damage work on its own).
pub struct TextServices {
    fonts: Rc<RefCell<FontSystem>>,
    cache: Rc<RefCell<prepared::TextCache>>,
}
impl Default for TextServices {
    fn default() -> Self {
        Self::new()
    }
}
impl TextServices {
    /// The system's fonts (from the font cache) and an empty text cache.
    pub fn new() -> Self {
        Self {
            fonts: Rc::new(RefCell::new(font_cache::system_fonts())),
            cache: Default::default(),
        }
    }
    /// The font system it shapes and measures text with (a renderer's
    /// `text_system`): register bundled fonts here.
    pub fn text_system(&self) -> Rc<RefCell<FontSystem>> {
        self.fonts.clone()
    }
    /// Shape and measure `scene`'s text with these, as a renderer would.
    pub fn install(&self, scene: &mut Scene) {
        install_text(scene, &self.fonts, &self.cache);
    }
}
/// Install text services sharing `shared_fonts` and `shared_cache` on `scene`.
fn install_text(
    scene: &mut Scene,
    shared_fonts: &Rc<RefCell<FontSystem>>,
    shared_cache: &Rc<RefCell<prepared::TextCache>>,
) {
    let fonts = shared_fonts.clone();
    scene.set_text_measurer(move |text: &str, size: f32, max: Option<f32>| {
        let _span = zgx::profile::nested(zgx::profile::Phase::Text);
        crate::measure_text(&mut fonts.borrow_mut(), text, size, max)
    });
    let fonts = shared_fonts.clone();
    scene.set_font_text_shaper(
        move |text: &str,
              size: f32,
              width: Option<f32>,
              font: &zgx::text_layout::FontStyle|
              -> Box<dyn zgx::text_layout::TextLayout> {
            let _span = zgx::profile::nested(zgx::profile::Phase::Text);
            Box::new(crate::text::ShapedText::with_font(
                &mut fonts.borrow_mut(),
                text,
                size,
                width,
                font,
            ))
        },
    );
    let fonts = shared_fonts.clone();
    scene.set_rich_text_shaper(move |rich, width| {
        let _span = zgx::profile::nested(zgx::profile::Phase::Text);
        Box::new(crate::text::ShapedText::with_runs(
            &mut fonts.borrow_mut(),
            rich,
            width,
        ))
    });
    // Prepared text: shaped once, then measured at any width by line
    // breaking alone; the renderer draws from the same lines.
    let (fonts, cache) = (shared_fonts.clone(), shared_cache.clone());
    scene.set_rich_text_measurer(move |rich, width| {
        let _span = zgx::profile::nested(zgx::profile::Phase::Text);
        cache
            .borrow_mut()
            .measure(&mut fonts.borrow_mut(), rich, width)
    });
    // Plain text nodes, from the same prepared text.
    let (fonts, cache) = (shared_fonts.clone(), shared_cache.clone());
    scene.set_font_text_measurer(move |text, size, width, font| {
        let _span = zgx::profile::nested(zgx::profile::Phase::Text);
        cache
            .borrow_mut()
            .measure_plain(&mut fonts.borrow_mut(), text, size, font, width)
    });
    // Plain text's min-content size, from the words it was shaped into.
    let (fonts, cache) = (shared_fonts.clone(), shared_cache.clone());
    scene.set_font_min_content_measurer(move |text, size, font| {
        let _span = zgx::profile::nested(zgx::profile::Phase::Text);
        cache
            .borrow_mut()
            .min_content_plain(&mut fonts.borrow_mut(), text, size, font)
    });
    // Rich text's, likewise.
    let (fonts, cache) = (shared_fonts.clone(), shared_cache.clone());
    scene.set_rich_min_content_measurer(move |rich| {
        let _span = zgx::profile::nested(zgx::profile::Phase::Text);
        cache
            .borrow_mut()
            .min_content(&mut fonts.borrow_mut(), rich)
    });
    // Apps measuring what they have not mounted keep no glyphs for it.
    let (fonts, cache) = (shared_fonts.clone(), shared_cache.clone());
    scene.set_detached_rich_text_measurer(move |rich, width| {
        let _span = zgx::profile::nested(zgx::profile::Phase::Text);
        cache
            .borrow_mut()
            .measure_detached(&mut fonts.borrow_mut(), rich, width)
    });
}

pub mod assets;

pub mod prepared;
pub mod text;

fn create_quad_pipelines(
    device: &wgpu::Device,
) -> (
    wgpu::BindGroupLayout,
    wgpu::BindGroupLayout,
    wgpu::PipelineLayout,
) {
    let group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("quads"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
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
    // The viewport, and the frame's clip regions (`Region`).
    let viewport_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("viewport"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("quads"),
        bind_group_layouts: &[Some(&group_layout), Some(&viewport_layout)],
        immediate_size: 0,
    });
    (group_layout, viewport_layout, layout)
}

impl Drop for GpuRenderer {
    fn drop(&mut self) {
        // Release GPU textures, IOSurface layers and staging buffers before
        // polling the device so closed windows free VRAM/IOSurfaces at once
        // instead of waiting for another window's next idle trim.
        #[cfg(target_os = "macos")]
        {
            self.finish_all_direct();
            self.layer_present = None;
            self.native_surfaces = None;
        }
        self.pending.borrow_mut().take();
        self.blur_scratch = None;
        self.effects = None;
        self.spare = None;
        self.kept = None;
        self.kept_upload = None;
        self.layers.clear();
        self.backdrops.clear();
        self.images.clear();
        self.image_used.clear();
        self.viewports.clear();
        if let Some(mapped) = &mut self.mapped {
            mapped.get_mut().trim();
        }
        let _ = self.device.poll(wgpu::PollType::Poll);
    }
}

impl surface::SurfaceSource for GpuRenderer {
    type Frame = wgpu::SurfaceTexture;
    fn acquire(&mut self) -> Result<surface::Acquisition<Self::Frame>, GpuError> {
        use surface::Acquisition;
        #[cfg(windows)]
        self.match_background()?;
        Ok(match self.surface.as_ref().unwrap().get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Acquisition::Frame(frame),
            wgpu::CurrentSurfaceTexture::Timeout => Acquisition::Timeout,
            wgpu::CurrentSurfaceTexture::Occluded => Acquisition::Occluded,
            wgpu::CurrentSurfaceTexture::Lost => Acquisition::Lost,
            wgpu::CurrentSurfaceTexture::Outdated => Acquisition::Outdated,
            other => return Err(GpuError(format!("surface acquisition: {other:?}"))),
        })
    }
    fn recreate(&mut self) -> Result<(), GpuError> {
        #[cfg(all(windows, feature = "composition"))]
        if let Some(target) = &self.composition {
            self.surface = Some(target.surface(&self.instance)?);
            return Ok(());
        }
        if let Some((display, window)) = self.raw {
            // SAFETY: as `for_raw_surface`'s caller promised.
            self.surface = Some(
                unsafe {
                    self.instance
                        .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                            raw_display_handle: Some(display),
                            raw_window_handle: window,
                        })
                }
                .map_err(|e| GpuError(e.to_string()))?,
            );
            return Ok(());
        }
        self.surface = Some(
            self.instance
                .create_surface(self.window.as_ref().unwrap().clone())
                .map_err(|e| GpuError(e.to_string()))?,
        );
        #[cfg(target_os = "macos")]
        {
            self.transaction_present = false;
        }
        Ok(())
    }
    fn configure(&mut self) {
        self.surface
            .as_ref()
            .unwrap()
            .configure(&self.device, self.config.as_ref().unwrap());
        // A new swap chain shows in its visual once the tree commits.
        #[cfg(all(windows, feature = "composition"))]
        if let Some(target) = &self.composition {
            target.commit();
        }
        // Configuring restores the default count.
        #[cfg(target_os = "macos")]
        if self.wide_until.is_some() {
            self.set_drawable_count(3);
        }
    }
}

#[cfg(test)]
mod blur_damage_tests {
    use super::*;

    /// A filter samples only its own pixels: damage beside it stays local,
    /// damage inside it re-blurs the whole filter and nothing more.
    #[test]
    fn damage_outside_a_filter_is_local_and_inside_rebuilds_the_filter() {
        let viewport = Rect::new(0., 0., 500., 300.);
        let filter = (Rect::new(100., 100., 40., 30.), 2.);
        let distant = Rect::new(10., 10., 5., 5.);
        assert_eq!(
            blur_damage(&[distant], &[filter], viewport, 1.),
            vec![distant]
        );
        let beside = Rect::new(95., 110., 1., 1.);
        assert_eq!(
            blur_damage(&[beside], &[filter], viewport, 1.),
            vec![beside]
        );
        assert_eq!(
            blur_damage(&[Rect::new(101., 110., 1., 1.)], &[filter], viewport, 1.),
            vec![Rect::new(100., 100., 40., 30.)]
        );
        assert!(blur_damage(&[], &[filter], viewport, 1.).is_empty());
    }

    #[test]
    fn chained_filters_expand_to_fixed_point_independent_of_order() {
        let viewport = Rect::new(0., 0., 500., 300.);
        // Overlapping filters: rebuilding one damages the other.
        let filters = [
            (Rect::new(135., 100., 20., 20.), 2.),
            (Rect::new(120., 100., 20., 20.), 2.),
        ];
        let damage = [Rect::new(121., 105., 1., 1.)];
        let expected = vec![Rect::new(120., 100., 35., 20.)];
        assert_eq!(blur_damage(&damage, &filters, viewport, 1.), expected);
        assert_eq!(
            blur_damage(&damage, &[filters[1], filters[0]], viewport, 1.),
            expected
        );
    }

    #[test]
    fn reconstruction_covers_the_filter_pixels_across_fractional_scales() {
        for scale in [0.7, 1., 1.25, 1.3, 1.5, 1.7, 2.3] {
            let viewport = Rect::new(0., 0., 701. / scale, 503. / scale);
            for index in 0..127 {
                let output = Rect::new(
                    (index * 37 % 680) as f32 / scale + 0.017,
                    (index * 19 % 480) as f32 / scale + 0.031,
                    7.71,
                    8.13,
                );
                for radius in [0.0001, 0.33334, 1.17, 11.31, 1000.] {
                    let (x, y, w, h) = scissor(output, scale, 701, 503).unwrap();
                    let regions = blur_damage(&[output], &[(output, radius)], viewport, scale);
                    assert_eq!(regions.len(), 1);
                    let (dx, dy, dw, dh) = scissor(regions[0], scale, 701, 503).unwrap();
                    assert!(dx <= x && dy <= y);
                    assert!(dx + dw >= x + w && dy + dh >= y + h);
                }
            }
        }
    }

    #[test]
    fn fractional_output_rounds_to_whole_pixels_whatever_the_radius() {
        let viewport = Rect::new(0., 0., 400., 300.);
        // At 1.25x the output spans physical [12, 26).
        let regions = blur_damage(
            &[Rect::new(10.2, 10.2, 1., 1.)],
            &[(Rect::new(10.1, 10.1, 10.1, 10.1), 0.25)],
            viewport,
            1.25,
        );
        let (x, y, width, height) = scissor(regions[0], 1.25, 500, 375).unwrap();
        assert!(x <= 12 && y <= 12 && x + width >= 26 && y + height >= 26);
        assert!(width < 20 && height < 20);
        let huge = blur_damage(
            &[Rect::new(0., 0., 1., 1.)],
            &[(Rect::new(0., 0., 1., 1.), 10000.)],
            viewport,
            1.,
        );
        assert_eq!(huge, vec![Rect::new(0., 0., 1., 1.)]);
    }
}

pub mod canvas;

pub mod decoration;

pub mod svg;

#[cfg(test)]
mod native_surface_shader_tests {
    #[test]
    fn nv12_compute_shader_validates_on_the_available_gpu_backend() {
        let gpu = super::GpuRenderer::new(4, 4).unwrap();
        let shader = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("NV12 portable validation"),
                source: wgpu::ShaderSource::Wgsl(include_str!("native_surface.wgsl").into()),
            });
        let _pipeline = gpu
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("NV12 validation"),
                layout: None,
                module: &shader,
                entry_point: Some("convert"),
                compilation_options: Default::default(),
                cache: None,
            });
    }
}

// macOS writes shared textures directly; the paths tested are the others'.
#[cfg(all(test, not(target_os = "macos")))]
mod texel_upload_tests {
    use super::*;
    use zgx::scene::{Color, Layout, Style};

    /// Images keep their channels whichever way texels reach the GPU: the
    /// adapter's own (an upload pass where CPU and GPU share memory) and the
    /// queue copy every other adapter takes, forced here.
    #[test]
    fn images_keep_red_and_blue_through_either_upload_path() {
        let image = Arc::new(
            zgx::image::ImageData::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap(),
        );
        for copied in [false, true] {
            let mut gpu = GpuRenderer::new(40, 20).unwrap();
            if copied {
                gpu.mapped = None;
            }
            let mut scene = Scene::new(40., 20.);
            scene.set_kind(scene.root(), NodeKind::Container(Layout::Overlay));
            scene.append(
                scene.root(),
                NodeKind::Rect(Color(0, 0, 0, 255)),
                Style {
                    width: Some(40.),
                    height: Some(20.),
                    ..Default::default()
                },
            );
            scene.append(
                scene.root(),
                NodeKind::Image(image.clone()),
                Style {
                    width: Some(40.),
                    height: Some(20.),
                    ..Default::default()
                },
            );
            let report = scene.flush();
            gpu.render(&scene, &report.damage).unwrap();
            let pixels = gpu.readback().unwrap();
            let pixel = |x: usize| &pixels[(10 * 40 + x) * 4..(10 * 40 + x) * 4 + 4];
            assert_eq!(pixel(2), &[255, 0, 0, 255], "left, copied={copied}");
            assert_eq!(pixel(37), &[0, 0, 255, 255], "right, copied={copied}");
        }
    }
}
/// wgpu's instance flags for the build, as zgx sets them: no indirect-call
/// validation (zgx draws nothing indirect; it would compile a compute shader
/// while creating the device, a few milliseconds of startup), and in release
/// builds no names for the driver. wgpu names every command list and object
/// it makes otherwise, several a frame (Direct3D 12's `SetName`: 16 K cycles
/// a frame of `animation_workload` on Windows). `WGPU_DISCARD_HAL_LABELS=0`
/// brings them back for a capture (`with_env`, applied after).
fn instance_flags(build: wgpu::InstanceFlags, release: bool) -> wgpu::InstanceFlags {
    let mut flags = build - wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL;
    flags.set(wgpu::InstanceFlags::DISCARD_HAL_LABELS, release);
    flags
}

#[cfg(test)]
mod instance_flags_tests {
    use super::instance_flags;
    use wgpu::InstanceFlags as F;

    #[test]
    fn release_builds_give_the_driver_no_names() {
        for build in [F::from_build_config(), F::debugging(), F::empty()] {
            let release = instance_flags(build, true);
            assert!(release.contains(F::DISCARD_HAL_LABELS));
            assert!(!release.contains(F::VALIDATION_INDIRECT_CALL));
            let debug = instance_flags(build, false);
            assert!(!debug.contains(F::DISCARD_HAL_LABELS));
            assert!(!debug.contains(F::VALIDATION_INDIRECT_CALL));
            // Everything else is wgpu's for the build.
            let rest = !(F::DISCARD_HAL_LABELS | F::VALIDATION_INDIRECT_CALL);
            assert_eq!(release & rest, build & rest);
        }
    }
}

#[cfg(test)]
mod keep_room_tests {
    use super::keep_room;

    #[test]
    fn a_spike_of_quads_is_given_back_and_steady_frames_keep_their_room() {
        let mut quads: Vec<[u8; 128]> = Vec::new();
        let mut peak = 0;
        let frame = |quads: &mut Vec<[u8; 128]>, peak: &mut usize, used: usize| {
            quads.clear();
            quads.resize(used, [0; 128]);
            keep_room(quads, peak);
        };
        // Steady frames, a little above and below each other: no shrinking.
        for i in 0..200 {
            frame(&mut quads, &mut peak, 3000 + (i % 7) * 100);
        }
        let steady = quads.capacity();
        for i in 0..200 {
            frame(&mut quads, &mut peak, 3000 + (i % 7) * 100);
            assert_eq!(quads.capacity(), steady, "steady frames keep their room");
        }
        // One frame of a long page: the room grows, then goes back.
        frame(&mut quads, &mut peak, 60_000);
        assert!(quads.capacity() >= 60_000);
        for _ in 0..300 {
            frame(&mut quads, &mut peak, 3000);
        }
        assert!(
            quads.capacity() <= 2 * 3000,
            "a spike's room is given back: {}",
            quads.capacity()
        );
        // Small vectors are left alone.
        let mut small: Vec<[u8; 128]> = Vec::with_capacity(400);
        let mut small_peak = 0;
        for _ in 0..200 {
            small.clear();
            small.push([0; 128]);
            keep_room(&mut small, &mut small_peak);
        }
        assert_eq!(small.capacity(), 400);
    }
}

#[cfg(test)]
mod copy_blocker_tests {
    use super::*;
    use zgx::{
        compose::prelude::{rgba, *},
        widgets::Ui,
    };

    /// A node painting over a scroll view keeps its scroll from being a copy
    /// of the pixels drawn, and devtools' note names it; with nothing over
    /// it, or a box that draws nothing, the same scroll copies.
    #[test]
    fn a_node_over_a_scroll_view_is_named_as_what_keeps_it_from_copying() {
        for covered in [false, true] {
            let mut ui = Ui::new(160., 120.);
            let offset = ui.signal(0_f32);
            let rows = virtual_list(
                offset.clone(),
                24.,
                2,
                || 1000,
                |i| i,
                |_, key, _| {
                    div().size(144., 24.).bg(if key % 2 == 0 {
                        rgb(0x223344)
                    } else {
                        rgb(0x334455)
                    })
                },
            )
            .w(160.)
            .h(100.)
            .p(8.)
            .bg(rgb(0x101820));
            let empty = div().absolute().left(0.).top(0.).size(160., 120.).rounded(8.);
            let mut root = overlay()
                .w(160.)
                .h(120.)
                .bg(rgb(0x000000))
                .child(rows)
                .child(empty);
            if covered {
                root = root.child(
                    div()
                        .absolute()
                        .left(40.)
                        .top(20.)
                        .size(80., 60.)
                        .bg(rgba(0xffffff80)),
                );
            }
            ui.mount(root);
            ui.prepare_frame();
            ui.scene.borrow_mut().flush();
            offset.set(14.);
            ui.prepare_frame();
            let damage = ui.scene.borrow_mut().flush().damage;
            let scene = ui.scene.borrow();
            let scroll = scene.scroll_moves().last().expect("it moved").clone();
            let blocker = copy_blocker(&scene, &scroll, &damage, 1., &mut Vec::new());
            if covered {
                let Some(blocker @ CopyBlocker::Over(_)) = blocker else {
                    panic!("the square over the list keeps it from copying: {blocker:?}");
                };
                let said = blocker.describe(&scene);
                assert!(
                    said.contains("draws over it") && said.starts_with('@'),
                    "{said}"
                );
            } else {
                assert_eq!(blocker, None);
            }
        }
    }

    /// A list filling a card with rounded corners still copies, and the
    /// card's corners, which hold still, repaint where they are and where
    /// the copy puts them; a square card leaves nothing to repaint.
    #[test]
    fn a_rounded_card_around_a_scroll_view_repaints_its_corners() {
        for radius in [0_f32, 12.] {
            let mut ui = Ui::new(160., 120.);
            let offset = ui.signal(0_f32);
            let rows = virtual_list(
                offset.clone(),
                24.,
                2,
                || 1000,
                |i| i,
                |_, _, _| div().size(160., 24.).bg(rgb(0x223344)),
            )
            .w(160.)
            .h(120.);
            let card = div()
                .w(160.)
                .h(120.)
                .bg(rgb(0x101820))
                .rounded(radius)
                .overflow_hidden()
                .child(rows);
            ui.mount(card);
            ui.prepare_frame();
            ui.scene.borrow_mut().flush();
            offset.set(14.);
            ui.prepare_frame();
            let damage = ui.scene.borrow_mut().flush().damage;
            let scene = ui.scene.borrow();
            let scroll = scene.scroll_moves().last().expect("it moved").clone();
            assert_eq!(
                copy_blocker(&scene, &scroll, &damage, 1., &mut Vec::new()),
                None
            );
            let corners = still_corners(&scene, &scroll, 1.).expect("not feathered");
            if radius == 0. {
                assert!(corners.is_empty(), "{corners:?}");
                continue;
            }
            // The foot's right corner, and where moving up 14 puts it.
            for (x, y) in [(148., 108.), (148., 94.)] {
                assert!(
                    corners.iter().any(|c| c.x <= x
                        && c.y <= y
                        && c.x + c.width >= x + 12.
                        && c.y + c.height >= y + 12.),
                    "({x}, {y}) in {corners:?}"
                );
            }
        }
    }

    /// A list in a bordered, rounded card that lays it out past the box its
    /// border leaves (wider, or up over the top edge), as a page pinned to
    /// the card's outer width is: the copy, with what the planner repaints
    /// drawn fresh over it, matches a fresh render. Before, the card's clip
    /// didn't hold the whole view, so nothing repainted and its corners and
    /// edge were stamped down the page. A button holding still over the list
    /// repaints the same way.
    #[test]
    fn a_scroll_view_past_its_cards_rounded_clip_repaints_what_the_clip_cuts() {
        let (w, h) = (300_usize, 200_usize);
        for (width, top) in [(282., 0.), (300., 0.), (282., -1.)] {
            let mut ui = Ui::new(w as f32, h as f32);
            ui.scene.borrow_mut().set_pixel_scale(1.);
            let offset = ui.signal(40_f32);
            let list = scroll(offset.clone())
                .absolute()
                .left(0.)
                .top(top)
                .w(width)
                .h(182.)
                .bg(rgb(0x1c1c1c))
                .child(div().w(200.).h(1000.).bg(rgb(0x262626)));
            let card = div()
                .w(284.)
                .h(184.)
                .bg(rgb(0x303030))
                .rounded(10.)
                .border(1.)
                .border_color(rgb(0x888888))
                .overflow_hidden()
                .child(list);
            ui.mount(
                overlay()
                    .w(w as f32)
                    .h(h as f32)
                    .bg(rgb(0))
                    .p(8.)
                    .child(card)
                    .child(
                        div()
                            .absolute()
                            .left(150.)
                            .top(90.)
                            .size(40., 20.)
                            .rounded(6.)
                            .bg(rgba(0xff8800a0)),
                    )
                    .child(
                        // Along the foot, thinner than the strip scrolled in.
                        div()
                            .absolute()
                            .left(20.)
                            .top(185.)
                            .size(200., 6.)
                            .bg(rgba(0x0088ff80)),
                    ),
            );
            ui.prepare_frame();
            ui.scene.borrow_mut().flush();
            let fresh = |ui: &Ui| {
                let mut gpu = GpuRenderer::new(w as u32, h as u32).unwrap();
                gpu.render(&ui.scene.borrow(), &[Rect::new(0., 0., w as f32, h as f32)])
                    .unwrap();
                gpu.readback().unwrap()
            };
            let mut before = fresh(&ui);
            for to in [30_f32, 50., 20.] {
                offset.set(to);
                ui.prepare_frame();
                let damage = ui.scene.borrow_mut().flush().damage;
                let scene = ui.scene.borrow();
                let scroll = scene.scroll_moves().last().expect("it moved").clone();
                let mut cuts = still_corners(&scene, &scroll, 1.).expect("not feathered");
                let blocker = copy_blocker(&scene, &scroll, &damage, 1., &mut cuts);
                assert_eq!(blocker, None);
                drop(scene);
                let after = fresh(&ui);
                // The previous frame moved, then repainted where the flush
                // and the planner say, as a copying renderer draws it.
                let mut copied = before.clone();
                let (c, dy) = (scroll.clip, scroll.dy as i32);
                let (y, bottom) = (c.y as i32, (c.y + c.height) as i32);
                for row in y.max(y + dy)..bottom.min(bottom + dy) {
                    let at = |row: i32| (row as usize * w + c.x as usize) * 4;
                    let span = c.width as usize * 4;
                    copied[at(row)..at(row) + span]
                        .copy_from_slice(&before[at(row - dy)..at(row - dy) + span]);
                }
                for region in damage.iter().chain(&cuts) {
                    let Some((x, y, rw, rh)) = scissor(*region, 1., w as u32, h as u32) else {
                        continue;
                    };
                    for row in y..y + rh {
                        let at = (row as usize * w + x as usize) * 4;
                        let span = rw as usize * 4;
                        copied[at..at + span].copy_from_slice(&after[at..at + span]);
                    }
                }
                let wrong = (0..w * h)
                    .filter(|i| copied[i * 4..i * 4 + 4] != after[i * 4..i * 4 + 4])
                    .count();
                assert_eq!(wrong, 0, "width {width}, top {top}, scroll to {to}");
                before = after;
            }
        }
    }

    #[test]
    fn base_strips_partition_around_hole() {
        // 1320x880 @ 2x = 2640x1760, typical page hole inset past rounded corners.
        let hole = Rect::new(7.2, 98.3, 1305.6, 759.4);
        let strips = compute_base_strips(hole, 2640, 1760, 2.0).expect("large hole activates strips");
        assert_eq!(strips.len(), 4);
        let strip_px: u64 = strips.iter().map(|((_, _, w, h), _)| *w as u64 * *h as u64).sum();
        // Snapped inward: hx0=ceil(14.4)=15, hy0=ceil(196.6)=197, hx1=floor(2625.6)=2625, hy1=floor(1715.4)=1715.
        let hole_px = (2625 - 15) as u64 * (1715 - 197) as u64;
        assert_eq!(strip_px + hole_px, 2640 * 1760);
        // Strips are pairwise disjoint and never overlap the snapped hole.
        for i in 0..strips.len() {
            let (ax, ay, aw, ah) = strips[i].0;
            assert!(aw > 0 && ah > 0);
            let overlaps_hole = ax < 2625 && ax + aw > 15 && ay < 1715 && ay + ah > 197;
            assert!(!overlaps_hole, "strip {i} overlaps hole");
            for j in i + 1..strips.len() {
                let (bx, by, bw, bh) = strips[j].0;
                let overlaps = ax < bx + bw && ax + aw > bx && ay < by + bh && ay + ah > by;
                assert!(!overlaps, "strips {i} and {j} overlap");
            }
        }
        // Small hole (<50% of window) stays full-window.
        assert!(compute_base_strips(Rect::new(100., 100., 400., 400.), 2640, 1760, 2.0).is_none());
    }
}
