use std::collections::BTreeSet;

use unicode_normalization::UnicodeNormalization;

use crate::disk::{Disk, file_type, same_inode};
use crate::{
    RelativePath, VaultFileError as Error, VaultFileProblem, VaultFileProblemCode, VaultFiles,
};
use rustix::fs::FileType;

mod incremental;
mod walk;

pub(super) const IGNORE_FILE: &str = ".livenoteignore";

/// Список видимых путей, скрытых записей и ошибок чтения каталогов.
#[derive(Debug, Default)]
pub struct VaultListing {
    pub files: Vec<String>,
    pub folders: Vec<String>,
    pub ignored_folders: Vec<String>,
    pub hidden_entries: Vec<String>,
    pub problems: Vec<VaultFileProblem>,
}

#[derive(Default)]
pub struct IgnoreRules(BTreeSet<String>);

impl IgnoreRules {
    pub(crate) fn read(disk: &Disk) -> Result<Self, Error> {
        let Some(file) = disk.read_optional(&RelativePath::new(IGNORE_FILE)?)? else {
            return Ok(Self::default());
        };
        let source = std::str::from_utf8(&file.bytes).map_err(|error| {
            Error::io(
                IGNORE_FILE,
                std::io::Error::new(std::io::ErrorKind::InvalidData, error),
            )
        })?;
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let rules = source.lines().filter_map(|line| {
            let line = line.trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix('/').unwrap_or(line);
            let line = line.strip_suffix('/').unwrap_or(line);
            let path: String = line.nfc().collect();
            (!path.contains(['\0', '\\'])
                && !path.split('/').any(|part| matches!(part, "" | "." | "..")))
            .then_some(path)
        });
        Ok(Self(rules.collect()))
    }

    fn matching_parent(&self, path: &str, directory: bool) -> bool {
        let normalized: String = path.nfc().collect();
        let mut parent = if directory {
            normalized.as_str()
        } else {
            normalized.rsplit_once('/').map_or("", |(parent, _)| parent)
        };
        while !parent.is_empty() {
            if self.0.contains(parent) {
                return true;
            }
            parent = parent.rsplit_once('/').map_or("", |(ancestor, _)| ancestor);
        }
        false
    }

    pub(crate) fn assert_visible(
        &self,
        disk: &Disk,
        path: &RelativePath,
        directory: bool,
    ) -> Result<(), Error> {
        let raw = path.as_str();
        if self.matching_parent(raw, directory) {
            return Err(Error::invalid(raw));
        }
        // На ФС без учёта регистра разные имена могут указывать на один каталог.
        let mut parent = if directory { raw } else { path.parent() };
        while !parent.is_empty() {
            let folded: String = parent.nfc().flat_map(char::to_lowercase).collect();
            for rule in &self.0 {
                if rule.to_lowercase() == folded {
                    let candidate = disk.stat(&RelativePath::new(parent)?)?;
                    let hidden = disk.stat(&RelativePath::new(rule)?)?;
                    if let (Some(candidate), Some(hidden)) = (candidate, hidden)
                        && file_type(&candidate) == FileType::Directory
                        && same_inode(&candidate, &hidden)
                    {
                        return Err(Error::invalid(raw));
                    }
                }
            }
            parent = parent.rsplit_once('/').map_or("", |(ancestor, _)| ancestor);
        }
        Ok(())
    }
}

impl VaultFiles {
    /// Перечисляет хранилище с учётом `.livenoteignore`. Git-правила принадлежат Git.
    ///
    /// # Errors
    /// Возвращает ошибку, если корень хранилища заменили.
    pub fn list(&self) -> Result<VaultListing, Error> {
        self.list_in("", false)
    }

    /// Перечисляет подкаталог. Служебный режим включает скрытые пути.
    ///
    /// # Errors
    /// Возвращает ошибку, если путь или корень небезопасен.
    pub fn list_in(
        &self,
        directory: &str,
        include_operational: bool,
    ) -> Result<VaultListing, Error> {
        self.disk.check_root()?;
        if !directory.is_empty() {
            let path = RelativePath::new(directory)?;
            if !include_operational {
                path.author_path(false)?;
            }
        }
        let mut listing = VaultListing {
            folders: vec![directory.into()],
            ..VaultListing::default()
        };
        let rules = if include_operational {
            None
        } else {
            match IgnoreRules::read(&self.disk) {
                Ok(rules) => Some(rules),
                Err(error) => {
                    listing.problems.push(error.problem(IGNORE_FILE));
                    Some(IgnoreRules::default())
                }
            }
        };
        listing.walk(&self.disk, (directory, None), rules.as_ref());
        listing.sort();
        Ok(listing)
    }
}

impl VaultListing {
    fn sort(&mut self) {
        self.files
            .sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        self.folders
            .sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        self.ignored_folders.sort();
        self.hidden_entries.sort();
    }
}
