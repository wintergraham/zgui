//! Windows: once NVIDIA's Game Filter is loaded in the process, a window stops
//! presenting its retained frame's own buffers, which the filter draws into at
//! each present, and presents whole copies of a target it never sees.
#![cfg(windows)]
use std::sync::Arc;
use windows::{Win32::System::LibraryLoader::LoadLibraryW, core::HSTRING};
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

struct App;
impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let attributes = Window::default_attributes()
            .with_title("zgx present filter test")
            .with_inner_size(winit::dpi::PhysicalSize::new(200, 120))
            .with_active(false)
            .with_no_redirection_bitmap(true);
        let window = Arc::new(event_loop.create_window(attributes).unwrap());
        let mut gpu =
            GpuRenderer::for_window_with_transparency(window.clone(), None, false).unwrap();
        draw(&mut gpu);
        assert_eq!(
            zgx_gpu::system::in_use().unwrap().own_swap_chain,
            Some(true)
        );
        assert!(!gpu.presents_filtered(), "no filter is loaded");

        // Any library under the filter's name stands in for it.
        let dir = std::env::temp_dir().join(format!("zgx-present-filter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let filter = dir.join("NvCamera64.dll");
        let system = std::env::var("SystemRoot").unwrap();
        std::fs::copy(format!("{system}\\System32\\version.dll"), &filter).unwrap();
        // SAFETY: A system library's copy; it stays loaded for the process.
        unsafe { LoadLibraryW(&HSTRING::from(filter.as_path())) }.unwrap();
        assert!(
            gpu.presents_filtered(),
            "the filter would draw into the retained frame"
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
fn a_loaded_filter_takes_the_window_off_its_own_swap_chain() {
    let mut event_loop = EventLoop::builder().with_any_thread(true).build().unwrap();
    event_loop.run_app_on_demand(&mut App).unwrap();
}
