use crate::{config::Config, imap, store::{Store, Summary}};
use anyhow::Result;
use std::{sync::Arc, time::Duration};
use tokio::sync::broadcast;

const INITIAL_LIMIT: usize = 200;

/// Poll the INBOX forever. New messages (after the first sync) are sent on `tx`.
pub async fn run(cfg: Config, store: Arc<Store>, tx: broadcast::Sender<Summary>) {
    loop {
        if let Err(e) = poll_once(&cfg, &store, &tx).await {
            tracing::warn!("sync failed: {e:#}");
        }
        tokio::time::sleep(Duration::from_secs(cfg.poll_secs)).await;
    }
}

async fn poll_once(cfg: &Config, store: &Store, tx: &broadcast::Sender<Summary>) -> Result<()> {
    let mut mb = imap::connect(cfg).await?;

    // UIDVALIDITY changing means our cached UIDs are meaningless.
    let known_validity = store.get_meta("uid_validity")?;
    if known_validity.as_deref() != Some(&mb.uid_validity.to_string()) {
        store.reset()?;
        store.set_meta("uid_validity", &mb.uid_validity.to_string())?;
    }
    let first_sync = store.get_meta("last_uid")?.is_none();
    let last_uid: u32 = store.get_meta("last_uid")?.and_then(|v| v.parse().ok()).unwrap_or(0);

    let all = imap::all_uids(&mut mb.session).await?;
    let mut new: Vec<u32> = all.into_iter().filter(|u| *u > last_uid).collect();
    if first_sync && new.len() > INITIAL_LIMIT {
        new = new.split_off(new.len() - INITIAL_LIMIT);
    }

    let summaries = imap::fetch_summaries(&mut mb.session, &new).await?;
    let max = summaries.iter().map(|s| s.uid).max();
    for s in &summaries {
        store.insert(s)?;
    }
    if let Some(max) = max {
        store.set_meta("last_uid", &max.to_string())?;
    } else if first_sync {
        store.set_meta("last_uid", "0")?;
    }
    // Only notify for messages that arrive after the initial import and are unread.
    if !first_sync {
        for s in summaries.into_iter().filter(|s| !s.seen) {
            let _ = tx.send(s);
        }
    }
    let _ = mb.session.logout().await;
    Ok(())
}
