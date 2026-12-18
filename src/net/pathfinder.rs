//! Persisted GraphQL queries ("pathfinder") used by the desktop UI.
//! Operation names and SHA-256 hashes match the desktop UI bundle (`xpui.spa`);
//! a retired hash fails with `PersistedQueryNotFound` and must be replaced.

use anyhow::Result;
use serde_json::{Value, json};

use super::spclient::SpClient;
use crate::api::{
    Album, Artist, Followers, Image, Owner, Page, Playlist, SearchResults, SimpleArtist, TopResult, Track,
};

pub const SEARCH_DESKTOP: (&str, &str) = (
    "searchDesktop",
    "dd4baf2c2759133c5422531bda654eadd8363589991778e0496abb8b9d9a40bc",
);
pub const ARTIST_OVERVIEW: (&str, &str) = (
    "queryArtistOverview",
    "1ac33ddab5d39a3a9c27802774e6d78b9405cc188c6f75aed007df2a32737c72",
);
pub const ARTIST_DISCOGRAPHY_ALBUMS: (&str, &str) = (
    "queryArtistDiscographyAlbums",
    "5e07d323febb57b4a56a42abbf781490e58764aa45feb6e3dc0591564fc56599",
);
pub const ARTIST_DISCOGRAPHY_SINGLES: (&str, &str) = (
    "queryArtistDiscographySingles",
    "5e07d323febb57b4a56a42abbf781490e58764aa45feb6e3dc0591564fc56599",
);
pub const USER_TOP_CONTENT: (&str, &str) = (
    "userTopContent",
    "61b7353d3625780022dbc63d459eb64cd609e7e5e2a820f9160d65030efe2e15",
);

async fn query(sp: &SpClient, op: (&str, &str), vars: Value) -> Result<Value> {
    sp.pathfinder(op.0, op.1, vars).await
}

// Conversions

fn s(v: &Value, path: &[&str]) -> String {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_str().unwrap_or_default().to_string()
}

fn arr<'a>(v: &'a Value, path: &[&str]) -> &'a [Value] {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_array().map(|a| a.as_slice()).unwrap_or_default()
}

/// GraphQL results wrap the entity in `item.data`, `data`, or nothing.
fn unwrap(v: &Value) -> &Value {
    if v["item"]["data"].is_object() {
        &v["item"]["data"]
    } else if v["data"].is_object() {
        &v["data"]
    } else if v["item"].is_object() {
        &v["item"]
    } else {
        v
    }
}

fn sources(v: &Value) -> Vec<Image> {
    arr(v, &["sources"])
        .iter()
        .filter_map(|src| {
            let url = src["url"].as_str()?.to_string();
            Some(Image {
                url,
                width: src["width"].as_u64().map(|w| w as u32),
                height: src["height"].as_u64().map(|h| h as u32),
            })
        })
        .collect()
}

fn id(uri: &str) -> String {
    uri.rsplit(':').next().unwrap_or_default().to_string()
}

fn simple_artists(v: &Value) -> Vec<SimpleArtist> {
    arr(v, &["items"])
        .iter()
        .map(|a| {
            let uri = s(a, &["uri"]);
            SimpleArtist {
                id: Some(id(&uri)),
                name: s(a, &["profile", "name"]),
                uri,
            }
        })
        .collect()
}

fn album(v: &Value) -> Album {
    let v = unwrap(v);
    let uri = s(v, &["uri"]);
    let year = v["date"]["year"]
        .as_u64()
        .map(|y| y.to_string())
        .unwrap_or_else(|| s(v, &["date", "isoString"]));
    Album {
        id: id(&uri),
        uri,
        name: s(v, &["name"]),
        images: sources(&v["coverArt"]),
        artists: simple_artists(&v["artists"]),
        release_date: year,
        album_type: match s(v, &["type"]).as_str() {
            "SINGLE" | "EP" => "single",
            "COMPILATION" => "compilation",
            _ => "album",
        }
        .into(),
        total_tracks: v["tracks"]["totalCount"].as_u64().unwrap_or(0) as u32,
        tracks: None,
    }
}

fn track(v: &Value) -> Track {
    let v = unwrap(v);
    let v = if v["track"].is_object() { &v["track"] } else { v };
    let uri = s(v, &["uri"]);
    let album = v["albumOfTrack"].is_object().then(|| album(&v["albumOfTrack"]));
    let duration = v["duration"]["totalMilliseconds"]
        .as_u64()
        .or_else(|| v["trackDuration"]["totalMilliseconds"].as_u64())
        .unwrap_or(0);
    let artists = if v["artists"].is_object() {
        &v["artists"]
    } else {
        &v["firstArtist"]
    };
    Track {
        id: Some(id(&uri)),
        uri,
        name: s(v, &["name"]),
        duration_ms: duration,
        explicit: s(v, &["contentRating", "label"]) == "EXPLICIT",
        artists: simple_artists(artists),
        album,
        is_local: false,
        track_number: v["trackNumber"].as_u64().unwrap_or(0) as u32,
        images: Vec::new(),
        show: None,
        // Sent as a decimal string ("1234567"); tolerate a number too.
        playcount: v["playcount"]
            .as_str()
            .and_then(|p| p.parse().ok())
            .or_else(|| v["playcount"].as_u64())
            .unwrap_or(0),
    }
}

fn artist(v: &Value) -> Artist {
    let v = unwrap(v);
    let uri = s(v, &["uri"]);
    let mut images = sources(&v["visuals"]["avatarImage"]);
    if images.is_empty() {
        images = sources(&v["visuals"]["headerImage"]);
    }
    let followers = v["stats"]["followers"].as_u64().map(|total| Followers { total });
    Artist {
        id: id(&uri),
        uri,
        name: s(v, &["profile", "name"]),
        images,
        genres: Vec::new(),
        followers,
        monthly_listeners: v["stats"]["monthlyListeners"].as_u64().unwrap_or(0),
        biography: plain_text(&s(v, &["profile", "biography", "text"])),
        // One level only: a related artist's own relations are not sent.
        related: arr(v, &["relatedContent", "relatedArtists", "items"])
            .iter()
            .map(artist)
            .filter(|a| !a.id.is_empty())
            .collect(),
    }
}

/// Biographies arrive as light HTML (links to other artists, a few entities):
/// keeps the text, drops the tags.
fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let mut text = out;
    for (entity, ch) in [
        ("&quot;", "\""),
        ("&#34;", "\""),
        ("&#39;", "'"),
        ("&apos;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&nbsp;", " "),
        ("&amp;", "&"),
    ] {
        text = text.replace(entity, ch);
    }
    text.trim().to_string()
}

fn playlist(v: &Value) -> Option<Playlist> {
    let v = unwrap(v);
    let uri = s(v, &["uri"]);
    if !uri.starts_with("spotify:playlist:") {
        return None;
    }
    let images = arr(v, &["images", "items"]).first().map(sources).unwrap_or_default();
    let owner = &v["ownerV2"]["data"];
    Some(Playlist {
        id: id(&uri),
        uri,
        name: s(v, &["name"]),
        description: Some(s(v, &["description"])).filter(|d| !d.is_empty()),
        images,
        owner: Owner {
            id: s(owner, &["username"]),
            display_name: Some(s(owner, &["name"])),
        },
        tracks: None,
        items: None,
    })
}

fn page<T>(items: Vec<T>) -> Page<T> {
    Page {
        total: items.len() as u32,
        items,
        next: None,
    }
}

// Operations

/// `total`, when the service gives the real count of matches for a type.
fn counted<T>(mut p: Page<T>, section: &Value) -> Page<T> {
    if let Some(n) = section["totalCount"].as_u64() {
        p.total = n as u32;
    }
    p
}

pub async fn search(sp: &SpClient, term: &str, offset: usize, limit: usize) -> Result<SearchResults> {
    let v = query(
        sp,
        SEARCH_DESKTOP,
        json!({
            "searchTerm": term,
            "offset": offset,
            "limit": limit,
            "numberOfTopResults": 5,
            "includeAudiobooks": true,
            "includeArtistHasConcertsField": false,
            "includePreReleases": true,
            "includeLocalConcertsField": false,
            "includeAuthors": false,
        }),
    )
    .await?;
    let r = &v["data"]["searchV2"];
    let tracks_key = if r["tracksV2"].is_object() {
        "tracksV2"
    } else {
        "tracks"
    };
    let albums_key = if r["albumsV2"].is_object() {
        "albumsV2"
    } else {
        "albums"
    };
    // First entry of a type the interface can show (podcasts, users... are skipped).
    let top = arr(r, &["topResultsV2", "itemsV2"]).iter().find_map(|entry| {
        let item = &entry["item"];
        match item["__typename"].as_str()? {
            "TrackResponseWrapper" => Some(track(item)).filter(|t| !t.uri.is_empty()).map(TopResult::Track),
            "ArtistResponseWrapper" => Some(artist(item)).filter(|a| !a.uri.is_empty()).map(TopResult::Artist),
            "AlbumResponseWrapper" => Some(album(item)).filter(|a| !a.uri.is_empty()).map(TopResult::Album),
            "PlaylistResponseWrapper" => playlist(item).map(TopResult::Playlist),
            _ => None,
        }
    });
    Ok(SearchResults {
        top,
        tracks: Some(counted(
            page(
                arr(r, &[tracks_key, "items"])
                    .iter()
                    .map(track)
                    .filter(|t| !t.uri.is_empty())
                    .collect(),
            ),
            &r[tracks_key],
        )),
        artists: Some(counted(
            page(
                arr(r, &["artists", "items"])
                    .iter()
                    .map(artist)
                    .filter(|a| !a.uri.is_empty())
                    .collect(),
            ),
            &r["artists"],
        )),
        albums: Some(counted(
            page(
                arr(r, &[albums_key, "items"])
                    .iter()
                    .map(album)
                    .filter(|a| !a.uri.is_empty())
                    .collect(),
            ),
            &r[albums_key],
        )),
        playlists: Some(counted(
            page(
                arr(r, &["playlists", "items"])
                    .iter()
                    .map(playlist)
                    .filter(Option::is_some)
                    .collect(),
            ),
            &r["playlists"],
        )),
    })
}

pub async fn artist_overview(sp: &SpClient, artist_id: &str) -> Result<(Artist, Vec<Track>)> {
    let v = query(
        sp,
        ARTIST_OVERVIEW,
        json!({ "uri": format!("spotify:artist:{artist_id}"), "locale": "", "includePrerelease": true }),
    )
    .await?;
    let a = &v["data"]["artistUnion"];
    let top = arr(a, &["discography", "topTracks", "items"])
        .iter()
        .map(track)
        .collect();
    Ok((artist(a), top))
}

pub const BROWSE_PAGE: (&str, &str) = (
    "browsePage",
    "6725ed9af4252225fb94a93debf333e019889f1e2ee732642a3285d0f342ed2d",
);
pub const BROWSE_SECTION: (&str, &str) = (
    "browseSection",
    "eec3907047e0e3b0810507547000fde97b499bb9cb8ea48ae96ea91a8a9dc220",
);

/// The "Made For You" hub: the user's personal mixes, grouped as Spotify
/// groups them (artist mixes, genre mixes, mood mixes...).
const MADE_FOR_YOU: &str = "spotify:page:0JQ5DAt0tbjZptfcdMSKl3";

/// One shelf of the hub: its section URI, its title, its playlists.
pub struct MixSection {
    pub uri: String,
    pub title: String,
    pub playlists: Vec<Playlist>,
}

pub async fn made_for_you(sp: &SpClient) -> Result<Vec<MixSection>> {
    let v = browse_raw(sp, MADE_FOR_YOU).await?;
    let sections = arr(&v["data"]["browse"], &["sections", "items"])
        .iter()
        .map(|sec| MixSection {
            uri: s(sec, &["uri"]),
            title: s(sec, &["data", "title", "transformedLabel"]),
            playlists: arr(sec, &["sectionItems", "items"])
                .iter()
                // Entries the account cannot open come back as `NotFound`.
                .filter(|it| it["content"]["data"]["__typename"] == "Playlist")
                .filter_map(|it| playlist(&it["content"]))
                .map(|mut p| {
                    // The description lists the artists of the mix, as links.
                    p.description = p.description.map(|d| plain_text(&d)).filter(|d| !d.is_empty());
                    p
                })
                .collect(),
        })
        .filter(|sec| !sec.title.is_empty() && sec.playlists.len() >= 3)
        .collect();
    Ok(sections)
}

/// Diagnostic: raw answer of a browse page (`spotify:page:...`) or section (`spotify:section:...`).
pub async fn browse_raw(sp: &SpClient, uri: &str) -> Result<Value> {
    if uri.starts_with("spotify:section:") {
        query(sp, BROWSE_SECTION, json!({ "pagination": { "offset": 0, "limit": 20 }, "uri": uri, "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER", "includeEpisodeContentRatingsV2": false })).await
    } else {
        query(sp, BROWSE_PAGE, json!({ "pagePagination": { "offset": 0, "limit": 10 }, "sectionPagination": { "offset": 0, "limit": 10 }, "uri": uri, "browseEndUserIntegration": "INTEGRATION_WEB_PLAYER", "includeEpisodeContentRatingsV2": false })).await
    }
}

/// Sources for per-track play counts of an album, tried in order. The desktop
/// bundle has no album query, so these `getAlbum` hashes come from other Spotify
/// clients; `spotfox --net-selftest album:auto` checks they still answer.
pub const ALBUM_PLAYCOUNT_SOURCES: &[(&str, &str)] = &[
    (
        "getAlbum",
        "97dd13a1f28c80d66115a13697a7ffd94fe3bebdb94da42159456e1d82bfee76",
    ),
    (
        "getAlbum",
        "8f4cd5650f9d80349dbe68684057476d8bf27a5c51687b2b1686099ab5631589",
    ),
];

/// Play counts by track URI from one source of `ALBUM_PLAYCOUNT_SOURCES`.
pub async fn album_playcounts_from(
    sp: &SpClient,
    album_id: &str,
    source: usize,
) -> Result<std::collections::HashMap<String, u64>> {
    let (op, hash) = ALBUM_PLAYCOUNT_SOURCES[source];
    let count = |v: &Value| v.as_str().and_then(|p| p.parse::<u64>().ok()).or_else(|| v.as_u64());
    let mut out = std::collections::HashMap::new();
    let v = query(
        sp,
        (op, hash),
        json!({ "uri": format!("spotify:album:{album_id}"), "locale": "", "offset": 0, "limit": 300 }),
    )
    .await?;
    for it in arr(&v["data"]["albumUnion"], &["tracksV2", "items"]) {
        let t = &it["track"];
        if let Some(n) = count(&t["playcount"]) {
            out.insert(s(t, &["uri"]), n);
        }
    }
    out.remove("");
    Ok(out)
}

/// Play counts by track URI, from the first source that answers with any.
pub async fn album_playcounts(sp: &SpClient, album_id: &str) -> std::collections::HashMap<String, u64> {
    for source in 0..ALBUM_PLAYCOUNT_SOURCES.len() {
        match album_playcounts_from(sp, album_id, source).await {
            Ok(counts) if !counts.is_empty() => return counts,
            Ok(_) => {}
            Err(e) => log::info!("album play counts, source {source}: {e:#}"),
        }
    }
    Default::default()
}

/// Discography (`albums` or `singles`), in reverse chronological order.
pub async fn artist_discography(sp: &SpClient, artist_id: &str, singles: bool) -> Result<Vec<Album>> {
    let (op, key) = if singles {
        (ARTIST_DISCOGRAPHY_SINGLES, "singles")
    } else {
        (ARTIST_DISCOGRAPHY_ALBUMS, "albums")
    };
    let v = query(
        sp,
        op,
        json!({ "uri": format!("spotify:artist:{artist_id}"), "offset": 0, "limit": 50, "order": "DATE_DESC" }),
    )
    .await?;
    let disco = &v["data"]["artistUnion"]["discography"];
    let groups = if disco[key].is_object() {
        &disco[key]
    } else {
        &disco["all"]
    };
    // Each item is one album with all its editions (explicit and clean,
    // reissues, other territories): only the first, the one Spotify puts
    // forward, is shown, as the official client does.
    let mut out = Vec::new();
    for g in arr(groups, &["items"]) {
        match arr(g, &["releases", "items"]).first() {
            Some(first) => out.push(album(first)),
            None => out.push(album(g)),
        }
    }
    out.retain(|a| !a.uri.is_empty() && (a.album_type == "single") == singles);
    Ok(out)
}

/// Diagnostic: field names of the first top track, as the service sends them.
pub async fn top_track_fields(sp: &SpClient) -> Result<Vec<String>> {
    let input = json!({ "offset": 0, "limit": 5, "sortBy": "AFFINITY", "timeRange": "SHORT_TERM" });
    let v = query(sp, USER_TOP_CONTENT, json!({ "includeTopArtists": false, "topArtistsInput": input, "includeTopTracks": true, "topTracksInput": input })).await?;
    let first = unwrap(
        arr(&v["data"]["me"]["profile"], &["topTracks", "items"])
            .first()
            .unwrap_or(&Value::Null),
    );
    Ok(first
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default())
}

pub async fn top_content(sp: &SpClient, artists: u32, tracks: u32) -> Result<(Vec<Artist>, Vec<Track>)> {
    let input = |limit| json!({ "offset": 0, "limit": limit, "sortBy": "AFFINITY", "timeRange": "SHORT_TERM" });
    let v = query(
        sp,
        USER_TOP_CONTENT,
        json!({
            "includeTopArtists": artists > 0,
            "topArtistsInput": input(artists.max(1)),
            "includeTopTracks": tracks > 0,
            "topTracksInput": input(tracks.max(1)),
        }),
    )
    .await?;
    let p = &v["data"]["me"]["profile"];
    let a = arr(p, &["topArtists", "items"])
        .iter()
        .map(artist)
        .filter(|a| !a.uri.is_empty())
        .collect();
    let t = arr(p, &["topTracks", "items"])
        .iter()
        .map(track)
        .filter(|t| !t.uri.is_empty())
        .collect();
    Ok((a, t))
}
