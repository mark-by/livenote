use std::collections::{BTreeSet, HashMap};

use super::{Files, NOTE};
use vault_read::{ProblemCode, VaultProblem, VaultProjection, VaultScan};

#[test]
fn conflicted_target_stops_contributing_links_while_its_path_remains_listed()
-> Result<(), Box<dyn std::error::Error>> {
    let neighbor = "Neighbor.md";
    let target = "Target.md";
    let paths = [neighbor.to_owned(), target.to_owned()];
    let scan = VaultScan {
        files: &paths,
        ..VaultScan::default()
    };
    let mut files = Files {
        contents: HashMap::from([
            (neighbor, (&b"[[Target alias]]"[..], "neighbor")),
            (
                target,
                (
                    &b"---\naliases: [Target alias]\n---\n\n[[Neighbor]]"[..],
                    "valid",
                ),
            ),
        ]),
        ..Files::default()
    };
    let mut projection = VaultProjection::new();
    projection.reconcile(scan, &files);
    let before = projection
        .document(neighbor)
        .ok_or("missing neighbor")?
        .document();
    assert_eq!(
        before
            .links
            .iter()
            .map(|link| link.target_page_id.as_deref())
            .collect::<Vec<_>>(),
        [Some(target)],
    );
    assert_eq!(
        before
            .backlinks
            .iter()
            .map(|link| link.path.as_str())
            .collect::<Vec<_>>(),
        [target],
    );

    files.contents.insert(
        target,
        (
            b"<<<<<<< HEAD\nleft\n=======\nright\n>>>>>>> branch\n",
            "conflict",
        ),
    );
    projection.reconcile_dirty(scan, &files, &BTreeSet::from([target.to_owned()]));

    assert!(projection.document(target).is_none());
    let after = projection
        .document(neighbor)
        .ok_or("missing neighbor")?
        .document();
    assert_eq!(
        after
            .links
            .iter()
            .map(|link| link.target_page_id.as_deref())
            .collect::<Vec<_>>(),
        [None],
    );
    assert!(after.backlinks.is_empty());
    Ok(())
}

#[test]
fn dirty_subtree_refreshes_descendants_without_reloading_its_neighbor()
-> Result<(), Box<dyn std::error::Error>> {
    let neighbor = "Folders/Keep.md";
    let paths = [NOTE.to_owned(), neighbor.to_owned()];
    let scan = VaultScan {
        files: &paths,
        ..VaultScan::default()
    };
    let mut projection = VaultProjection::new();
    let mut files = Files {
        contents: HashMap::from([
            (NOTE, (&b"before"[..], "old")),
            (neighbor, (&b"keep"[..], "keep")),
        ]),
        ..Files::default()
    };
    projection.reconcile(scan, &files);

    files.contents.insert(NOTE, (b"dirty", "new"));
    files
        .contents
        .insert(neighbor, (b"not yet reported", "other"));
    projection.reconcile_dirty(scan, &files, &BTreeSet::from(["Folder".to_owned()]));

    assert_eq!(
        projection
            .document(NOTE)
            .ok_or("missing dirty note")?
            .source(),
        "dirty"
    );
    assert_eq!(
        projection
            .document(neighbor)
            .ok_or("missing neighbor")?
            .source(),
        "keep"
    );
    Ok(())
}

#[test]
fn missing_listed_note_and_quarantined_note_have_distinct_diagnostics() {
    let missing = "Missing.md";
    let quarantined = "Quarantined.md";
    let paths = [missing.to_owned(), quarantined.to_owned()];
    let recovery = [VaultProblem {
        code: ProblemCode::UnsafePath,
        path: quarantined.to_owned(),
        message: "Recovery required".to_owned(),
        page_id: None,
        block_id: None,
    }];
    let scan = VaultScan {
        files: &paths,
        recovery_problems: &recovery,
        ..VaultScan::default()
    };
    let mut projection = VaultProjection::new();

    projection.reconcile(scan, &Files::default());

    let diagnostics = projection
        .problems()
        .iter()
        .map(|problem| {
            (
                problem.path.as_str(),
                problem.code,
                problem.page_id.as_deref(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        diagnostics,
        [
            (quarantined, ProblemCode::UnsafePath, None),
            (missing, ProblemCode::UnreadableFile, Some(missing)),
        ]
    );
    assert_eq!(projection.documents().count(), 0);
}
