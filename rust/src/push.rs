//! Durable, background Web Push delivery for the phone-hosted web app.
//!
//! Only Apple Web Push endpoints are accepted. The worker uses the web-push
//! crate for VAPID and RFC 8291/8188 encryption, then sends the prepared
//! request through reqwest with redirects disabled.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::{rngs::OsRng, RngCore};
use reqwest::{blocking::Client, redirect::Policy, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};
use web_push::{
    request_builder, ContentEncoding, SubscriptionInfo, VapidSignatureBuilder,
    WebPushMessageBuilder,
};

const MAX_SUBSCRIPTIONS: usize = 8;
const MAX_EVENT_IDS: usize = 512;
const MAX_PENDING_EVENTS: usize = 32;
const MAX_EVENT_ID_BYTES: usize = 160;
const PUSH_TTL_SECONDS: u32 = 3600;
const KEY_FILE: &str = ".push-vapid.pem";
const STATE_FILE: &str = ".push-state.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Subscription {
    endpoint: String,
    p256dh: String,
    auth: String,
    #[serde(default)]
    expiration_time: Option<u64>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    subscriptions: Vec<Subscription>,
    #[serde(default)]
    seen_event_ids: VecDeque<String>,
    #[serde(default)]
    pending: VecDeque<String>,
}

struct Shared {
    root: PathBuf,
    state: Mutex<State>,
    ready: Condvar,
}

/// Persistent Web Push service. `load` starts one worker thread; all network
/// activity happens there, away from the tiny_http polling loop.
pub struct PushService {
    shared: Arc<Shared>,
    public_key: String,
}

impl PushService {
    /// Load or create the VAPID key and subscription store, then start delivery.
    pub fn load(root: impl AsRef<Path>) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let root = root.as_ref().to_path_buf();
        let private_key = load_or_create_key(&root.join(KEY_FILE))?;
        let signer = VapidSignatureBuilder::from_base64_no_sub(&private_key)?;
        let public_key = URL_SAFE_NO_PAD.encode(signer.get_public_key());

        let state_path = root.join(STATE_FILE);
        let mut state = if state_path.exists() {
            serde_json::from_slice::<State>(&fs::read(&state_path)?)?
        } else {
            State::default()
        };
        state
            .subscriptions
            .retain(|sub| valid_subscription(sub, now_ms()));
        state.subscriptions.truncate(MAX_SUBSCRIPTIONS);
        state.pending.truncate(MAX_PENDING_EVENTS);
        state.seen_event_ids.truncate(MAX_EVENT_IDS);
        persist(&state_path, &state)?;

        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(Policy::none())
            .build()?;

        let shared = Arc::new(Shared {
            root,
            state: Mutex::new(state),
            ready: Condvar::new(),
        });
        let worker_state = Arc::clone(&shared);
        thread::Builder::new()
            .name("web-push-worker".to_owned())
            .spawn(move || worker(worker_state, private_key, client))?;

        Ok(Self { shared, public_key })
    }

    /// The uncompressed P-256 VAPID application-server public key, base64url.
    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    /// Validate and persist a browser PushSubscription object.
    pub fn subscribe(&self, value: Value) -> Result<(), String> {
        let subscription = parse_subscription(value)?;
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| "push state unavailable")?;
        if !state
            .subscriptions
            .iter()
            .any(|s| s.endpoint == subscription.endpoint)
            && state.subscriptions.len() >= MAX_SUBSCRIPTIONS
        {
            return Err("subscription limit reached".to_owned());
        }
        let previous = state.clone();
        state
            .subscriptions
            .retain(|s| s.endpoint != subscription.endpoint);
        state.subscriptions.push(subscription);
        if persist(&self.shared.root.join(STATE_FILE), &state).is_err() {
            *state = previous;
            return Err("could not save subscription".to_owned());
        }
        Ok(())
    }

    /// Durably enqueue one notification for the next ready event.
    /// Repeated IDs are ignored, including after process restart.
    pub fn notify(&self, event_id: &str) -> Result<(), String> {
        if event_id.is_empty()
            || event_id.len() > MAX_EVENT_ID_BYTES
            || !event_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        {
            return Err("invalid push event id".to_owned());
        }
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| "push state unavailable")?;
        if state.seen_event_ids.iter().any(|id| id == event_id) {
            return Ok(());
        }
        if state.pending.len() >= MAX_PENDING_EVENTS {
            return Err("push queue is full".to_owned());
        }
        let previous = state.clone();
        state.seen_event_ids.push_back(event_id.to_owned());
        while state.seen_event_ids.len() > MAX_EVENT_IDS {
            state.seen_event_ids.pop_front();
        }
        state.pending.push_back(event_id.to_owned());
        if persist(&self.shared.root.join(STATE_FILE), &state).is_err() {
            *state = previous;
            return Err("could not queue push event".to_owned());
        }
        self.shared.ready.notify_one();
        Ok(())
    }
}

fn worker(shared: Arc<Shared>, private_key: String, client: Client) {
    loop {
        let (event_id, subscriptions) = {
            let mut state = match shared.state.lock() {
                Ok(state) => state,
                Err(_) => return,
            };
            while state.pending.is_empty() {
                state = match shared.ready.wait(state) {
                    Ok(state) => state,
                    Err(_) => return,
                };
            }
            let Some(event_id) = state.pending.front().cloned() else {
                continue;
            };
            (event_id, state.subscriptions.clone())
        };

        let mut expired = Vec::new();
        for subscription in &subscriptions {
            let mut delivered = false;
            for attempt in 0..2 {
                match send_notification(&client, &private_key, subscription) {
                    Ok(()) => {
                        delivered = true;
                        break;
                    }
                    Err(SendFailure::Gone) => {
                        expired.push(subscription.endpoint.clone());
                        break;
                    }
                    Err(_) if attempt == 0 => thread::sleep(Duration::from_secs(1)),
                    Err(_) => break,
                }
            }
            if !delivered
                && !expired
                    .iter()
                    .any(|endpoint| endpoint == &subscription.endpoint)
            {
                // Do not expose an endpoint, event ID, or response body in logs.
                eprintln!("Web Push delivery failed; will continue with the next event");
            }
        }

        if let Ok(mut state) = shared.state.lock() {
            let previous = state.clone();
            if let Some(front) = state.pending.front() {
                if front == &event_id {
                    state.pending.pop_front();
                }
            }
            if !expired.is_empty() {
                state
                    .subscriptions
                    .retain(|s| !expired.iter().any(|e| e == &s.endpoint));
            }
            if persist(&shared.root.join(STATE_FILE), &state).is_err() {
                *state = previous;
                eprintln!("Web Push state could not be saved");
                drop(state);
                thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

enum SendFailure {
    Gone,
    Retry,
}

fn send_notification(
    client: &Client,
    private_key: &str,
    subscription: &Subscription,
) -> Result<(), SendFailure> {
    let info = SubscriptionInfo::new(
        subscription.endpoint.clone(),
        subscription.p256dh.clone(),
        subscription.auth.clone(),
    );
    let payload = json!({
        "title": "Codex is ready",
        "body": "Your Codex session is ready.",
        "url": "/"
    });
    let body = serde_json::to_vec(&payload).map_err(|_| SendFailure::Retry)?;
    let mut signature =
        VapidSignatureBuilder::from_base64(private_key, &info).map_err(|_| SendFailure::Retry)?;
    signature.add_claim("sub", "mailto:push@wake.ppapxd784.xyz");
    let mut builder = WebPushMessageBuilder::new(&info);
    builder.set_ttl(PUSH_TTL_SECONDS);
    builder.set_payload(ContentEncoding::Aes128Gcm, &body);
    builder.set_vapid_signature(signature.build().map_err(|_| SendFailure::Retry)?);
    let request =
        request_builder::build_request::<Vec<u8>>(builder.build().map_err(|_| SendFailure::Retry)?);

    // Endpoint validation is repeated at the send boundary. The reqwest client
    // also rejects redirects, so a push server cannot redirect this request.
    let url = validate_endpoint(request.uri().to_string().as_str()).ok_or(SendFailure::Retry)?;
    let mut outgoing = client.post(url);
    for (name, value) in request.headers() {
        outgoing = outgoing.header(name.as_str(), value.as_bytes());
    }
    let response = outgoing
        .body(request.into_body())
        .send()
        .map_err(|_| SendFailure::Retry)?;
    if response.status() == StatusCode::GONE || response.status() == StatusCode::NOT_FOUND {
        return Err(SendFailure::Gone);
    }
    if response.status().is_success() {
        Ok(())
    } else {
        Err(SendFailure::Retry)
    }
}

fn parse_subscription(value: Value) -> Result<Subscription, String> {
    let value = value.get("subscription").cloned().unwrap_or(value);
    let endpoint = value
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or("missing endpoint")?;
    validate_endpoint(endpoint).ok_or("unsupported push endpoint")?;
    let keys = value.get("keys").ok_or("missing subscription keys")?;
    let p256dh = keys
        .get("p256dh")
        .and_then(Value::as_str)
        .ok_or("missing p256dh key")?;
    let auth = keys
        .get("auth")
        .and_then(Value::as_str)
        .ok_or("missing auth key")?;
    let p256_bytes = URL_SAFE_NO_PAD
        .decode(p256dh)
        .map_err(|_| "invalid p256dh key")?;
    let auth_bytes = URL_SAFE_NO_PAD
        .decode(auth)
        .map_err(|_| "invalid auth key")?;
    if p256_bytes.len() != 65 || p256_bytes.first() != Some(&4) || auth_bytes.len() != 16 {
        return Err("invalid subscription key lengths".to_owned());
    }
    let expiration_time = match value.get("expirationTime") {
        None | Some(Value::Null) => None,
        Some(Value::Number(number)) => Some(number.as_u64().ok_or("invalid expirationTime")?),
        _ => return Err("invalid expirationTime".to_owned()),
    };
    let subscription = Subscription {
        endpoint: endpoint.to_owned(),
        p256dh: p256dh.to_owned(),
        auth: auth.to_owned(),
        expiration_time,
    };
    if !valid_subscription(&subscription, now_ms()) {
        return Err("expired subscription".to_owned());
    }
    Ok(subscription)
}

fn validate_endpoint(endpoint: &str) -> Option<Url> {
    let url = Url::parse(endpoint).ok()?;
    if url.scheme() != "https"
        || url.host_str()? != "web.push.apple.com"
        || !matches!(url.port(), None | Some(443))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path().len() < 2
    {
        return None;
    }
    Some(url)
}

fn valid_subscription(subscription: &Subscription, now_ms: u64) -> bool {
    validate_endpoint(&subscription.endpoint).is_some()
        && subscription
            .expiration_time
            .is_none_or(|expiration| expiration > now_ms)
        && URL_SAFE_NO_PAD
            .decode(&subscription.p256dh)
            .is_ok_and(|key| key.len() == 65 && key.first() == Some(&4))
        && URL_SAFE_NO_PAD
            .decode(&subscription.auth)
            .is_ok_and(|key| key.len() == 16)
}

fn load_or_create_key(path: &Path) -> io::Result<String> {
    if path.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        return fs::read_to_string(path).map(|key| key.trim().to_owned());
    }
    let private_key = loop {
        let mut scalar = [0u8; 32];
        OsRng.fill_bytes(&mut scalar);
        let candidate = URL_SAFE_NO_PAD.encode(scalar);
        if VapidSignatureBuilder::from_base64_no_sub(&candidate).is_ok() {
            break candidate;
        }
    };
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    set_private_mode(path)?;
    file.write_all(private_key.as_bytes())?;
    file.sync_all()?;
    Ok(private_key)
}

fn persist(path: &Path, state: &State) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    set_private_mode(&temporary)?;
    serde_json::to_writer(&mut file, state)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, path)
}

#[cfg(unix)]
fn set_private_mode(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_mode(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_endpoint_allowlist_rejects_redirect_targets_and_lookalikes() {
        assert!(validate_endpoint("https://web.push.apple.com/device/token").is_some());
        assert!(validate_endpoint("https://web.push.apple.com.evil.example/device").is_none());
        assert!(validate_endpoint("http://web.push.apple.com/device").is_none());
        assert!(validate_endpoint("https://127.0.0.1/device").is_none());
        assert!(validate_endpoint("https://web.push.apple.com:444/device").is_none());
        assert!(
            validate_endpoint("https://web.push.apple.com/device?next=http://127.0.0.1").is_none()
        );
    }

    #[test]
    fn subscription_requires_browser_key_shapes_and_apple_endpoint() {
        let public = URL_SAFE_NO_PAD.encode([4u8; 65]);
        let auth = URL_SAFE_NO_PAD.encode([7u8; 16]);
        let sub = json!({
            "endpoint": "https://web.push.apple.com/device/token",
            "keys": {"p256dh": public, "auth": auth},
            "expirationTime": null
        });
        assert!(parse_subscription(sub).is_ok());

        let invalid = json!({
            "endpoint": "https://web.push.apple.com.evil.example/device/token",
            "keys": {"p256dh": URL_SAFE_NO_PAD.encode([4u8; 65]), "auth": URL_SAFE_NO_PAD.encode([7u8; 16])}
        });
        assert!(parse_subscription(invalid).is_err());
    }

    #[test]
    fn vapid_and_payload_are_built_as_encrypted_web_push_without_network() {
        let info = SubscriptionInfo::new(
            "https://web.push.apple.com/device/test-token",
            "BH1HTeKM7-NwaLGHEqxeu2IamQaVVLkcsFHPIHmsCnqxcBHPQBprF41bEMOr3O1hUQ2jU1opNEm1F_lZV_sxMP8",
            "sBXU5_tIYz-5w7G2B25BEw",
        );
        let private_key = "IQ9Ur0ykXoHS9gzfYX0aBjy9lvdrjx_PFUXmie9YRcY";
        let public_key = VapidSignatureBuilder::from_base64_no_sub(private_key)
            .unwrap()
            .get_public_key();
        assert_eq!(public_key.len(), 65);
        assert_eq!(public_key[0], 4);

        let plaintext = br#"{"title":"Codex is ready","body":"Ready.","url":"/"}"#;
        let mut signature = VapidSignatureBuilder::from_base64(private_key, &info).unwrap();
        signature.add_claim("sub", "mailto:push@wake.ppapxd784.xyz");
        let mut builder = WebPushMessageBuilder::new(&info);
        builder.set_ttl(PUSH_TTL_SECONDS);
        builder.set_payload(ContentEncoding::Aes128Gcm, plaintext);
        builder.set_vapid_signature(signature.build().unwrap());
        let request = request_builder::build_request::<Vec<u8>>(builder.build().unwrap());

        assert_eq!(
            request.headers()["Content-Encoding"].to_str().unwrap(),
            "aes128gcm"
        );
        assert_eq!(
            request.headers()["TTL"].to_str().unwrap(),
            PUSH_TTL_SECONDS.to_string()
        );
        assert_ne!(request.body().as_slice(), plaintext);
        assert!(!request.body().is_empty());
    }
}
