use std::collections::{BTreeSet, HashSet};

use super::{Error, IgnoreRules, RelativePath, VaultFiles, VaultListing};

impl VaultFiles {
    /// Обновляет только затронутые пути и возвращает корни сверенных поддеревьев.
    /// Возвращает `None` без изменения списка, если нельзя исключить изменение другого имени inode.
    ///
    /// # Errors
    /// Возвращает ошибку корня или правил видимости. Вызывающий может повторить полный обход.
    pub fn update_listing(
        &self,
        listing: &mut VaultListing,
        paths: &BTreeSet<RelativePath>,
    ) -> Result<Option<BTreeSet<String>>, Error> {
        self.disk.check_root()?;
        // Удалённое имя могло изменить общий inode до удаления.
        if !paths
            .iter()
            .all(|path| self.disk.stat(path).is_ok_and(|stat| stat.is_some()))
        {
            return Ok(None);
        }
        let rules = IgnoreRules::read(&self.disk)?;
        let roots = listing.scan_roots(paths);
        let mut replacement = VaultListing::default();
        for root in &roots {
            let (parent, name) = parent_and_name(root);
            if !rules.matching_parent(parent, true)
                && replacement.walk(&self.disk, (parent, Some(name)), Some(&rules))
            {
                return Ok(None);
            }
        }
        // Если родитель перестал читаться, одного поддерева уже недостаточно.
        if let Some(problem) = replacement
            .problems
            .iter()
            .find(|p| !affected(&p.path, &roots))
        {
            return Err(Error::unsafe_path(&problem.path));
        }
        listing.replace(replacement, &roots);
        Ok(Some(roots))
    }
}

impl VaultListing {
    fn scan_roots(&self, paths: &BTreeSet<RelativePath>) -> BTreeSet<String> {
        let folders: HashSet<_> = self.folders.iter().map(String::as_str).collect();
        let mut roots = BTreeSet::new();
        for path in paths {
            let mut root = path.as_str();
            loop {
                let (parent, _) = parent_and_name(root);
                if parent.is_empty() || folders.contains(parent) {
                    break;
                }
                root = parent;
            }
            if !affected(root, &roots) {
                roots.insert(root.to_owned());
            }
        }
        roots
    }

    fn replace(&mut self, replacement: Self, roots: &BTreeSet<String>) {
        for (paths, changed) in [
            (&mut self.files, replacement.files),
            (&mut self.folders, replacement.folders),
            (&mut self.ignored_folders, replacement.ignored_folders),
            (&mut self.hidden_entries, replacement.hidden_entries),
        ] {
            paths.retain(|path| !affected(path, roots));
            paths.extend(changed);
        }
        self.problems
            .retain(|problem| !affected(&problem.path, roots));
        self.problems.extend(replacement.problems);
        self.sort();
    }
}

fn parent_and_name(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn affected(mut path: &str, roots: &BTreeSet<String>) -> bool {
    while !path.is_empty() {
        if roots.contains(path) {
            return true;
        }
        path = parent_and_name(path).0;
    }
    false
}
