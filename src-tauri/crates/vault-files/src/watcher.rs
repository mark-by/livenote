use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use notify::{
    Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{AccessKind, AccessMode},
};

use crate::{RelativePath, listing::IGNORE_FILE};

#[cfg(test)]
#[path = "watcher_tests.rs"]
mod tests;

const MAX_PENDING: usize = 1024;

/// Пакет путей с момента последней сверки или сигнал потери событий.
pub enum VaultChanges {
    Paths(BTreeSet<RelativePath>),
    Rescan,
    Unavailable,
}

impl VaultChanges {
    fn record(&mut self, root: &Path, event: notify::Result<Event>) {
        let Ok(event) = event else {
            *self = Self::Unavailable;
            return;
        };
        let Self::Paths(paths) = self else { return };
        if event.need_rescan()
            || event.paths.is_empty()
            || (tracks_changes(event.kind) && merge_paths(paths, root, &event.paths).is_err())
        {
            *self = Self::Rescan;
        }
    }
}

fn tracks_changes(kind: EventKind) -> bool {
    !kind.is_access() || kind == EventKind::Access(AccessKind::Close(AccessMode::Write))
}

fn merge_paths(
    pending: &mut BTreeSet<RelativePath>,
    root: &Path,
    paths: &[PathBuf],
) -> Result<(), ()> {
    for path in paths {
        if let Some(path) = event_path(root, path)? {
            pending.insert(path);
        }
    }
    (pending.len() <= MAX_PENDING).then_some(()).ok_or(())
}

fn event_path(root: &Path, path: &Path) -> Result<Option<RelativePath>, ()> {
    let path = path.strip_prefix(root).map_err(|_| ())?;
    let path = path.to_str().ok_or(())?;
    if path == IGNORE_FILE {
        return Err(());
    }
    if path
        .split('/')
        .any(|part| matches!(part, ".git" | ".livenote"))
    {
        return Ok(None);
    }
    RelativePath::new(path).map(Some).map_err(|_| ())
}

/// Собирает события ОС без доступа к блокировке состояния хранилища.
pub struct VaultWatcher {
    pending: Arc<Mutex<VaultChanges>>,
    _watcher: Option<RecommendedWatcher>,
}

impl VaultWatcher {
    /// Подписывается до начальной сверки, чтобы не потерять изменения во время обхода.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        let pending = Arc::new(Mutex::new(VaultChanges::Paths(BTreeSet::new())));
        let sink = Arc::clone(&pending);
        let watched_root = root.to_owned();
        let result = RecommendedWatcher::new(
            move |event| {
                sink.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .record(&watched_root, event);
            },
            Config::default().with_follow_symlinks(false),
        )
        .and_then(|mut watcher| {
            watcher.watch(root, RecursiveMode::Recursive)?;
            Ok(watcher)
        });
        let watcher = result
            .inspect_err(|_| {
                *pending.lock().unwrap_or_else(PoisonError::into_inner) = VaultChanges::Unavailable;
            })
            .ok();
        Self {
            pending,
            _watcher: watcher,
        }
    }

    /// Забирает накопленный пакет. События во время сверки попадут в следующий.
    pub fn take(&self) -> VaultChanges {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*pending, VaultChanges::Unavailable) {
            return VaultChanges::Unavailable;
        }
        std::mem::replace(&mut *pending, VaultChanges::Paths(BTreeSet::new()))
    }

    /// Восстанавливает событие полной сверки после ошибки ввода-вывода.
    pub fn retry(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*pending, VaultChanges::Unavailable) {
            *pending = VaultChanges::Rescan;
        }
    }
}
