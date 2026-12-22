//! Directional and per-side progressive backdrop blur metadata on `Scene` and `Styled`.
use zgx::compose::prelude::*;
use zgx::layout::Length;
use zgx::scene::{BlurFade, BlurSide, Effects, Layout, NodeKind, Rect, Scene, Style};
use zgx::widgets::Ui;

#[test]
fn blur_fade_normalization_and_bounds() {
    assert_eq!(
        BlurFade::sides(0., -5., f32::NAN, 0.).normalize(),
        BlurFade::None
    );
    assert_eq!(
        BlurFade::sides(12., -1., f32::INFINITY, 8.).normalize(),
        BlurFade::sides(12., 0., 0., 8.)
    );
    let from = BlurFade::from_top().start(-4.).to(80.).normalize();
    assert_eq!(
        from,
        BlurFade::From {
            side: BlurSide::Top,
            start: Length::Px(0.),
            end: Length::Px(80.),
        }
    );
    let box_rect = Rect::new(10., 20., 400., 300.);
    assert_eq!(
        BlurFade::from_top().to(80.).active_bounds(box_rect),
        Some(Rect::new(10., 20., 400., 80.))
    );
    assert_eq!(
        BlurFade::from_bottom().to(80.).active_bounds(box_rect),
        Some(Rect::new(10., 240., 400., 80.))
    );
    assert_eq!(
        BlurFade::from_left().to(120.).active_bounds(box_rect),
        Some(Rect::new(10., 20., 120., 300.))
    );
    assert_eq!(
        BlurFade::from_right().to(120.).active_bounds(box_rect),
        Some(Rect::new(290., 20., 120., 300.))
    );
    assert_eq!(BlurFade::from_top().to(0.).active_bounds(box_rect), None);
    let sampled = BlurFade::from_top()
        .to(80.)
        .sample_bounds(box_rect, 16., 2.)
        .unwrap();
    assert!(sampled.height >= 80. && sampled.height < 120.);
}

#[test]
fn set_blur_fade_damages_blurred_node_and_clears_on_remove() {
    let mut scene = Scene::new(200., 200.);
    scene.set_kind(scene.root(), NodeKind::Container(Layout::Overlay));
    let node = scene.append(
        scene.root(),
        NodeKind::Container(Layout::Overlay),
        Style {
            width: Some(100.),
            height: Some(60.),
            ..Default::default()
        },
    );
    scene.set_effects(
        node,
        Effects {
            blur_radius: 12.,
            ..Default::default()
        },
    );
    scene.flush();
    assert_eq!(scene.blur_fade(node), BlurFade::None);
    scene.set_blur_fade(node, BlurFade::from_top().to(40.));
    assert_eq!(scene.blur_fade(node), BlurFade::from_top().to(40.));
    let frame = scene.flush();
    assert!(!frame.damage.is_empty());
    // Setting the same fade again does not damage.
    scene.set_blur_fade(node, BlurFade::from_top().to(40.));
    assert!(scene.flush().damage.is_empty());
    scene.remove(node);
    scene.flush();
}

#[test]
fn compose_blur_fade_updates_reactively() {
    let mut ui = Ui::new(200., 200.);
    let active = ui.signal(true);
    let read = active.clone();
    let root = ui.mount(div().size(200., 80.).blur(16.).reactive_style(move || {
        if read.get() {
            Styles::new().blur_fade(BlurFade::from_top())
        } else {
            Styles::new()
        }
    }));
    assert_eq!(
        ui.scene.borrow().blur_fade(root.node()),
        BlurFade::from_top()
    );
    active.set(false);
    assert_eq!(ui.scene.borrow().blur_fade(root.node()), BlurFade::None);
}

#[test]
fn directional_blur_damage_stays_tight_to_sample_bounds() {
    let mut scene = Scene::new(400., 600.);
    scene.set_pixel_scale(2.);
    scene.set_kind(scene.root(), NodeKind::Container(Layout::Overlay));
    let dot = scene.append(
        scene.root(),
        NodeKind::Rect(zgx::scene::Color(255, 0, 0, 255)),
        Style {
            width: Some(20.),
            height: Some(20.),
            ..Default::default()
        },
    );
    scene.set_transform(dot, zgx::scene::Transform { x: 100., y: 400. });
    let halo_dot = scene.append(
        scene.root(),
        NodeKind::Rect(zgx::scene::Color(0, 255, 0, 255)),
        Style {
            width: Some(10.),
            height: Some(10.),
            ..Default::default()
        },
    );
    scene.set_transform(halo_dot, zgx::scene::Transform { x: 100., y: 84. });
    let overlay = scene.append(
        scene.root(),
        NodeKind::Rect(zgx::scene::Color(0, 0, 0, 0)),
        Style {
            width: Some(400.),
            height: Some(600.),
            ..Default::default()
        },
    );
    scene.set_effects(
        overlay,
        Effects {
            blur_radius: 16.,
            ..Default::default()
        },
    );
    scene.set_blur_fade(overlay, BlurFade::from_top().to(80.));
    scene.flush();

    // Mutating far outside sample_bounds does not expand damage to the overlay.
    scene.set_kind(dot, NodeKind::Rect(zgx::scene::Color(0, 0, 255, 255)));
    let frame = scene.flush();
    assert_eq!(frame.damage, vec![Rect::new(100., 400., 20., 20.)]);

    // Mutating inside the Gaussian halo past `to` expands to sample_bounds (not 600px).
    scene.set_kind(
        halo_dot,
        NodeKind::Rect(zgx::scene::Color(255, 255, 0, 255)),
    );
    let frame = scene.flush();
    assert!(
        frame
            .damage
            .iter()
            .any(|r| r.y == 0. && r.width == 400. && r.height >= 80. && r.height < 120.),
        "halo damage should expand to tight sample_bounds, got {:?}",
        frame.damage
    );
}
