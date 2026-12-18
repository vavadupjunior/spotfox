//! The user's library, through the same services the desktop client uses:
//! `playlist/v2` (rootlist and playlists), `collection/v2` (liked songs,
//! albums, followed artists), `recently-played/v3`, `user-profile-view/v3`.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;

use super::codec::hex_encode;
use super::metadata::{self, image_url};
use super::pb::{Msg, Writer};
use super::sha1::Sha1;
use super::spclient::SpClient;
use crate::api::{Context, Image, Owner, PlayHistory, Playlist, TotalRef, Track, User};

/// Content type required by the collection v2 service (400 otherwise).
const COLLECTION_PROTO: &str = "application/vnd.collection-v2.spotify.proto";

const ROOTLIST_DECORATE: &str = "revision,attributes,length,owner,capabilities,status_code";

pub(crate) fn encode_path(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A playlist's image: `picture` (file ID) or `picture_size` (ready-made URLs).
fn playlist_images(attrs: Msg) -> Vec<Image> {
    let mut v: Vec<Image> = attrs
        .messages(13)
        .filter_map(|p| {
            let url = p.string(2);
            if url.is_empty() {
                return None;
            }
            let width = match p.string(1).as_str() {
                "small" => 60,
                "large" => 640,
                "xlarge" => 1000,
                _ => 300,
            };
            Some(Image {
                url,
                width: Some(width),
                height: Some(width),
            })
        })
        .collect();
    let pic = attrs.bytes(3);
    if v.is_empty() && !pic.is_empty() {
        v.push(Image {
            url: image_url(pic),
            width: Some(300),
            height: Some(300),
        });
    }
    v
}

fn playlist_from(uri: &str, attrs: Msg, length: u32, owner: String) -> Playlist {
    Playlist {
        id: metadata::id_of(uri).to_string(),
        uri: uri.to_string(),
        name: attrs.string(1),
        description: Some(attrs.string(2)).filter(|d| !d.is_empty()),
        images: playlist_images(attrs),
        owner: Owner {
            display_name: Some(owner.clone()),
            id: owner,
        },
        tracks: Some(TotalRef { total: length }),
        items: None,
    }
}

/// Library playlists (rootlist), with folders flattened.
pub async fn rootlist(sp: &SpClient, username: &str) -> Result<Vec<Playlist>> {
    let mut out = Vec::new();
    let mut from = 0;
    loop {
        let path = format!(
            "/playlist/v2/user/{}/rootlist?decorate={ROOTLIST_DECORATE}&from={from}&length=200",
            encode_path(username)
        );
        let body = sp.get_protobuf(&path).await?;
        let list = Msg::new(&body);
        let contents = list.message(5);
        let items: Vec<Msg> = contents.messages(3).collect();
        let metas: Vec<Msg> = contents.messages(4).collect();
        // `meta_items` matches `items` one to one; if the server omits the
        // folder markers, we line them up with the playlists only.
        let per_item = metas.len() == items.len();
        let mut playlist_index = 0;
        for (i, item) in items.iter().enumerate() {
            let uri = item.string(1);
            if !uri.starts_with("spotify:playlist:") {
                continue; // spotify:start-group / end-group (folders)
            }
            let meta_index = if per_item { i } else { playlist_index };
            playlist_index += 1;
            let meta = metas.get(meta_index).copied().unwrap_or(Msg::new(&[]));
            let owner = meta.string(5);
            out.push(playlist_from(&uri, meta.message(2), meta.uint(3) as u32, owner));
        }
        let total = list.uint(2) as usize;
        from += items.len();
        // `truncated` (field 2) means there are more items after this page.
        if items.is_empty() || (from >= total && !contents.boolean(2)) || from >= 5000 {
            break;
        }
    }
    Ok(out)
}

/// A playlist's header (name, description, image, owner, length).
pub async fn playlist(sp: &SpClient, id: &str) -> Result<Playlist> {
    let body = sp
        .get_protobuf(&format!(
            "/playlist/v2/playlist/{id}?decorate=revision,attributes,length,owner&from=0&length=0"
        ))
        .await?;
    let list = Msg::new(&body);
    Ok(playlist_from(
        &format!("spotify:playlist:{id}"),
        list.message(3),
        list.uint(2) as u32,
        list.string(16),
    ))
}

/// When a playlist item was added (`ItemAttributes.timestamp`, in
/// milliseconds), converted to Unix seconds. 0: the playlist doesn't provide it.
fn added_seconds(timestamp: i64) -> i64 {
    // Values in seconds would stay below this threshold until the year 5138.
    if timestamp > 100_000_000_000 {
        timestamp / 1000
    } else {
        timestamp.max(0)
    }
}

/// Gives each resolved track the added date of its item. The metadata may not
/// return every requested track, so we match by URI, in order, so that a song
/// present twice keeps both of its dates.
fn with_dates(tracks: Vec<Track>, items: &[(String, i64)]) -> Vec<(Track, i64)> {
    let mut dates: HashMap<&str, std::collections::VecDeque<i64>> = HashMap::new();
    for (uri, at) in items {
        dates.entry(uri.as_str()).or_default().push_back(*at);
    }
    tracks
        .into_iter()
        .map(|t| {
            let at = dates.get_mut(t.uri.as_str()).and_then(|q| q.pop_front()).unwrap_or(0);
            (t, at)
        })
        .collect()
}

/// A playlist's contents, page by page, resolved into full tracks, each with
/// its added date (Unix seconds, 0 if unknown).
pub async fn playlist_tracks(
    sp: &SpClient,
    id: &str,
    mut on_page: impl FnMut(&[(Track, i64)]),
) -> Result<Vec<(Track, i64)>> {
    let mut out = Vec::new();
    let mut from = 0usize;
    loop {
        let body = sp
            .get_protobuf(&format!("/playlist/v2/playlist/{id}?from={from}&length=100"))
            .await?;
        let list = Msg::new(&body);
        let contents = list.message(5);
        // Item { uri = 1, attributes = 2 { timestamp = 2 } } (playlist4).
        let items: Vec<(String, i64)> = contents
            .messages(3)
            .map(|i| (i.string(1), added_seconds(i.message(2).int(2))))
            .collect();
        if items.is_empty() {
            break;
        }
        from += items.len();
        let playable: Vec<String> = items
            .iter()
            .map(|(u, _)| u)
            .filter(|u| u.starts_with("spotify:track:") || u.starts_with("spotify:episode:"))
            .cloned()
            .collect();
        let page = with_dates(metadata::tracks(sp, &playable).await?, &items);
        on_page(&page);
        out.extend(page);
        let total = list.uint(2) as usize;
        if from >= total || !contents.boolean(2) || from >= 10_000 {
            break;
        }
    }
    Ok(out)
}

// collection/v2

/// Walks a collection set (`collection`, `artist`, `show`...).
pub async fn collection_uris(sp: &SpClient, username: &str, set: &str, max: usize) -> Result<Vec<String>> {
    Ok(collection_items(sp, username, set, max)
        .await?
        .into_iter()
        .map(|e| e.uri)
        .collect())
}

/// An item of a collection set (`CollectionItem`).
#[derive(Debug, Clone, Default)]
pub struct CollectionEntry {
    pub uri: String,
    /// When it was added, in Unix seconds.
    pub added_at: i64,
    /// Context (`playcontextbans`), empty otherwise.
    pub context: String,
}

/// Like [`collection_uris`], with each item's added date and context.
pub async fn collection_items(sp: &SpClient, username: &str, set: &str, max: usize) -> Result<Vec<CollectionEntry>> {
    let mut out = Vec::new();
    let mut token = String::new();
    loop {
        let mut req = Writer::new();
        req.string(1, username).string(2, set).string_opt(3, &token).int(4, 300);
        let body = sp
            .post_typed("/collection/v2/paging", COLLECTION_PROTO, req.finish())
            .await?;
        let page = Msg::new(&body);
        for item in page.messages(1) {
            if !item.boolean(3) {
                out.push(CollectionEntry {
                    uri: item.string(1),
                    added_at: item.int(2),
                    context: item.string(4),
                });
            }
        }
        token = page.string(2);
        if token.is_empty() || out.len() >= max {
            break;
        }
    }
    Ok(out)
}

/// Adds items to or removes them from the collection (`collection/v2/write`).
pub async fn collection_write(sp: &SpClient, username: &str, set: &str, uris: &[&str], saved: bool) -> Result<()> {
    collection_write_in(sp, username, set, uris, "", saved).await
}

/// Like [`collection_write`], with a context (`CollectionItem.context_uri`),
/// used by the `playcontextbans` set (song hidden in a playlist).
pub async fn collection_write_in(
    sp: &SpClient,
    username: &str,
    set: &str,
    uris: &[&str],
    context_uri: &str,
    saved: bool,
) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let mut req = Writer::new();
    req.string(1, username).string(2, set);
    for uri in uris {
        let mut item = Writer::new();
        item.string(1, uri).int(2, now.as_secs() as i64);
        if !saved {
            item.boolean(3, true);
        }
        item.string_opt(4, context_uri);
        req.message(3, &item);
    }
    let update_id = hex_encode(&Sha1::digest(&now.as_nanos().to_le_bytes())[..16]);
    req.string(4, &update_id);
    sp.post_typed("/collection/v2/write", COLLECTION_PROTO, req.finish())
        .await?;
    Ok(())
}

// Misc

pub async fn profile(sp: &SpClient, username: &str) -> Result<User> {
    let v = sp
        .get_json(&format!(
            "/user-profile-view/v3/profile/{}?playlist_limit=0&artist_limit=0&episode_limit=0&market=from_token",
            encode_path(username)
        ))
        .await?;
    let image = v
        .get("image_url")
        .and_then(|u| u.as_str())
        .unwrap_or_default()
        .to_string();
    Ok(User {
        id: username.to_string(),
        display_name: v.get("name").and_then(|n| n.as_str()).map(String::from),
        images: if image.is_empty() {
            Vec::new()
        } else {
            vec![Image {
                url: image,
                width: Some(300),
                height: Some(300),
            }]
        },
    })
}

/// Recently played contexts, filled in with the metadata of their last track.
pub async fn recently_played(sp: &SpClient, username: &str) -> Result<Vec<PlayHistory>> {
    let v = match sp
        .get_json(&format!(
            "/recently-played/v3/user/{}/recently-played?format=json&offset=0&limit=50&filter=default,collection-new-episodes&market=from_token",
            encode_path(username)
        ))
        .await
    {
        Ok(v) => v,
        // Account with no history: the service answers 404.
        Err(e) if e.downcast_ref::<super::spclient::HttpError>().is_some_and(|h| h.status == reqwest::StatusCode::NOT_FOUND) => {
            return Ok(Vec::new());
        }
        Err(e) => return Err(e),
    };
    let contexts: Vec<(String, String)> = v
        .get("playContexts")
        .and_then(|p| p.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    let uri = c.get("uri")?.as_str()?.to_string();
                    let last = c
                        .get("lastPlayedTrackUri")
                        .and_then(|t| t.as_str())
                        .unwrap_or_default()
                        .to_string();
                    Some((uri, last))
                })
                .collect()
        })
        .unwrap_or_default();

    // One track per context for the artwork (album cover).
    let mut wanted: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for (ctx, last) in &contexts {
        let t = if ctx.starts_with("spotify:album:") || ctx.starts_with("spotify:track:") {
            ctx
        } else {
            last
        };
        if !t.is_empty() && seen.insert(t.clone()) {
            wanted.push(t.clone());
        }
    }
    let data = metadata::get_many(sp, &wanted).await.unwrap_or_default();

    Ok(contexts
        .into_iter()
        .map(|(ctx, last)| {
            let kind = ctx.split(':').nth(1).unwrap_or_default().to_string();
            let track = if kind == "album" {
                data.get(&ctx).map(|raw| {
                    let album = metadata::decode_album(Msg::new(raw));
                    Track {
                        album: Some(album),
                        ..Default::default()
                    }
                })
            } else {
                data.get(if kind == "track" { &ctx } else { &last })
                    .map(|raw| metadata::decode_track(Msg::new(raw)))
            };
            PlayHistory {
                track,
                context: Some(Context { uri: ctx, kind }),
            }
        })
        .collect())
}

/// Image ID (`ab67...`, 40 hex characters) of an `i.scdn.co` URL.
fn image_id(url: &str) -> Option<&str> {
    let id = url.strip_prefix("https://i.scdn.co/image/")?;
    (id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}

/// Default cover for a playlist without an image: a mosaic of the first 4
/// distinct album covers (`mosaic.scdn.co`), or the first cover if there are
/// fewer than 4: same rule as the official client.
pub async fn playlist_mosaic(sp: &SpClient, id: &str) -> Result<Vec<Image>> {
    let body = sp
        .get_protobuf(&format!("/playlist/v2/playlist/{id}?from=0&length=30"))
        .await?;
    let list = Msg::new(&body);
    let uris: Vec<String> = list
        .message(5)
        .messages(3)
        .map(|i| i.string(1))
        .filter(|u| u.starts_with("spotify:track:"))
        .collect();
    if uris.is_empty() {
        return Ok(Vec::new());
    }
    let tracks = metadata::tracks(sp, &uris).await?;
    let mut covers: Vec<Vec<Image>> = Vec::new();
    let mut seen = HashSet::new();
    for t in &tracks {
        let Some(album) = &t.album else { continue };
        if album.images.is_empty() || !seen.insert(album.uri.clone()) {
            continue;
        }
        covers.push(album.images.clone());
        if covers.len() == 4 {
            break;
        }
    }
    if covers.len() == 4 {
        // For each album, the 640 px cover (or the largest one).
        let ids: Option<Vec<&str>> = covers
            .iter()
            .map(|imgs| {
                let best = imgs
                    .iter()
                    .find(|i| i.width == Some(640))
                    .or_else(|| imgs.iter().max_by_key(|i| i.width.unwrap_or(0)))?;
                image_id(&best.url)
            })
            .collect();
        if let Some(ids) = ids {
            let joined = ids.concat();
            return Ok([60u32, 300, 640]
                .into_iter()
                .map(|w| Image {
                    url: format!("https://mosaic.scdn.co/{w}/{joined}"),
                    width: Some(w),
                    height: Some(w),
                })
                .collect());
        }
    }
    Ok(covers.into_iter().next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(uri: &str) -> Track {
        Track {
            uri: uri.into(),
            ..Default::default()
        }
    }

    #[test]
    fn playlist_dates_come_in_milliseconds() {
        assert_eq!(added_seconds(1_700_000_000_000), 1_700_000_000);
        // Already seconds, or absent: left alone.
        assert_eq!(added_seconds(1_700_000_000), 1_700_000_000);
        assert_eq!(added_seconds(0), 0);
        assert_eq!(added_seconds(-5), 0);
    }

    #[test]
    fn each_track_gets_the_date_of_its_own_entry() {
        let items = vec![
            ("spotify:track:a".to_string(), 100),
            ("spotify:track:gone".to_string(), 200),
            ("spotify:track:b".to_string(), 300),
            // The same song added a second time, later.
            ("spotify:track:a".to_string(), 400),
        ];
        // The metadata service did not return "gone".
        let tracks = vec![
            track("spotify:track:a"),
            track("spotify:track:b"),
            track("spotify:track:a"),
        ];
        let dated: Vec<(String, i64)> = with_dates(tracks, &items)
            .into_iter()
            .map(|(t, at)| (t.uri, at))
            .collect();
        assert_eq!(
            dated,
            vec![
                ("spotify:track:a".to_string(), 100),
                ("spotify:track:b".to_string(), 300),
                ("spotify:track:a".to_string(), 400),
            ]
        );
        // A track the list does not know gets no date rather than someone else's.
        assert_eq!(with_dates(vec![track("spotify:track:x")], &items)[0].1, 0);
    }
}
