//! How long a frame waits for the GPU while it is encoded, when frames come
//! in bursts faster than the GPU draws them (a tab switched): a full window of
//! translucent layers, as many as make the GPU take about 6 ms a frame, all
//! drawn again every frame. A burst is 6 frames, then a rest in which the GPU
//! catches up. The upload ring has four buffers, so the fifth frame of a burst
//! finds them all in flight: it should wait for the first frame, not for all
//! four. A frame alone after such a rest is timed too: a GPU that rested runs
//! slower at first, and the first frame of a burst with it. About 30 seconds.
//!
//! Run (macOS): cargo run --release -p zgx-gpu --example upload_wait_bench
//! [bursts] [layers] (120, and measured; give the count one run printed to
//! another to compare them on the same frames).
#[cfg(not(target_os = "macos"))]
fn main() {
    println!("frames are encoded with Metal directly on macOS alone");
}

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::time::{Duration, Instant};
    use zgx::{compose::prelude::*, scene::Color, widgets::Ui};
    use zgx_gpu::GpuRenderer;

    const WIDTH: f32 = 1600.;
    const HEIGHT: f32 = 1000.;
    const SCALE: f32 = 2.;
    const BURST: usize = 6;
    /// What the GPU should take a frame, in ms.
    const FRAME: f64 = 6.;

    /// A window of `layers` translucent layers, and a frame of it drawn whole:
    /// how long `render` took, in ms.
    fn window(
        layers: usize,
    ) -> Result<
        (
            GpuRenderer,
            impl FnMut(&mut GpuRenderer) -> Result<f64, zgx_gpu::GpuError>,
        ),
        Box<dyn std::error::Error>,
    > {
        let mut gpu = GpuRenderer::new((WIDTH * SCALE) as u32, (HEIGHT * SCALE) as u32)?;
        gpu.set_scale_factor(SCALE);
        let mut ui = Ui::new(WIDTH, HEIGHT);
        gpu.install_text(&mut ui.scene.borrow_mut());
        let tint = ui.signal(0_u8);
        let mut view = overlay().w(WIDTH).h(HEIGHT).bg(rgb(0x14181f));
        for layer in 0..layers {
            let tint = tint.clone();
            view =
                view.child(div().w(WIDTH).h(HEIGHT).reactive_style(move || {
                    Styles::new().bg(Color(tint.get(), layer as u8, 128, 8))
                }));
        }
        ui.mount(view);
        let frame = move |gpu: &mut GpuRenderer| {
            tint.set(tint.get().wrapping_add(1));
            ui.prepare_frame();
            let damage = ui.scene.borrow_mut().flush().damage;
            let started = Instant::now();
            gpu.render(&ui.scene.borrow(), &damage)?;
            Ok(started.elapsed().as_secs_f64() * 1e3)
        };
        Ok((gpu, frame))
    }

    let mut args = std::env::args().skip(1);
    let bursts: usize = args.next().map_or(120, |v| v.parse().expect("bursts"));
    let given: Option<usize> = args.next().map(|v| v.parse().expect("layers"));
    // A frame rendered and waited for, the median of a few: the GPU's time,
    // and the little the CPU takes.
    let mut layers = given.unwrap_or(16);
    let alone = loop {
        let (mut gpu, mut frame) = window(layers)?;
        let mut times = Vec::new();
        for _ in 0..12 {
            let started = Instant::now();
            frame(&mut gpu)?;
            gpu.debug_finish();
            times.push(started.elapsed().as_secs_f64() * 1e3);
        }
        times.sort_by(f64::total_cmp);
        let alone = times[times.len() / 2];
        if given.is_some() || alone >= FRAME || layers >= 2048 {
            break alone;
        }
        layers *= 2;
    };
    let (mut gpu, mut frame) = window(layers)?;
    for _ in 0..12 {
        frame(&mut gpu)?;
        gpu.debug_finish();
    }
    let mut rested = Vec::new();
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        let started = Instant::now();
        frame(&mut gpu)?;
        gpu.debug_finish();
        rested.push(started.elapsed().as_secs_f64() * 1e3);
    }
    std::thread::sleep(Duration::from_millis(100));
    let metal = gpu.debug_metal_frames();
    let mut frames = Vec::new();
    let mut totals = Vec::new();
    let mut places = vec![Vec::new(); BURST];
    for _ in 0..bursts {
        let mut total = 0.;
        for place in &mut places {
            let took = frame(&mut gpu)?;
            total += took;
            place.push(took);
            frames.push(took);
        }
        totals.push(total);
        gpu.debug_finish();
        std::thread::sleep(Duration::from_millis(100));
    }
    let direct = gpu.debug_metal_frames() - metal;
    if direct != frames.len() as u64 {
        println!(
            "only {direct} of {} frames went straight to Metal: this measures nothing",
            frames.len()
        );
        std::process::exit(1);
    }
    let at = |values: &mut Vec<f64>, q: f64| {
        values.sort_by(f64::total_cmp);
        values[((values.len() - 1) as f64 * q).round() as usize]
    };
    println!("{layers} layers, {alone:.1} ms a frame waited for; {bursts} bursts of {BURST}");
    println!(
        "a frame waited for after a rest: median {:.2} ms, p95 {:.2} ms",
        at(&mut rested, 0.5),
        at(&mut rested, 0.95)
    );
    let over = frames.iter().filter(|took| **took > 2. * alone).count();
    println!(
        "render: median {:.2} ms, p95 {:.2} ms, max {:.2} ms; {over} of {} frames over two GPU frames",
        at(&mut frames, 0.5),
        at(&mut frames, 0.95),
        at(&mut frames, 1.),
        frames.len(),
    );
    for (place, times) in places.iter_mut().enumerate() {
        println!(
            "  frame {} of a burst: median {:.2} ms",
            place + 1,
            at(times, 0.5)
        );
    }
    println!(
        "a burst's frames together: median {:.2} ms, p95 {:.2} ms",
        at(&mut totals, 0.5),
        at(&mut totals, 0.95)
    );
    Ok(())
}
