use std::{
    future::{Future, poll_fn},
    pin::pin,
    task::Poll,
};

use super::{DEADLINE, SCAN_PAUSE, ScanPause, mpsc, oneshot, service, tempdir, timeout};
use crate::{
    registry::{Entry, OpenStatus, Registry},
    state::user_path,
};
use std::sync::Arc;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn opening_a_missing_selected_vault_does_not_create_it() -> TestResult {
    let startup = tempdir()?;
    let missing = startup.path().join("Missing");
    let service = service(startup.path()).await;

    let result = service.open_selected(missing.clone()).await;

    assert!(matches!(result, Err(error) if (error.status, error.code) == (400, "invalid_request")));
    assert!(!missing.try_exists()?);
    Ok(())
}

#[tokio::test]
async fn concurrent_open_waits_for_the_existing_reservation_and_returns_its_vault() -> TestResult {
    let startup = tempdir()?;
    let selected = tempdir()?;
    let root = selected.path().canonicalize()?;
    let registry = Arc::new(Registry::new(Entry::open(
        startup.path().canonicalize()?,
        true,
    )?));
    let (reached, scanning) = oneshot::channel();
    let (release, resume) = mpsc::channel();
    SCAN_PAUSE
        .lock()
        .unwrap_or_else(|error| panic!("{error}"))
        .push(ScanPause {
            root: root.clone(),
            reached,
            resume,
        });
    let opening_registry = Arc::clone(&registry);
    let opening_root = root.clone();
    let first = tokio::spawn(async move { opening_registry.open_selected(opening_root).await });
    timeout(DEADLINE, scanning).await??;
    let OpenStatus::Pending(mut reservation) = registry.reserve(&root)? else {
        panic!("открытие не зарезервировано");
    };
    let mut completion = pin!(reservation.wait_for(|done| *done));
    let mut second = pin!(registry.open_selected(root));
    poll_fn(|cx| {
        assert!(
            completion.as_mut().poll(cx).is_pending(),
            "резерв завершился до освобождения"
        );
        assert!(
            second.as_mut().poll(cx).is_pending(),
            "второе открытие завершилось до освобождения"
        );
        Poll::Ready(())
    })
    .await;

    release.send(())?;

    drop(timeout(DEADLINE, completion).await??);
    let first = timeout(DEADLINE, first).await???;
    let second = timeout(DEADLINE, second).await??;
    assert_eq!(second, first);
    assert!(registry.list()?.contains(&second));
    Ok(())
}

#[test]
fn service_path_boundary_rejects_reserved_components_regardless_of_case() {
    for path in [
        ".git/Note.md",
        "Folder/.GiT/Note.md",
        ".livenote/Note.md",
        "Folder/.LiVeNoTe/Note.md",
        ".livenoteignore",
        ".LiveNoteIgnore",
    ] {
        assert!(
            matches!(user_path(path), Err(error) if (error.status, error.code) == (400, "invalid_request")),
            "{path}"
        );
    }
    let ordinary = "Folder/.livenoteignore";
    assert!(matches!(user_path(ordinary), Ok(path) if path.as_str() == ordinary));
}
