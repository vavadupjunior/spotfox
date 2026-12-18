//! Catalog metadata via `extended-metadata` (batched requests, like the
//! desktop client) and `metadata/4` (single entity), decoded from the
//! `metadata.proto` protobuf into the app's models.

use std::collections::HashMap;

use anyhow::{Result, bail};

use super::codec::{base62_to_gid, gid_to_base62, hex_encode};
use super::pb::{Msg, Writer};
use super::spclient::SpClient;
use crate::api::{Album, Artist, Image, Show, SimpleArtist, Track};

/// Extension kinds (`extension_kind.proto`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Artist = 8,
    Album = 9,
    Track = 10,
    Episode = 12,
}

impl Kind {
    pub fn of_uri(uri: &str) -> Option<Self> {
        match uri.split(':').nth(1)? {
            "track" => Some(Self::Track),
            "album" => Some(Self::Album),
            "artist" => Some(Self::Artist),
            "episode" => Some(Self::Episode),
            _ => None,
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Artist => "artist",
            Self::Album => "album",
            Self::Track => "track",
            Self::Episode => "episode",
        }
    }
}

pub fn id_of(uri: &str) -> &str {
    uri.rsplit(':').next().unwrap_or_default()
}

/// Fetches one entity via `GET /metadata/4/{type}/{gid hex}`.
pub async fn get_one(sp: &SpClient, kind: Kind, id: &str) -> Result<Vec<u8>> {
    let gid = base62_to_gid(id)?;
    sp.get_protobuf(&format!(
        "/metadata/4/{}/{}?market=from_token",
        kind.path(),
        hex_encode(&gid)
    ))
    .await
}

/// Fetches several entities in a single `POST /extended-metadata/v0/extended-metadata` request.
/// Returns the raw data keyed by URI (entities that failed are omitted).
pub async fn get_many(sp: &SpClient, uris: &[String]) -> Result<HashMap<String, Vec<u8>>> {
    let mut out = HashMap::new();
    for chunk in uris.chunks(100) {
        let mut header = Writer::new();
        header.string(2, "premium");
        let mut req = Writer::new();
        req.message(1, &header);
        let mut any = false;
        for uri in chunk {
            let Some(kind) = Kind::of_uri(uri) else { continue };
            let mut q = Writer::new();
            q.int(1, kind as i64);
            let mut er = Writer::new();
            er.string(1, uri).message(2, &q);
            req.message(2, &er);
            any = true;
        }
        if !any {
            continue;
        }
        let body = sp
            .post_protobuf(
                "/extended-metadata/v0/extended-metadata?market=from_token",
                req.finish(),
            )
            .await?;
        let resp = Msg::new(&body);
        for array in resp.messages(2) {
            for data in array.messages(3) {
                let status = data.message(1).uint(1);
                let uri = data.string(2);
                let value = data.message(3).bytes(2);
                if (status == 0 || status == 200) && !value.is_empty() {
                    out.insert(uri, value.to_vec());
                }
            }
        }
    }
    Ok(out)
}

/// Typed variant: tracks (and episodes) in the requested order.
pub async fn tracks(sp: &SpClient, uris: &[String]) -> Result<Vec<Track>> {
    let data = get_many(sp, uris).await?;
    Ok(uris
        .iter()
        .filter_map(|u| {
            let raw = data.get(u)?;
            Some(match Kind::of_uri(u)? {
                Kind::Track => decode_track(Msg::new(raw)),
                Kind::Episode => decode_episode(Msg::new(raw)),
                _ => return None,
            })
        })
        .collect())
}

pub async fn albums(sp: &SpClient, uris: &[String]) -> Result<Vec<Album>> {
    let data = get_many(sp, uris).await?;
    Ok(uris
        .iter()
        .filter_map(|u| data.get(u).map(|r| decode_album(Msg::new(r))))
        .collect())
}

pub async fn artists(sp: &SpClient, uris: &[String]) -> Result<Vec<Artist>> {
    let data = get_many(sp, uris).await?;
    Ok(uris
        .iter()
        .filter_map(|u| data.get(u).map(|r| decode_artist(Msg::new(r))))
        .collect())
}

pub async fn album_with_tracks(sp: &SpClient, id: &str) -> Result<(Album, Vec<Track>)> {
    let raw = get_one(sp, Kind::Album, id).await?;
    let m = Msg::new(&raw);
    if m.validate().is_err() || !m.has(1) {
        bail!("album {id}: unreadable response");
    }
    let album = decode_album(m);
    // The album's tracks only contain their GID: fill them in with a batch request.
    let uris: Vec<String> = m
        .messages(11)
        .flat_map(|disc| disc.messages(3).collect::<Vec<_>>())
        .map(|t| format!("spotify:track:{}", gid_to_base62(t.bytes(1))))
        .collect();
    let mut tracks = tracks(sp, &uris).await?;
    for t in &mut tracks {
        if t.album.is_none() {
            let mut a = album.clone();
            a.tracks = None;
            t.album = Some(a);
        }
    }
    Ok((album, tracks))
}

// Decoding

pub fn image_url(file_id: &[u8]) -> String {
    format!("https://i.scdn.co/image/{}", hex_encode(file_id))
}

fn decode_image(m: Msg) -> Image {
    let width = match m.sint(3) {
        w if w > 0 => w as u32,
        _ => match m.uint(2) {
            1 => 64,
            2 => 640,
            3 => 1280,
            _ => 300,
        },
    };
    Image {
        url: image_url(m.bytes(1)),
        width: Some(width),
        height: Some(width),
    }
}

/// Images from a `repeated Image` list and/or an `ImageGroup`.
fn images(m: Msg, list: u32, group: u32) -> Vec<Image> {
    let mut v: Vec<Image> = m.messages(list).map(decode_image).collect();
    if v.is_empty() && group != 0 {
        v = m.message(group).messages(1).map(decode_image).collect();
    }
    v
}

fn simple_artist(m: Msg) -> SimpleArtist {
    let id = gid_to_base62(m.bytes(1));
    SimpleArtist {
        uri: format!("spotify:artist:{id}"),
        id: Some(id),
        name: m.string(2),
    }
}

pub fn decode_track(m: Msg) -> Track {
    let id = gid_to_base62(m.bytes(1));
    let album = m.has(3).then(|| decode_album(m.message(3)));
    // External ids (type, id): the ISRC identifies the recording across editions.
    if let Some(isrc) = m
        .messages(10)
        .find(|e| e.string(1).eq_ignore_ascii_case("isrc"))
        .map(|e| e.string(2))
    {
        crate::same_song::note(&format!("spotify:track:{id}"), &isrc);
    }
    Track {
        uri: format!("spotify:track:{id}"),
        id: Some(id),
        name: m.string(2),
        duration_ms: m.sint(7).max(0) as u64,
        explicit: m.boolean(9),
        artists: m.messages(4).map(simple_artist).collect(),
        album,
        is_local: false,
        track_number: m.sint(5).max(0) as u32,
        images: Vec::new(),
        show: None,
        playcount: 0,
    }
}

pub fn decode_episode(m: Msg) -> Track {
    let id = gid_to_base62(m.bytes(1));
    let show = m.message(71);
    Track {
        uri: format!("spotify:episode:{id}"),
        id: Some(id),
        name: m.string(2),
        duration_ms: m.sint(7).max(0) as u64,
        explicit: m.boolean(70),
        artists: Vec::new(),
        album: None,
        is_local: false,
        track_number: 0,
        images: m.message(68).messages(1).map(decode_image).collect(),
        show: show.has(1).then(|| Show {
            id: gid_to_base62(show.bytes(1)),
            name: show.string(2),
        }),
        playcount: 0,
    }
}

pub fn decode_album(m: Msg) -> Album {
    let id = gid_to_base62(m.bytes(1));
    let date = m.message(6);
    let release_date = match (date.sint(1), date.sint(2), date.sint(3)) {
        (y, mo, d) if y > 0 && mo > 0 && d > 0 => format!("{y:04}-{mo:02}-{d:02}"),
        (y, _, _) if y > 0 => format!("{y:04}"),
        _ => String::new(),
    };
    let album_type = match m.uint(4) {
        2 => "single",
        3 => "compilation",
        4 => "single", // EP: grouped with singles, like the Web API
        _ => "album",
    }
    .to_string();
    let total_tracks = m.messages(11).map(|d| d.messages(3).count() as u32).sum();
    Album {
        uri: format!("spotify:album:{id}"),
        id,
        name: m.string(2),
        images: images(m, 9, 17),
        artists: m.messages(3).map(simple_artist).collect(),
        release_date,
        album_type,
        total_tracks,
        tracks: None,
    }
}

pub fn decode_artist(m: Msg) -> Artist {
    let id = gid_to_base62(m.bytes(1));
    Artist {
        uri: format!("spotify:artist:{id}"),
        id,
        name: m.string(2),
        images: images(m, 11, 17),
        genres: Vec::new(),
        followers: None,
        ..Default::default()
    }
}

/// Albums of a discography group (`album_group` = 5, `single_group` = 6). An
/// `AlbumGroup` holds the editions of one album: only the first is kept.
pub fn artist_group_albums(m: Msg, field: u32) -> Vec<Album> {
    m.messages(field)
        .filter_map(|g| g.messages(1).next())
        .map(decode_album)
        .collect()
}
