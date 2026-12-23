//! A precision touchpad's two fingers on Windows, as a trackpad's on macOS.
//!
//! Windows tells a window that doesn't ask about them only `WM_MOUSEWHEEL`:
//! motion with no word of the fingers touching, lifting, or the coasting
//! after them. DirectManipulation, which moves WinUI's, Edge's and Chromium's
//! pages, says all of it. As those browsers do, the window's touchpad contacts
//! go to a viewport nothing shows (`DM_POINTERHITTEST`, `SetContact`), and how
//! far its content is carried is read back at each display refresh as pixels
//! scrolled, in the phases winit reports for a Mac's trackpad. What it does
//! not take (a mouse's wheel, an older touchpad's emulated one, a finger on
//! the screen) comes as before.
//!
//! `ZGX_TOUCHPAD=0` leaves a touchpad to the wheel messages.
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::DirectManipulation::{
            DIRECTMANIPULATION_CONFIGURATION_INTERACTION, DIRECTMANIPULATION_CONFIGURATION_RAILS_X,
            DIRECTMANIPULATION_CONFIGURATION_RAILS_Y, DIRECTMANIPULATION_CONFIGURATION_SCALING,
            DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_INERTIA,
            DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X,
            DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y, DIRECTMANIPULATION_INERTIA,
            DIRECTMANIPULATION_INTERACTION_BEGIN, DIRECTMANIPULATION_INTERACTION_END,
            DIRECTMANIPULATION_INTERACTION_TYPE, DIRECTMANIPULATION_READY,
            DIRECTMANIPULATION_RUNNING, DIRECTMANIPULATION_STATUS,
            DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE, DirectManipulationManager,
            IDirectManipulationContent, IDirectManipulationFrameInfoProvider,
            IDirectManipulationInteractionEventHandler,
            IDirectManipulationInteractionEventHandler_Impl, IDirectManipulationManager,
            IDirectManipulationUpdateManager, IDirectManipulationViewport,
            IDirectManipulationViewport2, IDirectManipulationViewportEventHandler,
            IDirectManipulationViewportEventHandler_Impl,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            Input::Pointer::GetPointerType,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                DM_POINTERHITTEST, POINTER_INPUT_TYPE, PT_TOUCHPAD, WM_NCDESTROY,
            },
        },
    },
    core::implement,
};
use windows_core::Ref;
use winit::{
    event::TouchPhase,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};

/// What the fingers did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Touch {
    /// They scrolled, or the scroll coasts on after them (`momentum`), by
    /// `delta` physical pixels the content moves right and down.
    Scroll {
        phase: TouchPhase,
        momentum: bool,
        delta: (f64, f64),
    },
    /// They pinched: the content is this many times what it was.
    Pinch(f32),
}

/// The viewport's size, in pixels: any will do, as nothing shows it and its
/// content has no edges.
const VIEWPORT: i32 = 1000;
const SUBCLASS_ID: usize = 0x7a67_7470;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Rest,
    Scroll,
    Coast,
    Pinch,
}
/// The gesture, from the viewport's statuses and where its content is.
struct Gesture {
    state: State,
    /// The content's scale and place, as last told.
    scale: f32,
    at: (f32, f32),
}
impl Default for Gesture {
    fn default() -> Self {
        Self {
            state: State::Rest,
            scale: 1.,
            at: (0., 0.),
        }
    }
}
impl Gesture {
    fn go(&mut self, to: State, out: &mut VecDeque<Touch>) {
        let from = std::mem::replace(&mut self.state, to);
        if from == to {
            return;
        }
        let mut tell = |phase, momentum| {
            out.push_back(Touch::Scroll {
                phase,
                momentum,
                delta: (0., 0.),
            });
        };
        match from {
            State::Scroll => tell(TouchPhase::Ended, false),
            State::Coast => tell(TouchPhase::Ended, true),
            State::Rest | State::Pinch => {}
        }
        match to {
            State::Scroll => tell(TouchPhase::Started, false),
            State::Coast => tell(TouchPhase::Started, true),
            State::Rest | State::Pinch => {}
        }
    }
    /// The content is at `at`, `scale` its size.
    fn moved(&mut self, scale: f32, at: (f32, f32), out: &mut VecDeque<Touch>) {
        // Windows has been seen to say 0 (Chromium's handler).
        if !(scale > 0. && at.0.is_finite() && at.1.is_finite()) {
            return;
        }
        let scaled = (scale - self.scale).abs() > 1e-5 * scale.max(self.scale);
        let delta = (at.0 - self.at.0, at.1 - self.at.1);
        if !scaled && delta == (0., 0.) {
            return;
        }
        // One gesture is a scroll or a pinch. A slow pinch may begin as a
        // scroll; once a pinch, the content's drift under it is noise.
        if (scale - 1.).abs() > 1e-5 {
            self.go(State::Pinch, out);
        } else if self.state == State::Rest {
            self.go(State::Scroll, out);
        }
        match self.state {
            State::Pinch if scaled => out.push_back(Touch::Pinch(scale / self.scale)),
            State::Scroll | State::Coast => out.push_back(Touch::Scroll {
                phase: TouchPhase::Moved,
                momentum: self.state == State::Coast,
                delta: (f64::from(delta.0), f64::from(delta.1)),
            }),
            State::Rest | State::Pinch => {}
        }
        self.scale = scale;
        self.at = at;
    }
    /// The viewport went from `previous` to `current`. Whether its content is
    /// to be put back where it started, for the next gesture.
    fn status(
        &mut self,
        current: DIRECTMANIPULATION_STATUS,
        previous: DIRECTMANIPULATION_STATUS,
        out: &mut VecDeque<Touch>,
    ) -> bool {
        if current == previous {
            return false;
        }
        match current {
            // The fingers lifted, and it goes on.
            DIRECTMANIPULATION_INERTIA if self.state == State::Scroll => {
                self.go(State::Coast, out);
            }
            // Fingers caught it coasting: a gesture of their own.
            DIRECTMANIPULATION_RUNNING if previous == DIRECTMANIPULATION_INERTIA => {
                self.go(State::Rest, out);
            }
            DIRECTMANIPULATION_READY => {
                self.go(State::Rest, out);
                let moved = self.scale != 1. || self.at != (0., 0.);
                // Before the content goes back, so going back is no scroll.
                (self.scale, self.at) = (1., (0., 0.));
                return moved;
            }
            _ => {}
        }
        false
    }
}

struct Shared {
    gesture: RefCell<Gesture>,
    told: RefCell<VecDeque<Touch>>,
    /// Between an interaction's begin and end, coasting included: the
    /// viewport is moved on at each refresh.
    interacting: Cell<bool>,
    wake: Box<dyn Fn()>,
}
#[implement(
    IDirectManipulationViewportEventHandler,
    IDirectManipulationInteractionEventHandler
)]
struct Handler(Rc<Shared>);
impl IDirectManipulationViewportEventHandler_Impl for Handler_Impl {
    fn OnViewportStatusChanged(
        &self,
        viewport: Ref<IDirectManipulationViewport>,
        current: DIRECTMANIPULATION_STATUS,
        previous: DIRECTMANIPULATION_STATUS,
    ) -> windows_core::Result<()> {
        // Borrowed only here: putting the content back may call in again.
        let reset =
            self.0
                .gesture
                .borrow_mut()
                .status(current, previous, &mut self.0.told.borrow_mut());
        if reset && let Some(viewport) = viewport.as_ref() {
            let size = VIEWPORT as f32;
            // SAFETY: the viewport that called, on its thread.
            unsafe { viewport.ZoomToRect(0., 0., size, size, false)? };
        }
        (self.0.wake)();
        Ok(())
    }
    fn OnViewportUpdated(
        &self,
        _viewport: Ref<IDirectManipulationViewport>,
    ) -> windows_core::Result<()> {
        Ok(())
    }
    fn OnContentUpdated(
        &self,
        _viewport: Ref<IDirectManipulationViewport>,
        content: Ref<IDirectManipulationContent>,
    ) -> windows_core::Result<()> {
        let mut transform = [0f32; 6];
        // SAFETY: writes the six numbers of a local.
        unsafe { content.ok()?.GetContentTransform(&mut transform)? };
        self.0.gesture.borrow_mut().moved(
            transform[0],
            (transform[4], transform[5]),
            &mut self.0.told.borrow_mut(),
        );
        Ok(())
    }
}
impl IDirectManipulationInteractionEventHandler_Impl for Handler_Impl {
    fn OnInteraction(
        &self,
        _viewport: Ref<IDirectManipulationViewport2>,
        interaction: DIRECTMANIPULATION_INTERACTION_TYPE,
    ) -> windows_core::Result<()> {
        match interaction {
            DIRECTMANIPULATION_INTERACTION_BEGIN => self.0.interacting.set(true),
            DIRECTMANIPULATION_INTERACTION_END => {
                self.0.interacting.set(false);
                // Nothing moves the viewport on from here: a gesture it
                // hasn't said is over is.
                let mut told = self.0.told.borrow_mut();
                self.0.gesture.borrow_mut().go(State::Rest, &mut told);
            }
            _ => return Ok(()),
        }
        (self.0.wake)();
        Ok(())
    }
}

/// The window procedure's part: hands the viewport the touchpad's contacts.
struct Contacts {
    viewport: IDirectManipulationViewport,
    /// The subclass is installed, holding a reference to this.
    attached: Cell<bool>,
}
/// A window's touchpad.
pub(crate) struct Touchpad {
    hwnd: HWND,
    manager: IDirectManipulationManager,
    updates: IDirectManipulationUpdateManager,
    contacts: Rc<Contacts>,
    cookie: u32,
    shared: Rc<Shared>,
}
impl Touchpad {
    /// `window`'s, `wake` turning its host as a gesture begins; none where
    /// DirectManipulation isn't to be had (Wine), and the wheel's messages
    /// come. Made before the pages' own subclass (`native_host::dcomp`),
    /// which then hears a contact over a page first, and keeps it.
    pub fn new(window: &Window, wake: impl Fn() + 'static) -> Option<Self> {
        if zgx::env::var_os("ZGX_TOUCHPAD").is_some_and(|v| v == "0") {
            return None;
        }
        let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        Self::of(HWND(handle.hwnd.get() as *mut _), wake)
            .inspect_err(|e| zgx::profile::note(|| format!("no touchpad gestures: {e}")))
            .ok()
    }
    fn of(hwnd: HWND, wake: impl Fn() + 'static) -> windows_core::Result<Self> {
        let shared = Rc::new(Shared {
            gesture: RefCell::default(),
            told: RefCell::default(),
            interacting: Cell::new(false),
            wake: Box::new(wake),
        });
        let rect = RECT {
            left: 0,
            top: 0,
            right: VIEWPORT,
            bottom: VIEWPORT,
        };
        // SAFETY: COM objects of this window's, made and used on its thread,
        // where winit initialized COM.
        unsafe {
            let manager: IDirectManipulationManager =
                CoCreateInstance(&DirectManipulationManager, None, CLSCTX_INPROC_SERVER)?;
            let updates = manager.GetUpdateManager()?;
            let viewport: IDirectManipulationViewport =
                manager.CreateViewport(None::<&IDirectManipulationFrameInfoProvider>, hwnd)?;
            // From here a failure drops this, which lets go of it all.
            let mut touchpad = Self {
                hwnd,
                manager,
                updates,
                contacts: Rc::new(Contacts {
                    viewport: viewport.clone(),
                    attached: Cell::new(false),
                }),
                cookie: 0,
                shared: shared.clone(),
            };
            viewport.ActivateConfiguration(
                DIRECTMANIPULATION_CONFIGURATION_INTERACTION
                    | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X
                    | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y
                    | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_INERTIA
                    | DIRECTMANIPULATION_CONFIGURATION_RAILS_X
                    | DIRECTMANIPULATION_CONFIGURATION_RAILS_Y
                    | DIRECTMANIPULATION_CONFIGURATION_SCALING,
            )?;
            viewport.SetViewportOptions(DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE)?;
            viewport.SetViewportRect(&rect)?;
            let handler: IDirectManipulationViewportEventHandler = Handler(shared).into();
            touchpad.cookie = viewport.AddEventHandler(Some(hwnd), &handler)?;
            touchpad.manager.Activate(hwnd)?;
            viewport.Enable()?;
            touchpad
                .updates
                .Update(None::<&IDirectManipulationFrameInfoProvider>)?;
            let data = Rc::into_raw(touchpad.contacts.clone());
            if SetWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID, data as usize).as_bool() {
                touchpad.contacts.attached.set(true);
            } else {
                drop(Rc::from_raw(data));
                return Err(windows_core::Error::from_thread());
            }
            Ok(touchpad)
        }
    }
    /// Fingers are on it, or it coasts: `step` at each refresh.
    pub fn active(&self) -> bool {
        self.shared.interacting.get()
    }
    /// Move the gesture on to now, for `next` to tell.
    pub fn step(&self) {
        // SAFETY: on the window's thread; calls the handler.
        let _ = unsafe {
            self.updates
                .Update(None::<&IDirectManipulationFrameInfoProvider>)
        };
    }
    /// What the fingers did next, not told yet.
    pub fn next(&self) -> Option<Touch> {
        self.shared.told.borrow_mut().pop_front()
    }
}
impl Drop for Touchpad {
    fn drop(&mut self) {
        // SAFETY: on the window's thread; the subclass is removed once, here
        // or as the window went, and its reference taken back with it.
        unsafe {
            if self.contacts.attached.replace(false) {
                let _ = RemoveWindowSubclass(self.hwnd, Some(subclass), SUBCLASS_ID);
                drop(Rc::from_raw(Rc::as_ptr(&self.contacts)));
            }
            let viewport = &self.contacts.viewport;
            let _ = viewport.Stop();
            if self.cookie != 0 {
                let _ = viewport.RemoveEventHandler(self.cookie);
            }
            let _ = viewport.Abandon();
            let _ = self.manager.Deactivate(self.hwnd);
        }
    }
}

unsafe extern "system" fn subclass(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: `data` is the reference `Touchpad::of` leaked for this
    // subclass, taken back only as the subclass is removed; one of this
    // call's own keeps the contacts while it runs.
    let contacts = unsafe {
        Rc::increment_strong_count(data as *const Contacts);
        Rc::from_raw(data as *const Contacts)
    };
    if message == WM_NCDESTROY {
        if contacts.attached.replace(false) {
            // SAFETY: it runs, so it is installed, its reference still held.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(subclass), SUBCLASS_ID);
                drop(Rc::from_raw(data as *const Contacts));
            }
        }
    } else if message == DM_POINTERHITTEST {
        // The one message that names a touchpad's contact.
        let pointer = (wparam.0 & 0xffff) as u32;
        let mut kind = POINTER_INPUT_TYPE::default();
        // SAFETY: reads the pointer's type into a local; the viewport is this
        // window's.
        unsafe {
            if GetPointerType(pointer, &mut kind).is_ok() && kind == PT_TOUCHPAD {
                let _ = contacts.viewport.SetContact(pointer);
            }
        }
    }
    // SAFETY: forwards to the next procedure in the chain.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TouchPhase::{Ended, Moved, Started};
    use windows::Win32::Graphics::DirectManipulation::DIRECTMANIPULATION_ENABLED;

    fn scroll(phase: TouchPhase, momentum: bool, x: f64, y: f64) -> Touch {
        Touch::Scroll {
            phase,
            momentum,
            delta: (x, y),
        }
    }

    #[test]
    fn a_flick_is_fingers_then_momentum_and_a_new_touch_starts_again() {
        let (mut g, mut out) = (Gesture::default(), VecDeque::new());
        let (ready, running, inertia) = (
            DIRECTMANIPULATION_READY,
            DIRECTMANIPULATION_RUNNING,
            DIRECTMANIPULATION_INERTIA,
        );
        assert!(!g.status(running, ready, &mut out));
        g.moved(1., (-5., 0.), &mut out);
        g.moved(1., (-12., 1.), &mut out);
        assert!(!g.status(inertia, running, &mut out));
        g.moved(1., (-20., 1.), &mut out);
        // Caught as it coasts.
        assert!(!g.status(running, inertia, &mut out));
        g.moved(1., (-19., 1.), &mut out);
        // Lifted at rest: no momentum, and the content goes back.
        assert!(g.status(ready, running, &mut out));
        // Going back is no scroll, nor is its own ready a gesture.
        g.moved(1., (0., 0.), &mut out);
        assert!(!g.status(ready, running, &mut out));
        assert_eq!(
            Vec::from(out),
            [
                scroll(Started, false, 0., 0.),
                scroll(Moved, false, -5., 0.),
                scroll(Moved, false, -7., 1.),
                scroll(Ended, false, 0., 0.),
                scroll(Started, true, 0., 0.),
                scroll(Moved, true, -8., 0.),
                scroll(Ended, true, 0., 0.),
                scroll(Started, false, 0., 0.),
                scroll(Moved, false, 1., 0.),
                scroll(Ended, false, 0., 0.),
            ]
        );
    }

    #[test]
    fn a_pinch_that_began_as_a_scroll_ends_it_and_never_coasts() {
        let (mut g, mut out) = (Gesture::default(), VecDeque::new());
        g.moved(1., (0., 2.), &mut out);
        g.moved(1.25, (-40., -40.), &mut out);
        // The content's drift under a pinch is no scroll.
        g.moved(1.25, (-44., -40.), &mut out);
        g.moved(0., (0., 0.), &mut out);
        g.moved(2.5, (-90., -90.), &mut out);
        g.status(
            DIRECTMANIPULATION_INERTIA,
            DIRECTMANIPULATION_RUNNING,
            &mut out,
        );
        assert!(g.status(
            DIRECTMANIPULATION_READY,
            DIRECTMANIPULATION_INERTIA,
            &mut out
        ));
        assert_eq!(
            Vec::from(out),
            [
                scroll(Started, false, 0., 0.),
                scroll(Moved, false, 0., 2.),
                scroll(Ended, false, 0., 0.),
                Touch::Pinch(1.25),
                Touch::Pinch(2.),
            ]
        );
    }

    /// Windows' own viewport, moved by an animation of its content in place
    /// of fingers: its motion comes through as a scroll of the same distance,
    /// begun and ended once, and leaves it ready for the next.
    #[test]
    fn the_systems_viewport_reports_its_motion() {
        use windows::{
            Win32::{
                System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
                UI::WindowsAndMessaging::{
                    CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
                    WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
                },
            },
            core::w,
        };
        // SAFETY: a window and COM objects of this thread's.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("touchpad"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                400,
                300,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let touchpad = Touchpad::of(hwnd, || {}).unwrap();
            for _ in 0..2 {
                touchpad
                    .contacts
                    .viewport
                    .ZoomToRect(0., 200., 1000., 1200., true)
                    .unwrap();
                let mut told = Vec::new();
                let start = std::time::Instant::now();
                while start.elapsed() < std::time::Duration::from_secs(3) {
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&message);
                    }
                    touchpad.step();
                    told.extend(std::iter::from_fn(|| touchpad.next()));
                    if touchpad.shared.gesture.borrow().state == State::Rest && !told.is_empty() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
                let moved: f64 = told
                    .iter()
                    .map(|touch| match touch {
                        Touch::Scroll { delta, .. } => delta.1,
                        Touch::Pinch(_) => panic!("{told:?}"),
                    })
                    .sum();
                assert!((moved + 200.).abs() < 1., "{moved}: {told:?}");
                let phases = |of| {
                    told.iter()
                        .filter(
                            |touch| matches!(touch, Touch::Scroll { phase, .. } if *phase == of),
                        )
                        .count()
                };
                assert_eq!((phases(Started), phases(Ended)), (1, 1), "{told:?}");
            }
            assert_ne!(
                touchpad.contacts.viewport.GetStatus().unwrap(),
                DIRECTMANIPULATION_ENABLED
            );
            // Gone before its window, another can take its place; a window
            // gone first takes the subclass with it.
            let contacts = Rc::downgrade(&touchpad.contacts);
            drop(touchpad);
            assert!(contacts.upgrade().is_none());
            let after = Touchpad::of(hwnd, || {}).unwrap();
            DestroyWindow(hwnd).unwrap();
            assert!(!after.contacts.attached.get());
        }
    }
}
