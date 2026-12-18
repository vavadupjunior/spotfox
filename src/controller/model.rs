//! Plain data shown by the pages: routes, rows, cards, sort orders, formatting.

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Route {
    Home,
    Search,
    Library,
    Liked,
    Playlist(String),
    Album(String),
    Artist(String),
    Queue,
    Settings,
}

impl Route {
    pub(super) fn page(&self) -> &'static str {
        match self {
            Route::Home => "home",
            Route::Search => "search",
            Route::Library => "library",
            Route::Liked | Route::Playlist(_) | Route::Album(_) => "collection",
            Route::Artist(_) => "artist",
            Route::Queue => "queue",
            Route::Settings => "settings",
        }
    }

    pub(super) fn active_id(&self) -> String {
        match self {
            Route::Liked => "liked".into(),
            Route::Playlist(id) | Route::Album(id) | Route::Artist(id) => id.clone(),
            _ => String::new(),
        }
    }
}

// Plain data (Send), converted to Slint types with `to_slint`.

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Row {
    pub(super) uri: String,
    pub(super) id: String,
    pub(super) title: String,
    pub(super) artists: String,
    pub(super) artist_id: String,
    pub(super) album: String,
    pub(super) album_id: String,
    pub(super) duration: String,
    pub(super) cover_url: String,
    pub(super) explicit: bool,
    pub(super) number: i32,
    /// Date added as displayed ("3 days ago", "Dec 11, 2026"), empty otherwise.
    pub(super) added: String,
    /// Play count, grouped by thousands ("1,234,567"); empty when unknown.
    pub(super) plays: String,
    // Sort keys.
    pub(super) added_at: i64,
    pub(super) duration_ms: u64,
    pub(super) track_number: u32,
}

impl Row {
    pub(super) fn from_track(t: &Track, number: usize) -> Self {
        let album = t.album.as_ref();
        let cover_url = album
            .map(|a| pick_image(&a.images, 64))
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| pick_image(&t.images, 64));
        Self {
            uri: t.uri.clone(),
            id: t.id.clone().unwrap_or_default(),
            title: t.name.clone(),
            artists: if t.artists.is_empty() {
                t.show.as_ref().map(|s| s.name.clone()).unwrap_or_default()
            } else {
                t.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
            },
            artist_id: t.artists.first().and_then(|a| a.id.clone()).unwrap_or_default(),
            album: album.map(|a| a.name.clone()).unwrap_or_default(),
            album_id: album.map(|a| a.id.clone()).unwrap_or_default(),
            duration: format_time(t.duration_ms as u32),
            cover_url,
            explicit: t.explicit,
            number: number as i32,
            added: String::new(),
            plays: if t.playcount > 0 {
                group_thousands(t.playcount)
            } else {
                String::new()
            },
            added_at: 0,
            duration_ms: t.duration_ms,
            track_number: t.track_number,
        }
    }

    pub(super) fn with_added(mut self, at: i64) -> Self {
        self.added_at = at;
        self.added = format_added(at);
        self
    }

    pub(super) fn to_slint(&self) -> TrackRow {
        TrackRow {
            uri: self.uri.as_str().into(),
            id: self.id.as_str().into(),
            title: self.title.as_str().into(),
            artists: self.artists.as_str().into(),
            artist_id: self.artist_id.as_str().into(),
            album: self.album.as_str().into(),
            album_id: self.album_id.as_str().into(),
            duration: self.duration.as_str().into(),
            cover: Image::default(),
            cover_url: self.cover_url.as_str().into(),
            explicit: self.explicit,
            number: self.number,
            added: self.added.as_str().into(),
            plays: self.plays.as_str().into(),
        }
    }
}

/// Date added as the official client shows it: relative up to a month, then the date.
pub(super) fn format_added(at: i64) -> String {
    if at <= 0 {
        return String::new();
    }
    let ago = (chrono::Utc::now().timestamp() - at).max(0);
    let unit = |n: i64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    match ago {
        0..60 => "Just now".into(),
        60..3_600 => unit(ago / 60, "minute"),
        3_600..86_400 => unit(ago / 3_600, "hour"),
        86_400..604_800 => unit(ago / 86_400, "day"),
        604_800..2_592_000 => unit(ago / 604_800, "week"),
        _ => chrono::DateTime::from_timestamp(at, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%b %-d, %Y").to_string())
            .unwrap_or_default(),
    }
}

/// Sort order of a collection. `reversed` flips the base direction: newest
/// first for date added, A to Z for text, shortest first for duration.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SortOrder {
    pub(super) key: String,
    pub(super) reversed: bool,
}

impl SortOrder {
    /// Default order, by date added: newest first for liked tracks, oldest
    /// first for a playlist (tracks are appended at the end).
    pub(super) fn natural(liked: bool) -> Self {
        Self {
            key: "added".into(),
            reversed: !liked,
        }
    }

    /// The order after picking `key` in the sort menu. Picking the current
    /// criterion again flips the direction. A list without dates (a Spotify mix)
    /// has no "Date Added" entry, so a third pick restores its original order.
    pub(super) fn picked(&self, key: String, natural: &SortOrder, dated: bool) -> Self {
        if self.key != key {
            // A new criterion starts in its base direction; date starts in the natural one.
            return if key == natural.key {
                natural.clone()
            } else {
                Self { key, reversed: false }
            };
        }
        if !dated && self.reversed && self != natural {
            return natural.clone();
        }
        Self {
            key,
            reversed: !self.reversed,
        }
    }

    /// Sorts a copy of the rows (in server order) and renumbers them.
    /// `natural` is the collection's default order; in a date sort, rows with
    /// equal or missing dates keep their server order.
    pub(super) fn apply(&self, rows: &[Row], natural: &SortOrder) -> Vec<Row> {
        let mut v = rows.to_vec();
        let low = |s: &str| s.to_lowercase();
        match self.key.as_str() {
            "title" => {
                v.sort_by_cached_key(|r| low(&r.title));
                if self.reversed {
                    v.reverse();
                }
            }
            "artist" => {
                v.sort_by_cached_key(|r| (low(&r.artists), low(&r.album), r.track_number));
                if self.reversed {
                    v.reverse();
                }
            }
            "album" => {
                v.sort_by_cached_key(|r| (low(&r.album), r.track_number));
                if self.reversed {
                    v.reverse();
                }
            }
            "duration" => {
                v.sort_by_key(|r| r.duration_ms);
                if self.reversed {
                    v.reverse();
                }
            }
            // Date added: stable sort in the natural direction, so an undated
            // playlist keeps its order and the other direction is its exact reverse.
            _ => {
                if natural.reversed {
                    v.sort_by_key(|r| r.added_at);
                } else {
                    v.sort_by_key(|r| std::cmp::Reverse(r.added_at));
                }
                if self.reversed != natural.reversed {
                    v.reverse();
                }
            }
        }
        for (i, r) in v.iter_mut().enumerate() {
            r.number = i as i32 + 1;
        }
        v
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Card {
    pub(super) id: String,
    pub(super) uri: String,
    pub(super) kind: String,
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) cover_url: String,
    pub(super) round: bool,
}

impl Card {
    /// The search "top result". A track keeps `kind: "track"` so the UI plays
    /// it instead of opening a page.
    pub(super) fn top_result(top: &TopResult) -> Self {
        match top {
            TopResult::Artist(a) => Self::artist(a),
            TopResult::Album(a) => {
                let artists = a.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
                Self {
                    subtitle: if artists.is_empty() {
                        "Album".into()
                    } else {
                        format!("Album · {artists}")
                    },
                    ..Self::album(a)
                }
            }
            TopResult::Playlist(p) => {
                let owner = p.owner.display_name.clone().unwrap_or_else(|| p.owner.id.clone());
                Self {
                    subtitle: format!("Playlist · {owner}"),
                    ..Self::playlist(p)
                }
            }
            TopResult::Track(t) => {
                let artists = t.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
                Self {
                    id: t.id.clone().unwrap_or_default(),
                    uri: t.uri.clone(),
                    kind: "track".into(),
                    title: t.name.clone(),
                    subtitle: if artists.is_empty() {
                        "Song".into()
                    } else {
                        format!("Song · {artists}")
                    },
                    cover_url: t.album.as_ref().map(|a| pick_image(&a.images, 300)).unwrap_or_default(),
                    round: false,
                }
            }
        }
    }

    pub(super) fn playlist(p: &Playlist) -> Self {
        let owner = p.owner.display_name.clone().unwrap_or_else(|| p.owner.id.clone());
        Self {
            id: p.id.clone(),
            uri: p.uri.clone(),
            kind: "playlist".into(),
            title: p.name.clone(),
            subtitle: format!("By {owner}"),
            cover_url: pick_image(&p.images, 300),
            round: false,
        }
    }

    pub(super) fn album(a: &Album) -> Self {
        let year: String = a.release_date.chars().take(4).collect();
        let artists = a.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
        Self {
            id: a.id.clone(),
            uri: a.uri.clone(),
            kind: "album".into(),
            title: a.name.clone(),
            subtitle: match (year.is_empty(), artists.is_empty()) {
                (false, false) => format!("{year} · {artists}"),
                (false, true) => year,
                _ => artists,
            },
            cover_url: pick_image(&a.images, 300),
            round: false,
        }
    }

    pub(super) fn album_in_discography(a: &Album) -> Self {
        let year: String = a.release_date.chars().take(4).collect();
        let kind = match a.album_type.as_str() {
            "single" => "Single",
            "compilation" => "Compilation",
            _ => "Album",
        };
        Self {
            subtitle: if year.is_empty() {
                kind.into()
            } else {
                format!("{year} · {kind}")
            },
            ..Self::album(a)
        }
    }

    pub(super) fn artist(a: &Artist) -> Self {
        Self {
            id: a.id.clone(),
            uri: a.uri.clone(),
            kind: "artist".into(),
            title: a.name.clone(),
            subtitle: "Artist".into(),
            cover_url: pick_image(&a.images, 300),
            round: true,
        }
    }

    pub(super) fn liked(user_id: &str, count: u32) -> Self {
        Self {
            id: "liked".into(),
            uri: liked_uri(user_id),
            kind: "liked".into(),
            title: "Liked Songs".into(),
            subtitle: format!("{count} songs"),
            cover_url: String::new(),
            round: false,
        }
    }

    pub(super) fn to_slint(&self) -> CardItem {
        CardItem {
            id: self.id.as_str().into(),
            uri: self.uri.as_str().into(),
            kind: self.kind.as_str().into(),
            title: self.title.as_str().into(),
            subtitle: self.subtitle.as_str().into(),
            cover: Image::default(),
            cover_url: self.cover_url.as_str().into(),
            round: self.round,
        }
    }

    pub(super) fn to_nav(&self) -> NavEntry {
        NavEntry {
            id: self.id.as_str().into(),
            uri: self.uri.as_str().into(),
            kind: self.kind.as_str().into(),
            title: self.title.as_str().into(),
            subtitle: self.subtitle.as_str().into(),
            cover: Image::default(),
            cover_url: self.cover_url.as_str().into(),
        }
    }
}

pub(super) fn liked_uri(user_id: &str) -> String {
    format!("spotify:user:{user_id}:collection")
}

pub fn format_time(ms: u32) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

pub(super) fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#x2F;", "/")
}

/// Some metadata gives an artist's GID as 32 hex chars instead of the base62
/// id: convert it before querying Pathfinder or metadata/4.
pub(super) fn normalize_artist_id(id: &str) -> String {
    if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        if let Ok(bytes) = crate::net::codec::hex_decode(id) {
            return crate::net::codec::gid_to_base62(&bytes);
        }
    }
    id.to_string()
}

pub(super) fn playlist_key(id: &str) -> String {
    format!("playlist:{id}")
}

pub(super) fn album_key(id: &str) -> String {
    format!("album:{id}")
}

pub(super) fn default_coll_color() -> slint::Color {
    slint::Color::from_rgb_u8(0x3a, 0x35, 0x50)
}

/// The open.spotify.com link for a Spotify URI; such a link is returned as is.
pub(super) fn spotify_link(uri: &str) -> Option<String> {
    if let Some(rest) = uri.strip_prefix("spotify:") {
        let mut parts = rest.splitn(3, ':');
        let kind = parts.next().filter(|s| !s.is_empty())?;
        let id = parts.next().filter(|s| !s.is_empty())?;
        return Some(format!("https://open.spotify.com/{kind}/{id}"));
    }
    if uri.starts_with("https://open.spotify.com/") {
        return Some(uri.to_string());
    }
    None
}

/// Cumulative length of a track list: "2 hr 31 min", or "31 min 5 sec" under an hour.
pub(super) fn format_total(ms: u64) -> String {
    let secs = ms / 1000;
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h} hr {m} min")
    } else {
        format!("{m} min {s} sec")
    }
}

pub(super) fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
