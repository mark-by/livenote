use crate::{
    FileBytes, FileFailure, FileTimes, ProblemCode, VaultProblem, VaultReadSource, file_version,
    links::utf16_cmp,
    openable,
    record::{FileRecord, Records},
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};
use unicode_normalization::UnicodeNormalization;

/// Результат безопасного сканирования. Пути используют разделитель POSIX.
#[derive(Debug, Clone, Copy, Default)]
pub struct VaultScan<'a> {
    pub files: &'a [String],
    pub folders: &'a [String],
    pub problems: &'a [VaultProblem],
    pub recovery_problems: &'a [VaultProblem],
    pub ignored_folders: &'a [String],
}

/// Подготовленные байты. `None` означает удаление.
#[derive(Debug, Clone, Copy)]
pub struct StagedFile<'a> {
    pub path: &'a str,
    pub source: Option<&'a [u8]>,
}

pub(crate) type Observation = Result<Arc<FileRecord>, FileFailure>;

pub(crate) struct Observations<'a, S> {
    previous: &'a Records,
    files: &'a S,
    quarantined: HashMap<&'a str, &'a VaultProblem>,
    observed: HashMap<String, Observation>,
    changes: HashMap<&'a str, Observation>,
    dirty: Option<&'a BTreeSet<String>>,
}

pub(crate) struct ScannedTree {
    pub(crate) folders: Vec<String>,
    pub(crate) paths: Vec<String>,
    pub(crate) problems: Vec<VaultProblem>,
    pub(crate) version: String,
}

impl<'a, S: VaultReadSource> Observations<'a, S> {
    pub(crate) fn new(
        scan: VaultScan<'a>,
        source: (&'a S, Option<&'a BTreeSet<String>>),
        previous: &'a Records,
    ) -> Self {
        let quarantined = scan
            .recovery_problems
            .iter()
            .map(|problem| (problem.path.as_str(), problem))
            .collect();
        Self {
            previous,
            files: source.0,
            quarantined,
            observed: HashMap::new(),
            changes: HashMap::new(),
            dirty: source.1,
        }
    }

    fn observe(&mut self, path: &str, listed: bool) -> Observation {
        self.observed
            .entry(path.to_owned())
            .or_insert_with(|| {
                if let Some(problem) = self.quarantined.get(path) {
                    return Err(FileFailure {
                        code: problem.code,
                        message: problem.message.clone(),
                    });
                }
                if listed
                    && self.dirty.is_some_and(|roots| !affected(path, roots))
                    && let Some(old) = self.previous.get(path)
                {
                    return Ok(Arc::clone(old));
                }
                let stamp = self.files.stamp(path)?;
                if let Some(old) = self.previous.get(path).filter(|old| old.stamp == stamp) {
                    return Ok(Arc::clone(old));
                }
                Ok(Arc::new(FileRecord::parse(
                    path,
                    self.files.read_bytes(path)?,
                )))
            })
            .clone()
    }

    pub(crate) fn scan(
        &mut self,
        scan: VaultScan<'_>,
        staged: &'a [StagedFile<'a>],
        staged_times: impl Fn(&str) -> FileTimes,
    ) -> ScannedTree {
        let mut problems = scan.problems.to_vec();
        problems.extend(
            scan.recovery_problems
                .iter()
                .filter(|p| !ignored(&p.path, scan.ignored_folders))
                .cloned(),
        );
        let mut paths = scan.files.to_vec();
        paths.sort_by(|a, b| utf16_cmp(a, b));
        let versions: Vec<_> = paths
            .iter()
            .map(|path| (path.as_str(), self.confirmed_version(path, &mut problems)))
            .collect();
        let mut folders = scan.folders.to_vec();
        folders.sort_by(|a, b| utf16_cmp(a, b));
        #[expect(clippy::expect_used, reason = "строки сериализуются всегда")]
        let tree = serde_json::to_vec(&(&folders, versions)).expect("вход версии дерева");
        let version = file_version(&tree);

        if !staged.is_empty() {
            paths = self.stage_paths(paths, scan.ignored_folders, (staged, staged_times));
        }

        ScannedTree {
            folders,
            paths,
            problems,
            version,
        }
    }

    fn confirmed_version(&mut self, path: &str, problems: &mut Vec<VaultProblem>) -> String {
        let failure = match self.observe(path, true) {
            Ok(record) => return record.version.clone(),
            Err(failure) => failure,
        };
        let (code, version) = if failure.code == ProblemCode::MissingAsset {
            (ProblemCode::UnreadableFile, "missing")
        } else {
            (failure.code, failure.code.as_str())
        };
        if !self.is_quarantined(path) {
            problems.push(VaultProblem {
                code,
                path: path.to_owned(),
                message: failure.message,
                page_id: openable(path).then(|| path.to_owned()),
                block_id: None,
            });
        }
        version.to_owned()
    }

    fn stage_paths(
        &mut self,
        paths: Vec<String>,
        ignored_folders: &[String],
        (staged, staged_times): (&'a [StagedFile<'a>], impl Fn(&str) -> FileTimes),
    ) -> Vec<String> {
        let mut present: HashSet<_> = paths.into_iter().collect();
        for file in staged {
            if openable(file.path)
                && !file.path.starts_with(".livenote/")
                && !ignored(file.path, ignored_folders)
            {
                let observation = stage_file(file, &mut present, &staged_times);
                self.changes.insert(file.path, observation);
            }
        }
        let mut paths: Vec<_> = present.into_iter().collect();
        paths.sort_by(|a, b| utf16_cmp(a, b));
        paths
    }

    pub(crate) fn is_quarantined(&self, path: &str) -> bool {
        self.quarantined.contains_key(path)
    }

    pub(crate) fn file(&mut self, path: &str) -> Observation {
        self.changes
            .get(path)
            .cloned()
            .unwrap_or_else(|| self.observe(path, false))
    }

    pub(crate) fn into_records(self) -> Records {
        self.observed
            .into_iter()
            .filter_map(|(path, result)| result.ok().map(|file| (path, file)))
            .collect()
    }
}

fn stage_file(
    file: &StagedFile<'_>,
    present: &mut HashSet<String>,
    staged_times: impl Fn(&str) -> FileTimes,
) -> Observation {
    let Some(source) = file.source else {
        present.remove(file.path);
        return Err(FileFailure {
            code: ProblemCode::MissingAsset,
            message: "Файл удалён".to_owned(),
        });
    };
    present.insert(file.path.to_owned());
    let bytes = FileBytes {
        bytes: source.to_vec(),
        stamp: String::new(),
        times: staged_times(file.path),
    };
    Ok(Arc::new(FileRecord::parse(file.path, bytes)))
}

fn affected(mut path: &str, roots: &BTreeSet<String>) -> bool {
    loop {
        if roots.contains(path) {
            return true;
        }
        let Some((parent, _)) = path.rsplit_once('/') else {
            return false;
        };
        path = parent;
    }
}

fn ignored(path: &str, folders: &[String]) -> bool {
    let normalized: String = path.nfc().collect();
    folders
        .iter()
        .map(|folder| folder.nfc().collect::<String>())
        .any(|folder| {
            normalized
                .strip_prefix(&folder)
                .is_some_and(|suffix| suffix.starts_with('/'))
        })
}
