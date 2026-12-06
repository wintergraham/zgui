//! Scripts compiled ahead on other threads ([`precompile`]), for a host
//! reading them from the disk to load as bytecode rather than compile on
//! the main thread: an app of a few hundred files spent most of its first
//! load (200 to 300 ms) compiling them, one after another.
//!
//! Safe as compiling at load is: an entry is the bytecode this process
//! compiled from a file's source, used only for that same source. Entries
//! are keyed by the source's length and two SipHash digests under keys this
//! process drew at random (128 bits nobody outside can aim a collision at),
//! not by the source itself: the sources of scripts never loaded (settings,
//! pages) were kept twice over for nothing. Nothing compiled is read from
//! the disk.
use std::{
    collections::HashMap,
    hash::Hasher,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Compiled scripts by their source's key (`Key::of`), with the source too
/// under `ZGX_AHEAD_SOURCES=1` (kept and compared byte for byte, as before).
static COMPILED: Mutex<Option<HashMap<Key, (Option<Vec<u8>>, Vec<u8>)>>> = Mutex::new(None);

/// A source's length and two keyed digests of it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key(usize, u64, u64);
impl Key {
    fn of(source: &[u8]) -> Self {
        use std::hash::BuildHasher;
        // Random keys, drawn once: the same source always maps to the same
        // key within the process, and to nothing guessable outside it.
        static STATES: std::sync::OnceLock<(std::hash::RandomState, std::hash::RandomState)> =
            std::sync::OnceLock::new();
        let (a, b) = STATES.get_or_init(|| (Default::default(), Default::default()));
        let digest = |state: &std::hash::RandomState| {
            let mut hasher = state.build_hasher();
            hasher.write(source);
            hasher.finish()
        };
        Key(source.len(), digest(a), digest(b))
    }
}

/// Whether entries keep their source to compare (`ZGX_AHEAD_SOURCES=1`).
fn keeps_sources() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| zgx::env::var_os("ZGX_AHEAD_SOURCES").is_some_and(|v| v == "1"))
}

/// Start compiling every `.luau` file under `dir` (its subdirectories too),
/// on a few threads, while the app does whatever else it starts with. A
/// script loaded from the disk (`ScriptHost::new`'s, `require`d) whose
/// source was compiled meanwhile loads its bytecode; one not compiled yet,
/// or since edited, compiles as it would have. Calling it again adds the
/// files not compiled yet.
pub fn precompile(dir: impl Into<PathBuf>) {
    let dir = dir.into();
    let _ = std::thread::Builder::new()
        .name("zgx scripts ahead".into())
        .spawn(move || {
            let mut files = Vec::new();
            collect(&dir, &mut files);
            // Largest first: the threads end about together.
            files.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
            let files = Arc::new(Mutex::new(files.into_iter().map(|(path, _)| path)));
            let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 6));
            let workers: Vec<_> = (0..threads)
                .filter_map(|_| {
                    let files = files.clone();
                    std::thread::Builder::new()
                        .name("zgx scripts ahead".into())
                        .spawn(move || {
                            loop {
                                let next = files.lock().unwrap_or_else(|e| e.into_inner()).next();
                                let Some(path) = next else { return };
                                let Ok(source) = std::fs::read(&path) else {
                                    continue;
                                };
                                let Ok(bytecode) = crate::build::compile(&source) else {
                                    continue;
                                };
                                let key = Key::of(&source);
                                let kept = keeps_sources().then_some(source);
                                COMPILED
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .get_or_insert_with(HashMap::new)
                                    .insert(key, (kept, bytecode));
                            }
                        })
                        .ok()
                })
                .collect();
            for worker in workers {
                let _ = worker.join();
            }
            zgx::profile::mark("scripts compiled ahead");
        });
}

/// The bytecode compiled ahead from exactly `source`, if any (taken: a
/// script loaded again, by a reload, compiles as usual).
pub(crate) fn take(source: &[u8]) -> Option<Vec<u8>> {
    let mut compiled = COMPILED.lock().unwrap_or_else(|e| e.into_inner());
    let map = compiled.as_mut()?;
    let key = Key::of(source);
    if map
        .get(&key)
        .is_some_and(|(stored, _)| stored.as_deref().is_none_or(|stored| stored == source))
    {
        return map.remove(&key).map(|(_, bytecode)| bytecode);
    }
    None
}

/// The `.luau` files under `dir`, with their sizes.
fn collect(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            if !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
            {
                collect(&path, out);
            }
        } else if path.extension().is_some_and(|ext| ext == "luau") {
            out.push((path, meta.len()));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bytecode_is_given_for_its_own_source_only() {
        let dir = std::env::temp_dir().join(format!("zgx-ahead-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = b"return 1 + 2".to_vec();
        std::fs::write(dir.join("a.luau"), &source).unwrap();
        super::precompile(&dir);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while super::COMPILED
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|m| m.is_empty())
        {
            assert!(std::time::Instant::now() < deadline, "nothing compiled");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // An edit of the same length is not the source compiled.
        assert!(super::take(b"return 1 + 3").is_none());
        assert!(super::take(&source).is_some_and(|bytecode| !bytecode.is_empty()));
        // Taken: a reload compiles as usual.
        assert!(super::take(&source).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
