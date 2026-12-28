use std::sync::Arc;
use zgx::{canvas::Canvas, scene::Scene, svg::SvgData};
#[test]
fn finite_extreme_raster_dimensions_return_errors_without_overflow_or_allocation() {
    let source = b"<svg xmlns='http://www.w3.org/2000/svg' width='1' height='1'/>";
    assert!(zgx_gpu::assets::decode_svg(source, u32::MAX, u32::MAX).is_err());
    let canvas = Canvas::default();
    for (w, h, scale) in [
        (f32::MAX, f32::MAX, 1.),
        (f32::MAX, 100., f32::MAX),
        (1., f32::MAX, 1.),
    ] {
        assert!(zgx_gpu::canvas::rasterize(&canvas, w, h, scale).is_err());
        let mut cache = zgx_gpu::svg::SvgCache::default();
        let source = Arc::new(SvgData::new(&source[..]).unwrap());
        assert!(
            cache
                .get(Scene::new(1., 1.).root(), &source, w, h, scale)
                .is_err()
        );
        assert_eq!(cache.bytes(), 0);
        assert_eq!(cache.rasterizations(), 0);
    }
}

/// An offscreen target larger than the device's largest texture is refused,
/// and the one it had stays; a zero size gets a pixel. (A window's, one
/// spanning several high-density displays, is kept within the limit instead:
/// `effective_resize_size`'s own tests.)
#[test]
fn a_target_is_kept_within_the_device_s_texture_limit() {
    let Ok(mut gpu) = zgx_gpu::GpuRenderer::new(64, 64) else {
        eprintln!("no GPU here");
        return;
    };
    let max = gpu.context().max_texture_dimension();
    assert!(gpu.try_resize(max + 4096, 0).is_err());
    assert_eq!(gpu.readback().unwrap().len(), 64 * 64 * 4);
    assert!(gpu.resize(max, 0));
    assert_eq!(gpu.readback().unwrap().len(), max as usize * 4);
}
