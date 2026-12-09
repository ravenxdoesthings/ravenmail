use crate::{config::Config, store::Summary};
use anyhow::{Context, Result, anyhow};
use async_imap::Session;
use futures::TryStreamExt;
use mail_parser::MessageParser;
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio_rustls::{TlsConnector, client::TlsStream, rustls};

pub type ImapSession = Session<TlsStream<TcpStream>>;

pub struct Mailbox {
    pub session: ImapSession,
    pub uid_validity: u32,
}

/// Connect over TLS and log in with the Gmail app password, then select INBOX.
pub async fn connect(cfg: &Config) -> Result<Mailbox> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls_cfg = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(tls_cfg));

    let tcp = TcpStream::connect((cfg.imap_host.as_str(), 993)).await.context("tcp connect")?;
    let name = rustls::pki_types::ServerName::try_from(cfg.imap_host.clone())?;
    let tls = connector.connect(name, tcp).await.context("tls handshake")?;

    let client = async_imap::Client::new(tls);
    let mut session = client
        .login(&cfg.imap_user, &cfg.imap_password)
        .await
        .map_err(|(e, _)| anyhow!("IMAP login failed: {e}"))?;
    let mbox = session.select("INBOX").await.context("select INBOX")?;
    Ok(Mailbox { session, uid_validity: mbox.uid_validity.unwrap_or(0) })
}

/// UIDs currently in the INBOX, ascending.
pub async fn all_uids(s: &mut ImapSession) -> Result<Vec<u32>> {
    let mut v: Vec<u32> = s.uid_search("ALL").await?.into_iter().collect();
    v.sort_unstable();
    Ok(v)
}

/// Fetch headers only (BODY.PEEK so nothing is marked read) for the given UIDs.
pub async fn fetch_summaries(s: &mut ImapSession, uids: &[u32]) -> Result<Vec<Summary>> {
    if uids.is_empty() {
        return Ok(vec![]);
    }
    let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let fetches: Vec<_> = s
        .uid_fetch(&set, "(UID FLAGS BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)])")
        .await?
        .try_collect()
        .await?;
    let mut out = vec![];
    for f in fetches {
        let Some(uid) = f.uid else { continue };
        let hdr = f.header().or_else(|| f.body()).unwrap_or_default();
        let msg = MessageParser::default().parse(hdr);
        let from = msg
            .as_ref()
            .and_then(|m| m.from())
            .and_then(|a| a.first())
            .map(|a| match (a.name(), a.address()) {
                (Some(n), Some(addr)) => format!("{n} <{addr}>"),
                (None, Some(addr)) => addr.to_string(),
                (Some(n), None) => n.to_string(),
                _ => String::new(),
            })
            .unwrap_or_default();
        out.push(Summary {
            uid,
            subject: msg.as_ref().and_then(|m| m.subject()).unwrap_or("(no subject)").to_string(),
            from,
            date: msg.as_ref().and_then(|m| m.date()).map(|d| d.to_timestamp()).unwrap_or(0),
            seen: f.flags().any(|fl| matches!(fl, async_imap::types::Flag::Seen)),
        });
    }
    Ok(out)
}

/// Fetch and parse one full message. Returns (text, html).
pub async fn fetch_body(s: &mut ImapSession, uid: u32) -> Result<(Option<String>, Option<String>)> {
    let fetches: Vec<_> = s.uid_fetch(uid.to_string(), "BODY.PEEK[]").await?.try_collect().await?;
    let raw = fetches.iter().find_map(|f| f.body()).context("message has no body")?;
    let msg = MessageParser::default().parse(raw).context("unparseable message")?;
    let text = msg.body_text(0).map(|c| c.to_string());
    let html = msg.body_html(0).map(|c| c.to_string());
    Ok((text, html))
}
