use anyhow::{Context, Result};
use std::{env, path::PathBuf};

#[derive(Clone)]
pub struct Config {
    pub imap_host: String,
    pub imap_user: String,
    pub imap_password: String,
    pub listen: String,
    pub db_path: PathBuf,
    pub web_dir: PathBuf,
    pub poll_secs: u64,
    pub ui_password: String,
    pub cookie_secure: bool,
    pub vapid_subject: String,
}

impl Config {
    /// Everything comes from environment variables so the app password
    /// never lives in the repo.
    pub fn from_env() -> Result<Self> {
        let var = |k: &str| env::var(k).with_context(|| format!("{k} is not set"));
        let or = |k: &str, d: &str| env::var(k).unwrap_or_else(|_| d.to_string());
        Ok(Self {
            imap_host: or("RAVENMAIL_IMAP_HOST", "imap.gmail.com"),
            imap_user: var("RAVENMAIL_IMAP_USER")?,
            imap_password: var("RAVENMAIL_IMAP_PASSWORD")?,
            listen: or("RAVENMAIL_LISTEN", "127.0.0.1:8080"),
            db_path: or("RAVENMAIL_DB", "ravenmail.db").into(),
            web_dir: or("RAVENMAIL_WEB_DIR", "../web/build").into(),
            poll_secs: or("RAVENMAIL_POLL_SECS", "60").parse().context("bad poll secs")?,
            ui_password: var("RAVENMAIL_UI_PASSWORD")?,
            // Set to 1 when served over HTTPS (e.g. behind `tailscale serve`).
            // Sent to the browser vendor's push service inside the VAPID token, so it
            // deliberately does not default to your mail address.
            vapid_subject: or("RAVENMAIL_VAPID_SUBJECT", "mailto:ravenmail@example.com"),
            cookie_secure: or("RAVENMAIL_COOKIE_SECURE", "0") == "1",
        })
    }
}
