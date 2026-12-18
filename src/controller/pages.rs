//! Navigation and the pages: home, library, collections, artists, queue.

use super::*;

/// Lowercases and strips common accents so a search for "beyonce" matches "Beyonce" with an accent.
pub(super) fn fold_text(s: &str) -> String {
    s.chars()
        .flat_map(|c| c.to_lowercase())
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' => 'u',
            'ý' | 'ÿ' => 'y',
            'š' | 'ś' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'ł' => 'l',
            other => other,
        })
        .collect()
}

/// Keeps the rows whose title, artists or album contain every search word.
/// Row numbers are left as in the full list.
pub(super) fn filter_rows(rows: Vec<Row>, query: &str) -> Vec<Row> {
    let terms: Vec<String> = fold_text(query).split_whitespace().map(str::to_string).collect();
    if terms.is_empty() {
        return rows;
    }
    rows.into_iter()
        .filter(|r| {
            let hay = fold_text(&format!("{} {} {}", r.title, r.artists, r.album));
            terms.iter().all(|t| hay.contains(t.as_str()))
        })
        .collect()
}

/// Rebuilds the collection's displayed list from its tracks, in `order`
/// (`None`: server order) and filtered by the current search.
/// Playback follows this list.
pub(super) fn apply_collection_view(shared: &Arc<Shared>, epoch: u64, order: Option<&SortOrder>, natural: &SortOrder) {
    let shown: Vec<Row> = {
        let mut lists = shared.lists.lock();
        if lists.coll_rows.is_empty() {
            return;
        }
        let sorted = match order {
            Some(order) => order.apply(&lists.coll_rows, natural),
            None => {
                let mut rows = lists.coll_rows.clone();
                for (i, r) in rows.iter_mut().enumerate() {
                    r.number = i as i32 + 1;
                }
                rows
            }
        };
        let shown = filter_rows(sorted, &lists.coll_filter);
        lists.coll = shown.iter().map(|r| r.uri.clone()).collect();
        lists.coll_sorted = order.is_some_and(|o| o != natural) || !lists.coll_filter.trim().is_empty();
        shown
    };
    let sort = order.map(|o| (o.key.clone(), o.reversed));
    let images = shared.images.clone();
    // Refetch covers evicted from the image cache so rows don't stay blank.
    let mut seen = HashSet::new();
    let missing: Vec<String> = shown
        .iter()
        .filter(|r| !r.cover_url.is_empty() && seen.insert(r.cover_url.clone()))
        .filter(|r| images.cached(&r.cover_url, 96).is_none())
        .map(|r| r.cover_url.clone())
        .collect();
    shared.ui_if(epoch, move |app| {
        let s = app.global::<AppState>();
        let rows: Vec<TrackRow> = shown
            .iter()
            .map(|raw| {
                let mut row = raw.to_slint();
                if let Some(loaded) = images.cached(&raw.cover_url, 96) {
                    row.cover = Image::from_rgba8(loaded.pixels);
                }
                row
            })
            .collect();
        s.set_coll_tracks(ModelRc::new(VecModel::from(rows)));
        if let Some((key, reversed)) = sort {
            s.set_coll_sort(key.into());
            s.set_coll_sort_reversed(reversed);
        }
    });
    if !missing.is_empty() {
        shared.load_covers(Target::Coll, missing, 96, Some(epoch));
    }
}

/// Error state for a page that failed to load: "offline" for connection
/// errors and timeouts, "failed" otherwise.
pub(super) fn page_error_kind(e: &anyhow::Error) -> &'static str {
    let offline = e.chain().any(|cause| {
        cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|r| r.is_connect() || r.is_timeout())
            || cause.downcast_ref::<std::io::Error>().is_some_and(|io| {
                matches!(
                    io.kind(),
                    std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::NotConnected
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::HostUnreachable
                        | std::io::ErrorKind::NetworkUnreachable
                        | std::io::ErrorKind::NetworkDown
                )
            })
    });
    if offline { "offline" } else { "failed" }
}

pub(super) fn saved_liked_rows(saved: &[api::SavedTrack]) -> Vec<Row> {
    saved
        .iter()
        .filter_map(|s| s.track.as_ref().map(|t| (t, s.added_at)))
        .enumerate()
        .map(|(i, (t, at))| Row::from_track(t, i + 1).with_added(at))
        .collect()
}

pub(super) fn liked_meta(rows: &[Row]) -> String {
    let count = rows.len();
    let total_ms: u64 = rows.iter().map(|r| r.duration_ms).sum();
    let songs = if count == 1 {
        "1 song".to_string()
    } else {
        format!("{} songs", group_thousands(count as u64))
    };
    if total_ms > 0 {
        format!("{songs}, {}", format_total(total_ms))
    } else {
        songs
    }
}

pub(super) async fn fetch_collection(
    shared: &Arc<Shared>,
    api: &Api,
    kind: &CollectionKind,
    user_id: &str,
    progress: Option<u64>,
) -> anyhow::Result<CollectionSnapshot> {
    match kind {
        CollectionKind::Liked => {
            let mut number = 0usize;
            let mut first = true;
            let sh = shared.clone();
            let saved = api
                .saved_tracks(move |page: &[api::SavedTrack]| {
                    let Some(epoch) = progress else { return };
                    let rows: Vec<Row> = page
                        .iter()
                        .filter_map(|s| s.track.as_ref().map(|t| (t, s.added_at)))
                        .map(|(t, at)| {
                            number += 1;
                            Row::from_track(t, number).with_added(at)
                        })
                        .collect();
                    let urls = rows.iter().map(|r| r.cover_url.clone()).collect();
                    let reset = std::mem::replace(&mut first, false);
                    sh.ui_if(epoch, move |app| {
                        if reset {
                            set_rows(app, Target::Coll, &rows);
                        } else {
                            append_rows(app, Target::Coll, &rows);
                        }
                    });
                    sh.load_covers(Target::Coll, urls, 96, Some(epoch));
                })
                .await?;
            shared.sync_likes(api).await;
            let rows = saved_liked_rows(&saved);
            let meta = liked_meta(&rows);
            Ok(CollectionSnapshot::liked(user_id, rows, meta))
        }
        CollectionKind::Playlist(id) => {
            let mut cover_url = String::new();
            let header = match api.playlist(id).await {
                Ok(p) => {
                    let owner = p.owner.display_name.clone().unwrap_or_else(|| p.owner.id.clone());
                    let title = p.name.clone();
                    let subtitle = strip_html(p.description.as_deref().unwrap_or_default());
                    let description = subtitle.clone();
                    let owned = !user_id.is_empty() && p.owner.id == user_id;
                    // Ask the server: the library cache may not be loaded yet.
                    let saved = match api.is_playlist_in_library(id).await {
                        Ok(saved) => saved,
                        Err(_) => shared.library.lock().playlists.iter().any(|c| c.id == *id),
                    };
                    let total = p.total();
                    let meta = if total > 0 {
                        format!("{owner} · {total} songs")
                    } else {
                        owner
                    };
                    let uri = p.uri.clone();
                    cover_url = pick_image(&p.images, 300);
                    if let Some(epoch) = progress {
                        let (t, st, mt, u, d) = (
                            title.clone(),
                            subtitle.clone(),
                            meta.clone(),
                            uri.clone(),
                            description.clone(),
                        );
                        shared.ui_if(epoch, move |app| {
                            let s = app.global::<AppState>();
                            s.set_coll_title(t.into());
                            s.set_coll_subtitle(st.into());
                            s.set_coll_meta(mt.into());
                            s.set_coll_uri(u.into());
                            s.set_coll_owned(owned);
                            s.set_coll_can_save(!owned);
                            s.set_coll_saved(saved);
                            s.set_coll_description(d.into());
                        });
                    }
                    (title, subtitle, description, meta, uri, owned, saved)
                }
                Err(e) => {
                    log::error!("playlist {id}: {e:#}");
                    let (title, owned, saved) = {
                        let lib = shared.library.lock();
                        let title = lib
                            .playlists
                            .iter()
                            .find(|c| c.id == *id)
                            .map(|c| c.title.clone())
                            .unwrap_or_default();
                        let owned = lib.owned.iter().any(|(pid, _)| pid == id);
                        let saved = lib.playlists.iter().any(|c| c.id == *id);
                        (title, owned, saved)
                    };
                    (
                        title,
                        String::new(),
                        String::new(),
                        String::new(),
                        format!("spotify:playlist:{id}"),
                        owned,
                        saved,
                    )
                }
            };
            let mut number = 0usize;
            let mut first = true;
            let sh = shared.clone();
            let tracks = api
                .playlist_tracks(id, move |page: &[api::PlaylistItem]| {
                    let Some(epoch) = progress else { return };
                    let rows: Vec<Row> = page
                        .iter()
                        .filter_map(|it| it.track().map(|t| (t, it.added_at)))
                        .filter(|(t, _)| !t.uri.is_empty())
                        .map(|(t, at)| {
                            number += 1;
                            Row::from_track(t, number).with_added(at)
                        })
                        .collect();
                    let urls = rows.iter().map(|r| r.cover_url.clone()).collect();
                    let reset = std::mem::replace(&mut first, false);
                    let dated = rows.iter().any(|r| r.added_at > 0);
                    sh.ui_if(epoch, move |app| {
                        if reset {
                            // Decide the "Date Added" column on the first page so it doesn't pop in later.
                            app.global::<AppState>().set_coll_show_added(dated);
                            set_rows(app, Target::Coll, &rows);
                        } else {
                            append_rows(app, Target::Coll, &rows);
                        }
                    });
                    sh.load_covers(Target::Coll, urls, 96, Some(epoch));
                })
                .await?;
            let rows: Vec<Row> = tracks
                .iter()
                .filter_map(|it| it.track().map(|t| (t, it.added_at)))
                .filter(|(t, _)| !t.uri.is_empty())
                .enumerate()
                .map(|(i, (t, at))| Row::from_track(t, i + 1).with_added(at))
                .collect();
            // Editorial playlists carry no dates: hide the empty column.
            let show_added = rows.iter().any(|r| r.added_at > 0);
            let (title, subtitle, description, meta, uri, owned, saved) = header;
            Ok(CollectionSnapshot {
                kind: "Playlist".into(),
                title,
                subtitle,
                meta,
                uri,
                cover_url,
                color: default_coll_color(),
                liked_tile: false,
                show_album: true,
                show_cover: true,
                rows,
                owned,
                can_save: !owned,
                saved,
                description,
                show_added,
                show_plays: false,
                sortable: true,
            })
        }
        CollectionKind::Album(id) => {
            let album_uri = format!("spotify:album:{id}");
            let (loaded, plays, saved) =
                tokio::join!(api.album(id), api.album_playcounts(id), api.is_album_saved(&album_uri));
            let (album, mut tracks) = loaded?;
            for track in &mut tracks {
                if let Some(count) = plays.get(&track.uri) {
                    track.playcount = *count;
                }
            }
            let show_plays = tracks.iter().any(|t| t.playcount > 0);
            let kind = match album.album_type.as_str() {
                "single" => "Single",
                "compilation" => "Compilation",
                _ => "Album",
            };
            let year: String = album.release_date.chars().take(4).collect();
            let artists = album
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let total_ms: u64 = tracks.iter().map(|t| t.duration_ms).sum();
            let meta = format!("{artists} · {year} · {} songs, {} min", tracks.len(), total_ms / 60_000);
            let rows: Vec<Row> = tracks
                .iter()
                .enumerate()
                .map(|(i, track)| {
                    let mut row = Row::from_track(track, i + 1);
                    row.album = album.name.clone();
                    row.album_id = album.id.clone();
                    row
                })
                .collect();
            let saved = match saved {
                Ok(saved) => saved,
                Err(e) => {
                    log::warn!("album saved state: {e:#}");
                    false
                }
            };
            Ok(CollectionSnapshot {
                kind: kind.into(),
                title: album.name.clone(),
                subtitle: String::new(),
                meta,
                uri: album.uri.clone(),
                cover_url: pick_image(&album.images, 300),
                color: default_coll_color(),
                liked_tile: false,
                show_album: false,
                show_cover: false,
                rows,
                owned: false,
                can_save: true,
                saved,
                description: String::new(),
                show_added: false,
                show_plays,
                sortable: false,
            })
        }
    }
}

/// Shows a collection snapshot without a skeleton: header, rows and cached
/// covers are set in one go; missing images load afterwards without clearing the list.
pub(super) fn present_collection(
    shared: &Arc<Shared>,
    epoch: u64,
    order: Option<&SortOrder>,
    snapshot: &CollectionSnapshot,
) {
    if shared.current_gen() != epoch {
        return;
    }
    let natural = SortOrder::natural(snapshot.liked_tile);
    let liked_order = order.filter(|_| snapshot.sortable);
    let ordered_rows: Vec<Row> = match liked_order {
        Some(order) => order.apply(&snapshot.rows, &natural),
        None => {
            let mut rows = snapshot.rows.clone();
            for (i, row) in rows.iter_mut().enumerate() {
                row.number = i as i32 + 1;
            }
            rows
        }
    };
    let display_rows: Vec<Row>;
    {
        let mut lists = shared.lists.lock();
        if shared.current_gen() != epoch {
            return;
        }
        // A search typed during loading applies once the data arrives.
        let filtering = !lists.coll_filter.trim().is_empty();
        display_rows = filter_rows(ordered_rows.clone(), &lists.coll_filter);
        lists.coll_context = snapshot.uri.clone();
        lists.coll_rows = snapshot.rows.clone();
        lists.coll = display_rows.iter().map(|r| r.uri.clone()).collect();
        lists.coll_sorted = liked_order.is_some_and(|order| *order != natural) || filtering;
    }
    let images = shared.images.clone();
    let need_header = !snapshot.cover_url.is_empty() && images.cached(&snapshot.cover_url, 440).is_none();
    let mut seen = HashSet::new();
    let mut missing = Vec::new();
    for raw in &ordered_rows {
        if raw.cover_url.is_empty() || !seen.insert(raw.cover_url.clone()) {
            continue;
        }
        if images.cached(&raw.cover_url, 96).is_none() {
            missing.push(raw.cover_url.clone());
        }
    }
    let kind = snapshot.kind.clone();
    let title = snapshot.title.clone();
    let subtitle = snapshot.subtitle.clone();
    let meta = snapshot.meta.clone();
    let uri = snapshot.uri.clone();
    let cover_url = snapshot.cover_url.clone();
    let fallback_color = snapshot.color;
    let liked_tile = snapshot.liked_tile;
    let show_album = snapshot.show_album;
    let show_cover = snapshot.show_cover;
    let owned = snapshot.owned;
    let can_save = snapshot.can_save;
    let saved = snapshot.saved;
    let description = snapshot.description.clone();
    let show_added = snapshot.show_added;
    let show_plays = snapshot.show_plays;
    let sortable = snapshot.sortable;
    let sort_key = liked_order
        .map(|order| order.key.clone())
        .unwrap_or(natural.key.clone());
    let sort_reversed = liked_order.is_some_and(|order| order.reversed);
    let images_ui = shared.images.clone();
    shared.ui_if(epoch, move |app| {
        let s = app.global::<AppState>();
        s.set_coll_kind(kind.into());
        s.set_coll_title(title.into());
        s.set_coll_subtitle(subtitle.into());
        s.set_coll_meta(meta.into());
        s.set_coll_uri(uri.into());
        if let Some(loaded) = if cover_url.is_empty() {
            None
        } else {
            images_ui.cached(&cover_url, 440)
        } {
            s.set_coll_cover(Image::from_rgba8(loaded.pixels));
            s.set_coll_color(images::header_color(loaded.color));
        } else {
            s.set_coll_cover(Image::default());
            s.set_coll_color(fallback_color);
        }
        s.set_coll_liked_tile(liked_tile);
        s.set_coll_show_album(show_album);
        s.set_coll_show_cover(show_cover);
        s.set_coll_owned(owned);
        s.set_coll_can_save(can_save);
        s.set_coll_saved(saved);
        s.set_coll_description(description.into());
        s.set_coll_sortable(sortable);
        s.set_coll_show_added(show_added);
        s.set_coll_show_plays(show_plays);
        s.set_coll_sort(sort_key.into());
        s.set_coll_sort_reversed(sort_reversed);
        s.set_coll_loading(false);
        let ui_rows: Vec<TrackRow> = display_rows
            .iter()
            .map(|raw| {
                let mut row = raw.to_slint();
                if let Some(loaded) = images_ui.cached(&raw.cover_url, 96) {
                    row.cover = Image::from_rgba8(loaded.pixels);
                }
                row
            })
            .collect();
        s.set_coll_tracks(ModelRc::new(VecModel::from(ui_rows)));
    });
    if need_header {
        load_header_cover(shared, snapshot.cover_url.clone(), epoch);
    }
    if !missing.is_empty() {
        shared.load_covers(Target::Coll, missing, 96, Some(epoch));
    }
}

pub(super) fn ordered_collection_rows(lists: &Lists) -> Vec<Row> {
    let by_uri: HashMap<&str, &Row> = lists.coll_rows.iter().map(|r| (r.uri.as_str(), r)).collect();
    let mut rows: Vec<Row> = lists
        .coll
        .iter()
        .filter_map(|u| by_uri.get(u.as_str()).map(|r| (*r).clone()))
        .collect();
    for (i, r) in rows.iter_mut().enumerate() {
        r.number = i as i32 + 1;
    }
    rows
}

pub(super) fn rows_from_tracks(tracks: Vec<Track>) -> Vec<Row> {
    tracks
        .iter()
        .filter(|t| !t.uri.is_empty())
        .enumerate()
        .map(|(i, t)| Row::from_track(t, i + 1))
        .collect()
}

pub(super) async fn load_context_rows(api: &Api, uri: &str) -> anyhow::Result<Vec<Row>> {
    let mut parts = uri.split(':');
    let scheme = parts.next().unwrap_or_default();
    let kind = parts.next().unwrap_or_default();
    if scheme != "spotify" {
        anyhow::bail!("unsupported context: {uri}");
    }
    match kind {
        "playlist" => {
            let id = parts.next().ok_or_else(|| anyhow::anyhow!("invalid playlist URI"))?;
            let items = api.playlist_tracks(id, |_| {}).await?;
            Ok(rows_from_tracks(
                items.into_iter().filter_map(|i| i.item.or(i.track)).collect(),
            ))
        }
        "album" => {
            let id = parts.next().ok_or_else(|| anyhow::anyhow!("invalid album URI"))?;
            let (album, tracks) = api.album(id).await?;
            let mut rows = rows_from_tracks(tracks);
            for row in rows.iter_mut() {
                row.album = album.name.clone();
                row.album_id = album.id.clone();
            }
            Ok(rows)
        }
        "artist" => {
            let id = parts.next().ok_or_else(|| anyhow::anyhow!("invalid artist URI"))?;
            let tracks = api.artist_top_tracks(id).await?;
            Ok(rows_from_tracks(tracks))
        }
        "user" if uri.ends_with(":collection") => {
            let saved = api.saved_tracks(|_| {}).await?;
            Ok(saved
                .into_iter()
                .filter_map(|s| s.track.map(|t| Row::from_track(&t, 0).with_added(s.added_at)))
                .collect())
        }
        _ => anyhow::bail!("unsupported context: {uri}"),
    }
}

/// Fetches everything an artist page shows.
pub(super) async fn fetch_artist(api: &Api, id: &str) -> anyhow::Result<ArtistSnapshot> {
    let artist_uri = format!("spotify:artist:{id}");
    let (artist, albums, singles, following) = tokio::join!(
        api.artist_with_top_tracks(id),
        api.artist_albums(id, "album"),
        api.artist_albums(id, "single"),
        api.is_following_artist(&artist_uri),
    );
    let (a, top) = artist?;
    let following = following.unwrap_or_else(|e| {
        log::warn!("artist following state: {e:#}");
        false
    });
    let mut meta = Vec::new();
    if a.monthly_listeners > 0 {
        meta.push(format!("{} monthly listeners", group_thousands(a.monthly_listeners)));
    }
    if let Some(f) = a.followers.as_ref().filter(|f| f.total > 0) {
        meta.push(format!("{} followers", group_thousands(f.total)));
    }
    if !a.genres.is_empty() {
        meta.push(a.genres.iter().take(3).cloned().collect::<Vec<_>>().join(", "));
    }
    Ok(ArtistSnapshot {
        name: a.name.clone(),
        uri: a.uri.clone(),
        meta: meta.join(" · "),
        bio: a.biography.clone(),
        image_url: pick_image(&a.images, 640),
        following,
        // Popular tracks: at most ten, numbered by rank.
        tracks: top
            .iter()
            .take(10)
            .enumerate()
            .map(|(i, t)| Row::from_track(t, i + 1))
            .collect(),
        // "Fans also like" is a single shelf: a dozen is enough.
        related: a.related.iter().take(12).map(Card::artist).collect(),
        albums: albums
            .unwrap_or_default()
            .iter()
            .map(Card::album_in_discography)
            .collect(),
        singles: singles
            .unwrap_or_default()
            .iter()
            .map(Card::album_in_discography)
            .collect(),
    })
}

/// Fills the artist page with `snapshot`. The caller must hold the artist
/// cache lock so the page and `on_screen` change together (see `ArtistCache`).
pub(super) fn present_artist(shared: &Arc<Shared>, cache: &mut ArtistCache, id: &str, snapshot: &ArtistSnapshot) {
    // Switching artists: clear the previous artist's banner.
    let replaces = cache.on_screen.as_deref() != Some(id);
    cache.on_screen = Some(id.to_string());
    shared.lists.lock().artist_rows = snapshot.tracks.clone();
    let urls = |cards: &[Card]| cards.iter().map(|c| c.cover_url.clone()).collect::<Vec<_>>();
    let track_urls: Vec<String> = snapshot.tracks.iter().map(|r| r.cover_url.clone()).collect();
    let (related_urls, album_urls, single_urls) =
        (urls(&snapshot.related), urls(&snapshot.albums), urls(&snapshot.singles));
    let page = snapshot.clone();
    shared.ui(move |app| {
        let s = app.global::<AppState>();
        s.set_artist_name(page.name.as_str().into());
        s.set_artist_uri(page.uri.as_str().into());
        s.set_artist_meta(page.meta.as_str().into());
        s.set_artist_bio(page.bio.as_str().into());
        s.set_artist_following(page.following);
        if replaces {
            s.set_artist_image(Image::default());
        }
        set_rows(app, Target::ArtistTracks, &page.tracks);
        set_cards(app, Target::ArtistRelated, &page.related);
        set_cards(app, Target::ArtistAlbums, &page.albums);
        set_cards(app, Target::ArtistSingles, &page.singles);
        s.set_artist_loading(false);
    });
    // Covers are matched to rows by URL, so arrival order doesn't matter.
    shared.load_covers(Target::ArtistTracks, track_urls, 96, None);
    shared.load_covers(Target::ArtistRelated, related_urls, 300, None);
    shared.load_covers(Target::ArtistAlbums, album_urls, 300, None);
    shared.load_covers(Target::ArtistSingles, single_urls, 300, None);
    load_artist_banner(shared, id.to_string(), snapshot.image_url.clone());
}

/// Loads the artist banner; it is applied only if that artist is still on screen.
pub(super) fn load_artist_banner(shared: &Arc<Shared>, id: String, url: String) {
    if url.is_empty() {
        return;
    }
    let shared = shared.clone();
    tokio::spawn(async move {
        let Some(loaded) = shared.images.load(&url, 1000).await else {
            return;
        };
        let color = images::header_color(loaded.color);
        let cache = shared.artist_cache.lock();
        if cache.on_screen.as_deref() == Some(id.as_str()) {
            shared.ui(move |app| {
                let s = app.global::<AppState>();
                s.set_artist_image(Image::from_rgba8(loaded.pixels));
                s.set_artist_color(color);
            });
        }
    });
}

/// Loads the header cover of a collection page (artists use `load_artist_banner`).
pub(super) fn load_header_cover(shared: &Arc<Shared>, url: String, epoch: u64) {
    if url.is_empty() {
        return;
    }
    let shared = shared.clone();
    tokio::spawn(async move {
        if let Some(l) = shared.images.load(&url, 440).await {
            let color = images::header_color(l.color);
            shared.ui_if(epoch, move |app| {
                let s = app.global::<AppState>();
                s.set_coll_cover(Image::from_rgba8(l.pixels));
                s.set_coll_color(color);
            });
        }
    });
}

pub(super) fn show_library(shared: &Arc<Shared>, filter: &str) {
    let cards: Vec<Card> = {
        let lib = shared.library.lock();
        let mut v = Vec::new();
        if matches!(filter, "all" | "playlist") {
            if let Some(l) = &lib.liked {
                v.push(l.clone());
            }
            v.extend(lib.playlists.iter().cloned());
        }
        if matches!(filter, "all" | "album") {
            v.extend(lib.albums.iter().cloned());
        }
        if matches!(filter, "all" | "artist") {
            v.extend(lib.artists.iter().cloned());
        }
        v
    };
    let urls = cards.iter().map(|c| c.cover_url.clone()).collect();
    let f = filter.to_string();
    shared.ui(move |app| {
        app.global::<AppState>().set_library_filter(f.into());
        set_cards(app, Target::Library, &cards);
    });
    shared.load_covers(Target::Library, urls, 300, None);
}

impl Controller {
    // Navigation

    /// Shows a page from the top. With `push`, the current page goes into the
    /// history with scroll 0.
    pub(super) fn navigate(&mut self, route: Route, push: bool) {
        self.go(route, push.then_some(0.0), 0.0);
    }

    /// Shows a page. `leaving`: scroll offset of the current page to store in the
    /// history (None: don't push it). `restore`: scroll offset for the new page.
    pub(super) fn go(&mut self, route: Route, leaving: Option<f32>, restore: f32) {
        // A search is remembered only once the user opens one of its results.
        if self.current == Route::Search
            && route != Route::Search
            && !matches!(
                route,
                Route::Home | Route::Library | Route::Queue | Route::Settings | Route::Liked
            )
        {
            self.remember_search();
        }
        if let Some(scroll) = leaving.filter(|_| route != self.current) {
            self.history.push((self.current.clone(), scroll.max(0.0)));
            if self.history.len() > 64 {
                self.history.remove(0);
            }
        }
        self.current = route.clone();
        // Every page starts with no collection search and no error.
        self.shared.lists.lock().coll_filter.clear();
        let epoch = self.shared.nav_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let page = route.page();
        let active = route.active_id();
        let can_back = !self.history.is_empty();
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_page(page.into());
            s.set_active_id(active.into());
            s.set_can_go_back(can_back);
            s.set_lyrics_open(false);
            s.set_restore_scroll(restore.max(0.0));
            s.set_coll_filter(SharedString::new());
            s.set_page_error(SharedString::new());
            s.set_nav_seq(s.get_nav_seq() + 1);
        });
        let Some(api) = self.api.clone() else { return };
        match route {
            Route::Home => self.load_home(api, epoch),
            Route::Search => {}
            Route::Library => self.load_library(api),
            Route::Liked => self.load_liked(api, epoch),
            Route::Playlist(id) => self.load_playlist(api, id, epoch),
            Route::Album(id) => self.load_album(api, id, epoch),
            Route::Artist(id) => self.load_artist(api, id, epoch),
            Route::Queue => self.load_queue(api, epoch),
            Route::Settings => {}
        }
    }

    pub(super) fn load_sidebar(&self) {
        let Some(api) = self.api.clone() else { return };
        let shared = self.shared.clone();
        let user_id = self.user_id.clone();
        let session = shared.session_gen.load(Ordering::SeqCst);
        tokio::spawn(async move {
            let (playlists, total) = tokio::join!(api.my_playlists(), api.saved_tracks_total());
            // Signed out meanwhile: drop results for the previous account.
            if shared.session_gen.load(Ordering::SeqCst) != session {
                return;
            }
            let total = total.unwrap_or(0);
            match playlists {
                Ok(list) => {
                    let cards: Vec<Card> = list
                        .iter()
                        .map(|p| {
                            let mut c = Card::playlist(p);
                            c.subtitle = format!("Playlist · {}", p.owner.display_name.clone().unwrap_or_default());
                            c.cover_url = pick_image(&p.images, 60);
                            c
                        })
                        .collect();
                    let urls = cards.iter().map(|c| c.cover_url.clone()).collect();
                    let owned: Vec<(String, String)> = list
                        .iter()
                        .filter(|p| p.owner.id == user_id)
                        .map(|p| (p.id.clone(), p.name.clone()))
                        .collect();
                    let mine = owned.clone();
                    {
                        let mut lib = shared.library.lock();
                        lib.playlists = list.iter().map(Card::playlist).collect();
                        lib.liked = Some(Card::liked(&user_id, total));
                        lib.owned = owned;
                    }
                    shared.ui(move |app| {
                        set_cards(app, Target::Sidebar, &cards);
                        let s = app.global::<AppState>();
                        s.set_liked_count(total as i32);
                        let entries: Vec<NavEntry> = mine
                            .iter()
                            .map(|(id, name)| NavEntry {
                                id: id.as_str().into(),
                                uri: format!("spotify:playlist:{id}").into(),
                                kind: "playlist".into(),
                                title: name.as_str().into(),
                                ..Default::default()
                            })
                            .collect();
                        s.set_my_playlists(ModelRc::new(VecModel::from(entries)));
                    });
                    shared.load_covers(Target::Sidebar, urls, 96, None);
                }
                Err(e) => {
                    log::error!("playlists: {e:#}");
                    shared.toast("Couldn't load your playlists");
                }
            }
        });
    }

    pub(super) fn load_home(&self, api: Arc<Api>, epoch: u64) {
        let shared = self.shared.clone();
        let hour = chrono::Timelike::hour(&chrono::Local::now());
        let greeting = match hour {
            5..=11 => "Good morning",
            12..=17 => "Good afternoon",
            _ => "Good evening",
        };
        shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_greeting(greeting.into());
            if s.get_home_recent().row_count() == 0 {
                s.set_home_loading(true);
            }
        });
        // Up to three shelves of personal mixes, loaded separately so a slow or
        // failed answer never holds up the rest of the page.
        {
            let shared = shared.clone();
            let api = api.clone();
            tokio::spawn(async move {
                let mut sections = match api.made_for_you().await {
                    Ok(s) => s,
                    Err(e) => {
                        log::warn!("made for you: {e:#}");
                        return;
                    }
                };
                // Section URIs ending in these suffixes (artist, genre, mood mixes) go first.
                let rank = |uri: &str| {
                    ["HOsIa", "HOsI9", "HOsIc"]
                        .iter()
                        .position(|suffix| uri.ends_with(suffix))
                        .unwrap_or(9)
                };
                sections.sort_by_key(|s| rank(&s.uri));
                sections.truncate(3);
                let shelves: Vec<(String, Vec<Card>)> = sections
                    .iter()
                    .map(|sec| {
                        let cards = sec
                            .playlists
                            .iter()
                            .map(|p| Card {
                                subtitle: p.description.clone().unwrap_or_else(|| "Made for you".into()),
                                ..Card::playlist(p)
                            })
                            .collect();
                        (sec.title.clone(), cards)
                    })
                    .collect();
                let targets = [Target::HomeMixes1, Target::HomeMixes2, Target::HomeMixes3];
                let urls: Vec<Vec<String>> = shelves
                    .iter()
                    .map(|(_, cards)| cards.iter().map(|c| c.cover_url.clone()).collect())
                    .collect();
                shared.ui_if(epoch, move |app| {
                    let s = app.global::<AppState>();
                    let title = |i: usize| -> SharedString {
                        shelves.get(i).map(|(t, _)| t.as_str()).unwrap_or_default().into()
                    };
                    s.set_home_mixes_1_title(title(0));
                    s.set_home_mixes_2_title(title(1));
                    s.set_home_mixes_3_title(title(2));
                    for (i, target) in targets.iter().enumerate() {
                        let cards = shelves.get(i).map(|(_, c)| c.as_slice()).unwrap_or_default();
                        set_cards(app, *target, cards);
                    }
                });
                for (target, urls) in targets.into_iter().zip(urls) {
                    shared.load_covers(target, urls, 300, None);
                }
            });
        }
        tokio::spawn(async move {
            let (recent, top_artists, top_tracks, playlists) = tokio::join!(
                api.recently_played(),
                api.top_artists(),
                api.top_tracks(),
                api.my_playlists(),
            );
            // Everything failed: show an error state instead of a blank page.
            if let (Err(e), Err(_), Err(_), Err(_)) = (&recent, &top_artists, &top_tracks, &playlists) {
                log::warn!("home: {e:#}");
                let kind = page_error_kind(e);
                shared.ui_if(epoch, move |app| {
                    let s = app.global::<AppState>();
                    s.set_home_loading(false);
                    if s.get_home_recent().row_count() == 0 && s.get_home_shortcuts().row_count() == 0 {
                        s.set_page_error(kind.into());
                    }
                });
                return;
            }
            let playlists = playlists.unwrap_or_default();
            let by_uri: HashMap<&str, &Playlist> = playlists.iter().map(|p| (p.uri.as_str(), p)).collect();

            // Shortcuts: the first playlists. Liked Songs is left out: it already tops the sidebar.
            let shortcuts: Vec<Card> = playlists.iter().take(8).map(Card::playlist).collect();

            // Recently played: the playlist it was played from, else the track's album.
            let mut seen = HashSet::new();
            let mut recent_cards = Vec::new();
            for h in recent.as_deref().unwrap_or_default() {
                let ctx_playlist = h
                    .context
                    .as_ref()
                    .filter(|c| c.kind == "playlist")
                    .and_then(|c| by_uri.get(c.uri.as_str()));
                let card = if let Some(p) = ctx_playlist {
                    Card::playlist(p)
                } else if let Some(album) = h.track.as_ref().and_then(|t| t.album.as_ref()) {
                    Card::album(album)
                } else {
                    continue;
                };
                if seen.insert(card.uri.clone()) {
                    recent_cards.push(card);
                }
                if recent_cards.len() >= 12 {
                    break;
                }
            }

            let artists: Vec<Card> = top_artists.unwrap_or_default().iter().map(Card::artist).collect();
            let tracks: Vec<Track> = top_tracks.unwrap_or_default().into_iter().take(5).collect();
            let rows: Vec<Row> = tracks
                .iter()
                .enumerate()
                .map(|(i, t)| Row::from_track(t, i + 1))
                .collect();
            let playlist_cards: Vec<Card> = playlists.iter().map(Card::playlist).collect();

            {
                let mut lists = shared.lists.lock();
                lists.home = rows.iter().map(|r| r.uri.clone()).collect();
                lists.home_rows = rows.clone();
            }

            let urls = |cards: &[Card]| cards.iter().map(|c| c.cover_url.clone()).collect::<Vec<_>>();
            let (u1, u2, u3, u4) = (
                urls(&shortcuts),
                urls(&recent_cards),
                urls(&artists),
                urls(&playlist_cards),
            );
            let u5: Vec<String> = rows.iter().map(|r| r.cover_url.clone()).collect();

            shared.ui_if(epoch, move |app| {
                set_cards(app, Target::HomeShortcuts, &shortcuts);
                set_cards(app, Target::HomeRecent, &recent_cards);
                set_cards(app, Target::HomeArtists, &artists);
                set_cards(app, Target::HomePlaylists, &playlist_cards);
                set_rows(app, Target::HomeTracks, &rows);
                app.global::<AppState>().set_home_loading(false);
            });
            shared.load_covers(Target::HomeShortcuts, u1, 128, None);
            shared.load_covers(Target::HomeRecent, u2, 300, None);
            shared.load_covers(Target::HomeArtists, u3, 300, None);
            shared.load_covers(Target::HomeTracks, u5, 96, None);
            shared.load_covers(Target::HomePlaylists, u4, 300, None);
        });
    }

    pub(super) fn load_library(&self, api: Arc<Api>) {
        let shared = self.shared.clone();
        let epoch = shared.current_gen();
        let user_id = self.user_id.clone();
        let filter = "all".to_string();
        let loaded = shared.library.lock().loaded;
        if loaded {
            self.apply_library_filter(filter);
            return;
        }
        let me_filter = filter.clone();
        tokio::spawn(async move {
            let (playlists, albums, artists, total) = tokio::join!(
                api.my_playlists(),
                api.saved_albums(),
                api.followed_artists(),
                api.saved_tracks_total(),
            );
            // On partial failure keep what was known and refetch on the next
            // visit rather than caching an incomplete library.
            let complete = playlists.is_ok() && albums.is_ok() && artists.is_ok() && total.is_ok();
            let failure = [
                playlists.as_ref().err(),
                albums.as_ref().err(),
                artists.as_ref().err(),
                total.as_ref().err(),
            ]
            .into_iter()
            .flatten()
            .next()
            .map(page_error_kind);
            {
                let mut lib = shared.library.lock();
                if let Ok(p) = &playlists {
                    lib.playlists = p.iter().map(Card::playlist).collect();
                }
                if let Ok(a) = &albums {
                    lib.albums = a.iter().map(Card::album).collect();
                }
                if let Ok(a) = &artists {
                    lib.artists = a.iter().map(Card::artist).collect();
                }
                if let Ok(total) = total {
                    lib.liked = Some(Card::liked(&user_id, total));
                }
                lib.loaded = complete;
            }
            show_library(&shared, &me_filter);
            if let (Some(kind), false) = (failure, complete) {
                log::warn!("library: partly loaded");
                shared.ui_if(epoch, move |app| {
                    let s = app.global::<AppState>();
                    if s.get_library_items().row_count() == 0 {
                        s.set_page_error(kind.into());
                    }
                });
            }
        });
    }

    pub(super) fn apply_library_filter(&self, filter: String) {
        show_library(&self.shared, &filter);
    }

    pub(super) fn reset_collection(
        &self,
        kind: &str,
        title: &str,
        liked_tile: bool,
        show_album: bool,
        show_cover: bool,
    ) {
        let kind = kind.to_string();
        let title = title.to_string();
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_coll_kind(kind.into());
            s.set_coll_title(title.into());
            s.set_coll_subtitle(SharedString::new());
            s.set_coll_meta(SharedString::new());
            s.set_coll_uri(SharedString::new());
            s.set_coll_cover(Image::default());
            s.set_coll_liked_tile(liked_tile);
            s.set_coll_show_album(show_album);
            s.set_coll_show_cover(show_cover);
            s.set_coll_tracks(ModelRc::default());
            s.set_coll_loading(true);
            s.set_coll_owned(false);
            s.set_coll_can_save(false);
            s.set_coll_saved(false);
            s.set_coll_description(SharedString::new());
            s.set_coll_sortable(false);
            s.set_coll_show_added(false);
            s.set_coll_show_plays(false);
        });
        let mut lists = self.shared.lists.lock();
        lists.coll_rows.clear();
        lists.coll.clear();
        lists.coll_context.clear();
        lists.coll_sorted = false;
    }

    /// The order a collection is shown in: the user's choice, else its natural
    /// order. None for albums, which keep track order.
    pub(super) fn sort_for(&self, kind: &CollectionKind) -> Option<SortOrder> {
        match kind {
            CollectionKind::Album(_) => None,
            _ => Some(
                self.sorts
                    .get(&kind.key())
                    .cloned()
                    .unwrap_or_else(|| SortOrder::natural(kind.is_liked())),
            ),
        }
    }

    pub(super) fn load_collection(&self, kind: CollectionKind, api: Arc<Api>, epoch: u64) {
        let shared = self.shared.clone();
        let user_id = self.user_id.clone();
        let key = kind.key();
        let order = self.sort_for(&kind);
        let cached = shared.collection_cache.lock().lookup(&key);
        if let Some(CacheLookup {
            revision,
            snapshot,
            fresh,
        }) = cached
        {
            present_collection(&shared, epoch, order.as_ref(), &snapshot);
            if !fresh {
                let shared = shared.clone();
                let user_id = user_id.clone();
                let order = order.clone();
                let kind = kind.clone();
                let key = key.clone();
                tokio::spawn(async move {
                    match fetch_collection(&shared, &api, &kind, &user_id, None).await {
                        Ok(snapshot) => {
                            let stored = shared
                                .collection_cache
                                .lock()
                                .store_if(revision, &key, snapshot.clone());
                            if let Some(true) = stored {
                                present_collection(&shared, epoch, order.as_ref(), &snapshot);
                            }
                        }
                        Err(e) => log::warn!("collection refresh {key}: {e:#}"),
                    }
                });
            }
            return;
        }

        let cache_revision = shared.collection_cache.lock().revision;
        match &kind {
            CollectionKind::Liked => {
                self.reset_collection("Playlist", "Liked Songs", true, true, true);
                let context = liked_uri(&user_id);
                let liked = order.clone().unwrap_or_else(|| SortOrder::natural(true));
                let (sort_key, reversed) = (liked.key, liked.reversed);
                self.shared.ui(move |app| {
                    let s = app.global::<AppState>();
                    s.set_coll_uri(context.into());
                    s.set_coll_color(slint::Color::from_rgb_u8(0x4a, 0x3c, 0x9e));
                    s.set_coll_sortable(true);
                    s.set_coll_show_added(true);
                    s.set_coll_sort(sort_key.into());
                    s.set_coll_sort_reversed(reversed);
                });
            }
            CollectionKind::Playlist(id) => {
                let known = shared
                    .library
                    .lock()
                    .playlists
                    .iter()
                    .find(|c| c.id == *id)
                    .map(|c| c.title.clone())
                    .unwrap_or_default();
                self.reset_collection("Playlist", &known, false, true, true);
            }
            CollectionKind::Album(_) => {
                self.reset_collection("Album", "", false, false, false);
            }
        }
        let shared = shared.clone();
        let kind = kind.clone();
        tokio::spawn(async move {
            match fetch_collection(&shared, &api, &kind, &user_id, Some(epoch)).await {
                Ok(snapshot) => {
                    shared
                        .collection_cache
                        .lock()
                        .store_if(cache_revision, &key, snapshot.clone());
                    if shared.current_gen() == epoch {
                        present_collection(&shared, epoch, order.as_ref(), &snapshot);
                    }
                }
                Err(e) => {
                    log::error!("collection {key}: {e:#}");
                    if shared.current_gen() == epoch {
                        let kind = page_error_kind(&e);
                        shared.ui_if(epoch, move |app| {
                            let s = app.global::<AppState>();
                            s.set_coll_loading(false);
                            s.set_page_error(kind.into());
                        });
                    }
                }
            }
        });
    }

    pub(super) fn load_liked(&self, api: Arc<Api>, epoch: u64) {
        self.load_collection(CollectionKind::Liked, api, epoch);
    }

    pub(super) fn load_playlist(&self, api: Arc<Api>, id: String, epoch: u64) {
        self.load_collection(CollectionKind::Playlist(id), api, epoch);
    }

    pub(super) fn load_album(&self, api: Arc<Api>, id: String, epoch: u64) {
        self.load_collection(CollectionKind::Album(id), api, epoch);
    }

    /// Shows an artist page. An artist already on screen is left untouched; a
    /// cached one is drawn at once and refetched in the background if stale;
    /// only a first visit shows the skeleton and waits for the network.
    pub(super) fn load_artist(&self, api: Arc<Api>, id: String, epoch: u64) {
        let shared = self.shared.clone();
        let known = {
            let mut cache = shared.artist_cache.lock();
            cache.wanted = Some(id.clone());
            let known = cache.lookup(&id);
            match &known {
                Some((snapshot, _)) => {
                    if cache.on_screen.as_deref() != Some(id.as_str()) {
                        present_artist(&shared, &mut cache, &id, snapshot);
                    }
                }
                None => {
                    cache.on_screen = None;
                    shared.lists.lock().artist_rows.clear();
                    shared.ui(|app| {
                        let s = app.global::<AppState>();
                        s.set_artist_name(SharedString::new());
                        s.set_artist_meta(SharedString::new());
                        s.set_artist_uri(SharedString::new());
                        s.set_artist_image(Image::default());
                        s.set_artist_tracks(ModelRc::default());
                        s.set_artist_albums(ModelRc::default());
                        s.set_artist_singles(ModelRc::default());
                        s.set_artist_related(ModelRc::default());
                        s.set_artist_bio(SharedString::new());
                        s.set_artist_following(false);
                        s.set_artist_loading(true);
                    });
                }
            }
            known
        };
        let shown = match known {
            Some((_, true)) => return,
            Some((snapshot, false)) => Some(snapshot),
            None => None,
        };
        tokio::spawn(async move {
            match fetch_artist(&api, &id).await {
                Ok(snapshot) => {
                    let mut cache = shared.artist_cache.lock();
                    // Compare with the current cache entry, not `shown`: a follow toggled meanwhile is already in it.
                    let unchanged =
                        shown.is_some() && cache.lookup(&id).is_some_and(|(current, _)| current == snapshot);
                    cache.store(&id, snapshot.clone());
                    if cache.wanted.as_deref() == Some(id.as_str()) && !unchanged {
                        present_artist(&shared, &mut cache, &id, &snapshot);
                    }
                }
                Err(e) => {
                    log::error!("artist {id}: {e:#}");
                    let cache = shared.artist_cache.lock();
                    if shown.is_none() && cache.wanted.as_deref() == Some(id.as_str()) {
                        let kind = page_error_kind(&e);
                        shared.ui_if(epoch, move |app| {
                            let s = app.global::<AppState>();
                            s.set_artist_loading(false);
                            s.set_page_error(kind.into());
                        });
                    }
                }
            }
        });
    }

    pub(super) fn load_queue(&self, _api: Arc<Api>, epoch: u64) {
        self.render_queue(Some(epoch));
    }
}
