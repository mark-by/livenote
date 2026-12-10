use std::{
    sync::{Arc, TryLockError},
    time::Duration,
};

use tokio::time::{Instant, MissedTickBehavior, interval_at};

use super::{Entry, Registry, blocking};
use crate::{ApiError, events};

const GRACE: Duration = Duration::from_secs(30);

pub fn watch(registry: &Arc<Registry>) -> tokio::task::AbortHandle {
    let registry = Arc::downgrade(registry);
    tokio::spawn(async move {
        let period = Duration::from_secs(1);
        let mut ticks = interval_at(Instant::now() + period, period);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            ticks.tick().await;
            let Some(registry) = registry.upgrade() else {
                break;
            };
            if blocking(move || registry.refresh_subscribed())
                .await
                .is_err()
            {
                break;
            }
        }
    })
    .abort_handle()
}

impl Registry {
    fn refresh_subscribed(&self) -> Result<(), ApiError> {
        let entries = self.subscribed_entries()?;
        for entry in entries {
            entry.refresh_watched();
        }
        Ok(())
    }

    fn subscribed_entries(&self) -> Result<Vec<Arc<Entry>>, ApiError> {
        let mut entries = self.entries.lock().map_err(ApiError::internal)?;
        entries.opened.retain(retain_entry);
        Ok(entries
            .opened
            .iter()
            .filter(|entry| entry.events.receiver_count() > 0)
            .cloned()
            .collect())
    }
}

fn retain_entry(entry: &Arc<Entry>) -> bool {
    entry.pinned
        || entry.events.receiver_count() > 0
        || Arc::strong_count(entry) > 1
        || entry
            .idle_since
            .lock()
            .is_ok_and(|idle| idle.elapsed() < GRACE)
}

impl Entry {
    fn refresh_watched(&self) {
        match self.state.try_lock() {
            Ok(mut state) => {
                if state.refresh_watched().is_err() {
                    self.publish_refresh_failure();
                }
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Poisoned(_)) => self.publish_refresh_failure(),
        }
    }

    fn publish_refresh_failure(&self) {
        events::publish(&self.events, events::event("vault.updated", "", 0));
    }
}

#[cfg(test)]
#[path = "background_tests.rs"]
mod tests;
