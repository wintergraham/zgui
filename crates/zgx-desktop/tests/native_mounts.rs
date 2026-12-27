//! macOS, on the main thread (`fn main`): a native view stays in its window
//! while its node paints nothing, hidden, whatever keeps it from painting,
//! and joins it before it has ever painted. An app may wait for its view to
//! join the window before it starts what draws there (a browser engine), and
//! a page taken out of its window loses its keyboard focus and may drop its
//! frame. One page at two nodes is where the node that shows has it. Real
//! AppKit views in real windows, never shown (`ZGX_OFFSCREEN`).
#[cfg(not(target_os = "macos"))]
fn main() {}
#[cfg(target_os = "macos")]
fn main() {
    // `cargo test` lists and filters what it runs: this is one test.
    if std::env::args().any(|arg| arg == "--list") {
        return;
    }
    mac::run();
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    };
    use objc2_app_kit::NSView;
    use std::{cell::Cell, rc::Rc, time::Duration};
    use zgx::{compose::prelude::*, native_view::NativeContent, reactive::Signal};
    use zgx_desktop::{Application, WindowOptions};

    define_class!(
        // SAFETY: NSView asks nothing of its subclasses, this one has no
        // `Drop`, and the method's signature is AppKit's.
        #[unsafe(super(NSView))]
        #[thread_kind = MainThreadOnly]
        #[name = "ZgxTestCountedView"]
        #[ivars = Cell<u32>]
        struct Counted;
        impl Counted {
            #[unsafe(method(viewDidMoveToWindow))]
            fn moved(&self) {
                self.ivars().set(self.ivars().get() + 1);
            }
        }
    );
    impl Counted {
        fn new() -> Retained<Self> {
            let mtm = MainThreadMarker::new().expect("the main thread");
            let this = Self::alloc(mtm).set_ivars(Cell::new(0));
            // SAFETY: NSView's `init`.
            unsafe { msg_send![super(this), init] }
        }
        fn content(view: &Retained<Self>) -> NativeContent {
            let view: Retained<NSView> = Retained::into_super(view.clone());
            NativeContent::Platform(Rc::new(view))
        }
        /// How often it joined a window or left one.
        fn moves(&self) -> u32 {
            self.ivars().get()
        }
        fn parent(&self) -> Option<Retained<NSView>> {
            // SAFETY: read on the main thread, its superview alive.
            unsafe { self.superview() }
        }
        fn state(&self) -> String {
            format!(
                "in a window: {}, hidden: {}, window changes: {}",
                self.window().is_some(),
                self.isHiddenOrHasHiddenAncestor(),
                self.moves()
            )
        }
    }

    /// What keeps a node from painting.
    #[derive(Clone, Copy, Debug)]
    enum Away {
        Hidden,
        Invisible,
        Transparent,
        InTransparent,
        Empty,
        Clipped,
    }
    const AWAYS: [Away; 6] = [
        Away::Hidden,
        Away::Invisible,
        Away::Transparent,
        Away::InTransparent,
        Away::Empty,
        Away::Clipped,
    ];

    /// A cell holding `content`, away as `how` says while `away`.
    fn cell(content: NativeContent, how: Away, away: &Signal<bool>) -> View {
        let (outer, inner) = (away.clone(), away.clone());
        div()
            .w(300.)
            .h(40.)
            .overflow_hidden()
            .reactive_style(move || match (outer.get(), how) {
                (true, Away::InTransparent) => Styles::new().opacity(0.),
                _ => Styles::new(),
            })
            .child(native_view(content).reactive_style(move || {
                let shown = Styles::new().w(300.).h(40.);
                match (inner.get(), how) {
                    (true, Away::Hidden) => shown.hidden(),
                    (true, Away::Invisible) => shown.invisible(),
                    (true, Away::Transparent) => shown.opacity(0.),
                    (true, Away::Empty) => shown.w(0.).h(0.),
                    (true, Away::Clipped) => shown.absolute().top(500.),
                    _ => shown,
                }
            }))
    }

    fn check(ok: bool, what: impl FnOnce() -> String) {
        if !ok {
            println!("native_mounts: FAILED: {}", what());
            std::process::exit(1);
        }
    }
    /// Until `done`, for a few seconds at most.
    async fn until(done: impl Fn() -> bool) {
        for _ in 0..100 {
            if done() {
                return;
            }
            zgx::timer::sleep(Duration::from_millis(50)).await;
        }
    }

    pub(super) fn run() {
        // SAFETY: before any thread is made.
        unsafe { std::env::set_var("ZGX_OFFSCREEN", "1") };
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(90));
            println!("native_mounts: FAILED: still running after 90 s");
            std::process::exit(1);
        });
        let options = |title: &str| WindowOptions {
            title: title.into(),
            width: 320.,
            height: 400.,
            ..Default::default()
        };
        Application::new()
            .window(options("Native views"))
            .run(move |cx| {
                let away = cx.ui.signal(true);
                let views: Vec<(Away, Retained<Counted>)> =
                    AWAYS.iter().map(|how| (*how, Counted::new())).collect();
                // One view at two nodes, one of them hidden.
                let first = cx.ui.signal(true);
                let twice = Counted::new();
                let shared = Counted::content(&twice);
                let at = |on: bool| {
                    let first = first.clone();
                    native_view(shared.clone()).reactive_style(move || {
                        let shown = Styles::new().w(300.).h(if on { 30. } else { 50. });
                        match first.get() == on {
                            true => shown,
                            false => shown.hidden(),
                        }
                    })
                };
                let mut root = column().w(320.).h(400.);
                for (how, view) in &views {
                    root = root.child(cell(Counted::content(view), *how, &away));
                }
                let handle = cx.render(root.child(at(true).id("a")).child(at(false).id("b")));
                let (windows, natives) = (cx.windows.clone(), cx.native_diagnostics());
                cx.tasks.spawn(async move {
                    // From the start, before any has painted.
                    until(|| views.iter().all(|(_, view)| view.window().is_some())).await;
                    let mut parents = Vec::new();
                    for (how, view) in &views {
                        check(view.window().is_some(), || {
                            format!("{how:?} from the start: {}", view.state())
                        });
                        parents.push(view.parent());
                    }
                    for (step, now) in [
                        ("from the start", true),
                        ("shown", false),
                        ("away again", true),
                        ("shown again", false),
                    ] {
                        away.set(now);
                        until(|| {
                            views
                                .iter()
                                .all(|(_, view)| view.isHiddenOrHasHiddenAncestor() == now)
                        })
                        .await;
                        for ((how, view), parent) in views.iter().zip(&parents) {
                            check(
                                view.isHiddenOrHasHiddenAncestor() == now
                                    && view.moves() == 1
                                    && view.parent() == *parent,
                                || format!("{how:?} {step}: {}", view.state()),
                            );
                        }
                        println!("native_mounts: {step}");
                    }

                    // One view at two nodes: where it shows, one mount.
                    let (a, b) = (handle.find("a").unwrap(), handle.find("b").unwrap());
                    for (on, shows, height) in [(true, a, 30.), (false, b, 50.), (true, a, 30.)] {
                        first.set(on);
                        let at = || -> Vec<_> {
                            natives
                                .natives()
                                .into_iter()
                                .filter(|report| report.node == a || report.node == b)
                                .map(|report| {
                                    let height = report.frame.map(|frame| frame.height);
                                    (report.node, report.hidden, height)
                                })
                                .collect()
                        };
                        let wanted = vec![(shows, false, Some(height))];
                        until(|| at() == wanted).await;
                        check(at() == wanted, || {
                            format!("one view at two nodes: {:?}, not {wanted:?}", at())
                        });
                        check(!twice.isHiddenOrHasHiddenAncestor(), || twice.state());
                    }
                    println!("native_mounts: one view at two nodes");

                    // A window's only native view, never painted: it joins,
                    // and leaves with its node, though neither paints.
                    let lone = Counted::new();
                    let content = Counted::content(&lone);
                    let mounted = Rc::new(std::cell::RefCell::new(None));
                    let given = mounted.clone();
                    windows.open(options("One hidden"), move |cx| {
                        let on = cx.ui.signal(false);
                        *given.borrow_mut() = Some(on.clone());
                        cx.render(div().p(20.).child(text("Page")).child(switch(
                            move || on.get(),
                            move |on, _| match on {
                                true => native_view(content.clone()).w(300.).h(40.).hidden(),
                                false => div(),
                            },
                        )));
                    });
                    until(|| mounted.borrow().is_some()).await;
                    zgx::timer::sleep(Duration::from_millis(400)).await;
                    let mounted = mounted.borrow().clone().expect("the second window");
                    for on in [true, false, true] {
                        mounted.set(on);
                        until(|| lone.window().is_some() == on).await;
                        check(
                            lone.window().is_some() == on
                                && (!on || lone.isHiddenOrHasHiddenAncestor()),
                            || format!("a hidden view alone, mounted {on}: {}", lone.state()),
                        );
                    }
                    println!("native_mounts: ok");
                    std::process::exit(0);
                });
            })
            .unwrap();
        panic!("the app ended before its checks did");
    }
}
