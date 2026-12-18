//! Network session emulating the Windows desktop client: device ID, client-token
//! (identifies the installation), login5 (user access token), apresolve (spclient
//! and dealer hosts). Requests carry `Authorization`, `client-token`, `App-Platform`
//! and `Spotify-App-Version`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::{Method, StatusCode};
use tokio::sync::Mutex;

use super::codec::{base64_decode, hex_decode, hex_encode};
use super::pb::{Msg, Writer};
use super::sha1::Sha1;
use crate::auth::Auth;
use crate::config::{paths, write_atomic};

/// Client ID of the official desktop app.
pub const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
/// Version of the emulated desktop client.
pub const CLIENT_VERSION: &str = "1.3.13.2972";
/// Same version in the numeric format used in HTTP headers.
pub const CLIENT_VERSION_NUM: &str = "131302972";
pub const PLATFORM: &str = "Win32_x86_64";
pub const USER_AGENT: &str = "Spotify/131302972 Win32_x86_64/0 (PC desktop)";

const CLIENT_TOKEN_URL: &str = "https://clienttoken.spotify.com/v1/clienttoken";
const LOGIN5_URL: &str = "https://login5.spotify.com/v3/login";
const APRESOLVE_URL: &str = "https://apresolve.spotify.com/?type=spclient&type=dealer";
const FALLBACK_SPCLIENT: &str = "gew4-spclient.spotify.com:443";
const FALLBACK_DEALER: &str = "gew4-dealer.spotify.com:443";

/// Reusable Spotify credentials (`{username, auth_type, auth_data}`),
/// required by the login5 flow to obtain a full access token.
#[derive(Clone)]
pub struct StoredCredentials {
    pub username: String,
    pub data: Vec<u8>,
}

impl StoredCredentials {
    pub fn load() -> Option<Self> {
        let primary = paths().config_dir.join("credentials.json");
        let text = std::fs::read_to_string(&primary).ok().or_else(|| {
            let legacy = paths().cache_dir.join("session").join("credentials.json");
            let text = std::fs::read_to_string(&legacy).ok()?;
            let _ = write_atomic(&primary, text.as_bytes());
            log::info!("Spotify credentials migrated to {}", primary.display());
            Some(text)
        })?;
        Self::parse(&text)
    }

    fn parse(text: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        // auth_type 1 = AUTHENTICATION_STORED_SPOTIFY_CREDENTIALS
        if v.get("auth_type").and_then(|t| t.as_i64()) != Some(1) {
            return None;
        }
        let username = v.get("username")?.as_str()?.to_string();
        let data = base64_decode(v.get("auth_data")?.as_str()?).ok()?;
        (!username.is_empty() && !data.is_empty()).then_some(Self { username, data })
    }

    pub fn from_ap(username: String, auth_type: u64, auth_data: Vec<u8>) -> Option<Self> {
        if auth_type != 1 || username.is_empty() || auth_data.is_empty() {
            return None;
        }
        Some(Self {
            username,
            data: auth_data,
        })
    }

    pub fn save(&self) {
        let json = serde_json::json!({
            "username": self.username,
            "auth_type": 1,
            "auth_data": super::codec::base64_encode(&self.data),
        });
        let path = paths().config_dir.join("credentials.json");
        if let Ok(bytes) = serde_json::to_vec(&json) {
            if let Err(e) = write_atomic(&path, &bytes) {
                log::warn!("saving Spotify credentials: {e}");
            }
        }
    }
}

/// Obtains reusable credentials over the AP protocol from the OAuth token
/// (first login, or an OAuth session without credentials.json).
pub async fn provision_credentials(oauth: &Arc<Auth>) -> Result<Option<StoredCredentials>> {
    let token = oauth.access_token().await?;
    let device = device_id();
    // Each access point in turn, each attempt bounded in time: a blocked port
    // or a server that stops answering moves on to the next one.
    let mut last_error = None;
    let mut auth = None;
    for host in crate::ap::AP_FALLBACKS {
        let attempt = async {
            let mut ap = crate::ap::ApConnection::connect(host).await?;
            ap.authenticate_token("", &token, &device).await
        };
        match tokio::time::timeout(std::time::Duration::from_secs(15), attempt).await {
            Ok(Ok(a)) => {
                auth = Some(a);
                break;
            }
            Ok(Err(e)) => {
                log::warn!("AP {host}: {e:#}");
                last_error = Some(e);
            }
            Err(_) => {
                log::warn!("AP {host}: no answer");
                last_error = Some(anyhow::anyhow!("AP {host}: no answer"));
            }
        }
    }
    let Some(auth) = auth else {
        return Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no access point")));
    };
    log::info!("AP: reusable credentials received (type {})", auth.auth_type);
    let creds = StoredCredentials::from_ap(auth.username, auth.auth_type, auth.auth_data);
    if let Some(ref c) = creds {
        c.save();
    }
    Ok(creds)
}

#[derive(Clone)]
struct Token {
    value: String,
    expires: Instant,
}

impl Token {
    fn fresh(&self) -> bool {
        self.expires > Instant::now() + Duration::from_secs(60)
    }
}

pub struct Endpoints {
    pub spclient: String,
    pub dealer: String,
}

pub struct Session {
    pub http: reqwest::Client,
    pub device_id: String,
    credentials: Option<StoredCredentials>,
    oauth: Option<Arc<Auth>>,
    username: Mutex<String>,
    client_token: Mutex<Option<Token>>,
    access_token: Mutex<Option<Token>>,
    endpoints: Endpoints,
}

impl Session {
    /// Opens a session. `credentials` is used for login5 (the official
    /// client's method); `oauth` is a fallback when login5 isn't possible.
    pub async fn connect(credentials: Option<StoredCredentials>, oauth: Option<Arc<Auth>>) -> Result<Arc<Self>> {
        if credentials.is_none() && oauth.is_none() {
            bail!("no credentials available for the native session");
        }
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(20))
            .build()
            .context("HTTP client")?;
        let endpoints = apresolve(&http).await.unwrap_or_else(|e| {
            log::warn!("apresolve: {e:#} — using default hosts");
            Endpoints {
                spclient: FALLBACK_SPCLIENT.into(),
                dealer: FALLBACK_DEALER.into(),
            }
        });
        log::info!(
            "native network: spclient={} dealer={}",
            endpoints.spclient,
            endpoints.dealer
        );
        let username = credentials.as_ref().map(|c| c.username.clone()).unwrap_or_default();
        let session = Arc::new(Self {
            http,
            device_id: device_id(),
            credentials,
            oauth,
            username: Mutex::new(username),
            client_token: Mutex::new(None),
            access_token: Mutex::new(None),
            endpoints,
        });
        session.access_token().await?;
        Ok(session)
    }

    pub fn spclient_base(&self) -> String {
        format!("https://{}", self.endpoints.spclient.trim_end_matches(":443"))
    }

    pub fn dealer_host(&self) -> &str {
        self.endpoints.dealer.trim_end_matches(":443")
    }

    pub async fn username(&self) -> String {
        self.username.lock().await.clone()
    }

    // client-token

    pub async fn client_token(&self) -> Result<String> {
        let mut guard = self.client_token.lock().await;
        if let Some(t) = guard.as_ref().filter(|t| t.fresh()) {
            return Ok(t.value.clone());
        }
        let token = self.request_client_token().await?;
        let value = token.value.clone();
        *guard = Some(token);
        Ok(value)
    }

    async fn request_client_token(&self) -> Result<Token> {
        // ClientTokenRequest { request_type=REQUEST_CLIENT_DATA_REQUEST, client_data }
        let mut windows = Writer::new();
        windows
            .int(1, 10) // os_version (Windows 10/11 both report 10)
            .int(3, 26100) // os_build
            .int(4, 2) // platform_id = VER_PLATFORM_WIN32_NT
            .int(6, 9)
            .int(7, 34404) // image_file_machine = IMAGE_FILE_MACHINE_AMD64
            .int(8, 34404) // pe_machine
            .boolean(10, true);
        let mut platform = Writer::new();
        platform.message(4, &windows); // desktop_windows
        let mut sdk = Writer::new();
        sdk.message(1, &platform).string(2, &self.device_id);
        let mut data = Writer::new();
        data.string(1, CLIENT_VERSION).string(2, CLIENT_ID).message(3, &sdk);
        let mut req = Writer::new();
        req.int(1, 1).message(2, &data);

        let mut body = self.post_protobuf(CLIENT_TOKEN_URL, req.finish(), None).await?;
        for _ in 0..3 {
            let resp = Msg::new(&body);
            match resp.uint(1) {
                1 => {
                    let granted = resp.message(2);
                    let token = granted.string(1);
                    if token.is_empty() {
                        bail!("empty client-token");
                    }
                    // Suggested refresh time (refresh_after), otherwise expiry.
                    let refresh = granted.int(3);
                    let ttl = if refresh > 0 { refresh } else { granted.int(2) }.max(120) as u64;
                    log::debug!("client-token obtained (valid for {ttl}s)");
                    return Ok(Token {
                        value: token,
                        expires: Instant::now() + Duration::from_secs(ttl.clamp(60, 86_400)),
                    });
                }
                2 => {
                    // ChallengesResponse { state, challenges[{type, evaluate_hashcash_parameters{length, prefix}}] }
                    let challenges = resp.message(3);
                    let state = challenges.string(1);
                    let Some(ch) = challenges.messages(2).next() else {
                        bail!("empty client-token challenge")
                    };
                    if ch.uint(1) != 3 {
                        bail!("unsupported client-token challenge (type {})", ch.uint(1));
                    }
                    let params = ch.message(4);
                    let prefix = hex_decode(&params.string(2))?;
                    let suffix = solve_hashcash(&[], &prefix, params.int(1) as u32)?;
                    let mut hc = Writer::new();
                    hc.string(1, &hex_encode(&suffix).to_uppercase());
                    let mut answer = Writer::new();
                    answer.int(1, 3).message(4, &hc);
                    let mut answers = Writer::new();
                    answers.string(1, &state).message(2, &answer);
                    let mut req = Writer::new();
                    req.int(1, 2).message(3, &answers);
                    body = self.post_protobuf(CLIENT_TOKEN_URL, req.finish(), None).await?;
                }
                other => bail!("unexpected client-token response ({other})"),
            }
        }
        bail!("client-token: too many challenges")
    }

    // login5

    /// User access token, refreshed automatically.
    pub async fn access_token(&self) -> Result<String> {
        let mut guard = self.access_token.lock().await;
        if let Some(t) = guard.as_ref().filter(|t| t.fresh()) {
            return Ok(t.value.clone());
        }
        let token = self.fetch_access_token().await?;
        let value = token.value.clone();
        *guard = Some(token);
        Ok(value)
    }

    /// Drops the token (after a 401) to force a refresh.
    pub async fn invalidate_access_token(&self) {
        *self.access_token.lock().await = None;
    }

    async fn fetch_access_token(&self) -> Result<Token> {
        if let Some(creds) = &self.credentials {
            match self.login5(creds).await {
                Ok(t) => return Ok(t),
                Err(e) => log::warn!("login5: {e:#}"),
            }
        }
        let Some(oauth) = &self.oauth else {
            bail!("login5 unavailable and no fallback OAuth token")
        };
        log::info!("using the desktop client's OAuth token instead of login5");
        let value = oauth.access_token().await?;
        Ok(Token {
            value,
            expires: Instant::now() + Duration::from_secs(600),
        })
    }

    async fn login5(&self, creds: &StoredCredentials) -> Result<Token> {
        let client_token = self.client_token().await?;
        let mut client_info = Writer::new();
        client_info.string(1, CLIENT_ID).string(2, &self.device_id);
        let mut stored = Writer::new();
        stored.string(1, &creds.username).bytes(2, &creds.data);

        let build = |context: Option<&[u8]>, solutions: Option<&Writer>| {
            let mut req = Writer::new();
            req.message(1, &client_info);
            if let Some(c) = context {
                req.bytes(2, c);
            }
            if let Some(s) = solutions {
                req.message(3, s);
            }
            req.message(100, &stored);
            req.finish()
        };

        let mut body = self
            .post_protobuf(LOGIN5_URL, build(None, None), Some(&client_token))
            .await?;
        for _ in 0..3 {
            let resp = Msg::new(&body);
            if resp.has(1) {
                let ok = resp.message(1);
                let token = ok.string(2);
                if token.is_empty() {
                    bail!("login5: empty token");
                }
                let username = ok.string(1);
                if !username.is_empty() {
                    *self.username.lock().await = username;
                }
                let ttl = (ok.int(4).max(300)) as u64;
                log::info!("login5: logged in (token valid for {ttl}s)");
                return Ok(Token {
                    value: token,
                    expires: Instant::now() + Duration::from_secs(ttl.clamp(60, 86_400)),
                });
            }
            if resp.has(2) {
                let code = resp.uint(2);
                let name = match code {
                    1 => "INVALID_CREDENTIALS",
                    2 => "BAD_REQUEST",
                    3 => "UNSUPPORTED_LOGIN_PROTOCOL",
                    4 => "TIMEOUT",
                    5 => "UNKNOWN_IDENTIFIER",
                    6 => "TOO_MANY_ATTEMPTS",
                    7 => "INVALID_PHONENUMBER",
                    8 => "TRY_AGAIN_LATER",
                    _ => "UNKNOWN_ERROR",
                };
                bail!("login5 rejected: {name}");
            }
            if resp.has(3) {
                let context = resp.bytes(5).to_vec();
                let mut solutions = Writer::new();
                for ch in resp.message(3).messages(1) {
                    if !ch.has(1) {
                        bail!("login5: unsupported challenge (SMS code?)");
                    }
                    let hc = ch.message(1);
                    let started = Instant::now();
                    let suffix = solve_hashcash(&context, hc.bytes(1), hc.int(2) as u32)?;
                    let took = started.elapsed();
                    let mut duration = Writer::new();
                    duration
                        .int(1, took.as_secs() as i64)
                        .int(2, took.subsec_nanos() as i64);
                    let mut sol = Writer::new();
                    sol.bytes(1, &suffix).message(2, &duration);
                    let mut one = Writer::new();
                    one.message(1, &sol);
                    solutions.message(1, &one);
                }
                body = self
                    .post_protobuf(LOGIN5_URL, build(Some(&context), Some(&solutions)), Some(&client_token))
                    .await?;
                continue;
            }
            bail!("login5: empty response");
        }
        bail!("login5: too many challenges")
    }

    async fn post_protobuf(&self, url: &str, body: Vec<u8>, client_token: Option<&str>) -> Result<Vec<u8>> {
        let mut req = self
            .http
            .request(Method::POST, url)
            .header("Accept", "application/x-protobuf")
            .header("Content-Type", "application/x-protobuf")
            .header("App-Platform", PLATFORM)
            .header("Spotify-App-Version", CLIENT_VERSION_NUM)
            .body(body);
        if let Some(t) = client_token {
            req = req.header("client-token", t);
        }
        let resp = req.send().await?;
        let status = resp.status();
        let bytes = resp.bytes().await?.to_vec();
        if status != StatusCode::OK {
            bail!("{url}: HTTP {status}");
        }
        Ok(bytes)
    }
}

/// Resolves the nearest spclient and dealer hosts.
async fn apresolve(http: &reqwest::Client) -> Result<Endpoints> {
    let v: serde_json::Value = http.get(APRESOLVE_URL).send().await?.error_for_status()?.json().await?;
    let first = |k: &str| -> Option<String> { v.get(k)?.as_array()?.first()?.as_str().map(String::from) };
    Ok(Endpoints {
        spclient: first("spclient").ok_or_else(|| anyhow!("apresolve returned no spclient"))?,
        dealer: first("dealer").ok_or_else(|| anyhow!("apresolve returned no dealer"))?,
    })
}

/// Solves a Spotify "hashcash" challenge: find a 16-byte suffix such that
/// `SHA1(prefix || suffix)` ends with `length` zero bits (bytes 12..20).
pub fn solve_hashcash(context: &[u8], prefix: &[u8], length: u32) -> Result<[u8; 16]> {
    let seed = Sha1::digest(context);
    let target = i64::from_be_bytes(seed[12..20].try_into().unwrap());
    let started = Instant::now();
    let mut counter: i64 = 0;
    loop {
        let mut suffix = [0u8; 16];
        suffix[..8].copy_from_slice(&target.wrapping_add(counter).to_be_bytes());
        suffix[8..].copy_from_slice(&counter.to_be_bytes());
        let mut h = Sha1::new();
        h.update(prefix);
        h.update(&suffix);
        let d = h.finish();
        if i64::from_be_bytes(d[12..20].try_into().unwrap()).trailing_zeros() >= length {
            return Ok(suffix);
        }
        counter += 1;
        if counter % 65536 == 0 && started.elapsed() > Duration::from_secs(5) {
            bail!("hashcash: timed out");
        }
    }
}

/// Stable device ID (40 hex characters, like the desktop client).
pub fn device_id() -> String {
    let path: PathBuf = paths().config_dir.join("device_id");
    if let Ok(id) = std::fs::read_to_string(&path) {
        let id = id.trim().to_string();
        if id.len() == 40 && id.chars().all(|c| c.is_ascii_hexdigit()) {
            return id;
        }
    }
    let mut h = Sha1::new();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    h.update(&now.as_nanos().to_le_bytes());
    h.update(&std::process::id().to_le_bytes());
    h.update(format!("{:p}", &path).as_bytes());
    let id = hex_encode(&h.finish());
    let _ = write_atomic(&path, id.as_bytes());
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashcash_solution_is_valid() {
        let prefix = b"\x01\x02\x03\x04";
        let s = solve_hashcash(b"ctx", prefix, 10).unwrap();
        let mut h = Sha1::new();
        h.update(prefix);
        h.update(&s);
        let d = h.finish();
        assert!(i64::from_be_bytes(d[12..20].try_into().unwrap()).trailing_zeros() >= 10);
    }
}
