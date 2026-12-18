//! Dealer: Spotify's real-time channel (`wss://<dealer>/?access_token=...`), a
//! hand-written RFC 6455 WebSocket client over TLS.
//! JSON protocol: the first message (`hm://pusher/v1/connections/...`) carries the
//! `Spotify-Connection-Id` header needed by connect-state; then
//! `{"type":"message","uri","headers","payloads":[base64]}`; the client pings
//! (`{"type":"ping"}`) every 30 s.

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_native_tls::TlsStream;

use super::codec::{base64_decode, base64_encode};
use super::inflate::gunzip;
use super::session::USER_AGENT;
use super::sha1::Sha1;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

#[derive(Debug, Clone)]
pub struct DealerMessage {
    pub uri: String,
    pub headers: HashMap<String, String>,
    /// Decoded payload (base64, then gzip if advertised).
    pub payload: Vec<u8>,
}

pub struct Dealer {
    pub connection_id: String,
    pub messages: mpsc::UnboundedReceiver<DealerMessage>,
    /// Keeps the write channel open for as long as the `Dealer` exists.
    _writer: mpsc::UnboundedSender<Vec<u8>>,
}

impl Drop for Dealer {
    fn drop(&mut self) {
        // WebSocket close frame: without it, the read/write loops would stay
        // alive after a reconnect or after Connect shuts down.
        let _ = self._writer.send(vec![0x8, 0x03, 0xe8]);
    }
}

impl Dealer {
    /// Opens the WebSocket and waits for the connection ID.
    pub async fn connect(host: &str, access_token: &str) -> Result<Self> {
        let tcp = TcpStream::connect((host, 443))
            .await
            .with_context(|| format!("connecting to {host}"))?;
        tcp.set_nodelay(true).ok();
        let tls = native_tls::TlsConnector::new()?;
        let tls = tokio_native_tls::TlsConnector::from(tls);
        let mut stream = tls.connect(host, tcp).await.context("TLS dealer")?;

        let mut rng = Rng::seeded();
        let key = base64_encode(&rng.bytes::<16>());
        let request = format!(
            "GET /?access_token={access_token} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {USER_AGENT}\r\n\
             Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await?;

        // Read the HTTP response header up to the blank line.
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            if stream.read(&mut byte).await? == 0 {
                bail!("dealer: connection closed during handshake");
            }
            head.push(byte[0]);
            if head.len() > 16 * 1024 {
                bail!("dealer: header too long");
            }
        }
        let head = String::from_utf8_lossy(&head);
        let status_line = head.lines().next().unwrap_or_default();
        if !status_line.contains(" 101") {
            bail!("dealer: handshake rejected ({status_line})");
        }
        let expected = base64_encode(&Sha1::digest(format!("{key}{WS_GUID}").as_bytes()));
        let accept_ok = head.lines().any(|l| {
            l.split_once(':')
                .is_some_and(|(k, v)| k.eq_ignore_ascii_case("sec-websocket-accept") && v.trim() == expected)
        });
        if !accept_ok {
            bail!("dealer: invalid Sec-WebSocket-Accept");
        }

        let (read, write) = tokio::io::split(stream);
        let (wtx, wrx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (mtx, mut mrx) = mpsc::unbounded_channel::<DealerMessage>();
        tokio::spawn(write_loop(write, wrx, rng));
        tokio::spawn(read_loop(read, wtx.clone(), mtx));

        // Periodic application-level ping.
        let ping = wtx.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if ping.send(frame_text(br#"{"type":"ping"}"#)).is_err() {
                    break;
                }
            }
        });

        // The first message carries the connection ID.
        let first = tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(m) = mrx.recv().await {
                if m.uri.starts_with("hm://pusher/v1/connections/") {
                    return Some(m);
                }
            }
            None
        })
        .await
        .map_err(|_| anyhow!("dealer: no connection ID"))?
        .ok_or_else(|| anyhow!("dealer closed before sending the connection ID"))?;
        let connection_id = first
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("spotify-connection-id"))
            .map(|(_, v)| v.clone())
            .ok_or_else(|| anyhow!("dealer: missing Spotify-Connection-Id header"))?;
        log::info!("dealer connected");
        Ok(Self {
            connection_id,
            messages: mrx,
            _writer: wtx,
        })
    }
}

/// Opcode prefix: text frame (before masking, which the write loop does).
fn frame_text(payload: &[u8]) -> Vec<u8> {
    let mut v = vec![0x1];
    v.extend_from_slice(payload);
    v
}

async fn write_loop(mut w: WriteHalf<TlsStream<TcpStream>>, mut rx: mpsc::UnboundedReceiver<Vec<u8>>, mut rng: Rng) {
    while let Some(msg) = rx.recv().await {
        let (opcode, payload) = (msg[0], &msg[1..]);
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | opcode);
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | len as u8);
        } else if len <= 0xffff {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask = rng.bytes::<4>();
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        if w.write_all(&frame).await.is_err() {
            break;
        }
        if opcode == 0x8 {
            break;
        }
    }
    let _ = w.shutdown().await;
}

async fn read_loop(
    mut r: ReadHalf<TlsStream<TcpStream>>,
    wtx: mpsc::UnboundedSender<Vec<u8>>,
    mtx: mpsc::UnboundedSender<DealerMessage>,
) {
    let mut assembled: Vec<u8> = Vec::new();
    loop {
        // Nobody is listening anymore: shut down cleanly.
        if mtx.is_closed() {
            break;
        }
        // We send a ping every 30 s: if nothing is received for 90 s,
        // the connection is considered dead.
        let mut h = [0u8; 2];
        match tokio::time::timeout(Duration::from_secs(90), r.read_exact(&mut h)).await {
            Ok(Ok(_)) => {}
            Ok(Err(_)) => break,
            Err(_) => {
                log::warn!("dealer: no data for 90 s");
                break;
            }
        }
        let fin = h[0] & 0x80 != 0;
        let opcode = h[0] & 0x0f;
        let masked = h[1] & 0x80 != 0;
        let mut len = (h[1] & 0x7f) as u64;
        if len == 126 {
            let mut b = [0u8; 2];
            if r.read_exact(&mut b).await.is_err() {
                break;
            }
            len = u16::from_be_bytes(b) as u64;
        } else if len == 127 {
            let mut b = [0u8; 8];
            if r.read_exact(&mut b).await.is_err() {
                break;
            }
            len = u64::from_be_bytes(b);
        }
        if len > 64 * 1024 * 1024 {
            log::warn!("dealer: frame too large ({len} bytes)");
            break;
        }
        let mut mask = [0u8; 4];
        if masked && r.read_exact(&mut mask).await.is_err() {
            break;
        }
        let mut payload = vec![0u8; len as usize];
        if r.read_exact(&mut payload).await.is_err() {
            break;
        }
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        match opcode {
            0x0 | 0x1 | 0x2 => {
                assembled.extend_from_slice(&payload);
                if fin {
                    let data = std::mem::take(&mut assembled);
                    if let Some(m) = parse_message(&data) {
                        if mtx.send(m).is_err() {
                            break;
                        }
                    }
                }
            }
            0x8 => break,
            0x9 => {
                let mut pong = vec![0xA];
                pong.extend_from_slice(&payload);
                let _ = wtx.send(pong);
            }
            _ => {}
        }
    }
    // Close frame: the write loop stops, which closes the channel and ends
    // the ping task (no ghost connection).
    let _ = wtx.send(vec![0x8, 0x03, 0xe8]);
    log::info!("dealer disconnected");
}

fn parse_message(data: &[u8]) -> Option<DealerMessage> {
    let v: serde_json::Value = serde_json::from_slice(data).ok()?;
    match v["type"].as_str()? {
        "message" => {}
        "pong" => return None,
        other => {
            log::debug!("dealer: ignoring message of type {other}");
            return None;
        }
    }
    if log::log_enabled!(log::Level::Debug) {
        let kinds: Vec<&str> = v["payloads"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|p| match p {
                        serde_json::Value::String(_) => "string",
                        serde_json::Value::Object(_) => "object",
                        serde_json::Value::Array(_) => "array",
                        _ => "other",
                    })
                    .collect()
            })
            .unwrap_or_default();
        let preview: String = v["payloads"]
            .as_array()
            .and_then(|a| a.first())
            .map(|p| p.to_string())
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        log::debug!(
            "dealer: message uri={} payload_kinds={kinds:?} preview={preview}",
            v["uri"].as_str().unwrap_or_default()
        );
    }
    let headers: HashMap<String, String> = v["headers"]
        .as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let mut payload = Vec::new();
    for p in v["payloads"].as_array().map(|a| a.as_slice()).unwrap_or_default() {
        match p {
            serde_json::Value::String(s) => payload.extend(base64_decode(s).ok()?),
            other => payload.extend(other.to_string().into_bytes()),
        }
    }
    let gzip = headers
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("gzip"));
    if gzip || payload.starts_with(&[0x1f, 0x8b]) {
        payload = gunzip(&payload).ok()?;
    }
    Some(DealerMessage {
        uri: v["uri"].as_str().unwrap_or_default().to_string(),
        headers,
        payload,
    })
}

/// Xorshift generator for WebSocket keys and frame masks
/// (the RFC doesn't require cryptographic randomness on the client side).
struct Rng(u64);

impl Rng {
    fn seeded() -> Self {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        Self(t ^ ((std::process::id() as u64) << 32) | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        for chunk in out.chunks_mut(8) {
            let v = self.next().to_le_bytes();
            chunk.copy_from_slice(&v[..chunk.len()]);
        }
        out
    }
}
