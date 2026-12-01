// SPDX-License-Identifier: MIT OR Apache-2.0

#[cfg(not(feature = "std"))]
use alloc::boxed::Box;
#[cfg(feature = "no_std")]
use core_maths::CoreFloat;

use core::fmt;
use swash::scale::{image::Content, ScaleContext};
use swash::scale::{Render, Source, StrikeWith};
use swash::zeno::{Format, Vector};

use crate::{CacheKey, CacheKeyFlags, Color, FontSystem, HashMap};

pub use swash::scale::image::{Content as SwashContent, Image as SwashImage};
pub use swash::zeno::{Angle, Command, Placement, Transform};

/// zgx: light automatic hinting for outline fonts that carry none of their
/// own, off Apple platforms.
///
/// swash hints through skrifa, which runs a font's TrueType instructions
/// whenever it has a `prep` or `fpgm` table, and its automatic hinter only
/// when it has neither. A font with no glyph instructions but a few bytes of
/// `prep` (Geist sets its dropout control there and nothing else) is then
/// left unhinted: its baseline-to-x-height and cap height land on fractions
/// of a pixel, so every horizontal stroke at its top and bottom is a
/// two-row gray smear at 100% to 150% (ASK-2). Such a font is hinted here by
/// skrifa's automatic hinter in its light mode (FreeType's `slight`):
/// vertical only, so the glyphs keep their shapes, advances and subpixel
/// positions, but their horizontal edges meet whole pixels.
///
/// macOS draws its own text unhinted and its displays are 2x, so there
/// glyphs are drawn as they were.
#[derive(Default)]
pub(crate) struct LightHinter {
    /// Each font's glyph styles, when it is one to hint (`needs_hinting`).
    fonts: HashMap<fontdb::ID, Option<skrifa::outline::GlyphStyles>>,
    /// Hinting at a size, weight and optical size of a font.
    instances: HashMap<(fontdb::ID, u16, u16, u32), Option<skrifa::outline::HintingInstance>>,
}

impl fmt::Debug for LightHinter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad("LightHinter { .. }")
    }
}

const LIGHT_HINTING: bool = cfg!(not(target_vendor = "apple"));

/// Whether a font is TrueType outlines with no hinting of its own (no glyph
/// instructions, no font program, no control values) and no colour glyphs.
fn needs_hinting(font: &skrifa::FontRef<'_>) -> bool {
    use skrifa::raw::TableProvider as _;
    let has = |tag: &[u8; 4]| {
        font.table_data(skrifa::Tag::new(tag))
            .is_some_and(|data| !data.as_bytes().is_empty())
    };
    has(b"glyf")
        && !has(b"fpgm")
        && !has(b"cvt ")
        && font
            .maxp()
            .ok()
            .and_then(|maxp| maxp.max_size_of_instructions())
            .unwrap_or(0)
            == 0
        && ![b"COLR", b"CBDT", b"sbix", b"SVG "].into_iter().any(has)
}

/// A zeno path from skrifa's outline.
#[derive(Default)]
struct Pen(Vec<Command>);

impl skrifa::outline::OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(Command::MoveTo(Vector::new(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(Command::LineTo(Vector::new(x, y)));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0
            .push(Command::QuadTo(Vector::new(cx0, cy0), Vector::new(x, y)));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.push(Command::CurveTo(
            Vector::new(cx0, cy0),
            Vector::new(cx1, cy1),
            Vector::new(x, y),
        ));
    }
    fn close(&mut self) {
        self.0.push(Command::Close);
    }
}

/// The glyph's mask, light-hinted (`LightHinter`), or `None` to draw it as
/// swash does.
fn light_hinted_image(
    font_system: &mut FontSystem,
    hinter: &mut LightHinter,
    cache_key: CacheKey,
) -> Option<SwashImage> {
    use skrifa::outline::{
        DrawSettings, Engine, GlyphStyles, HintingInstance, HintingOptions, SmoothMode, Target,
    };
    use skrifa::MetadataProvider as _;
    use swash::zeno::{Mask, Origin};
    if !LIGHT_HINTING
        || cache_key.flags.intersects(
            CacheKeyFlags::DISABLE_HINTING | CacheKeyFlags::FAKE_ITALIC | CacheKeyFlags::PIXEL_FONT,
        )
    {
        return None;
    }
    if matches!(hinter.fonts.get(&cache_key.font_id), Some(None)) {
        return None;
    }
    let index = font_system.db().face(cache_key.font_id)?.index;
    let font = font_system.get_font(cache_key.font_id, cache_key.font_weight)?;
    let face = skrifa::FontRef::from_index(font.data(), index).ok()?;
    let outlines = face.outline_glyphs();
    let styles = hinter
        .fonts
        .entry(cache_key.font_id)
        .or_insert_with(|| needs_hinting(&face).then(|| GlyphStyles::new(&outlines)))
        .clone()?;
    let size = f32::from_bits(cache_key.font_size_bits);
    let key = (
        cache_key.font_id,
        cache_key.font_weight.0,
        cache_key.font_optical,
        cache_key.font_size_bits,
    );
    if !hinter.instances.contains_key(&key) && hinter.instances.len() >= 64 {
        hinter.instances.clear();
    }
    let instance = hinter
        .instances
        .entry(key)
        .or_insert_with(|| {
            let wght = (skrifa::Tag::new(b"wght"), f32::from(cache_key.font_weight.0));
            let opsz = (cache_key.font_optical > 0)
                .then(|| (skrifa::Tag::new(b"opsz"), f32::from(cache_key.font_optical)));
            let location = face.axes().location(core::iter::once(wght).chain(opsz));
            HintingInstance::new(
                &outlines,
                skrifa::instance::Size::new(size),
                &location,
                HintingOptions {
                    engine: Engine::Auto(Some(styles)),
                    target: Target::Smooth {
                        mode: SmoothMode::Light,
                        symmetric_rendering: true,
                        preserve_linear_metrics: true,
                    },
                },
            )
            .ok()
        })
        .as_ref()?;
    let glyph = outlines.get(skrifa::GlyphId::new(u32::from(cache_key.glyph_id)))?;
    let mut pen = Pen::default();
    glyph
        .draw(DrawSettings::hinted(instance, false), &mut pen)
        .ok()?;
    let offset = Vector::new(cache_key.x_bin.as_float(), cache_key.y_bin.as_float());
    let (data, placement) = Mask::new(&pen.0[..])
        .format(Format::Alpha)
        .origin(Origin::BottomLeft)
        .offset(offset)
        .render_offset(offset)
        // (Sized first, as swash does: unsized, a bottom-left origin's top
        // is placed as if the mask had no height.)
        .inspect(|_, _, _| {})
        .render();
    Some(SwashImage {
        source: Source::Outline,
        content: Content::Mask,
        placement,
        data,
    })
}

fn swash_image(
    font_system: &mut FontSystem,
    context: &mut ScaleContext,
    hinter: &mut LightHinter,
    cache_key: CacheKey,
) -> Option<SwashImage> {
    if let Some(image) = light_hinted_image(font_system, hinter, cache_key) {
        return Some(image);
    }
    let Some(font) = font_system.get_font(cache_key.font_id, cache_key.font_weight) else {
        log::warn!("did not find font {:?}", cache_key.font_id);
        return None;
    };

    let variable_width = font
        .as_swash()
        .variations()
        .find_by_tag(swash::Tag::from_be_bytes(*b"wght"));

    // Build the scaler
    let mut scaler = context
        .builder(font.as_swash())
        .size(f32::from_bits(cache_key.font_size_bits))
        .hint(!cache_key.flags.contains(CacheKeyFlags::DISABLE_HINTING));
    if let Some(variation) = variable_width {
        let wght = (
            swash::Tag::from_be_bytes(*b"wght"),
            // zgx: upstream's `f32::clamp` panicked on an axis whose minimum
            // is above its maximum.
            crate::clamp_to_axis(
                f32::from(cache_key.font_weight.0),
                variation.min_value(),
                variation.max_value(),
            ),
        );
        // zgx: and the optical size it was shaped at.
        let opsz = (cache_key.font_optical > 0).then(|| {
            (swash::Tag::from_be_bytes(*b"opsz"), f32::from(cache_key.font_optical))
        });
        scaler = scaler.normalized_coords(
            font.as_swash()
                .variations()
                .normalized_coords(std::iter::once(wght).chain(opsz)),
        );
    } else if cache_key.font_optical > 0 {
        scaler = scaler.normalized_coords(font.as_swash().variations().normalized_coords([(
            swash::Tag::from_be_bytes(*b"opsz"),
            f32::from(cache_key.font_optical),
        )]));
    }
    let mut scaler = scaler.build();

    // Compute the fractional offset-- you'll likely want to quantize this
    // in a real renderer
    let offset = if cache_key.flags.contains(CacheKeyFlags::PIXEL_FONT) {
        Vector::new(
            cache_key.x_bin.as_float().round(),
            cache_key.y_bin.as_float().round(),
        )
    } else {
        Vector::new(cache_key.x_bin.as_float(), cache_key.y_bin.as_float())
    };

    // Select our source order
    Render::new(&[
        // Color outline with the first palette
        Source::ColorOutline(0),
        // Color bitmap with best fit selection mode
        Source::ColorBitmap(StrikeWith::BestFit),
        // Standard scalable outline
        Source::Outline,
    ])
    // Select a subpixel format
    .format(Format::Alpha)
    // Apply the fractional offset
    .offset(offset)
    .transform(if cache_key.flags.contains(CacheKeyFlags::FAKE_ITALIC) {
        Some(Transform::skew(
            Angle::from_degrees(14.0),
            Angle::from_degrees(0.0),
        ))
    } else {
        None
    })
    // Render the image
    .render(&mut scaler, cache_key.glyph_id)
}

fn swash_outline_commands(
    font_system: &mut FontSystem,
    context: &mut ScaleContext,
    cache_key: CacheKey,
) -> Option<Box<[swash::zeno::Command]>> {
    use swash::zeno::PathData as _;

    let Some(font) = font_system.get_font(cache_key.font_id, cache_key.font_weight) else {
        log::warn!("did not find font {:?}", cache_key.font_id);
        return None;
    };

    let variable_width = font
        .as_swash()
        .variations()
        .find_by_tag(swash::Tag::from_be_bytes(*b"wght"));

    // Build the scaler
    let mut scaler = context
        .builder(font.as_swash())
        .size(f32::from_bits(cache_key.font_size_bits))
        .hint(!cache_key.flags.contains(CacheKeyFlags::DISABLE_HINTING));
    if let Some(variation) = variable_width {
        let wght = (
            swash::Tag::from_be_bytes(*b"wght"),
            // zgx: upstream's `f32::clamp` panicked on an axis whose minimum
            // is above its maximum.
            crate::clamp_to_axis(
                f32::from(cache_key.font_weight.0),
                variation.min_value(),
                variation.max_value(),
            ),
        );
        // zgx: and the optical size it was shaped at.
        let opsz = (cache_key.font_optical > 0).then(|| {
            (swash::Tag::from_be_bytes(*b"opsz"), f32::from(cache_key.font_optical))
        });
        scaler = scaler.normalized_coords(
            font.as_swash()
                .variations()
                .normalized_coords(std::iter::once(wght).chain(opsz)),
        );
    } else if cache_key.font_optical > 0 {
        scaler = scaler.normalized_coords(font.as_swash().variations().normalized_coords([(
            swash::Tag::from_be_bytes(*b"opsz"),
            f32::from(cache_key.font_optical),
        )]));
    }
    let mut scaler = scaler.build();

    // Scale the outline
    let mut outline = scaler
        .scale_outline(cache_key.glyph_id)
        .or_else(|| scaler.scale_color_outline(cache_key.glyph_id))?;

    if cache_key.flags.contains(CacheKeyFlags::FAKE_ITALIC) {
        outline.transform(&Transform::skew(
            Angle::from_degrees(14.0),
            Angle::from_degrees(0.0),
        ));
    }

    // Get the path information of the outline
    let path = outline.path();

    // Return the commands
    Some(path.commands().collect())
}

/// Cache for rasterizing with the swash scaler
pub struct SwashCache {
    context: ScaleContext,
    hinter: LightHinter,
    pub image_cache: HashMap<CacheKey, Option<SwashImage>>,
    pub outline_command_cache: HashMap<CacheKey, Option<Box<[swash::zeno::Command]>>>,
}

impl fmt::Debug for SwashCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad("SwashCache { .. }")
    }
}

impl SwashCache {
    /// Create a new swash cache
    pub fn new() -> Self {
        Self {
            context: ScaleContext::new(),
            hinter: LightHinter::default(),
            image_cache: HashMap::default(),
            outline_command_cache: HashMap::default(),
        }
    }

    /// Create a swash Image from a cache key, without caching results
    pub fn get_image_uncached(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<SwashImage> {
        swash_image(font_system, &mut self.context, &mut self.hinter, cache_key)
    }

    /// Create a swash Image from a cache key, caching results
    pub fn get_image(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> &Option<SwashImage> {
        self.image_cache
            .entry(cache_key)
            .or_insert_with(|| {
                swash_image(font_system, &mut self.context, &mut self.hinter, cache_key)
            })
    }

    /// Creates outline commands
    pub fn get_outline_commands(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<&[swash::zeno::Command]> {
        self.outline_command_cache
            .entry(cache_key)
            .or_insert_with(|| swash_outline_commands(font_system, &mut self.context, cache_key))
            .as_deref()
    }

    /// Creates outline commands, without caching results
    pub fn get_outline_commands_uncached(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
    ) -> Option<Box<[swash::zeno::Command]>> {
        swash_outline_commands(font_system, &mut self.context, cache_key)
    }

    /// Enumerate pixels in an Image, use `with_image` for better performance
    pub fn with_pixels<F: FnMut(i32, i32, Color)>(
        &mut self,
        font_system: &mut FontSystem,
        cache_key: CacheKey,
        base: Color,
        mut f: F,
    ) {
        if let Some(image) = self.get_image(font_system, cache_key) {
            let x = image.placement.left;
            let y = -image.placement.top;

            match image.content {
                Content::Mask => {
                    let mut i = 0;
                    for off_y in 0..image.placement.height as i32 {
                        for off_x in 0..image.placement.width as i32 {
                            //TODO: blend base alpha?
                            f(
                                x + off_x,
                                y + off_y,
                                Color((u32::from(image.data[i]) << 24) | base.0 & 0xFF_FF_FF),
                            );
                            i += 1;
                        }
                    }
                }
                Content::Color => {
                    let mut i = 0;
                    for off_y in 0..image.placement.height as i32 {
                        for off_x in 0..image.placement.width as i32 {
                            //TODO: blend base alpha?
                            f(
                                x + off_x,
                                y + off_y,
                                Color::rgba(
                                    image.data[i],
                                    image.data[i + 1],
                                    image.data[i + 2],
                                    image.data[i + 3],
                                ),
                            );
                            i += 4;
                        }
                    }
                }
                Content::SubpixelMask => {
                    log::warn!("TODO: SubpixelMask");
                }
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use swash::{FontRef, Setting, Tag};

    // variations() resizes context.coords in place (stale values persist),
    // whereas using normalized_coords() clears and replaces them.
    #[test]
    fn no_coord_leakage_across_fonts() {
        let [Ok(sfns), Ok(sfns_italic)] = [
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/SFNSItalic.ttf",
        ]
        .map(std::fs::read) else {
            return;
        };
        let regular = FontRef::from_index(&sfns, 0).unwrap();
        let italic = FontRef::from_index(&sfns_italic, 0).unwrap();
        let wght = Tag::from_be_bytes(*b"wght");

        let render = |ctx: &mut ScaleContext, font: FontRef, weight: f32, use_normalized| {
            let mut b = ctx.builder(font).size(16.0).hint(true);
            if use_normalized {
                b = b.normalized_coords(font.variations().normalized_coords([(wght, weight)]));
            } else {
                b = b.variations(std::iter::once(Setting {
                    tag: wght,
                    value: weight,
                }));
            }
            Render::new(&[Source::Outline])
                .format(Format::Alpha)
                .render(&mut b.build(), 36)
        };

        // reference: regular@400 with no prior context
        let mut ctx = ScaleContext::new();
        let reference = render(&mut ctx, regular, 400.0, false).map(|i| i.data);

        // variations(): pollute ctx with italic@700, then render regular@400
        let mut ctx = ScaleContext::new();
        render(&mut ctx, italic, 700.0, false);
        let not_normalized = render(&mut ctx, regular, 400.0, false).map(|i| i.data);

        // normalized_coords(): same sequence
        let mut ctx = ScaleContext::new();
        render(&mut ctx, italic, 700.0, true);
        let normalized = render(&mut ctx, regular, 400.0, true).map(|i| i.data);

        assert_ne!(not_normalized, reference, "variations leak across fonts");
        assert_eq!(
            normalized, reference,
            "normalized_coords match clean render"
        );
    }
}
