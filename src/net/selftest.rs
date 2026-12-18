//! `spotfox --net-selftest [search]`: exercises every native service and
//! prints a report (never printing any token or credential).

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::api::Api;
use crate::auth::Auth;

async fn step<T>(
    name: &str,
    f: impl std::future::Future<Output = Result<T>>,
    show: impl Fn(&T) -> String,
) -> Option<T> {
    let t = Instant::now();
    match f.await {
        Ok(v) => {
            println!("[ OK ] {name:<28} {:>5} ms  {}", t.elapsed().as_millis(), show(&v));
            Some(v)
        }
        Err(e) => {
            println!("[FAIL] {name:<28} {:>5} ms  {e:#}", t.elapsed().as_millis());
            None
        }
    }
}

/// First login: OAuth in the browser, then a native login5 session.
async fn first_login() -> Result<()> {
    println!("Login: finish signing in to Spotify in your browser…");
    let auth = Auth::login().await?;
    let _token = auth.access_token().await?;
    println!("OAuth: logged in, token saved.");
    Ok(())
}

pub async fn run(query: Option<String>) -> Result<()> {
    println!(
        "Spotfox — native network diagnostics (emulated client: Spotify {} {})",
        super::session::CLIENT_VERSION,
        super::session::PLATFORM
    );
    let (login, write, query) = match query.as_deref() {
        Some("--login") => (true, false, None),
        Some("--write") => (false, true, None),
        _ => (false, false, query),
    };
    if login {
        if let Err(e) = first_login().await {
            println!("[FAIL] first login: {e:#}");
            return Ok(());
        }
    }
    let oauth = match Auth::restore().await {
        Ok(a) => a.map(Arc::new),
        Err(e) => {
            println!("saved OAuth token is unusable: {e:#}");
            None
        }
    };
    println!(
        "credentials: credentials={} oauth={}",
        super::session::StoredCredentials::load().is_some(),
        oauth.is_some()
    );
    let Some(api) = step("session (client-token+login5)", Api::connect(oauth), |_| String::new()).await else {
        return Ok(());
    };
    // `--net-selftest discography:<artist name>`: the artist's albums, and any
    // title listed twice for the same year (editions should be merged).
    if let Some(name) = query.as_deref().and_then(|q| q.strip_prefix("discography:")) {
        let found = step("search artist", api.search(name), |r| {
            format!("{} artists", r.artists.as_ref().map_or(0, |p| p.items.len()))
        })
        .await;
        let Some(artist) = found.and_then(|r| r.artists).and_then(|p| p.items.into_iter().next()) else {
            return Ok(());
        };
        println!("artist: {}", artist.name);
        if let Some(albums) = step("albums", api.artist_albums(&artist.id, "album"), |a| {
            format!("{} albums", a.len())
        })
        .await
        {
            let mut seen = std::collections::HashMap::new();
            for a in &albums {
                let year = a.release_date.get(..4).unwrap_or("?");
                println!("   {year}  {}", a.name);
                *seen.entry((a.name.to_lowercase(), year.to_string())).or_insert(0) += 1;
            }
            let dupes: Vec<_> = seen.iter().filter(|(_, n)| **n > 1).collect();
            println!("listed more than once: {}", dupes.len());
            for ((title, year), n) in dupes {
                println!("   {year}  {title}  x{n}");
            }
        }
        return Ok(());
    }
    // `--net-selftest playlist:<id>[:<track id>]`: the playlist's items as
    // stored (raw URI) and as resolved; with a track id, only the matching
    // items, then an audio fetch for each.
    if let Some(rest) = query.as_deref().and_then(|q| q.strip_prefix("playlist:")) {
        let (id, filter) = rest.split_once(':').unwrap_or((rest, ""));
        let Some(items) = step("playlist", api.playlist_tracks(id, |_| {}), |t| format!("{} items", t.len())).await
        else {
            return Ok(());
        };
        let streams = crate::stream::StreamClient::new(api.sp().clone());
        for (i, it) in items.iter().enumerate() {
            let Some(t) = it.item.as_ref() else { continue };
            let artists: Vec<&str> = t.artists.iter().map(|a| a.name.as_str()).collect();
            let matches = filter.is_empty()
                || t.uri.ends_with(filter)
                || t.name.to_lowercase().contains(&filter.to_lowercase());
            if !matches {
                continue;
            }
            println!("#{i:<3} {}  {} - {}  ({} ms)", t.uri, artists.join(", "), t.name, t.duration_ms);
            if !filter.is_empty() {
                step("  audio", streams.get_audio(&t.uri, 160), |a| format!("{} bytes", a.ogg.len())).await;
            }
        }
        return Ok(());
    }
    // `--net-selftest playable:<playlist id>`: which of a playlist's tracks
    // play directly, through an equivalent release, or not at all.
    if let Some(id) = query.as_deref().and_then(|q| q.strip_prefix("playable:")) {
        let Some(items) = step("playlist", api.playlist_tracks(id, |_| {}), |t| format!("{} items", t.len())).await
        else {
            return Ok(());
        };
        let streams = crate::stream::StreamClient::new(api.sp().clone());
        let (mut direct, mut relinked, mut failed) = (0, 0, 0);
        for (i, it) in items.iter().enumerate() {
            let Some(t) = it.item.as_ref() else { continue };
            if !t.uri.starts_with("spotify:track:") {
                continue;
            }
            match streams.probe(&t.uri).await {
                Ok(None) => direct += 1,
                Ok(Some(alt)) => {
                    relinked += 1;
                    println!("#{i:<3} {} - {}  -> equivalent {alt}", t.uri, t.name);
                }
                Err(e) => {
                    failed += 1;
                    println!("#{i:<3} {} - {}  NOT PLAYABLE: {e:#}", t.uri, t.name);
                }
            }
        }
        println!("direct: {direct}, through an equivalent: {relinked}, not playable: {failed}");
        return Ok(());
    }
    // `--net-selftest find:<text>`: track results of a search, and whether
    // each one's audio can be fetched.
    if let Some(text) = query.as_deref().and_then(|q| q.strip_prefix("find:")) {
        let Some(found) = step("search", api.search(text), |_| String::new()).await else {
            return Ok(());
        };
        let streams = crate::stream::StreamClient::new(api.sp().clone());
        for t in found.tracks.map(|p| p.items).unwrap_or_default().into_iter().take(5) {
            let artists: Vec<&str> = t.artists.iter().map(|a| a.name.as_str()).collect();
            let album = t.album.as_ref().map(|a| a.name.as_str()).unwrap_or("");
            println!("{}  {} - {}  [{album}]  ({} ms)", t.uri, artists.join(", "), t.name, t.duration_ms);
            step("  audio", streams.get_audio(&t.uri, 160), |a| format!("{} bytes", a.ogg.len())).await;
        }
        return Ok(());
    }
    // `--net-selftest alternatives:<uri>`: the track's restrictions and the
    // equivalent tracks its metadata lists.
    if let Some(uri) = query.as_deref().and_then(|q| q.strip_prefix("alternatives:")) {
        let id = uri.rsplit(':').next().unwrap_or(uri);
        let gid = crate::net::codec::hex_encode(&crate::net::codec::base62_to_gid(id)?);
        let Some(raw) = step("metadata", api.sp().get_protobuf(&format!("/metadata/4/track/{gid}?market=from_token")), |r| {
            format!("{} bytes", r.len())
        })
        .await
        else {
            return Ok(());
        };
        let md = crate::net::pb::Msg::new(&raw);
        println!("restrictions: {}", md.messages(11).count());
        for alt in md.messages(13) {
            let alt_id = crate::net::codec::gid_to_base62(alt.bytes(1));
            println!("alternative: spotify:track:{alt_id}");
        }
        return Ok(());
    }
    // `--net-selftest audio:<uri>`: fetches a track's audio like the player.
    if let Some(uri) = query.as_deref().and_then(|q| q.strip_prefix("audio:")) {
        let streams = crate::stream::StreamClient::new(api.sp().clone());
        step("audio", streams.get_audio(uri, 160), |a| format!("{} bytes", a.ogg.len())).await;
        return Ok(());
    }
    // `--net-selftest profile-check`: the profile endpoints answer (nothing
    // visible changes: same name, test picture uploaded but not applied).
    if query.as_deref() == Some("profile-check") {
        step("profile endpoints", api.check_profile_endpoints(), |s| s.clone()).await;
        return Ok(());
    }
    // `--net-selftest top-fields`: fields of a track from the personal top list.
    if query.as_deref() == Some("top-fields") {
        step("userTopContent", api.top_track_fields(), |f| format!("{f:?}")).await;
        return Ok(());
    }
    // `--net-selftest playlist-dates`: are playlist added dates being read?
    // (Only counts and years: no names or titles.)
    if query.as_deref() == Some("playlist-dates") {
        let playlists = step("rootlist", api.my_playlists(), |p| format!("{} playlists", p.len()))
            .await
            .unwrap_or_default();
        for (i, p) in playlists.iter().take(4).enumerate() {
            step(
                &format!("playlist {} (contents)", i + 1),
                api.playlist_tracks(&p.id, |_| {}),
                |t| {
                    let dates: Vec<i64> = t.iter().map(|x| x.added_at).filter(|at| *at > 1_000_000_000).collect();
                    let year = |at: Option<&i64>| at.map_or("-".to_string(), |at| (1970 + at / 31_556_952).to_string());
                    format!(
                        "{} tracks, {} with added date, from {} to {}",
                        t.len(),
                        dates.len(),
                        year(dates.iter().min()),
                        year(dates.iter().max())
                    )
                },
            )
            .await;
        }
        return Ok(());
    }
    // `--net-selftest browse:<uri>`: saves the raw response to the file named by SPOTFOX_DUMP.
    // `--net-selftest liked-dupes`: liked songs present twice (same name and
    // artists, different ids), and what links them on Spotify's side.
    if query.as_deref() == Some("liked-dupes") {
        let saved = step("liked songs", api.saved_tracks(|_| {}), |s| {
            format!("{} songs", s.len())
        })
        .await
        .unwrap_or_default();
        let mut groups: std::collections::HashMap<(String, String), Vec<String>> = std::collections::HashMap::new();
        for t in saved.iter().filter_map(|s| s.track.as_ref()) {
            let artists = t
                .artists
                .iter()
                .map(|a| a.name.to_lowercase())
                .collect::<Vec<_>>()
                .join(", ");
            groups
                .entry((t.name.to_lowercase(), artists))
                .or_default()
                .push(t.uri.clone());
        }
        let dupes: Vec<_> = groups.into_iter().filter(|(_, v)| v.len() > 1).collect();
        println!("{} songs liked more than once", dupes.len());
        for ((name, artists), uris) in dupes.iter().take(8) {
            println!("- {name} / {artists}");
            let raw = api.tracks_raw(uris).await.unwrap_or_default();
            for uri in uris {
                let Some(bytes) = raw.get(uri) else { continue };
                let m = crate::net::pb::Msg::new(bytes);
                let ids: Vec<String> = m
                    .messages(10)
                    .map(|e| format!("{}={}", e.string(1), e.string(2)))
                    .collect();
                let alts: Vec<String> = m
                    .messages(13)
                    .map(|a| crate::net::codec::gid_to_base62(a.bytes(1)))
                    .collect();
                let album = m.message(3);
                println!(
                    "    {uri}  album={} ({})  ids={ids:?}  alternatives={alts:?}",
                    crate::net::codec::gid_to_base62(album.bytes(1)),
                    album.string(2)
                );
            }
        }
        return Ok(());
    }
    if let Some(uri) = query.as_deref().and_then(|q| q.strip_prefix("browse:")) {
        if let Some(v) = step("browse", api.browse_raw(uri), |v| {
            format!("{} bytes", v.to_string().len())
        })
        .await
        {
            if let Ok(path) = std::env::var("SPOTFOX_DUMP") {
                let _ = std::fs::write(path, serde_json::to_string_pretty(&v).unwrap_or_default());
            }
        }
        return Ok(());
    }
    // `--net-selftest album:<id>`: which sources provide per-track play counts.
    if let Some(id) = query.as_deref().and_then(|q| q.strip_prefix("album:")) {
        // Account type: only prints the field names and the `product` value.
        for path in ["/melody/v1/product_state?market=from_token", "/product-state/v1/values"] {
            step(path, api.probe_json(path), |v| {
                let keys: Vec<&str> = v
                    .as_object()
                    .map(|o| o.keys().map(String::as_str).take(12).collect())
                    .unwrap_or_default();
                format!(
                    "product={:?} type={:?} fields={keys:?}",
                    v["product"].as_str(),
                    v["type"].as_str()
                )
            })
            .await;
        }
        let found;
        let id = if id == "auto" {
            found = api
                .search("thriller")
                .await
                .ok()
                .and_then(|r| r.albums?.items.first().map(|a| a.id.clone()))
                .unwrap_or_default();
            println!("album found via search: {}", !found.is_empty());
            found.as_str()
        } else {
            id
        };
        for (i, (op, hash)) in super::pathfinder::ALBUM_PLAYCOUNT_SOURCES.iter().enumerate() {
            let label = format!("{op} {}", hash.get(..8).unwrap_or("-"));
            step(&label, api.album_playcounts_from(id, i), |m| {
                format!(
                    "{} tracks with play counts, max {}",
                    m.len(),
                    m.values().max().copied().unwrap_or(0)
                )
            })
            .await;
        }
        return Ok(());
    }
    step("profile", api.me(), |u| {
        format!("display name present: {}", u.display_name.is_some())
    })
    .await;
    let playlists = step("rootlist", api.my_playlists(), |p| {
        format!(
            "{} playlists, {} with image",
            p.len(),
            p.iter().filter(|x| !x.images.is_empty()).count()
        )
    })
    .await;
    step("collection (liked)", api.saved_tracks_total(), |n| {
        format!("{n} tracks")
    })
    .await;
    step("liked songs (metadata)", api.saved_tracks(|_| {}), |t| {
        format!(
            "{} decoded, {} with name+artist+cover, {} with added date",
            t.len(),
            t.iter()
                .filter_map(|s| s.track.as_ref())
                .filter(|x| !x.name.is_empty()
                    && !x.artists.is_empty()
                    && x.album.as_ref().is_some_and(|a| !a.images.is_empty()))
                .count(),
            t.iter().filter(|s| s.added_at > 1_000_000_000).count()
        )
    })
    .await;
    step("saved albums", api.saved_albums(), |a| format!("{} albums", a.len())).await;
    step("followed artists", api.followed_artists(), |a| {
        format!("{} artists", a.len())
    })
    .await;
    if let Some(p) = playlists.as_ref().and_then(|p| p.first()) {
        let id = p.id.clone();
        step("playlist (header)", api.playlist(&id), |p| {
            format!("{} tracks reported", p.total())
        })
        .await;
        step("playlist (contents)", api.playlist_tracks(&id, |_| {}), |t| {
            format!(
                "{} tracks, {} with album, {} with added date",
                t.len(),
                t.iter()
                    .filter(|x| x.track().is_some_and(|t| t.album.is_some()))
                    .count(),
                t.iter().filter(|x| x.added_at > 1_000_000_000).count()
            )
        })
        .await;
    }
    step("recently played", api.recently_played(), |h| {
        format!("{} contexts", h.len())
    })
    .await;
    let top = step("top artists (pathfinder)", api.top_artists(), |a| {
        format!("{} artists", a.len())
    })
    .await;
    step("top tracks (pathfinder)", api.top_tracks(), |t| {
        format!("{} tracks", t.len())
    })
    .await;
    let q = query.unwrap_or_else(|| "daft punk".into());
    let search = step("search (pathfinder)", api.search(&q), |r| {
        format!(
            "{} tracks, {} artists, {} albums, {} playlists",
            r.tracks.as_ref().map_or(0, |p| p.items.len()),
            r.artists.as_ref().map_or(0, |p| p.items.len()),
            r.albums.as_ref().map_or(0, |p| p.items.len()),
            r.playlists.as_ref().map_or(0, |p| p.items.len()),
        )
    })
    .await;
    if let Some(p) = search
        .as_ref()
        .and_then(|r| r.playlists.as_ref()?.items.iter().flatten().next().cloned())
    {
        step("public playlist (header)", api.playlist(&p.id), |p| {
            format!("{} tracks reported, image: {}", p.total(), !p.images.is_empty())
        })
        .await;
        step("public playlist (contents)", api.playlist_tracks(&p.id, |_| {}), |t| {
            format!(
                "{} tracks, {} with name+album, {} with added date",
                t.len(),
                t.iter()
                    .filter(|x| x.track().is_some_and(|t| !t.name.is_empty() && t.album.is_some()))
                    .count(),
                t.iter().filter(|x| x.added_at > 1_000_000_000).count()
            )
        })
        .await;
    }
    let artist_id = top.as_ref().and_then(|a| a.first().map(|x| x.id.clone())).or_else(|| {
        search
            .as_ref()
            .and_then(|r| r.artists.as_ref()?.items.first().map(|a| a.id.clone()))
    });
    if let Some(id) = artist_id {
        step("artist (pathfinder)", api.artist(&id), |a| {
            format!("images: {}", a.images.len())
        })
        .await;
        step("discography albums", api.artist_albums(&id, "album"), |a| {
            format!("{} albums", a.len())
        })
        .await;
        step("discography singles", api.artist_albums(&id, "single"), |a| {
            format!("{} singles", a.len())
        })
        .await;
        let album_id = search
            .as_ref()
            .and_then(|r| r.albums.as_ref()?.items.first().map(|a| a.id.clone()));
        if let Some(aid) = album_id {
            step("album (metadata/4)", api.album(&aid), |(a, t)| {
                format!("{} tracks, {} images", t.len(), a.images.len())
            })
            .await;
        }
    }
    if let Some(t) = search.as_ref().and_then(|r| r.tracks.as_ref()?.items.first().cloned()) {
        let before = step("is_saved (local index)", api.is_saved(&t.uri), |b| format!("{b}")).await;
        // Write round trip: like then unlike, the collection ends up unchanged.
        if write && before == Some(false) {
            if step("collection/v2/write (like)", api.set_saved(&t.uri, true), |_| {
                String::new()
            })
            .await
            .is_some()
            {
                step("re-read after like", api.is_saved(&t.uri), |b| format!("liked: {b}")).await;
                api.forget_collection().await;
                step("server re-read", api.is_saved(&t.uri), |b| format!("liked: {b}")).await;
                step("collection/v2/write (remove)", api.set_saved(&t.uri, false), |_| {
                    String::new()
                })
                .await;
                api.forget_collection().await;
                step("server re-read", api.is_saved(&t.uri), |b| format!("liked: {b}")).await;
            }
        }
    }
    if write {
        write_roundtrips(&api, search.as_ref()).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    step(
        "connect-state (dealer)",
        async { Ok(api.connect_state().cluster()) },
        |c| match c {
            Some(c) => format!(
                "{} devices, active: {}",
                c.devices.len(),
                !c.active_device_id.is_empty()
            ),
            None => "no cluster received".into(),
        },
    )
    .await;
    step("queue", api.queue(), |q| {
        format!(
            "now playing: {}, up next: {}",
            q.currently_playing.is_some(),
            q.queue.len()
        )
    })
    .await;
    Ok(())
}

/// Write round trips: every change is undone and checked on the server
/// side, so the library ends up unchanged.
async fn write_roundtrips(api: &Api, search: Option<&crate::api::SearchResults>) {
    let Some(search) = search else { return };
    let tracks: Vec<String> = search
        .tracks
        .as_ref()
        .map(|p| p.items.iter().take(3).map(|t| t.uri.clone()).collect())
        .unwrap_or_default();

    // Temporary playlist: creation, attributes, contents, hiding, deletion.
    if tracks.len() >= 2 {
        if let Some(p) = step(
            "playlist/v2 (create)",
            api.create_playlist("Spotfox selftest", ""),
            |p| format!("{} created", p.uri),
        )
        .await
        {
            let id = p.id.clone();
            step("rootlist (contains)", api.is_playlist_in_library(&id), |b| {
                format!("present: {b}")
            })
            .await;
            step(
                "playlist (rename+description)",
                api.edit_playlist(&id, Some("Spotfox selftest ✓"), Some("test")),
                |_| String::new(),
            )
            .await;
            step("re-read header", api.playlist(&id), |p| {
                format!("name: {:?}, description: {:?}", p.name, p.description)
            })
            .await;
            step(
                "playlist (clear description)",
                api.edit_playlist(&id, None, Some("")),
                |_| String::new(),
            )
            .await;
            step("re-read header", api.playlist(&id), |p| {
                format!("description: {:?}", p.description)
            })
            .await;
            let uris: Vec<&str> = tracks.iter().map(String::as_str).collect();
            step("playlist (add)", api.add_to_playlist(&id, &uris), |_| {
                format!("{} tracks", uris.len())
            })
            .await;
            step("re-read contents", api.playlist_uris(&id), |u| {
                format!("{} tracks, order preserved: {}", u.len(), u == &tracks)
            })
            .await;
            if tracks.len() >= 3 {
                step("playlist (move 0 → end)", api.move_in_playlist(&id, 0, 1, 3), |_| {
                    String::new()
                })
                .await;
                step("re-read contents", api.playlist_uris(&id), |u| {
                    format!("first track now last: {}", u.last() == tracks.first())
                })
                .await;
            }
            step("playlist (remove)", api.remove_from_playlist(&id, &[uris[1]]), |n| {
                format!("{n} removed")
            })
            .await;
            step("re-read contents", api.playlist_uris(&id), |u| {
                format!(
                    "{} tracks, removed one gone: {}",
                    u.len(),
                    !u.iter().any(|x| x == uris[1])
                )
            })
            .await;
            let ctx = p.uri.clone();
            if step(
                "playcontextbans (hide)",
                api.set_hidden_in_context(uris[0], &ctx, true),
                |_| String::new(),
            )
            .await
            .is_some()
            {
                step("re-read hidden", api.hidden_in_context(&ctx), |h| {
                    format!("hidden: {}", h.iter().any(|x| x == uris[0]))
                })
                .await;
                step(
                    "playcontextbans (unhide)",
                    api.set_hidden_in_context(uris[0], &ctx, false),
                    |_| String::new(),
                )
                .await;
                step("re-read hidden", api.hidden_in_context(&ctx), |h| {
                    format!("hidden: {}", h.iter().any(|x| x == uris[0]))
                })
                .await;
            }
            step("rootlist (delete)", api.delete_playlist(&id), |_| String::new()).await;
            step("rootlist (contains)", api.is_playlist_in_library(&id), |b| {
                format!("present: {b}")
            })
            .await;
        }
    }

    // Follow a public playlist.
    if let Some(p) = search.playlists.as_ref().and_then(|r| r.items.iter().flatten().next()) {
        if step("rootlist (public playlist)", api.is_playlist_in_library(&p.id), |b| {
            format!("already followed: {b}")
        })
        .await
            == Some(false)
        {
            step("rootlist (follow)", api.follow_playlist(&p.id), |_| String::new()).await;
            step("rootlist (contains)", api.is_playlist_in_library(&p.id), |b| {
                format!("followed: {b}")
            })
            .await;
            step("rootlist (unfollow)", api.unfollow_playlist(&p.id), |_| String::new()).await;
            step("rootlist (contains)", api.is_playlist_in_library(&p.id), |b| {
                format!("followed: {b}")
            })
            .await;
        }
    }

    // Save an album.
    if let Some(a) = search.albums.as_ref().and_then(|r| r.items.first()) {
        if step("collection (album)", api.is_album_saved(&a.uri), |b| {
            format!("already saved: {b}")
        })
        .await
            == Some(false)
        {
            step(
                "collection/v2/write (album)",
                api.set_albums_saved(&[&a.uri], true),
                |_| String::new(),
            )
            .await;
            api.forget_collection().await;
            step("server re-read", api.is_album_saved(&a.uri), |b| format!("saved: {b}")).await;
            step(
                "collection/v2/write (remove)",
                api.set_albums_saved(&[&a.uri], false),
                |_| String::new(),
            )
            .await;
            api.forget_collection().await;
            step("server re-read", api.is_album_saved(&a.uri), |b| format!("saved: {b}")).await;
        }
    }

    // Follow an artist, then "don't play this artist".
    if let Some(a) = search.artists.as_ref().and_then(|r| r.items.first()) {
        if step("collection (artist)", api.is_following_artist(&a.uri), |b| {
            format!("already followed: {b}")
        })
        .await
            == Some(false)
        {
            step(
                "collection/v2/write (follow)",
                api.set_following_artists(&[&a.uri], true),
                |_| String::new(),
            )
            .await;
            step("server re-read", api.is_following_artist(&a.uri), |b| {
                format!("followed: {b}")
            })
            .await;
            step(
                "collection/v2/write (unfollow)",
                api.set_following_artists(&[&a.uri], false),
                |_| String::new(),
            )
            .await;
            step("server re-read", api.is_following_artist(&a.uri), |b| {
                format!("followed: {b}")
            })
            .await;
        }
        let banned = step("artistban", api.banned_artists(), |b| format!("{} artists", b.len())).await;
        if banned.is_some_and(|b| !b.contains(&a.uri)) {
            step("artistban (add)", api.set_artist_banned(&a.uri, true), |_| {
                String::new()
            })
            .await;
            step("server re-read", api.banned_artists(), |b| {
                format!("banned: {}", b.contains(&a.uri))
            })
            .await;
            step("artistban (remove)", api.set_artist_banned(&a.uri, false), |_| {
                String::new()
            })
            .await;
            step("server re-read", api.banned_artists(), |b| {
                format!("banned: {}", b.contains(&a.uri))
            })
            .await;
        }
    }

    // Follow a user (the "spotify" account).
    let followed = step("socialgraph v4 (followed)", api.followed_users(), |u| {
        format!("{} users", u.len())
    })
    .await;
    if followed.is_some_and(|u| !u.iter().any(|x| x == "spotify")) {
        if step(
            "socialgraph v2 (follow)",
            api.set_following_users(&["spotify"], true),
            |_| String::new(),
        )
        .await
        .is_some()
        {
            step("server re-read", api.followed_users(), |u| {
                format!("followed: {}", u.iter().any(|x| x == "spotify"))
            })
            .await;
            step(
                "socialgraph v2 (unfollow)",
                api.set_following_users(&["spotify"], false),
                |_| String::new(),
            )
            .await;
            step("server re-read", api.followed_users(), |u| {
                format!("followed: {}", u.iter().any(|x| x == "spotify"))
            })
            .await;
        }
    }
}
