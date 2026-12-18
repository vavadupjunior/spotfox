//! The controller: turns UI actions and player events into API calls and UI updates.
//! Each submodule adds one area's methods to `Controller`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt;
use parking_lot::Mutex;
use rand::seq::SliceRandom;
use rodio::Source;
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, VecModel};
use souvlaki::MediaControlEvent;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::api::{self, Album, Api, Artist, Playlist, TopResult, Track, pick_image};
use crate::auth::Auth;
use crate::config::{Config, paths};
use crate::equalizer::{self as eq, BAND_COUNT, EqHandle, EqSettings};
use crate::images::{self, ImageLoader, Pixels};
use crate::media::Media;
use crate::net::connect::LocalPlaybackState;
use crate::player::TrackInfo;
use crate::stream::StreamClient;
use crate::theme::{self, Theme};
use crate::{AppState, AppWindow, CardItem, NavEntry, TrackRow};

mod audio;
mod cache;
mod library;
mod lyrics;
mod model;
mod pages;
mod playback;
mod profile;
mod queue;
mod remote;
mod resume;
mod save;
mod search;
mod session;
mod settings;
mod shortcuts;
#[cfg(test)]
mod tests;
mod views;

pub use audio::clamp_speed;
use audio::*;
use cache::*;
pub use model::format_time;
use model::*;
use pages::*;
use search::*;
use views::*;

thread_local! {
    /// Windows media controls (they live on the UI thread).
    pub static MEDIA: RefCell<Option<Media>> = const { RefCell::new(None) };
}

#[derive(Debug)]
pub enum Cmd {
    Login,
    /// The browser sign-in finished (or failed).
    LoginFinished(std::result::Result<Auth, String>),
    Logout,
    /// Kind, id, and how far the page being left is scrolled (for "back").
    Navigate(String, String, f32),
    Back,
    Search(String),
    /// Enter in the search field: search at once and remember the query.
    CommitSearch(String),
    SearchMore,
    RemoveRecentSearch(String),
    ClearRecentSearches,
    PlayInList(String, usize),
    PlayItem(String),
    TogglePlay,
    Next,
    Prev,
    Seek(u32),
    SeekLyric(u32),
    SetVolume(f32),
    ToggleShuffle,
    CycleRepeat,
    ToggleLike,
    LikeUri(String),
    QueueUri(String),
    CopyLink(String),
    SaveTrack(String, String),
    ToggleCollSaved,
    ToggleFollowArtist,
    /// Name, description, track to add to it ("" for none).
    CreatePlaylist(String, String, String),
    /// Id, name, description.
    SavePlaylistDetails(String, String, String),
    /// Opens the file dialog for a new profile picture.
    PickProfilePicture,
    /// The picture chosen and prepared (JPEG), waiting for Save.
    ProfilePicturePicked(Vec<u8>),
    /// Saves the profile: name, and the picture ("" unchanged, "new", "removed").
    SaveProfile(String, String),
    /// A profile save finished: the name now on Spotify if it changed, and
    /// whether the new picture went through.
    ProfileSaved(Option<String>, bool),
    DeletePlaylist(String),
    /// A playlist is gone: it leaves the history, and its page if shown.
    PlaylistDeleted(String),
    /// Unfollow a playlist (it leaves the library).
    RemovePlaylist(String),
    AddToPlaylist(String, String),
    RemoveFromPlaylist(String),
    /// The library changed on the server: reload the sidebar and the Library page.
    LibraryChanged,
    /// Reloads the playlist if it is on screen.
    RefreshPlaylist(String),
    /// Sorts the liked tracks: date added, title, artist, album, duration.
    SortCollection(String),
    SetTheme(String),
    SetDynamicAccent(bool),
    SetBitrate(u16),
    /// 0 = automatic, 96/160/320 kbit/s or 1000 = Lossless (FLAC).
    SetAudioQuality(u16),
    SetNormalization(bool),
    SetEqEnabled(bool),
    SetEqPreamp(f32),
    SetEqBand(i32, f32),
    SetEqPreset(String),
    ResetEq,
    /// Searches within the collection on screen.
    FilterCollection(String),
    /// Playback speed (0.5 to 2.0).
    SetSpeed(f32),
    /// Speed changes the tempo only (time-stretching) or tempo and pitch.
    SetKeepPitch(bool),
    SetCompactRows(bool),
    /// Reloads the page that failed to load.
    Retry,
    /// Startup could not reach Spotify: try again.
    RetryStartup,
    /// Writes the settings changed in the last moments (see `save_config_soon`).
    FlushConfig,

    SetLibraryFilter(String),
    OpenThemesFolder,
    /// Start menu (app menu) and desktop shortcuts, and whether the answer
    /// comes from the one-time offer.
    SetShortcuts(bool, bool, bool),
    DismissShortcuts,
    Media(MediaControlEvent),
    NpColor((u8, u8, u8)),
    AudioReady(Vec<u8>, u32, u64, f32),
    PrefetchReady(String),
    SourceStarted(u64),
    SourceEnded(u64),
    Spectrum([f32; 4]),
    AudioFailed(String, u64),
    AudioTick,
    TrackMeta(crate::player::TrackInfo, u64),
    LyricsLoaded {
        uri: String,
        seq: u64,
        result: Result<Option<crate::lyrics::Lyrics>, String>,
    },
    PlayQueue {
        context: String,
        rows: Vec<Row>,
        index: usize,
        seq: u64,
    },
    PlayContextFailed(String, u64),
    Enqueue {
        uri: String,
        row: Option<Row>,
    },
    Shutdown(tokio::sync::oneshot::Sender<()>),
}

// Shared state

#[derive(Default)]
struct Lists {
    coll_context: String,
    /// Liked tracks in server order (the base for sorting).
    coll_rows: Vec<Row>,
    /// `coll` is sorted differently from the context: playback follows `coll`.
    coll_sorted: bool,
    coll: Vec<String>,
    /// Search typed into the collection on screen ("": all its tracks).
    coll_filter: String,
    home: Vec<String>,
    home_rows: Vec<Row>,
    search: Vec<String>,
    search_rows: Vec<Row>,
    /// Offset of the next page of search results (0: nothing to continue).
    search_next: usize,
    search_cards: [usize; 3],
    /// Popular tracks of the artist page.
    artist_rows: Vec<Row>,
    queue: Vec<String>,
}

struct Shared {
    ui: slint::Weak<AppWindow>,
    images: Arc<ImageLoader>,
    nav_gen: AtomicU64,
    /// Bumped at sign-out: work started for the previous account is dropped.
    session_gen: AtomicU64,
    lists: Mutex<Lists>,
    library: Mutex<LibraryCache>,
    /// Liked track URIs: the single source for every heart in the interface
    /// (read on the UI thread by `AppState.is-liked`).
    liked: Mutex<HashSet<String>>,
    /// In-memory cache of collection pages (instant display when coming back).
    collection_cache: Mutex<CollectionCache>,
    /// Same for artist pages.
    artist_cache: Mutex<ArtistCache>,
}

impl Shared {
    /// Tells the interface that the liked set changed: every row re-asks `is-liked`.
    fn likes_changed(&self) {
        self.ui(|app| {
            let s = app.global::<AppState>();
            s.set_likes_rev(s.get_likes_rev().wrapping_add(1));
        });
    }

    /// The liked track that is this song: `uri` itself, or another edition of
    /// the same recording (an album can exist in several editions, each with
    /// its own ids). None when the song is not liked.
    fn liked_copy(&self, uri: &str) -> Option<String> {
        let set = self.liked.lock();
        if set.contains(uri) {
            return Some(uri.to_string());
        }
        crate::same_song::find(uri, set.iter()).cloned()
    }

    /// Applies a like or unlike at once, before the server confirms it.
    fn set_liked_local(&self, uri: &str, liked: bool) {
        {
            let mut set = self.liked.lock();
            if liked {
                set.insert(uri.to_string());
            } else {
                set.remove(uri);
            }
        }
        self.likes_changed();
    }

    fn invalidate_collection(&self, key: &str) {
        self.collection_cache.lock().invalidate(key);
    }

    fn update_collection(&self, key: &str, change: impl FnOnce(&mut CollectionSnapshot)) {
        self.collection_cache.lock().update(key, change);
    }

    fn remove_collection(&self, key: &str) {
        self.collection_cache.lock().remove(key);
    }

    /// Forgets every cached page (collections and artists): another account, a fresh login.
    fn clear_collection_cache(&self) {
        self.collection_cache.lock().clear();
        self.artist_cache.lock().clear();
    }

    /// A track removed from likes also leaves the in-memory snapshot; the
    /// revision is invalidated to force a background revalidation.
    fn remove_liked_cache_row(&self, uri: &str) {
        let mut cache = self.collection_cache.lock();
        cache.invalidate(LIKED_KEY);
        cache.update(LIKED_KEY, |snapshot| {
            let before = snapshot.rows.len();
            snapshot.rows.retain(|row| row.uri != uri);
            if snapshot.rows.len() != before {
                snapshot.meta = liked_meta(&snapshot.rows);
            }
        });
    }

    /// Reloads the liked set from the collection index.
    async fn sync_likes(&self, api: &Api) {
        let session = self.session_gen.load(Ordering::SeqCst);
        match api.liked_set().await {
            Ok(_) if self.session_gen.load(Ordering::SeqCst) != session => {}
            Ok(set) => {
                let uris: Vec<String> = set.iter().cloned().collect();
                *self.liked.lock() = set;
                self.likes_changed();
                // The recordings of liked songs, to recognise their other editions.
                match api.note_recordings(&uris).await {
                    Ok(()) => self.likes_changed(),
                    Err(e) => log::warn!("liked recordings: {e:#}"),
                }
            }
            Err(e) => log::warn!("liked tracks: {e:#}"),
        }
    }

    fn ui(&self, f: impl FnOnce(&AppWindow) + Send + 'static) {
        let _ = self.ui.upgrade_in_event_loop(move |app| f(&app));
    }

    /// Update tied to the current page (skipped if the user has navigated away).
    fn ui_if(self: &Arc<Self>, epoch: u64, f: impl FnOnce(&AppWindow) + Send + 'static) {
        let me = self.clone();
        let _ = self.ui.upgrade_in_event_loop(move |app| {
            if me.nav_gen.load(Ordering::SeqCst) == epoch {
                f(&app);
            }
        });
    }

    fn current_gen(&self) -> u64 {
        self.nav_gen.load(Ordering::SeqCst)
    }

    fn toast(&self, text: impl Into<String>) {
        let text = text.into();
        self.ui(move |app| show_toast(app, &text));
    }

    /// Loads a list's covers in batches without blocking the interface.
    fn load_covers(self: &Arc<Self>, target: Target, urls: Vec<String>, size: u32, epoch: Option<u64>) {
        let mut seen = HashSet::new();
        let urls: Vec<String> = urls
            .into_iter()
            .filter(|u| !u.is_empty() && seen.insert(u.clone()))
            .collect();
        if urls.is_empty() {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let images = me.images.clone();
            let mut stream = futures::stream::iter(urls)
                .map(|url| {
                    let images = images.clone();
                    async move {
                        let loaded = images.load(&url, size).await;
                        (url, loaded)
                    }
                })
                .buffer_unordered(8);
            let mut batch: Vec<(String, Pixels)> = Vec::new();
            let mut last_flush = Instant::now();
            while let Some((url, loaded)) = stream.next().await {
                if let Some(g) = epoch {
                    if me.current_gen() != g {
                        return;
                    }
                }
                if let Some(l) = loaded {
                    batch.push((url, l.pixels));
                }
                if batch.len() >= 24 || (last_flush.elapsed() > Duration::from_millis(120) && !batch.is_empty()) {
                    me.flush_covers(target, std::mem::take(&mut batch));
                    last_flush = Instant::now();
                }
            }
            if !batch.is_empty() {
                me.flush_covers(target, batch);
            }
        });
    }

    fn flush_covers(&self, target: Target, batch: Vec<(String, Pixels)>) {
        self.ui(move |app| {
            let map: HashMap<String, Image> = batch
                .into_iter()
                .map(|(url, px)| (url, Image::from_rgba8(px)))
                .collect();
            apply_covers(app, target, &map);
        });
    }
}

thread_local! {
    static TOAST_SEQ: RefCell<u64> = const { RefCell::new(0) };
}

pub fn show_toast(app: &AppWindow, text: &str) {
    let s = app.global::<AppState>();
    s.set_toast_text(text.into());
    s.set_toast_visible(true);
    let seq = TOAST_SEQ.with(|t| {
        *t.borrow_mut() += 1;
        *t.borrow()
    });
    let weak = app.as_weak();
    slint::Timer::single_shot(Duration::from_millis(2600), move || {
        if TOAST_SEQ.with(|t| *t.borrow()) == seq {
            if let Some(app) = weak.upgrade() {
                app.global::<AppState>().set_toast_visible(false);
            }
        }
    });
}

// Controller

#[derive(Default)]
struct NowPlaying {
    track: Option<TrackInfo>,
    playing: bool,
    position: u32,
    liked: bool,
    shuffle: bool,
    repeat_context: bool,
    repeat_track: bool,
    color: Option<(u8, u8, u8)>,
}

/// Result of a next-track prefetch, shared between the background download
/// task and playback so a skip awaits the work already in progress instead of
/// starting a second request.
type PrefetchCell = Arc<tokio::sync::OnceCell<std::result::Result<Arc<crate::stream::PlayableAudio>, String>>>;

struct Prefetch {
    uri: String,
    cell: PrefetchCell,
}

struct QueuedNext {
    seq: u64,
    row_index: usize,
    uri: String,
    transport: crate::ogg_source::Transport,
    duration_ms: u32,
    cancel: Arc<AtomicBool>,
}

pub struct Controller {
    shared: Arc<Shared>,
    tx: UnboundedSender<Cmd>,
    config: Config,
    themes: Vec<Theme>,
    auth: Option<Arc<Auth>>,
    api: Option<Arc<Api>>,
    user_id: String,
    /// Pages to go back to, each with how far it was scrolled when it was left.
    history: Vec<(Route, f32)>,
    current: Route,
    search_gen: Arc<AtomicU64>,
    /// The query on screen, and the last ones the user committed.
    search_query: String,
    recent: Vec<String>,
    np: NowPlaying,
    last_local_volume: Instant,
    streams: Option<Arc<StreamClient>>,
    audio_out: Option<AudioHandle>,
    audio_duration_ms: u32,
    eq: EqHandle,
    speed: crate::stretch::SpeedControl,
    source_seq: u64,
    current_source_seq: u64,
    queued: Option<QueuedNext>,
    /// A browser sign-in is under way.
    login_pending: bool,
    /// The account's name as shown on its profile.
    display_name: String,
    /// A new profile picture (JPEG) chosen in the dialog, not saved yet.
    profile_picture: Option<Vec<u8>>,
    /// A profile save is under way.
    profile_saving: bool,
    /// The song restored at startup and where to start it (taken by the first play).
    resume_at: Option<(String, u32)>,
    /// When the playback state was last saved.
    playback_saved: Instant,
    /// What the Windows media panel was last told: playing, position, when.
    media_published: Option<(bool, u64, Instant)>,
    /// Settings changed and not written yet (see `save_config_soon`).
    config_save_pending: bool,
    /// Failed attempts to reach Spotify at startup (spaces the retries).
    startup_attempts: u32,
    /// Songs in a row that could not be played (stops a skipping loop).
    failed_in_row: usize,
    /// Next track whose gapless preparation failed (not retried).
    gapless_failed: Option<String>,
    prefetch: Option<Prefetch>,
    lyrics_cache: HashMap<String, Option<crate::lyrics::Lyrics>>,
    lyrics_uri: String,
    current_lyrics: Option<crate::lyrics::Lyrics>,
    lyrics_loading: bool,
    lyrics_active: i32,
    lyrics_seq: u64,
    /// The order chosen for each collection that has been sorted (Liked Songs,
    /// playlists), by collection key. Kept while the app runs.
    sorts: HashMap<String, SortOrder>,
    queue: Vec<Row>,
    queue_origin: Vec<Row>,
    queue_index: Option<usize>,
    queue_context: String,
    context_seq: u64,
    track_seq: u64,
    tick_running: bool,
}

impl Controller {
    pub fn new(ui: slint::Weak<AppWindow>, tx: UnboundedSender<Cmd>, config: Config, themes: Vec<Theme>) -> Self {
        let shared = Arc::new(Shared {
            ui,
            images: ImageLoader::new(),
            nav_gen: AtomicU64::new(0),
            session_gen: AtomicU64::new(0),
            lists: Mutex::new(Lists::default()),
            library: Mutex::new(LibraryCache::default()),
            liked: Mutex::new(HashSet::new()),
            collection_cache: Mutex::new(CollectionCache::default()),
            artist_cache: Mutex::new(ArtistCache::default()),
        });
        // These callbacks run on the UI thread, like this constructor.
        if let Some(app) = shared.ui.upgrade() {
            let sh = shared.clone();
            app.global::<AppState>()
                .on_is_liked(move |uri, _rev| sh.liked_copy(uri.as_str()).is_some());
            let sh = shared.clone();
            app.global::<AppState>()
                .on_owns_playlist(move |id, _n| sh.library.lock().owned.iter().any(|(pid, _)| pid == id.as_str()));
        }
        let speed = crate::stretch::SpeedControl::new(config.playback_speed, config.keep_pitch);
        let eq = EqHandle::new(EqSettings {
            enabled: config.eq_enabled,
            preamp_db: config.eq_preamp,
            bands_db: eq_bands_array(&config.eq_bands),
        });
        Self {
            shared,
            tx,
            config,
            themes,
            auth: None,
            api: None,
            user_id: String::new(),
            history: Vec::new(),
            current: Route::Home,
            search_gen: Arc::new(AtomicU64::new(0)),
            search_query: String::new(),
            recent: load_recent(),
            np: NowPlaying::default(),
            last_local_volume: Instant::now() - Duration::from_secs(10),
            streams: None,
            audio_out: None,
            audio_duration_ms: 0,
            eq,
            speed,
            source_seq: 0,
            current_source_seq: 0,
            queued: None,
            login_pending: false,
            display_name: String::new(),
            profile_picture: None,
            profile_saving: false,
            resume_at: None,
            playback_saved: Instant::now(),
            media_published: None,
            config_save_pending: false,
            startup_attempts: 0,
            failed_in_row: 0,
            gapless_failed: None,
            prefetch: None,
            lyrics_cache: HashMap::new(),
            lyrics_uri: String::new(),
            current_lyrics: None,
            lyrics_loading: false,
            lyrics_active: -1,
            lyrics_seq: 0,
            sorts: HashMap::new(),
            queue: Vec::new(),
            queue_origin: Vec::new(),
            queue_index: None,
            queue_context: String::new(),
            context_seq: 0,
            track_seq: 0,
            tick_running: false,
        }
    }

    pub async fn run(mut self, mut rx: UnboundedReceiver<Cmd>) {
        self.startup().await;
        while let Some(cmd) = rx.recv().await {
            if let Cmd::Shutdown(ack) = cmd {
                self.shutdown().await;
                let _ = ack.send(());
                break;
            }
            self.handle(cmd).await;
        }
    }

    async fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Login => self.login(),
            Cmd::LoginFinished(result) => self.login_finished(result).await,
            Cmd::Logout => self.logout().await,
            Cmd::Navigate(kind, id, scroll) => {
                let route = match kind.as_str() {
                    "home" => Route::Home,
                    "search" => Route::Search,
                    "library" => Route::Library,
                    "liked" => Route::Liked,
                    "playlist" => Route::Playlist(id),
                    "album" => Route::Album(id),
                    "artist" => Route::Artist(normalize_artist_id(&id)),
                    "queue" => Route::Queue,
                    "settings" => Route::Settings,
                    _ => return,
                };
                self.go(route, Some(scroll), 0.0);
            }
            Cmd::Back => {
                // Back to the page, and to the place on it.
                if let Some((prev, scroll)) = self.history.pop() {
                    self.go(prev, None, scroll);
                }
            }
            Cmd::Search(q) => self.search(q, false),
            Cmd::CommitSearch(q) => {
                self.search(q, true);
                self.remember_search();
            }
            Cmd::SearchMore => self.search_more(),
            Cmd::RemoveRecentSearch(q) => {
                self.recent.retain(|r| r != &q);
                self.save_recent();
            }
            Cmd::ClearRecentSearches => {
                self.recent.clear();
                self.save_recent();
            }
            Cmd::PlayInList(list, index) => self.play_in_list(&list, index),
            Cmd::PlayItem(uri) => self.play_item(&uri),
            Cmd::TogglePlay => self.toggle_play(),
            Cmd::Next => self.next_track(false),
            Cmd::Prev => self.prev_track(),
            Cmd::Seek(ms) => self.seek_audio(ms),
            Cmd::SeekLyric(ms) => self.seek_lyric(ms),
            Cmd::SetVolume(v) => {
                self.last_local_volume = Instant::now();
                let volume = v.clamp(0.0, 1.0);
                self.config.volume = volume;
                if let Some(ref h) = self.audio_out {
                    h.set_volume(volume);
                }
                self.connect_volume(volume);
                self.save_config_soon();
            }
            Cmd::ToggleShuffle => self.toggle_shuffle(),
            Cmd::CycleRepeat => {
                let (ctx, trk) = match (self.np.repeat_context, self.np.repeat_track) {
                    (_, true) => (false, false),
                    (true, false) => (true, true),
                    (false, false) => (true, false),
                };
                self.np.repeat_context = ctx;
                self.np.repeat_track = trk;
                let mode = if trk {
                    2
                } else if ctx {
                    1
                } else {
                    0
                };
                self.shared.ui(move |app| app.global::<AppState>().set_np_repeat(mode));
                if self.audio_out.is_some() {
                    self.connect_publish();
                }
                self.refresh_prefetch();
            }
            Cmd::ToggleLike => self.toggle_like(),
            Cmd::LikeUri(uri) => self.like_uri(uri),
            Cmd::QueueUri(uri) => self.queue_uri(uri),
            Cmd::CopyLink(uri) => self.copy_link(&uri),
            Cmd::SaveTrack(uri, name) => self.save_track(uri, name),
            Cmd::ToggleCollSaved => self.toggle_coll_saved(),
            Cmd::ToggleFollowArtist => self.toggle_follow_artist(),
            Cmd::CreatePlaylist(name, description, uri) => self.create_playlist(name, description, uri),
            Cmd::SavePlaylistDetails(id, name, description) => self.save_playlist_details(id, name, description),
            Cmd::PickProfilePicture => self.pick_profile_picture(),
            Cmd::ProfilePicturePicked(jpeg) => self.profile_picture = Some(jpeg),
            Cmd::SaveProfile(name, picture) => self.save_profile(name, picture),
            Cmd::ProfileSaved(name, picture_saved) => self.profile_saved(name, picture_saved),
            Cmd::DeletePlaylist(id) => self.delete_playlist(id),
            Cmd::PlaylistDeleted(id) => {
                let gone = Route::Playlist(id);
                self.history.retain(|(route, _)| *route != gone);
                if self.current == gone {
                    // Home, without putting the deleted page in the history.
                    self.go(Route::Home, None, 0.0);
                }
            }
            Cmd::RemovePlaylist(id) => self.remove_playlist(id),
            Cmd::AddToPlaylist(uri, id) => self.add_to_playlist(uri, id),
            Cmd::RemoveFromPlaylist(uri) => self.remove_from_playlist(uri),
            Cmd::LibraryChanged => {
                self.shared.library.lock().loaded = false;
                self.load_sidebar();
                if self.current == Route::Library {
                    if let Some(api) = self.api.clone() {
                        self.load_library(api);
                    }
                }
            }
            Cmd::SortCollection(key) => {
                // The collection on screen: picking its current criterion again flips the direction.
                let kind = match &self.current {
                    Route::Liked => CollectionKind::Liked,
                    Route::Playlist(id) => CollectionKind::Playlist(id.clone()),
                    _ => return,
                };
                let Some(current) = self.sort_for(&kind) else { return };
                let natural = SortOrder::natural(kind.is_liked());
                // A Spotify mix gives no dates: it has no "Date Added" to sort by.
                let dated = kind.is_liked() || self.shared.lists.lock().coll_rows.iter().any(|r| r.added_at > 0);
                let order = current.picked(key, &natural, dated);
                self.sorts.insert(kind.key(), order.clone());
                apply_collection_view(&self.shared, self.shared.current_gen(), Some(&order), &natural);
            }
            Cmd::RefreshPlaylist(id) => {
                self.shared.invalidate_collection(&playlist_key(&id));
                if self.current == Route::Playlist(id.clone()) {
                    // Reloaded in place: the page keeps its scroll position, its
                    // search and the lyrics panel (navigating would reset them).
                    if let Some(api) = self.api.clone() {
                        let epoch = self.shared.current_gen();
                        self.load_collection(CollectionKind::Playlist(id), api, epoch);
                    }
                }
            }
            Cmd::SetTheme(name) => {
                self.config.theme = name;
                self.config.save();
                self.apply_theme(true);
            }
            Cmd::SetDynamicAccent(on) => {
                self.config.dynamic_accent = on;
                self.config.save();
                self.apply_theme(true);
            }
            Cmd::SetAudioQuality(q) => {
                let q = if [0, 96, 160, 320, crate::stream::LOSSLESS_KBPS].contains(&q) {
                    q
                } else {
                    0
                };
                if q != self.config.audio_quality {
                    self.config.audio_quality = q;
                    self.config.save();
                    self.shared.toast("Applies to upcoming tracks");
                }
                self.shared
                    .ui(move |app| app.global::<AppState>().set_audio_quality(q as i32));
            }
            Cmd::SetBitrate(b) => {
                self.config.bitrate = b;
                self.config.save();
                self.shared
                    .ui(move |app| app.global::<AppState>().set_bitrate(b as i32));
                self.shared.toast("Quality applies on next launch");
            }
            Cmd::SetNormalization(on) => {
                self.config.normalization = on;
                self.config.save();
                self.shared
                    .ui(move |app| app.global::<AppState>().set_normalization(on));
                self.shared.toast("Applies to the next track");
            }
            Cmd::SetEqEnabled(on) => {
                self.config.eq_enabled = on;
                self.config.save();
                self.apply_eq();
            }
            Cmd::SetEqPreamp(v) => {
                self.config.eq_preamp = eq_db(v);
                self.update_eq_preset_id();
                self.apply_eq();
                self.save_config_soon();
            }
            Cmd::SetEqBand(index, v) => {
                if let Some(gain) = self
                    .config
                    .eq_bands
                    .get_mut(index.clamp(0, BAND_COUNT as i32 - 1) as usize)
                {
                    *gain = eq_db(v);
                }
                self.update_eq_preset_id();
                self.apply_eq();
                self.save_config_soon();
            }
            Cmd::SetEqPreset(id) => {
                if let Some((preamp, bands)) = eq::preset_by_id(&id) {
                    self.config.eq_enabled = true;
                    self.config.eq_preamp = preamp;
                    self.config.eq_bands = bands.to_vec();
                    self.config.eq_preset = id;
                    self.config.save();
                    self.apply_eq();
                }
            }
            Cmd::FilterCollection(query) => {
                self.shared.lists.lock().coll_filter = query;
                let (order, natural) = match &self.current {
                    Route::Liked => (self.sort_for(&CollectionKind::Liked), SortOrder::natural(true)),
                    Route::Playlist(id) => (
                        self.sort_for(&CollectionKind::Playlist(id.clone())),
                        SortOrder::natural(false),
                    ),
                    Route::Album(_) => (None, SortOrder::natural(false)),
                    _ => return,
                };
                apply_collection_view(&self.shared, self.shared.current_gen(), order.as_ref(), &natural);
            }
            Cmd::SetSpeed(speed) => {
                let speed = clamp_speed(speed);
                if speed == self.config.playback_speed {
                    return;
                }
                self.config.playback_speed = speed;
                // A slider being dragged: one write once it settles, not one per step.
                self.save_config_soon();
                self.apply_speed();
                self.shared.ui(move |app| app.global::<AppState>().set_np_speed(speed));
            }
            Cmd::SetKeepPitch(on) => {
                self.config.keep_pitch = on;
                self.config.save();
                self.apply_speed();
                self.shared.ui(move |app| app.global::<AppState>().set_np_keep_pitch(on));
            }
            Cmd::SetCompactRows(on) => {
                self.config.compact_rows = on;
                self.config.save();
                self.shared.ui(move |app| app.global::<AppState>().set_compact_rows(on));
            }
            Cmd::FlushConfig => {
                if self.config_save_pending {
                    self.config_save_pending = false;
                    self.config.save();
                }
            }
            Cmd::RetryStartup => {
                if self.api.is_none() {
                    self.startup().await;
                }
            }
            Cmd::Retry => {
                let route = self.current.clone();
                self.go(route, None, 0.0);
            }
            Cmd::ResetEq => {
                self.config.eq_bands = vec![0.0; BAND_COUNT];
                self.config.eq_preamp = 0.0;
                self.config.eq_preset = "flat".into();
                self.config.save();
                self.apply_eq();
            }

            Cmd::SetLibraryFilter(f) => self.apply_library_filter(f),
            Cmd::OpenThemesFolder => {
                if let Err(e) = open::that_detached(&paths().themes_dir) {
                    log::warn!("opening the themes folder: {e}");
                }
            }
            Cmd::SetShortcuts(menu, desktop, from_offer) => {
                self.set_shortcuts(crate::shortcuts::Shortcuts { menu, desktop }, from_offer)
            }
            Cmd::DismissShortcuts => self.dismiss_shortcuts(),
            Cmd::Media(ev) => self.media_event(ev),
            Cmd::NpColor(c) => {
                self.np.color = Some(c);
                if self.config.dynamic_accent {
                    self.apply_theme(true);
                }
            }
            Cmd::AudioReady(audio, duration_ms, seq, gain) => {
                if seq == self.track_seq {
                    self.play_audio(audio, duration_ms, gain);
                }
            }
            Cmd::PrefetchReady(uri) => {
                if self.prefetch.as_ref().is_some_and(|p| p.uri == uri) {
                    self.maybe_enqueue_gapless();
                }
            }
            Cmd::SourceStarted(seq) => self.on_source_started(seq),
            Cmd::SourceEnded(seq) => self.on_source_ended(seq),
            Cmd::Spectrum(levels) => {
                self.shared.ui(move |app| {
                    let s = app.global::<AppState>();
                    s.set_spec_bass(levels[0]);
                    s.set_spec_low_mid(levels[1]);
                    s.set_spec_high_mid(levels[2]);
                    s.set_spec_treble(levels[3]);
                });
            }
            Cmd::AudioFailed(msg, seq) => {
                if seq == self.track_seq {
                    log::warn!("playback failed: {msg}");
                    self.skip_unplayable("This song isn't available");
                }
            }
            Cmd::AudioTick => self.audio_tick(),
            Cmd::TrackMeta(info, seq) => {
                if seq == self.track_seq {
                    self.on_track(info);
                }
            }
            Cmd::LyricsLoaded { uri, seq, result } => self.lyrics_loaded(uri, seq, result),
            Cmd::PlayQueue {
                context,
                rows,
                index,
                seq,
            } => {
                if seq == self.context_seq {
                    if rows.is_empty() {
                        self.shared.ui(|app| app.global::<AppState>().set_np_loading(false));
                        self.shared.toast("This playlist is empty");
                    } else {
                        self.start_queue(rows, index, context);
                    }
                }
            }
            Cmd::PlayContextFailed(msg, seq) => {
                if seq == self.context_seq {
                    log::warn!("context load: {msg}");
                    self.shared.ui(|app| app.global::<AppState>().set_np_loading(false));
                    self.shared.toast("Couldn't start playback");
                }
            }
            Cmd::Enqueue { uri, row } => self.enqueue_row(uri, row),
            Cmd::Shutdown(_) => {}
        }
    }
}

#[allow(unused)]
fn _assert_send() {
    fn is_send<T: Send>() {}
    is_send::<Row>();
    is_send::<Card>();
    is_send::<api::Track>();
}
