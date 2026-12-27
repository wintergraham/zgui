//! Windows: a driver's filter that has no DLL to know it by is noticed by the
//! pixels it changes in a presented buffer, and the window then leaves the
//! swap chain whose buffers are its retained frame. Buffers that come back as
//! they were given change nothing.
#![cfg(windows)]
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    platform::{
        run_on_demand::EventLoopExtRunOnDemand,
        windows::{EventLoopBuilderExtWindows, WindowAttributesExtWindows},
    },
    window::{Window, WindowId},
};
use zgx::scene::*;
use zgx_gpu::GpuRenderer;

fn draw(gpu: &mut GpuRenderer) {
    let mut scene = Scene::new(200., 120.);
    let damage = scene.flush().damage;
    gpu.render(&scene, &damage).unwrap();
    gpu.present().unwrap();
}

/// Presents for up to `time`; whether a filter was noticed.
fn noticed(gpu: &mut GpuRenderer, time: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < time && !gpu.presents_filtered() {
        draw(gpu);
        std::thread::sleep(Duration::from_millis(16));
    }
    gpu.presents_filtered()
}

struct App;
impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_title("zgx altered present test")
            .with_inner_size(winit::dpi::PhysicalSize::new(200, 120))
            .with_active(false)
            .with_no_redirection_bitmap(true);
        let window = Arc::new(event_loop.create_window(attributes).unwrap());
        let mut gpu =
            GpuRenderer::for_window_with_transparency(window.clone(), None, false).unwrap();
        assert!(
            !noticed(&mut gpu, Duration::from_secs(5)),
            "nothing draws into its buffers"
        );
        assert_eq!(
            zgx_gpu::system::in_use().unwrap().own_swap_chain,
            Some(true)
        );
        // SAFETY: Nothing else in this process reads or writes the environment now.
        unsafe { std::env::set_var("ZGX_DXGI_FILTER", "1") };
        assert!(
            noticed(&mut gpu, Duration::from_secs(10)),
            "its buffers come back changed"
        );

        drop(gpu);
        let mut gpu = GpuRenderer::for_window_with_transparency(window, None, false).unwrap();
        draw(&mut gpu);
        assert_eq!(
            zgx_gpu::system::in_use().unwrap().own_swap_chain,
            Some(false)
        );
        assert!(!gpu.presents_filtered(), "whole copies are filtered once");
        event_loop.exit();
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}

#[test]
fn a_filter_is_noticed_by_what_it_draws() {
    let mut event_loop = EventLoop::builder().with_any_thread(true).build().unwrap();
    event_loop.run_app_on_demand(&mut App).unwrap();
}
