use super::{Duration, Output, Scope, call, document, field, fs, json, service, tempdir};

#[tokio::test]
async fn render_confirmation_applies_to_the_projected_revision() -> std::io::Result<()> {
    let root = tempdir()?;
    let path = "Flow.md";
    let file = root.path().join(path);
    fs::write(&file, "```mermaid\nflowchart LR\nA --> B\n```")?;
    let service = service(root.path()).await;
    let page = document(&service, path).await;

    let result = service
        .call(
            "set_rendered",
            json!({
                "page_id": path,
                "block_id": field(&page, "/page/blocks/0/id"),
                "revision": field(&page, "/page/revision"),
                "ok": true
            }),
            Scope::Default,
        )
        .await;

    assert!(matches!(result, Ok(Output::Empty)), "{:?}", result.err());
    let rendered = document(&service, path).await;
    assert_eq!(field(&rendered, "/page/blocks/0/renderOk"), true);
    Ok(())
}

#[tokio::test]
async fn stale_render_confirmation_cannot_replace_the_current_one() -> std::io::Result<()> {
    let root = tempdir()?;
    let path = "Flow.md";
    fs::write(
        root.path().join(path),
        "```mermaid\nflowchart LR\nA --> B\n```",
    )?;
    let service = service(root.path()).await;
    let page = document(&service, path).await;
    let revision = field(&page, "/page/revision")
        .as_u64()
        .unwrap_or_else(|| panic!("Ревизия должна быть числом"));
    let block = field(&page, "/page/blocks/0/id");
    for (revision, ok) in [(revision, true), (revision ^ 1, false)] {
        let result = service
            .call(
                "set_rendered",
                json!({"page_id": path, "block_id": block, "revision": revision, "ok": ok}),
                Scope::Default,
            )
            .await;
        assert!(matches!(result, Ok(Output::Empty)));
    }

    let rendered = document(&service, path).await;
    assert_eq!(field(&rendered, "/page/blocks/0/renderOk"), true);
    Ok(())
}

#[tokio::test]
async fn page_export_uses_fresh_disk_bytes() -> std::io::Result<()> {
    let root = tempdir()?;
    let path = "Doc.md";
    let file = root.path().join(path);
    fs::write(&file, "projected")?;
    let service = service(root.path()).await;
    let external = b"\xef\xbb\xbf# External\r\n";
    fs::write(file, external)?;

    let result = service
        .call("export_page", json!({"path": path}), Scope::Default)
        .await;
    assert!(matches!(result, Ok(Output::Bytes(bytes)) if bytes == external));
    Ok(())
}

#[tokio::test]
async fn folder_mutation_rejects_a_tree_version_invalidated_on_disk() -> std::io::Result<()> {
    let root = tempdir()?;
    let service = service(root.path()).await;
    let projected = call(&service, "get_vault", json!({})).await;
    fs::create_dir(root.path().join("External"))?;

    let result = service
        .call(
            "create_folder",
            json!({"path": "New", "expected_tree_version": field(&projected, "/treeVersion")}),
            Scope::Default,
        )
        .await;
    assert!(matches!(result, Err(error) if (error.status, error.code) == (409, "conflict")));
    assert!(!root.path().join("New").try_exists()?);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn refreshing_export_publishes_the_external_edit_before_returning() -> std::io::Result<()> {
    let root = tempdir()?;
    let path = "Doc.md";
    let file = root.path().join(path);
    fs::write(&file, "projected")?;
    let service = service(root.path()).await;
    let mut events = service
        .subscribe(None)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    fs::write(file, "external")?;

    let result = service
        .call("export_page", json!({"path": path}), Scope::Default)
        .await;
    assert!(matches!(result, Ok(Output::Bytes(_))));
    let event = tokio::time::timeout(Duration::ZERO, events.recv())
        .await
        .unwrap_or_else(|_| panic!("Экспорт не опубликовал внешнее изменение"))
        .unwrap_or_else(|| panic!("Канал событий закрыт"));
    assert_eq!(
        (
            field(&event, "/event"),
            field(&event, "/pageId"),
            field(&event, "/origin")
        ),
        (&json!("page.updated"), &json!(path), &json!("external"))
    );
    Ok(())
}

#[tokio::test]
async fn png_export_reports_an_unavailable_renderer_instead_of_validation_json()
-> std::io::Result<()> {
    let root = tempdir()?;
    let path = "Flow.md";
    fs::write(
        root.path().join(path),
        "```mermaid\nflowchart LR\nA --> B\n```",
    )?;
    let service = service(root.path()).await;
    let page = document(&service, path).await;

    let result = service
        .call(
            "export_png",
            json!({"page_id": path, "block_id": field(&page, "/page/blocks/0/id")}),
            Scope::Default,
        )
        .await;
    let error = result
        .err()
        .unwrap_or_else(|| panic!("PNG без рендерера должен вернуть ошибку"));
    assert_eq!((error.status, error.code), (400, "invalid_request"));
    assert_eq!(
        error.data.as_ref().and_then(|data| data.get("renderer")),
        Some(&json!("unavailable"))
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn startup_creates_its_root_and_stays_open_after_idle_eviction() -> std::io::Result<()> {
    let root = tempdir()?;
    let startup = root.path().join("Startup");
    let selected = root.path().join("Selected");
    fs::create_dir(&selected)?;
    let service = service(&startup).await;
    assert!(startup.is_dir());
    let descriptor = service
        .open_selected(selected)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    let selected_id = field(&descriptor, "/id");
    let vaults = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let result = call(&service, "list_vaults", json!({})).await;
            let vaults = field(&result, "/vaults")
                .as_array()
                .unwrap_or_else(|| panic!("Ожидался список хранилищ"));
            if !vaults
                .iter()
                .any(|vault| field(vault, "/id") == selected_id)
            {
                break result;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Выбранное хранилище не закрылось после простоя"));
    assert_eq!(
        vaults,
        json!({"vaults": [{"id": service.startup_id(), "name": "Startup"}]})
    );
    Ok(())
}
