use std::{collections::BTreeSet, fs};

use tempfile::tempdir;
use vault_files::{RelativePath, VaultFiles, VaultListing};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn a_changed_shared_inode_requires_full_reconciliation() -> TestResult {
    let root = tempdir()?;
    let vault = VaultFiles::open(root.path())?;
    fs::write(root.path().join("Original.md"), "old")?;
    let mut listing = vault.list()?;
    fs::hard_link(
        root.path().join("Original.md"),
        root.path().join("Alias.md"),
    )?;
    fs::write(root.path().join("Alias.md"), "new")?;

    let changes = BTreeSet::from([RelativePath::new("Alias.md")?]);
    assert_eq!(vault.update_listing(&mut listing, &changes)?, None);
    assert_eq!(listing.files, ["Original.md"]);
    assert_eq!(vault.list()?.files, ["Alias.md", "Original.md"]);
    Ok(())
}

#[test]
fn a_dirty_child_does_not_expose_a_parent_ignored_since_the_last_listing() -> TestResult {
    let root = tempdir()?;
    let vault = VaultFiles::open(root.path())?;
    fs::create_dir(root.path().join("Hidden"))?;
    let mut listing = vault.list()?;
    fs::write(root.path().join(".livenoteignore"), "Hidden\n")?;
    fs::write(root.path().join("Hidden/Note.md"), "hidden")?;

    update(
        &vault,
        &mut listing,
        &["Hidden/Note.md"],
        &["Hidden/Note.md"],
    )?;

    assert!(listing.files.is_empty());
    Ok(())
}

fn update(
    vault: &VaultFiles,
    listing: &mut VaultListing,
    paths: &[&str],
    roots: &[&str],
) -> TestResult {
    let paths = paths
        .iter()
        .map(|path| RelativePath::new(path))
        .collect::<Result<_, _>>()?;
    let actual = vault.update_listing(listing, &paths)?;
    assert_eq!(
        actual,
        Some(
            roots
                .iter()
                .map(|root| (*root).to_owned())
                .collect::<BTreeSet<_>>()
        )
    );
    Ok(())
}

#[test]
fn nested_changes_refresh_affected_subtrees_without_touching_neighbor_paths() -> TestResult {
    let root = tempdir()?;
    let vault = VaultFiles::open(root.path())?;
    fs::create_dir(root.path().join("Plans"))?;
    fs::write(root.path().join("Plans/Keep.md"), "keep")?;
    let mut listing = vault.list()?;

    fs::create_dir_all(root.path().join("Plan/Deep"))?;
    fs::write(root.path().join("Plan/Deep/Note.md"), "initial")?;
    update(
        &vault,
        &mut listing,
        &["Plan/Deep", "Plan/Deep/Note.md"],
        &["Plan"],
    )?;
    assert_eq!(listing.folders, ["", "Plan", "Plan/Deep", "Plans"]);
    assert_eq!(listing.files, ["Plan/Deep/Note.md", "Plans/Keep.md"]);

    fs::write(root.path().join("Plan/Deep/Note.md"), "edited")?;
    fs::write(root.path().join("Plans/NotReported.md"), "unrelated")?;
    update(
        &vault,
        &mut listing,
        &["Plan/Deep/Note.md"],
        &["Plan/Deep/Note.md"],
    )?;
    assert_eq!(vault.read("Plan/Deep/Note.md")?.bytes, b"edited");
    assert_eq!(listing.files, ["Plan/Deep/Note.md", "Plans/Keep.md"]);

    fs::rename(root.path().join("Plan"), root.path().join("Moved"))?;
    let changes = BTreeSet::from([
        RelativePath::new("Plan")?,
        RelativePath::new("Moved/Deep/Note.md")?,
    ]);
    assert_eq!(vault.update_listing(&mut listing, &changes)?, None);
    assert_eq!(listing.files, ["Plan/Deep/Note.md", "Plans/Keep.md"]);
    listing = vault.list()?;
    assert_eq!(listing.folders, ["", "Moved", "Moved/Deep", "Plans"]);
    assert_eq!(
        listing.files,
        [
            "Moved/Deep/Note.md",
            "Plans/Keep.md",
            "Plans/NotReported.md"
        ]
    );

    fs::remove_dir_all(root.path().join("Moved"))?;
    let changes = BTreeSet::from([RelativePath::new("Moved")?]);
    assert_eq!(vault.update_listing(&mut listing, &changes)?, None);
    listing = vault.list()?;
    assert_eq!(listing.folders, ["", "Plans"]);
    assert_eq!(listing.files, ["Plans/Keep.md", "Plans/NotReported.md"]);
    Ok(())
}

#[test]
fn updates_do_not_expose_ignored_subtrees() -> TestResult {
    let root = tempdir()?;
    let vault = VaultFiles::open(root.path())?;
    fs::write(root.path().join(".livenoteignore"), "Hidden\n")?;
    let mut listing = vault.list()?;

    fs::create_dir_all(root.path().join("Hidden/Deep"))?;
    fs::write(root.path().join("Hidden/Deep/Note.md"), "hidden")?;
    update(&vault, &mut listing, &["Hidden/Deep/Note.md"], &["Hidden"])?;
    assert_eq!(listing.folders, [""]);
    assert!(listing.files.is_empty());
    assert_eq!(listing.ignored_folders, ["Hidden"]);
    assert_eq!(listing.hidden_entries, [".livenote", "Hidden"]);
    Ok(())
}

#[test]
fn incremental_listing_requests_full_scan_for_missing_parent_without_replacing_snapshot()
-> TestResult {
    let root = tempdir()?;
    let vault = VaultFiles::open(root.path())?;
    fs::create_dir(root.path().join("Folder"))?;
    fs::write(root.path().join("Folder/Note.md"), "before")?;
    let mut listing = vault.list()?;
    fs::remove_dir_all(root.path().join("Folder"))?;

    let changes = BTreeSet::from([RelativePath::new("Folder/Note.md")?]);
    assert_eq!(vault.update_listing(&mut listing, &changes)?, None);
    assert_eq!(listing.files, ["Folder/Note.md"]);
    assert_eq!(listing.folders, ["", "Folder"]);
    Ok(())
}
