//! connect-state: playback state of every device on the account. Spotfox registers
//! as a Connect device (`PUT /connect-state/v1/devices/{id}` with the dealer's
//! `X-Spotify-Connection-Id`) and publishes every playback change so other clients
//! see it as the active device.

use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use flate2::Compression;
use flate2::write::GzEncoder;
use parking_lot::RwLock;
use reqwest::Method;
use tokio::sync::watch;

use super::dealer::Dealer;
use super::inflate::gunzip;
use super::pb::{Msg, Writer};
use super::session::CLIENT_ID;
use super::spclient::{Request, SpClient};

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct ProvidedTrack {
    pub uri: String,
    pub provider: String,
}

/// Simplified view of the connect-state `Cluster`.
#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct ClusterState {
    pub active_device_id: String,
    pub context_uri: String,
    pub track: Option<ProvidedTrack>,
    pub is_playing: bool,
    pub is_paused: bool,
    pub shuffle: bool,
    pub repeat_context: bool,
    pub repeat_track: bool,
    pub position_ms: i64,
    pub timestamp_ms: i64,
    pub duration_ms: i64,
    pub next_tracks: Vec<ProvidedTrack>,
    pub devices: Vec<(String, String)>,
}

fn provided(m: Msg) -> ProvidedTrack {
    ProvidedTrack {
        uri: m.string(1),
        provider: m.string(6),
    }
}

/// Decodes a `Cluster` message.
pub fn parse_cluster(data: &[u8]) -> ClusterState {
    let c = Msg::new(data);
    let ps = c.message(3);
    let opts = ps.message(16);
    let devices = c
        .messages(4)
        .map(|entry| {
            let info = entry.message(2);
            (entry.string(1), info.string(3))
        })
        .collect();
    ClusterState {
        active_device_id: c.string(2),
        context_uri: ps.string(2),
        track: ps.has(7).then(|| provided(ps.message(7))),
        is_playing: ps.boolean(12),
        is_paused: ps.boolean(13),
        shuffle: opts.boolean(1),
        repeat_context: opts.boolean(2),
        repeat_track: opts.boolean(3),
        position_ms: ps.int(10),
        timestamp_ms: ps.int(1),
        duration_ms: ps.int(11),
        next_tracks: ps
            .messages(20)
            .map(provided)
            .filter(|t| t.uri.starts_with("spotify:track:") || t.uri.starts_with("spotify:episode:"))
            .collect(),
        devices,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

static DEVICE_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The name shown in Spotify Connect, from the settings (set once at startup).
pub fn set_device_name(name: &str) {
    let name = name.trim();
    if !name.is_empty() {
        let _ = DEVICE_NAME.set(name.to_string());
    }
}

fn device_name() -> String {
    if let Some(name) = DEVICE_NAME.get() {
        return name.clone();
    }
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "PC".into())
}

fn fnv64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn stable_uid(uri: &str) -> String {
    let h = fnv64(uri);
    let h2 = fnv64(&format!("#{uri}"));
    format!("{h:016x}{:04x}", (h2 >> 48) as u16)
}

fn uuidish(seed: &str) -> String {
    let v = ((fnv64(seed) as u128) << 64) | fnv64(&format!("{seed}#")) as u128;
    let s = format!("{v:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &s[0..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..32]
    )
}

fn context_uri(st: &LocalPlaybackState) -> String {
    if st.context_uri.starts_with("spotify:") {
        st.context_uri.clone()
    } else {
        "spotify:web-api".to_string()
    }
}

fn queue_hash(st: &LocalPlaybackState) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for uri in std::iter::once(st.track_uri.as_str()).chain(st.next_tracks.iter().map(String::as_str)) {
        for b in uri.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h}")
}

/// Local playback state to publish to the Connect cluster.
#[derive(Debug, Clone, Default)]
pub struct LocalPlaybackState {
    pub track_uri: String,
    pub context_uri: String,
    pub duration_ms: u32,
    pub position_ms: u32,
    pub playing: bool,
    pub paused: bool,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat_context: bool,
    pub repeat_track: bool,
    pub track_index: u32,
    pub track_instance: u64,
    pub next_tracks: Vec<String>,
    pub active: bool,
}

pub struct ConnectState {
    sp: Arc<SpClient>,
    pub observer_id: String,
    device_id: String,
    session_id: RwLock<String>,
    connection_id: RwLock<String>,
    cluster: RwLock<Option<ClusterState>>,
    changes: watch::Sender<u64>,
    shutdown: watch::Sender<bool>,
    last_state: RwLock<Option<LocalPlaybackState>>,
    playback_id: RwLock<String>,
    queue_revision: RwLock<String>,
    active_since: RwLock<Option<u64>>,
    local_active: AtomicBool,
}

fn session_id() -> String {
    const CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    (0..22)
        .map(|_| CHARS[rand::random_range(0..CHARS.len())] as char)
        .collect()
}

fn map_entry(w: &mut Writer, field: u32, key: &str, value: &str) {
    let mut e = Writer::new();
    e.string(1, key).string(2, value);
    w.message(field, &e);
}

impl ConnectState {
    /// Starts Connect handling (dealer + state publishing) as a background task.
    pub fn start(sp: Arc<SpClient>) -> Arc<Self> {
        let device_id = sp.session.device_id.clone();
        let (changes, _) = watch::channel(0);
        let (shutdown, _) = watch::channel(false);
        let state = Arc::new(Self {
            sp,
            observer_id: device_id.clone(),
            device_id,
            session_id: RwLock::new(session_id()),
            connection_id: RwLock::new(String::new()),
            cluster: RwLock::new(None),
            changes,
            shutdown,
            last_state: RwLock::new(None),
            playback_id: RwLock::new(String::new()),
            queue_revision: RwLock::new(String::new()),
            active_since: RwLock::new(None),
            local_active: AtomicBool::new(false),
        });
        let s = state.clone();
        tokio::spawn(async move { s.run().await });
        state
    }

    pub fn cluster(&self) -> Option<ClusterState> {
        self.cluster.read().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn is_local_active(&self) -> bool {
        self.local_active.load(Ordering::Relaxed)
    }

    fn store_raw(&self, c: ClusterState) {
        *self.cluster.write() = Some(c);
        self.changes.send_modify(|n| *n += 1);
    }

    fn store_update(&self, c: ClusterState) {
        if !c.active_device_id.is_empty() && c.active_device_id != self.device_id {
            if self.local_active.swap(false, Ordering::Relaxed) {
                log::info!(
                    "connect-state: another device is active ({}) — Spotfox going inactive",
                    c.active_device_id
                );
            }
            self.active_since.write().take();
            if let Some(st) = self.last_state.write().as_mut() {
                st.active = false;
                st.playing = false;
                st.paused = false;
            }
        }
        self.store_raw(c);
    }

    async fn run(self: Arc<Self>) {
        let mut failures = 0u32;
        let mut shutdown = self.shutdown.subscribe();
        loop {
            if *shutdown.borrow() {
                break;
            }
            let started = std::time::Instant::now();
            match self.session_once().await {
                Ok(()) => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
                Err(e) => log::warn!("connect-state: {e:#}"),
            }
            if *shutdown.borrow() {
                break;
            }
            failures = if started.elapsed() > Duration::from_secs(60) {
                0
            } else {
                failures + 1
            };
            let delay = Duration::from_secs((2u64 << failures.min(5)).min(60));
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = shutdown.changed() => {}
            }
        }
    }

    /// Stops the Connect loop (disconnects from the dealer, no more reconnects).
    pub fn stop(&self) {
        let _ = self.shutdown.send(true);
    }

    /// One full dealer connection: register, then listen until it drops.
    async fn session_once(&self) -> Result<()> {
        if *self.shutdown.borrow() {
            return Ok(());
        }
        let token = self.sp.session.access_token().await?;
        // A server that accepts the connection and then stays silent must not
        // keep Connect down until the app restarts: the reconnect loop retries.
        let mut dealer = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            Dealer::connect(self.sp.session.dealer_host(), &token),
        )
        .await
        .map_err(|_| anyhow::anyhow!("dealer: connection timed out"))??;
        let conn_id = dealer.connection_id.clone();
        self.set_connection(&conn_id).await?;
        let mut shutdown = self.shutdown.subscribe();
        loop {
            if *shutdown.borrow() {
                return Ok(());
            }
            tokio::select! {
                msg = dealer.messages.recv() => {
                    let Some(msg) = msg else { break };
                    if msg.uri.starts_with("hm://connect-state/v1/cluster") {
                        let update = Msg::new(&msg.payload);
                        if update.has(1) {
                            let c = parse_cluster(update.bytes(1));
                            log::debug!(
                                "connect-state: push cluster reason={} active={} track={:?} playing={} paused={} pos={}",
                                update.int(2),
                                c.active_device_id,
                                c.track.as_ref().map(|t| t.uri.clone()),
                                c.is_playing,
                                c.is_paused,
                                c.position_ms
                            );
                            self.store_update(c);
                        }
                    } else if msg.uri.starts_with("hm://pusher/v1/connections/") {
                        if let Some(id) = msg.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("spotify-connection-id")) {
                            let new_id = id.1.clone();
                            if new_id != *self.connection_id.read() {
                                self.set_connection(&new_id).await?;
                            }
                        }
                    }
                }
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                }
            }
        }
        if *self.shutdown.borrow() {
            return Ok(());
        }
        Err(anyhow!("dealer closed"))
    }

    /// Updates the connection_id, registers the device (NEW_DEVICE), then
    /// republishes the active state if local playback was in progress.
    async fn set_connection(&self, conn_id: &str) -> Result<()> {
        *self.connection_id.write() = conn_id.to_string();
        let resp = self.put_new_device(conn_id).await?;
        if let Some(c) = resp {
            self.store_raw(c);
        }
        let pending = self.last_state.read().clone();
        if let Some(st) = pending.filter(|s| s.active) {
            self.local_active.store(true, Ordering::Relaxed);
            let started = *self.active_since.read();
            if let Ok(Some(c)) = self.put_playback_state(&st, 4, true, started).await {
                self.store_raw(c);
            }
        } else {
            self.local_active.store(false, Ordering::Relaxed);
        }
        Ok(())
    }

    fn capabilities(&self) -> Writer {
        let mut caps = Writer::new();
        let mut hifi = Writer::new();
        hifi.int(1, 1).int(2, 1).int(3, 1);
        caps.boolean(2, true) // can_be_player
            .boolean(5, true) // gaia_eq_connect_id
            .boolean(6, true) // supports_logout
            .boolean(7, true) // is_observable
            .int(8, 64) // volume_steps
            .string(9, "audio/ad")
            .string(9, "audio/audio")
            .string(9, "audio/episode")
            .string(9, "audio/episode+track")
            .string(9, "audio/interruption")
            .string(9, "audio/local")
            .string(9, "audio/media")
            .string(9, "audio/podcast-chapter")
            .string(9, "audio/track")
            .string(9, "audio/user-highlight")
            .string(9, "video/ad")
            .string(9, "video/episode")
            .string(9, "video/podcast-chapter")
            .string(9, "video/track")
            .string(9, "video/user-highlight")
            .boolean(10, true) // command_acks
            .boolean(15, true) // supports_playlist_v2
            .boolean(16, true) // is_controllable
            .boolean(17, true) // supports_external_episodes
            .boolean(18, true) // supports_set_backend_metadata
            .boolean(19, true) // supports_transfer_command
            .boolean(20, true) // supports_command_request
            .boolean(22, true) // needs_full_player_state
            .boolean(23, true) // supports_gzip_pushes
            .boolean(25, true) // supports_set_options_command
            .message(26, &hifi) // supports_hifi
            .boolean(29, true) // supports_dj
            .int(30, 5) // supported_audio_quality = HIFI
            .boolean(33, true)
            .boolean(34, true)
            .boolean(35, true)
            .boolean(36, true)
            .boolean(37, true)
            .boolean(38, true)
            .boolean(39, true)
            .boolean(40, true)
            .boolean(41, true)
            .boolean(42, true)
            .boolean(43, true);
        caps
    }

    fn device_info(&self, volume: f32) -> Writer {
        let caps = self.capabilities();
        let vol = (volume.clamp(0.0, 1.0) * 65535.0).round() as i64;
        let mut info = Writer::new();
        info.boolean(1, true) // can_play
            .int(2, vol)
            .string(3, &device_name())
            .message(4, &caps)
            .string(6, "1.3.13.2972.g6a2b09afd11e")
            .int(7, 1) // DeviceType COMPUTER
            .string(9, "3.2.6") // spirc_version
            .string(10, &self.device_id)
            .string(13, CLIENT_ID)
            .string(14, "spotify")
            .string(15, "PC desktop");
        map_entry(&mut info, 16, "debug_level", "1");
        info
    }

    fn private_device_info(&self) -> Writer {
        let mut p = Writer::new();
        p.string(1, "Windows 10 (10.0.26100; x64)");
        p
    }

    fn player_state(&self, st: Option<&LocalPlaybackState>, now: u64) -> Writer {
        let mut ps = Writer::new();
        ps.int(1, now as i64);
        let mut origin = Writer::new();
        origin.string(1, "your_library").string(5, "your_library");
        if let Some(st) = st {
            let ctx = context_uri(st);
            let url = format!("context://{ctx}");
            ps.string(2, &ctx).string(3, &url);
            ps.message(4, &Writer::new()); // context_restrictions
            ps.message(5, &origin);
            let (is_playing, is_paused, is_buffering, speed) = if st.paused {
                (true, true, true, 0.0f64)
            } else if st.playing {
                (true, false, false, 1.0f64)
            } else {
                (false, false, false, 0.0f64)
            };
            let playback_id = self.playback_id.read().clone();
            let page_id = uuidish(&format!("page:{playback_id}:{}", st.track_uri));
            let interaction_id = uuidish(&format!("interaction:{playback_id}:{}", st.track_uri));
            let mut tr = Writer::new();
            tr.string(1, &st.track_uri)
                .string(2, &stable_uid(&format!("{playback_id}:{}", st.track_uri)))
                .string(6, "context");
            map_entry(&mut tr, 3, "requested_uri", &st.track_uri);
            map_entry(&mut tr, 3, "provider", "context");
            map_entry(&mut tr, 3, "context_uri", &ctx);
            map_entry(&mut tr, 3, "duration", &st.duration_ms.to_string());
            map_entry(&mut tr, 3, "playback_speed", &format!("{speed:.6}"));
            map_entry(&mut tr, 3, "track_player", "audio");
            map_entry(&mut tr, 3, "media.type", "audio");
            map_entry(&mut tr, 3, "position", &st.position_ms.to_string());
            map_entry(&mut tr, 3, "page_instance_id", &page_id);
            map_entry(&mut tr, 3, "interaction_id", &interaction_id);
            ps.message(7, &tr);
            if !playback_id.is_empty() {
                ps.string(8, &playback_id);
            }
            if speed != 0.0 {
                ps.double(9, speed);
            }
            if st.position_ms > 0 {
                ps.int(10, st.position_ms as i64);
            }
            if st.duration_ms > 0 {
                ps.int(11, st.duration_ms as i64);
            }
            if is_playing {
                ps.boolean(12, true);
            }
            if is_paused {
                ps.boolean(13, true);
            }
            if is_buffering {
                ps.boolean(14, true);
            }
            let mut opts = Writer::new();
            if st.shuffle {
                opts.boolean(1, true);
            }
            if st.repeat_context {
                opts.boolean(2, true);
            }
            if st.repeat_track {
                opts.boolean(3, true);
            }
            if speed != 0.0 {
                opts.float(4, speed as f32);
            }
            map_entry(&mut opts, 5, "context_enhancement", "NONE");
            map_entry(&mut opts, 5, "jam", "off");
            ps.message(16, &opts);
            let mut restr = Writer::new();
            restr
                .string(2, "not_paused")
                .string(25, "not_supported_by_content_type")
                .string(31, "already_set");
            ps.message(17, &restr);
            ps.message(18, &Writer::new()); // suppressions
            for (i, uri) in st.next_tracks.iter().enumerate() {
                let mut nt = Writer::new();
                nt.string(1, uri)
                    .string(2, &stable_uid(&format!("{uri}:{i}")))
                    .string(6, "context");
                map_entry(&mut nt, 3, "requested_uri", uri);
                map_entry(&mut nt, 3, "provider", "context");
                map_entry(&mut nt, 3, "context_uri", &ctx);
                map_entry(&mut nt, 3, "media.type", "audio");
                map_entry(&mut nt, 3, "page_instance_id", &page_id);
                map_entry(&mut nt, 3, "interaction_id", &interaction_id);
                ps.message(20, &nt);
            }
            let is_liked = ctx.ends_with(":collection");
            let owner = ctx
                .strip_prefix("spotify:user:")
                .and_then(|s| s.split(':').next())
                .unwrap_or_default();
            let collection_uri = if is_liked { ctx.as_str() } else { "" };
            map_entry(&mut ps, 21, "play_source", "state_restore");
            map_entry(&mut ps, 21, "reporting.uri", &ctx);
            map_entry(&mut ps, 21, "context_owner", owner);
            map_entry(
                &mut ps,
                21,
                "context_description",
                if is_liked { "Liked Songs" } else { "Playlist" },
            );
            map_entry(
                &mut ps,
                21,
                "format_list_type",
                if is_liked { "liked-songs" } else { "playlist" },
            );
            map_entry(&mut ps, 21, "ignore_enhance_lens", "true");
            map_entry(&mut ps, 21, "enhanced_context", "false");
            map_entry(&mut ps, 21, "mixer_enabled", "true");
            map_entry(&mut ps, 21, "initiated_from_list_play_esperanto", "true");
            map_entry(&mut ps, 21, "switch_liked_songs_url_dynamically", "false");
            map_entry(&mut ps, 21, "liked_songs_collection_uri", collection_uri);
            map_entry(&mut ps, 21, "image_url", "");
            map_entry(&mut ps, 21, "player_filter_info", "CDY=");
            map_entry(&mut ps, 21, "player.arch", "3");
            map_entry(&mut ps, 21, "playlist_number_of_episodes", "0");
            map_entry(
                &mut ps,
                21,
                "playlist_number_of_tracks",
                &(st.next_tracks.len() + 1).to_string(),
            );
            map_entry(
                &mut ps,
                21,
                "playlist_volatile_context_id",
                &stable_uid(&format!("volatile:{playback_id}:{ctx}")),
            );
            ps.string(23, &self.session_id.read().clone());
            let queue_revision = self.queue_revision.read().clone();
            if !queue_revision.is_empty() {
                ps.string(24, &queue_revision);
            }
            let mut quality = Writer::new();
            quality
                .int(1, 4)
                .int(2, 4)
                .int(3, 4)
                .int(4, 1)
                .int(5, 1)
                .int(6, 6)
                .int(7, 1);
            ps.message(32, &quality);
            for sig in [
                "speed-preview",
                "automix-preview",
                "stop-automix-preview",
                "stop-speed-preview",
                "list-next-page",
            ] {
                ps.string(33, sig);
            }
        } else {
            ps.message(4, &Writer::new());
            ps.message(5, &Writer::new());
            ps.message(16, &Writer::new())
                .message(17, &Writer::new())
                .message(18, &Writer::new());
            ps.string(24, "0");
            ps.string(23, &self.session_id.read().clone());
        }
        ps
    }

    fn transfer_state(&self, st: &LocalPlaybackState, now: u64, origin: &Writer) -> Writer {
        let ctx = context_uri(st);
        let playback_id = self.playback_id.read().clone();
        let uid = stable_uid(&format!("{playback_id}:{}", st.track_uri));
        let page_id = uuidish(&format!("page:{playback_id}:{}", st.track_uri));
        let interaction_id = uuidish(&format!("interaction:{playback_id}:{}", st.track_uri));
        let (is_paused, speed) = if st.paused {
            (true, 0.0f64)
        } else if st.playing {
            (false, 1.0f64)
        } else {
            (true, 0.0f64)
        };
        let mut opts = Writer::new();
        if st.shuffle {
            opts.boolean(1, true);
        }
        if st.repeat_context {
            opts.boolean(2, true);
        }
        if st.repeat_track {
            opts.boolean(3, true);
        }
        if speed != 0.0 {
            opts.float(4, speed as f32);
        }
        map_entry(&mut opts, 5, "context_enhancement", "NONE");
        map_entry(&mut opts, 5, "jam", "off");

        let mut ct = Writer::new();
        ct.string(1, &st.track_uri).string(2, &uid);
        map_entry(&mut ct, 4, "requested_uri", &st.track_uri);
        map_entry(&mut ct, 4, "provider", "context");
        map_entry(&mut ct, 4, "context_uri", &ctx);
        map_entry(&mut ct, 4, "duration", &st.duration_ms.to_string());
        map_entry(&mut ct, 4, "playback_speed", &format!("{speed:.6}"));
        map_entry(&mut ct, 4, "track_player", "audio");
        map_entry(&mut ct, 4, "media.type", "audio");
        map_entry(&mut ct, 4, "position", &st.position_ms.to_string());
        map_entry(&mut ct, 4, "page_instance_id", &page_id);
        map_entry(&mut ct, 4, "interaction_id", &interaction_id);

        let mut playback = Writer::new();
        playback.int(1, now as i64).int(2, st.position_ms as i64);
        if speed != 0.0 {
            playback.double(3, speed);
        }
        playback.boolean(4, is_paused).message(5, &ct);

        let mut context = Writer::new();
        context.string(1, &ctx).string(2, &format!("context://{ctx}"));
        map_entry(
            &mut context,
            3,
            "context_description",
            if ctx.ends_with(":collection") {
                "Liked Songs"
            } else {
                "Playlist"
            },
        );

        let mut session = Writer::new();
        session.message(1, origin).message(2, &context).string(3, &uid);
        session.message(4, &opts).message(5, &Writer::new());
        session.string(9, &self.session_id.read().clone());

        let mut queue = Writer::new();
        queue.boolean(2, false);

        let mut ts = Writer::new();
        ts.message(1, &opts)
            .message(2, &playback)
            .message(3, &session)
            .message(4, &queue);
        ts
    }

    async fn send_state(&self, conn_id: &str, body: Vec<u8>) -> Result<Vec<u8>> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&body)?;
        let compressed = encoder.finish()?;
        let url = self.sp.url(&format!("/connect-state/v1/devices/{}", self.device_id));
        let origin = self.sp.url("");
        let body = self
            .sp
            .send(Request {
                method: Method::PUT,
                url,
                body: Some(compressed),
                content_type: "application/protobuf",
                accept: "",
                headers: vec![
                    ("X-Spotify-Connection-Id", conn_id.to_string()),
                    ("Origin", origin),
                    ("X-Client-Id", CLIENT_ID.to_string()),
                    ("Time-Zone", "UTC".to_string()),
                    (
                        "User-Agent",
                        "Spotify/131302972 Win32_x86_64/Windows 10 (10.0.26100; x64)".to_string(),
                    ),
                    ("Accept-Encoding", "gzip, deflate, br, zstd".to_string()),
                    ("Sec-Fetch-Site", "same-origin".to_string()),
                    ("Sec-Fetch-Mode", "no-cors".to_string()),
                    ("Sec-Fetch-Dest", "empty".to_string()),
                    ("Priority", "u=4, i".to_string()),
                    ("Content-Encoding", "gzip".to_string()),
                ],
            })
            .await?;
        Ok(if body.starts_with(&[0x1f, 0x8b]) {
            gunzip(&body)?
        } else {
            body
        })
    }

    /// `POST /connect-state/connectstate.ConnectStateService/PutVolume`
    /// (separate request the desktop client sends when the volume changes).
    async fn send_put_volume(&self, volume: u32) -> Result<()> {
        let mut msg = Writer::new();
        msg.string(1, &self.device_id).int(2, volume as i64).varint(5, now_ms());
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&msg.finish())?;
        let compressed = encoder.finish()?;
        let url = self.sp.url("/connect-state/connectstate.ConnectStateService/PutVolume");
        let origin = self.sp.url("");
        self.sp
            .send(Request {
                method: Method::POST,
                url,
                body: Some(compressed),
                content_type: "application/protobuf",
                accept: "",
                headers: vec![
                    ("Origin", origin),
                    ("X-Client-Id", CLIENT_ID.to_string()),
                    ("Time-Zone", "UTC".to_string()),
                    (
                        "User-Agent",
                        "Spotify/131302972 Win32_x86_64/Windows 10 (10.0.26100; x64)".to_string(),
                    ),
                    ("Accept-Encoding", "gzip, deflate, br, zstd".to_string()),
                    ("Sec-Fetch-Site", "same-origin".to_string()),
                    ("Sec-Fetch-Mode", "no-cors".to_string()),
                    ("Sec-Fetch-Dest", "empty".to_string()),
                    ("Priority", "u=4, i".to_string()),
                    ("Content-Encoding", "gzip".to_string()),
                ],
            })
            .await?;
        Ok(())
    }

    async fn put_new_device(&self, conn_id: &str) -> Result<Option<ClusterState>> {
        let now = now_ms();
        let mut dev = Writer::new();
        dev.message(1, &self.device_info(0.5));
        dev.message(2, &self.player_state(None, now));
        dev.message(3, &self.private_device_info());
        let mut req = Writer::new();
        req.message(2, &dev)
            .int(3, 2) // MemberType CONNECT_STATE
            .boolean(4, false) // is_active
            .int(5, 3) // PutStateReason NEW_DEVICE
            .varint(12, now);
        log::info!("connect-state: registering device {}", self.device_id);
        let body = self.send_state(conn_id, req.finish()).await?;
        if body.is_empty() {
            Ok(None)
        } else {
            Ok(Some(parse_cluster(&body)))
        }
    }

    async fn put_playback_state(
        &self,
        st: &LocalPlaybackState,
        reason: i64,
        active: bool,
        started_playing_at: Option<u64>,
    ) -> Result<Option<ClusterState>> {
        let conn_id = self.connection_id.read().clone();
        if conn_id.is_empty() {
            return Err(anyhow!("missing dealer connection-id"));
        }
        let now = now_ms();
        let mut origin = Writer::new();
        origin.string(1, "your_library").string(5, "your_library");
        let mut dev = Writer::new();
        dev.message(1, &self.device_info(st.volume));
        dev.message(2, &self.player_state(Some(st), now));
        dev.message(3, &self.private_device_info());
        dev.bytes(4, &self.transfer_state(st, now, &origin).finish());
        let mut req = Writer::new();
        req.message(2, &dev)
            .int(3, 2) // MemberType CONNECT_STATE
            .boolean(4, active)
            .int(5, reason);
        if active {
            if let Some(started) = started_playing_at {
                req.varint(9, started);
            }
        }
        req.varint(12, now);
        let body = self.send_state(&conn_id, req.finish()).await?;
        if body.is_empty() {
            Ok(None)
        } else {
            Ok(Some(parse_cluster(&body)))
        }
    }

    /// Publishes the current playback state (PLAYER_STATE_CHANGED).
    pub async fn publish_playback(&self, state: LocalPlaybackState) -> Result<()> {
        let active = state.active;
        let now = now_ms();
        let (track_changed, queue_changed) = match self.last_state.read().as_ref() {
            Some(prev) => (
                (!prev.active && active)
                    || prev.track_uri != state.track_uri
                    || prev.track_index != state.track_index
                    || prev.track_instance != state.track_instance,
                prev.next_tracks != state.next_tracks || prev.context_uri != state.context_uri,
            ),
            None => (true, true),
        };
        if track_changed {
            *self.playback_id.write() = format!("{:032x}", rand::random::<u128>());
        }
        if track_changed || queue_changed {
            *self.queue_revision.write() = queue_hash(&state);
        }
        *self.last_state.write() = Some(state.clone());
        let started = if active {
            let mut since = self.active_since.write();
            Some(*since.get_or_insert(now))
        } else {
            self.active_since.write().take();
            None
        };
        self.local_active.store(active, Ordering::Relaxed);
        if self.connection_id.read().is_empty() {
            log::debug!("connect-state: state queued (dealer not connected yet)");
            return Ok(());
        }
        if let Some(c) = self.put_playback_state(&state, 4, active, started).await? {
            self.store_raw(c);
        }
        if active && track_changed {
            // Re-send the full state (settled playback, full queue) after the first PUT:
            // at 200 ms so remote clients follow quickly, and at 1.1 s like the desktop client.
            let sent_at = std::time::Instant::now();
            let mut last_sent = sent_at;
            let target_pid = self.playback_id.read().clone();
            for delay_ms in [200u64, 1100u64] {
                let target = sent_at + Duration::from_millis(delay_ms);
                let now_i = std::time::Instant::now();
                if target > now_i {
                    tokio::time::sleep(target - now_i).await;
                }
                let elapsed = last_sent.elapsed().as_millis().min(u32::MAX as u128) as u32;
                last_sent = std::time::Instant::now();
                let next = {
                    let mut guard = self.last_state.write();
                    match guard.as_mut() {
                        Some(cur)
                            if cur.active
                                && cur.track_uri == state.track_uri
                                && cur.track_instance == state.track_instance =>
                        {
                            if cur.playing && !cur.paused {
                                cur.position_ms = cur.position_ms.saturating_add(elapsed);
                                if cur.duration_ms > 0 {
                                    cur.position_ms = cur.position_ms.min(cur.duration_ms);
                                }
                            }
                            Some(cur.clone())
                        }
                        _ => None,
                    }
                };
                let Some(cur) = next else { continue };
                if self.playback_id.read().as_str() != target_pid {
                    continue;
                }
                let start = *self.active_since.read();
                if let Ok(Some(c)) = self.put_playback_state(&cur, 4, true, start).await {
                    self.store_raw(c);
                }
            }
        }
        Ok(())
    }

    /// Publishes a volume change (VOLUME_CHANGED + POST PutVolume).
    pub async fn publish_volume(&self, volume: f32) -> Result<()> {
        let raw = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u32;
        let mut changed = false;
        let state = {
            let mut guard = self.last_state.write();
            match guard.as_mut() {
                Some(st) => {
                    changed = raw(st.volume) != raw(volume);
                    st.volume = volume;
                    Some(st.clone())
                }
                None => None,
            }
        };
        let Some(st) = state else { return Ok(()) };
        if !st.active || self.connection_id.read().is_empty() || !changed {
            return Ok(());
        }
        let raw_volume = raw(st.volume);
        if let Err(e) = self.send_put_volume(raw_volume).await {
            log::debug!("connect-state: PutVolume: {e:#}");
        }
        let started = *self.active_since.read();
        if let Some(c) = self.put_playback_state(&st, 5, true, started).await? {
            self.store_raw(c);
        }
        Ok(())
    }

    /// Marks the device as inactive (`/inactive?notify=false`).
    pub async fn deactivate(&self) -> Result<()> {
        if let Some(st) = self.last_state.write().as_mut() {
            st.active = false;
            st.playing = false;
            st.paused = false;
        }
        self.local_active.store(false, Ordering::Relaxed);
        self.active_since.write().take();
        let conn_id = self.connection_id.read().clone();
        if conn_id.is_empty() {
            return Ok(());
        }
        let url = self.sp.url(&format!(
            "/connect-state/v1/devices/{}/inactive?notify=false",
            self.device_id
        ));
        self.sp
            .send(Request {
                method: Method::PUT,
                url,
                body: None,
                content_type: "",
                accept: "application/x-protobuf",
                headers: vec![("X-Spotify-Connection-Id", conn_id)],
            })
            .await?;
        Ok(())
    }

    /// Deletes the Connect device (logout / shutdown) and stops the Connect loop.
    pub async fn delete_device(&self) -> Result<()> {
        self.stop();
        self.local_active.store(false, Ordering::Relaxed);
        self.active_since.write().take();
        *self.last_state.write() = None;
        *self.cluster.write() = None;
        let url = self.sp.url(&format!("/connect-state/v1/devices/{}", self.device_id));
        self.sp
            .send(Request {
                method: Method::DELETE,
                url,
                body: None,
                content_type: "",
                accept: "application/x-protobuf",
                headers: vec![],
            })
            .await?;
        Ok(())
    }

    /// Sends a command to the active player (`endpoint`: add_to_queue, pause...).
    pub async fn command(&self, target: Option<&str>, command: serde_json::Value) -> Result<()> {
        let target = match target {
            Some(t) => t.to_string(),
            None => self
                .cluster()
                .map(|c| c.active_device_id)
                .filter(|d| !d.is_empty())
                .ok_or_else(|| anyhow!("no active device"))?,
        };
        let body = serde_json::json!({ "command": command });
        self.sp
            .post_json(
                &format!(
                    "/connect-state/v1/player/command/from/{}/to/{}",
                    self.observer_id, target
                ),
                &body,
            )
            .await?;
        Ok(())
    }

    pub async fn add_to_queue(&self, uri: &str, target: Option<&str>) -> Result<()> {
        self.command(
            target,
            serde_json::json!({
                "endpoint": "add_to_queue",
                "track": { "uri": uri, "metadata": { "is_queued": "true" }, "provider": "queue" },
                "logging_params": { "command_id": format!("{:032x}", now_ms() as u128 * 2654435761) },
            }),
        )
        .await
    }
}
