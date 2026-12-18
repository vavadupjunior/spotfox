//! OAuth (PKCE) sign-in and access token management. The token is used to
//! obtain the reusable login5 credentials and as the session's fallback.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::config::{paths, write_atomic};
// The desktop app's public client ID: everything goes through the desktop client's services.
use crate::net::session::CLIENT_ID;
const REDIRECT_URI: &str = "http://127.0.0.1:8898/login";

const SCOPES: &[&str] = &[
    "streaming",
    "user-read-private",
    "user-read-email",
    "user-library-read",
    "user-library-modify",
    "user-follow-read",
    "user-follow-modify",
    "user-read-recently-played",
    "user-top-read",
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-currently-playing",
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-private",
    "playlist-modify-public",
];

/// Spotify refused the saved sign-in (revoked, or expired for good): only a
/// new sign-in can fix it. Network failures are reported as other errors.
#[derive(Debug)]
pub struct SignInRevoked;

impl std::fmt::Display for SignInRevoked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the saved sign-in is no longer accepted")
    }
}

impl std::error::Error for SignInRevoked {}

/// Whether an error means the user must sign in again (and not just "offline").
pub fn is_sign_in_revoked(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<SignInRevoked>())
}

/// One HTTP client for the accounts service, with timeouts: a stalled network
/// must fail, not hang the sign-in or the startup.
fn http() -> &'static reqwest::Client {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(6))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    });
    &CLIENT
}

const FAILURE_PAGE: &str = r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>Spotfox</title>
<style>body{margin:0;height:100vh;display:flex;align-items:center;justify-content:center;background:#101116;color:#f3f3f7;font-family:"Segoe UI",system-ui,sans-serif}
div{text-align:center}h1{font-size:32px;margin:0 0 8px}p{color:#9b9daf}</style>
</head><body><div><h1>Sign-in didn't finish</h1><p>Go back to Spotfox and try again.</p></div></body></html>"#;

const SUCCESS_PAGE: &str = r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>Spotfox</title>
<style>body{margin:0;height:100vh;display:flex;align-items:center;justify-content:center;background:#101116;color:#f3f3f7;font-family:"Segoe UI",system-ui,sans-serif}
div{text-align:center}h1{font-size:32px;margin:0 0 8px;background:linear-gradient(90deg,#9b8cff,#4fd1c5);-webkit-background-clip:text;background-clip:text;color:transparent}p{color:#9b9daf}</style>
</head><body><div><h1>Signed in</h1><p>You can close this tab and go back to Spotfox.</p></div></body></html>"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredToken {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    client_id: String,
}

impl StoredToken {
    fn from_response(resp: &TokenResponse, client_id: &str, previous_refresh: Option<&str>) -> Self {
        let refresh_token = if resp.refresh_token.is_empty() {
            previous_refresh.unwrap_or_default().to_string()
        } else {
            resp.refresh_token.clone()
        };
        Self {
            access_token: resp.access_token.clone(),
            refresh_token,
            expires_at: now_secs().saturating_add(resp.expires_in.min(86_400)),
            client_id: client_id.to_string(),
        }
    }

    fn is_fresh(&self) -> bool {
        self.expires_at > now_secs() + 90
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
}

pub struct Auth {
    client_id: String,
    token: Mutex<StoredToken>,
}

/// Never prints the tokens.
impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Auth")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default = "default_expiry")]
    expires_in: u64,
}

fn default_expiry() -> u64 {
    3600
}

impl Auth {
    /// Reloads the saved sign-in and refreshes it if needed.
    pub async fn restore() -> Result<Option<Self>> {
        let client_id = CLIENT_ID;
        let path = paths().token_file();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Ok(None);
        };
        let Ok(stored) = serde_json::from_str::<StoredToken>(&text) else {
            return Ok(None);
        };
        if stored.client_id != client_id || stored.refresh_token.is_empty() {
            return Ok(None);
        }
        let auth = Self {
            client_id: client_id.to_string(),
            token: Mutex::new(stored),
        };
        let expired = {
            let guard = auth.token.lock().await;
            !guard.is_fresh()
        };
        if expired {
            auth.refresh().await?;
        }
        Ok(Some(auth))
    }

    /// OAuth PKCE: opens the browser and waits for the callback on localhost.
    pub async fn login() -> Result<Self> {
        let client_id = CLIENT_ID;
        let (verifier, challenge) = pkce_pair();
        let state = hex::encode(&rand::random::<[u8; 16]>());
        let scopes = SCOPES.join(" ");

        let auth_url = format!(
            "https://accounts.spotify.com/authorize?client_id={client_id}\
             &response_type=code\
             &redirect_uri={REDIRECT_URI}\
             &scope={scopes}\
             &code_challenge_method=S256\
             &code_challenge={challenge}\
             &state={state}"
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:8898")
            .await
            .context("bind localhost:8898")?;

        if let Err(e) = open::that(&auth_url) {
            log::warn!("cannot open the browser for sign-in: {e}");
        }

        // Other browser requests (favicon, preconnect) are answered and ignored.
        let code = tokio::time::timeout(Duration::from_secs(300), async {
            loop {
                let (mut stream, _) = listener.accept().await?;
                let request = match tokio::time::timeout(Duration::from_secs(10), read_request(&mut stream)).await {
                    Ok(Ok(request)) => request,
                    _ => continue,
                };
                let target = request
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split(' ')
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let Some(query) = target.strip_prefix("/login?") else {
                    respond(&mut stream, "404 Not Found", "").await;
                    continue;
                };
                let params = parse_query(query);
                if params.get("state").map(String::as_str) != Some(state.as_str()) {
                    respond(&mut stream, "400 Bad Request", FAILURE_PAGE).await;
                    continue;
                }
                if let Some(error) = params.get("error") {
                    respond(&mut stream, "200 OK", FAILURE_PAGE).await;
                    bail!("sign-in declined ({error})");
                }
                match params.get("code").filter(|c| !c.is_empty()) {
                    Some(code) => {
                        respond(&mut stream, "200 OK", SUCCESS_PAGE).await;
                        return Ok::<String, anyhow::Error>(code.clone());
                    }
                    None => respond(&mut stream, "400 Bad Request", FAILURE_PAGE).await,
                }
            }
        })
        .await
        .context("login timeout")?
        .context("login callback")?;

        let resp = http()
            .post("https://accounts.spotify.com/api/token")
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", REDIRECT_URI),
                ("client_id", client_id),
                ("code_verifier", &verifier),
            ])
            .send()
            .await?
            .error_for_status()?
            .json::<TokenResponse>()
            .await?;

        let stored = StoredToken::from_response(&resp, client_id, None);
        save(&stored);
        Ok(Self {
            client_id: client_id.to_string(),
            token: Mutex::new(stored),
        })
    }

    async fn refresh(&self) -> Result<String> {
        let mut guard = self.token.lock().await;
        // Another call may have refreshed it while this one waited for the lock.
        if guard.is_fresh() {
            return Ok(guard.access_token.clone());
        }
        let resp = http()
            .post("https://accounts.spotify.com/api/token")
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", guard.refresh_token.as_str()),
                ("client_id", self.client_id.as_str()),
            ])
            .send()
            .await
            .context("token refresh")?;
        // 400 (invalid_grant) or 401: the saved sign-in is refused for good.
        if matches!(resp.status().as_u16(), 400 | 401) {
            return Err(anyhow::Error::new(SignInRevoked).context(format!("token refresh: HTTP {}", resp.status())));
        }
        let resp = resp
            .error_for_status()
            .map_err(|e| anyhow!("token refresh: {e}"))?
            .json::<TokenResponse>()
            .await?;
        let new = StoredToken::from_response(&resp, &self.client_id, Some(&guard.refresh_token));
        save(&new);
        *guard = new;
        Ok(guard.access_token.clone())
    }

    /// A valid access token, refreshed automatically as it nears expiry.
    pub async fn access_token(&self) -> Result<String> {
        {
            let guard = self.token.lock().await;
            if guard.is_fresh() {
                return Ok(guard.access_token.clone());
            }
        }
        self.refresh().await
    }

    /// Forgets the access token so the next call refreshes it (after a 401).
    pub async fn invalidate(&self) {
        self.token.lock().await.expires_at = 0;
    }

    pub fn logout() {
        let _ = std::fs::remove_file(paths().token_file());
        // Legacy public Web API token file.
        let _ = std::fs::remove_file(paths().config_dir.join("token_api.json"));
        // login5 credentials are tied to the account: otherwise the next launch reuses it.
        let _ = std::fs::remove_file(paths().config_dir.join("credentials.json"));
        let _ = std::fs::remove_file(paths().cache_dir.join("session").join("credentials.json"));
    }
}

fn save(token: &StoredToken) {
    let path = paths().token_file();
    match serde_json::to_vec(token) {
        Ok(data) => {
            if let Err(e) = write_atomic(&path, &data) {
                log::warn!("saving token: {e}");
            }
        }
        Err(e) => log::warn!("serializing token: {e}"),
    }
}

/// PKCE S256: generates a (verifier, challenge) pair.
fn pkce_pair() -> (String, String) {
    use rand::RngCore;
    use sha2::{Digest, Sha256};

    let mut verifier_bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut verifier_bytes);
    let verifier = base64_url_encode(&verifier_bytes);

    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let challenge = base64_url_encode(&hasher.finalize());

    (verifier, challenge)
}

fn base64_url_encode(data: &[u8]) -> String {
    // base64url without padding, as PKCE requires.
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut result = String::new();
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        result.push(CHARS[((triple >> 18) & 0x3F) as usize] as char);
        result.push(CHARS[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            result.push(CHARS[((triple >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            result.push(CHARS[(triple & 0x3F) as usize] as char);
        }
    }
    result
}

/// Reads an HTTP request head (up to 8 KB), waiting for all of it.
async fn read_request(stream: &mut tokio::net::TcpStream) -> std::io::Result<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while buf.len() < 8192 {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// `a=1&b=2` into a map (values are used as they come: codes and states are URL-safe).
fn parse_query(query: &str) -> HashMap<String, String> {
    query
        .split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_callback_query_is_read() {
        let q = parse_query("code=AQB_x-1&state=abc123");
        assert_eq!(q.get("code").map(String::as_str), Some("AQB_x-1"));
        assert_eq!(q.get("state").map(String::as_str), Some("abc123"));
        assert!(parse_query("error=access_denied&state=s").contains_key("error"));
    }
}
