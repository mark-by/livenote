use anyhow::{Context, Result};
use livenote_vault_service::{ApiError, Service};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tempfile::NamedTempFile;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio_util::sync::CancellationToken;

const PICK_TITLE: &str = "Выберите папку для LiveNote";

struct StartupSelection(PathBuf);

#[derive(Debug, thiserror::Error)]
pub(super) enum OpenError {
    #[error("LiveNote завершает работу")]
    Closing,
    #[error("Системный диалог недоступен")]
    Unavailable,
    #[error("Диалог выбора каталога уже открыт")]
    Busy,
    #[error("Системный диалог не вернул путь к папке")]
    InvalidPath,
    #[error("Не удалось сохранить путь к папке: {0}")]
    Config(#[source] anyhow::Error),
    #[error("{}", .0.message)]
    Service(#[from] ApiError),
}

#[derive(Clone)]
pub(super) struct Picker {
    pub(super) gate: Arc<Semaphore>,
    pub(super) shutdown: CancellationToken,
}

impl Picker {
    pub(super) async fn pick(
        &self,
        app: &AppHandle,
        title: &str,
    ) -> Result<Option<(PathBuf, OwnedSemaphorePermit)>, OpenError> {
        if self.shutdown.is_cancelled() {
            return Err(OpenError::Closing);
        }
        let permit = Arc::clone(&self.gate)
            .try_acquire_owned()
            .map_err(|_| OpenError::Busy)?;
        tokio::select! {
            biased;
            () = self.shutdown.cancelled() => Err(OpenError::Closing),
            result = pick(app, title, permit) => result.map(|(path, permit)| path.map(|path| (path, permit))),
        }
    }

    pub(super) async fn open(
        &self,
        app: &AppHandle,
        service: &Service,
    ) -> Result<Option<Value>, OpenError> {
        let Some((path, _permit)) = self.pick(app, PICK_TITLE).await? else {
            return Ok(None);
        };
        let dir = config_dir(app)?;
        open_selected(service, &dir, path).await.map(Some)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct VaultConfig {
    vault_path: PathBuf,
}

pub(super) fn lock_instance(dir: &Path) -> Result<Option<File>> {
    fs::create_dir_all(dir).context("Не удалось создать каталог настроек LiveNote")?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("instance.lock"))
        .context("Не удалось открыть файл блокировки LiveNote")?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => {
            Err(error).context("Не удалось заблокировать запуск LiveNote")
        }
    }
}

fn usable_vault(path: &Path) -> bool {
    path.is_absolute() && path.to_str().is_some() && fs::read_dir(path).is_ok()
}

pub(super) async fn select(app: &AppHandle, config_dir: &Path) -> Result<Option<PathBuf>> {
    if let Some(path) = restored(config_dir)? {
        return Ok(Some(path));
    }

    let (path, ()) = pick(app, PICK_TITLE, ()).await?;
    if let Some(path) = &path {
        anyhow::ensure!(usable_vault(path), "Нет доступа к выбранной папке");
        anyhow::ensure!(
            app.manage(StartupSelection(path.clone())),
            "Стартовая папка LiveNote уже выбрана"
        );
    }
    Ok(path)
}

async fn pick<T: Send + 'static>(
    app: &AppHandle,
    title: &str,
    lease: T,
) -> Result<(Option<PathBuf>, T), OpenError> {
    let (selected, wait) = oneshot::channel();
    app.dialog()
        .file()
        .set_title(title)
        .pick_folder(move |folder| {
            drop(selected.send((folder, lease)));
        });
    let (folder, lease) = wait.await.map_err(|_| OpenError::Unavailable)?;
    let path = folder
        .map(|folder| folder.into_path().map_err(|_| OpenError::InvalidPath))
        .transpose()?;
    Ok((path, lease))
}

fn config_dir(app: &AppHandle) -> Result<PathBuf, OpenError> {
    app.path()
        .app_config_dir()
        .context("Не удалось определить каталог настроек LiveNote")
        .map_err(OpenError::Config)
}

pub(super) fn remember_startup(app: &AppHandle) -> Result<(), OpenError> {
    if let Some(selection) = app.try_state::<StartupSelection>() {
        let dir = config_dir(app)?;
        let staged = stage(&dir, &selection.0).map_err(OpenError::Config)?;
        remember(&dir, staged).map_err(OpenError::Config)?;
    }
    Ok(())
}

fn restored(config_dir: &Path) -> Result<Option<PathBuf>> {
    let bytes = match fs::read(config_dir.join("vault.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("Не удалось прочитать настройки LiveNote"),
    };
    Ok(serde_json::from_slice::<VaultConfig>(&bytes)
        .ok()
        .map(|config| config.vault_path)
        .filter(|path| usable_vault(path)))
}

fn stage(config_dir: &Path, path: &Path) -> Result<NamedTempFile> {
    let config = VaultConfig {
        vault_path: path.to_owned(),
    };
    let mut tmp = tempfile::NamedTempFile::new_in(config_dir)
        .context("Не удалось создать временный файл настроек LiveNote")?;
    serde_json::to_writer(&mut tmp, &config).context("Не удалось сохранить путь к папке")?;
    writeln!(tmp).context("Не удалось записать настройки LiveNote")?;
    Ok(tmp)
}

fn remember(config_dir: &Path, staged: NamedTempFile) -> Result<()> {
    staged
        .persist(config_dir.join("vault.json"))
        .context("Не удалось заменить файл настроек LiveNote")?;
    Ok(())
}

async fn open_selected(
    service: &Service,
    config_dir: &Path,
    path: PathBuf,
) -> Result<Value, OpenError> {
    let staged = stage(config_dir, &path).map_err(OpenError::Config)?;
    let vault = service.open_selected(path).await?;
    remember(config_dir, staged).map_err(OpenError::Config)?;
    Ok(vault)
}

#[cfg(test)]
mod tests;
