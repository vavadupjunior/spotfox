//! Audio streaming: track file lookup, audio key exchange over HTTP/protobuf,
//! CDN download, decryption and the on-disk audio cache.

// Generated code: not formatted or linted (clippy takes very long on its huge functions).
#[rustfmt::skip]
#[allow(clippy::all, clippy::pedantic, clippy::nursery)]
mod native;
pub mod transform;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};

/// Special quality value the UI requests for Lossless (FLAC).
pub const LOSSLESS_KBPS: u16 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum AudioFormat {
    OggVorbis96 = 0,
    OggVorbis160 = 1,
    OggVorbis320 = 2,
    Mp3256 = 3,
    Mp3320 = 4,
    Mp3160 = 5,
    Mp396 = 6,
    Mp3160Enc = 7,
    Aac24 = 8,
    Aac48 = 9,
    Mp4128 = 10,
    Mp4256 = 11,
    Mp4128Dual = 12,
    Mp4256Dual = 13,
    FlacFlac = 16,
    Mp4Flac = 17,
    XheAac24 = 18,
    XheAac16 = 19,
    XheAac12 = 20,
    FlacFlac24 = 22,
}

impl AudioFormat {
    pub fn from_id(n: u32) -> Option<Self> {
        match n {
            0 => Some(Self::OggVorbis96),
            1 => Some(Self::OggVorbis160),
            2 => Some(Self::OggVorbis320),
            3 => Some(Self::Mp3256),
            4 => Some(Self::Mp3320),
            5 => Some(Self::Mp3160),
            6 => Some(Self::Mp396),
            7 => Some(Self::Mp3160Enc),
            8 => Some(Self::Aac24),
            9 => Some(Self::Aac48),
            10 => Some(Self::Mp4128),
            11 => Some(Self::Mp4256),
            12 => Some(Self::Mp4128Dual),
            13 => Some(Self::Mp4256Dual),
            16 => Some(Self::FlacFlac),
            17 => Some(Self::Mp4Flac),
            18 => Some(Self::XheAac24),
            19 => Some(Self::XheAac16),
            20 => Some(Self::XheAac12),
            22 => Some(Self::FlacFlac24),
            _ => None,
        }
    }
}

// Minimal protobuf codec

mod proto {
    pub fn encode_varint(value: u64, buf: &mut Vec<u8>) {
        let mut v = value;
        loop {
            let byte = (v & 0x7F) as u8;
            v >>= 7;
            if v == 0 {
                buf.push(byte);
                return;
            }
            buf.push(byte | 0x80);
        }
    }

    pub fn decode_varint(data: &[u8], pos: &mut usize) -> Option<u64> {
        let mut result = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = *data.get(*pos)?;
            *pos += 1;
            result |= ((byte & 0x7F) as u64) << shift;
            if byte & 0x80 == 0 {
                return Some(result);
            }
            shift += 7;
            if shift >= 64 {
                return None;
            }
        }
    }

    pub fn field_varint(tag: u32, value: u64, buf: &mut Vec<u8>) {
        encode_varint(((tag as u64) << 3) | 0, buf);
        encode_varint(value, buf);
    }

    pub fn field_bytes(tag: u32, data: &[u8], buf: &mut Vec<u8>) {
        encode_varint(((tag as u64) << 3) | 2, buf);
        encode_varint(data.len() as u64, buf);
        buf.extend_from_slice(data);
    }

    pub fn decode_tag(data: &[u8], pos: &mut usize) -> Option<(u32, u8)> {
        let v = decode_varint(data, pos)?;
        Some(((v >> 3) as u32, (v & 0x7) as u8))
    }

    pub fn read_fixed32(data: &[u8], pos: &mut usize) -> Option<f32> {
        let b = data.get(*pos..*pos + 4)?;
        *pos += 4;
        Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn read_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
        let len = decode_varint(data, pos)? as usize;
        if *pos + len > data.len() {
            return None;
        }
        let slice = &data[*pos..*pos + len];
        *pos += len;
        Some(slice)
    }

    pub fn skip(data: &[u8], wire_type: u8, pos: &mut usize) -> Option<()> {
        match wire_type {
            0 => {
                decode_varint(data, pos)?;
            }
            1 => {
                *pos = (*pos).checked_add(8)?;
            }
            2 => {
                read_bytes(data, pos)?;
            }
            5 => {
                *pos = (*pos).checked_add(4)?;
            }
            _ => return None,
        }
        if *pos > data.len() {
            return None;
        }
        Some(())
    }
}

fn dump_proto(label: &str, data: &[u8], depth: usize) {
    let indent = "  ".repeat(depth);
    let mut pos = 0;
    while pos < data.len() {
        let Some((tag, wt)) = proto::decode_tag(data, &mut pos) else {
            break;
        };
        match wt {
            0 => {
                let Some(v) = proto::decode_varint(data, &mut pos) else {
                    break;
                };
                log::debug!("{indent}{label}.{tag}: varint = {v}");
            }
            2 => {
                let Some(b) = proto::read_bytes(data, &mut pos) else {
                    break;
                };
                if b.len() <= 64 {
                    if let Ok(s) = std::str::from_utf8(b) {
                        if s.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
                            log::debug!("{indent}{label}.{tag}: str({}) = \"{s}\"", b.len());
                            continue;
                        }
                    }
                    log::debug!("{indent}{label}.{tag}: bytes({}) = {}", b.len(), hex::encode(b));
                } else {
                    log::debug!("{indent}{label}.{tag}: bytes({})", b.len());
                }
                if depth < 2 {
                    dump_proto(label, b, depth + 1);
                }
            }
            1 => {
                pos += 8;
                log::debug!("{indent}{label}.{tag}: fixed64");
            }
            5 => {
                pos += 4;
                log::debug!("{indent}{label}.{tag}: fixed32");
            }
            _ => break,
        }
    }
}

// Base62 (Spotify ID <-> 16-byte GID)

const BASE62: &[u8; 62] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

fn id_to_gid(spotify_id: &str) -> Result<[u8; 16]> {
    let mut val = 0u128;
    for &ch in spotify_id.as_bytes() {
        let digit = BASE62
            .iter()
            .position(|&c| c == ch)
            .ok_or_else(|| anyhow!("invalid base62 character: {}", ch as char))?;
        val = val
            .checked_mul(62)
            .and_then(|v| v.checked_add(digit as u128))
            .ok_or_else(|| anyhow!("base62 overflow"))?;
    }
    Ok(val.to_be_bytes())
}

fn parse_track_uri(uri: &str) -> Result<String> {
    let id = uri
        .strip_prefix("spotify:track:")
        .or_else(|| uri.rsplit('/').next())
        .unwrap_or(uri);
    let gid = id_to_gid(id)?;
    Ok(hex::encode(gid))
}

#[derive(Debug, Clone)]
pub struct TrackFile {
    pub file_id: String,
    pub format: AudioFormat,
    pub format_idx: u32,
}

#[derive(Debug, Clone)]
pub struct TrackFiles {
    pub files: Vec<TrackFile>,
    pub media_uuid: [u8; 16],
    pub normalization: Option<NormalizationParams>,
}

/// The file's Spotify loudness (LUFS) and true peak (dBFS).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct NormalizationParams {
    pub loudness_db: f32,
    pub true_peak_db: f32,
}

impl NormalizationParams {
    /// Linear gain that brings the track to `target_lufs` without exceeding 0 dBFS.
    pub fn gain_factor(&self, target_lufs: f32) -> f32 {
        if !self.loudness_db.is_finite() || !self.true_peak_db.is_finite() {
            return 1.0;
        }
        let gain_db = target_lufs - self.loudness_db;
        // Clipping protection: peak (dBFS) + gain <= 0 dB.
        let gain_db = gain_db.min(-self.true_peak_db);
        let gain_db = gain_db.clamp(-24.0, 24.0);
        10f32.powf(gain_db / 20.0)
    }
}

#[derive(Debug, Clone)]
pub struct PlayableAudio {
    pub ogg: Vec<u8>,
    pub normalization: Option<NormalizationParams>,
}

#[derive(Debug)]
pub struct KeyResponse {
    pub obfuscated_key: [u8; 16],
    pub metadata: Vec<u8>,
}

fn parse_original_audio_from_track(data: &[u8]) -> Option<[u8; 16]> {
    let mut pos = 0;
    while pos < data.len() {
        let (tag, wt) = proto::decode_tag(data, &mut pos)?;
        if (tag == 23 || tag == 24) && wt == 2 {
            let msg = proto::read_bytes(data, &mut pos)?;
            if let Some(uuid) = parse_original_audio_uuid(msg) {
                return Some(uuid);
            }
        } else {
            proto::skip(data, wt, &mut pos)?;
        }
    }
    None
}

fn parse_original_audio_uuid(msg: &[u8]) -> Option<[u8; 16]> {
    let mut pos = 0;
    while pos < msg.len() {
        let (tag, wt) = proto::decode_tag(msg, &mut pos)?;
        if tag == 1 && wt == 2 {
            let b = proto::read_bytes(msg, &mut pos)?;
            if b.len() == 16 {
                let mut arr = [0u8; 16];
                arr.copy_from_slice(b);
                return Some(arr);
            }
        } else {
            proto::skip(msg, wt, &mut pos)?;
        }
    }
    None
}

fn uri_id_from_gid(gid_hex: &str) -> Result<String> {
    let bytes = hex::decode(gid_hex)?;
    ensure!(bytes.len() == 16, "gid must be 16 bytes");
    let mut val = 0u128;
    for &b in &bytes {
        val = (val << 8) | b as u128;
    }
    let mut chars = Vec::with_capacity(22);
    while val > 0 {
        chars.push(BASE62[(val % 62) as usize]);
        val /= 62;
    }
    while chars.len() < 22 {
        chars.push(b'0');
    }
    chars.reverse();
    Ok(String::from_utf8(chars)?)
}

/// AUDIO_FILES extension (extended-metadata kind=5): field 1 = repeated
/// AudioFileEntry, field 2 = file normalization, field 3 = album normalization.
struct AudioFilesExt {
    files: Vec<TrackFile>,
    normalization: Option<NormalizationParams>,
    album_normalization: Option<NormalizationParams>,
}

fn parse_normalization_params(data: &[u8]) -> Option<NormalizationParams> {
    let mut params = NormalizationParams::default();
    let mut has_value = false;
    let mut pos = 0;
    while pos < data.len() {
        let (tag, wt) = proto::decode_tag(data, &mut pos)?;
        match (tag, wt) {
            (1, 5) => {
                params.loudness_db = proto::read_fixed32(data, &mut pos)?;
                has_value = true;
            }
            (2, 5) => {
                params.true_peak_db = proto::read_fixed32(data, &mut pos)?;
                has_value = true;
            }
            _ => proto::skip(data, wt, &mut pos)?,
        }
    }
    (has_value && (params.loudness_db != 0.0 || params.true_peak_db != 0.0)).then_some(params)
}

fn parse_audio_files_ext(data: &[u8]) -> Result<AudioFilesExt> {
    let mut ext = AudioFilesExt {
        files: Vec::new(),
        normalization: None,
        album_normalization: None,
    };
    let mut pos = 0;
    while pos < data.len() {
        let (tag, wt) = proto::decode_tag(data, &mut pos).ok_or_else(|| anyhow!("audio_files truncated"))?;
        match (tag, wt) {
            (1, 2) => {
                let entry = proto::read_bytes(data, &mut pos).ok_or_else(|| anyhow!("entry truncated"))?;
                if let Some(tf) = parse_audio_file_entry(entry) {
                    ext.files.push(tf);
                }
            }
            (2, 2) => {
                let b = proto::read_bytes(data, &mut pos).ok_or_else(|| anyhow!("file normalization truncated"))?;
                ext.normalization = parse_normalization_params(b);
            }
            (3, 2) => {
                let b = proto::read_bytes(data, &mut pos).ok_or_else(|| anyhow!("album normalization truncated"))?;
                ext.album_normalization = parse_normalization_params(b);
            }
            _ => proto::skip(data, wt, &mut pos).ok_or_else(|| anyhow!("skip af"))?,
        }
    }
    Ok(ext)
}

/// Parses an AudioFileEntry: field 1 = msg(file_ref), field 4 = varint(size)
fn parse_audio_file_entry(data: &[u8]) -> Option<TrackFile> {
    let mut pos = 0;
    while pos < data.len() {
        let (tag, wt) = proto::decode_tag(data, &mut pos)?;
        if tag == 1 && wt == 2 {
            let inner = proto::read_bytes(data, &mut pos)?;
            return parse_audio_file_ref(inner);
        } else {
            proto::skip(data, wt, &mut pos)?;
        }
    }
    None
}

/// Parses a FileRef: field 1 = bytes(20) file_id, field 2 = varint format_index
fn parse_audio_file_ref(data: &[u8]) -> Option<TrackFile> {
    let mut file_id: Option<Vec<u8>> = None;
    let mut format_idx: Option<u32> = None;
    let mut pos = 0;
    while pos < data.len() {
        let (tag, wt) = proto::decode_tag(data, &mut pos)?;
        match (tag, wt) {
            (1, 2) => {
                file_id = Some(proto::read_bytes(data, &mut pos)?.to_vec());
            }
            (2, 0) => {
                format_idx = Some(proto::decode_varint(data, &mut pos)? as u32);
            }
            _ => {
                proto::skip(data, wt, &mut pos)?;
            }
        }
    }
    let fid = file_id?;
    if fid.len() != 20 {
        return None;
    }
    let idx = format_idx?;
    // Unknown format indices still carry a usable file_id: treat them as Ogg 320.
    let fmt = AudioFormat::from_id(idx).unwrap_or(AudioFormat::OggVorbis320);
    log::debug!("  file_id={} format_idx={idx} -> {:?}", hex::encode(&fid), fmt);
    Some(TrackFile {
        file_id: hex::encode(&fid),
        format: fmt,
        format_idx: idx,
    })
}

// Key request / response and storage-resolve

/// Fixed client token sent as field 2 of the key request; it must be one the
/// server still accepts.
const KEY_REQUEST_TOKEN: [u8; 16] = [
    0x02, 0xf3, 0x19, 0xcf, 0x2f, 0xc2, 0x42, 0x50, 0x30, 0x6a, 0xfb, 0x0c, 0xc1, 0xe8, 0x68, 0x36,
];

fn build_key_request(ts: u64) -> Vec<u8> {
    let mut buf = Vec::with_capacity(32);
    proto::field_varint(1, 5, &mut buf); // version = 5
    proto::field_bytes(2, &KEY_REQUEST_TOKEN, &mut buf);
    proto::field_varint(4, 1, &mut buf); // interactivity = INTERACTIVE
    proto::field_varint(5, 1, &mut buf); // content_type = AUDIO_TRACK
    proto::field_varint(6, ts, &mut buf); // timestamp
    buf
}

fn parse_key_response(data: &[u8]) -> Result<KeyResponse> {
    let mut key = None;
    let mut meta = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        let (tag, wt) = proto::decode_tag(data, &mut pos).ok_or_else(|| anyhow!("key response truncated"))?;
        match (tag, wt) {
            (1, 2) => {
                let b = proto::read_bytes(data, &mut pos).ok_or_else(|| anyhow!("key truncated"))?;
                ensure!(b.len() == 16, "key is {} bytes", b.len());
                let mut k = [0u8; 16];
                k.copy_from_slice(b);
                key = Some(k);
            }
            (2, 2) => {
                meta = proto::read_bytes(data, &mut pos)
                    .ok_or_else(|| anyhow!("metadata truncated"))?
                    .to_vec();
            }
            _ => {
                proto::skip(data, wt, &mut pos).ok_or_else(|| anyhow!("skip"))?;
            }
        }
    }
    Ok(KeyResponse {
        obfuscated_key: key.ok_or_else(|| anyhow!("no key in the response"))?,
        metadata: meta,
    })
}

fn parse_cdn_urls(data: &[u8]) -> Result<Vec<String>> {
    let mut urls = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        let (tag, wt) = proto::decode_tag(data, &mut pos).ok_or_else(|| anyhow!("storage-resolve truncated"))?;
        if tag == 2 && wt == 2 {
            let val = proto::read_bytes(data, &mut pos).ok_or_else(|| anyhow!("cdn url truncated"))?;
            if let Ok(s) = std::str::from_utf8(val) {
                if s.starts_with("https://") || s.starts_with("http://") {
                    urls.push(s.to_owned());
                }
            }
        } else {
            proto::skip(data, wt, &mut pos).ok_or_else(|| anyhow!("skip sr"))?;
        }
    }
    Ok(urls)
}

pub struct StreamClient {
    http: reqwest::Client,
    sp: Arc<crate::net::spclient::SpClient>,
    cache_dir: PathBuf,
    cache_limit: u64,
}

fn write_cache_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", rand::random::<u32>()));
    std::fs::write(&tmp, data)?;
    let _ = std::fs::remove_file(path);
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

impl StreamClient {
    pub fn new(sp: Arc<crate::net::spclient::SpClient>) -> Self {
        let http = reqwest::Client::builder()
            .user_agent("Spotify/131302972 Win32_x86_64")
            .timeout(Duration::from_secs(60))
            .build()
            .expect("HTTP client");
        let cache_limit = crate::config::Config::load().audio_cache_mb.saturating_mul(1024 * 1024);
        let cache_dir = crate::config::paths().audio_cache_dir().join("v2");
        if cache_limit > 0 {
            let _ = std::fs::create_dir_all(&cache_dir);
        }
        Self {
            http,
            sp,
            cache_dir,
            cache_limit,
        }
    }

    fn cache_paths(&self, track_uri: &str, container: &str, quality: &str) -> (PathBuf, PathBuf) {
        let digest = crate::net::sha1::Sha1::digest(format!("{track_uri}|{container}{quality}").as_bytes());
        let key = crate::net::codec::hex_encode(&digest);
        (
            self.cache_dir.join(format!("{key}.{container}")),
            self.cache_dir.join(format!("{key}.json")),
        )
    }

    /// Marker of a track known to have no lossless version for this account.
    fn no_lossless_marker(&self, track_uri: &str) -> PathBuf {
        let digest = crate::net::sha1::Sha1::digest(format!("{track_uri}|noflac").as_bytes());
        self.cache_dir
            .join(format!("{}.noflac", crate::net::codec::hex_encode(&digest)))
    }

    /// Forgets every cached copy of a track (all formats), e.g. a file that
    /// turned out to be undecodable.
    pub fn cache_evict(&self, track_uri: &str) {
        for (container, quality) in [
            ("flac", "flac24"),
            ("flac", "flac16"),
            ("ogg", "320"),
            ("ogg", "160"),
            ("ogg", "96"),
        ] {
            let (audio_path, meta_path) = self.cache_paths(track_uri, container, quality);
            let _ = std::fs::remove_file(audio_path);
            let _ = std::fs::remove_file(meta_path);
        }
        let _ = std::fs::remove_file(self.no_lossless_marker(track_uri));
    }

    fn cache_load(&self, track_uri: &str, max_kbps: u16) -> Option<PlayableAudio> {
        if self.cache_limit == 0 {
            return None;
        }
        let lossless = max_kbps >= LOSSLESS_KBPS;
        let ogg_cap = if lossless || max_kbps == 0 { 320 } else { max_kbps };
        let mut candidates: Vec<(&str, &str, &[u8])> = Vec::new();
        if lossless {
            candidates.push(("flac", "flac24", b"fLaC"));
            candidates.push(("flac", "flac16", b"fLaC"));
        }
        // In lossless, a cached Ogg copy only stands in for a track known to
        // have no FLAC: otherwise the FLAC is fetched.
        let ogg_allowed = !lossless || self.no_lossless_marker(track_uri).exists();
        for (quality, kbps) in [("320", 320u16), ("160", 160), ("96", 96)] {
            if ogg_allowed && kbps <= ogg_cap {
                candidates.push(("ogg", quality, b"OggS"));
            }
        }
        for (container, quality, magic) in candidates {
            let (audio_path, meta_path) = self.cache_paths(track_uri, container, quality);
            let Ok(data) = std::fs::read(&audio_path) else { continue };
            if data.len() <= 4 || !data.starts_with(magic) {
                let _ = std::fs::remove_file(&audio_path);
                continue;
            }
            let normalization = std::fs::read(&meta_path)
                .ok()
                .and_then(|b| serde_json::from_slice::<NormalizationParams>(&b).ok());
            log::debug!("cache {container} {quality} for {track_uri}");
            // Played again: the file counts as recent for the cache pruning.
            let _ = std::fs::File::options()
                .write(true)
                .open(&audio_path)
                .and_then(|f| f.set_modified(SystemTime::now()));
            return Some(PlayableAudio {
                ogg: data,
                normalization,
            });
        }
        None
    }

    fn cache_store(&self, track_uri: &str, container: &str, quality: &str, audio: &PlayableAudio) {
        if self.cache_limit == 0 || audio.ogg.len() as u64 > self.cache_limit {
            return;
        }
        let (audio_path, meta_path) = self.cache_paths(track_uri, container, quality);
        if let Err(e) = write_cache_file(&audio_path, &audio.ogg) {
            log::warn!("writing audio cache: {e}");
            return;
        }
        match audio.normalization.and_then(|n| serde_json::to_vec(&n).ok()) {
            Some(json) => {
                if let Err(e) = write_cache_file(&meta_path, &json) {
                    log::debug!("writing cache metadata: {e}");
                }
            }
            None => {
                let _ = std::fs::remove_file(&meta_path);
            }
        }
        self.prune_cache(Some(&audio_path));
    }

    fn prune_cache(&self, keep: Option<&Path>) {
        if self.cache_limit == 0 {
            return;
        }
        let Ok(dir) = std::fs::read_dir(&self.cache_dir) else {
            return;
        };
        let mut entries: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total = 0u64;
        for entry in dir.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            total = total.saturating_add(meta.len());
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            entries.push((path, meta.len(), modified));
        }
        if total <= self.cache_limit {
            return;
        }
        entries.sort_by_key(|(_, _, modified)| *modified);
        for (path, len, _) in entries {
            if total <= self.cache_limit {
                break;
            }
            if keep.is_some_and(|k| k == path.as_path()) {
                continue;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
                if matches!(path.extension().and_then(|e| e.to_str()), Some("ogg") | Some("flac")) {
                    let _ = std::fs::remove_file(path.with_extension("json"));
                }
            }
        }
    }

    pub fn sp(&self) -> &Arc<crate::net::spclient::SpClient> {
        &self.sp
    }

    /// Audio files from extended-metadata AUDIO_FILES (kind=5), plus
    /// original_audio.uuid from metadata v4.
    pub async fn track_files(&self, track_uri: &str) -> Result<TrackFiles> {
        let gid = parse_track_uri(track_uri)?;

        let md_data = self
            .sp
            .get_protobuf(&format!("/metadata/4/track/{gid}?market=from_token"))
            .await
            .map_err(|e| anyhow!("metadata v4: {e}"))?;
        let media_uuid = parse_original_audio_from_track(&md_data).ok_or_else(|| anyhow!("no original_audio.uuid"))?;
        log::info!("uuid={}", hex::encode(media_uuid));

        let uri_str = format!("spotify:track:{}", uri_id_from_gid(&gid)?);
        let audio_data = self.fetch_audio_files_ext(&uri_str).await?;
        log::debug!("audio_files: {} bytes", audio_data.len());
        dump_proto("af", &audio_data, 0);
        let parsed = parse_audio_files_ext(&audio_data)?;
        ensure!(!parsed.files.is_empty(), "no audio files in AUDIO_FILES");
        let normalization = parsed.normalization.or(parsed.album_normalization).filter(|p| {
            p.loudness_db.is_finite() && p.true_peak_db.is_finite() && (p.loudness_db != 0.0 || p.true_peak_db != 0.0)
        });
        if let Some(n) = normalization {
            log::info!(
                "normalization loudness={:.2} LUFS, true_peak={:.2} dBFS",
                n.loudness_db,
                n.true_peak_db
            );
        }
        log::info!("{} audio files found", parsed.files.len());
        Ok(TrackFiles {
            files: parsed.files,
            media_uuid,
            normalization,
        })
    }

    async fn fetch_audio_files_ext(&self, track_uri: &str) -> Result<Vec<u8>> {
        use crate::net::pb::{Msg, Writer};
        const AUDIO_FILES_KIND: i64 = 5;

        let mut query = Writer::new();
        query.int(1, AUDIO_FILES_KIND);
        let mut entity = Writer::new();
        entity.string(1, track_uri).message(2, &query);
        let mut req = Writer::new();
        req.message(2, &entity);

        let body = self
            .sp
            .post_protobuf(
                "/extended-metadata/v0/extended-metadata?market=from_token",
                req.finish(),
            )
            .await
            .map_err(|e| anyhow!("extended-metadata AUDIO_FILES: {e}"))?;

        let resp = Msg::new(&body);
        for array in resp.messages(2) {
            for data in array.messages(3) {
                let value = data.message(3).bytes(2);
                if !value.is_empty() {
                    return Ok(value.to_vec());
                }
            }
        }
        bail!("AUDIO_FILES: empty extension_data")
    }

    pub async fn request_key(&self, file_id: &str) -> Result<KeyResponse> {
        let ts = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let body = build_key_request(ts);
        log::trace!(
            "key request: file_id={file_id}, ts={ts}, {}B: {}",
            body.len(),
            hex::encode(&body)
        );

        let data = self
            .sp
            .post_protobuf(&format!("/playplay/v1/key/{file_id}"), body)
            .await
            .map_err(|e| anyhow!("key request: {e}"))?;

        log::info!("key received ({} bytes)", data.len());
        log::trace!("key response: {} bytes", data.len());
        parse_key_response(&data)
    }

    pub async fn resolve_cdn_for(&self, file_id: &str, lossless: bool) -> Result<Vec<String>> {
        let path = if lossless {
            format!("/storage-resolve/v2/files/audio/interactive_prefetch/16/{file_id}?product=0")
        } else {
            format!("/storage-resolve/v2/files/audio/interactive_prefetch/1/{file_id}?product=0")
        };
        let data = self
            .sp
            .get_protobuf(&path)
            .await
            .map_err(|e| anyhow!("storage-resolve: {e}"))?;
        parse_cdn_urls(&data)
    }

    pub async fn resolve_cdn(&self, file_id: &str) -> Result<Vec<String>> {
        self.resolve_cdn_for(file_id, false).await
    }

    pub async fn download(&self, cdn_url: &str) -> Result<Vec<u8>> {
        let resp = self.http.get(cdn_url).send().await?;
        ensure!(resp.status().is_success(), "CDN: HTTP {}", resp.status());
        Ok(resp.bytes().await?.to_vec())
    }

    /// `max_kbps`: 0 = automatic (best quality without Lossless, capped at
    /// 320), 96/160/320 = Ogg cap, `LOSSLESS_KBPS` = 24/16-bit FLAC first,
    /// falling back to Ogg.
    pub async fn get_audio(&self, track_uri: &str, max_kbps: u16) -> Result<PlayableAudio> {
        let err = match self.fetch_audio(track_uri, track_uri, max_kbps).await {
            Ok(audio) => return Ok(audio),
            Err(e) => e,
        };
        // A release Spotify won't serve here (key refused, region): its
        // metadata lists equivalent tracks, as the official client relinks.
        // The audio is cached under the requested URI.
        for alt in self.alternatives(track_uri).await.unwrap_or_default() {
            log::info!("{track_uri} isn't playable: trying its equivalent {alt}");
            match self.fetch_audio(&alt, track_uri, max_kbps).await {
                Ok(audio) => return Ok(audio),
                Err(e) => log::warn!("equivalent {alt}: {e:#}"),
            }
        }
        Err(err)
    }

    /// Diagnostics: whether a track would play, without downloading it.
    /// `Ok(None)` directly, `Ok(Some(alt))` through an equivalent release.
    pub async fn probe(&self, track_uri: &str) -> Result<Option<String>> {
        if self.key_for(track_uri).await.is_ok() {
            return Ok(None);
        }
        for alt in self.alternatives(track_uri).await.unwrap_or_default() {
            if self.key_for(&alt).await.is_ok() {
                return Ok(Some(alt));
            }
        }
        bail!("no playable release")
    }

    async fn key_for(&self, track_uri: &str) -> Result<()> {
        let tf = self.track_files(track_uri).await?;
        let file = [AudioFormat::OggVorbis160, AudioFormat::OggVorbis96, AudioFormat::OggVorbis320]
            .iter()
            .find_map(|fmt| tf.files.iter().find(|f| f.format == *fmt))
            .ok_or_else(|| anyhow!("no Ogg file"))?;
        self.request_key(&file.file_id).await.map(|_| ())
    }

    /// Equivalent releases of a track (metadata v4, field 13).
    async fn alternatives(&self, track_uri: &str) -> Result<Vec<String>> {
        let gid = parse_track_uri(track_uri)?;
        let raw = self
            .sp
            .get_protobuf(&format!("/metadata/4/track/{gid}?market=from_token"))
            .await?;
        let md = crate::net::pb::Msg::new(&raw);
        Ok(md
            .messages(13)
            .map(|alt| alt.bytes(1))
            .filter(|gid| gid.len() == 16)
            .map(|gid| format!("spotify:track:{}", crate::net::codec::gid_to_base62(gid)))
            .filter(|uri| uri != track_uri)
            .collect())
    }

    /// One exact release; the result is cached as `cache_uri`.
    async fn fetch_audio(&self, track_uri: &str, cache_uri: &str, max_kbps: u16) -> Result<PlayableAudio> {
        let requested_lossless = max_kbps >= LOSSLESS_KBPS;
        let ogg_cap = if requested_lossless || max_kbps == 0 {
            320
        } else {
            max_kbps
        };
        if let Some(audio) = self.cache_load(cache_uri, max_kbps) {
            log::info!("cache hit for {cache_uri} ({} bytes)", audio.ogg.len());
            return Ok(audio);
        }
        log::info!("resolving {track_uri}");
        let tf = self.track_files(track_uri).await?;

        for f in &tf.files {
            log::info!("  available: {} format={:?}", f.file_id, f.format);
        }

        // (file, container "flac"|"ogg", quality)
        let mut candidates: Vec<(&TrackFile, &'static str, &'static str)> = Vec::new();
        if requested_lossless {
            if let Some(f) = tf.files.iter().find(|f| f.format == AudioFormat::FlacFlac24) {
                candidates.push((f, "flac", "flac24"));
            }
            if let Some(f) = tf.files.iter().find(|f| f.format == AudioFormat::FlacFlac) {
                candidates.push((f, "flac", "flac16"));
            }
        }
        for (format, quality, kbps) in [
            (AudioFormat::OggVorbis320, "320", 320u16),
            (AudioFormat::OggVorbis160, "160", 160),
            (AudioFormat::OggVorbis96, "96", 96),
        ] {
            if kbps <= ogg_cap {
                if let Some(f) = tf.files.iter().find(|f| f.format == format) {
                    candidates.push((f, "ogg", quality));
                }
            }
        }
        if candidates.is_empty() {
            bail!("no audio stream available for {track_uri}");
        }

        let mut chosen = None;
        for (file, container, quality) in candidates {
            match self.request_key(&file.file_id).await {
                Ok(kr) => {
                    log::info!(
                        "chosen stream: {} ({:?}, {})",
                        file.file_id,
                        file.format,
                        quality
                    );
                    chosen = Some((file, kr, container, quality));
                    break;
                }
                Err(e) => {
                    log::warn!("key unavailable for {:?} ({quality}): {e:#}", file.format);
                }
            }
        }
        let Some((file, kr, container, quality)) = chosen else {
            bail!("no playable audio file for {track_uri}");
        };
        // Lossless asked, an Ogg stream chosen: remember that this track has
        // no lossless version, so its cached Ogg copy can be used next time.
        if requested_lossless && container == "ogg" {
            let _ = std::fs::write(self.no_lossless_marker(cache_uri), b"");
        }

        let is_flac = container == "flac";
        let cdn_urls = self.resolve_cdn_for(&file.file_id, is_flac).await?;
        let cdn_url = cdn_urls.first().ok_or_else(|| anyhow!("no CDN"))?;
        log::info!("downloading from CDN...");
        let encrypted = self.download(cdn_url).await?;
        log::info!("downloaded {} bytes", encrypted.len());

        let metadata: [u8; 4] = kr.metadata.get(..4).and_then(|s| s.try_into().ok()).unwrap_or([0u8; 4]);

        let k_eff = transform::derive_audio_key(&kr.obfuscated_key, &metadata)?;

        // Ogg payloads start with a 0xA7-byte header to strip; FLAC payloads don't.
        let decrypted = if is_flac {
            transform::decrypt_cdn_raw(&encrypted, &k_eff)?
        } else {
            transform::decrypt_cdn(&encrypted, &k_eff)?
        };

        ensure!(decrypted.len() > 4, "decrypted audio too short");
        if is_flac {
            ensure!(
                decrypted.starts_with(b"fLaC"),
                "decrypted FLAC doesn't start with fLaC (got {:02x?})",
                &decrypted[..decrypted.len().min(8)]
            );
        } else {
            ensure!(
                decrypted.starts_with(b"OggS"),
                "decrypted audio doesn't start with OggS (got {:02x?})",
                &decrypted[..decrypted.len().min(8)]
            );
        }

        log::info!(
            "decrypted {} bytes, {} valid!",
            decrypted.len(),
            if is_flac { "FLAC" } else { "OGG" }
        );
        let audio = PlayableAudio {
            ogg: decrypted,
            normalization: tf.normalization,
        };
        self.cache_store(cache_uri, container, quality, &audio);
        Ok(audio)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_normalization_from_audio_files_response() {
        // Real bytes returned by extended-metadata for a track.
        let file_params = hex::decode("0d157828c11586e533bf").unwrap();
        let album_params = hex::decode("0ddd2bffc0150e35023f").unwrap();
        let mut resp = Vec::new();
        proto::field_bytes(2, &file_params, &mut resp);
        proto::field_bytes(3, &album_params, &mut resp);
        let parsed = parse_audio_files_ext(&resp).unwrap();
        let n = parsed.normalization.expect("file params");
        assert!((n.loudness_db - (-10.529317)).abs() < 0.01);
        assert!((n.true_peak_db - (-0.702721)).abs() < 0.01);
        let a = parsed.album_normalization.expect("album params");
        assert!((a.loudness_db - (-7.974104)).abs() < 0.01);
    }

    #[test]
    fn gain_factor_targets_minus_14_lufs_with_peak_limit() {
        let loud = NormalizationParams {
            loudness_db: -10.0,
            true_peak_db: -1.0,
        };
        let f = loud.gain_factor(-14.0);
        assert!((f - 10f32.powf(-4.0 / 20.0)).abs() < 0.001);

        // Quiet track: +6 dB in theory, but the peak limits it to +0.5 dB.
        let quiet = NormalizationParams {
            loudness_db: -20.0,
            true_peak_db: -0.5,
        };
        let f = quiet.gain_factor(-14.0);
        assert!((f - 10f32.powf(0.5 / 20.0)).abs() < 0.001);
    }
}
