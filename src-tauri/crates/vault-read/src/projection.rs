use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use crate::{
    FileTimes, ParsedDocument, SearchError, VaultIndex, VaultProblem, VaultReadSource,
    VaultSearchHit, VaultSnapshot,
    links::populate,
    observations::{Observation, Observations, ScannedTree, StagedFile, VaultScan},
    record::{FileRecord, Records},
    snapshot,
};

mod page;

#[derive(Debug)]
struct Entry {
    position: usize,
    file: Arc<FileRecord>,
    assets: HashMap<String, Observation>,
}

/// Сверяет проекцию с результатом сканирования. Не открывает файлы Vault.
#[derive(Debug, Default)]
pub struct VaultProjection {
    index: Option<VaultIndex>,
    records: Records,
    paths: Vec<String>,
    folders: Vec<String>,
    entries: HashMap<String, Entry>,
    pages: Vec<Arc<ParsedDocument>>,
    problems: Vec<VaultProblem>,
    tree_version: String,
}

impl VaultProjection {
    /// Создаёт проекцию без постоянного кэша.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Создаёт проекцию с кэшем. Повреждённый кэш не блокирует чтение.
    #[must_use]
    pub fn with_index(mut index: VaultIndex) -> Self {
        let records = index.load();
        Self {
            records,
            index: Some(index),
            ..Self::default()
        }
    }

    /// Возвращает разобранный документ по точному пути.
    pub fn document(&self, path: &str) -> Option<&ParsedDocument> {
        self.entries
            .get(path)
            .and_then(|entry| self.pages.get(entry.position))
            .map(Arc::as_ref)
    }

    /// Возвращает документы в порядке ключей JavaScript.
    pub fn documents(&self) -> impl Iterator<Item = &ParsedDocument> {
        self.pages.iter().map(Arc::as_ref)
    }

    /// Возвращает диагностику сканирования и открываемых файлов.
    pub fn problems(&self) -> &[VaultProblem] {
        &self.problems
    }

    /// Возвращает версию подтверждённого дерева, включая вложения и пустые папки.
    pub fn tree_version(&self) -> &str {
        &self.tree_version
    }

    /// Возвращает снимок списка заметок, файлов, папок и тегов.
    pub fn snapshot(&self, vault_name: Option<&str>) -> VaultSnapshot {
        snapshot::build(self, vault_name, &self.folders)
    }

    /// Ищет Markdown по всем словам запроса и точному тегу.
    ///
    /// # Errors
    /// Возвращает [`SearchError`], если запрос длиннее 500 единиц UTF-16.
    pub fn search(
        &self,
        query: &str,
        tag: Option<&str>,
    ) -> Result<Vec<VaultSearchHit>, SearchError> {
        snapshot::search(self, query, tag)
    }

    /// Применяет подтверждённый результат сканирования, затем обновляет кэш.
    pub fn reconcile(&mut self, scan: VaultScan<'_>, files: &impl VaultReadSource) {
        self.reconcile_with_dirty(scan, (files, None));
    }

    /// Повторно использует подтверждённые записи вне сверенных поддеревьев.
    pub fn reconcile_dirty(
        &mut self,
        scan: VaultScan<'_>,
        files: &impl VaultReadSource,
        dirty: &BTreeSet<String>,
    ) {
        self.reconcile_with_dirty(scan, (files, Some(dirty)));
    }

    fn reconcile_with_dirty(
        &mut self,
        scan: VaultScan<'_>,
        source: (&impl VaultReadSource, Option<&BTreeSet<String>>),
    ) {
        let records = self.project(scan, source, &[], |_| FileTimes::default());
        if let Some(index) = &mut self.index {
            let visible_records = self
                .paths
                .iter()
                .filter_map(|path| {
                    records
                        .get(path)
                        .map(|record| (path.clone(), Arc::clone(record)))
                })
                .collect();
            index.save(visible_records);
        }
        self.records = records;
    }

    /// Показывает подтверждённое дерево с подготовленными изменениями документов.
    /// Версия дерева и SQLite учитывают только подтверждённые байты.
    pub fn reconcile_staged(
        &mut self,
        scan: VaultScan<'_>,
        files: &impl VaultReadSource,
        staged: &[StagedFile<'_>],
    ) {
        self.reconcile_staged_with_times(scan, files, staged, |_| FileTimes::default());
    }

    /// Показывает подготовленные изменения с фактическими временами файлов.
    pub fn reconcile_staged_with_times(
        &mut self,
        scan: VaultScan<'_>,
        files: &impl VaultReadSource,
        staged: &[StagedFile<'_>],
        times: impl Fn(&str) -> FileTimes,
    ) {
        self.project(scan, (files, None), staged, times);
    }

    fn project(
        &mut self,
        scan: VaultScan<'_>,
        source: (&impl VaultReadSource, Option<&BTreeSet<String>>),
        staged: &[StagedFile<'_>],
        times: impl Fn(&str) -> FileTimes,
    ) -> Records {
        let mut observations = Observations::new(scan, source, &self.records);
        let ScannedTree {
            paths,
            folders,
            mut problems,
            version,
        } = observations.scan(scan, staged, times);
        self.tree_version = version;
        self.folders = folders;
        let mut entries = HashMap::new();
        let mut pages = Vec::new();
        let mut graph_changed = self.paths != paths;
        for path in &paths {
            let Some(page::ProjectedPage {
                entry,
                parsed,
                graph_changed: page_changed,
            }) = self.project_page((path, pages.len()), &mut observations, &mut problems)
            else {
                continue;
            };
            graph_changed |= page_changed;
            problems.extend_from_slice(parsed.problems());
            entries.insert(path.clone(), entry);
            pages.push(parsed);
        }
        if graph_changed || self.entries.len() != entries.len() {
            populate(&mut pages, &paths);
        }
        self.entries = entries;
        self.pages = pages;
        self.problems = problems;
        self.paths = paths;
        observations.into_records()
    }
}
