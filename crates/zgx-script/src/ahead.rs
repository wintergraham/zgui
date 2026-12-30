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

type Builtin = fn(&[u8]) -> Option<&'static [u8]>;
static BUILTIN: std::sync::OnceLock<Builtin> = std::sync::OnceLock::new();

/// Supply bytecode from the executable for scripts the host still reads as
/// source. The lookup runs on the source it just read, including on reload.
/// A miss takes the normal path. The first registration lasts for the process.
///
/// # Safety
/// As with an embedded bundle, the VM trusts bytecode. Return only bytecode
/// built from the corresponding source by the same Luau compiler as the host.
/// Never return bytes read from a writable cache or supplied by a script.
pub unsafe fn install_builtin_bytecode(lookup: Builtin) {
    let _ = BUILTIN.set(lookup);
}

pub(crate) fn builtin(source: &[u8]) -> Option<&'static [u8]> {
    BUILTIN.get()?(source)
}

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

/// The `.luau` files under `dir`, with their sizes.
fn collect(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            if !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) {
                collect(&path, out);
            }
        } else if path.extension().is_some_and(|ext| ext == "luau") {
            out.push((path, meta.len()));
        }
    }
}
