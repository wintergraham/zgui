//! X11 selections that another client of this process owns, read ahead on a
//! thread of their own.
//!
//! A browser engine embedded in a native view (CEF's Chromium) is its own X11
//! client inside the app's process. After a copy or a selection in a page it
//! owns the clipboard or the primary selection, and it answers requests for
//! them on the UI thread, between that thread's other work. A read of its
//! selection on the UI thread waits on itself: the owner can't answer until
//! the read gives up, which arboard does after 4 s for each format it tries
//! (six for text), so pasting what a page copied froze the app for half a
//! minute or more, long enough for the desktop to offer to end it.
//!
//! A watcher thread (XFixes) learns of each new owner as it takes a
//! selection. Where the owner is this process (X-Resource's client PID), it
//! reads the selection at once, while the UI thread is free to answer, and
//! the UI thread's reads ([`local`]) take that copy. Other apps' selections
//! are read from their owners as before.
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        res::{ClientIdMask, ClientIdSpec, ConnectionExt as _},
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::{AtomEnum, ConnectionExt as _},
    },
    rust_connection::RustConnection,
};

/// How long a read waits for a copy still being taken. The app's own
/// arboard owner answers the watcher at once; an owner the UI thread serves
/// can't answer while it waits, so this stays short.
const WAIT: Duration = Duration::from_millis(50);

/// A selection the watcher keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    /// `CLIPBOARD`: what a copy put there.
    Clipboard,
    /// `PRIMARY`: the text last selected, which a middle click pastes.
    Primary,
}

/// A selection's contents as the watcher read them.
#[derive(Default)]
pub struct Contents {
    /// Its text, if it has any.
    pub text: Option<String>,
    /// The files copied (`text/uri-list`); the clipboard's only.
    pub files: Vec<PathBuf>,
    /// The picture copied (`image/png`), read only where there is no text
    /// and no files; the clipboard's only.
    pub image: Option<arboard::ImageData<'static>>,
}

#[derive(Default)]
struct Slot {
    /// This process owns the selection.
    local: bool,
    /// What it holds, once read.
    contents: Option<Arc<Contents>>,
}

#[derive(Default)]
struct Shared {
    slots: Mutex<[Slot; 2]>,
    read: Condvar,
}

static WATCHER: OnceLock<Option<Arc<Shared>>> = OnceLock::new();

/// Start watching the display's selections (once; X11 only). Without XFixes
/// or X-Resource nothing is watched and every read goes to the owner.
pub(crate) fn start() {
    WATCHER.get_or_init(|| {
        let watcher = watch();
        if watcher.is_none() {
            eprintln!("zgx: X11 selections aren't watched (XFixes or X-Resource missing)");
        }
        watcher
    });
}

/// What `selection` holds when a client of this process owns it, as read
/// when it took the selection; `None` where another app owns it, nothing
/// does or nothing is watched, and the owner is asked as usual. A copy
/// still being read is waited for briefly, then given as empty rather than
/// read from an owner that can't answer.
pub fn local(selection: Selection) -> Option<Arc<Contents>> {
    let shared = WATCHER.get()?.as_ref()?;
    let deadline = Instant::now() + WAIT;
    let mut slots = shared.slots.lock().ok()?;
    loop {
        let slot = &slots[selection as usize];
        if !slot.local {
            return None;
        }
        if let Some(contents) = &slot.contents {
            return Some(contents.clone());
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Some(Arc::default());
        };
        slots = shared.read.wait_timeout(slots, left).ok()?.0;
    }
}

fn watch() -> Option<Arc<Shared>> {
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    connection.xfixes_query_version(5, 0).ok()?.reply().ok()?;
    connection.res_query_version(1, 2).ok()?.reply().ok()?;
    let clipboard = connection
        .intern_atom(false, b"CLIPBOARD")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let atoms = [clipboard, AtomEnum::PRIMARY.into()];
    let mask = SelectionEventMask::SET_SELECTION_OWNER
        | SelectionEventMask::SELECTION_WINDOW_DESTROY
        | SelectionEventMask::SELECTION_CLIENT_CLOSE;
    for atom in atoms {
        connection
            .xfixes_select_selection_input(root, atom, mask)
            .ok()?;
    }
    // Owners from before the watch began.
    let owners: Vec<(Selection, u32)> = [Selection::Clipboard, Selection::Primary]
        .into_iter()
        .zip(atoms)
        .filter_map(|(selection, atom)| {
            let owner = connection
                .get_selection_owner(atom)
                .ok()?
                .reply()
                .ok()?
                .owner;
            Some((selection, owner))
        })
        .collect();
    let shared = Arc::new(Shared::default());
    let watcher = shared.clone();
    std::thread::Builder::new()
        .name("zgx-x11-selections".into())
        .spawn(move || run(connection, atoms, owners, &watcher))
        .ok()?;
    Some(shared)
}

fn run(
    connection: RustConnection,
    atoms: [u32; 2],
    owners: Vec<(Selection, u32)>,
    shared: &Shared,
) {
    let which = |atom: u32| match atoms.iter().position(|a| *a == atom)? {
        0 => Some(Selection::Clipboard),
        _ => Some(Selection::Primary),
    };
    let mut reader: Option<arboard::Clipboard> = None;
    let mut changes: VecDeque<(Selection, u32)> = owners.into();
    let mut later: VecDeque<Event> = VecDeque::new();
    loop {
        let (selection, owner) = match changes.pop_front() {
            Some(change) => change,
            None => {
                let event = match later.pop_front() {
                    Some(event) => event,
                    None => match connection.wait_for_event() {
                        Ok(event) => event,
                        Err(_) => return,
                    },
                };
                let Event::XfixesSelectionNotify(event) = event else {
                    continue;
                };
                let Some(selection) = which(event.selection) else {
                    continue;
                };
                (selection, event.owner)
            }
        };
        let local =
            owner != x11rb::NONE && owner_pid(&connection, owner) == Some(std::process::id());
        if let Ok(mut slots) = shared.slots.lock() {
            slots[selection as usize] = Slot {
                local,
                contents: None,
            };
        }
        shared.read.notify_all();
        if !local {
            continue;
        }
        let contents = read(&mut reader, selection);
        // A newer owner arrived during the read: this copy is already stale.
        while let Ok(Some(event)) = connection.poll_for_event() {
            later.push_back(event);
        }
        let superseded = changes.iter().any(|(s, _)| *s == selection)
            || later.iter().any(|event| {
                matches!(event, Event::XfixesSelectionNotify(e) if which(e.selection) == Some(selection))
            });
        if superseded {
            continue;
        }
        if let Ok(mut slots) = shared.slots.lock() {
            slots[selection as usize].contents = Some(Arc::new(contents));
        }
        shared.read.notify_all();
    }
}

/// The process of the client that created `window`.
fn owner_pid(connection: &RustConnection, window: u32) -> Option<u32> {
    let spec = ClientIdSpec {
        client: window,
        mask: ClientIdMask::LOCAL_CLIENT_PID,
    };
    let reply = connection
        .res_query_client_ids(&[spec])
        .ok()?
        .reply()
        .ok()?;
    reply
        .ids
        .iter()
        .find(|id| id.spec.mask.contains(ClientIdMask::LOCAL_CLIENT_PID))?
        .value
        .first()
        .copied()
}

/// `selection`'s contents, read on this thread while its owner is free to
/// answer.
fn read(reader: &mut Option<arboard::Clipboard>, selection: Selection) -> Contents {
    use arboard::{GetExtLinux, LinuxClipboardKind};
    if reader.is_none() {
        *reader = arboard::Clipboard::new().ok();
    }
    let Some(reader) = reader.as_mut() else {
        return Contents::default();
    };
    let kind = match selection {
        Selection::Clipboard => LinuxClipboardKind::Clipboard,
        Selection::Primary => LinuxClipboardKind::Primary,
    };
    let text = reader.get().clipboard(kind).text().ok();
    if selection == Selection::Primary {
        return Contents {
            text,
            ..Contents::default()
        };
    }
    let files = reader.get().clipboard(kind).file_list().unwrap_or_default();
    let image = (text.is_none() && files.is_empty())
        .then(|| reader.get().clipboard(kind).image().ok())
        .flatten();
    Contents { text, files, image }
}
