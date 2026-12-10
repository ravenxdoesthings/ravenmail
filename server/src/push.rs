use crate::store::Store;
use anyhow::{Context, Result, anyhow};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p256::elliptic_curve::sec1::ToSec1Point;
use serde_json::json;
use std::sync::Arc;
use web_push::{
    ContentEncoding, IsahcWebPushClient, SubscriptionInfo, VapidSignatureBuilder, WebPushClient, WebPushError,
    WebPushMessageBuilder,
};

pub struct Pusher {
    client: IsahcWebPushClient,
    store: Arc<Store>,
    private_key: String,
    pub public_key: String,
    subject: String,
}

impl Pusher {
    /// Load the VAPID keypair from the DB, generating it on first run.
    pub fn new(store: Arc<Store>, subject: String) -> Result<Self> {
        let (private_key, public_key) = match (store.get_meta("vapid_private")?, store.get_meta("vapid_public")?) {
            (Some(a), Some(b)) => (a, b),
            _ => {
                let sk = loop {
                    let bytes: [u8; 32] = rand::random();
                    if let Ok(k) = p256::SecretKey::from_slice(&bytes) {
                        break k;
                    }
                };
                let private = B64.encode(sk.to_bytes());
                let public = B64.encode(sk.public_key().to_sec1_point(false).as_bytes());
                store.set_meta("vapid_private", &private)?;
                store.set_meta("vapid_public", &public)?;
                (private, public)
            }
        };
        Ok(Self { client: IsahcWebPushClient::new()?, store, private_key, public_key, subject })
    }

    /// Deliver a notification to every saved subscription, pruning dead ones.
    /// Returns how many deliveries succeeded and a description of each failure.
    pub async fn notify(&self, title: &str, body: &str, uid: Option<u32>) -> (usize, Vec<String>) {
        let mut sent = 0;
        let mut errors = vec![];
        let payload = json!({ "title": clip(title, 100), "body": clip(body, 200), "uid": uid }).to_string();
        let subs = match self.store.subscriptions() {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("loading subscriptions: {e:#}");
                return (0, vec![format!("loading subscriptions: {e:#}")]);
            }
        };
        for (endpoint, raw) in subs {
            match self.send_one(&raw, &payload).await {
                Ok(()) => sent += 1,
                Err(e) => {
                    let gone = matches!(
                        e.downcast_ref::<WebPushError>(),
                        Some(WebPushError::EndpointNotFound(_) | WebPushError::EndpointNotValid(_))
                    );
                    if gone {
                        tracing::info!("dropping expired push subscription");
                        let _ = self.store.remove_subscription(&endpoint);
                    } else {
                        tracing::warn!("push failed: {e:?}");
                    }
                    errors.push(format!("{e:?}"));
                }
            }
        }
        (sent, errors)
    }

    async fn send_one(&self, raw: &str, payload: &str) -> Result<()> {
        let sub: SubscriptionInfo = serde_json::from_str(raw).context("bad stored subscription")?;
        let mut sig = VapidSignatureBuilder::from_base64(&self.private_key, &sub)?;
        sig.add_claim("sub", self.subject.as_str());
        let mut msg = WebPushMessageBuilder::new(&sub);
        msg.set_payload(ContentEncoding::Aes128Gcm, payload.as_bytes());
        msg.set_vapid_signature(sig.build()?);
        msg.set_ttl(24 * 3600);
        self.client.send(msg.build()?).await.map_err(|e| anyhow!(e))
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { s.chars().take(max - 1).collect::<String>() + "…" }
}
