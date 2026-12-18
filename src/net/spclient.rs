//! "spclient" transport: the internal HTTP gateway the desktop client uses for
//! all `hm://...` routes (playlist, collection, metadata, connect-state...) and
//! the "pathfinder" GraphQL service.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use reqwest::{Method, StatusCode};

use super::session::{CLIENT_VERSION_NUM, PLATFORM, Session};

const PATHFINDER_URL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";

/// HTTP error from a Spotify service, with its status code for fallbacks.
#[derive(Debug)]
pub struct HttpError {
    pub status: StatusCode,
    pub url: String,
    pub body: String,
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let body: String = self.body.chars().take(200).collect();
        write!(f, "{} → HTTP {}: {}", self.url, self.status, body)
    }
}

impl std::error::Error for HttpError {}

pub struct Request<'a> {
    pub method: Method,
    pub url: String,
    pub body: Option<Vec<u8>>,
    pub content_type: &'a str,
    pub accept: &'a str,
    pub headers: Vec<(&'static str, String)>,
}

pub struct SpClient {
    pub session: Arc<Session>,
}

impl SpClient {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.session.spclient_base(), path)
    }

    /// Sends an authenticated request with the desktop client's headers.
    /// Handles token refresh (401) and short rate limits (429).
    pub async fn send(&self, r: Request<'_>) -> Result<Vec<u8>> {
        let mut refreshed = false;
        for attempt in 0..4u32 {
            let token = self.session.access_token().await?;
            let client_token = self.session.client_token().await?;
            let mut req = self
                .session
                .http
                .request(r.method.clone(), &r.url)
                .bearer_auth(&token)
                .header("client-token", client_token)
                .header("App-Platform", PLATFORM)
                .header("Spotify-App-Version", CLIENT_VERSION_NUM)
                .header("Accept-Language", "en-US,en;q=0.9");
            if !r.accept.is_empty() {
                req = req.header("Accept", r.accept);
            }
            for (k, v) in &r.headers {
                req = req.header(*k, v);
            }
            if let Some(b) = &r.body {
                req = req.header("Content-Type", r.content_type).body(b.clone());
            } else if r.method != Method::GET {
                req = req.header("Content-Length", "0");
            }
            let resp = req.send().await?;
            let status = resp.status();
            match status {
                s if s.is_success() => return Ok(resp.bytes().await?.to_vec()),
                StatusCode::UNAUTHORIZED if !refreshed => {
                    self.session.invalidate_access_token().await;
                    refreshed = true;
                }
                StatusCode::TOO_MANY_REQUESTS if attempt < 2 => {
                    let wait = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(1);
                    if wait > 3 {
                        let body = resp.text().await.unwrap_or_default();
                        return Err(HttpError {
                            status,
                            url: r.url,
                            body,
                        }
                        .into());
                    }
                    tokio::time::sleep(Duration::from_secs(wait.max(1))).await;
                }
                s if s.is_server_error() && attempt < 2 => {
                    tokio::time::sleep(Duration::from_millis(400 * (attempt as u64 + 1))).await;
                }
                _ => {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(HttpError {
                        status,
                        url: r.url,
                        body,
                    }
                    .into());
                }
            }
        }
        bail!("too many attempts for {}", r.url)
    }

    pub async fn get_json(&self, path: &str) -> Result<serde_json::Value> {
        let bytes = self
            .send(Request {
                method: Method::GET,
                url: self.url(path),
                body: None,
                content_type: "",
                accept: "application/json",
                headers: vec![],
            })
            .await?;
        if bytes.is_empty() {
            return Ok(serde_json::Value::Null);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn get_protobuf(&self, path: &str) -> Result<Vec<u8>> {
        self.send(Request {
            method: Method::GET,
            url: self.url(path),
            body: None,
            content_type: "",
            accept: "application/x-protobuf",
            headers: vec![],
        })
        .await
    }

    pub async fn post_protobuf(&self, path: &str, body: Vec<u8>) -> Result<Vec<u8>> {
        self.send(Request {
            method: Method::POST,
            url: self.url(path),
            body: Some(body),
            content_type: "application/x-protobuf",
            accept: "application/x-protobuf",
            headers: vec![],
        })
        .await
    }

    /// Protobuf POST with a service-specific content type
    /// (e.g. `application/vnd.collection-v2.spotify.proto`).
    pub async fn post_typed(&self, path: &str, content_type: &str, body: Vec<u8>) -> Result<Vec<u8>> {
        self.send(Request {
            method: Method::POST,
            url: self.url(path),
            body: Some(body),
            content_type,
            accept: content_type,
            headers: vec![],
        })
        .await
    }

    pub async fn post_json(&self, path: &str, body: &serde_json::Value) -> Result<Vec<u8>> {
        self.send(Request {
            method: Method::POST,
            url: self.url(path),
            body: Some(serde_json::to_vec(body)?),
            content_type: "application/json",
            accept: "application/json",
            headers: vec![],
        })
        .await
    }

    /// Persisted GraphQL query (same format as the client UI uses).
    pub async fn pathfinder(
        &self,
        operation: &str,
        hash: &str,
        variables: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let body = serde_json::json!({
            "variables": variables,
            "operationName": operation,
            "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash } },
        });
        let bytes = self
            .send(Request {
                method: Method::POST,
                url: PATHFINDER_URL.into(),
                body: Some(serde_json::to_vec(&body)?),
                content_type: "application/json;charset=UTF-8",
                accept: "application/json",
                headers: vec![],
            })
            .await?;
        let v: serde_json::Value = serde_json::from_slice(&bytes)?;
        if v.get("data").is_none_or(|d| d.is_null()) {
            if let Some(errs) = v.get("errors") {
                bail!("pathfinder {operation}: {errs}");
            }
        }
        Ok(v)
    }
}
