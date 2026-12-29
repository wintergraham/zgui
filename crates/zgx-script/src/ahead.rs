//! Scripts compiled ahead on other threads ([`precompile`]), for a host
//! reading them from the disk to load as bytecode rather than compile on
//! the main thread: an app of a few hundred files spent most of its first
//! load (200 to 300 ms) compiling them, one after another.
//!
//! Safe as compiling at load is: an entry is the bytecode this process
//! compiled from a file's source, used only for that same source, byte for
//! byte. Nothing compiled is read from the disk.
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// Compiled scripts by their source's hash: the source and its bytecode.
static COMPILED: Mutex<Option<HashMap<u64, (Vec<u8>, Vec<u8>)>>> = Mutex::new(None);

fn hash(source: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    hasher.finish()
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
                                let Ok(source) = std::fs::read(&path) else { continue };
                                let Ok(bytecode) = crate::build::compile(&source) else {
                                    continue;
                                };
                                COMPILED
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .get_or_insert_with(HashMap::new)
                                    .insert(hash(&source), (source, bytecode));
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
    let key = hash(source);
    if map.get(&key).is_some_and(|(stored, _)| stored == source) {
        return map.remove(&key).map(|(_, bytecode)| bytecode);
    }
    None
}

/// Drops all unconsumed precompiled sources and bytecode held by [`precompile`].
/// Call once startup has loaded its initial scripts so unused files do not stay
/// pinned in memory for the life of the process.
pub fn clear_precompiled() {
    let mut compiled = COMPILED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = compiled.as_mut() {
        map.clear();
        map.shrink_to_fit();
    }
    *compiled = None;
}

/// The `.luau` files under `dir`, with their sizes.
fn collect(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        let name = path.file_name().map(|n| n.to_string_lossy());
        if meta.is_dir() {
            if let Some(ref name) = name
                && (name.starts_with('.')
                    || matches!(name.as_ref(), "scratch" | "perf" | "tools"))
            {
                continue;
            }
            collect(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "luau") {
            if let Some(ref name) = name
                && (matches!(name.as_ref(), "l10n_en.luau" | "gallery.luau")
                    || name.starts_with("perf_")
                    || name.ends_with("_test.luau"))
            {
                continue;
            }
            out.push((path, meta.len()));
        }
    }
}
