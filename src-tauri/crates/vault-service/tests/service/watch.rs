use livenote_vault_service::Subscription;
use serde_json::Value;
use tokio::time::{interval, timeout};

use super::{
    Duration, EVENT_DEADLINE, Output, Scope, call, document, field, fs, json, service, tempdir,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[tokio::test]
async fn cached_reads_catch_up_after_external_changes_without_a_subscription() -> TestResult {
    let root = tempdir()?;
    let original = "Before.md";
    let renamed = "After.md";
    let updated = "externalneedle";
    fs::write(root.path().join(original), "originalneedle")?;
    let service = service(root.path()).await;
    fs::rename(root.path().join(original), root.path().join(renamed))?;
    fs::write(root.path().join(renamed), updated)?;

    timeout(EVENT_DEADLINE, async {
        let mut retry = interval(Duration::from_millis(20));
        loop {
            retry.tick().await;
            match service
                .call("get_document", json!({"path": renamed}), Scope::Mcp)
                .await
            {
                Ok(Output::Json(doc)) if field(&doc, "/source") == updated => break,
                Ok(Output::Json(_)) => {}
                Err(error) if error.status == 404 => {}
                _ => panic!("Неожиданный ответ на чтение переименованной заметки"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Без SSE переименование и правка не появились в чтении"));

    let previous = service
        .call("get_document", json!({"path": original}), Scope::Default)
        .await;
    assert!(matches!(previous, Err(error) if error.status == 404));
    for (op, args, pointer) in [
        ("get_vault", json!({}), "/pages/0/id"),
        ("list_pages", json!({}), "/0/id"),
        ("get_page", json!({"path": renamed}), "/id"),
        ("search", json!({"q": updated}), "/0/pageId"),
    ] {
        let response = call(&service, op, args).await;
        assert_eq!(field(&response, pointer), renamed, "{op}");
    }
    Ok(())
}

async fn wait_for_event(events: &mut Subscription, name: &str, path: &str) -> Value {
    timeout(EVENT_DEADLINE, async {
        while let Some(event) = events.recv().await {
            if field(&event, "/event") == name && field(&event, "/pageId") == path {
                return event;
            }
        }
        panic!("Подписка закрылась без события {name} {path}");
    })
    .await
    .unwrap_or_else(|_| panic!("Не получено событие {name} {path}"))
}

#[tokio::test]
async fn watcher_publishes_visibility_changes_from_the_root_ignore_file() -> TestResult {
    let root = tempdir()?;
    let note = "Hidden/Note.md";
    fs::create_dir(root.path().join("Hidden"))?;
    fs::write(root.path().join(note), "visible before the rule")?;
    let service = service(root.path()).await;
    let mut events = service.subscribe(None).await?;

    fs::write(root.path().join(".livenoteignore"), "Hidden\n")?;

    let change = wait_for_event(&mut events, "page.deleted", note).await;
    assert_eq!(field(&change, "/origin"), "external");
    let result = service
        .call("get_document", json!({"path": note}), Scope::Default)
        .await;
    assert!(matches!(result, Err(error) if error.status == 404));
    Ok(())
}

#[tokio::test]
async fn cached_reads_fail_after_the_watcher_detects_a_replaced_root() -> TestResult {
    let parent = tempdir()?;
    let root = parent.path().join("Vault");
    fs::create_dir(&root)?;
    fs::write(root.join("Note.md"), "original")?;
    let service = service(&root).await;
    let mut events = service.subscribe(None).await?;

    fs::rename(&root, parent.path().join("Former"))?;
    fs::create_dir(&root)?;
    let failure = wait_for_event(&mut events, "vault.updated", "").await;
    assert!(failure.get("origin").is_none());
    drop(events);

    for scope in [Scope::Default, Scope::Mcp] {
        let result = service
            .call("get_document", json!({"path": "Note.md"}), scope)
            .await;
        assert!(
            matches!(result, Err(error) if (error.status, error.code) == (400, "unsafe_path")),
            "Чтение должно отклонить подменённый корень"
        );
    }
    Ok(())
}

#[tokio::test]
async fn inplace_edit_publishes_an_update_for_both_hardlink_names() -> TestResult {
    let root = tempdir()?;
    let first = "A.md";
    let sibling = "B.md";
    fs::write(root.path().join(first), "original")?;
    fs::hard_link(root.path().join(first), root.path().join(sibling))?;
    let service = service(root.path()).await;
    let mut events = service.subscribe(None).await?;

    let source = "updated through A";
    fs::write(root.path().join(first), source)?;

    let first_update = wait_for_event(&mut events, "page.updated", first).await;
    let sibling_update = wait_for_event(&mut events, "page.updated", sibling).await;
    assert_eq!(field(&first_update, "/origin"), "external");
    assert_eq!(field(&sibling_update, "/origin"), "external");
    let sibling_doc = document(&service, sibling).await;
    assert_eq!(field(&sibling_doc, "/source"), source);
    assert_eq!(
        field(&sibling_doc, "/page/revision"),
        field(&sibling_update, "/revision")
    );
    Ok(())
}

#[tokio::test]
async fn writing_then_removing_a_hardlink_updates_its_surviving_name() -> TestResult {
    for subscribe in [false, true] {
        let root = tempdir()?;
        let removed = "A.md";
        let survivor = "B.md";
        let edited = root.path().join(removed);
        fs::write(&edited, "old bytes")?;
        fs::hard_link(&edited, root.path().join(survivor))?;
        let service = service(root.path()).await;

        let source = "new bytes via the removed name";
        fs::write(&edited, source)?;
        fs::remove_file(&edited)?;
        let mut events = if subscribe {
            Some(service.subscribe(None).await?)
        } else {
            None
        };

        timeout(EVENT_DEADLINE, async {
            let mut retry = interval(Duration::from_millis(20));
            loop {
                retry.tick().await;
                match service
                    .call("get_document", json!({"path": removed}), Scope::Default)
                    .await
                {
                    Err(error) if error.status == 404 => break,
                    Ok(Output::Json(_)) => {}
                    _ => panic!("Неожиданный результат чтения удалённой заметки"),
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Сервис не заметил удаление {removed}"));

        let found = document(&service, survivor).await;
        assert_eq!(field(&found, "/source"), source, "SSE: {subscribe}");
        if let Some(events) = &mut events {
            let updated = wait_for_event(events, "page.updated", survivor).await;
            assert_eq!(field(&updated, "/origin"), "external");
            assert_eq!(
                field(&updated, "/revision"),
                field(&found, "/page/revision")
            );
        }
    }
    Ok(())
}
