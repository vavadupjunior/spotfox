//! Data facade for the UI: the models it displays, filled by `crate::net`
//! from Spotify's internal services (spclient, pathfinder, collection,
//! connect-state) rather than the public Web API.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::auth::Auth;
use crate::net::connect::ConnectState;
use crate::net::edit::{self, Op};
use crate::net::session::{Session, StoredCredentials};
use crate::net::spclient::SpClient;
use crate::net::{library, metadata, pathfinder, profile};

// Models

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Image {
    pub url: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SimpleArtist {
    pub id: Option<String>,
    pub name: String,
    pub uri: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub uri: String,
    #[serde(deserialize_with = "null_default")]
    pub images: Vec<Image>,
    #[serde(deserialize_with = "null_default")]
    pub genres: Vec<String>,
    pub followers: Option<Followers>,
    /// Filled only by the artist overview (0 elsewhere), like `biography` and `related`.
    pub monthly_listeners: u64,
    /// Plain-text biography (tags and entities already removed).
    pub biography: String,
    /// "Fans also like".
    pub related: Vec<Artist>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Followers {
    pub total: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Album {
    pub id: String,
    pub name: String,
    pub uri: String,
    #[serde(deserialize_with = "null_default")]
    pub images: Vec<Image>,
    #[serde(deserialize_with = "null_default")]
    pub artists: Vec<SimpleArtist>,
    pub release_date: String,
    pub album_type: String,
    pub total_tracks: u32,
    pub tracks: Option<Page<Track>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Track {
    pub id: Option<String>,
    pub name: String,
    pub uri: String,
    pub duration_ms: u64,
    pub explicit: bool,
    #[serde(deserialize_with = "null_default")]
    pub artists: Vec<SimpleArtist>,
    pub album: Option<Album>,
    pub is_local: bool,
    pub track_number: u32,
    /// Present for podcast episodes.
    #[serde(deserialize_with = "null_default")]
    pub images: Vec<Image>,
    pub show: Option<Show>,
    /// Total plays, when the source gives it (artist overview); 0 otherwise.
    pub playcount: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Show {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Owner {
    pub id: String,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TotalRef {
    pub total: u32,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub uri: String,
    pub description: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub images: Vec<Image>,
    pub owner: Owner,
    pub tracks: Option<TotalRef>,
    pub items: Option<TotalRef>,
}

impl Playlist {
    pub fn total(&self) -> u32 {
        self.items
            .as_ref()
            .or(self.tracks.as_ref())
            .map(|t| t.total)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, bound(deserialize = "T: Deserialize<'de>"))]
pub struct Page<T> {
    #[serde(deserialize_with = "null_default")]
    pub items: Vec<T>,
    pub next: Option<String>,
    pub total: u32,
}

impl<T> Default for Page<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next: None,
            total: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PlaylistItem {
    pub item: Option<Track>,
    pub track: Option<Track>,
    /// When it was added to the playlist, in Unix seconds (0 if unknown).
    pub added_at: i64,
}

impl PlaylistItem {
    pub fn track(&self) -> Option<&Track> {
        self.item.as_ref().or(self.track.as_ref())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SavedTrack {
    pub track: Option<Track>,
    /// When it was added to liked songs, in Unix seconds (0 if unknown).
    pub added_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Context {
    pub uri: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PlayHistory {
    pub track: Option<Track>,
    pub context: Option<Context>,
}

#[derive(Debug, Clone)]
pub enum TopResult {
    Track(Track),
    Artist(Artist),
    Album(Album),
    Playlist(Playlist),
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SearchResults {
    /// The single most relevant result, whatever its type.
    #[serde(skip)]
    pub top: Option<TopResult>,
    pub tracks: Option<Page<Track>>,
    pub artists: Option<Page<Artist>>,
    pub albums: Option<Page<Album>>,
    pub playlists: Option<Page<Option<Playlist>>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Queue {
    pub currently_playing: Option<Track>,
    #[serde(deserialize_with = "null_default")]
    pub queue: Vec<Track>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct User {
    pub id: String,
    pub display_name: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub images: Vec<Image>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PlaybackState {
    pub context: Option<Context>,
    pub item: Option<Track>,
    pub shuffle_state: bool,
    pub repeat_state: String,
    pub is_playing: bool,
}

fn null_default<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// Picks the smallest image that is at least `min` pixels wide.
pub fn pick_image(images: &[Image], min: u32) -> String {
    let mut sorted: Vec<&Image> = images.iter().filter(|i| !i.url.is_empty()).collect();
    sorted.sort_by_key(|i| i.width.unwrap_or(640));
    sorted
        .iter()
        .find(|i| i.width.unwrap_or(640) >= min)
        .or(sorted.last())
        .map(|i| i.url.clone())
        .unwrap_or_default()
}

const SPOTIFY_IMAGE_BASE: &str = "https://i.scdn.co/image/";
const ALBUM_IMAGE_64: &str = "ab67616d00004851";
const ALBUM_IMAGE_300: &str = "ab67616d00001e02";
const ALBUM_IMAGE_640: &str = "ab67616d0000b273";

/// High-resolution variant of a Spotify image URL when its prefix matches a
/// known size (64 / 300 px album covers -> 640 px).
pub fn hd_image(url: &str) -> String {
    let Some(hash) = url.strip_prefix(SPOTIFY_IMAGE_BASE) else {
        return url.to_string();
    };
    for prefix in [ALBUM_IMAGE_64, ALBUM_IMAGE_300] {
        if let Some(rest) = hash.strip_prefix(prefix) {
            return format!("{SPOTIFY_IMAGE_BASE}{ALBUM_IMAGE_640}{rest}");
        }
    }
    url.to_string()
}

// Client

/// Collection contents, cached for a few seconds (the desktop client also
/// keeps a local index of the collection).
struct CollectionCache {
    at: Instant,
    uris: Vec<String>,
    /// When each item was added (Unix seconds).
    added_at: HashMap<String, i64>,
}

pub struct Api {
    sp: Arc<SpClient>,
    connect: Arc<ConnectState>,
    username: String,
    collection: Mutex<Option<CollectionCache>>,
    liked: Mutex<Option<HashSet<String>>>,
    /// Mosaics already computed, keyed by playlist ID.
    mosaics: Mutex<HashMap<String, Vec<Image>>>,
    /// The user's display name, shown on their own playlists.
    display_name: Mutex<Option<String>>,
}

const COLLECTION_TTL: Duration = Duration::from_secs(30);

impl Api {
    /// Opens the native session: login5 with the reusable credentials,
    /// otherwise the desktop client's OAuth token.
    pub async fn connect(oauth: Option<Arc<Auth>>) -> Result<Self> {
        let mut creds = StoredCredentials::load();
        if creds.is_none() {
            if let Some(oauth) = oauth.as_ref() {
                log::info!("no reusable credentials: obtaining them via AP/OAuth");
                match crate::net::session::provision_credentials(oauth).await {
                    Ok(c) => creds = c,
                    Err(e) => log::warn!("AP credentials: {e:#}"),
                }
            }
        }
        let session = Session::connect(creds, oauth).await?;
        let sp = Arc::new(SpClient::new(session.clone()));
        let username = session.username().await;
        if username.is_empty() {
            return Err(anyhow!("unknown user id"));
        }
        let connect = ConnectState::start(sp.clone());
        Ok(Self {
            sp,
            connect,
            username,
            collection: Mutex::new(None),
            liked: Mutex::new(None),
            mosaics: Mutex::new(HashMap::new()),
            display_name: Mutex::new(None),
        })
    }

    pub fn sp(&self) -> &Arc<SpClient> {
        &self.sp
    }

    pub fn connect_state(&self) -> &Arc<ConnectState> {
        &self.connect
    }

    pub async fn me(&self) -> Result<User> {
        let user = library::profile(&self.sp, &self.username).await?;
        *self.display_name.lock().await = user.display_name.clone().filter(|n| !n.is_empty());
        Ok(user)
    }

    /// Changes the account's display name; the playlists listed afterwards
    /// show their owner under the new one.
    pub async fn set_display_name(&self, name: &str) -> Result<()> {
        profile::set_display_name(&self.sp, &self.username, name).await?;
        *self.display_name.lock().await = Some(name.to_string());
        Ok(())
    }

    /// Replaces the profile picture with a JPEG (see `profile::prepare_picture`).
    pub async fn set_profile_picture(&self, jpeg: Vec<u8>) -> Result<()> {
        profile::set_picture(&self.sp, &self.username, jpeg).await
    }

    /// Removes the profile picture.
    pub async fn remove_profile_picture(&self) -> Result<()> {
        profile::remove_picture(&self.sp, &self.username).await
    }

    /// Diagnostics: exercises the profile endpoints without changing anything
    /// visible: the current name is written back as is, and a test picture is
    /// uploaded but never attached to the profile.
    pub async fn check_profile_endpoints(&self) -> Result<String> {
        let me = self.me().await?;
        let name = me
            .display_name
            .filter(|n| !n.is_empty())
            .ok_or_else(|| anyhow!("the profile has no name"))?;
        profile::set_display_name(&self.sp, &self.username, &name).await?;
        let mut png = Vec::new();
        image::DynamicImage::new_rgb8(64, 64).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
        let (jpeg, _) = profile::prepare_picture(&png)?;
        let token = profile::upload_picture(&self.sp, jpeg).await?;
        Ok(format!(
            "name written back unchanged; picture upload token received ({} chars, not applied)",
            token.len()
        ))
    }

    /// Replaces the owner's raw ID with a readable name.
    async fn name_owners(&self, list: &mut [Playlist]) {
        let me = self.display_name.lock().await.clone();
        for p in list {
            if p.owner.id == self.username {
                if let Some(name) = &me {
                    p.owner.display_name = Some(name.clone());
                }
            } else if p.owner.id == "spotify" {
                p.owner.display_name = Some("Spotify".into());
            }
        }
    }

    pub async fn my_playlists(&self) -> Result<Vec<Playlist>> {
        let mut list = library::rootlist(&self.sp, &self.username).await?;
        self.fill_mosaics(&mut list).await;
        self.name_owners(&mut list).await;
        Ok(list)
    }

    pub async fn playlist(&self, id: &str) -> Result<Playlist> {
        let p = library::playlist(&self.sp, id).await?;
        let mut one = vec![p];
        self.fill_mosaics(&mut one).await;
        self.name_owners(&mut one).await;
        Ok(one.remove(0))
    }

    /// Gives playlists without an image their mosaic (fetched in parallel, cached).
    async fn fill_mosaics(&self, list: &mut [Playlist]) {
        let missing: Vec<String> = {
            let cache = self.mosaics.lock().await;
            list.iter()
                .filter(|p| p.images.is_empty() && !cache.contains_key(&p.id))
                .map(|p| p.id.clone())
                .take(60)
                .collect()
        };
        let fetched = futures::future::join_all(missing.iter().map(|id| library::playlist_mosaic(&self.sp, id))).await;
        let mut cache = self.mosaics.lock().await;
        for (id, res) in missing.into_iter().zip(fetched) {
            match res {
                Ok(images) => {
                    cache.insert(id, images);
                }
                Err(e) => log::debug!("mosaic {id}: {e:#}"),
            }
        }
        for p in list.iter_mut().filter(|p| p.images.is_empty()) {
            if let Some(images) = cache.get(&p.id) {
                p.images = images.clone();
            }
        }
    }

    pub async fn tracks(&self, uris: &[String]) -> Result<Vec<Track>> {
        metadata::tracks(&self.sp, uris).await
    }

    /// A playlist's tracks, in order, each with the date it was added.
    pub async fn playlist_tracks(
        &self,
        id: &str,
        mut on_page: impl FnMut(&[PlaylistItem]) + Clone,
    ) -> Result<Vec<PlaylistItem>> {
        let item = |(t, at): &(Track, i64)| PlaylistItem {
            item: Some(t.clone()),
            track: None,
            added_at: *at,
        };
        let all = library::playlist_tracks(&self.sp, id, |page| {
            let items: Vec<PlaylistItem> = page.iter().map(item).collect();
            on_page(&items);
        })
        .await?;
        Ok(all.iter().map(item).collect())
    }

    /// URIs in the "collection" set (liked songs and saved albums).
    async fn collection(&self) -> Result<Vec<String>> {
        let mut guard = self.collection.lock().await;
        if let Some(c) = guard.as_ref().filter(|c| c.at.elapsed() < COLLECTION_TTL) {
            return Ok(c.uris.clone());
        }
        let entries = library::collection_items(&self.sp, &self.username, "collection", 50_000).await?;
        let added_at = entries.iter().map(|e| (e.uri.clone(), e.added_at)).collect();
        let uris: Vec<String> = entries.into_iter().map(|e| e.uri).collect();
        *self.liked.lock().await = Some(
            uris.iter()
                .filter(|u| u.starts_with("spotify:track:"))
                .cloned()
                .collect(),
        );
        *guard = Some(CollectionCache {
            at: Instant::now(),
            uris: uris.clone(),
            added_at,
        });
        Ok(uris)
    }

    async fn liked_uris(&self) -> Result<Vec<String>> {
        Ok(self
            .collection()
            .await?
            .into_iter()
            .filter(|u| u.starts_with("spotify:track:") || u.starts_with("spotify:episode:"))
            .collect())
    }

    /// Liked songs, newest first, with the date each was added.
    pub async fn saved_tracks(&self, mut on_page: impl FnMut(&[SavedTrack])) -> Result<Vec<SavedTrack>> {
        let uris = self.liked_uris().await?;
        let added_at: HashMap<String, i64> = self
            .collection
            .lock()
            .await
            .as_ref()
            .map(|c| c.added_at.clone())
            .unwrap_or_default();
        let mut out = Vec::with_capacity(uris.len());
        for chunk in uris.chunks(100) {
            let tracks = metadata::tracks(&self.sp, chunk).await?;
            let page: Vec<SavedTrack> = tracks
                .into_iter()
                .map(|t| SavedTrack {
                    added_at: added_at.get(&t.uri).copied().unwrap_or(0),
                    track: Some(t),
                })
                .collect();
            on_page(&page);
            out.extend(page);
        }
        Ok(out)
    }

    pub async fn saved_tracks_total(&self) -> Result<u32> {
        Ok(self.liked_uris().await?.len() as u32)
    }

    pub async fn saved_albums(&self) -> Result<Vec<Album>> {
        let uris: Vec<String> = self
            .collection()
            .await?
            .into_iter()
            .filter(|u| u.starts_with("spotify:album:"))
            .take(1000)
            .collect();
        metadata::albums(&self.sp, &uris).await
    }

    pub async fn followed_artists(&self) -> Result<Vec<Artist>> {
        let uris = library::collection_uris(&self.sp, &self.username, "artist", 1000).await?;
        let uris: Vec<String> = uris.into_iter().filter(|u| u.starts_with("spotify:artist:")).collect();
        metadata::artists(&self.sp, &uris).await
    }

    pub async fn album(&self, id: &str) -> Result<(Album, Vec<Track>)> {
        metadata::album_with_tracks(&self.sp, id).await
    }

    pub async fn artist(&self, id: &str) -> Result<Artist> {
        match pathfinder::artist_overview(&self.sp, id).await {
            Ok((a, _)) if !a.name.is_empty() => Ok(a),
            other => {
                if let Err(e) = other {
                    log::info!("queryArtistOverview: {e:#} — falling back to metadata/4");
                }
                let raw = metadata::get_one(&self.sp, metadata::Kind::Artist, id).await?;
                Ok(metadata::decode_artist(crate::net::pb::Msg::new(&raw)))
            }
        }
    }

    /// Artist header and popular tracks from a single overview query. Without
    /// the overview (metadata fallback), the track list is empty.
    pub async fn artist_with_top_tracks(&self, id: &str) -> Result<(Artist, Vec<Track>)> {
        match pathfinder::artist_overview(&self.sp, id).await {
            Ok((a, tracks)) if !a.name.is_empty() => Ok((a, tracks)),
            other => {
                if let Err(e) = other {
                    log::info!("queryArtistOverview: {e:#} — falling back to metadata/4");
                }
                let raw = metadata::get_one(&self.sp, metadata::Kind::Artist, id).await?;
                Ok((metadata::decode_artist(crate::net::pb::Msg::new(&raw)), Vec::new()))
            }
        }
    }

    /// Per-track play counts of an album (empty when no source answers).
    pub async fn album_playcounts(&self, id: &str) -> std::collections::HashMap<String, u64> {
        pathfinder::album_playcounts(&self.sp, id).await
    }

    /// The account's plan as Spotify names it: "premium", "free", "open"...
    pub async fn product(&self) -> Result<String> {
        let v = self.sp.get_json("/melody/v1/product_state?market=from_token").await?;
        Ok(v["product"].as_str().unwrap_or_default().to_string())
    }

    /// The user's personal mixes, by shelf.
    pub async fn made_for_you(&self) -> Result<Vec<pathfinder::MixSection>> {
        pathfinder::made_for_you(&self.sp).await
    }

    /// Diagnostic: field names of a top track.
    pub async fn top_track_fields(&self) -> Result<Vec<String>> {
        pathfinder::top_track_fields(&self.sp).await
    }

    /// Reads the metadata of the tracks whose recording (ISRC) is not known
    /// yet, so other editions of the same songs can be recognized.
    pub async fn note_recordings(&self, uris: &[String]) -> Result<()> {
        let missing: Vec<String> = uris
            .iter()
            .filter(|u| u.starts_with("spotify:track:") && !crate::same_song::known(u))
            .cloned()
            .collect();
        for chunk in missing.chunks(100) {
            metadata::tracks(&self.sp, chunk).await?;
        }
        Ok(())
    }

    /// Diagnostic: raw metadata/4 messages of some tracks.
    pub async fn tracks_raw(&self, uris: &[String]) -> Result<HashMap<String, Vec<u8>>> {
        metadata::get_many(&self.sp, uris).await
    }

    /// Diagnostic: raw answer of a browse page or section.
    pub async fn browse_raw(&self, uri: &str) -> Result<serde_json::Value> {
        pathfinder::browse_raw(&self.sp, uri).await
    }

    /// Diagnostic: raw JSON of an spclient path.
    pub async fn probe_json(&self, path: &str) -> Result<serde_json::Value> {
        self.sp.get_json(path).await
    }

    /// Diagnostic: tries one play-count source for an album.
    pub async fn album_playcounts_from(
        &self,
        id: &str,
        source: usize,
    ) -> Result<std::collections::HashMap<String, u64>> {
        pathfinder::album_playcounts_from(&self.sp, id, source).await
    }

    pub async fn artist_top_tracks(&self, id: &str) -> Result<Vec<Track>> {
        let (_, tracks) = pathfinder::artist_overview(&self.sp, id).await?;
        Ok(tracks)
    }

    /// `groups`: "album" or "single" (like the Web API's `include_groups`).
    pub async fn artist_albums(&self, id: &str, groups: &str) -> Result<Vec<Album>> {
        let singles = groups.contains("single");
        match pathfinder::artist_discography(&self.sp, id, singles).await {
            Ok(v) if !v.is_empty() => Ok(v),
            other => {
                if let Err(e) = other {
                    log::info!("pathfinder discography: {e:#} — falling back to metadata/4");
                }
                let raw = metadata::get_one(&self.sp, metadata::Kind::Artist, id).await?;
                let m = crate::net::pb::Msg::new(&raw);
                let gids = metadata::artist_group_albums(m, if singles { 6 } else { 5 });
                let uris: Vec<String> = gids.iter().map(|a| a.uri.clone()).take(100).collect();
                metadata::albums(&self.sp, &uris).await
            }
        }
    }

    pub async fn search(&self, q: &str) -> Result<SearchResults> {
        pathfinder::search(&self.sp, q, 0, 10).await
    }

    /// One page of results; every type is paged with the same offset.
    pub async fn search_page(&self, q: &str, offset: usize, limit: usize) -> Result<SearchResults> {
        pathfinder::search(&self.sp, q, offset, limit).await
    }

    pub async fn recently_played(&self) -> Result<Vec<PlayHistory>> {
        library::recently_played(&self.sp, &self.username).await
    }

    pub async fn top_artists(&self) -> Result<Vec<Artist>> {
        Ok(pathfinder::top_content(&self.sp, 20, 0).await?.0)
    }

    pub async fn top_tracks(&self) -> Result<Vec<Track>> {
        Ok(pathfinder::top_content(&self.sp, 0, 10).await?.1)
    }

    /// Briefly waits for the first connect-state update if it hasn't arrived yet.
    async fn cluster(&self) -> Option<crate::net::connect::ClusterState> {
        if let Some(c) = self.connect.cluster() {
            return Some(c);
        }
        let mut rx = self.connect.subscribe();
        let _ = tokio::time::timeout(Duration::from_secs(4), rx.changed()).await;
        self.connect.cluster()
    }

    pub async fn queue(&self) -> Result<Queue> {
        let Some(c) = self.cluster().await else {
            return Ok(Queue::default());
        };
        let mut uris: Vec<String> = c.track.iter().map(|t| t.uri.clone()).collect();
        uris.extend(c.next_tracks.iter().take(50).map(|t| t.uri.clone()));
        let mut tracks = metadata::tracks(&self.sp, &uris).await?;
        let current = c.track.as_ref().map(|t| t.uri.clone());
        let currently_playing = match (&current, tracks.first()) {
            (Some(u), Some(t)) if &t.uri == u => Some(tracks.remove(0)),
            _ => None,
        };
        Ok(Queue {
            currently_playing,
            queue: tracks,
        })
    }

    pub async fn playback_state(&self) -> Result<Option<PlaybackState>> {
        let Some(c) = self.cluster().await else { return Ok(None) };
        if c.active_device_id.is_empty() {
            return Ok(None);
        }
        let item = match &c.track {
            Some(t) => metadata::tracks(&self.sp, std::slice::from_ref(&t.uri))
                .await?
                .into_iter()
                .next(),
            None => None,
        };
        let context = (!c.context_uri.is_empty()).then(|| Context {
            kind: c.context_uri.split(':').nth(1).unwrap_or_default().to_string(),
            uri: c.context_uri.clone(),
        });
        Ok(Some(PlaybackState {
            context,
            item,
            shuffle_state: c.shuffle,
            repeat_state: if c.repeat_track {
                "track"
            } else if c.repeat_context {
                "context"
            } else {
                "off"
            }
            .into(),
            is_playing: c.is_playing && !c.is_paused,
        }))
    }

    pub async fn add_to_queue(&self, uri: &str, device_id: Option<&str>) -> Result<()> {
        self.connect.add_to_queue(uri, device_id).await
    }

    /// Every liked track URI (local index of the collection, loaded on demand).
    pub async fn liked_set(&self) -> Result<HashSet<String>> {
        if self.liked.lock().await.is_none() {
            self.collection().await?;
        }
        Ok(self.liked.lock().await.clone().unwrap_or_default())
    }

    pub async fn is_saved(&self, uri: &str) -> Result<bool> {
        if self.liked.lock().await.is_none() {
            self.collection().await?;
        }
        Ok(self.liked.lock().await.as_ref().is_some_and(|s| s.contains(uri)))
    }

    /// Drops the local collection index (forces a reload from the server).
    pub async fn forget_collection(&self) {
        *self.collection.lock().await = None;
        *self.liked.lock().await = None;
    }

    pub async fn set_saved(&self, uri: &str, saved: bool) -> Result<()> {
        library::collection_write(&self.sp, &self.username, "collection", &[uri], saved).await?;
        if let Some(set) = self.liked.lock().await.as_mut() {
            if saved {
                set.insert(uri.to_string());
            } else {
                set.remove(uri);
            }
        }
        *self.collection.lock().await = None;
        Ok(())
    }

    // Writes

    /// Is the album in the library? (local collection index)
    pub async fn is_album_saved(&self, uri: &str) -> Result<bool> {
        Ok(self.collection().await?.iter().any(|u| u == uri))
    }

    /// Saves albums to or removes them from the library (`collection` set).
    pub async fn set_albums_saved(&self, uris: &[&str], saved: bool) -> Result<()> {
        library::collection_write(&self.sp, &self.username, "collection", uris, saved).await?;
        *self.collection.lock().await = None;
        Ok(())
    }

    pub async fn is_following_artist(&self, uri: &str) -> Result<bool> {
        let uris = library::collection_uris(&self.sp, &self.username, "artist", 5000).await?;
        Ok(uris.iter().any(|u| u == uri))
    }

    /// Follows or unfollows artists (the collection's `artist` set).
    pub async fn set_following_artists(&self, uris: &[&str], follow: bool) -> Result<()> {
        library::collection_write(&self.sp, &self.username, "artist", uris, follow).await
    }

    /// Followed users (IDs).
    pub async fn followed_users(&self) -> Result<Vec<String>> {
        edit::following_users(&self.sp, &self.username).await
    }

    /// Follows or unfollows users (IDs or `spotify:user:` URIs).
    pub async fn set_following_users(&self, users: &[&str], follow: bool) -> Result<()> {
        let uris: Vec<String> = users
            .iter()
            .map(|u| {
                if u.starts_with("spotify:user:") {
                    u.to_string()
                } else {
                    format!("spotify:user:{u}")
                }
            })
            .collect();
        edit::set_following_users(&self.sp, &uris, follow).await
    }

    /// "Don't play this artist" (`artistban` set).
    pub async fn set_artist_banned(&self, uri: &str, banned: bool) -> Result<()> {
        library::collection_write(&self.sp, &self.username, "artistban", &[uri], banned).await
    }

    pub async fn banned_artists(&self) -> Result<Vec<String>> {
        library::collection_uris(&self.sp, &self.username, "artistban", 5000).await
    }

    /// Hides or unhides a track in a playlist (`playcontextbans` set).
    pub async fn set_hidden_in_context(&self, track_uri: &str, context_uri: &str, hidden: bool) -> Result<()> {
        library::collection_write_in(
            &self.sp,
            &self.username,
            "playcontextbans",
            &[track_uri],
            context_uri,
            hidden,
        )
        .await
    }

    /// Tracks hidden in a given context.
    pub async fn hidden_in_context(&self, context_uri: &str) -> Result<Vec<String>> {
        Ok(
            library::collection_items(&self.sp, &self.username, "playcontextbans", 5000)
                .await?
                .into_iter()
                .filter(|e| e.context == context_uri)
                .map(|e| e.uri)
                .collect(),
        )
    }

    /// Is the playlist in the library (rootlist)?
    pub async fn is_playlist_in_library(&self, id: &str) -> Result<bool> {
        let uri = format!("spotify:playlist:{id}");
        Ok(edit::rootlist_uris(&self.sp, &self.username).await?.contains(&uri))
    }

    /// Adds a playlist to the top of the library (following a playlist).
    pub async fn follow_playlist(&self, id: &str) -> Result<()> {
        let uri = format!("spotify:playlist:{id}");
        if edit::rootlist_uris(&self.sp, &self.username).await?.contains(&uri) {
            return Ok(());
        }
        edit::rootlist_changes(&self.sp, &self.username, &[Op::AddAt(0, vec![uri])]).await
    }

    /// Removes a playlist from the library. For the user's own playlist, this
    /// is what the desktop client calls "delete".
    pub async fn unfollow_playlist(&self, id: &str) -> Result<()> {
        let uri = format!("spotify:playlist:{id}");
        let current = edit::rootlist_uris(&self.sp, &self.username).await?;
        let mut ops: Vec<Op> = current
            .iter()
            .enumerate()
            .filter(|(_, u)| **u == uri)
            .map(|(i, u)| Op::Remove(i as u32, vec![u.clone()]))
            .collect();
        ops.reverse();
        if ops.is_empty() {
            return Ok(());
        }
        edit::rootlist_changes(&self.sp, &self.username, &ops).await?;
        self.mosaics.lock().await.remove(id);
        Ok(())
    }

    /// Deletes one of the user's playlists (removes it from their library).
    pub async fn delete_playlist(&self, id: &str) -> Result<()> {
        self.unfollow_playlist(id).await
    }

    /// Creates a playlist, adds it to the top of the library and returns it.
    pub async fn create_playlist(&self, name: &str, description: &str) -> Result<Playlist> {
        let uri = edit::create_playlist(&self.sp, &self.username, name, description).await?;
        edit::rootlist_changes(&self.sp, &self.username, &[Op::AddAt(0, vec![uri.clone()])]).await?;
        let me = self.display_name.lock().await.clone();
        Ok(Playlist {
            id: metadata::id_of(&uri).to_string(),
            uri,
            name: name.to_string(),
            description: Some(description.to_string()).filter(|d| !d.is_empty()),
            images: Vec::new(),
            owner: Owner {
                id: self.username.clone(),
                display_name: me.or_else(|| Some(self.username.clone())),
            },
            tracks: Some(TotalRef { total: 0 }),
            items: None,
        })
    }

    /// Renames a playlist and/or changes its description (empty = cleared).
    pub async fn edit_playlist(&self, id: &str, name: Option<&str>, description: Option<&str>) -> Result<()> {
        if name.is_some_and(|n| n.trim().is_empty()) {
            return Err(anyhow!("playlist name cannot be empty"));
        }
        let op = Op::Attributes {
            name: name.map(|n| n.trim().to_string()),
            description: description.map(|d| d.trim().to_string()),
        };
        edit::playlist_changes(&self.sp, &self.username, id, &[op]).await
    }

    /// Appends tracks to the end of a playlist.
    pub async fn add_to_playlist(&self, id: &str, uris: &[&str]) -> Result<()> {
        let uris: Vec<String> = uris.iter().map(|u| u.to_string()).collect();
        edit::playlist_changes(&self.sp, &self.username, id, &[Op::AddLast(uris)]).await?;
        self.mosaics.lock().await.remove(id);
        Ok(())
    }

    /// Removes every occurrence of these tracks; returns how many were removed.
    pub async fn remove_from_playlist(&self, id: &str, uris: &[&str]) -> Result<usize> {
        let uris: Vec<String> = uris.iter().map(|u| u.to_string()).collect();
        let n = edit::remove_from_playlist(&self.sp, &self.username, id, &uris).await?;
        self.mosaics.lock().await.remove(id);
        Ok(n)
    }

    /// Moves `length` tracks from `from` to `to` (indices in the full playlist).
    pub async fn move_in_playlist(&self, id: &str, from: u32, length: u32, to: u32) -> Result<()> {
        edit::playlist_changes(&self.sp, &self.username, id, &[Op::Move { from, length, to }]).await?;
        self.mosaics.lock().await.remove(id);
        Ok(())
    }

    /// A playlist's raw URIs, in order (for `move_in_playlist` indices).
    pub async fn playlist_uris(&self, id: &str) -> Result<Vec<String>> {
        edit::playlist_uris(&self.sp, id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_small_album_covers_to_640() {
        let hash = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            hd_image(&format!("https://i.scdn.co/image/{ALBUM_IMAGE_64}{hash}")),
            format!("https://i.scdn.co/image/{ALBUM_IMAGE_640}{hash}")
        );
        assert_eq!(
            hd_image(&format!("https://i.scdn.co/image/{ALBUM_IMAGE_300}{hash}")),
            format!("https://i.scdn.co/image/{ALBUM_IMAGE_640}{hash}")
        );
        let large = format!("https://i.scdn.co/image/{ALBUM_IMAGE_640}{hash}");
        assert_eq!(hd_image(&large), large);
        assert_eq!(
            hd_image("https://example.com/cover.jpg"),
            "https://example.com/cover.jpg"
        );
    }
}
