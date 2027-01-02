//! Self-hosted JCode server: one-time pair exchange, Keystore-backed pairing
//! storage and the harness API over `wss://<host>/api`.
//!
//! The server speaks the same frames as `jcode api --stdio`. Each WebSocket
//! text message carries exactly one JSON frame in both directions, without a
//! trailing newline. The first client frame is always `hello`.
use jcode_sdk::{Error as SdkError, ErrorKind, Transport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};
use url::Url;

const INVALID_URL: &str = "Enter an HTTPS server address, for example https://jcode.example";
const PAIR_TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// A rejection ends the connection for good, so ask again before it counts.
const REJECTION_RETRIES: usize = 2;
const REJECTION_RETRY_DELAY: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 1000 });
const MAX_TEXT: usize = 200;

/// Ping cadence and dead link thresholds for the WebSocket transport.
#[derive(Clone, Copy)]
struct Liveness {
    /// Send a ping after this long without a ping.
    every: Duration,
    /// A ping must be followed by a pong or any frame within this time.
    timeout: Duration,
    /// Ping before a request when no frame arrived for this long.
    idle: Duration,
    /// Give up on a socket write that does not complete.
    write: Duration,
}

impl Default for Liveness {
    fn default() -> Self {
        Self {
            every: Duration::from_secs(20),
            timeout: Duration::from_secs(10),
            idle: Duration::from_secs(10),
            write: Duration::from_secs(10),
        }
    }
}

/// Live transports, so a foreground or resumed app can probe each socket.
static LINKS: OnceLock<Mutex<Vec<(u64, Arc<tokio::sync::Notify>)>>> = OnceLock::new();
static NEXT_LINK: AtomicU64 = AtomicU64::new(1);

fn links() -> &'static Mutex<Vec<(u64, Arc<tokio::sync::Notify>)>> {
    LINKS.get_or_init(Default::default)
}

fn register_link(probe: Arc<tokio::sync::Notify>) -> u64 {
    let id = NEXT_LINK.fetch_add(1, Ordering::Relaxed);
    links().lock().unwrap_or_else(|e| e.into_inner()).push((id, probe));
    id
}

fn forget_link(id: u64) {
    links().lock().unwrap_or_else(|e| e.into_inner()).retain(|(link, _)| *link != id);
}

/// Prove every live self-hosted link with a WebSocket ping. The gateway
/// answers a ping with a pong. A link that hears nothing back within its
/// timeout closes, so the SDK reconnects instead of trusting a dead socket.
pub fn probe_links() {
    let probes: Vec<Arc<tokio::sync::Notify>> = links()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(_, probe)| probe.clone())
        .collect();
    for probe in probes {
        probe.notify_one();
    }
}

/// A paired self-hosted server. The token is a device credential: it is never
/// printed, logged or placed in a URL.
#[derive(Clone, Serialize, Deserialize)]
pub struct Server {
    /// Normalized HTTPS origin with a trailing slash.
    origin: String,
    /// Device token from `POST /pair`.
    token: String,
    /// Absolute default folder reported by `/health` or `/pair`.
    working_dir: String,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("origin", &self.origin)
            .field("working_dir", &self.working_dir)
            .field("token", &"[redacted]")
            .finish()
    }
}

impl Server {
    /// Base HTTPS address, for example `https://jcode.example/`.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Host name and port shown in the interface, without a path.
    pub fn host(&self) -> String {
        host_of(&self.origin)
    }

    /// Folder the server offers for a new session. It is empty only when the
    /// server did not report one.
    pub fn working_dir(&self) -> &str {
        &self.working_dir
    }

    /// Default folder for a new session. An explicit choice wins; a resumed,
    /// forked or home-requested session keeps its own directory.
    pub fn new_session_dir(&self, explicit: Option<String>, keep_session_dir: bool) -> Option<String> {
        if keep_session_dir {
            return None;
        }
        explicit
            .filter(|dir| dir.starts_with('/'))
            .or_else(|| Some(self.working_dir.clone()))
            .filter(|dir| dir.starts_with('/'))
    }
}

/// Which backend the app is using. A self-hosted server needs no Jcode Cloud
/// account and must not send any request to Jcode servers.
#[derive(Clone, Debug)]
pub enum Mode {
    Cloud(crate::Account),
    SelfHosted(Server),
}

impl Mode {
    /// Decide the backend from what is stored on the device. A stored
    /// self-hosted pairing wins over a leftover cloud account so that no
    /// request goes to Jcode servers while the phone shows the self-hosted
    /// server.
    pub fn resolve(account: Option<crate::Account>, server: Option<Server>) -> Option<Self> {
        if let Some(server) = server {
            return Some(Self::SelfHosted(server));
        }
        account.map(Self::Cloud)
    }

    pub const fn is_self_hosted(&self) -> bool {
        matches!(self, Self::SelfHosted(_))
    }

    /// Cloud features need Jcode servers: the account, billing, cloud
    /// machines, mobile sync, push notifications and provider logins.
    pub const fn shows_cloud_features(&self) -> bool {
        matches!(self, Self::Cloud(_))
    }

    /// Voice transcription streams through a Jcode Cloud relay derived from
    /// the cloud account address, so a self-hosted server cannot use it.
    pub const fn voice_available(&self) -> bool {
        matches!(self, Self::Cloud(_))
    }

    pub fn server(&self) -> Option<&Server> {
        match self {
            Self::SelfHosted(server) => Some(server),
            Self::Cloud(_) => None,
        }
    }

    pub fn account(&self) -> Option<&crate::Account> {
        match self {
            Self::Cloud(account) => Some(account),
            Self::SelfHosted(_) => None,
        }
    }
}

/// Connection settings for a paired server. The factory dials a fresh
/// WebSocket for every connection attempt.
pub fn config(server: &Server) -> crate::Config {
    let mut config = crate::Config::custom(factory(server.clone()));
    // A lost node stays down for minutes. Keep retrying while the app is in
    // the foreground, with 1, 2, 4, 8 and then 10 second waits. Only a
    // rejected pairing stops the loop.
    config.max_reconnect_attempts = None;
    config.max_backoff = Duration::from_secs(10);
    config
}

/// A transport factory for [`crate::Connection`].
pub fn factory(server: Server) -> crate::TransportFactory {
    Arc::new(move || connect(&server))
}

fn brief(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect();
    clean.trim().to_string()
}

fn host_of(origin: &str) -> String {
    Url::parse(origin)
        .ok()
        .and_then(|url| {
            let host = url.host_str()?.to_string();
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        })
        .unwrap_or_else(|| origin.to_string())
}

fn normalize_origin(raw: &str, allow_plaintext: bool) -> Result<String, String> {
    let raw = raw.trim();
    let mut url = Url::parse(raw).map_err(|_| INVALID_URL.to_string())?;
    let secure = url.scheme() == "https" || (allow_plaintext && url.scheme() == "http");
    if !secure
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
    {
        return Err(INVALID_URL.to_string());
    }
    if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|_| INVALID_URL.to_string())?
            .push("");
    }
    Ok(url.to_string())
}

fn reach_error(error: ureq::Error, host: &str) -> String {
    match error {
        ureq::Error::HostNotFound => {
            format!("Could not find {host}. Check the server address and the phone's network.")
        }
        ureq::Error::Timeout(_) => {
            format!("{host} did not answer in time. Check the network and try again.")
        }
        ureq::Error::Io(io) => format!("Cannot reach {host}: {}", brief(&io.to_string())),
        ureq::Error::StatusCode(status) => format!("{host} answered HTTP {status}."),
        other => format!("Cannot reach {host}: {}", brief(&other.to_string())),
    }
}

fn server_reason(data: &Value) -> Option<String> {
    ["error", "message", "detail"]
        .into_iter()
        .find_map(|key| data[key].as_str())
        .map(brief)
        .filter(|text| !text.is_empty())
}

/// Exchange a one-time pairing code for a device token. Reads `/health`
/// first so a wrong address fails before the code is spent.
pub fn pair(origin: &str, code: &str) -> Result<Server, String> {
    pair_with(origin, code, cfg!(test))
}

fn pair_with(origin: &str, code: &str, allow_plaintext: bool) -> Result<Server, String> {
    let origin = normalize_origin(origin, allow_plaintext)?;
    let host = host_of(&origin);
    let code = code.trim();
    if code.is_empty() {
        return Err("Enter the one-time pairing code from the server.".into());
    }
    let base = Url::parse(&origin).map_err(|_| INVALID_URL.to_string())?;
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(PAIR_TIMEOUT))
            .build(),
    );
    let health_url = base.join("health").map_err(|_| INVALID_URL.to_string())?;
    let mut response = agent.get(health_url.as_str()).call().map_err(|e| reach_error(e, &host))?;
    let status = response.status().as_u16();
    if status == 404 {
        return Err(format!("{host} has no /health endpoint. Check the server address."));
    }
    if status != 200 {
        return Err(format!("{host} answered /health with HTTP {status}."));
    }
    let health: Value = response
        .body_mut()
        .read_json()
        .map_err(|_| format!("{host} did not return JCode health JSON."))?;
    if health["status"] != "ok" {
        return Err(format!("{host} does not report a healthy JCode gateway."));
    }
    if health["gateway"] == Value::Bool(false) {
        return Err(format!("{host} reports that its JCode gateway is disabled."));
    }
    // The gateway reports harness_api when it serves the mobile interface on
    // /api. An older server answers 404 there, so fail before the code is used.
    if health["harness_api"] != Value::Bool(true) {
        return Err(format!(
            "{host} has no /api endpoint for the mobile interface. Update the JCode server."
        ));
    }
    let reported_dir = health["working_dir"].as_str().unwrap_or_default().to_string();

    let pair_url = base.join("pair").map_err(|_| INVALID_URL.to_string())?;
    let mut response = agent
        .post(pair_url.as_str())
        .send_json(json!({
            "device_id": uuid::Uuid::new_v4().to_string(),
            "device_name": "JCode Android",
            "code": code,
        }))
        .map_err(|e| reach_error(e, &host))?;
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_string().unwrap_or_default();
    let data: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if status != 200 {
        let reason = server_reason(&data).unwrap_or_else(|| format!("HTTP {status}"));
        return Err(format!("{host} refused the pairing: {reason}"));
    }
    let token = data["token"]
        .as_str()
        .filter(|token| !token.is_empty() && token.len() <= 1024)
        .ok_or_else(|| format!("{host} did not return a device token."))?
        .to_owned();
    let working_dir = data["working_dir"]
        .as_str()
        .filter(|dir| dir.starts_with('/'))
        .map(str::to_owned)
        .or_else(|| Some(reported_dir).filter(|dir| dir.starts_with('/')))
        .unwrap_or_default();
    Ok(Server {
        origin,
        token,
        working_dir,
    })
}

// MARK: Folder check

/// Answer to `GET /dirs`: the subfolders of one absolute server folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// The absolute folder the server answered for.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub exists: bool,
    #[serde(default)]
    pub is_dir: bool,
    /// The parent folder, or `None` at the filesystem root.
    #[serde(default)]
    pub parent: Option<String>,
    /// Names of subfolders only, sorted, without hidden folders.
    #[serde(default)]
    pub entries: Vec<String>,
    #[serde(default)]
    pub truncated: bool,
    /// Why the server could not read an existing folder.
    #[serde(default)]
    pub error: Option<String>,
}

impl Listing {
    /// A folder that can start a session: it exists, is a folder and the
    /// server can read it.
    pub fn usable(&self) -> bool {
        self.exists && self.is_dir && self.error.is_none()
    }

    /// A sentence for the banner when the folder cannot start a session.
    pub fn problem(&self, requested: &str) -> Option<String> {
        if !self.exists {
            return Some(format!("The server has no folder {requested}."));
        }
        if !self.is_dir {
            return Some(format!("{requested} is not a folder on the server."));
        }
        self.error
            .as_deref()
            .filter(|error| !error.trim().is_empty())
            .map(|error| format!("The server cannot read {requested}: {error}"))
    }
}

/// Outcome of a folder check before a session starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderCheck {
    /// The server described the folder.
    Checked(Listing),
    /// 404: an older gateway without `/dirs`. Continue with `CreateSession`.
    Unavailable,
    /// 401: the pairing is missing, unknown or revoked.
    Revoked(String),
    /// The check did not complete. Continue with `CreateSession`.
    Failed(String),
}

/// Ask the server about `path` before a session starts. An empty `path` asks
/// for the server default folder.
pub fn check_folder(server: &Server, path: &str) -> FolderCheck {
    check_folder_with(server, path, cfg!(test))
}

fn check_folder_with(server: &Server, path: &str, allow_plaintext: bool) -> FolderCheck {
    let origin = match normalize_origin(&server.origin, allow_plaintext) {
        Ok(origin) => origin,
        Err(error) => return FolderCheck::Failed(error),
    };
    let host = host_of(&origin);
    let mut url = match Url::parse(&origin).and_then(|base| base.join("dirs")) {
        Ok(url) => url,
        Err(_) => return FolderCheck::Failed(INVALID_URL.to_string()),
    };
    if !path.is_empty() {
        url.query_pairs_mut().append_pair("path", path);
    }
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(PAIR_TIMEOUT))
            .build(),
    );
    let bearer = format!("Bearer {}", server.token);
    let mut response = match agent.get(url.as_str()).header("Authorization", bearer.as_str()).call() {
        Ok(response) => response,
        Err(error) => return FolderCheck::Failed(reach_error(error, &host)),
    };
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_string().unwrap_or_default();
    if status == 200 {
        return match serde_json::from_str::<Listing>(&body) {
            Ok(listing) => FolderCheck::Checked(listing),
            Err(_) => FolderCheck::Failed(format!("{host} returned an invalid folder listing.")),
        };
    }
    let data: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    match status {
        401 | 403 => FolderCheck::Revoked(format!(
            "{host} rejected this device's pairing. Pair again with a new one-time code."
        )),
        404 => FolderCheck::Unavailable,
        400 => FolderCheck::Failed(
            server_reason(&data).unwrap_or_else(|| "Use an absolute folder path.".to_string()),
        ),
        _ => FolderCheck::Failed(format!("{host} answered /dirs with HTTP {status}.")),
    }
}

// MARK: Health and Git

/// Facts `GET /health` reports that the app shows. An older gateway reports
/// none of them, so each field stays optional.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// Server version, for example `v1.12.2-dev`.
    pub version: String,
    /// True when the gateway serves `GET /git`.
    pub git: bool,
    /// Default folder the server reported.
    pub working_dir: String,
}

/// `v1.12.2-dev (cd23d580...)` reads `v1.12.2-dev`. Nothing else is shown.
fn short_version(reported: &str) -> String {
    let word = reported.split_whitespace().next().unwrap_or("");
    let plain = !word.is_empty()
        && word.len() <= 32
        && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
    if plain { word.to_string() } else { String::new() }
}

/// Read `GET /health` on every connect: the bar shows the server version, and
/// the `git` flag says whether `GET /git` exists.
pub fn health(server: &Server) -> Result<Health, String> {
    health_with(server, cfg!(test))
}

fn health_with(server: &Server, allow_plaintext: bool) -> Result<Health, String> {
    let origin = normalize_origin(&server.origin, allow_plaintext)?;
    let host = host_of(&origin);
    let url = Url::parse(&origin)
        .and_then(|base| base.join("health"))
        .map_err(|_| INVALID_URL.to_string())?;
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(PAIR_TIMEOUT))
            .build(),
    );
    let mut response = agent.get(url.as_str()).call().map_err(|e| reach_error(e, &host))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!("{host} answered /health with HTTP {status}."));
    }
    let data: Value = response
        .body_mut()
        .read_json()
        .map_err(|_| format!("{host} did not return JCode health JSON."))?;
    Ok(Health {
        version: short_version(data["version"].as_str().unwrap_or_default()),
        git: data["git"] == Value::Bool(true),
        working_dir: data["working_dir"]
            .as_str()
            .filter(|dir| dir.starts_with('/'))
            .unwrap_or_default()
            .to_string(),
    })
}

/// Answer to `GET /git?path=<absolute folder>`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitListing {
    #[serde(default)]
    pub repository: bool,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub branch: String,
    /// Porcelain v1 lines.
    #[serde(default)]
    pub status: String,
    /// Numstat output.
    #[serde(default)]
    pub diff_stat: String,
    #[serde(default)]
    pub recent_commits: String,
    #[serde(default)]
    pub ahead: u32,
    #[serde(default)]
    pub behind: u32,
    #[serde(default)]
    pub truncated: bool,
}

/// Outcome of the read-only Git check for one server folder. An older gateway
/// without `/git` is known from the `/health` flag, never from this answer: a
/// missing folder also answers 404.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitCheck {
    /// The server described the folder's Git state.
    Checked(GitListing),
    /// 401 or 403: the pairing is missing, unknown or revoked.
    Revoked(String),
    /// The check did not complete. A 404 names a folder the server lacks.
    Failed(String),
}

/// Ask the server for the Git state of `path`.
pub fn check_git(server: &Server, path: &str) -> GitCheck {
    check_git_with(server, path, cfg!(test))
}

fn check_git_with(server: &Server, path: &str, allow_plaintext: bool) -> GitCheck {
    let origin = match normalize_origin(&server.origin, allow_plaintext) {
        Ok(origin) => origin,
        Err(error) => return GitCheck::Failed(error),
    };
    let host = host_of(&origin);
    let mut url = match Url::parse(&origin).and_then(|base| base.join("git")) {
        Ok(url) => url,
        Err(_) => return GitCheck::Failed(INVALID_URL.to_string()),
    };
    url.query_pairs_mut().append_pair("path", path);
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(PAIR_TIMEOUT))
            .build(),
    );
    let bearer = format!("Bearer {}", server.token);
    let mut response = match agent.get(url.as_str()).header("Authorization", bearer.as_str()).call() {
        Ok(response) => response,
        Err(error) => return GitCheck::Failed(reach_error(error, &host)),
    };
    let status = response.status().as_u16();
    let body = response.body_mut().read_to_string().unwrap_or_default();
    if status == 200 {
        return match serde_json::from_str::<GitListing>(&body) {
            Ok(listing) => GitCheck::Checked(listing),
            Err(_) => GitCheck::Failed(format!("{host} returned an invalid Git listing.")),
        };
    }
    let data: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    match status {
        401 | 403 => GitCheck::Revoked(format!(
            "{host} rejected this device's pairing. Pair again with a new one-time code."
        )),
        404 => GitCheck::Failed(
            data["error"]
                .as_str()
                .map(str::trim)
                .filter(|error| !error.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{host} has no folder {path}.")),
        ),
        _ => GitCheck::Failed(format!("{host} answered /git with HTTP {status}.")),
    }
}

// MARK: Pairing storage

/// Android's application installs a Keystore-backed store before loading a
/// pairing. Implementations must encrypt at rest and must never log the bytes.
#[cfg(target_os = "android")]
pub trait AndroidSelfHostedStorage: Send + Sync + 'static {
    fn read(&self) -> io::Result<Option<Vec<u8>>>;
    fn write(&self, bytes: &[u8]) -> io::Result<()>;
    fn clear(&self) -> io::Result<()>;
}

#[cfg(target_os = "android")]
static ANDROID_STORAGE: OnceLock<Arc<dyn AndroidSelfHostedStorage>> = OnceLock::new();

/// Install once during Android bootstrap, before loading a pairing.
#[cfg(target_os = "android")]
pub fn install_android_self_hosted_storage(store: Arc<dyn AndroidSelfHostedStorage>) -> bool {
    ANDROID_STORAGE.set(store).is_ok()
}

#[cfg(target_os = "android")]
fn android_storage() -> io::Result<&'static dyn AndroidSelfHostedStorage> {
    ANDROID_STORAGE.get().map(Arc::as_ref).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotConnected,
            "Android secure pairing storage is not initialized",
        )
    })
}

#[cfg(not(target_os = "android"))]
fn pairing_path() -> std::path::PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("jcode-mobile")
        .join("self-hosted.json")
}

fn decode(bytes: &[u8]) -> Option<Server> {
    serde_json::from_slice(bytes).ok()
}

/// Load the stored pairing. `None` when absent or unreadable.
pub fn load() -> Option<Server> {
    #[cfg(target_os = "android")]
    {
        let bytes = android_storage().ok()?.read().ok()??;
        decode(&bytes)
    }
    #[cfg(not(target_os = "android"))]
    {
        decode(&std::fs::read(pairing_path()).ok()?)
    }
}

/// Persist the pairing. On Android the bytes are encrypted with an Android
/// Keystore key. Never prints the token.
pub fn save(server: &Server) -> Result<(), String> {
    let bytes = serde_json::to_vec(server).map_err(|_| "Could not encode the pairing.".to_string())?;
    #[cfg(target_os = "android")]
    {
        android_storage()
            .and_then(|store| store.write(&bytes))
            .map_err(|_| "Could not store the pairing securely.".to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        let path = pairing_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| "Could not create the data folder.".to_string())?;
        }
        std::fs::write(&path, &bytes).map_err(|_| "Could not store the pairing.".to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

/// Forget the stored pairing.
pub fn clear() -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        android_storage()
            .and_then(|store| store.clear())
            .map_err(|_| "Could not remove the stored pairing.".to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        match std::fs::remove_file(pairing_path()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("Could not remove the stored pairing.".to_string()),
        }
    }
}

// MARK: Harness API WebSocket transport

fn api_url(server: &Server, allow_plaintext: bool) -> Result<Url, String> {
    let mut url = Url::parse(&server.origin).map_err(|_| INVALID_URL.to_string())?;
    let scheme = if url.scheme() == "https" {
        "wss"
    } else if allow_plaintext && url.scheme() == "http" {
        "ws"
    } else {
        return Err(INVALID_URL.to_string());
    };
    url.set_scheme(scheme).map_err(|_| INVALID_URL.to_string())?;
    let path = format!("{}api", url.path());
    url.set_path(&path);
    Ok(url)
}

fn classify_connect_error(error: tokio_tungstenite::tungstenite::Error, host: &str) -> SdkError {
    use tokio_tungstenite::tungstenite::Error as WsError;
    match error {
        WsError::Http(response) => {
            let status = response.status().as_u16();
            match status {
                401 | 403 => SdkError::new(
                    ErrorKind::CloudAuth,
                    format!("{host} rejected this device's pairing. It was revoked or it expired. Pair again with a new one-time code."),
                ),
                404 => SdkError::new(
                    ErrorKind::StartupFailed,
                    format!("{host} has no /api endpoint. Check the server address and the JCode server version."),
                ),
                _ => SdkError::new(
                    ErrorKind::ConnectFailed,
                    format!("{host} answered the WebSocket upgrade with HTTP {status}."),
                ),
            }
        }
        WsError::Io(io) => SdkError::new(
            ErrorKind::ConnectFailed,
            match io.kind() {
                io::ErrorKind::ConnectionRefused => format!("Cannot reach {host}: the connection was refused."),
                io::ErrorKind::TimedOut => format!("{host} did not answer in time."),
                _ => format!("Cannot reach {host}: {}", brief(&io.to_string())),
            },
        ),
        other => SdkError::new(
            ErrorKind::ConnectFailed,
            format!("Could not connect to {host}: {}", brief(&other.to_string())),
        ),
    }
}

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

async fn dial(url: Url, token: &str, host: &str) -> jcode_sdk::Result<Ws> {
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| SdkError::new(ErrorKind::InvalidOption, INVALID_URL))?;
    let mut header = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
        SdkError::new(
            ErrorKind::CloudAuth,
            "The stored pairing token is not valid. Pair again with a new one-time code.",
        )
    })?;
    header.set_sensitive(true);
    request.headers_mut().insert("Authorization", header);
    // Certificate validation stays strict: bundled roots only, no bypass.
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config =
        rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|_| SdkError::new(ErrorKind::Transport, "TLS configuration failed."))?
            .with_root_certificates(roots)
            .with_no_client_auth();
    tokio_tungstenite::connect_async_tls_with_config(
        request,
        None,
        true,
        Some(Connector::Rustls(Arc::new(config))),
    )
    .await
    .map(|(ws, _)| ws)
    .map_err(|error| classify_connect_error(error, host))
}

/// Dial, and repeat a rejected attempt. A server that rewrites its device list
/// at that moment can reject a valid pairing once.
async fn dial_confirmed(url: Url, token: &str, host: &str) -> jcode_sdk::Result<Ws> {
    for _ in 0..REJECTION_RETRIES {
        match dial(url.clone(), token, host).await {
            Err(error) if error.kind == ErrorKind::CloudAuth => {
                tokio::time::sleep(REJECTION_RETRY_DELAY).await;
            }
            result => return result,
        }
    }
    dial(url, token, host).await
}

struct WsTransport {
    frames: tokio::sync::mpsc::UnboundedSender<String>,
    incoming: std::sync::mpsc::Receiver<Vec<u8>>,
    stop: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Transport for WsTransport {
    fn shutdown_handle(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        self.stop.clone()
    }

    fn split(self: Box<Self>) -> jcode_sdk::Result<(Box<dyn io::BufRead + Send>, Box<dyn Write + Send>)> {
        Ok((
            Box::new(io::BufReader::new(Frames { incoming: self.incoming, pending: Vec::new() })),
            Box::new(FrameWriter { frames: self.frames, scratch: Vec::new() }),
        ))
    }
}

/// Yields each WebSocket text message as one NDJSON line for the SDK reader.
struct Frames {
    incoming: std::sync::mpsc::Receiver<Vec<u8>>,
    pending: Vec<u8>,
    // Not part of the public type; keeps the struct constructible in one place.
}

impl Read for Frames {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pending.is_empty() {
            match self.incoming.recv() {
                Ok(mut frame) => {
                    frame.push(b'\n');
                    self.pending = frame;
                }
                // The socket closed. The SDK reconnects on EOF.
                Err(_) => return Ok(0),
            }
        }
        let count = self.pending.len().min(out.len());
        out[..count].copy_from_slice(&self.pending[..count]);
        self.pending.drain(..count);
        Ok(count)
    }
}

/// Turns each NDJSON line from the SDK writer into one WebSocket text frame.
struct FrameWriter {
    frames: tokio::sync::mpsc::UnboundedSender<String>,
    scratch: Vec<u8>,
}

impl Write for FrameWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.scratch.extend_from_slice(data);
        while let Some(end) = self.scratch.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.scratch.drain(..=end).collect();
            let frame = &line[..line.len() - 1];
            if frame.is_empty() {
                continue;
            }
            let text = std::str::from_utf8(frame)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "API frame is not UTF-8"))?
                .to_owned();
            self.frames.send(text).map_err(|_| {
                io::Error::new(io::ErrorKind::NotConnected, "The server connection is closed.")
            })?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Send one frame within the write deadline. A socket that cannot take the
/// frame is treated as dead, even when the kernel buffer took earlier bytes.
async fn write_frame<S>(sink: &mut S, message: Message, timeout: Duration) -> bool
where
    S: futures::Sink<Message> + Unpin,
{
    use futures::SinkExt;
    matches!(tokio::time::timeout(timeout, sink.send(message)).await, Ok(Ok(())))
}

/// Open a fresh `/api` connection for the server. Returns after the
/// WebSocket upgrade succeeded; the harness handshake happens on the socket.
pub fn connect(server: &Server) -> jcode_sdk::Result<Box<dyn Transport>> {
    connect_inner(server, cfg!(test), Liveness::default())
}

fn connect_inner(
    server: &Server,
    allow_plaintext: bool,
    live: Liveness,
) -> jcode_sdk::Result<Box<dyn Transport>> {
    let url = api_url(server, allow_plaintext)
        .map_err(|_| SdkError::new(ErrorKind::InvalidOption, INVALID_URL))?;
    let host = host_of(&server.origin);
    let token = server.token.clone();
    let (frame_tx, mut frame_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (incoming_tx, incoming_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<jcode_sdk::Result<()>>();
    let thread_host = host.clone();
    let spawned = std::thread::Builder::new()
        .name("jcode-self-hosted".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(_) => {
                    let _ = ready_tx.send(Err(SdkError::new(
                        ErrorKind::Transport,
                        "Could not start the network worker.",
                    )));
                    return;
                }
            };
            runtime.block_on(async move {
                let ws = match tokio::time::timeout(CONNECT_TIMEOUT, dial_confirmed(url, &token, &thread_host))
                    .await
                {
                    Ok(Ok(ws)) => ws,
                    Ok(Err(error)) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                    Err(_) => {
                        let _ = ready_tx.send(Err(SdkError::new(
                            ErrorKind::Timeout,
                            format!(
                                "{} did not answer the WebSocket upgrade within {} seconds.",
                                thread_host,
                                CONNECT_TIMEOUT.as_secs()
                            ),
                        )));
                        return;
                    }
                };
                // A dead socket accepts writes into the kernel buffer without
                // an error. Only a ping that goes unanswered proves it is dead.
                // Register before ready, so a wake probe cannot miss the link.
                let probe = Arc::new(tokio::sync::Notify::new());
                let link = register_link(probe.clone());
                if ready_tx.send(Ok(())).is_err() {
                    forget_link(link);
                    return;
                }
                use futures::StreamExt;
                let (mut sink, mut stream) = ws.split();
                let mut last_rx = tokio::time::Instant::now();
                let mut deadline: Option<tokio::time::Instant> = None;
                let mut next_ping = tokio::time::Instant::now() + live.every;
                loop {
                    let due = deadline;
                    tokio::select! {
                        _ = stop_rx.changed() => {
                            write_frame(&mut sink, Message::Close(None), live.write).await;
                            break;
                        }
                        _ = probe.notified() => {
                            if deadline.is_none() {
                                if !write_frame(&mut sink, Message::Ping(Vec::new()), live.write).await {
                                    break;
                                }
                                deadline = Some(tokio::time::Instant::now() + live.timeout);
                            }
                        }
                        _ = tokio::time::sleep_until(next_ping) => {
                            next_ping = tokio::time::Instant::now() + live.every;
                            if deadline.is_none() {
                                if !write_frame(&mut sink, Message::Ping(Vec::new()), live.write).await {
                                    break;
                                }
                                deadline = Some(tokio::time::Instant::now() + live.timeout);
                            }
                        }
                        _ = async {
                            match due {
                                Some(at) => tokio::time::sleep_until(at).await,
                                None => std::future::pending::<()>().await,
                            }
                        } => break,
                        frame = frame_rx.recv() => {
                            let Some(text) = frame else { break };
                            // Probe a quiet link before the request, so a dead
                            // socket is discovered without a heartbeat wait.
                            if deadline.is_none() && last_rx.elapsed() >= live.idle {
                                if !write_frame(&mut sink, Message::Ping(Vec::new()), live.write).await {
                                    break;
                                }
                                deadline = Some(tokio::time::Instant::now() + live.timeout);
                            }
                            if !write_frame(&mut sink, Message::Text(text), live.write).await {
                                break;
                            }
                        }
                        incoming = stream.next() => match incoming {
                            Some(Ok(Message::Text(text))) => {
                                last_rx = tokio::time::Instant::now();
                                deadline = None;
                                if incoming_tx.send(text.into_bytes()).is_err() {
                                    break;
                                }
                            }
                            Some(Ok(Message::Ping(payload))) => {
                                last_rx = tokio::time::Instant::now();
                                deadline = None;
                                if !write_frame(&mut sink, Message::Pong(payload), live.write).await {
                                    break;
                                }
                            }
                            Some(Ok(Message::Pong(_))) => {
                                last_rx = tokio::time::Instant::now();
                                deadline = None;
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                            Some(Ok(_)) => {
                                last_rx = tokio::time::Instant::now();
                                deadline = None;
                            }
                        }
                    }
                }
                forget_link(link);
            });
        });
    if spawned.is_err() {
        return Err(SdkError::new(ErrorKind::Transport, "Could not start the network worker."));
    }
    match ready_rx.recv_timeout(CONNECT_TIMEOUT + Duration::from_secs(2)) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(error),
        Err(_) => {
            return Err(SdkError::new(
                ErrorKind::Timeout,
                format!("{host} did not answer in time."),
            ));
        }
    }
    let stop: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = stop_tx.send(true);
    });
    Ok(Box::new(WsTransport {
        frames: frame_tx,
        incoming: incoming_rx,
        stop: Some(stop),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::SocketAddr;
    use std::sync::Mutex;

    fn server_with(origin: &str, token: &str, dir: &str) -> Server {
        Server {
            origin: origin.to_string(),
            token: token.to_string(),
            working_dir: dir.to_string(),
        }
    }

    struct Fixture {
        addr: SocketAddr,
        seen: Arc<Mutex<Vec<String>>>,
        auth: Arc<Mutex<Option<String>>>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Fixture {
        fn origin(&self) -> String {
            format!("http://{}/", self.addr)
        }
        fn join(mut self) {
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// A local WebSocket server that records the Authorization header and
    /// answers harness API frames. No cluster, no credentials.
    fn spawn_ws() -> Fixture {
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<SocketAddr>();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let auth: Arc<Mutex<Option<String>>> = Arc::default();
        let (seen_thread, auth_thread) = (seen.clone(), auth.clone());
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                addr_tx.send(listener.local_addr().unwrap()).unwrap();
                let (stream, _) = listener.accept().await.unwrap();
                let auth = auth_thread;
                let ws = tokio_tungstenite::accept_hdr_async(stream, move |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    *auth.lock().unwrap() = request
                        .headers()
                        .get("authorization")
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned);
                    Ok(response)
                })
                .await
                .unwrap();
                use futures::{SinkExt, StreamExt};
                let (mut sink, mut stream) = ws.split();
                while let Some(message) = stream.next().await {
                    use tokio_tungstenite::tungstenite::Message;
                    let Message::Text(text) = (match message {
                        Ok(Message::Ping(payload)) => {
                            let _ = sink.send(Message::Pong(payload)).await;
                            continue;
                        }
                        Ok(Message::Text(text)) => Message::Text(text),
                        Ok(_) => continue,
                        Err(_) => break,
                    }) else {
                        continue;
                    };
                    seen_thread.lock().unwrap().push(text.clone());
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    let id = frame["id"].as_u64().unwrap_or(0);
                    let reply = match frame["req"].as_str().unwrap_or("") {
                        "hello" => json!({"v": 1, "reply_to": id, "ev": "hello_ok", "version": 1, "server": "fake"}),
                        "list_sessions" => json!({"v": 1, "reply_to": id, "ev": "sessions", "sessions": []}),
                        _ => json!({"v": 1, "reply_to": id, "ev": "ok"}),
                    };
                    sink.send(Message::Text(reply.to_string())).await.unwrap();
                    if frame["req"] == "list_sessions" {
                        break;
                    }
                }
            });
        });
        Fixture { addr: addr_rx.recv().unwrap(), seen, auth, thread: Some(thread) }
    }

    /// An HTTP server that rejects the upgrade with a fixed status.
    /// Answers one upgrade for each status, in order.
    fn spawn_reject(statuses: &'static [u16]) -> Fixture {
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<SocketAddr>();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let auth: Arc<Mutex<Option<String>>> = Arc::default();
        let (seen_thread, auth_thread) = (seen.clone(), auth.clone());
        let thread = std::thread::spawn(move || {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            addr_tx.send(listener.local_addr().unwrap()).unwrap();
            for status in statuses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                while let Ok(1) = stream.read(&mut byte) {
                    request.push(byte[0]);
                    if request.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&request).to_string();
                seen_thread.lock().unwrap().push(text.clone());
                *auth_thread.lock().unwrap() = text.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("authorization")
                        .then(|| value.trim().to_owned())
                });
                let _ = stream.write_all(
                    format!("HTTP/1.1 {status} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes(),
                );
                let _ = stream.flush();
            }
        });
        Fixture { addr: addr_rx.recv().unwrap(), seen, auth, thread: Some(thread) }
    }

    /// A local HTTP server for `/health` and `/pair`.
    fn spawn_http(routes: Vec<(&'static str, u16, Value)>) -> Fixture {
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<SocketAddr>();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let auth: Arc<Mutex<Option<String>>> = Arc::default();
        let (seen_thread, auth_thread) = (seen.clone(), auth.clone());
        let thread = std::thread::spawn(move || {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            addr_tx.send(listener.local_addr().unwrap()).unwrap();
            for _ in 0..routes.len() {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                let mut body_len = 0usize;
                let mut header_end = 0usize;
                loop {
                    let n = stream.read(&mut buffer).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..n]);
                    if header_end == 0
                        && let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = at + 4;
                        let head = String::from_utf8_lossy(&request[..header_end]).to_string();
                        body_len = head
                            .lines()
                            .find_map(|line| {
                                let lower = line.to_ascii_lowercase();
                                lower.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))
                            })
                            .unwrap_or(0);
                    }
                    if header_end > 0 && request.len() >= header_end + body_len {
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&request[..header_end.min(request.len())]).to_string();
                let target = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                let route_path = target.split('?').next().unwrap_or("/");
                seen_thread.lock().unwrap().push(head.clone());
                *auth_thread.lock().unwrap() = head.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("authorization")
                        .then(|| value.trim().to_owned())
                });
                let fallback = ("", 404u16, json!({"error": "not found"}));
                let (_, status, body) = routes
                    .iter()
                    .find(|(path, _, _)| route_path.trim_end_matches('/') == path.trim_end_matches('/'))
                    .unwrap_or(&fallback);
                let payload = body.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                );
                let _ = stream.flush();
            }
        });
        Fixture { addr: addr_rx.recv().unwrap(), seen, auth, thread: Some(thread) }
    }

    #[test]
    fn transport_carries_one_api_frame_per_websocket_message() {
        let fixture = spawn_ws();
        let server = server_with(&fixture.origin(), "tok-secret", "/srv/work");
        let transport = connect(&server).expect("transport");
        let client = jcode_sdk::JcodeClient::connect_with(
            transport,
            jcode_sdk::ConnectOptions {
                ensure_runtime: false,
                ..Default::default()
            },
        )
        .expect("hello succeeds");
        let sessions = client.list_sessions().expect("list sessions");
        assert!(sessions.is_empty());
        assert_eq!(*fixture.auth.lock().unwrap(), Some("Bearer tok-secret".to_string()));
        let seen = fixture.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        let hello: Value = serde_json::from_str(&seen[0]).unwrap();
        assert_eq!(hello["req"], "hello");
        let next: Value = serde_json::from_str(&seen[1]).unwrap();
        assert_eq!(next["req"], "list_sessions");
        for frame in &seen {
            assert!(!frame.ends_with('\n'), "a frame must not carry a newline");
        }
        drop(client);
        fixture.join();
    }

    #[test]
    fn rejected_pairing_names_a_revoked_device() {
        let fixture = spawn_reject(&[401, 401, 401]);
        let server = server_with(&fixture.origin(), "old-token", "/srv");
        let error = connect(&server).err().expect("401 is an error");
        assert_eq!(error.kind, ErrorKind::CloudAuth);
        assert!(error.message.contains("revoked"), "{}", error.message);
        assert_eq!(*fixture.auth.lock().unwrap(), Some("Bearer old-token".to_string()));
        fixture.join();
        let debug = format!("{server:?}");
        assert!(!debug.contains("old-token"), "token leaked in Debug");
    }

    #[test]
    fn one_rejection_does_not_end_the_pairing() {
        // The second answer decides, so the app did ask again.
        let fixture = spawn_reject(&[401, 404]);
        let server = server_with(&fixture.origin(), "tok", "/srv");
        let error = connect(&server).err().expect("404 is an error");
        assert_eq!(error.kind, ErrorKind::StartupFailed);
        assert_eq!(fixture.seen.lock().unwrap().len(), 2);
        fixture.join();
    }

    #[test]
    fn missing_api_endpoint_is_not_an_authentication_problem() {
        let fixture = spawn_reject(&[404]);
        let server = server_with(&fixture.origin(), "tok", "/srv");
        let error = connect(&server).err().expect("404 is an error");
        assert_eq!(error.kind, ErrorKind::StartupFailed);
        assert!(error.message.contains("/api"), "{}", error.message);
        fixture.join();
    }

    #[test]
    fn unreachable_server_reports_the_network_failure() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let server = server_with(&format!("http://{addr}/"), "tok", "/srv");
        let error = connect(&server).err().expect("closed port is an error");
        assert_eq!(error.kind, ErrorKind::ConnectFailed);
        assert!(error.message.contains("127.0.0.1"), "{}", error.message);
    }

    #[test]
    fn pair_reports_an_unreachable_server_before_using_the_code() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let error = pair_with(&format!("http://{addr}/"), "code-123", true)
            .expect_err("a closed port is an error");
        assert!(error.contains(&addr.to_string()), "{error}");
        assert!(error.contains("Cannot reach"), "{error}");
    }

    #[test]
    fn health_reports_the_server_version_and_the_git_flag() {
        let fixture = spawn_http(vec![(
            "/health",
            200,
            json!({"status": "ok", "version": "v1.12.2-dev (cd23d5801234)", "git": true,
                   "working_dir": "/srv/home"}),
        )]);
        let server = server_with(&fixture.origin(), "token-h", "/srv/home");
        let health = health_with(&server, true).expect("health");
        assert_eq!(health.version, "v1.12.2-dev");
        assert!(health.git);
        assert_eq!(health.working_dir, "/srv/home");
        fixture.join();

        // An older gateway reports neither field: nothing is invented.
        let fixture = spawn_http(vec![("/health", 200, json!({"status": "ok"}))]);
        let server = server_with(&fixture.origin(), "token-h", "/srv/home");
        let health = health_with(&server, true).expect("health");
        assert!(health.version.is_empty() && !health.git);
        fixture.join();
    }

    #[test]
    fn git_check_reads_the_snapshot_with_the_bearer_token() {
        let fixture = spawn_http(vec![(
            "/git",
            200,
            json!({
                "repository": true, "root": "/srv/home/app", "branch": "master",
                "status": " M src/main.rs\n?? notes.txt\n", "diff_stat": "1\t0\tsrc/main.rs\n",
                "recent_commits": "abcdef1\tA subject\t2 hours ago\n",
                "ahead": 2, "behind": 1, "truncated": false
            }),
        )]);
        let server = server_with(&fixture.origin(), "token-g", "/srv/home");
        match check_git_with(&server, "/srv/home/app", true) {
            GitCheck::Checked(listing) => {
                assert!(listing.repository);
                assert_eq!(listing.branch, "master");
                assert_eq!(listing.ahead, 2);
                assert_eq!(listing.behind, 1);
                assert!(listing.status.contains("?? notes.txt"));
                // The worktree column starts with a space and must keep it.
                assert!(listing.status.starts_with(" M src/main.rs"), "{:?}", listing.status);
            }
            other => panic!("expected a git listing, got {other:?}"),
        }
        let seen = fixture.seen.lock().unwrap();
        assert!(seen[0].starts_with("GET /git?path=%2Fsrv%2Fhome%2Fapp "), "{}", seen[0]);
        assert!(seen[0].contains("Bearer token-g"));
        drop(seen);
        fixture.join();
    }

    #[test]
    fn git_check_names_a_missing_folder_and_a_revoked_pairing() {
        // A missing folder answers 404 with an error text. The pairing stays.
        let fixture = spawn_http(vec![("/git", 404, json!({"error": "no such folder"}))]);
        let server = server_with(&fixture.origin(), "token-g", "/srv/home");
        match check_git_with(&server, "/srv/gone", true) {
            GitCheck::Failed(text) => assert_eq!(text, "no such folder"),
            other => panic!("expected a missing folder, got {other:?}"),
        }
        fixture.join();

        let fixture = spawn_http(vec![("/git", 404, json!({}))]);
        let server = server_with(&fixture.origin(), "token-g", "/srv/home");
        match check_git_with(&server, "/srv/gone", true) {
            GitCheck::Failed(text) => assert!(text.contains("/srv/gone"), "{text}"),
            other => panic!("expected a missing folder, got {other:?}"),
        }
        fixture.join();

        let fixture = spawn_http(vec![("/git", 401, json!({"error": "unauthorized"}))]);
        let server = server_with(&fixture.origin(), "token-g", "/srv/home");
        match check_git_with(&server, "/srv/home", true) {
            GitCheck::Revoked(text) => assert!(text.contains("pairing"), "{text}"),
            other => panic!("expected a revoked pairing, got {other:?}"),
        }
        fixture.join();
    }

    #[test]
    fn folder_check_reports_an_unreachable_server_and_starts_no_rejection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let server = server_with(&format!("http://{addr}/"), "token", "/srv");
        match check_folder_with(&server, "/srv", true) {
            // The app lets CreateSession answer when the check cannot run.
            FolderCheck::Failed(message) => {
                assert!(message.contains(&addr.to_string()), "{message}");
                assert!(message.contains("Cannot reach"), "{message}");
            }
            other => panic!("expected a failed check, got {other:?}"),
        }
    }

    #[test]
    fn pair_reads_the_token_and_default_folder() {
        let fixture = spawn_http(vec![
            ("/health", 200, json!({"status": "ok", "gateway": true, "harness_api": true, "working_dir": "/srv/home"})),
            ("/pair", 200, json!({"token": "token-1", "working_dir": "/srv/home"})),
        ]);
        let server = pair_with(&fixture.origin(), "code-123", true).expect("pairing");
        assert_eq!(server.token, "token-1");
        assert_eq!(server.working_dir, "/srv/home");
        assert_eq!(server.host(), format!("127.0.0.1:{}", fixture.addr.port()));
        assert_eq!(server.origin(), fixture.origin());
        fixture.join();
    }

    #[test]
    fn pair_reports_the_server_refusal_text() {
        // The live gateway answers 401 for an unknown or used code.
        let fixture = spawn_http(vec![
            ("/health", 200, json!({"status": "ok", "gateway": true, "harness_api": true, "working_dir": "/srv/home"})),
            ("/pair", 401, json!({"error": "Invalid or expired pairing code"})),
        ]);
        let error = pair_with(&fixture.origin(), "000000", true).expect_err("refused");
        assert!(error.contains("Invalid or expired pairing code"), "{error}");
        fixture.join();
    }

    #[test]
    fn pair_rejects_plain_http_in_release_builds() {
        let error = pair_with("http://jcode.example", "code", false).expect_err("http is rejected");
        assert!(error.contains("HTTPS"), "{error}");
    }

    #[test]
    fn stored_pairing_round_trips_without_exposing_the_token() {
        let server = server_with("https://jcode.example/", "secret-token", "/srv");
        let bytes = serde_json::to_vec(&server).unwrap();
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.origin(), "https://jcode.example/");
        assert_eq!(decoded.working_dir(), "/srv");
        let debug = format!("{decoded:?}");
        assert!(!debug.contains("secret-token"));
    }

    fn account() -> crate::Account {
        crate::Account {
            api_key: "cloud-key".into(),
            email: Some("person@example.org".into()),
            given_name: None,
            name: None,
            api_base: "https://api.jcode.sh/v1".into(),
        }
    }

    #[test]
    fn self_hosted_mode_wins_and_hides_cloud_features() {
        let server = server_with("https://jcode.example/", "token", "/srv");
        let mode = Mode::resolve(Some(account()), Some(server.clone())).unwrap();
        assert!(mode.is_self_hosted());
        assert!(mode.account().is_none(), "a leftover cloud account must be ignored");
        assert_eq!(mode.server().unwrap().host(), "jcode.example");
        assert!(!mode.shows_cloud_features());
        assert!(!mode.voice_available(), "voice streams through a Jcode relay");
    }

    #[test]
    fn cloud_account_keeps_cloud_features() {
        let mode = Mode::resolve(Some(account()), None).unwrap();
        assert!(!mode.is_self_hosted());
        assert!(mode.shows_cloud_features());
        assert!(mode.voice_available());
        assert!(Mode::resolve(None, None).is_none());
    }

    #[test]
    fn self_hosted_new_session_uses_the_server_folder() {
        let server = server_with("https://jcode.example/", "token", "/srv/default");
        assert_eq!(server.new_session_dir(None, false).as_deref(), Some("/srv/default"));
        assert_eq!(
            server.new_session_dir(Some("/srv/other".into()), false).as_deref(),
            Some("/srv/other")
        );
        assert_eq!(
            server.new_session_dir(Some("relative".into()), false).as_deref(),
            Some("/srv/default")
        );
        assert_eq!(server.new_session_dir(Some("/srv/other".into()), true), None);
    }

    #[test]
    fn self_hosted_config_uses_a_custom_ws_endpoint() {
        let server = server_with("https://jcode.example/", "token", "/srv/default");
        let config = config(&server);
        assert!(matches!(config.endpoint, crate::Endpoint::Custom(_)));
        // A lost node must not exhaust the retry budget.
        assert_eq!(config.max_reconnect_attempts, None);
        assert_eq!(config.max_backoff, Duration::from_secs(10));
        assert_eq!(api_url(&server, false).unwrap().as_str(), "wss://jcode.example/api");
        assert!(api_url(&server, false).unwrap().scheme() == "wss");
        let prefixed = server_with("https://jcode.example/gateway/", "token", "/srv");
        assert_eq!(api_url(&prefixed, false).unwrap().as_str(), "wss://jcode.example/gateway/api");
    }

    #[test]
    fn folder_check_reads_the_listing_with_the_bearer_token() {
        let fixture = spawn_http(vec![(
            "/dirs",
            200,
            json!({
                "path": "/srv/home", "exists": true, "is_dir": true, "parent": "/srv",
                "entries": ["alpha", "beta"], "truncated": false
            }),
        )]);
        let server = server_with(&fixture.origin(), "token-2", "/srv/home");
        match check_folder_with(&server, "/srv/home", true) {
            FolderCheck::Checked(listing) => {
                assert!(listing.usable());
                assert_eq!(listing.entries, vec!["alpha".to_string(), "beta".to_string()]);
                assert_eq!(listing.parent.as_deref(), Some("/srv"));
                assert!(listing.problem("/srv/home").is_none());
            }
            other => panic!("unexpected folder check: {other:?}"),
        }
        assert_eq!(*fixture.auth.lock().unwrap(), Some("Bearer token-2".to_string()));
        let requests = fixture.seen.lock().unwrap().clone();
        assert!(requests[0].starts_with("GET /dirs?path=%2Fsrv%2Fhome "), "{}", requests[0]);
        fixture.join();
    }

    #[test]
    fn folder_problems_name_a_missing_file_or_unreadable_folder() {
        let missing = Listing { path: "/srv/gone".into(), ..Default::default() };
        assert_eq!(
            missing.problem("/srv/gone").as_deref(),
            Some("The server has no folder /srv/gone.")
        );
        let file = Listing { path: "/srv/file".into(), exists: true, is_dir: false, ..Default::default() };
        assert_eq!(
            file.problem("/srv/file").as_deref(),
            Some("/srv/file is not a folder on the server.")
        );
        let unreadable = Listing {
            path: "/root".into(),
            exists: true,
            is_dir: true,
            error: Some("permission denied".into()),
            ..Default::default()
        };
        assert_eq!(
            unreadable.problem("/root").as_deref(),
            Some("The server cannot read /root: permission denied")
        );
        assert!(!unreadable.usable());
    }

    #[test]
    fn folder_check_keeps_a_revoked_pairing_and_an_old_gateway_distinct() {
        // The live gateway answers a missing or revoked token with this body.
        let revoked = spawn_http(vec![("/dirs", 401, json!({"error": "Missing, unknown or revoked token"}))]);
        let server = server_with(&revoked.origin(), "token", "/srv");
        match check_folder_with(&server, "/srv", true) {
            FolderCheck::Revoked(message) => {
                assert!(message.contains("pairing"), "{message}");
                assert!(message.contains("one-time code"), "{message}");
            }
            other => panic!("expected a revoked pairing, got {other:?}"),
        }
        revoked.join();
        let old = spawn_http(vec![("/dirs", 404, json!({"error": "Not found"}))]);
        let server = server_with(&old.origin(), "token", "/srv");
        assert_eq!(check_folder_with(&server, "/srv", true), FolderCheck::Unavailable);
        old.join();
    }

    /// A server restart closes the socket. The connection must dial /api
    /// again, resume the same session and report Connected without any user
    /// action or a second create.
    #[test]
    fn connection_reconnects_and_resumes_after_the_server_drops_the_socket() {
        use crate::{Connection, ConnectionOutput, ConnectionPhase};
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<SocketAddr>();
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let recorded = requests.clone();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                addr_tx.send(listener.local_addr().unwrap()).unwrap();
                for round in 0..2 {
                    let (stream, _) = listener.accept().await.unwrap();
                    let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                    use futures::{SinkExt, StreamExt};
                    let (mut sink, mut stream) = ws.split();
                    while let Some(message) = stream.next().await {
                        let text = match message {
                            Ok(Message::Text(text)) => text,
                            Ok(Message::Ping(payload)) => {
                                let _ = sink.send(Message::Pong(payload)).await;
                                continue;
                            }
                            Ok(_) => continue,
                            Err(_) => break,
                        };
                        let frame: Value = serde_json::from_str(&text).unwrap();
                        let req = frame["req"].as_str().unwrap_or("").to_string();
                        recorded.lock().unwrap().push(req.clone());
                        let id = frame["id"].as_u64().unwrap_or(0);
                        let reply = match req.as_str() {
                            "hello" => json!({"v":1,"reply_to":id,"ev":"hello_ok","version":1,"server":"fake"}),
                            "create_session" => json!({"v":1,"reply_to":id,"ev":"attached","session":{"session_id":"s1","status":"idle"}}),
                            "attach_session" => json!({"v":1,"reply_to":id,"ev":"attached","session":{"session_id":frame["session_id"],"status":"idle"}}),
                            "get_history" => json!({"v":1,"reply_to":id,"ev":"history","session_id":frame["session_id"],"messages":[]}),
                            "list_sessions" => json!({"v":1,"reply_to":id,"ev":"sessions","sessions":[]}),
                            "ping" => json!({"v":1,"reply_to":id,"ev":"pong"}),
                            _ => json!({"v":1,"reply_to":id,"ev":"ok"}),
                        };
                        if sink.send(Message::Text(reply.to_string())).await.is_err() {
                            break;
                        }
                        if round == 0 && req == "get_history" {
                            // A restart closes the link after the first open.
                            let _ = sink.send(Message::Close(None)).await;
                            break;
                        }
                    }
                }
            });
        });
        let addr = addr_rx.recv().unwrap();
        let server = server_with(&format!("http://{addr}/"), "tok", "/srv");
        let mut config = config(&server);
        config.base_backoff = Duration::from_millis(10);
        let (connection, output) = Connection::start_with_channel(config, None);
        let mut connected = 0;
        let mut reconnecting = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline && connected < 2 {
            match output.recv_timeout(Duration::from_millis(200)) {
                Ok(ConnectionOutput::Phase(ConnectionPhase::Connected)) => connected += 1,
                Ok(ConnectionOutput::Phase(ConnectionPhase::Reconnecting { .. })) => reconnecting = true,
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
        }
        connection.stop();
        assert!(reconnecting, "a dropped socket must show as reconnecting");
        assert_eq!(connected, 2, "the link must reconnect after the drop");
        let seen = requests.lock().unwrap().clone();
        assert_eq!(seen.iter().filter(|r| *r == "create_session").count(), 1, "{seen:?}");
        assert_eq!(seen.iter().filter(|r| *r == "attach_session").count(), 1, "{seen:?}");
        assert_eq!(seen.iter().filter(|r| *r == "hello").count(), 2, "{seen:?}");
        let _ = thread.join();
    }

    /// A server that stays down for minutes must not use up the retry budget.
    /// Only a rejected pairing stops the loop.
    #[test]
    fn a_server_that_stays_down_keeps_the_link_retrying() {
        use crate::{Connection, ConnectionOutput, ConnectionPhase};
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<SocketAddr>();
        let dials = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = dials.clone();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                addr_tx.send(listener.local_addr().unwrap()).unwrap();
                // A lost node refuses connections until it is back.
                for _ in 0..6 {
                    let (socket, _) = listener.accept().await.unwrap();
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    drop(socket);
                }
                let (stream, _) = listener.accept().await.unwrap();
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                use futures::{SinkExt, StreamExt};
                let (mut sink, mut stream) = ws.split();
                while let Some(message) = stream.next().await {
                    let text = match message {
                        Ok(Message::Text(text)) => text,
                        Ok(Message::Ping(payload)) => {
                            let _ = sink.send(Message::Pong(payload)).await;
                            continue;
                        }
                        Ok(_) => continue,
                        Err(_) => break,
                    };
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    let id = frame["id"].as_u64().unwrap_or(0);
                    let reply = match frame["req"].as_str().unwrap_or("") {
                        "hello" => json!({"v":1,"reply_to":id,"ev":"hello_ok","version":1,"server":"fake"}),
                        "create_session" => json!({"v":1,"reply_to":id,"ev":"attached","session":{"session_id":"s1","status":"idle"}}),
                        "get_history" => json!({"v":1,"reply_to":id,"ev":"history","session_id":"s1","messages":[]}),
                        "list_sessions" => json!({"v":1,"reply_to":id,"ev":"sessions","sessions":[]}),
                        _ => json!({"v":1,"reply_to":id,"ev":"ok"}),
                    };
                    if sink.send(Message::Text(reply.to_string())).await.is_err() {
                        break;
                    }
                }
            });
        });
        let addr = addr_rx.recv().unwrap();
        let server = server_with(&format!("http://{addr}/"), "tok", "/srv");
        let mut config = config(&server);
        config.base_backoff = Duration::from_millis(10);
        let (connection, output) = Connection::start_with_channel(config, None);
        let mut connected = false;
        let mut failed = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < deadline && !connected && failed.is_none() {
            match output.recv_timeout(Duration::from_millis(200)) {
                Ok(ConnectionOutput::Phase(ConnectionPhase::Connected)) => connected = true,
                Ok(ConnectionOutput::Phase(ConnectionPhase::Failed { reason })) => failed = Some(reason),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
        }
        connection.stop();
        assert_eq!(failed, None::<String>, "a down server must not stop the link");
        assert!(connected, "the link must reconnect once the server answers");
        assert!(dials.load(std::sync::atomic::Ordering::SeqCst) > 6, "{:?}", dials);
        let _ = thread.join();
    }

    /// A device revoked while a chat is open gets one fatal reason with the
    /// pairing text. It does not retry and it does not send a second hello.
    #[test]
    fn revoked_pairing_during_a_chat_fails_with_the_pairing_text() {
        use crate::{Connection, ConnectionOutput, ConnectionPhase};
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<SocketAddr>();
        let requests: Arc<Mutex<Vec<String>>> = Arc::default();
        let recorded = requests.clone();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                addr_tx.send(listener.local_addr().unwrap()).unwrap();
                let (stream, _) = listener.accept().await.unwrap();
                let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                use futures::{SinkExt, StreamExt};
                let (mut sink, mut stream) = ws.split();
                while let Some(message) = stream.next().await {
                    let text = match message {
                        Ok(Message::Text(text)) => text,
                        Ok(Message::Ping(payload)) => {
                            let _ = sink.send(Message::Pong(payload)).await;
                            continue;
                        }
                        Ok(_) => continue,
                        Err(_) => break,
                    };
                    let frame: Value = serde_json::from_str(&text).unwrap();
                    let req = frame["req"].as_str().unwrap_or("").to_string();
                    recorded.lock().unwrap().push(req.clone());
                    let id = frame["id"].as_u64().unwrap_or(0);
                    let reply = match req.as_str() {
                        "hello" => json!({"v":1,"reply_to":id,"ev":"hello_ok","version":1,"server":"fake"}),
                        "create_session" => json!({"v":1,"reply_to":id,"ev":"attached","session":{"session_id":"s1","status":"idle"}}),
                        "attach_session" => json!({"v":1,"reply_to":id,"ev":"attached","session":{"session_id":frame["session_id"],"status":"idle"}}),
                        "get_history" => json!({"v":1,"reply_to":id,"ev":"history","session_id":frame["session_id"],"messages":[]}),
                        "list_sessions" => json!({"v":1,"reply_to":id,"ev":"sessions","sessions":[]}),
                        "ping" => json!({"v":1,"reply_to":id,"ev":"pong"}),
                        _ => json!({"v":1,"reply_to":id,"ev":"ok"}),
                    };
                    if sink.send(Message::Text(reply.to_string())).await.is_err() {
                        break;
                    }
                    if req == "get_history" {
                        // The server revoked this device and closes the link.
                        let _ = sink.send(Message::Close(None)).await;
                        break;
                    }
                }
                // Each later dial is refused before the WebSocket upgrade.
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                for _ in 0..=REJECTION_RETRIES {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut head = vec![0u8; 1024];
                    let _ = socket.read(&mut head).await;
                    let _ = socket
                        .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                }
            });
        });
        let addr = addr_rx.recv().unwrap();
        let server = server_with(&format!("http://{addr}/"), "tok", "/srv");
        let mut config = config(&server);
        config.base_backoff = Duration::from_millis(10);
        let (connection, output) = Connection::start_with_channel(config, None);
        let mut connected = 0;
        let mut failure = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline && failure.is_none() {
            match output.recv_timeout(Duration::from_millis(200)) {
                Ok(ConnectionOutput::Phase(ConnectionPhase::Connected)) => connected += 1,
                Ok(ConnectionOutput::Phase(ConnectionPhase::Failed { reason })) => failure = Some(reason),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
        }
        connection.stop();
        let reason = failure.expect("a revoked device must fail");
        assert!(reason.contains("rejected this device's pairing"), "{reason}");
        assert_eq!(connected, 1, "a revoked device must not reconnect");
        let seen = requests.lock().unwrap().clone();
        assert_eq!(seen.iter().filter(|r| *r == "hello").count(), 1, "{seen:?}");
        let _ = thread.join();
    }

    /// A WebSocket fixture that records pings and answers text frames. With
    /// `answer_pings` false it stays silent, like a server that lost power.
    fn spawn_probe_ws(answer_pings: bool) -> (Fixture, Arc<Mutex<Vec<String>>>) {
        let (addr_tx, addr_rx) = std::sync::mpsc::channel::<SocketAddr>();
        let events: Arc<Mutex<Vec<String>>> = Arc::default();
        let recorded = events.clone();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                addr_tx.send(listener.local_addr().unwrap()).unwrap();
                let (stream, _) = listener.accept().await.unwrap();
                let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                use futures::{SinkExt, StreamExt};
                let (mut sink, mut stream) = ws.split();
                while let Some(message) = stream.next().await {
                    match message {
                        Ok(Message::Ping(payload)) => {
                            recorded.lock().unwrap().push("ping".into());
                            if !answer_pings {
                                // A dead server stops reading. Not reading again
                                // also keeps tungstenite from flushing the pong
                                // it queues for every ping it sees.
                                while !recorded.lock().unwrap().iter().any(|e| e == "stop") {
                                    tokio::time::sleep(Duration::from_millis(20)).await;
                                }
                                break;
                            }
                            if sink.send(Message::Pong(payload)).await.is_err() {
                                break;
                            }
                        }
                        Ok(Message::Text(text)) => {
                            recorded.lock().unwrap().push("text".into());
                            let frame: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                            let id = frame["id"].as_u64().unwrap_or(0);
                            let reply = json!({"v":1,"reply_to":id,"ev":"ok"});
                            if sink.send(Message::Text(reply.to_string())).await.is_err() {
                                break;
                            }
                        }
                        Ok(Message::Close(_)) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
            });
        });
        (
            Fixture {
                addr: addr_rx.recv().unwrap(),
                seen: Arc::default(),
                auth: Arc::default(),
                thread: Some(thread),
            },
            events,
        )
    }

    fn quick_liveness(timeout: Duration) -> Liveness {
        Liveness {
            every: Duration::from_secs(60),
            timeout,
            idle: Duration::from_secs(60),
            write: Duration::from_secs(2),
        }
    }

    #[test]
    fn a_probe_pings_the_live_link_and_a_pong_keeps_it_open() {
        let (fixture, events) = spawn_probe_ws(true);
        let server = server_with(&fixture.origin(), "tok", "/srv");
        let transport = connect_inner(&server, true, quick_liveness(Duration::from_millis(500))).expect("transport");
        probe_links();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline && !events.lock().unwrap().iter().any(|e| e == "ping") {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(events.lock().unwrap().iter().any(|e| e == "ping"), "{:?}", events.lock().unwrap());
        // The SDK keeps the shutdown handle across split. A dropped one closes
        // the socket on purpose.
        let _stop = transport.shutdown_handle().expect("shutdown handle");
        // The pong arrived, so a request still crosses the link afterwards.
        let (mut reader, mut writer) = transport.split().expect("split");
        writer.write_all(b"{\"req\":\"ping\",\"id\":1}\n").unwrap();
        writer.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("\"ev\":\"ok\""), "{line}");
        drop(reader);
        drop(writer);
        fixture.join();
    }

    #[test]
    fn an_unanswered_ping_ends_the_link_so_the_sdk_reconnects() {
        let (fixture, events) = spawn_probe_ws(false);
        let server = server_with(&fixture.origin(), "tok", "/srv");
        // The periodic ping, not a probe, finds the silent server here.
        let live = Liveness {
            every: Duration::from_millis(50),
            timeout: Duration::from_millis(300),
            idle: Duration::from_secs(60),
            write: Duration::from_secs(2),
        };
        let transport = connect_inner(&server, true, live).expect("transport");
        let _stop = transport.shutdown_handle().expect("shutdown handle");
        let (mut reader, writer) = transport.split().expect("split");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = tx.send(reader.read_line(&mut line));
        });
        let ended = rx.recv_timeout(Duration::from_secs(5)).expect("a silent link must end");
        assert_eq!(ended.unwrap(), 0, "a dead link reads as EOF for the SDK");
        assert!(events.lock().unwrap().iter().any(|e| e == "ping"), "{:?}", events.lock().unwrap());
        events.lock().unwrap().push("stop".into());
        drop(writer);
        fixture.join();
    }

    #[test]
    fn a_quiet_link_pings_before_the_request_it_carries() {
        let (fixture, events) = spawn_probe_ws(true);
        let server = server_with(&fixture.origin(), "tok", "/srv");
        let live = Liveness {
            every: Duration::from_secs(60),
            timeout: Duration::from_secs(2),
            idle: Duration::from_millis(100),
            write: Duration::from_secs(2),
        };
        let transport = connect_inner(&server, true, live).expect("transport");
        let _stop = transport.shutdown_handle().expect("shutdown handle");
        let (mut reader, mut writer) = transport.split().expect("split");
        std::thread::sleep(Duration::from_millis(250));
        writer.write_all(b"{\"req\":\"ping\",\"id\":7}\n").unwrap();
        writer.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("\"ev\":\"ok\""), "{line}");
        let seen = events.lock().unwrap().clone();
        assert_eq!(seen.first().map(String::as_str), Some("ping"), "{seen:?}");
        assert_eq!(seen.last().map(String::as_str), Some("text"), "{seen:?}");
        drop(reader);
        drop(writer);
        fixture.join();
    }
}
