use notify::event::Flag;

use super::*;

const ROOT: &str = "/vault";

fn change(path: &str) -> Event {
    Event::new(EventKind::Any).add_path(Path::new(ROOT).join(path))
}

fn assert_paths(batch: VaultChanges, expected: &[&str]) {
    let VaultChanges::Paths(paths) = batch else {
        panic!("ожидался пакет путей {expected:?}");
    };
    assert_eq!(
        paths.iter().map(RelativePath::as_str).collect::<Vec<_>>(),
        expected,
    );
}

#[test]
fn loss_flag_requires_full_rescan_even_when_event_names_a_file() {
    let root = Path::new(ROOT);
    let mut batch = VaultChanges::Paths(BTreeSet::new());
    batch.record(root, Ok(change("known.md").set_flag(Flag::Rescan)));
    assert!(matches!(batch, VaultChanges::Rescan));
}

#[test]
fn uncertain_paths_require_a_full_rescan_that_later_events_cannot_replace() {
    let root = Path::new(ROOT);
    for event in [
        Event::new(EventKind::Any),
        change(".livenoteignore"),
        change(""),
        change("/outside/note.md"),
    ] {
        let label = format!("{event:?}");
        let mut batch = VaultChanges::Paths(BTreeSet::new());
        batch.record(root, Ok(event));
        batch.record(root, Ok(change("later.md")));
        assert!(matches!(batch, VaultChanges::Rescan), "{label}");
    }
}

#[test]
fn coalesces_visible_changes_and_only_write_close_from_access_events() {
    let root = Path::new(ROOT);
    let mut batch = VaultChanges::Paths(BTreeSet::new());
    for event in [
        change("repeated.md"),
        change("repeated.md").add_path(root.join("other.md")),
        change(".git/index"),
        change("nested/.livenote/internal"),
        change("read.md").set_kind(EventKind::Access(AccessKind::Close(AccessMode::Read))),
        change("open.md").set_kind(EventKind::Access(AccessKind::Open(AccessMode::Write))),
        change("written.md").set_kind(EventKind::Access(AccessKind::Close(AccessMode::Write))),
    ] {
        batch.record(root, Ok(event));
    }
    assert_paths(batch, &["other.md", "repeated.md", "written.md"]);
}

#[test]
fn full_batch_keeps_its_paths_until_another_distinct_path_arrives() {
    let root = Path::new(ROOT);
    let mut batch = VaultChanges::Paths(BTreeSet::new());
    let paths = (0..MAX_PENDING)
        .map(|index| format!("note-{index:04}.md"))
        .collect::<Vec<_>>();
    for path in &paths {
        batch.record(root, Ok(change(path)));
    }
    batch.record(root, Ok(change("note-0000.md")));
    let VaultChanges::Paths(known) = &batch else {
        panic!("пакет в пределах лимита не требует полного обхода");
    };
    assert!(known.iter().map(RelativePath::as_str).eq(paths.iter()));
    batch.record(root, Ok(change("overflow.md")));
    assert!(matches!(batch, VaultChanges::Rescan));
}

#[test]
fn backend_failure_stays_unavailable_after_more_events() {
    let root = Path::new(ROOT);
    let mut batch = VaultChanges::Rescan;
    batch.record(root, Err(notify::Error::generic("backend stopped")));
    batch.record(root, Ok(change("later.md")));
    assert!(matches!(batch, VaultChanges::Unavailable));
}

#[test]
fn retry_requests_one_rescan_but_does_not_restore_an_unavailable_watcher() {
    let root = tempfile::tempdir().unwrap_or_else(|error| panic!("{error}"));
    let watcher = VaultWatcher::new(root.path());
    watcher.retry();
    assert!(matches!(watcher.take(), VaultChanges::Rescan));
    assert_paths(watcher.take(), &[]);

    let missing_root = root.path().join("missing");
    let unavailable = VaultWatcher::new(&missing_root);
    unavailable.retry();
    assert!(matches!(unavailable.take(), VaultChanges::Unavailable));
    assert!(matches!(unavailable.take(), VaultChanges::Unavailable));
}

#[cfg(target_os = "linux")]
#[test]
fn recursive_watcher_does_not_report_paths_under_a_symlink() -> std::io::Result<()> {
    use std::{
        fs,
        os::unix::fs::symlink,
        thread,
        time::{Duration, Instant},
    };

    let vault = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    symlink(outside.path(), vault.path().join("link"))?;
    let watcher = VaultWatcher::new(vault.path());

    // Маркер следует за внешней записью в очереди inotify.
    fs::write(outside.path().join("external.md"), "external")?;
    fs::write(vault.path().join("marker.md"), "local")?;

    let deadline = Instant::now() + Duration::from_secs(5);
    let marker = RelativePath::new("marker.md").unwrap_or_else(|error| panic!("{error}"));
    let mut observed = BTreeSet::new();
    loop {
        let VaultChanges::Paths(paths) = watcher.take() else {
            panic!("ожидались обычные события inotify");
        };
        observed.extend(paths);
        if observed.contains(&marker) {
            break;
        }
        assert!(Instant::now() < deadline, "не получено событие marker.md");
        thread::yield_now();
    }
    assert_paths(VaultChanges::Paths(observed), &["marker.md"]);
    Ok(())
}
