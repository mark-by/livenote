use livenote_diagrams::DiagramEngine;

use super::{OpenError, Service, fs, open_selected, remember, restored, stage};

#[tokio::test]
async fn successful_in_session_open_is_restored_on_next_launch() {
    let temp = tempfile::tempdir().expect("Временный каталог");
    let config = temp.path();
    let startup = config.join("startup");
    let selected = config.join("selected");
    fs::create_dir(&selected).expect("Выбранная папка");
    let engine = DiagramEngine::new(config.join("no-browser"), config.join("no-worker"));
    let service = Service::open(&startup, engine, "default".into())
        .await
        .expect("Стартовое хранилище");
    remember(config, stage(config, &startup).expect("Стартовый путь"))
        .expect("Стартовый путь сохранён");

    open_selected(&service, config, selected.clone())
        .await
        .expect("Выбранное хранилище открылось");

    assert_eq!(
        restored(config).expect("Путь для следующего запуска"),
        Some(selected)
    );
}

#[tokio::test]
async fn failed_in_session_open_keeps_previous_vault_and_restore_path() {
    let temp = tempfile::tempdir().expect("Временный каталог");
    let config = temp.path();
    let startup = config.join("startup");
    let engine = DiagramEngine::new(config.join("no-browser"), config.join("no-worker"));
    let service = Service::open(&startup, engine, "default".into())
        .await
        .expect("Стартовое хранилище");
    remember(config, stage(config, &startup).expect("Стартовый путь"))
        .expect("Стартовый путь сохранён");
    let startup_id = service.startup_id();

    let result = open_selected(&service, config, config.join("missing")).await;

    assert!(matches!(result, Err(OpenError::Service(_))));
    assert!(service.agent_vault(startup_id).is_ok());
    assert_eq!(
        restored(config).expect("Путь для следующего запуска"),
        Some(startup)
    );
}
