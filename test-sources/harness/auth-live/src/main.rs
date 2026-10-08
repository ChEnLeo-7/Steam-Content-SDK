use base64::{engine::general_purpose::STANDARD, Engine};
use rustls::pki_types::CertificateDer;
use rustls::RootCertStore;
use sc_content::{
    AccountContentProbeCause, AccountSessionConfig, AccountSessionProvider, AutoReconnectPolicy,
    ChallengeResponse, ContentEngine, ContentEngineOptions, InMemoryAccountPasswordProvider,
    LoginRequest, SessionBootstrap, SessionCapability, SessionEvent, SessionMaintenance,
    SessionProvider, SessionPump, SessionTransport, WorkshopId,
};
use sc_content_ffi::{
    ScEngineInfo, ScEngineSettings, ScSessionCapabilities, ScSessionChallenge, ScSessionEvent,
    ScStatus,
};
use sc_protocol::{fetch_cm_directory, AsyncCmDirectoryConfig};
use sc_protocol::{
    AsyncCmChannel, AsyncSteam3TcpChannel, AsyncTcpChannelConfig, AsyncTlsTcpChannelConfig,
    AsyncWssChannel, AsyncWssChannelConfig, CmClientConfig, CmDirectoryLimits, CmDiscovery,
    CmTransport, DiscoveryConnectPolicy, Steam3ChannelConfig, TcpEnvelopeLimits,
};
use sc_runtime::EngineOptions;
use sc_session::SecretText;
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};
#[cfg(unix)]
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

const ROOTS_ENV: &str = "SC_STEAM_ROOTS_PEM";
/// ADR 0031: the host owns the device identity Steam's logons carry. This smoke host uses one fixed seed
/// so repeated runs look like the same device rather than a new one on every invocation.
const HARNESS_DEVICE_SEED: &[u8] = b"sc-auth-live-smoke-device-seed-0001";
const DEFAULT_ROOTS_PATH: &str = "/etc/ssl/certs/ca-certificates.crt";
// Steam3 channel encryption uses protocol version 1 separately. ClientHello/ClientLogon use the
// current client protocol version on the encrypted CM connection.
const PROTOCOL_VERSION: u32 = 65_581;
const MAX_LIVE_PASSES: u32 = 2;
const MAX_PROTOCOL_CANDIDATES: u32 = 4;
const PASS_TIMEOUT: Duration = Duration::from_secs(20);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(10);
// Bounded PICS interoperability diagnosis targets. App 480 is the long-standing public test app;
// App 431960 is the approved Wallpaper Engine target.
const SESSION_LIVENESS_ROUNDS: u32 = 4;
const SESSION_LIVENESS_INTERVAL: Duration = Duration::from_secs(2);
const DIAGNOSIS_TARGET_APP_ID: u32 = 431_960;
const DIAGNOSIS_PUBLIC_APP_ID: u32 = 480;

enum Mode {
    Anonymous {
        transport: Transport,
    },
    Account {
        account: String,
        transport: Transport,
        probe: AccountProbe,
    },
    Workshop {
        app_id: u32,
        item_id: u64,
        roots: RootCertStore,
    },
    /// Exercises the SDK-owned session bootstrap: the harness supplies only trust roots and a transport.
    Bootstrap {
        transport: Transport,
    },
    /// Drives the session family through the exported C ABI, anonymously.
    SessionAbiAnonymous,
    /// Drives the session family through the exported C ABI with a real account.
    SessionAbiAccount {
        account: String,
    },
    /// Logs on, then restores a second session from the token the SDK retained, in one process.
    SessionAbiRestore {
        account: String,
    },
    /// Restores from a token read out of a local file, which is how the restore half is exercised alone.
    SessionAbiRestoreToken {
        account: String,
        token_path: String,
        transport: u32,
    },
    /// Drives the session family through the ABI using a host-supplied CM route instead of discovery.
    SessionAbiRoute {
        transport: Transport,
    },
    /// Logs in locally and downloads one depot through the ABI, then prints the published tree.
    SessionAbiDownload {
        account: String,
        app_id: u32,
        depot_id: u32,
        out_dir: String,
        candidate: Option<String>,
        cdn_proxy: Option<String>,
        cm_proxy: Option<String>,
        cm_proxy_authorization: bool,
        transport: u32,
        destination: Option<String>,
    },
}

/// Which bounded content probe, if any, follows a successful account login.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AccountProbe {
    None,
    Content,
    Packages,
    DepotKey,
    Manifest,
    WorkshopResolution,
    PublishedFileDetails,
    PublishedFileSearch,
    PublishedFileUserFiles {
        steam_id: Option<u64>,
    },
    WorkshopSmoke {
        steam_id: Option<u64>,
    },
    AccountIdentity,
    PicsDiagnosis,
    /// Resolves an App/Depot into an operational target, which is what a download needs.
    ///
    /// A supplied manifest is the identity a published-file download fetches - the item's own content file -
    /// which the App's product info cannot state, so a Workshop target can only be resolved with one.
    ResolveContent {
        app_id: u32,
        depot_id: u32,
        manifest_id: Option<u64>,
    },
    /// Resolves a Workshop item to the content identity the download family consumes.
    ResolveWorkshop {
        item_id: u64,
    },
    SessionLiveness,
    PicsEmesgProbe,
}

impl AccountProbe {
    const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Content => "content",
            Self::Packages => "packages",
            Self::DepotKey => "depot_key",
            Self::Manifest => "manifest",
            Self::WorkshopResolution => "workshop_resolution",
            Self::PublishedFileDetails => "published_file_details",
            Self::PublishedFileSearch => "published_file_search",
            Self::PublishedFileUserFiles { .. } => "published_file_user_files",
            Self::WorkshopSmoke { .. } => "workshop_smoke",
            Self::AccountIdentity => "account_identity",
            Self::PicsDiagnosis => "pics_diagnosis",
            Self::ResolveContent { .. } => "resolve_content",
            Self::ResolveWorkshop { .. } => "resolve_workshop",
            Self::SessionLiveness => "session_liveness",
            Self::PicsEmesgProbe => "pics_emesg_probe",
        }
    }
}

#[derive(Clone, Copy)]
enum Transport {
    Tcp,
    WebSocket,
}

impl Transport {
    const fn kind(self) -> CmTransport {
        match self {
            Self::Tcp => CmTransport::Tcp,
            Self::WebSocket => CmTransport::WebSocket,
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mode = parse_mode()?;
    let roots_path = env::var(ROOTS_ENV).unwrap_or_else(|_| DEFAULT_ROOTS_PATH.to_owned());
    let roots = load_roots(&roots_path)?;
    match mode {
        Mode::Anonymous { transport } => match transport {
            Transport::Tcp => {
                run_anonymous(
                    AsyncSteam3TcpChannel::new(Steam3ChannelConfig::public(tcp_config()))?,
                    transport,
                    roots,
                )
                .await
            }
            Transport::WebSocket => {
                run_anonymous(wss_channel(roots.clone())?, transport, roots).await
            }
        },
        Mode::Bootstrap { transport } => run_bootstrap_anonymous(transport, &roots_path).await,
        Mode::SessionAbiAnonymous => run_session_abi_anonymous(&roots_path).await,
        Mode::SessionAbiRoute { transport } => run_session_abi_route(transport, &roots_path).await,
        Mode::SessionAbiDownload {
            account,
            app_id,
            depot_id,
            out_dir,
            candidate,
            cdn_proxy,
            cm_proxy,
            cm_proxy_authorization,
            transport,
            destination,
        } => {
            run_session_abi_download(
                &account,
                app_id,
                depot_id,
                &out_dir,
                candidate.as_deref(),
                cdn_proxy.as_deref(),
                cm_proxy.as_deref(),
                cm_proxy_authorization,
                transport,
                destination.as_deref(),
            )
            .await
        }
        Mode::SessionAbiAccount { account } => run_session_abi_account(&account, &roots_path).await,
        Mode::SessionAbiRestore { account } => run_session_abi_restore(&account, &roots_path).await,
        Mode::SessionAbiRestoreToken {
            account,
            token_path,
            transport,
        } => run_session_abi_restore_token(&account, &token_path, &roots_path, transport).await,
        Mode::Account {
            account,
            transport,
            probe,
        } => match transport {
            Transport::Tcp => {
                run_account(
                    AsyncSteam3TcpChannel::new(Steam3ChannelConfig::public(tcp_config()))?,
                    account,
                    transport,
                    roots,
                    probe,
                )
                .await
            }
            Transport::WebSocket => {
                run_account(
                    wss_channel(roots.clone())?,
                    account,
                    transport,
                    roots,
                    probe,
                )
                .await
            }
        },
        Mode::Workshop {
            app_id,
            item_id,
            roots,
        } => run_workshop_metadata(app_id, item_id, roots).await,
    }
}

fn parse_mode() -> Result<Mode, Box<dyn std::error::Error>> {
    let mut arguments = env::args().skip(1);
    let mode = match arguments.next().as_deref() {
        Some("anonymous") => {
            let transport = parse_transport(&mut arguments)?;
            Mode::Anonymous { transport }
        }
        Some("session-abi-anonymous") => Mode::SessionAbiAnonymous,
        Some("session-abi-download") => {
            let flag = arguments.next().ok_or("session-abi-download requires --account")?;
            if flag != "--account" {
                return Err("session-abi-download requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is invalid".into());
            }
            let mut app_id = None;
            let mut depot_id = None;
            let mut out_dir = None;
            let mut candidate = None;
            let mut cdn_proxy = None;
            let mut cm_proxy = None;
            let mut cm_proxy_authorization = false;
            // Default matches the ABI's own default; a host bridge that terminates TLS needs the WebSocket form.
            let mut transport = 0_u32;
            let mut destination = None;
            while let Some(flag) = arguments.next() {
                if flag == "--cm-proxy-auth" {
                    cm_proxy_authorization = true;
                    continue;
                }
                let value = arguments.next().ok_or("a flag needs a value")?;
                match flag.as_str() {
                    "--app" => app_id = Some(value.parse::<u32>().map_err(|_| "app id must be a number")?),
                    "--depot" => {
                        depot_id = Some(value.parse::<u32>().map_err(|_| "depot id must be a number")?)
                    }
                    "--out" => out_dir = Some(value),
                    "--candidate" => candidate = Some(value),
                    "--cdn-proxy" => cdn_proxy = Some(value),
                    "--cm-proxy" => cm_proxy = Some(value),
                    "--destination" => destination = Some(value),
                    "--transport" => {
                        transport = match value.as_str() {
                            "steam3" | "tcp" => 0,
                            "websocket" | "wss" => 1,
                            other => return Err(format!("unknown transport: {other}").into()),
                        }
                    }
                    other => return Err(format!("unexpected argument: {other}").into()),
                }
            }
            Mode::SessionAbiDownload {
                account,
                app_id: app_id.ok_or("session-abi-download requires --app")?,
                depot_id: depot_id.ok_or("session-abi-download requires --depot")?,
                out_dir: out_dir.ok_or("session-abi-download requires --out")?,
                candidate,
                cdn_proxy,
                cm_proxy,
                cm_proxy_authorization,
                transport,
                destination,
            }
        }
        Some("session-abi-route") => {
            let transport = parse_transport(&mut arguments)?;
            Mode::SessionAbiRoute { transport }
        }
        Some("session-abi-account") => {
            let flag = arguments.next().ok_or("session-abi-account requires --account")?;
            if flag != "--account" {
                return Err("session-abi-account requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is invalid".into());
            }
            Mode::SessionAbiAccount { account }
        }
        Some("session-abi-restore") => {
            let flag = arguments.next().ok_or("session-abi-restore requires --account")?;
            if flag != "--account" {
                return Err("session-abi-restore requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is invalid".into());
            }
            Mode::SessionAbiRestore { account }
        }
        Some("session-abi-restore-token") => {
            let mut account = None;
            let mut token_path = None;
            let mut transport = 0_u32;
            while let Some(flag) = arguments.next() {
                let value = arguments.next().ok_or("a flag needs a value")?;
                match flag.as_str() {
                    "--account" => account = Some(value),
                    "--token" => token_path = Some(value),
                    "--transport" => {
                        transport = match value.as_str() {
                            "steam3" | "tcp" => 0,
                            "websocket" | "wss" => 1,
                            other => return Err(format!("unknown transport: {other}").into()),
                        }
                    }
                    other => return Err(format!("unexpected argument: {other}").into()),
                }
            }
            let account = account.ok_or("session-abi-restore-token requires --account <name>")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is invalid".into());
            }
            Mode::SessionAbiRestoreToken {
                account,
                token_path: token_path
                    .ok_or("session-abi-restore-token requires --token <file>")?,
                transport,
            }
        }
        Some("bootstrap-anonymous") => {
            let transport = parse_transport(&mut arguments)?;
            Mode::Bootstrap { transport }
        }
        Some("account") => {
            let flag = arguments.next().ok_or("account mode requires --account")?;
            if flag != "--account" {
                return Err("account mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::None,
            }
        }
        Some("content") => {
            let flag = arguments.next().ok_or("content mode requires --account")?;
            if flag != "--account" {
                return Err("content mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::Content,
            }
        }
        Some("manifest") => {
            let flag = arguments.next().ok_or("manifest mode requires --account")?;
            if flag != "--account" {
                return Err("manifest mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::Manifest,
            }
        }
        Some("workshop-resolution") => {
            // The same App and published file the manifest mode resolves, read on a fresh session so the
            // reading does not depend on a long data-plane phase leaving the CM connection idle.
            let flag = arguments.next().ok_or("workshop-resolution mode requires --account")?;
            if flag != "--account" {
                return Err("workshop-resolution mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::WorkshopResolution,
            }
        }
        Some("workshop-details") => {
            // The published-file service read: the first call in this harness that is not PICS.
            let flag = arguments.next().ok_or("workshop-details mode requires --account")?;
            if flag != "--account" {
                return Err("workshop-details mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::PublishedFileDetails,
            }
        }
        Some("workshop-search") => {
            // A bounded text search on a fresh session: the second call in this harness that is not PICS.
            let flag = arguments.next().ok_or("workshop-search mode requires --account")?;
            if flag != "--account" {
                return Err("workshop-search mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::PublishedFileSearch,
            }
        }
        Some("workshop-user-files") => {
            // Lists one account's own Workshop files. The identity is a public SteamID64 the operator names,
            // never a credential, and `type`/`sortmethod` are left to the service's documented defaults.
            let flag = arguments.next().ok_or("workshop-user-files mode requires --account")?;
            if flag != "--account" {
                return Err("workshop-user-files mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            // `--steam-id` is optional: the logon response carries the signed-in account's SteamID, so this
            // only has to be given to read some other account's files.
            let (steam_id, transport) = parse_optional_steam_id(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::PublishedFileUserFiles { steam_id },
            }
        }
        Some("workshop-smoke") => {
            // Every read-only Workshop reading in one session, so one login produces them all.
            let flag = arguments.next().ok_or("workshop-smoke mode requires --account")?;
            if flag != "--account" {
                return Err("workshop-smoke mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            // `--steam-id` is optional here too; the logon response supplies it when it is omitted.
            let (steam_id, transport) = parse_optional_steam_id(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::WorkshopSmoke { steam_id },
            }
        }
        Some("account-identity") => {
            // Reports what Steam said about the account that just signed in: no host input needed.
            let flag = arguments.next().ok_or("account-identity mode requires --account")?;
            if flag != "--account" {
                return Err("account-identity mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::AccountIdentity,
            }
        }
        Some("resolve-content") => {
            let flag = arguments.next().ok_or("resolve-content requires --account")?;
            if flag != "--account" {
                return Err("resolve-content requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let app_flag = arguments.next().ok_or("resolve-content requires --app")?;
            if app_flag != "--app" {
                return Err("resolve-content requires --app <id>".into());
            }
            let app_id = arguments
                .next()
                .ok_or("app id is required")?
                .parse::<u32>()
                .map_err(|_| "app id must be a number")?;
            let depot_flag = arguments.next().ok_or("resolve-content requires --depot")?;
            if depot_flag != "--depot" {
                return Err("resolve-content requires --depot <id>".into());
            }
            let depot_id = arguments
                .next()
                .ok_or("depot id is required")?
                .parse::<u32>()
                .map_err(|_| "depot id must be a number")?;
            // A caller that already holds the item's own manifest names it; without one the App's product info
            // is the fallback, which is the same rule the download family applies. Only that identity lets a
            // parity run reach a Workshop depot, whose product info declares no manifest for itself.
            let next = arguments.next();
            let (manifest_id, transport) = match next {
                Some(flag) if flag == "--manifest" => {
                    let id = arguments
                        .next()
                        .ok_or("--manifest requires an id")?
                        .parse::<u64>()
                        .map_err(|_| "manifest id must be a number")?;
                    if id == 0 {
                        return Err("a supplied manifest id must be non-zero".into());
                    }
                    (Some(id), parse_transport(&mut arguments)?)
                }
                Some(flag) => (
                    None,
                    parse_transport(&mut std::iter::once(flag).chain(arguments))?,
                ),
                None => (None, Transport::Tcp),
            };
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::ResolveContent {
                    app_id,
                    depot_id,
                    manifest_id,
                },
            }
        }
        Some("workshop-content") => {
            // The operational Workshop resolution: the item's details name the consumer App, and the App's
            // product info names the depot and manifest the download family consumes. Only the identity and
            // the stage are printed; no key, token, or URL is read or reported.
            let flag = arguments.next().ok_or("workshop-content requires --account")?;
            if flag != "--account" {
                return Err("workshop-content requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let item_flag = arguments.next().ok_or("workshop-content requires --item")?;
            if item_flag != "--item" {
                return Err("workshop-content requires --item <id>".into());
            }
            let item_id = arguments
                .next()
                .ok_or("Workshop item id is required")?
                .parse::<u64>()
                .map_err(|_| "Workshop item id must be a number")?;
            if item_id == 0 {
                return Err("Workshop item id must be non-zero".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::ResolveWorkshop { item_id },
            }
        }
        Some("depot-key") => {
            let flag = arguments.next().ok_or("depot-key mode requires --account")?;
            if flag != "--account" {
                return Err("depot-key mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::DepotKey,
            }
        }
        Some("packages") => {
            let flag = arguments.next().ok_or("packages mode requires --account")?;
            if flag != "--account" {
                return Err("packages mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::Packages,
            }
        }
        Some("session-liveness") => {
            let flag = arguments
                .next()
                .ok_or("session-liveness mode requires --account")?;
            if flag != "--account" {
                return Err("session-liveness mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::SessionLiveness,
            }
        }
        Some("pics-emesg-probe") => {
            let flag = arguments
                .next()
                .ok_or("pics-emesg-probe mode requires --account")?;
            if flag != "--account" {
                return Err("pics-emesg-probe mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::PicsEmesgProbe,
            }
        }
        Some("pics-diagnose") => {
            let flag = arguments.next().ok_or("pics-diagnose mode requires --account")?;
            if flag != "--account" {
                return Err("pics-diagnose mode requires --account <name>".into());
            }
            let account = arguments.next().ok_or("account name is required")?;
            if account.is_empty() || account.chars().any(char::is_control) {
                return Err("account name is empty or contains control characters".into());
            }
            let transport = parse_transport(&mut arguments)?;
            Mode::Account {
                account,
                transport,
                probe: AccountProbe::PicsDiagnosis,
            }
        }
        Some("workshop") => {
            let app_flag = arguments.next().ok_or("workshop mode requires --app")?;
            if app_flag != "--app" {
                return Err("workshop mode requires --app <id> --item <id>".into());
            }
            let app_id = arguments
                .next()
                .ok_or("app id is required")?
                .parse::<u32>()?;
            let item_flag = arguments.next().ok_or("workshop mode requires --item")?;
            if item_flag != "--item" {
                return Err("workshop mode requires --app <id> --item <id>".into());
            }
            let item_id = arguments
                .next()
                .ok_or("Workshop item id is required")?
                .parse::<u64>()?;
            if app_id == 0 || item_id == 0 || arguments.next().is_some() {
                return Err("workshop ids must be non-zero and no extra arguments are allowed".into());
            }
            Mode::Workshop {
                app_id,
                item_id,
                roots: load_roots(
                    &env::var(ROOTS_ENV).unwrap_or_else(|_| DEFAULT_ROOTS_PATH.to_owned()),
                )?,
            }
        }
        _ => return Err(
            "usage: auth-live (anonymous [--transport tcp|wss] | account --account <name> \
             [--transport tcp|wss] | content --account <name> [--transport tcp|wss] | manifest \
             --account <name> [--transport tcp|wss] | workshop-resolution --account <name> \
             [--transport tcp|wss] | workshop-details --account <name> [--transport tcp|wss] | \
             workshop-search --account <name> [--transport tcp|wss] | workshop-user-files \
             --account <name> [--steam-id <id>] [--transport tcp|wss] | workshop-smoke \
             --account <name> [--steam-id <id>] [--transport tcp|wss] | workshop-content \
             --account <name> --item <id> [--transport tcp|wss] | account-identity \
             --account <name> [--transport tcp|wss] | depot-key --account <name> \
             [--transport tcp|wss] | packages --account <name> [--transport tcp|wss] | session-liveness \
             --account <name> [--transport tcp|wss] | pics-emesg-probe --account <name> \
             [--transport tcp|wss] | pics-diagnose --account <name> [--transport tcp|wss] | workshop \
             --app <id> --item <id> | session-abi-download --account <name> --app <id> \
             --depot <id> --out <dir> [--candidate host:port] [--cdn-proxy host:port] \
             [--cm-proxy host:port [--cm-proxy-auth]] [--transport steam3|websocket] \
             [--destination <relative dir>])"
                .into(),
        ),
    };
    Ok(mode)
}

/// How many logon attempts a transport failure may cost before the run gives up.
const MAX_LOGON_ATTEMPTS: u32 = 3;

/// Whether a logon failure says the connection failed rather than that the credentials were refused.
///
/// Only the former is worth another attempt: repeating a refused password or Guard code would give the same
/// answer and risk the account's logon rate limit.
fn is_transport_session_error(error: &sc_content::SessionError) -> bool {
    matches!(
        error,
        sc_content::SessionError::TransportFailure
            | sc_content::SessionError::NotConnected { .. }
            | sc_content::SessionError::Closed
            | sc_content::SessionError::ReconnectFailure {
                cause: sc_content::ReconnectFailureCause::Transport,
                ..
            }
    )
}

/// Parses an optional `--steam-id <id>`, then the transport, leaving the iterator after both.
fn parse_optional_steam_id(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<(Option<u64>, Transport), Box<dyn std::error::Error>> {
    match arguments.next() {
        Some(flag) if flag == "--steam-id" => {
            let steam_id = arguments
                .next()
                .ok_or("--steam-id requires an id")?
                .parse::<u64>()?;
            if steam_id == 0 {
                return Err("steam id must be non-zero".into());
            }
            Ok((Some(steam_id), parse_transport(arguments)?))
        }
        Some(flag) if flag == "--transport" => match arguments.next().as_deref() {
            Some("tcp") => Ok((None, Transport::Tcp)),
            Some("wss") => Ok((None, Transport::WebSocket)),
            _ => Err("--transport requires tcp or wss".into()),
        },
        Some(argument) => Err(format!("unexpected argument: {argument}").into()),
        None => Ok((None, Transport::Tcp)),
    }
}

fn parse_transport(
    arguments: &mut impl Iterator<Item = String>,
) -> Result<Transport, Box<dyn std::error::Error>> {
    match arguments.next() {
        None => Ok(Transport::Tcp),
        Some(flag) if flag == "--transport" => match arguments.next().as_deref() {
            Some("tcp") => Ok(Transport::Tcp),
            Some("wss") => Ok(Transport::WebSocket),
            _ => Err("--transport requires tcp or wss".into()),
        },
        Some(argument) => Err(format!("unexpected argument: {argument}").into()),
    }
}

fn tcp_config() -> AsyncTcpChannelConfig {
    AsyncTcpChannelConfig {
        connect_timeout: Duration::from_secs(10),
        // A published-file service call can take tens of seconds on its first use for an account, which is not
        // the same thing as a dead connection: ninety seconds of silence is.
        read_timeout: Duration::from_secs(90),
        write_timeout: Duration::from_secs(30),
        max_address_candidates: 8,
    }
}

fn wss_channel(roots: RootCertStore) -> Result<AsyncWssChannel, Box<dyn std::error::Error>> {
    let tls_config = tls_config(roots)?;
    Ok(AsyncWssChannel::new(AsyncWssChannelConfig::new(
        tls_config,
        TcpEnvelopeLimits::default(),
    )?)?)
}

fn tls_config(
    roots: RootCertStore,
) -> Result<AsyncTlsTcpChannelConfig, Box<dyn std::error::Error>> {
    Ok(AsyncTlsTcpChannelConfig::from_root_certificates(
        tcp_config(),
        Duration::from_secs(10),
        roots,
    )?)
}

async fn discover_cm(
    roots: &RootCertStore,
    transport: Transport,
) -> Result<CmDiscovery, Box<dyn std::error::Error>> {
    let directory = fetch_cm_directory(
        0,
        AsyncCmDirectoryConfig::new(tls_config(roots.clone())?, CmDirectoryLimits::default())?,
    )
    .await?;
    println!(
        "SC_ANONYMOUS_CM_DIRECTORY tcp_candidates={} wss_candidates={}",
        directory.candidates(CmTransport::Tcp).len(),
        directory.candidates(CmTransport::WebSocket).len(),
    );
    Ok(directory.into_discovery(transport.kind(), 3)?)
}

async fn run_anonymous<C: AsyncCmChannel>(
    channel: C,
    transport: Transport,
    roots: RootCertStore,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut discovery = discover_cm(&roots, transport).await?;
    let mut client = sc_protocol::AsyncCmClient::new(
        channel,
        CmClientConfig {
            envelope_limits: TcpEnvelopeLimits::default(),
            ..CmClientConfig::default()
        },
    )?;
    let started = std::time::Instant::now();
    for pass in 1..=MAX_LIVE_PASSES {
        let mut logon = None;
        let mut connected_endpoint = None;
        for attempt in 1..=MAX_PROTOCOL_CANDIDATES {
            let connected = tokio::time::timeout(
                PASS_TIMEOUT,
                client.connect_with_discovery(
                    &mut discovery,
                    DiscoveryConnectPolicy {
                        max_attempts: 1,
                        overall_timeout: PASS_TIMEOUT,
                    },
                ),
            )
            .await
            .map_err(|_| "anonymous CM connect timed out")??;
            client.send_client_hello(PROTOCOL_VERSION).await?;
            let endpoint = connected.endpoint().clone();
            match tokio::time::timeout(PASS_TIMEOUT, client.anonymous_logon(PROTOCOL_VERSION)).await
            {
                Ok(Ok(result)) => {
                    connected_endpoint = Some(endpoint);
                    logon = Some(result);
                    break;
                }
                Ok(Err(error)) => {
                    println!(
                        "SC_ANONYMOUS_CM_CANDIDATE_REJECTED pass={pass} attempt={attempt} category=protocol_exchange detail={error}"
                    );
                }
                Err(_) => {
                    println!(
                        "SC_ANONYMOUS_CM_CANDIDATE_REJECTED pass={pass} attempt={attempt} category=protocol_timeout"
                    );
                }
            }
            client.close();
            discovery.record_failure_at(
                &endpoint,
                sc_protocol::DiscoveryFailure::ProtocolRejected,
                std::time::Duration::ZERO,
            )?;
        }
        let logon = logon.ok_or("anonymous CM has no candidate accepting the protocol")?;
        let endpoint = connected_endpoint.ok_or("anonymous CM endpoint was not retained")?;
        println!(
            "SC_ANONYMOUS_CM_PASS pass={pass} endpoint={} eresult={} success={} cell_id={:?} heartbeat_seconds={:?}",
            endpoint.address(),
            logon.eresult,
            logon.is_success(),
            logon.cell_id,
            logon.heartbeat_seconds,
        );
        if !logon.is_success() {
            client.close();
            return Err(format!("anonymous CM logon returned EResult {}", logon.eresult).into());
        }

        client.send_heartbeat(true).await?;
        let messages = tokio::time::timeout(HEARTBEAT_TIMEOUT, client.receive_typed())
            .await
            .map_err(|_| "anonymous CM heartbeat response timed out")??;
        let heartbeat_count = messages
            .iter()
            .filter(|message| matches!(message.routed, sc_protocol::RouteOutcome::Heartbeat { .. }))
            .count();
        println!(
            "SC_ANONYMOUS_CM_HEARTBEAT pass={pass} messages={} heartbeat_responses={heartbeat_count}",
            messages.len(),
        );
        if heartbeat_count == 0 {
            client.close();
            return Err("anonymous CM heartbeat response was not observed".into());
        }

        client.shutdown().await?;
        if pass != MAX_LIVE_PASSES {
            println!("SC_ANONYMOUS_CM_RECONNECT next_pass={}", pass + 1);
        }
    }
    println!(
        "SC_ANONYMOUS_CM_OK passes={MAX_LIVE_PASSES} elapsed_ms={}",
        started.elapsed().as_millis()
    );
    Ok(())
}

#[derive(Debug, Eq, PartialEq)]
struct WorkshopMetadata {
    app_id: u32,
    item_id: u64,
    title_present: bool,
    type_label: Option<String>,
    file_size_bytes: Option<u64>,
    removed: bool,
    incompatible: bool,
    depot_backed: Option<bool>,
}

async fn run_workshop_metadata(
    app_id: u32,
    item_id: u64,
    roots: RootCertStore,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = format!("/sharedfiles/filedetails/?id={item_id}");
    let mut channel = sc_protocol::AsyncTlsTcpChannel::new(tls_config(roots)?)?;
    let endpoint = sc_protocol::CmEndpoint::new("steamcommunity.com", 443, CmTransport::Tcp)?;
    channel.connect(&endpoint).await?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: steamcommunity.com\r\nAccept: text/html\r\nConnection: close\r\nUser-Agent: steam-content-sdk/0.1\r\n\r\n"
    );
    channel.send(request.as_bytes()).await?;
    let (status, location, body) = read_http_body(&mut channel, 2 * 1024 * 1024).await?;
    channel.close();
    if status != 200 {
        return Err(workshop_http_status_error(status, location.is_some()).into());
    }
    let html = String::from_utf8(body).map_err(|_| "Workshop response was not UTF-8")?;
    let metadata = parse_workshop_metadata(&html, app_id, item_id)?;
    println!(
        "SC_WORKSHOP_PUBLIC_METADATA app_id={} item_id={} title_present={} type={:?} file_size_bytes={:?} removed={} incompatible={} depot_backed={:?}",
        metadata.app_id,
        metadata.item_id,
        metadata.title_present,
        metadata.type_label,
        metadata.file_size_bytes,
        metadata.removed,
        metadata.incompatible,
        metadata.depot_backed,
    );
    Ok(())
}

fn workshop_http_status_error(status: u16, location_present: bool) -> String {
    if status == 429 {
        return format!(
            "Workshop public metadata rate limited status=429 retry=false location_present={location_present}"
        );
    }
    format!("Workshop HTTP status={status} location_present={location_present}")
}

async fn read_http_body(
    channel: &mut sc_protocol::AsyncTlsTcpChannel,
    limit: usize,
) -> Result<(u16, Option<String>, Vec<u8>), Box<dyn std::error::Error>> {
    let mut bytes = Vec::new();
    let mut buffer = vec![0_u8; 16 * 1024];
    let mut header_end = None;
    loop {
        let count = channel.receive(&mut buffer).await?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..count]);
        if bytes.len() > limit + 64 * 1024 {
            return Err("Workshop response exceeded bounded HTTP limit".into());
        }
        if header_end.is_none() {
            header_end = bytes.windows(4).position(|window| window == b"\r\n\r\n");
        }
    }
    let end = header_end.ok_or("Workshop HTTP headers were incomplete")? + 4;
    let headers = std::str::from_utf8(&bytes[..end])?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .ok_or("Workshop HTTP status was missing")?
        .parse::<u16>()?;
    let location = headers.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("location")
            .then(|| value.trim().to_owned())
    });
    let body = bytes.get(end..).ok_or("Workshop HTTP body was missing")?;
    if body.len() > limit {
        return Err("Workshop response body exceeded bounded limit".into());
    }
    Ok((status, location, body.to_vec()))
}

fn parse_workshop_metadata(
    html: &str,
    app_id: u32,
    item_id: u64,
) -> Result<WorkshopMetadata, Box<dyn std::error::Error>> {
    let title_present = html.contains("Sunset of the Seven Suns - Deltarune")
        || html.contains("<title>Steam Workshop");
    let type_label = extract_label(html, "Type:");
    let file_size_bytes = extract_file_size(html);
    Ok(WorkshopMetadata {
        app_id,
        item_id,
        title_present,
        type_label,
        file_size_bytes,
        removed: visible_notification(html, "bannedNotification"),
        incompatible: visible_notification(html, "incompatibleNotification"),
        depot_backed: None,
    })
}

fn visible_notification(html: &str, element_id: &str) -> bool {
    let Some(start) = html.find(&format!("id=\"{element_id}\"")) else {
        return false;
    };
    let Some(element_start) = html[..start].rfind('<') else {
        return false;
    };
    let Some(element_end) = html[start..].find('>') else {
        return false;
    };
    let opening_tag = &html[element_start..start + element_end + 1];
    let normalized_style = opening_tag
        .to_ascii_lowercase()
        .chars()
        .filter(|character| !character.is_ascii_whitespace())
        .collect::<String>();
    !normalized_style.contains("display:none")
}

fn extract_label(html: &str, label: &str) -> Option<String> {
    let after = html.split_once(label)?.1;
    let mut value = after.trim_start();
    loop {
        if let Some(rest) = value.strip_prefix("&nbsp;") {
            value = rest.trim_start();
            continue;
        }
        let rest = value.strip_prefix('<')?;
        let tag_end = rest.find('>')?;
        value = rest.get(tag_end + 1..)?.trim_start();
        if !value.starts_with('<') {
            break;
        }
    }
    let value = value.split('<').next()?.trim();
    let value = value
        .strip_prefix("&nbsp;")
        .unwrap_or(value)
        .trim()
        .to_owned();
    (!value.is_empty()).then_some(value)
}

fn extract_file_size(html: &str) -> Option<u64> {
    let start = html.find("File Size")?;
    let bounded = html.get(start..)?.get(..512).unwrap_or(&html[start..]);
    for unit in ["GB", "MB", "KB"] {
        let Some(unit_start) = bounded.find(unit) else {
            continue;
        };
        let number = bounded[..unit_start]
            .trim_end()
            .chars()
            .rev()
            .take_while(|character| character.is_ascii_digit() || matches!(character, '.' | ','))
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>();
        if let Some(bytes) = parse_decimal_size(&number, unit) {
            return Some(bytes);
        }
    }
    None
}

fn parse_decimal_size(number: &str, unit: &str) -> Option<u64> {
    let normalized = number.replace(',', "");
    let (whole, fraction) = normalized.split_once('.').unwrap_or((&normalized, ""));
    let whole = whole.parse::<u64>().ok()?;
    if fraction.len() > 6 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let fraction_value = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()?
    };
    let denominator = 10_u64.checked_pow(u32::try_from(fraction.len()).ok()?)?;
    let multiplier = match unit {
        "KB" => 1_000_u64,
        "MB" => 1_000_000_u64,
        "GB" => 1_000_000_000_u64,
        _ => return None,
    };
    whole
        .checked_mul(multiplier)?
        .checked_add(multiplier.checked_mul(fraction_value)? / denominator)
}

/// Whether a probe's cause names the connection itself rather than the content.
///
/// Only these are retried: an authorization answer, a missing entitlement or a parse failure says something
/// about the request, and re-issuing it would only repeat the answer.
const fn is_transport_cause(cause: Option<AccountContentProbeCause>) -> bool {
    matches!(
        cause,
        Some(
            AccountContentProbeCause::RemoteClosed
                | AccountContentProbeCause::ReadTimeout
                | AccountContentProbeCause::TransportIo
                | AccountContentProbeCause::TransportOther
        )
    )
}

/// Reconnects once after a transport failure and lets the caller re-issue its own request.
///
/// `reconnect` never re-sends an operation, so re-issuing is the caller's decision; this helper is what the
/// engine's contract expects a host to do. It reports the recovery on its own line and returns whether the
/// retry should happen.
async fn recover_connection<
    C: AsyncCmChannel + 'static,
    P: sc_content::AccountPasswordProvider + ?Sized + 'static,
>(
    provider: &AccountSessionProvider<C, P>,
    probe: &str,
    transport_failure: bool,
) -> bool {
    if !transport_failure {
        return false;
    }
    match provider.reconnect().await {
        Ok(outcome) => {
            println!(
                "SC_PROBE_RECOVERY probe={} reconnected=true replayable={} abandoned={}",
                probe, outcome.replayable_requests, outcome.abandoned_requests
            );
            true
        }
        Err(_) => {
            println!("SC_PROBE_RECOVERY probe={probe} reconnected=false");
            false
        }
    }
}

/// Prints the one published-file details receipt: identities, counts and presence flags only.
fn print_published_file_details(receipt: &sc_content::PublishedFileDetailsProbe) {
    println!(
        "SC_WORKSHOP_DETAILS app_id={} published_file_id={} items={} result={} title_present={} file_name_present={} preview_present={} file_size={} creator_app_id={:?} consumer_app_id={:?} visibility={} banned={} subscriptions={} favorited={} time_created={} cause={:?} emsgs={} envelopes={}",
        receipt.app_id,
        receipt.published_file_id,
        receipt.items,
        receipt.result,
        receipt.title_present,
        receipt.file_name_present,
        receipt.preview_present,
        receipt.file_size,
        receipt.creator_app_id,
        receipt.consumer_app_id,
        receipt.visibility,
        receipt.banned,
        receipt.subscriptions,
        receipt.favorited,
        receipt.time_created,
        receipt.cause,
        receipt.counters.decoded_emsgs,
        receipt.counters.completed_envelopes,
    );
}

/// Reports what a service request observed while it waited, when it had to give up.
///
/// This is the record that says whether the peer answered something this client failed to correlate or
/// answered nothing at all, which is the difference between a request-shape problem and a dead service.
fn service_wait_line<C: AsyncCmChannel + 'static>(
    provider: &AccountSessionProvider<C, InMemoryAccountPasswordProvider>,
) -> String {
    let holder = match provider.operation_holder() {
        Some(holder) => format!("holder={} held_ms={}", holder.operation, holder.held_ms),
        None => "holder=none".to_owned(),
    };
    match provider.service_wait_progress().lock() {
        Ok(progress) => {
            format!(
                "method={:?} stage={:?} sent={} waited_ms={} messages={} emsgs={:?} timed_out={}",
                progress.method,
                progress.stage,
                progress.sent,
                progress.waited_ms,
                progress.messages,
                progress.emsg_samples,
                progress.timed_out
            ) + " "
                + &holder
        }
        Err(_) => "unavailable=true".to_owned(),
    }
}

/// Runs one smoke step under a deadline and reports its start and, if it expires, its timeout.
///
/// A published-file call that gets no answer must not leave the whole run hanging, and an operator watching a
/// long-running probe needs to see which step is outstanding.
async fn bounded_step<C, T>(
    name: &str,
    provider: &AccountSessionProvider<C, InMemoryAccountPasswordProvider>,
    future: impl std::future::Future<Output = T>,
) -> Option<T>
where
    C: AsyncCmChannel + 'static,
{
    // A step that is waiting reports what it is waiting on every ten seconds. The progress record lives behind
    // a plain mutex, so reading it cannot block behind the request it describes - which is the whole point,
    // because a stuck request holds the session client for as long as it waits.
    let started = std::time::Instant::now();
    println!("SC_WORKSHOP_STEP step={name} status=start");
    tokio::pin!(future);
    let mut ticker = tokio::time::interval(Duration::from_secs(10));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker.tick().await;
    loop {
        tokio::select! {
            value = &mut future => return Some(value),
            _ = ticker.tick() => {
                let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                println!(
                    "SC_WORKSHOP_STEP step={name} status=waiting elapsed_ms={elapsed_ms} {}",
                    service_wait_line(provider)
                );
            }
            _ = tokio::time::sleep_until(
                tokio::time::Instant::from_std(started) + Duration::from_secs(180)
            ) => {
                println!("SC_WORKSHOP_STEP step={name} status=timeout");
                return None;
            }
        }
    }
}

/// Prints one account's own-files page: counts, identities and flags only.
fn print_user_files(steam_id: u64, response: &sc_protocol::ProtoPublishedFileGetUserFilesResponse) {
    println!(
        "SC_WORKSHOP_USER_FILES steam_id={} app_id=431960 page=1 num_per_page=8 total={} start_index={} items={} first_item_id={:?} first_result={} any_preview={} any_banned={}",
        steam_id,
        response.total,
        response.start_index,
        response.published_file_details.len(),
        response
            .published_file_details
            .first()
            .map(|item| item.published_file_id),
        response
            .published_file_details
            .first()
            .map(|item| item.result)
            .unwrap_or(0),
        response
            .published_file_details
            .iter()
            .any(|item| item.preview_url.is_some()),
        response.published_file_details.iter().any(|item| item.banned),
    );
}

/// Prints the one published-file search receipt: counts, identities and flags only.
fn print_published_file_search(receipt: &sc_content::PublishedFileSearchProbe) {
    println!(
        "SC_WORKSHOP_SEARCH app_id={} query_present={} page={} num_per_page={} total={} items={} first_item_id={:?} first_result={} any_preview={} any_banned={} has_next_cursor={} cause={:?} emsgs={} envelopes={}",
        receipt.app_id,
        receipt.query_present,
        receipt.page,
        receipt.num_per_page,
        receipt.total,
        receipt.items,
        receipt.first_item_id,
        receipt.first_result,
        receipt.any_preview,
        receipt.any_banned,
        receipt.has_next_cursor,
        receipt.cause,
        receipt.counters.decoded_emsgs,
        receipt.counters.completed_envelopes,
    );
}

/// Prints the one Workshop resolution receipt, with no URL, token or request code.
fn print_workshop_resolution(receipt: &sc_content::WorkshopResolutionProbe) {
    println!(
        "SC_WORKSHOP app_id={} published_file_id={} depots={} buffer_bytes={} has_depots={} depot_section_keys={} numeric_depot_keys={} structure_error={:?} facts_error={:?} workshop_depot={:?} published_file_is_depot={} sources=[{}] cause={:?} emsgs={} envelopes={}",
        receipt.app_id,
        receipt.published_file_id,
        receipt.depots,
        receipt.buffer_bytes,
        receipt.has_depots,
        receipt.depot_section_keys,
        receipt.numeric_depot_keys,
        receipt.structure_error,
        receipt.facts_error,
        receipt.workshop_depot,
        receipt.published_file_is_depot,
        receipt.depot_sources.join(" | "),
        receipt.cause,
        receipt.counters.decoded_emsgs,
        receipt.counters.completed_envelopes,
    );
}

async fn run_account<C: AsyncCmChannel + 'static>(
    channel: C,
    account: String,
    transport: Transport,
    roots: RootCertStore,
    probe: AccountProbe,
) -> Result<(), Box<dyn std::error::Error>> {
    let password = read_hidden_secret("Steam password: ")?;
    let discovery = discover_cm(&roots, transport).await?;
    let password_provider = Arc::new(InMemoryAccountPasswordProvider::new(password));
    let provider = Arc::new(AccountSessionProvider::new(
        channel,
        CmClientConfig {
            envelope_limits: TcpEnvelopeLimits::default(),
            ..CmClientConfig::default()
        },
        discovery,
        DiscoveryConnectPolicy {
            // A CM directory lists many nodes and one of them being unreachable is routine, so the run tries
            // several before giving up rather than failing on the first.
            max_attempts: 3,
            overall_timeout: PASS_TIMEOUT,
        },
        AccountSessionConfig {
            protocol_version: PROTOCOL_VERSION,
            event_capacity: 64,
            machine_id: Some(sc_protocol::synthetic_machine_id(b"sc-auth-live-machine")),
            cell_id: Some(211),
            // Heartbeats are host-scheduled by design: nothing ticks inside the provider, so a host that
            // never calls `maintain` leaves an idle connection to be closed by the peer. The interval is what
            // keeps the link warm during a data-plane phase; the timeout is a liveness bound for a peer that
            // has stopped answering, not a deadline for our own download, so it is set well above the longest
            // probe this harness runs. A timeout would make maintenance reconnect mid-probe and reset the
            // counters the receipt reports.
            heartbeat_policy: Some(sc_protocol::AsyncHeartbeatPolicy {
                interval: Duration::from_secs(10),
                timeout: Duration::from_secs(300),
            }),
        },
        password_provider,
    )?);
    let mut events = provider.events();
    // A logon that failed because the connection did can be tried again with the password already in memory;
    // a credential answer cannot, so only transport failures are retried.
    let mut attempt = 1_u32;
    let result = loop {
        match provider
            .login(LoginRequest::Account {
                account_name: account.clone(),
            })
            .await
        {
            Ok(()) => break Ok(()),
            Err(error) => {
                drain_account_events(&mut events);
                println!("SC_AUTH_LIVE_FAILED attempt={attempt} category={error}");
                if !is_transport_session_error(&error) || attempt >= MAX_LOGON_ATTEMPTS {
                    break Err(error);
                }
                attempt = attempt.saturating_add(1);
                println!("SC_AUTH_LIVE_RETRY attempt={attempt}");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    };
    if let Err(error) = result {
        let _ = provider.logout().await;
        drain_account_events(&mut events);
        return Err(
            format!("account authentication failed after {attempt} attempts: {error}").into(),
        );
    }
    if let Some(challenge_id) = drain_account_events(&mut events) {
        let answer = read_hidden_secret("Steam Guard answer (local only): ")?;
        let response = ChallengeResponse::new(challenge_id, answer.expose_secret())?;
        provider.respond_to_challenge(response).await?;
        let _ = drain_account_events(&mut events);
    }
    // Keep the session alive while a probe works: the probes release the session client lock before their data
    // plane runs, so this loop can send a due heartbeat or reconnect during a manifest fetch, a chunk download
    // or a range read. The loop exists for that long data plane, which is the only phase that leaves the socket
    // undriven; a short probe step must not queue behind a maintenance step that holds the session's operation
    // lock, so it runs only for the manifest run. Draining holds the session client for up to the read
    // deadline, which is what a data plane needs and what a CM call the operator waits on must not compete
    // with, so the loop drains only while a data plane is in flight.
    let maintain_session = probe == AccountProbe::Manifest;
    let data_plane_active = Arc::new(AtomicBool::new(false));
    let maintenance_steps = Arc::new(AtomicU64::new(0));
    let heartbeats_sent = Arc::new(AtomicU64::new(0));
    let reconnects = Arc::new(AtomicU64::new(0));
    let pump_reads = Arc::new(AtomicU64::new(0));
    let messages_drained = Arc::new(AtomicU64::new(0));
    let maintenance = if maintain_session {
        let provider = Arc::clone(&provider);
        let steps = Arc::clone(&maintenance_steps);
        let beats = Arc::clone(&heartbeats_sent);
        let reconnections = Arc::clone(&reconnects);
        let reads = Arc::clone(&pump_reads);
        let drained = Arc::clone(&messages_drained);
        let data_plane = Arc::clone(&data_plane_active);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(10));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                steps.fetch_add(1, Ordering::Relaxed);
                // A maintenance step that takes long is reported: it holds the session's operation lock while
                // it runs, so a slow one is what a probe step waits behind.
                let maintain_started = std::time::Instant::now();
                let maintained = provider.maintain(AutoReconnectPolicy::Enabled).await;
                let maintain_ms =
                    u64::try_from(maintain_started.elapsed().as_millis()).unwrap_or(u64::MAX);
                if maintain_ms > 1_000 {
                    println!(
                        "SC_MAINTENANCE_SLOW call=maintain step={} elapsed_ms={maintain_ms}",
                        steps.load(Ordering::Relaxed)
                    );
                }
                match maintained {
                    Ok(SessionMaintenance::HeartbeatSent) => {
                        beats.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(SessionMaintenance::Reconnected { .. }) => {
                        reconnections.fetch_add(1, Ordering::Relaxed);
                    }
                    // Steam ended the session, or the provider could not keep it: stop rather than spin.
                    Ok(SessionMaintenance::SessionEnded { .. }) | Err(_) => break,
                    Ok(_) => {}
                }
                // The heartbeat writes; this reads. A peer closes a connection whose socket is never drained,
                // which is what ended a live manifest run after its data plane - but only a data plane needs
                // this, so a probe step is never left waiting behind a drain.
                if !data_plane.load(Ordering::Relaxed) {
                    continue;
                }
                let pump_started = std::time::Instant::now();
                let pumped = provider.pump().await;
                let pump_ms = u64::try_from(pump_started.elapsed().as_millis()).unwrap_or(u64::MAX);
                if pump_ms > 1_000 {
                    println!("SC_MAINTENANCE_SLOW call=pump elapsed_ms={pump_ms}");
                }
                match pumped {
                    Ok(SessionPump::Read { messages }) => {
                        reads.fetch_add(1, Ordering::Relaxed);
                        drained.fetch_add(u64::from(messages), Ordering::Relaxed);
                    }
                    Ok(SessionPump::Idle) => {}
                    Err(_) => break,
                }
            }
        })
    } else {
        tokio::spawn(async {})
    };

    if probe == AccountProbe::Content {
        let probe = provider
            .probe_app_content(431_960)
            .await
            .map_err(|error| {
                println!(
                    "SC_CONTENT_LIVE_FAILED stage={:?} cause={:?} result={:?} product_info_diagnostics={:?}",
                    error.stage,
                    error.cause,
                    error.result,
                    error.product_info_diagnostics,
                );
                "authenticated content probe failed"
            })?;
        println!(
            "SC_CONTENT_PICS_APP app_id={} app_token_granted={} app_denied={} app_access_tokens={} app_matching_entries={} app_nonzero_tokens={} app_denied_count={} product_apps={} unknown_apps={} response_pending={} change_number={:?} missing_access={:?} app_buffer_bytes={} app_size={:?}",
            probe.app_id,
            probe.app_token_granted,
            probe.app_denied,
            probe.app_access_token_count,
            probe.app_matching_entry_count,
            probe.app_nonzero_token_count,
            probe.app_denied_count,
            probe.product_app_count,
            probe.unknown_app_count,
            probe.response_pending,
            probe.app_change_number,
            probe.app_missing_access,
            probe.app_buffer_bytes,
            probe.app_size,
        );
    }
    if probe == AccountProbe::PicsEmesgProbe {
        // Control, then an empty ProductInfo request, then the control again. An empty request has no
        // body to be wrong, so the middle step answers only one question: is EMsg 8903 served at all?
        let before = provider
            .probe_session_liveness(DIAGNOSIS_TARGET_APP_ID, 1, Duration::ZERO)
            .await
            .map_err(|error| {
                println!(
                    "SC_PICS_EMESG_FAILED stage={:?} cause={:?}",
                    error.stage, error.cause
                );
                "control round failed"
            })?;
        println!(
            "SC_PICS_EMESG step=control_before ok={} cause={:?}",
            before
                .rounds
                .first()
                .map(|round| round.succeeded)
                .unwrap_or(false),
            before.rounds.first().and_then(|round| round.cause),
        );
        let empty = provider.probe_pics_empty_request().await.map_err(|error| {
            println!(
                "SC_PICS_EMESG_FAILED stage={:?} cause={:?}",
                error.stage, error.cause
            );
            "empty ProductInfo request probe failed"
        })?;
        println!(
            "SC_PICS_EMESG step=empty_product_info sent={} cause={:?} result={:?} messages={} other={} correlated={} response_emsg={:?} rounds={} round_cap={} logged_off={} request_completed={} pi_responses={} link_alive_after={} emsgs={} envelopes={} unknown=[{}]",
            empty.send_completed,
            empty.cause,
            empty.result,
            empty.messages,
            empty.other_messages,
            empty.correlated_completions,
            empty.response_emsg,
            empty.rounds,
            empty.round_cap_reached,
            empty.logged_off_seen,
            empty.request_completed,
            empty.product_info_responses_seen,
            empty.link_alive_after,
            empty.counters.decoded_emsgs,
            empty.counters.completed_envelopes,
            format_unknown_shapes(&empty.unknown_shapes, empty.unknown_shape_count),
        );
        let after = provider
            .probe_session_liveness(DIAGNOSIS_TARGET_APP_ID, 1, Duration::ZERO)
            .await
            .map_err(|error| {
                println!(
                    "SC_PICS_EMESG_FAILED stage={:?} cause={:?}",
                    error.stage, error.cause
                );
                "control round after the empty request failed"
            })?;
        println!(
            "SC_PICS_EMESG step=control_after ok={} cause={:?}",
            after
                .rounds
                .first()
                .map(|round| round.succeeded)
                .unwrap_or(false),
            after.rounds.first().and_then(|round| round.cause),
        );
    }
    if probe == AccountProbe::Manifest {
        // The trust roots come from an operator-named bundle; this SDK never selects system roots
        // implicitly. Only the receipt is printed: no URL, token or request code.
        let ca_bundle = std::env::var("SC_CA_BUNDLE")
            .unwrap_or_else(|_| "/etc/ssl/certs/ca-certificates.crt".to_owned());
        // An operator may hand this probe a request code that the pinned reference obtained by naming a
        // local file that holds it. The value stays in the process: it is never printed, logged or sent
        // anywhere else.
        let reference_code = std::env::var("SC_MANIFEST_CODE_FILE")
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| text.trim().parse::<u64>().ok());
        // The same hand-off is available for the CDN token: the file holds the host on its first line and
        // the token on its second, and both stay in this process. It is never printed or logged.
        // A diagnostic may name a local file to receive the exact URL this probe would send, so an
        // independent HTTP implementation can replay it. The file holds the token and never any output.
        let url_out = std::env::var("SC_MANIFEST_URL_OUT")
            .ok()
            .filter(|path| !path.is_empty());
        // An explicit outbound proxy may be configured by the operator. The SDK never reads the
        // environment itself, so the harness parses this and passes the endpoint in.
        let proxy = std::env::var("SC_CDN_PROXY").ok().and_then(|value| {
            let (host, port) = value.trim().rsplit_once(':')?;
            let port = port.parse::<u16>().ok()?;
            (!host.is_empty() && port != 0).then(|| (host.to_owned(), port))
        });
        // One CDN request only, so a run separates "what the request says" from "how many are made".
        let single_attempt = std::env::var("SC_MANIFEST_SINGLE")
            .ok()
            .is_some_and(|value| !value.is_empty() && value != "0");
        let reference_token = std::env::var("SC_MANIFEST_TOKEN_FILE")
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| {
                // The first line is the source id of the node the reference used, which identifies the same
                // node in this SDK's own server list without comparing host strings.
                let mut lines = text.lines();
                let source = lines.next()?.trim().parse::<i32>().ok()?;
                let token = lines.next()?.trim().to_owned();
                (!token.is_empty()).then_some((source, token))
            });
        let overrides = sc_content::ManifestProbeOverrides {
            reference_request_code: reference_code,
            reference_token: reference_token
                .as_ref()
                .map(|(source, token)| (*source, token.as_str())),
            url_out: url_out.as_deref(),
            proxy: proxy.as_ref().map(|(host, port)| (host.as_str(), *port)),
            single_attempt,
        };
        // The depot loop below is the synchronous data plane: while it runs, nothing else drives the socket.
        data_plane_active.store(true, Ordering::Relaxed);
        for depot_id in [431_961_u32, 431_966_u32] {
            // A probe that refuses because the connection ended - the guard reports `Protocol` when the
            // session is no longer authenticated - is reconnected and re-issued once, exactly like a transport
            // failure inside the probe, rather than ending a run that still has depots to read.
            let mut receipt = match provider
                .probe_manifest(431_960, depot_id, &ca_bundle, overrides)
                .await
            {
                Ok(receipt) => receipt,
                Err(error) => {
                    println!(
                        "SC_MANIFEST_FAILED stage={:?} cause={:?} result={:?}",
                        error.stage, error.cause, error.result
                    );
                    if !recover_connection(&provider, "manifest_refused", true).await {
                        continue;
                    }
                    provider
                        .probe_manifest(431_960, depot_id, &ca_bundle, overrides)
                        .await
                        .map_err(|error| {
                            println!(
                                "SC_MANIFEST_FAILED stage={:?} cause={:?} result={:?}",
                                error.stage, error.cause, error.result
                            );
                            "manifest probe failed"
                        })?
                }
            };
            // A transport failure says nothing about this depot's content, so the host reconnects once and
            // re-issues the probe instead of reporting a content reading it never obtained.
            if recover_connection(&provider, "manifest", is_transport_cause(receipt.cause)).await {
                receipt = provider
                    .probe_manifest(431_960, depot_id, &ca_bundle, overrides)
                    .await
                    .map_err(|error| {
                        println!(
                            "SC_MANIFEST_FAILED stage={:?} cause={:?} result={:?}",
                            error.stage, error.cause, error.result
                        );
                        "manifest probe failed"
                    })?;
            }
            println!(
                "SC_MANIFEST app_id={} depot_id={} manifest_id={} received_bytes={} sha256={} files={} chunks={} chunks_with_crc={} chunks_without_crc={} crc_matched={} crc_mismatched={} crc_absent={} crc_missing={} chunks_downloaded={} chunk_bytes={} chunks_not_fetched={} chunk_checksum_verified={} chunk_phase_error={:?} stream_bytes_read={} stream_cache_hits={} stream_cache_misses={} content_events={} signature_bytes={} parse_error={:?} parse_error_shape={:?} plain_http_candidates={} filenames_encrypted={} cdn_error={:?} cdn_status={:?} cdn_failure={:?} token_lengths={:?} token_classes={:?} code_bits={} own_code_bits={} code_source={} token_reference_matches={} token_override_loaded={} proxy_configured={} single_attempt={} attempts=[{}] url_shapes=[{}] addresses_tried={:?} servers=[{}] cause={:?} result={:?} emsgs={} envelopes={}",
                receipt.app_id,
                receipt.depot_id,
                receipt.manifest_id,
                receipt.received_bytes,
                receipt.sha256_hex,
                receipt.files,
                receipt.chunks,
                receipt.chunks_with_crc,
                receipt.chunks_without_crc,
                receipt.crc_matched,
                receipt.crc_mismatched,
                receipt.crc_absent,
                receipt.crc_missing,
                receipt.chunks_downloaded,
                receipt.chunk_bytes,
                receipt.chunks_not_fetched,
                receipt.chunk_checksum_verified,
                receipt.chunk_phase_error,
                receipt.stream_bytes_read,
                receipt.stream_cache_hits,
                receipt.stream_cache_misses,
                receipt.content_events,
                receipt.signature_bytes,
                receipt.parse_error,
                receipt.parse_error_shape,
                receipt.plain_http_candidates,
                receipt.filenames_encrypted,
                receipt.cdn_error,
                receipt.cdn_status,
                receipt.cdn_failure,
                receipt.token_lengths,
                receipt.token_classes,
                receipt.code_bits,
                receipt.own_code_bits,
                receipt.code_source,
                receipt.token_reference_matches,
                receipt.token_override_loaded,
                receipt.proxy_configured,
                single_attempt,
                receipt.attempts.join(" | "),
                receipt.url_shapes.join(" | "),
                receipt.addresses_tried,
                receipt.server_records.join(" | "),
                receipt.cause,
                receipt.result,
                receipt.counters.decoded_emsgs,
                receipt.counters.completed_envelopes,
            );
        }
        data_plane_active.store(false, Ordering::Relaxed);
    }
    if probe == AccountProbe::Manifest {
        // The Workshop reading reuses this session: which depot the App names for its UGC, whether the
        // published file's identity is itself a depot, and where each depot's manifest comes from.
        const WALLPAPER_ENGINE_ITEM: u64 = 1_513_497_429;
        let mut resolution = provider
            .probe_workshop_resolution(431_960, WALLPAPER_ENGINE_ITEM)
            .await;
        if let Ok(receipt) = &resolution {
            if recover_connection(&provider, "workshop", is_transport_cause(receipt.cause)).await {
                resolution = provider
                    .probe_workshop_resolution(431_960, WALLPAPER_ENGINE_ITEM)
                    .await;
            }
        }
        match resolution {
            Ok(receipt) => print_workshop_resolution(&receipt),
            Err(error) => println!(
                "SC_WORKSHOP_FAILED stage={:?} cause={:?} result={:?}",
                error.stage, error.cause, error.result
            ),
        }
    }

    if let AccountProbe::ResolveContent {
        app_id,
        depot_id,
        manifest_id,
    } = probe
    {
        // The operational resolution: app/depot in, a target out. A success prints only the target's shape; a
        // failure prints the core's own redacted line, which carries the CDN's kind and status when the stage
        // was a CDN request. `filter` is the core's redacted word for the candidate filter's fallback: `None`
        // when the filter kept a record or the directory was empty, and a rule name when it excluded every
        // record and the resolution continued on the whole directory. Neither line can carry a URL, a token, a
        // key, or a request code.
        let roots_path = env::var(ROOTS_ENV).unwrap_or_else(|_| DEFAULT_ROOTS_PATH.to_owned());
        let roots = fs::read(&roots_path)?;
        match provider
            .resolve_content_target_with_manifest(app_id, depot_id, manifest_id, &roots)
            .await
        {
            Ok(target) => println!(
                "SC_RESOLVE_CONTENT_OK app={} depot={} files={} chunks={} total_bytes={} candidates={} filter={:?}",
                u64::from(target.identity().app_id),
                u64::from(target.identity().depot_id),
                target.files(),
                target.chunks(),
                target.total_bytes(),
                target.candidate_count(),
                provider.content_server_filter_fallback(),
            ),
            Err(error) => println!(
                "SC_RESOLVE_CONTENT_FAILED stage={} result={:?} diagnostic={} filter={:?}",
                error.stage.as_str(),
                error.result,
                error,
                provider.content_server_filter_fallback(),
            ),
        }
    }

    if let AccountProbe::ResolveWorkshop { item_id } = probe {
        // The operational Workshop resolution: an item id in, a content identity out, through the engine's
        // own seam. Only the identity shape and the failing stage are printed; the call itself never carries
        // a key, a token, or a URL.
        let engine = ContentEngine::new(
            ContentEngineOptions::default()
                .with_session_provider(Arc::clone(&provider) as Arc<dyn SessionProvider>)
                .with_session_workshop_provider(),
        )?;
        engine.start()?;
        match engine
            .resolve_workshop_content(WorkshopId::new(item_id))
            .await
        {
            Ok(identity) => println!(
                "SC_WORKSHOP_CONTENT_OK app={} depot={} manifest={}",
                u64::from(identity.app_id),
                u64::from(identity.depot_id),
                u64::from(identity.manifest_id)
            ),
            Err(error) => println!(
                "SC_WORKSHOP_CONTENT_FAILED stage={} result={:?}",
                error.stage.as_str(),
                error.result
            ),
        }
        let _ = engine.close();
    }

    if let AccountProbe::WorkshopSmoke { steam_id } = probe {
        // Five readings, in the order a caller would meet them: which depot the App names for its UGC, one
        // item's typed details, a typed text search, the account's own files, and the same details read
        // through the composed engine facade a host actually uses. Every step is bounded and reports its own
        // start, so a call that never answers is visible instead of leaving the run silent.
        const WALLPAPER_ENGINE_ITEM: u64 = 1_513_497_429;
        const SYNTHETIC_QUERY: &str = "wallpaper";

        // What Steam said about the account, first: the later steps use it, and reporting it here means one run
        // answers both "which account signed in" and "what does the service see".
        let identity = provider.account_identity().await;
        match &identity {
            Some(identity) => println!(
                "SC_ACCOUNT_IDENTITY steam_id={:?} vanity_url={:?}",
                identity.steam_id, identity.vanity_url
            ),
            None => println!("SC_ACCOUNT_IDENTITY unknown=true"),
        }

        if bounded_step("resolution", &provider, async {
            let mut resolution = provider
                .probe_workshop_resolution(431_960, WALLPAPER_ENGINE_ITEM)
                .await;
            if let Ok(receipt) = &resolution {
                if recover_connection(&provider, "workshop", is_transport_cause(receipt.cause))
                    .await
                {
                    resolution = provider
                        .probe_workshop_resolution(431_960, WALLPAPER_ENGINE_ITEM)
                        .await;
                }
            }
            match resolution {
                Ok(receipt) => print_workshop_resolution(&receipt),
                Err(error) => println!(
                    "SC_WORKSHOP_FAILED stage={:?} cause={:?} result={:?}",
                    error.stage, error.cause, error.result
                ),
            }
        })
        .await
        .is_none()
        {
            // A step that expired left a read in flight, and dropping it closed the link; reconnect so the
            // remaining steps report their own behaviour rather than a connection the deadline took down.
            recover_connection(&provider, "after_timeout", true).await;
        }

        if bounded_step("details", &provider, async {
            // The first published-file call of an account is the one that can take tens of seconds, so its
            // latency is measured and reported rather than inferred from whether it survived a deadline.
            let before = provider.counters().await.decoded_emsgs;
            let started = std::time::Instant::now();
            let details = provider
                .probe_published_file_details(431_960, WALLPAPER_ENGINE_ITEM)
                .await;
            let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let delta = provider
                .counters()
                .await
                .decoded_emsgs
                .saturating_sub(before);
            println!("SC_WORKSHOP_DETAILS_LATENCY elapsed_ms={elapsed_ms} emsgs_delta={delta}");
            println!("SC_SERVICE_WAIT {}", service_wait_line(&provider));
            match details {
                Ok(receipt) => print_published_file_details(&receipt),
                Err(error) => println!(
                    "SC_WORKSHOP_DETAILS_FAILED stage={:?} cause={:?} result={:?}",
                    error.stage, error.cause, error.result
                ),
            }
        })
        .await
        .is_none()
        {
            // A step that expired left a read in flight, and dropping it closed the link; reconnect so the
            // remaining steps report their own behaviour rather than a connection the deadline took down.
            recover_connection(&provider, "after_timeout", true).await;
        }

        if bounded_step("search", &provider, async {
            let mut search = provider
                .probe_published_file_search(431_960, SYNTHETIC_QUERY, 1, 8)
                .await;
            if let Ok(receipt) = &search {
                if recover_connection(
                    &provider,
                    "published_file_search",
                    is_transport_cause(receipt.cause),
                )
                .await
                {
                    search = provider
                        .probe_published_file_search(431_960, SYNTHETIC_QUERY, 1, 8)
                        .await;
                }
            }
            match search {
                Ok(receipt) => print_published_file_search(&receipt),
                Err(error) => println!(
                    "SC_WORKSHOP_SEARCH_FAILED stage={:?} cause={:?} result={:?}",
                    error.stage, error.cause, error.result
                ),
            }
        })
        .await
        .is_none()
        {
            // A step that expired left a read in flight, and dropping it closed the link; reconnect so the
            // remaining steps report their own behaviour rather than a connection the deadline took down.
            recover_connection(&provider, "after_timeout", true).await;
        }

        bounded_step("details_variants", &provider, async {
            // Two request shapes on one connection. A service that never answers times out for both; a shape the
            // service refuses to answer shows up as one succeeding and the other not, and the counter delta says
            // whether anything arrived at all while a shape waited.
            for (label, app_id) in [("with_app_id", Some(431_960_u32)), ("without_app_id", None)] {
                let before = provider.counters().await.decoded_emsgs;
                match tokio::time::timeout(
                    Duration::from_secs(20),
                    provider.read_published_file_details(app_id, &[WALLPAPER_ENGINE_ITEM]),
                )
                .await
                {
                    Ok(Ok(items)) => println!(
                        "SC_WORKSHOP_DETAILS_VARIANT shape={label} outcome=ok items={} first_result={} emsgs_delta={}",
                        items.len(),
                        items.first().map(|item| item.result).unwrap_or(0),
                        provider.counters().await.decoded_emsgs.saturating_sub(before),
                    ),
                    Ok(Err(error)) => println!(
                        "SC_WORKSHOP_DETAILS_VARIANT shape={label} outcome=failed cause={:?} emsgs_delta={}",
                        error.cause,
                        provider.counters().await.decoded_emsgs.saturating_sub(before),
                    ),
                    Err(_) => println!(
                        "SC_WORKSHOP_DETAILS_VARIANT shape={label} outcome=timeout emsgs_delta={}",
                        provider.counters().await.decoded_emsgs.saturating_sub(before),
                    ),
                }
                println!("SC_SERVICE_WAIT {}", service_wait_line(&provider));
                // A read dropped by the deadline closes the link, so the second shape starts fresh.
                recover_connection(&provider, "variant", true).await;
            }
        })
        .await;

        bounded_step("search_without_app_id", &provider, async {
            let request = sc_protocol::ProtoPublishedFileQueryFilesRequest {
                query_type: sc_protocol::QUERY_TYPE_RANKED_BY_TEXT_SEARCH,
                page: 1,
                num_per_page: 8,
                // The probe's own search sends the App filter; this asks the same question without it.
                app_id: 0,
                search_text: Some(SYNTHETIC_QUERY.to_owned()),
                required_tags: Vec::new(),
                excluded_tags: Vec::new(),
                days: None,
                language: None,
                created_range: None,
                tag_groups: Vec::new(),
                match_all_tags: false,
                result_fields: Default::default(),
            };
            let before = provider.counters().await.decoded_emsgs;
            match tokio::time::timeout(
                Duration::from_secs(20),
                provider.search_published_files(request),
            )
            .await
            {
                Ok(Ok(response)) => println!(
                    "SC_WORKSHOP_SEARCH_VARIANT shape=without_app_id outcome=ok total={} items={} emsgs_delta={}",
                    response.total,
                    response.published_file_details.len(),
                    provider.counters().await.decoded_emsgs.saturating_sub(before),
                ),
                Ok(Err(error)) => println!(
                    "SC_WORKSHOP_SEARCH_VARIANT shape=without_app_id outcome=failed cause={:?} emsgs_delta={}",
                    error.cause,
                    provider.counters().await.decoded_emsgs.saturating_sub(before),
                ),
                Err(_) => println!(
                    "SC_WORKSHOP_SEARCH_VARIANT shape=without_app_id outcome=timeout emsgs_delta={}",
                    provider.counters().await.decoded_emsgs.saturating_sub(before),
                ),
            }
        })
        .await;

        if bounded_step("user_files", &provider, async {
            // The account's own files: the SteamID comes from the caller when given, and otherwise from what
            // the CM said about the account that just signed in.
            let resolved_steam_id =
                steam_id.or_else(|| identity.as_ref().and_then(|id| id.steam_id));
            match resolved_steam_id {
                Some(resolved) => match provider
                    .read_published_file_user_files(
                        resolved,
                        431_960,
                        1,
                        8,
                        sc_protocol::ProtoPublishedFileUserFilesType::Published,
                    )
                    .await
                {
                    Ok(response) => print_user_files(resolved, &response),
                    Err(error) => println!(
                        "SC_WORKSHOP_USER_FILES_FAILED stage={:?} cause={:?} result={:?}",
                        error.stage, error.cause, error.result
                    ),
                },
                None => println!(
                    "SC_WORKSHOP_USER_FILES_SKIPPED reason=identity_unknown vanity_url={:?}",
                    identity.as_ref().and_then(|id| id.vanity_url.as_deref())
                ),
            }
        })
        .await
        .is_none()
        {
            // A step that expired left a read in flight, and dropping it closed the link; reconnect so the
            // remaining steps report their own behaviour rather than a connection the deadline took down.
            recover_connection(&provider, "after_timeout", true).await;
        }

        if bounded_step("facade", &provider, async {
            // The composed path: the engine builds the Workshop facade over this same session, so the reading
            // covers what a host would actually call rather than only the provider probe.
            let engine_session: Arc<dyn sc_content::SessionProvider> = provider.clone();
            match sc_content::ContentEngine::new(
                sc_content::ContentEngineOptions::default()
                    .with_session_provider(engine_session)
                    .with_session_workshop_provider(),
            ) {
                Ok(engine) => {
                    if let Err(error) = engine.start() {
                        println!("SC_WORKSHOP_FACADE_FAILED stage=start error={error:?}");
                    } else {
                        let workshop = engine.workshop();
                        match workshop
                            .details(sc_content::WorkshopId::new(WALLPAPER_ENGINE_ITEM))
                            .await
                        {
                            Ok(detail) => println!(
                                "SC_WORKSHOP_FACADE item_id={} title_present={} app_id_present={} content_type_present={} tags_present={} subscriptions_present={} favorites_present={} file_size_present={} visibility_present={} source={:?} degraded={}",
                                detail.value.summary.id.get(),
                                !matches!(
                                    detail.value.summary.title,
                                    sc_content::Field::Unknown { .. }
                                ),
                                !matches!(
                                    detail.value.summary.app_id,
                                    sc_content::Field::Unknown { .. }
                                ),
                                !matches!(
                                    detail.value.summary.content_type,
                                    sc_content::Field::Unknown { .. }
                                ),
                                !matches!(
                                    detail.value.summary.tags,
                                    sc_content::Field::Unknown { .. }
                                ),
                                !matches!(
                                    detail.value.summary.subscriptions,
                                    sc_content::Field::Unknown { .. }
                                ),
                                !matches!(
                                    detail.value.summary.favorites,
                                    sc_content::Field::Unknown { .. }
                                ),
                                !matches!(
                                    detail.value.file_size,
                                    sc_content::Field::Unknown { .. }
                                ),
                                !matches!(
                                    detail.value.visibility,
                                    sc_content::Field::Unknown { .. }
                                ),
                                detail.report.source,
                                detail.report.degraded.len(),
                            ),
                            Err(error) => {
                                println!("SC_WORKSHOP_FACADE_FAILED stage=details error={error:?}")
                            }
                        }
                    }
                }
                Err(error) => println!("SC_WORKSHOP_FACADE_FAILED stage=construct error={error:?}"),
            }
        })
        .await
        .is_none()
        {
            // A step that expired left a read in flight, and dropping it closed the link; reconnect so the
            // remaining steps report their own behaviour rather than a connection the deadline took down.
            recover_connection(&provider, "after_timeout", true).await;
        }
    }

    if probe == AccountProbe::PublishedFileDetails {
        // One published-file read on a session that has done nothing else, so a failure says something about
        // this call rather than about a connection that has been idle through a data plane.
        const WALLPAPER_ENGINE_ITEM: u64 = 1_513_497_429;
        let mut details = provider
            .probe_published_file_details(431_960, WALLPAPER_ENGINE_ITEM)
            .await;
        if let Ok(receipt) = &details {
            if recover_connection(
                &provider,
                "published_file_details",
                is_transport_cause(receipt.cause),
            )
            .await
            {
                details = provider
                    .probe_published_file_details(431_960, WALLPAPER_ENGINE_ITEM)
                    .await;
            }
        }
        match details {
            Ok(receipt) => print_published_file_details(&receipt),
            Err(error) => println!(
                "SC_WORKSHOP_DETAILS_FAILED stage={:?} cause={:?} result={:?}",
                error.stage, error.cause, error.result
            ),
        }
    }

    if probe == AccountProbe::PublishedFileSearch {
        // A fixed synthetic query, so the request is not empty while the receipt still never carries it.
        const SYNTHETIC_QUERY: &str = "wallpaper";
        let mut search = provider
            .probe_published_file_search(431_960, SYNTHETIC_QUERY, 1, 8)
            .await;
        if let Ok(receipt) = &search {
            if recover_connection(
                &provider,
                "published_file_search",
                is_transport_cause(receipt.cause),
            )
            .await
            {
                search = provider
                    .probe_published_file_search(431_960, SYNTHETIC_QUERY, 1, 8)
                    .await;
            }
        }
        match search {
            Ok(receipt) => print_published_file_search(&receipt),
            Err(error) => println!(
                "SC_WORKSHOP_SEARCH_FAILED stage={:?} cause={:?} result={:?}",
                error.stage, error.cause, error.result
            ),
        }
    }

    if let AccountProbe::PublishedFileUserFiles { steam_id } = probe {
        // One read on a session that has done nothing else, so a failure reports on this call rather than on a
        // connection that sat idle; the typed read has no receipt to inspect for a transport cause.
        let identity = provider.account_identity().await;
        let resolved = steam_id.or_else(|| identity.as_ref().and_then(|id| id.steam_id));
        match resolved {
            Some(resolved) => match provider
                .read_published_file_user_files(
                    resolved,
                    431_960,
                    1,
                    8,
                    sc_protocol::ProtoPublishedFileUserFilesType::Published,
                )
                .await
            {
                Ok(response) => print_user_files(resolved, &response),
                Err(error) => println!(
                    "SC_WORKSHOP_USER_FILES_FAILED stage={:?} cause={:?} result={:?}",
                    error.stage, error.cause, error.result
                ),
            },
            None => println!(
                "SC_WORKSHOP_USER_FILES_SKIPPED reason=identity_unknown vanity_url={:?}",
                identity.as_ref().and_then(|id| id.vanity_url.as_deref())
            ),
        }
    }

    if probe == AccountProbe::WorkshopResolution {
        // One CM read on a session that has done nothing else, which is what makes this reading independent
        // of the data plane: the App's AppInfo and the depot it names for its UGC.
        const WALLPAPER_ENGINE_ITEM: u64 = 1_513_497_429;
        let mut resolution = provider
            .probe_workshop_resolution(431_960, WALLPAPER_ENGINE_ITEM)
            .await;
        if let Ok(receipt) = &resolution {
            if recover_connection(&provider, "workshop", is_transport_cause(receipt.cause)).await {
                resolution = provider
                    .probe_workshop_resolution(431_960, WALLPAPER_ENGINE_ITEM)
                    .await;
            }
        }
        match resolution {
            Ok(receipt) => print_workshop_resolution(&receipt),
            Err(error) => println!(
                "SC_WORKSHOP_FAILED stage={:?} cause={:?} result={:?}",
                error.stage, error.cause, error.result
            ),
        }
    }

    if probe == AccountProbe::DepotKey {
        // The WallHub target App and the two depots its product-info document declared.
        for depot_id in [431_961_u32, 431_966_u32] {
            let report = provider
                .probe_depot_key(431_960, depot_id)
                .await
                .map_err(|error| {
                    println!(
                        "SC_DEPOT_KEY_FAILED stage={:?} cause={:?} result={:?}",
                        error.stage, error.cause, error.result
                    );
                    "depot key probe failed"
                })?;
            let access = provider
                .probe_manifest_access(report.app_id, depot_id)
                .await
                .map_err(|error| {
                    println!(
                        "SC_MANIFEST_ACCESS_FAILED stage={:?} cause={:?} result={:?}",
                        error.stage, error.cause, error.result
                    );
                    "manifest access probe failed"
                })?;
            println!(
                "SC_MANIFEST_ACCESS app_id={} depot_id={} manifest_id={} request_code_granted={} servers={} host_available={} cdn_token_granted={} token_expiry={} cause={:?} result={:?}",
                access.app_id,
                access.depot_id,
                access.manifest_id,
                access.request_code_granted,
                access.servers_seen,
                access.host_available,
                access.cdn_token_granted,
                access.cdn_token_expiry,
                access.cause,
                access.result,
            );
            println!(
                "SC_DEPOT_KEY app_id={} depot_id={} granted={} key_bytes={} cause={:?} result={:?} emsgs={} envelopes={}",
                report.app_id,
                report.depot_id,
                report.granted,
                report.key_bytes,
                report.cause,
                report.result,
                report.counters.decoded_emsgs,
                report.counters.completed_envelopes,
            );
        }
    }
    if probe == AccountProbe::Packages {
        let report = provider
            .probe_license_package_depots()
            .await
            .map_err(|error| {
                println!(
                    "SC_PACKAGES_LIVE_FAILED stage={:?} cause={:?} result={:?}",
                    error.stage, error.cause, error.result
                );
                "license package probe failed"
            })?;
        if let Some(cause) = report.cause {
            let top = report
                .top_emsgs
                .iter()
                .take(usize::from(report.top_emsg_count))
                .map(|(emsg, count)| format!("{emsg}:{count}"))
                .collect::<Vec<_>>()
                .join(",");
            println!(
                "SC_PACKAGES_LIVE ok=false cause={:?} result={:?} licenses={} packages={} emsgs={} envelopes={} logged_off={} top_emsgs=[{}] unknown=[{}]",
                cause,
                report.result,
                report.license_count,
                report.package_count,
                report.counters.decoded_emsgs,
                report.counters.completed_envelopes,
                report.logged_off_seen,
                top,
                format_unknown_shapes(&report.unknown_shapes, report.unknown_shape_count),
            );
        } else {
            let pairs = report
                .depot_package_ids
                .iter()
                .zip(report.depot_ids.iter())
                .map(|(package, depot)| format!("{package}:{depot}"))
                .collect::<Vec<_>>()
                .join(",");
            println!(
            "SC_PACKAGES_LIVE licenses={} packages={} requested={} returned={} buffers={} buffer_bytes={} depotids_sections={} missing_access={} depot_count={} package_depot=[{}] emsgs={} envelopes={}",
            report.license_count,
            report.package_count,
            report.requested_packages,
            report.returned_packages,
            report.buffers_read,
            report.buffer_bytes,
            report.depotids_sections,
            report.missing_access_packages,
            report.depot_ids.len(),
            pairs,
            report.counters.decoded_emsgs,
            report.counters.completed_envelopes,
        );
        }
    }
    if probe == AccountProbe::SessionLiveness {
        // Deliberately sends no ProductInfo request: it answers whether the connection dies on its own.
        let report = provider
            .probe_session_liveness(
                DIAGNOSIS_TARGET_APP_ID,
                SESSION_LIVENESS_ROUNDS,
                SESSION_LIVENESS_INTERVAL,
            )
            .await
            .map_err(|error| {
                println!(
                    "SC_SESSION_LIVENESS_FAILED stage={:?} cause={:?} result={:?}",
                    error.stage, error.cause, error.result
                );
                "session liveness probe failed"
            })?;
        for round in &report.rounds {
            let top = round
                .top_emsgs
                .iter()
                .take(usize::from(round.top_emsg_count))
                .map(|(emsg, count)| format!("{emsg}:{count}"))
                .collect::<Vec<_>>()
                .join(",");
            println!(
                "SC_SESSION_LIVENESS elapsed_ms={} connected={} ok={} cause={:?} result={:?} rx_bytes={} envelopes={} emsgs={} pi_responses={} logged_off={} logged_off_result={:?} top_emsgs=[{}] unknown=[{}]",
                round.elapsed_ms,
                round.connected,
                round.succeeded,
                round.cause,
                round.result,
                round.counters.received_bytes,
                round.counters.completed_envelopes,
                round.counters.decoded_emsgs,
                round.product_info_responses_seen,
                round.logged_off_seen,
                round.logged_off_result,
                top,
                format_unknown_shapes(&round.unknown_shapes, round.unknown_shape_count),
            );
        }
        println!(
            "SC_SESSION_LIVENESS_SUMMARY rounds={} stopped_early={} final_state={:?}",
            report.rounds.len(),
            report.stopped_early,
            report.final_state
        );
    }
    if probe == AccountProbe::PicsDiagnosis {
        let diagnosis = provider
            .diagnose_pics_product_info(DIAGNOSIS_TARGET_APP_ID, DIAGNOSIS_PUBLIC_APP_ID)
            .await
            .map_err(|error| {
                println!(
                    "SC_PICS_DIAG_FAILED stage={:?} cause={:?} result={:?} product_info_diagnostics={:?}",
                    error.stage, error.cause, error.result, error.product_info_diagnostics,
                );
                "PICS diagnosis sequence failed"
            })?;
        println!(
            "SC_PICS_DIAG_BEGIN target_app={} known_public_app={} steps={}",
            diagnosis.target_app_id,
            diagnosis.known_public_app_id,
            diagnosis.steps.len(),
        );
        for step in &diagnosis.steps {
            let top = step
                .top_emsgs
                .iter()
                .take(usize::from(step.top_emsg_count))
                .map(|(emsg, count)| format!("{emsg}:{count}"))
                .collect::<Vec<_>>()
                .join(",");
            println!(
                "SC_PICS_DIAG step={} app_id={} ok={} cause={:?} result={:?} pages={:?} pending={:?} app_entries={} app_entry_carried_access={} buffer_bytes={} product_nodes={} product_depth={} product_depots={} product_has_depots={} depot_keys={} depot_keys_numeric={} sample_depot_keys=[{}] manifests=[{}] missing_access={:?} product_names=[{}] product_error={:?} format={} rx_bytes={} envelopes={} emsgs={} channel_rx={:?} last_stage={:?} pi_responses={} logged_off={} top_emsgs=[{}] unknown=[{}]",
                step.kind.as_str(),
                step.app_id,
                step.succeeded,
                step.cause,
                step.result,
                step.pages_received,
                step.response_pending,
                step.app_entries,
                step.app_entry_carried_access,
                step.app_buffer_bytes,
                step.app_product_nodes,
                step.app_product_depth,
                step.app_product_depots,
                step.app_product_has_depots,
                step.app_product_depot_section_keys,
                step.app_product_depot_section_numeric_keys,
                step.app_product_sample_depot_keys.join(","),
                step.app_product_manifests.join(","),
                step.app_missing_access,
                step.app_product_names.join(","),
                step.app_product_error,
                match step.app_product_fingerprint.as_ref() {
                    Some(value) => format!(
                        "first_byte={} failed_at={} type_at_failure={:?} proto_tags={:?} text_failed_at={} text_byte={:?} text_tokens={}",
                        value.first_byte, value.bkv_failed_at, value.bkv_type_at_failure,
                        value.proto_tags, value.text_failed_at, value.text_byte_at_failure,
                        value.text_tokens_read
                    ),
                    None => "none".to_owned(),
                },
                step.counters.received_bytes,
                step.counters.completed_envelopes,
                step.counters.decoded_emsgs,
                step.counters.channel_bytes_received,
                step.counters.last_failure_stage,
                step.product_info_responses_seen,
                step.logged_off_seen,
                top,
                format_unknown_shapes(&step.unknown_shapes, step.unknown_shape_count),
            );
        }
    }
    if let Some(metrics) = provider.metrics() {
        println!(
            "SC_SESSION_METRICS state={:?} counters={:?}",
            metrics.state, metrics.counters
        );
    }
    maintenance.abort();
    println!(
        "SC_SESSION_MAINTENANCE steps={} heartbeats={} reconnects={} pump_reads={} messages_drained={}",
        maintenance_steps.load(Ordering::Relaxed),
        heartbeats_sent.load(Ordering::Relaxed),
        reconnects.load(Ordering::Relaxed),
        pump_reads.load(Ordering::Relaxed),
        messages_drained.load(Ordering::Relaxed),
    );
    let logout_result = provider.logout().await;
    logout_result.map_err(|_| "account logout failed")?;
    println!("SC_AUTH_LIVE_OK logged_out=true probe={}", probe.as_str());
    Ok(())
}

/// Formats the bounded unmodelled-message shapes as `emsg:count/len/{fields}`.
fn format_unknown_shapes(shapes: &[sc_protocol::UnknownMessageShape], count: u8) -> String {
    shapes
        .iter()
        .take(usize::from(count))
        .map(|shape| {
            let fields = shape
                .field_numbers
                .iter()
                .take(usize::from(shape.field_count))
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(".");
            format!(
                "{}:{}/{}B/{{{}}}",
                shape.emsg, shape.count, shape.body_len, fields
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn drain_account_events(events: &mut sc_runtime::EventReceiver<SessionEvent>) -> Option<String> {
    let mut challenge_id = None;
    while let Ok(event) = events.try_recv() {
        match event {
            SessionEvent::AuthenticationChallenge(challenge) => {
                let (kind, id) = match challenge {
                    sc_session::AuthenticationChallenge::Email { challenge_id } => {
                        ("email", challenge_id)
                    }
                    sc_session::AuthenticationChallenge::Mobile { challenge_id } => {
                        ("mobile", challenge_id)
                    }
                    sc_session::AuthenticationChallenge::DeviceConfirmation { challenge_id } => {
                        ("device_confirmation", challenge_id)
                    }
                    sc_session::AuthenticationChallenge::Qr { challenge_id, .. } => {
                        ("qr", challenge_id)
                    }
                };
                println!("SC_AUTH_LIVE_CHALLENGE type={kind}");
                challenge_id = Some(id);
            }
            SessionEvent::StateChanged(state) => println!("SC_AUTH_LIVE_STATE state={state:?}"),
            _ => {}
        }
    }
    challenge_id
}

fn read_hidden_secret(prompt: &str) -> Result<SecretText, Box<dyn std::error::Error>> {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return Err("secret input requires an interactive terminal".into());
    }
    let _echo_guard = TerminalEchoGuard::disable()?;
    eprint!("{prompt}");
    io::stderr().flush()?;
    let mut value = String::new();
    let input = io::stdin();
    input.read_line(&mut value)?;
    eprintln!();
    while matches!(value.as_bytes().last(), Some(b'\n' | b'\r')) {
        value.pop();
    }
    if value.is_empty() {
        return Err("secret input is empty".into());
    }
    Ok(SecretText::new(value))
}

/// Disables console echo for exactly one secret read, and restores it on drop.
///
/// Unix asks `stty`; Windows has no `stty`, so it clears `ENABLE_ECHO_INPUT` through the console API.
/// The Win32 declarations are written out rather than pulling in a windows binding crate: this is the
/// only Windows API the harness needs, and dependencies carry a supply-chain review here.
#[cfg(unix)]
struct TerminalEchoGuard;

#[cfg(unix)]
impl TerminalEchoGuard {
    fn disable() -> Result<Self, Box<dyn std::error::Error>> {
        let status = Command::new("stty").arg("-echo").status()?;
        if !status.success() {
            return Err("failed to disable terminal echo".into());
        }
        Ok(Self)
    }
}

#[cfg(unix)]
impl Drop for TerminalEchoGuard {
    fn drop(&mut self) {
        let _ = Command::new("stty").arg("echo").status();
    }
}

#[cfg(windows)]
mod console_echo {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(kind: u32) -> *mut c_void;
        fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
    }

    /// `STD_INPUT_HANDLE`, as the Win32 header defines it.
    const STD_INPUT_HANDLE: u32 = -10_i32 as u32;
    /// `ENABLE_ECHO_INPUT`: the bit a typed secret must not have set.
    const ENABLE_ECHO_INPUT: u32 = 0x0004;

    pub struct Guard {
        handle: *mut c_void,
        original: u32,
    }

    pub fn disable() -> Result<Guard, Box<dyn std::error::Error>> {
        // SAFETY: the two calls take the standard input handle the process already owns and a mode word
        // they write only on success; nothing is dereferenced by this code.
        unsafe {
            let handle = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode = 0_u32;
            if handle.is_null() || GetConsoleMode(handle, &mut mode) == 0 {
                return Err(
                    "this console has no readable input mode; run the harness in a terminal".into(),
                );
            }
            if SetConsoleMode(handle, mode & !ENABLE_ECHO_INPUT) == 0 {
                return Err("failed to disable terminal echo".into());
            }
            Ok(Guard {
                handle,
                original: mode,
            })
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: the same handle the guard disabled echo on, with the mode it read.
            unsafe {
                let _ = SetConsoleMode(self.handle, self.original);
            }
        }
    }
}

#[cfg(windows)]
type TerminalEchoGuard = console_echo::Guard;

#[cfg(windows)]
impl TerminalEchoGuard {
    fn disable() -> Result<Self, Box<dyn std::error::Error>> {
        console_echo::disable()
    }
}

/// Builds the versioned settings the ABI expects for a session mode.
fn abi_settings(
    trust_roots_pem: &[u8],
    session_mode: u32,
    event_capacity: u32,
) -> ScEngineSettings {
    abi_settings_with_transport(trust_roots_pem, session_mode, event_capacity, 0)
}

/// [`abi_settings`] with an explicit transport, so a probe can name the channel it uses.
fn abi_settings_with_transport(
    trust_roots_pem: &[u8],
    session_mode: u32,
    event_capacity: u32,
    transport: u32,
) -> ScEngineSettings {
    ScEngineSettings {
        struct_size: std::mem::size_of::<ScEngineSettings>() as u32,
        event_capacity,
        trust_roots_pem: trust_roots_pem.as_ptr(),
        trust_roots_length: trust_roots_pem.len(),
        session_mode,
        transport,
        protocol_version: 0,
        connect_attempts: 0,
        connect_timeout_ms: 0,
        read_timeout_ms: 0,
        write_timeout_ms: 0,
        handshake_timeout_ms: 0,
        reserved0: 0,
        reserved1: 0,
        cm_candidates: std::ptr::null(),
        cm_candidates_length: 0,
        storage_root: std::ptr::null(),
        storage_root_length: 0,
        cdn_proxy: std::ptr::null(),
        cdn_proxy_length: 0,
        cm_proxy: std::ptr::null(),
        cm_proxy_length: 0,
        cm_proxy_authorization: std::ptr::null(),
        cm_proxy_authorization_length: 0,
        device_seed: HARNESS_DEVICE_SEED.as_ptr(),
        device_seed_length: HARNESS_DEVICE_SEED.len(),
        cdn_proxy_authorization: std::ptr::null(),
        cdn_proxy_authorization_length: 0,
    }
}

/// Creates an engine through the ABI and reports the negotiated masks.
unsafe fn abi_open_engine(
    trust_roots_pem: &[u8],
    session_mode: u32,
) -> Result<(u64, u64, u64), Box<dyn std::error::Error>> {
    abi_open_engine_with_transport(trust_roots_pem, session_mode, 0)
}

/// [`abi_open_engine`] with an explicit transport, so a probe can name the channel it uses.
unsafe fn abi_open_engine_with_transport(
    trust_roots_pem: &[u8],
    session_mode: u32,
    transport: u32,
) -> Result<(u64, u64, u64), Box<dyn std::error::Error>> {
    let settings = abi_settings_with_transport(trust_roots_pem, session_mode, 64, transport);
    let mut engine = 0_u64;
    let status = sc_content_ffi::sc_engine_create_with_settings(&settings, &mut engine);
    if status != ScStatus::Ok {
        return Err(format!(
            "engine creation failed: {status:?} ({})",
            abi_library_error()
        )
        .into());
    }
    let mut info = ScEngineInfo {
        struct_size: std::mem::size_of::<ScEngineInfo>() as u32,
        ..ScEngineInfo::default()
    };
    let status = sc_content_ffi::sc_engine_get_info(engine, &mut info);
    if status != ScStatus::Ok {
        return Err(format!("engine info failed: {status:?} ({})", abi_library_error()).into());
    }
    let mut session = 0_u64;
    let status = sc_content_ffi::sc_session_create(engine, &mut session);
    if status != ScStatus::Ok {
        return Err(format!(
            "session creation failed: {status:?} ({})",
            abi_library_error()
        )
        .into());
    }
    let mut capabilities = ScSessionCapabilities {
        struct_size: std::mem::size_of::<ScSessionCapabilities>() as u32,
        ..ScSessionCapabilities::default()
    };
    let status = sc_content_ffi::sc_session_get_capabilities(session, &mut capabilities);
    if status != ScStatus::Ok {
        return Err(format!(
            "session capabilities failed: {status:?} ({})",
            abi_library_error()
        )
        .into());
    }
    println!(
        "SC_SESSION_ABI_ENGINE session_capability={} engine_state={} available={:#x} known={:#x}",
        (info.capabilities & (1 << 2)) != 0,
        info.engine_state,
        capabilities.available,
        capabilities.known,
    );
    Ok((engine, session, capabilities.available))
}

/// Reads the library's redacted last-error message.
///
/// Every ABI failure sets one, and a bare status word says nothing about which argument was refused -
/// this is what turns `InvalidArgument` into a diagnosis.
fn abi_library_error() -> String {
    let mut length = 0_usize;
    // A zero-capacity, null-buffer call is the sizing pass. It answers with the required length and
    // reports `InvalidArgument`, because it copied nothing - not `BufferTooSmall`.
    let status =
        unsafe { sc_content_ffi::sc_last_error_message(std::ptr::null_mut(), 0, &mut length) };
    if status != ScStatus::InvalidArgument && status != ScStatus::Ok {
        return String::new();
    }
    if length == 0 {
        return String::new();
    }
    let mut buffer = vec![0_u8; length];
    let mut written = 0_usize;
    let status = unsafe {
        sc_content_ffi::sc_last_error_message(buffer.as_mut_ptr(), buffer.len(), &mut written)
    };
    if status != ScStatus::Ok {
        return String::new();
    }
    buffer.truncate(written.min(length));
    String::from_utf8_lossy(&buffer).into_owned()
}

fn abi_last_error(session: u64) -> String {
    let mut buffer = vec![0_u8; 512];
    let mut length = 0_usize;
    let status = unsafe {
        sc_content_ffi::sc_session_last_error(
            session,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut length,
        )
    };
    if status != ScStatus::Ok {
        return String::new();
    }
    buffer.truncate(length);
    String::from_utf8_lossy(&buffer).into_owned()
}

/// Pumps session events until the state becomes `wanted`, honouring challenges through `on_challenge`.
fn abi_wait_for_state<F>(
    session: u64,
    wanted: u64,
    deadline: std::time::Instant,
    mut on_challenge: F,
) -> Result<(), Box<dyn std::error::Error>>
where
    F: FnMut(u32) -> Result<(), Box<dyn std::error::Error>>,
{
    while std::time::Instant::now() < deadline {
        let mut event = ScSessionEvent {
            struct_size: std::mem::size_of::<ScSessionEvent>() as u32,
            ..ScSessionEvent::default()
        };
        match unsafe { sc_content_ffi::sc_session_poll_event(session, &mut event, 50) } {
            ScStatus::Ok => match event.kind {
                1 if event.value == wanted => return Ok(()),
                1 => {}
                3 => on_challenge(event.value as u32)?,
                6 => {
                    return Err(format!(
                        "session command failed ordinal={} diagnostic={}",
                        event.value,
                        abi_last_error(session)
                    )
                    .into())
                }
                _ => {}
            },
            ScStatus::NoEvent => {}
            other => return Err(format!("session poll failed: {other:?}").into()),
        }
    }
    Err(format!(
        "session never reached state {wanted}; diagnostic={}",
        abi_last_error(session)
    )
    .into())
}

/// Reads the pending challenge identifier through the ABI.
fn abi_challenge_id(session: u64) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut challenge = ScSessionChallenge {
        struct_size: std::mem::size_of::<ScSessionChallenge>() as u32,
        ..ScSessionChallenge::default()
    };
    let status = unsafe { sc_content_ffi::sc_session_get_challenge(session, &mut challenge) };
    if status != ScStatus::Ok {
        return Err(format!("challenge read failed: {status:?}").into());
    }
    let mut id = vec![0_u8; challenge.id_length as usize];
    let mut length = 0_usize;
    let status = unsafe {
        sc_content_ffi::sc_session_challenge_text(
            session,
            sc_content_ffi::challenge_field::ID,
            id.as_mut_ptr(),
            id.len(),
            &mut length,
        )
    };
    if status != ScStatus::Ok {
        return Err(format!("challenge text failed: {status:?}").into());
    }
    id.truncate(length);
    Ok(id)
}

/// Proves a host-supplied CM route: discovery is skipped, the route is the whole candidate set.
///
/// The route is taken from the real directory in the same run, so the reading exercises the override path
/// without printing any endpoint.
async fn run_session_abi_route(
    transport: Transport,
    roots_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let trust_roots_pem = fs::read(roots_path)?;
    let roots = load_roots(roots_path)?;
    let directory = fetch_cm_directory(
        0,
        AsyncCmDirectoryConfig::new(tls_config(roots.clone())?, CmDirectoryLimits::default())?,
    )
    .await?;
    let candidate = directory
        .candidates(transport.kind())
        .first()
        .ok_or("the directory returned no candidate for this transport")?;
    let route = format!(
        "{}:{}",
        candidate.endpoint().host(),
        candidate.endpoint().port()
    );
    let mut settings = abi_settings(&trust_roots_pem, 1, 64);
    settings.cm_candidates = route.as_ptr();
    settings.cm_candidates_length = route.len();
    let mut engine = 0_u64;
    let status = unsafe { sc_content_ffi::sc_engine_create_with_settings(&settings, &mut engine) };
    if status != ScStatus::Ok {
        return Err(format!("engine creation on the host route failed: {status:?}").into());
    }
    let started = std::time::Instant::now();
    let mut session = 0_u64;
    let status = unsafe { sc_content_ffi::sc_session_create(engine, &mut session) };
    if status != ScStatus::Ok {
        return Err(format!("session creation failed: {status:?}").into());
    }
    let status = unsafe { sc_content_ffi::sc_session_begin_anonymous_logon(session) };
    if status != ScStatus::Ok {
        return Err(format!("anonymous logon did not start: {status:?}").into());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    abi_wait_for_state(session, 4, deadline, |_| Ok(()))?;
    println!(
        "SC_SESSION_ABI_ROUTE_OK state=authenticated candidates=1 elapsed_ms={}",
        started.elapsed().as_millis()
    );
    let _ = unsafe { sc_content_ffi::sc_session_release(session) };
    let _ = unsafe { sc_content_ffi::sc_engine_release(engine) };
    Ok(())
}

/// Proves the session family through the exported C ABI, credential-free.
async fn run_session_abi_anonymous(roots_path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let trust_roots_pem = fs::read(roots_path)?;
    let started = std::time::Instant::now();
    let (engine, session, available) = unsafe { abi_open_engine(&trust_roots_pem, 1)? };
    if available & (1 << 2) == 0 {
        return Err("the anonymous engine does not advertise anonymous login".into());
    }
    let status = unsafe { sc_content_ffi::sc_session_begin_anonymous_logon(session) };
    if status != ScStatus::Ok {
        return Err(format!("anonymous logon did not start: {status:?}").into());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    abi_wait_for_state(session, 4, deadline, |_| Ok(()))?;
    println!(
        "SC_SESSION_ABI_ANONYMOUS_OK state=authenticated elapsed_ms={}",
        started.elapsed().as_millis()
    );
    let _ = unsafe { sc_content_ffi::sc_session_logout(session) };
    let _ = unsafe { sc_content_ffi::sc_session_release(session) };
    let _ = unsafe { sc_content_ffi::sc_engine_release(engine) };
    Ok(())
}

/// Drives a real account logon through the ABI. Every secret is read from a local echo-disabled prompt.
async fn run_session_abi_account(
    account: &str,
    roots_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let trust_roots_pem = fs::read(roots_path)?;
    let (engine, session, available) = unsafe { abi_open_engine(&trust_roots_pem, 2)? };
    if available & (1 << 3) == 0 {
        return Err("the account engine does not advertise account login".into());
    }
    abi_login(session, account)?;
    println!("SC_SESSION_ABI_ACCOUNT_OK state=authenticated account_present=true");
    let _ = unsafe { sc_content_ffi::sc_session_release(session) };
    let _ = unsafe { sc_content_ffi::sc_engine_release(engine) };
    Ok(())
}

/// Logs on, then restores a second session from the token the SDK retained, in one process.
///
/// This is the path the Android app uses: a logon mints a token, the host keeps it, and a later restore
/// presents it. Measuring it here separates "the SDK cannot restore" from "the token the host supplied was
/// refused". The token never leaves this process: it is read through the ABI, used once, and not printed.
async fn run_session_abi_restore(
    account: &str,
    roots_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let trust_roots_pem = fs::read(roots_path)?;
    let (engine, session, _available) = unsafe { abi_open_engine(&trust_roots_pem, 2)? };
    abi_login(session, account)?;
    let token = abi_retained_token(session)?;
    println!(
        "SC_SESSION_ABI_RESTORE_TOKEN_PRESENT bytes={}",
        token.expose_secret().len()
    );
    // A restore is what a later process does, so the authenticated session is released first and a fresh
    // one presents the token.
    let _ = unsafe { sc_content_ffi::sc_session_release(session) };
    let mut restored = 0_u64;
    let status = unsafe { sc_content_ffi::sc_session_create(engine, &mut restored) };
    if status != ScStatus::Ok {
        return Err(format!(
            "second session creation failed: {status:?} ({})",
            abi_library_error()
        )
        .into());
    }
    let account_bytes = account.as_bytes();
    let token_bytes = token.expose_secret().as_bytes();
    let status = unsafe {
        sc_content_ffi::sc_session_restore(
            restored,
            account_bytes.as_ptr(),
            account_bytes.len(),
            token_bytes.as_ptr(),
            token_bytes.len(),
        )
    };
    if status != ScStatus::Ok {
        return Err(format!(
            "restore did not start: {status:?} ({})",
            abi_library_error()
        )
        .into());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    abi_wait_for_state(restored, 4, deadline, |kind| {
        // A restore should not need a Guard answer; reporting it keeps the reading unambiguous instead of
        // hiding a prompt inside it.
        println!("SC_SESSION_ABI_RESTORE_CHALLENGE kind={kind}");
        Err("the restore asked for a challenge answer".into())
    })?;
    println!("SC_SESSION_ABI_RESTORE_OK state=authenticated");
    let _ = unsafe { sc_content_ffi::sc_session_release(restored) };
    let _ = unsafe { sc_content_ffi::sc_engine_release(engine) };
    Ok(())
}

/// Restores a session from a token read out of a local file, without ever prompting for a password.
///
/// This is the restore half of the token path on its own, so it can be exercised against Steam with a token
/// the operator places in a file - including a deliberately unusable one, which is what makes the shape of
/// Steam's answer readable: an EResult for a token it refused, or a closed connection for one it never
/// finished reading.
async fn run_session_abi_restore_token(
    account: &str,
    token_path: &str,
    roots_path: &str,
    transport: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let trust_roots_pem = fs::read(roots_path)?;
    let token = fs::read_to_string(token_path)?;
    let token = token.trim();
    if token.is_empty() {
        return Err("the token file holds no token".into());
    }
    let (engine, session, _available) =
        unsafe { abi_open_engine_with_transport(&trust_roots_pem, 2, transport)? };
    let account_bytes = account.as_bytes();
    let token_bytes = token.as_bytes();
    println!(
        "SC_SESSION_ABI_RESTORE_TOKEN_STARTED bytes={} transport={}",
        token_bytes.len(),
        transport
    );
    let status = unsafe {
        sc_content_ffi::sc_session_restore(
            session,
            account_bytes.as_ptr(),
            account_bytes.len(),
            token_bytes.as_ptr(),
            token_bytes.len(),
        )
    };
    if status != ScStatus::Ok {
        return Err(format!(
            "restore did not start: {status:?} ({})",
            abi_library_error()
        )
        .into());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    abi_wait_for_state(session, 4, deadline, |kind| {
        println!("SC_SESSION_ABI_RESTORE_TOKEN_CHALLENGE kind={kind}");
        Err("the restore asked for a challenge answer".into())
    })?;
    println!("SC_SESSION_ABI_RESTORE_TOKEN_OK state=authenticated");
    let _ = unsafe { sc_content_ffi::sc_session_release(session) };
    let _ = unsafe { sc_content_ffi::sc_engine_release(engine) };
    Ok(())
}

/// Reads the token the session retained after a logon, through the ABI's two-pass rule.
fn abi_retained_token(session: u64) -> Result<SecretText, Box<dyn std::error::Error>> {
    let mut length = 0_usize;
    let status = unsafe {
        sc_content_ffi::sc_session_refresh_token(session, std::ptr::null_mut(), 0, &mut length)
    };
    if status == ScStatus::NoEvent || length == 0 {
        return Err("the session retained no token after the logon".into());
    }
    if status != ScStatus::BufferTooSmall && status != ScStatus::Ok {
        return Err(format!(
            "retained token sizing failed: {status:?} ({})",
            abi_library_error()
        )
        .into());
    }
    let mut buffer = vec![0_u8; length];
    let mut written = 0_usize;
    let status = unsafe {
        sc_content_ffi::sc_session_refresh_token(
            session,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut written,
        )
    };
    if status != ScStatus::Ok {
        return Err(format!(
            "retained token read failed: {status:?} ({})",
            abi_library_error()
        )
        .into());
    }
    buffer.truncate(written);
    Ok(SecretText::new(String::from_utf8(buffer)?))
}

/// Logs in with a locally entered password and Guard answer, through the exported ABI only.
///
/// Every secret is read from an echo-disabled prompt and passed to exactly one SDK call.
fn abi_login(session: u64, account: &str) -> Result<(), Box<dyn std::error::Error>> {
    let password = read_hidden_secret("Steam password: ")?;
    let account_bytes = account.as_bytes().to_vec();
    let password_bytes = password.expose_secret().as_bytes().to_vec();
    let status = unsafe {
        sc_content_ffi::sc_session_begin_account_logon(
            session,
            account_bytes.as_ptr(),
            account_bytes.len(),
            password_bytes.as_ptr(),
            password_bytes.len(),
        )
    };
    if status != ScStatus::Ok {
        return Err(format!("account logon did not start: {status:?}").into());
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(300);
    abi_wait_for_state(session, 4, deadline, |kind| {
        println!("SC_SESSION_ABI_CHALLENGE kind={kind}");
        let id = abi_challenge_id(session)?;
        let answer = read_hidden_secret("Steam Guard answer (local only): ")?;
        let answer_bytes = answer.expose_secret().as_bytes().to_vec();
        let status = unsafe {
            sc_content_ffi::sc_session_respond_to_challenge(
                session,
                id.as_ptr(),
                id.len(),
                answer_bytes.as_ptr(),
                answer_bytes.len(),
            )
        };
        if status != ScStatus::Ok {
            return Err(format!("challenge response failed: {status:?}").into());
        }
        Ok(())
    })
}

/// Downloads one depot through the exported ABI and prints the published file tree with hashes.
///
/// This is the new backend's side of an A/B comparison: the same item through the current platform backend must
/// produce the same tree and the same hashes. The route inputs let a blocked network supply its own bridge.
#[allow(clippy::too_many_arguments)]
async fn run_session_abi_download(
    account: &str,
    app_id: u32,
    depot_id: u32,
    out_dir: &str,
    candidate: Option<&str>,
    cdn_proxy: Option<&str>,
    cm_proxy: Option<&str>,
    prompt_for_authorization: bool,
    transport: u32,
    destination: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let roots_path = env::var(ROOTS_ENV).unwrap_or_else(|_| DEFAULT_ROOTS_PATH.to_owned());
    let trust_roots_pem = fs::read(&roots_path)?;
    fs::create_dir_all(out_dir)?;
    let candidate_text = candidate.unwrap_or_default();
    let proxy_text = cdn_proxy.unwrap_or_default();
    let cm_proxy_text = cm_proxy.unwrap_or_default();
    // A host destination is the app's own directory for one item; without one the SDK names the directory.
    let destination_text = destination.unwrap_or_default();
    // A route credential is read locally with echo disabled and passed straight into settings, exactly like a
    // password: it is never an argument, never printed, and never written into the evidence.
    let cm_proxy_authorization = if cm_proxy_text.is_empty() {
        String::new()
    } else if prompt_for_authorization {
        read_hidden_secret("Proxy-Authorization value (local only): ")
            .map(|secret| secret.expose_secret().to_owned())?
    } else {
        String::new()
    };
    let mut settings = abi_settings(&trust_roots_pem, 2, 64);
    settings.transport = transport;
    settings.cm_candidates = candidate_text.as_ptr();
    settings.cm_candidates_length = candidate_text.len();
    settings.storage_root = out_dir.as_ptr();
    settings.storage_root_length = out_dir.len();
    settings.cdn_proxy = proxy_text.as_ptr();
    settings.cdn_proxy_length = proxy_text.len();
    settings.cm_proxy = cm_proxy_text.as_ptr();
    settings.cm_proxy_length = cm_proxy_text.len();
    settings.cm_proxy_authorization = cm_proxy_authorization.as_ptr();
    settings.cm_proxy_authorization_length = cm_proxy_authorization.len();
    println!(
        "SC_ROUTE_INPUTS candidate={} cdn_proxy={} cm_proxy={} cm_proxy_authorization={} transport={} \
         destination={}",
        !candidate_text.is_empty(),
        !proxy_text.is_empty(),
        !cm_proxy_text.is_empty(),
        !cm_proxy_authorization.is_empty(),
        if transport == 1 { "websocket" } else { "steam3" },
        !destination_text.is_empty()
    );

    let mut engine = 0_u64;
    let status = unsafe { sc_content_ffi::sc_engine_create_with_settings(&settings, &mut engine) };
    if status != ScStatus::Ok {
        return Err(format!("engine creation failed: {status:?}").into());
    }
    let mut info = ScEngineInfo {
        struct_size: std::mem::size_of::<ScEngineInfo>() as u32,
        ..ScEngineInfo::default()
    };
    let status = unsafe { sc_content_ffi::sc_engine_get_info(engine, &mut info) };
    if status != ScStatus::Ok {
        return Err(format!("engine info failed: {status:?}").into());
    }
    let download_capability = (info.capabilities & (1 << 4)) != 0;
    println!("SC_DOWNLOAD_ENGINE download_capability={download_capability}");

    let mut session = 0_u64;
    let status = unsafe { sc_content_ffi::sc_session_create(engine, &mut session) };
    if status != ScStatus::Ok {
        return Err(format!("session creation failed: {status:?}").into());
    }
    abi_login(session, account)?;

    let mut task = 0_u64;
    let request = sc_content_ffi::ScDownloadRequest {
        struct_size: std::mem::size_of::<sc_content_ffi::ScDownloadRequest>() as u32,
        chunk_concurrency: 0,
        app_id: u64::from(app_id),
        depot_id: u64::from(depot_id),
        manifest_id: 0,
        destination: destination_text.as_ptr(),
        destination_length: destination_text.len(),
    };
    let status = unsafe { sc_content_ffi::sc_download_start(engine, &request, &mut task) };
    if status != ScStatus::Ok {
        return Err(format!("download start failed: {status:?}").into());
    }
    let started = std::time::Instant::now();
    let deadline = std::time::Instant::now() + Duration::from_secs(1800);
    loop {
        if std::time::Instant::now() > deadline {
            return Err("the download did not finish within thirty minutes".into());
        }
        let mut event = sc_content_ffi::ScEvent::default();
        match unsafe { sc_content_ffi::sc_task_poll_event(task, &mut event, 500) } {
            ScStatus::Ok => match event.kind {
                sc_content_ffi::task_event_kind::COMPLETED => break,
                sc_content_ffi::task_event_kind::FAILED => {
                    let mut buffer = vec![0_u8; 512];
                    let mut length = 0_usize;
                    let _ = unsafe {
                        sc_content_ffi::sc_task_last_error(
                            task,
                            buffer.as_mut_ptr(),
                            buffer.len(),
                            &mut length,
                        )
                    };
                    buffer.truncate(length);
                    return Err(format!(
                        "the download failed ordinal={} diagnostic={}",
                        event.value,
                        String::from_utf8_lossy(&buffer)
                    )
                    .into());
                }
                sc_content_ffi::task_event_kind::CANCELLED => {
                    return Err("the download was cancelled".into())
                }
                sc_content_ffi::task_event_kind::CHECKPOINT_COMMITTED => {
                    println!("SC_DOWNLOAD_PROGRESS committed_bytes={}", event.value)
                }
                _ => {}
            },
            ScStatus::NoEvent => {}
            other => return Err(format!("task poll failed: {other:?}").into()),
        }
    }
    let mut status_snapshot = sc_content_ffi::ScTaskStatus {
        struct_size: std::mem::size_of::<sc_content_ffi::ScTaskStatus>() as u32,
        ..sc_content_ffi::ScTaskStatus::default()
    };
    let _ = unsafe { sc_content_ffi::sc_task_get_status(task, &mut status_snapshot) };
    println!(
        "SC_DOWNLOAD_OK state={} committed_bytes={} written_bytes={} elapsed_ms={}",
        status_snapshot.state,
        status_snapshot.committed_bytes,
        status_snapshot.written_bytes,
        started.elapsed().as_millis()
    );

    // The published tree, with hashes: the artifact an A/B comparison consumes.
    let root = std::path::Path::new(out_dir);
    let mut files = 0_u32;
    let mut total = 0_u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|value| value.to_str()) == Some("journal") {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            files = files.saturating_add(1);
            total = total.saturating_add(u64::try_from(bytes.len()).unwrap_or(0));
            println!(
                "SC_DOWNLOAD_FILE path={} size={} sha256={}",
                relative,
                bytes.len(),
                sc_depot::hex_lower(&sc_depot::received_bytes_sha256(&bytes))
            );
        }
    }
    println!("SC_DOWNLOAD_TREE files={files} bytes={total}");
    let _ = unsafe { sc_content_ffi::sc_task_release(task) };
    let _ = unsafe { sc_content_ffi::sc_session_release(session) };
    let _ = unsafe { sc_content_ffi::sc_engine_release(engine) };
    Ok(())
}

/// Proves the SDK can build its own session from host-owned inputs.
///
/// The harness supplies a trust bundle and a transport preference only; discovery, the TLS channel, and the
/// session provider all come from `ContentEngineOptions::with_anonymous_session_from_bootstrap`. The reading
/// is credential-free, so it is safe to record.
async fn run_bootstrap_anonymous(
    transport: Transport,
    roots_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let trust_roots_pem = fs::read(roots_path)?;
    let bootstrap = SessionBootstrap {
        transport: match transport {
            Transport::Tcp => SessionTransport::Steam3,
            Transport::WebSocket => SessionTransport::WebSocket,
        },
        trust_roots_pem,
        ..SessionBootstrap::default()
    };
    let started = std::time::Instant::now();
    let options = ContentEngineOptions {
        runtime: EngineOptions {
            event_capacity: 64,
            ..EngineOptions::default()
        },
        ..ContentEngineOptions::default()
    }
    .with_anonymous_session_from_bootstrap(bootstrap)
    .await?;
    let engine = ContentEngine::new(options)?;
    engine.start()?;

    let session = engine.session();
    let capabilities = session.capabilities()?;
    println!(
        "SC_BOOTSTRAP_CAPABILITIES anonymous={} events={} account={} restore={}",
        capabilities.supports(SessionCapability::AnonymousLogin),
        capabilities.supports(SessionCapability::Events),
        capabilities.supports(SessionCapability::AccountLogin),
        capabilities.supports(SessionCapability::SessionRestore),
    );
    session.login(LoginRequest::Anonymous).await?;
    let state = session.state()?;
    let metrics = session.metrics().ok();
    println!(
        "SC_BOOTSTRAP_ANONYMOUS_OK state={state:?} bytes_sent={} bytes_received={} elapsed_ms={}",
        metrics
            .as_ref()
            .and_then(|metrics| metrics.counters.as_ref())
            .map(|counters| counters.sent_payload_bytes)
            .unwrap_or(0),
        metrics
            .as_ref()
            .and_then(|metrics| metrics.counters.as_ref())
            .map(|counters| counters.received_bytes)
            .unwrap_or(0),
        started.elapsed().as_millis(),
    );
    let _ = session.logout().await;
    drop(engine);
    Ok(())
}

fn load_roots(path: &str) -> Result<RootCertStore, Box<dyn std::error::Error>> {
    let bytes = fs::read(path)?;
    let mut roots = RootCertStore::empty();
    for pem in split_pem_certificates(&bytes) {
        roots.add(CertificateDer::from(pem))?;
    }
    if roots.is_empty() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "PEM bundle has no certificates").into(),
        );
    }
    Ok(roots)
}

fn split_pem_certificates(input: &[u8]) -> Vec<Vec<u8>> {
    let text = String::from_utf8_lossy(input);
    text.split("-----BEGIN CERTIFICATE-----")
        .skip(1)
        .filter_map(|part| part.split("-----END CERTIFICATE-----").next())
        .filter_map(|body| {
            let compact: String = body
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect();
            STANDARD.decode(compact).ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bounded_public_workshop_metadata() {
        let html = "<title>Steam Workshop::Example</title>\
            <div id=\"bannedNotification\">This item has been removed from the community.</div>\
            <div id=\"incompatibleNotification\">This item is incompatible with Wallpaper Engine.</div>\
            Type: <a>Scene</a> File Size <span>13.837 MB</span>";
        let metadata = parse_workshop_metadata(html, 431_960, 3_757_825_891).unwrap();
        assert_eq!(metadata.app_id, 431_960);
        assert_eq!(metadata.item_id, 3_757_825_891);
        assert!(metadata.title_present);
        assert_eq!(metadata.type_label.as_deref(), Some("Scene"));
        assert_eq!(metadata.file_size_bytes, Some(13_837_000));
        assert!(metadata.removed);
        assert!(metadata.incompatible);
        assert_eq!(metadata.depot_backed, None);
    }

    #[test]
    fn parses_workshop_label_through_non_breaking_space_and_tags() {
        let html = "Type:&nbsp;</span><a href=\"/workshop/filedetails/?id=1\">Scene</a>";

        assert_eq!(extract_label(html, "Type:"), Some("Scene".to_owned()));
    }

    #[test]
    fn ignores_hidden_workshop_status_notifications() {
        let html = r#"
            <div id="bannedNotification" style="display: none">This item has been removed from the community</div>
            <div id="incompatibleNotification" style="display: none">This item is incompatible with Wallpaper Engine</div>
        "#;

        let metadata = parse_workshop_metadata(html, 431_960, 3_803_547_930).unwrap();
        assert!(!metadata.removed);
        assert!(!metadata.incompatible);
    }

    #[test]
    fn detects_visible_workshop_status_notifications() {
        let html = r#"
            <div id="bannedNotification">This item has been removed from the community</div>
            <div id="incompatibleNotification">This item is incompatible with Wallpaper Engine</div>
        "#;

        let metadata = parse_workshop_metadata(html, 431_960, 3_803_547_930).unwrap();
        assert!(metadata.removed);
        assert!(metadata.incompatible);
    }

    #[test]
    fn classifies_public_workshop_rate_limits_without_retry_advice() {
        assert_eq!(
            workshop_http_status_error(429, false),
            "Workshop public metadata rate limited status=429 retry=false location_present=false"
        );
    }

    #[test]
    fn parses_decimal_sizes_with_bounded_units() {
        assert_eq!(parse_decimal_size("1.5", "MB"), Some(1_500_000));
        assert_eq!(parse_decimal_size("2", "GB"), Some(2_000_000_000));
        assert_eq!(parse_decimal_size("bad", "MB"), None);
    }
}
