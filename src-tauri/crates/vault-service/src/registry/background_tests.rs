use tempfile::tempdir;
use tokio::time::advance;

use super::{Entry, GRACE, Registry};
use crate::Scope;

#[tokio::test(start_paused = true)]
async fn grace_boundary_evicts_only_entries_without_an_active_owner()
-> Result<(), Box<dyn std::error::Error>> {
    let owned_root = tempdir()?;
    let idle_root = tempdir()?;
    let owned = Entry::open(owned_root.path().canonicalize()?, false)?;
    let id = owned.id.clone();
    let registry = Registry::new(owned);
    let owner = registry.select(Scope::Vault(&id), &id)?;
    let idle = Registry::new(Entry::open(idle_root.path().canonicalize()?, false)?);

    advance(GRACE).await;
    registry.refresh_subscribed()?;
    idle.refresh_subscribed()?;

    assert_eq!(registry.list()?, [owner.descriptor()]);
    assert!(idle.list()?.is_empty());
    Ok(())
}
