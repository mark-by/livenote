use crate::{
    AssetRead, DocumentInput, FileFailure, ProblemCode, markdown::Syntax, openable,
    record::FileText,
};

use super::{
    Arc, Entry, HashMap, Observation, Observations, ParsedDocument, VaultProblem, VaultProjection,
    VaultReadSource,
};

pub(super) struct ProjectedPage {
    pub(super) entry: Entry,
    pub(super) parsed: Arc<ParsedDocument>,
    pub(super) graph_changed: bool,
}

impl VaultProjection {
    pub(super) fn project_page(
        &self,
        (path, position): (&str, usize),
        observations: &mut Observations<'_, impl VaultReadSource>,
        problems: &mut Vec<VaultProblem>,
    ) -> Option<ProjectedPage> {
        if !openable(path) || observations.is_quarantined(path) {
            return None;
        }
        let file = match observations.file(path) {
            Ok(file) => file,
            Err(_) => return None,
        };
        let (source, syntax) = document_text(path, &file.text, problems)?;
        let assets = observe_assets(syntax, observations);
        let entry = Entry {
            position,
            file: Arc::clone(&file),
            assets,
        };
        let (parsed, graph_changed) = self.reuse_or_materialize((path, source), syntax, &entry);
        Some(ProjectedPage {
            entry,
            parsed,
            graph_changed,
        })
    }

    fn reuse_or_materialize(
        &self,
        (path, source): (&str, &str),
        syntax: &Arc<Syntax>,
        entry: &Entry,
    ) -> (Arc<ParsedDocument>, bool) {
        let old = self
            .entries
            .get(path)
            .and_then(|old| self.pages.get(old.position).map(|page| (old, page)));
        if let Some((_, page)) =
            old.filter(|(old, _)| Arc::ptr_eq(&entry.file, &old.file) && entry.assets == old.assets)
        {
            return (Arc::clone(page), false);
        }
        let input = DocumentInput {
            path,
            source,
            times: entry.file.times(),
        };
        let mut page = ParsedDocument::materialize(input, Arc::clone(syntax), |path| {
            asset_read(entry.assets.get(path))
        });
        if let Some((_, previous)) = old.filter(|(_, previous)| previous.same_graph_input(&page)) {
            page.set_graph(
                previous.links().to_vec(),
                previous.document().backlinks.clone(),
            );
            return (Arc::new(page), false);
        }
        (Arc::new(page), true)
    }
}

fn document_text<'a>(
    path: &str,
    text: &'a FileText,
    problems: &mut Vec<VaultProblem>,
) -> Option<(&'a str, &'a Arc<Syntax>)> {
    match text {
        FileText::Document { source, syntax } => return Some((source, syntax)),
        FileText::Conflict { .. } => problems.push(VaultProblem::document(
            ProblemCode::GitConflict,
            path,
            "Обнаружен конфликт Git",
        )),
        FileText::Invalid { problem } => problems.push(problem.clone()),
        FileText::Binary => {}
    }
    None
}

fn observe_assets(
    syntax: &Syntax,
    observations: &mut Observations<'_, impl VaultReadSource>,
) -> HashMap<String, Observation> {
    let mut assets = HashMap::new();
    for embed in syntax.spans.iter().filter_map(|span| span.embed.as_ref()) {
        assets
            .entry(embed.path.clone())
            .or_insert_with(|| observations.file(&embed.path));
    }
    assets
}

fn asset_read(observation: Option<&Observation>) -> Result<AssetRead, FileFailure> {
    match observation {
        Some(Ok(record)) => record.asset().map_err(|code| FileFailure {
            code,
            message: String::new(),
        }),
        Some(Err(failure)) => Err(failure.clone()),
        None => Err(FileFailure {
            code: ProblemCode::UnreadableFile,
            message: String::new(),
        }),
    }
}
