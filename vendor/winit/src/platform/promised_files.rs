//! zgx patch: files another app writes only once they are dropped (macOS:
//! file promises, an attachment out of Mail or a photo out of iPhone
//! Mirroring). Each is told of as it is asked for, and again once it is
//! written or couldn't be (`WindowEvent::PromisedFile`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A file of a drop that its app still had to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromisedFile {
    /// The same in everything told of this file, and no other's.
    pub id: u64,
    /// The drop it is of: files let go of together share it.
    pub drop: u64,
    /// Its name, when the app gave one.
    pub name: Option<String>,
    pub state: PromisedFileState,
}

/// How far a [`PromisedFile`] has come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromisedFileState {
    /// Asked for; `Written` or `Failed` follows, which can take minutes.
    Coming,
    /// Written, here.
    Written(PathBuf),
    /// It won't come: its app failed or gave up.
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    Nothing,
    Written,
    Failed,
}

#[derive(Debug)]
struct Entry {
    id: u64,
    /// Which of the drop's receivers it came through.
    receiver: usize,
    name: Option<String>,
    heard: Heard,
}

/// The files of one drop, by what its receivers say. A receiver can promise
/// several files, name them only once asked, name fewer than it writes, and
/// call back in any order or twice for one file.
#[derive(Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct Promises {
    drop: u64,
    files: Vec<Entry>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Promises {
    pub(crate) fn new(drop: u64) -> Self {
        Self { drop, files: Vec::new() }
    }

    fn add(&mut self, receiver: usize, name: Option<String>) -> usize {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.files.push(Entry { id, receiver, name, heard: Heard::Nothing });
        self.files.len() - 1
    }

    fn told(&self, at: usize, state: PromisedFileState) -> PromisedFile {
        let file = &self.files[at];
        PromisedFile { id: file.id, drop: self.drop, name: file.name.clone(), state }
    }

    /// `receiver` was asked for its files, `names` (none: one file, unnamed).
    pub(crate) fn asked(&mut self, receiver: usize, names: Vec<String>) -> Vec<PromisedFile> {
        let names = if names.is_empty() { vec![None] } else { names.into_iter().map(Some).collect() };
        // One already heard of, called back for while it was being asked for.
        let mut early: Vec<Option<String>> =
            self.files.iter().filter(|f| f.receiver == receiver).map(|f| f.name.clone()).collect();
        let mut told = Vec::new();
        for name in names {
            if let Some(at) = early.iter().position(|had| *had == name || name.is_none()) {
                early.remove(at);
                continue;
            }
            let at = self.add(receiver, name);
            told.push(self.told(at, PromisedFileState::Coming));
        }
        told
    }

    /// `receiver` called back for the file `name` (when known): it is at
    /// `path`, or couldn't be written. What to tell, if it's news.
    pub(crate) fn heard(
        &mut self,
        receiver: usize,
        name: Option<String>,
        path: Option<PathBuf>,
    ) -> Option<PromisedFile> {
        let of = |f: &Entry| f.receiver == receiver;
        let waiting = |f: &Entry| of(f) && f.heard == Heard::Nothing;
        let named = |f: &Entry| name.is_some() && f.name == name;
        let at = self
            .files
            .iter()
            .position(|f| waiting(f) && named(f))
            // Told of twice: only a file that came after all is news.
            .or_else(|| self.files.iter().position(|f| of(f) && named(f)))
            .or_else(|| self.files.iter().position(|f| waiting(f) && f.name.is_none()))
            // Written under another name than the one promised.
            .or_else(|| self.files.iter().position(waiting));
        let at = match at {
            Some(at) => at,
            // One more than was promised; a failure of nothing known isn't.
            None if name.is_some() || path.is_some() => self.add(receiver, name.clone()),
            None => return None,
        };
        let heard = if path.is_some() { Heard::Written } else { Heard::Failed };
        let file = &mut self.files[at];
        if file.heard == Heard::Written || file.heard == heard {
            return None;
        }
        file.heard = heard;
        if file.name.is_none() || path.is_some() {
            file.name = name.or(file.name.take());
        }
        Some(self.told(at, path.map_or(PromisedFileState::Failed, PromisedFileState::Written)))
    }

    /// Nothing more is waited for: the files still to come have failed.
    pub(crate) fn given_up(&mut self) -> Vec<PromisedFile> {
        let mut told = Vec::new();
        for at in 0..self.files.len() {
            if self.files[at].heard == Heard::Nothing {
                self.files[at].heard = Heard::Failed;
                told.push(self.told(at, PromisedFileState::Failed));
            }
        }
        told
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(name: &str) -> Option<String> {
        Some(name.to_owned())
    }

    #[test]
    fn a_failed_file_is_named_and_the_others_still_arrive() {
        let mut drop = Promises::new(7);
        let coming = drop.asked(0, vec!["a.jpeg".into(), "b.jpeg".into()]);
        assert_eq!(coming.len(), 2);
        assert!(coming.iter().all(|f| f.drop == 7 && f.state == PromisedFileState::Coming));
        // Out of order, and an error with nothing but the reason.
        let b = drop.heard(0, name("b.jpeg"), Some("/t/b.jpeg".into())).unwrap();
        assert_eq!((b.id, b.state), (coming[1].id, PromisedFileState::Written("/t/b.jpeg".into())));
        let a = drop.heard(0, None, None).unwrap();
        assert_eq!((a.id, a.name, a.state), (coming[0].id, name("a.jpeg"), PromisedFileState::Failed));
        // Nothing is left to give up.
        assert!(drop.given_up().is_empty());
    }

    #[test]
    fn a_file_told_of_twice_is_news_once() {
        let mut drop = Promises::new(0);
        let id = drop.asked(0, vec!["a".into()])[0].id;
        assert!(drop.heard(0, name("a"), None).is_some());
        assert!(drop.heard(0, name("a"), None).is_none());
        // It came after all; nothing takes that back.
        assert_eq!(drop.heard(0, name("a"), Some("/a".into())).unwrap().id, id);
        assert!(drop.heard(0, name("a"), Some("/a".into())).is_none());
        assert!(drop.heard(0, name("a"), None).is_none());
        assert!(drop.heard(0, None, None).is_none());
    }

    #[test]
    fn an_unnamed_or_unpromised_file_arrives_under_its_own_name() {
        let mut drop = Promises::new(0);
        let id = drop.asked(0, Vec::new())[0].id;
        let first = drop.heard(0, name("one"), Some("/one".into())).unwrap();
        assert_eq!((first.id, first.name), (id, name("one")));
        assert_ne!(drop.heard(0, name("two"), Some("/two".into())).unwrap().id, id);
        // Called back before the receiver had said its names.
        assert!(drop.heard(1, name("early"), Some("/early".into())).is_some());
        assert!(drop.asked(1, vec!["early".into()]).is_empty());
        // A receiver that never calls back.
        let late = drop.asked(2, vec!["late".into()])[0].id;
        assert_eq!(drop.given_up().iter().map(|f| f.id).collect::<Vec<_>>(), [late]);
    }
}
