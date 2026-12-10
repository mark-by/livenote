use crate::{
    ApiError, Output, args,
    edit::renamed,
    service::{after_refresh, decode, require_version},
    state::State,
    tree::Move,
};
use serde_json::Value;
use vault_read::VaultDocument;

pub fn run(state: &mut State, op: &str, args: Value) -> Result<Output, ApiError> {
    if let Some(read) = projected_read(op) {
        state.refresh_watched()?;
        return read(state, args);
    }
    match op {
        "set_rendered" => set_rendered(state, decode(args)?),
        _ => after_refresh(state, |state| run_refreshed(state, op, args)),
    }
}

type ProjectedRead = fn(&State, Value) -> Result<Output, ApiError>;

fn projected_read(op: &str) -> Option<ProjectedRead> {
    Some(match op {
        "get_vault" => |state, _| Output::json(state.snapshot()),
        "list_pages" => |state, _| Output::json(state.snapshot().pages),
        "get_page" => {
            |state, args| projected_document(state, args).and_then(|doc| Output::json(doc.page))
        }
        "get_document" => |state, args| projected_document(state, args).and_then(Output::json),
        "search" => search,
        _ => return None,
    })
}

fn projected_document(state: &State, args: Value) -> Result<VaultDocument, ApiError> {
    let args::PathArg { path } = decode(args)?;
    Ok(state.render_fields(state.require(&path)?.document()))
}

fn search(state: &State, args: Value) -> Result<Output, ApiError> {
    let args::Search { q, tag } = decode(args)?;
    let hits = state
        .projection
        .search(&q, tag.as_deref())
        .map_err(|err| ApiError::invalid(err.to_string()))?;
    Output::json(hits)
}

fn run_refreshed(state: &mut State, op: &str, args: Value) -> Result<Output, ApiError> {
    match op {
        "export_page" => export_page(state, args),
        "export_vault" => state.export_archive().map(Output::Bytes),
        _ => mutate(state, op, args),
    }
}

fn mutate(state: &mut State, op: &str, args: Value) -> Result<Output, ApiError> {
    match op {
        "update_page" => Output::json(state.update(decode(args)?, None)?),
        "delete_block" => decode(args).and_then(|args| delete_block(state, args)),
        "delete_page" => decode(args)
            .and_then(|args| state.delete_page(&args))
            .map(|()| Output::Empty),
        _ => tree_action(state, op, args),
    }
}

fn export_page(state: &State, args: Value) -> Result<Output, ApiError> {
    let args::PathArg { path } = decode(args)?;
    let document = state.require(&path)?.document();
    Ok(Output::Bytes(document.source.as_bytes().to_vec()))
}

fn delete_block(state: &mut State, args: args::Delete) -> Result<Output, ApiError> {
    let id = args
        .block_id
        .ok_or_else(|| ApiError::invalid("Требуется block_id"))?;
    let update = args::Update {
        page_id: args.page_id,
        expected: args.expected,
        title: None,
        block_order: None,
        delete_block_ids: Some(vec![id.clone()]),
    };
    Output::json(state.update(update, Some(&id))?)
}

fn set_rendered(state: &mut State, args: args::Rendered) -> Result<Output, ApiError> {
    let page = &state.require(&args.page_id)?.document().page;
    if page.revision == args.revision && page.blocks.iter().any(|block| block.id == args.block_id) {
        state
            .renders
            .entry(args.page_id.clone())
            .or_default()
            .insert(args.block_id.clone(), args);
    }
    Ok(Output::Empty)
}

fn tree_action(state: &mut State, op: &str, args: Value) -> Result<Output, ApiError> {
    match op {
        "create_folder" => decode(args)
            .and_then(|args: args::Folder| {
                state.create_folder(&args.path, &args.expected_tree_version)
            })
            .and_then(Output::json),
        "delete_folder" => decode(args)
            .and_then(|args: args::Folder| {
                state.delete_folder(&args.path, &args.expected_tree_version, args.recursive)
            })
            .and_then(Output::json),
        "move_folder" => decode(args).and_then(|args| move_folder(state, args)),
        "move_document" => decode(args).and_then(|args| move_document(state, &args)),
        "patch_metadata" => decode(args).and_then(|args| patch_metadata(state, args)),
        _ => Err(ApiError::not_found("Операция не найдена")),
    }
}

fn move_document(state: &mut State, args: &args::MoveDocument) -> Result<Output, ApiError> {
    require_version(&args.expected)?;
    state
        .move_path(
            &args.from,
            &args.to,
            Move::Document {
                expected: &args.expected,
                source: None,
            },
        )
        .map(Output::Json)
}

fn move_folder(state: &mut State, args: args::Folder) -> Result<Output, ApiError> {
    let from = args
        .from
        .ok_or_else(|| ApiError::invalid("Требуется from"))?;
    state
        .move_path(
            &from,
            &args.path,
            Move::Folder {
                expected: &args.expected_tree_version,
            },
        )
        .map(Output::Json)
}

fn patch_metadata(state: &mut State, args: args::Metadata) -> Result<Output, ApiError> {
    let args::Metadata {
        path,
        expected,
        title,
        aliases,
        tags,
    } = args;
    require_version(&expected)?;
    if aliases.is_some() || tags.is_some() {
        return Err(ApiError::invalid(
            "Редактируйте aliases в YAML и #теги в исходнике",
        ));
    }
    let title = title.ok_or_else(|| ApiError::invalid("Требуется title"))?;
    let next = renamed(&path, &title);
    state.move_path(
        &path,
        &next,
        Move::Document {
            expected: &expected,
            source: None,
        },
    )?;
    Output::json(state.render_fields(state.require(&next)?.document()))
}
