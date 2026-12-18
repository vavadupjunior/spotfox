//! In-memory caches of collection and artist pages, and of the library.

use super::*;

/// How long a cached collection is served without revalidation; after that it
/// is still shown at once, then refreshed in the background.
pub(super) const COLLECTION_CACHE_TTL: Duration = Duration::from_secs(60);

/// Maximum number of collections kept in memory (LRU eviction).
pub(super) const COLLECTION_CACHE_MAX_ENTRIES: usize = 24;

/// Same as `COLLECTION_CACHE_TTL`, for artist pages.
pub(super) const ARTIST_CACHE_TTL: Duration = Duration::from_secs(600);

pub(super) const ARTIST_CACHE_MAX_ENTRIES: usize = 24;

pub(super) const LIKED_KEY: &str = "liked";

#[derive(Clone, Debug)]
pub(super) enum CollectionKind {
    Liked,
    Playlist(String),
    Album(String),
}

impl CollectionKind {
    pub(super) fn key(&self) -> String {
        match self {
            Self::Liked => LIKED_KEY.to_string(),
            Self::Playlist(id) => playlist_key(id),
            Self::Album(id) => album_key(id),
        }
    }

    pub(super) fn is_liked(&self) -> bool {
        matches!(self, Self::Liked)
    }
}

/// Everything needed to redraw a collection page without the network.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CollectionSnapshot {
    pub(super) kind: String,
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) meta: String,
    pub(super) uri: String,
    /// Header cover (300 px source, loaded at 440 px); empty for Liked Songs.
    pub(super) cover_url: String,
    /// Fallback color until the header cover is decoded.
    pub(super) color: slint::Color,
    pub(super) liked_tile: bool,
    pub(super) show_album: bool,
    pub(super) show_cover: bool,
    pub(super) rows: Vec<Row>,
    pub(super) owned: bool,
    pub(super) can_save: bool,
    pub(super) saved: bool,
    pub(super) description: String,
    pub(super) show_added: bool,
    pub(super) show_plays: bool,
    pub(super) sortable: bool,
}

impl Default for CollectionSnapshot {
    fn default() -> Self {
        Self {
            kind: String::new(),
            title: String::new(),
            subtitle: String::new(),
            meta: String::new(),
            uri: String::new(),
            cover_url: String::new(),
            color: default_coll_color(),
            liked_tile: false,
            show_album: true,
            show_cover: true,
            rows: Vec::new(),
            owned: false,
            can_save: false,
            saved: false,
            description: String::new(),
            show_added: false,
            show_plays: false,
            sortable: false,
        }
    }
}

impl CollectionSnapshot {
    pub(super) fn liked(user_id: &str, rows: Vec<Row>, meta: String) -> Self {
        Self {
            kind: "Playlist".into(),
            title: "Liked Songs".into(),
            meta,
            uri: liked_uri(user_id),
            color: slint::Color::from_rgb_u8(0x4a, 0x3c, 0x9e),
            liked_tile: true,
            show_album: true,
            show_cover: true,
            rows,
            show_added: true,
            sortable: true,
            ..Self::default()
        }
    }
}

#[derive(Clone)]
pub(super) struct CacheLookup {
    pub(super) revision: u64,
    pub(super) snapshot: CollectionSnapshot,
    pub(super) fresh: bool,
}

pub(super) struct CollectionEntry {
    pub(super) snapshot: CollectionSnapshot,
    pub(super) fetched_at: Instant,
    pub(super) dirty: bool,
    pub(super) last_used: u64,
}

impl CollectionEntry {
    pub(super) fn is_fresh(&self) -> bool {
        !self.dirty && self.fetched_at.elapsed() < COLLECTION_CACHE_TTL
    }
}

/// Cache of collection pages (Liked Songs, playlists, albums).
/// `invalidate` marks an entry dirty without dropping it. `revision` is bumped by
/// invalidate/remove/clear so a network load started earlier cannot overwrite newer data.
#[derive(Default)]
pub(super) struct CollectionCache {
    pub(super) entries: HashMap<String, CollectionEntry>,
    pub(super) revision: u64,
    pub(super) clock: u64,
}

impl CollectionCache {
    pub(super) fn lookup(&mut self, key: &str) -> Option<CacheLookup> {
        self.clock = self.clock.wrapping_add(1);
        let last_used = self.clock;
        let revision = self.revision;
        let entry = self.entries.get_mut(key)?;
        entry.last_used = last_used;
        Some(CacheLookup {
            revision,
            snapshot: entry.snapshot.clone(),
            fresh: entry.is_fresh(),
        })
    }

    /// Stores a snapshot if the revision hasn't changed since the load
    /// started. Returns Some(data changed), or None if stale.
    pub(super) fn store_if(&mut self, revision: u64, key: &str, snapshot: CollectionSnapshot) -> Option<bool> {
        if self.revision != revision {
            return None;
        }
        let changed = self.entries.get(key).is_none_or(|entry| entry.snapshot != snapshot);
        self.clock = self.clock.wrapping_add(1);
        let last_used = self.clock;
        self.entries.insert(
            key.to_string(),
            CollectionEntry {
                snapshot,
                fetched_at: Instant::now(),
                dirty: false,
                last_used,
            },
        );
        while self.entries.len() > COLLECTION_CACHE_MAX_ENTRIES {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
        Some(changed)
    }

    pub(super) fn invalidate(&mut self, key: &str) {
        self.revision = self.revision.wrapping_add(1);
        if let Some(entry) = self.entries.get_mut(key) {
            entry.dirty = true;
        }
    }

    pub(super) fn update(&mut self, key: &str, change: impl FnOnce(&mut CollectionSnapshot)) {
        if let Some(entry) = self.entries.get_mut(key) {
            change(&mut entry.snapshot);
        }
    }

    pub(super) fn remove(&mut self, key: &str) {
        self.revision = self.revision.wrapping_add(1);
        self.entries.remove(key);
    }

    pub(super) fn clear(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.entries.clear();
    }
}

/// Everything needed to redraw an artist page without the network.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ArtistSnapshot {
    pub(super) name: String,
    pub(super) uri: String,
    pub(super) meta: String,
    pub(super) bio: String,
    /// Banner picture (loaded through the image cache).
    pub(super) image_url: String,
    pub(super) following: bool,
    pub(super) tracks: Vec<Row>,
    pub(super) related: Vec<Card>,
    pub(super) albums: Vec<Card>,
    pub(super) singles: Vec<Card>,
}

pub(super) struct ArtistEntry {
    pub(super) snapshot: ArtistSnapshot,
    pub(super) fetched_at: Instant,
    pub(super) last_used: u64,
}

/// Cached artist pages, plus which artist the UI's single set of `artist-*`
/// properties currently holds.
///
/// `on_screen`: the artist filling those properties; returning to it redraws
/// nothing, so lists, pictures and scroll position stay. `wanted`: the artist
/// last requested; a network answer is shown only if it still matches.
///
/// Invariant: anyone queueing a change to those properties does so while
/// holding this lock and updates `on_screen` under it.
#[derive(Default)]
pub(super) struct ArtistCache {
    pub(super) entries: HashMap<String, ArtistEntry>,
    pub(super) clock: u64,
    pub(super) wanted: Option<String>,
    pub(super) on_screen: Option<String>,
}

impl ArtistCache {
    /// The page for `id` and whether it is recent enough to be shown as is.
    pub(super) fn lookup(&mut self, id: &str) -> Option<(ArtistSnapshot, bool)> {
        self.clock += 1;
        let clock = self.clock;
        let entry = self.entries.get_mut(id)?;
        entry.last_used = clock;
        Some((entry.snapshot.clone(), entry.fetched_at.elapsed() < ARTIST_CACHE_TTL))
    }

    pub(super) fn store(&mut self, id: &str, snapshot: ArtistSnapshot) {
        self.clock += 1;
        self.entries.insert(
            id.to_string(),
            ArtistEntry {
                snapshot,
                fetched_at: Instant::now(),
                last_used: self.clock,
            },
        );
        while self.entries.len() > ARTIST_CACHE_MAX_ENTRIES {
            // Evict the least recently used, never the page shown or requested.
            let keep = |k: &String| Some(k) == self.on_screen.as_ref() || Some(k) == self.wanted.as_ref();
            let Some(oldest) = self
                .entries
                .iter()
                .filter(|(k, _)| !keep(k))
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    pub(super) fn set_following(&mut self, id: &str, following: bool) {
        if let Some(entry) = self.entries.get_mut(id) {
            entry.snapshot.following = following;
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Default)]
pub(super) struct LibraryCache {
    pub(super) playlists: Vec<Card>,
    pub(super) albums: Vec<Card>,
    pub(super) artists: Vec<Card>,
    pub(super) liked: Option<Card>,
    /// The user's playlists (id, name): targets of "Add to playlist".
    pub(super) owned: Vec<(String, String)>,
    pub(super) loaded: bool,
}
