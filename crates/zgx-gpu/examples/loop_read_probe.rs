//! Why a read of a window may miss a loop a layer plays (`tests/baked_loops.rs`
//! and `tests/zoomed_layers.rs`, "red 0"): makes that window over and over and
//! prints which cells of the loop's sheet are blank as soon as its frame was
//! presented, once the GPU is done, and 100 ms later, beside what
//! `shown_pixels` read. A cell blank to the end was never drawn, and the loop
//! blinks on screen as well; one that fills in was read too early; none blank
//! and a read without red means the read looks in the wrong place. Seconds.
//!
//! Run (macOS): cargo run --release -p zgx-gpu --example loop_read_probe
//! [windows] (10).
#[cfg(not(target_os = "macos"))]
fn main() {
    println!("layers play loops on macOS alone");
}

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{rc::Rc, time::Duration};
    use zgx::scene::*;
    use zgx_gpu::GpuRenderer;

    fn fixed(width: f32, height: f32) -> Style {
        Style {
            width: Some(width),
            height: Some(height),
            ..Default::default()
        }
    }
    fn show(scene: &mut Scene, gpu: &mut GpuRenderer) -> Result<(), Box<dyn std::error::Error>> {
        let damage = scene.flush().damage;
        gpu.render(scene, &damage)?;
        gpu.present()?;
        Ok(())
    }
    /// The cells without red.
    fn blank(gpu: &GpuRenderer) -> Vec<usize> {
        let sheets = gpu.debug_loop_cells();
        let cells = sheets.first().map_or(&[][..], |cells| cells);
        (0..cells.len()).filter(|at| cells[*at][2] == 0).collect()
    }

    let windows: usize = std::env::args()
        .nth(1)
        .map_or(10, |v| v.parse().expect("windows"));
    let mut missed = 0;
    for window in 0..windows {
        let host = objc2_quartz_core::CALayer::new();
        let mut gpu = GpuRenderer::debug_for_layer(host, 400, 400)?;
        gpu.set_scale_factor(2.);
        let mut scene = Scene::new(200., 200.);
        gpu.install_text(&mut scene);
        let root = scene.root();
        scene.set_kind(root, NodeKind::Container(Layout::Overlay));
        let blue = NodeKind::Rect(Color(0, 0, 255, 255));
        scene.append(root, blue, fixed(200., 200.));
        let red = NodeKind::Rect(Color(255, 0, 0, 255));
        let node = scene.append(root, red, fixed(20., 20.));
        scene.set_transform(node, Transform { x: 40., y: 40. });
        show(&mut scene, &mut gpu)?;
        let frames = (0..30).map(|at| (1. - at as f32 / 60., 0.)).collect();
        let baked = Rc::new(BakedLoop::new(frames, 30., Box::new(|| {})));
        scene.set_baked_loop(node, Some(baked.clone()));
        show(&mut scene, &mut gpu)?;
        let presented = blank(&gpu);
        let at = baked.started.elapsed();
        let (width, _, pixels) = gpu.shown_pixels().ok_or("nothing shown")?;
        let read = pixels[(100 * width as usize + 100) * 4 + 2];
        let done = blank(&gpu);
        std::thread::sleep(Duration::from_millis(100));
        let later = blank(&gpu);
        let (_, _, pixels) = gpu.shown_pixels().ok_or("nothing shown")?;
        let again = pixels[(100 * width as usize + 100) * 4 + 2];
        missed += usize::from(read <= 120);
        println!(
            "window {window}: {} sheet, read {:.1} ms into the loop (cell {}): red {read}, \
             100 ms later {again}\n  blank cells: presented {presented:?}, GPU done {done:?}, \
             later {later:?}",
            gpu.debug_loop_sheets().len(),
            at.as_secs_f64() * 1e3,
            (at.as_secs_f64() * 30.) as u64 % 30,
        );
    }
    println!("{missed} of {windows} reads missed the loop");
    Ok(())
}
