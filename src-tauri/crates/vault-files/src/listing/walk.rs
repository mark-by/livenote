use std::ffi::CStr;

use super::{
    Disk, Error, FileType, IGNORE_FILE, IgnoreRules, RelativePath, VaultFileProblem,
    VaultFileProblemCode, VaultListing, file_type,
};

struct ListingWalk<'a> {
    disk: &'a Disk,
    rules: Option<&'a IgnoreRules>,
    listing: &'a mut VaultListing,
    has_hardlinks: bool,
}

impl VaultListing {
    pub(super) fn walk(
        &mut self,
        disk: &Disk,
        start: (&str, Option<&str>),
        rules: Option<&IgnoreRules>,
    ) -> bool {
        let mut walker = ListingWalk {
            disk,
            rules,
            listing: self,
            has_hardlinks: false,
        };
        let mut pending = vec![(start.0.to_owned(), start.1)];
        while let Some((directory, selected)) = pending.pop() {
            if let Err(error) = walker.visit_directory((&directory, selected), &mut pending) {
                walker.listing.problems.push(error.problem(&directory));
            }
        }
        walker.has_hardlinks
    }
}

impl ListingWalk<'_> {
    fn visit_directory<'a>(
        &mut self,
        (directory, selected): (&str, Option<&str>),
        pending: &mut Vec<(String, Option<&'a str>)>,
    ) -> Result<(), Error> {
        for entry in self.disk.entries(directory)? {
            let entry = entry.map_err(|error| Error::errno(directory, error))?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..")
                || selected.is_some_and(|selected| name.to_bytes() != selected.as_bytes())
            {
                continue;
            }
            if let Some(path) = self.visit_entry(directory, name) {
                pending.push((path, None));
            }
        }
        Ok(())
    }

    fn visit_entry(&mut self, directory: &str, name: &CStr) -> Option<String> {
        let label = name.to_string_lossy();
        let child = if directory.is_empty() {
            label.into_owned()
        } else {
            format!("{directory}/{label}")
        };
        if self.rules.is_some() {
            if child == IGNORE_FILE {
                return None;
            }
            if matches!(name.to_bytes(), b".git" | b".livenote") {
                self.listing.hidden_entries.push(child);
                return None;
            }
        }
        match entry_path(&child, name) {
            Ok(path) => self.record_entry(child, &path),
            Err(problem) => {
                self.listing.problems.push(problem);
                None
            }
        }
    }

    fn record_entry(&mut self, child: String, path: &RelativePath) -> Option<String> {
        let stat = match self.disk.stat(path) {
            Ok(stat) => stat?,
            Err(error) => {
                self.listing.problems.push(error.problem(&child));
                return None;
            }
        };
        match file_type(&stat) {
            FileType::Directory => self.record_folder(child),
            FileType::RegularFile => {
                self.has_hardlinks |= stat.st_nlink > 1;
                self.listing.files.push(child);
                None
            }
            _ => None,
        }
    }

    fn record_folder(&mut self, path: String) -> Option<String> {
        if self
            .rules
            .is_some_and(|rules| rules.matching_parent(&path, true))
        {
            self.listing.ignored_folders.push(path.clone());
            self.listing.hidden_entries.push(path);
            return None;
        }
        self.listing.folders.push(path.clone());
        Some(path)
    }
}

fn entry_path(child: &str, name: &CStr) -> Result<RelativePath, VaultFileProblem> {
    let path = RelativePath::new(child).map_err(|error| error.problem(child))?;
    if name.to_str().is_err() {
        return Err(VaultFileProblem {
            path: child.to_owned(),
            code: VaultFileProblemCode::UnreadableFile,
            message: "Имя файла не является строкой UTF-8".into(),
        });
    }
    Ok(path)
}
