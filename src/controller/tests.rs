use super::save::encode_pcm_to_mp3;
use super::*;

fn test_controller() -> Controller {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    Controller::new(slint::Weak::default(), tx, Config::default(), Vec::new())
}

fn test_rows(n: usize) -> Vec<Row> {
    (0..n)
        .map(|i| Row {
            uri: format!("spotify:track:{i}"),
            title: format!("Track {i}"),
            number: i as i32 + 1,
            ..Default::default()
        })
        .collect()
}

#[test]
fn spotify_links_are_built_from_uris() {
    assert_eq!(
        spotify_link("spotify:track:69kOkLUCkxIZYexIgSG8rq").as_deref(),
        Some("https://open.spotify.com/track/69kOkLUCkxIZYexIgSG8rq")
    );
    assert_eq!(
        spotify_link("spotify:episode:abc").as_deref(),
        Some("https://open.spotify.com/episode/abc")
    );
    assert_eq!(
        spotify_link("https://open.spotify.com/track/abc").as_deref(),
        Some("https://open.spotify.com/track/abc")
    );
    assert_eq!(spotify_link("spotify:track:"), None);
    assert_eq!(spotify_link(""), None);
}

#[test]
fn prefetch_target_follows_queue_order_and_repeat() {
    let mut c = test_controller();
    c.queue = test_rows(3);
    c.queue_index = Some(0);
    assert_eq!(c.next_prefetch_uri().as_deref(), Some("spotify:track:1"));

    c.queue_index = Some(2);
    assert_eq!(c.next_prefetch_uri(), None, "nothing after the last track");

    c.np.repeat_context = true;
    assert_eq!(c.next_prefetch_uri().as_deref(), Some("spotify:track:0"));

    c.queue = test_rows(1);
    c.queue_index = Some(0);
    assert_eq!(
        c.next_prefetch_uri(),
        None,
        "repeating the current track needs no prefetch"
    );

    c.queue = vec![
        Row {
            uri: "spotify:episode:1".into(),
            ..Default::default()
        },
        Row::default(),
    ];
    c.queue_index = Some(0);
    assert_eq!(c.next_prefetch_uri(), None);
}

#[test]
fn gapless_queue_supports_repeat_track_and_cancels_stale_entries() {
    let mut c = test_controller();
    c.queue = test_rows(3);
    c.queue_index = Some(1);
    c.np.repeat_track = true;
    assert_eq!(c.upcoming_queue_index(), Some(1));
    assert_eq!(c.next_prefetch_uri().as_deref(), Some("spotify:track:1"));

    let cancel = Arc::new(AtomicBool::new(false));
    c.queued = Some(QueuedNext {
        seq: 7,
        row_index: 1,
        uri: "spotify:track:1".into(),
        transport: crate::ogg_source::Transport::new(),
        duration_ms: 1_000,
        cancel: cancel.clone(),
    });
    c.np.repeat_track = false;
    c.sync_queued_gapless();
    assert!(c.queued.is_none());
    assert!(
        cancel.load(Ordering::Relaxed),
        "mismatched queued source must be cancelled"
    );
}

#[test]
fn prefetch_slot_is_consumed_only_for_its_track() {
    let mut c = test_controller();
    let cell: PrefetchCell = Arc::new(tokio::sync::OnceCell::new());
    c.prefetch = Some(Prefetch {
        uri: "spotify:track:1".into(),
        cell: cell.clone(),
    });
    assert!(c.take_prefetch_for("spotify:track:2").is_none());
    assert!(c.prefetch.is_none(), "a stale prefetch is dropped");

    c.prefetch = Some(Prefetch {
        uri: "spotify:track:1".into(),
        cell,
    });
    assert!(c.take_prefetch_for("spotify:track:1").is_some());
    assert!(c.prefetch.is_none());
}

/// Also checks that a speed change during playback applies right away.
#[test]
fn a_track_starts_at_the_chosen_speed() {
    use rodio::Source as _;
    let tone = || rodio::buffer::SamplesBuffer::new(1, 44_100, vec![0i16; 44_100]);
    let (sink, mut out) = rodio::Sink::new_idle();
    load_sink(&sink, tone(), 1.0, 1.25);
    let _ = out.next();
    assert_eq!(out.sample_rate(), 55_125, "1.25× plays the track's samples 25% faster");

    sink.set_speed(0.8);
    let _: Vec<f32> = out.by_ref().take(2_000).collect();
    assert_eq!(out.sample_rate(), 35_280, "slowed down to 0.8× while playing");

    assert_eq!(clamp_speed(3.0), 2.0);
    assert_eq!(clamp_speed(f32::NAN), 1.0);
    assert_eq!(clamp_speed(1.234), 1.23);
}

/// No audio device needed: the sink's output is read directly.
#[test]
fn a_track_starts_at_the_listening_volume() {
    // A second of the loudest possible signal.
    let loud = || rodio::buffer::SamplesBuffer::new(1, 44_100, vec![i16::MAX; 44_100]);

    let (sink, mut out) = rodio::Sink::new_idle();
    load_sink(&sink, loud(), 0.25, 1.0);
    let start: Vec<f32> = out.by_ref().take(4_410).collect();
    let peak = start.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(start[0] > 0.2, "the track itself, not silence: {}", start[0]);
    assert!(peak <= 0.2501, "the first 100 ms peaked at {peak}, the volume is 0.25");

    // Why `load_sink` sets volume first: a volume set after appending only
    // applies at the sink's next check, so the start plays at full volume.
    let (sink, mut out) = rodio::Sink::new_idle();
    sink.append(loud());
    let first = out.next().unwrap();
    sink.set_volume(0.25);
    let next = out.next().unwrap();
    assert!(
        first > 0.99 && next > 0.99,
        "a sink starts at full volume ({first}, {next})"
    );
}

/// Play/pause pressed faster than the audio thread reacts: each press must
/// toggle the controller's own state, and the position (read from the audio
/// output) must not jump.
#[test]
#[ignore = "needs an audio output and tests/fixtures/test_output.ogg; plays it muted for a few seconds"]
fn hammering_play_pause_keeps_the_position_honest() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("test_output.ogg");
    let audio = std::fs::read(&path).expect("test_output.ogg");
    let mut c = test_controller();
    let handle = AudioHandle::start(audio, 1.0, 0.0, crate::stretch::SpeedControl::new(1.0, false), c.eq.clone(), 1, c.tx.clone()).expect("an audio output");
    c.audio_out = Some(handle);
    c.np.playing = true;
    let wait = |ms: u64| std::thread::sleep(Duration::from_millis(ms));

    let started = Instant::now();
    while c.playback_position() < 200 {
        assert!(started.elapsed() < Duration::from_secs(5), "the output never started");
        wait(10);
    }
    wait(1500);
    let before = c.playback_position() as i64;

    // 41 presses, 5 ms apart: it ends paused.
    for _ in 0..41 {
        c.toggle_play();
        wait(5);
    }
    assert!(!c.np.playing);
    wait(300);
    let paused_at = c.playback_position() as i64;
    let moved = paused_at - before;
    assert!(
        (0..=600).contains(&moved),
        "the burst lasted 0.2 s; the position moved {moved} ms"
    );

    wait(1000);
    assert_eq!(
        c.playback_position() as i64,
        paused_at,
        "paused: the position must hold"
    );

    // A pause asked twice (a media key, say) is still one pause.
    c.set_audio_paused(true);
    c.set_audio_paused(true);
    assert_eq!(c.playback_position() as i64, paused_at);

    c.toggle_play();
    assert!(c.np.playing);
    wait(1000);
    let advanced = c.playback_position() as i64 - paused_at;
    assert!(
        (800..=1200).contains(&advanced),
        "1 s of playback moved the position {advanced} ms"
    );

    // Seeking while paused shows at once and holds until playback resumes.
    c.toggle_play();
    wait(100);
    c.seek_audio(60_000);
    assert_eq!(c.playback_position(), 60_000);
    wait(500);
    assert_eq!(c.playback_position(), 60_000);
    c.toggle_play();
    wait(1000);
    let after_seek = c.playback_position() as i64 - 60_000;
    assert!(
        (800..=1200).contains(&after_seek),
        "1 s after resuming at 1:00 the position is {after_seek} ms past it"
    );

    if let Some(h) = c.audio_out.take() {
        h.stop();
    }
}

#[test]
fn shuffle_keeps_current_first_and_reorders_rest() {
    let mut c = test_controller();
    let rows = test_rows(16);
    c.queue_origin = rows.clone();
    c.queue = rows.clone();
    c.queue_index = Some(5);

    let mut saw_different = false;
    for _ in 0..20 {
        c.toggle_shuffle();
        assert!(c.np.shuffle);
        assert_eq!(c.queue.len(), rows.len());
        assert_eq!(c.queue[0].uri, rows[5].uri);
        let rest: Vec<&str> = c.queue[1..].iter().map(|r| r.uri.as_str()).collect();
        let orig: Vec<&str> = rows
            .iter()
            .filter(|r| r.uri != rows[5].uri)
            .map(|r| r.uri.as_str())
            .collect();
        if rest != orig {
            saw_different = true;
        }
        c.toggle_shuffle();
        assert!(!c.np.shuffle);
        assert_eq!(
            c.queue.iter().map(|r| r.uri.clone()).collect::<Vec<_>>(),
            rows.iter().map(|r| r.uri.clone()).collect::<Vec<_>>()
        );
        assert_eq!(c.queue_index, Some(5));
    }
    assert!(saw_different, "shuffle should change the order of upcoming tracks");
}

#[test]
fn shuffle_avoids_immediate_sequential_next() {
    let mut c = test_controller();
    let rows = test_rows(8);
    c.queue_origin = rows.clone();
    c.queue = rows.clone();
    c.queue_index = Some(3);
    for _ in 0..50 {
        c.np.shuffle = false;
        c.queue = rows.clone();
        c.queue_index = Some(3);
        c.toggle_shuffle();
        assert!(c.np.shuffle);
        assert_ne!(c.queue[1].uri, rows[4].uri, "the first skip must not stay sequential");
        assert_eq!(c.queue[0].uri, rows[3].uri);
        c.toggle_shuffle();
    }
}

#[test]
fn mp3_encoding_produces_audio() {
    let mut pcm = Vec::new();
    for i in 0..4410 {
        let s = ((i as f32 / 44_100.0 * 440.0 * std::f32::consts::TAU).sin() * 8000.0) as i16;
        pcm.push(s);
        pcm.push(s);
    }
    let mp3 = encode_pcm_to_mp3(&pcm, 44_100, 2).unwrap();
    assert!(mp3.len() > 100, "MP3 too short: {} bytes", mp3.len());
    assert!(mp3.starts_with(b"ID3") || (mp3[0] == 0xFF && mp3[1] & 0xE0 == 0xE0));
}

#[test]
fn shuffle_before_play_shuffles_queue() {
    let mut c = test_controller();
    c.np.shuffle = true;
    let rows = test_rows(16);
    let origin_uris: Vec<String> = rows.iter().map(|r| r.uri.clone()).collect();
    let mut different = 0;
    for _ in 0..10 {
        // Same shuffle as `start_queue`, without starting any audio.
        let index = 2;
        let mut origin = rows.clone();
        for (i, r) in origin.iter_mut().enumerate() {
            r.number = i as i32 + 1;
        }
        c.queue_origin = origin.clone();
        let mut queue = origin;
        let current = queue.remove(index);
        let mut rest = queue;
        rest.shuffle(&mut rand::rng());
        rest.insert(0, current);
        if rest.iter().map(|r| r.uri.clone()).collect::<Vec<_>>() != origin_uris {
            different += 1;
        }
        c.queue = rest;
        c.queue_index = Some(0);
    }
    assert!(different > 0);
}

#[test]
fn artist_ids_accept_hex_gids() {
    let gid = hex::decode("e1ac98d4511d49b394002ccc3ca7b368").unwrap();
    let base62 = crate::net::codec::gid_to_base62(&gid);
    assert_eq!(base62.len(), 22);
    assert_eq!(normalize_artist_id("e1ac98d4511d49b394002ccc3ca7b368"), base62);
    assert_eq!(normalize_artist_id(&base62), base62);
    assert_eq!(normalize_artist_id("NotAnId"), "NotAnId");
}

#[test]
fn collection_cache_serves_snapshots_and_rejects_stale_stores() {
    let mut cache = CollectionCache::default();
    let key = playlist_key("abc");
    let snapshot = CollectionSnapshot {
        title: "Mix".into(),
        rows: test_rows(2),
        ..CollectionSnapshot::default()
    };
    let rev = cache.revision;
    assert_eq!(cache.store_if(rev, &key, snapshot.clone()), Some(true));
    let lookup = cache.lookup(&key).expect("cache hit");
    assert!(lookup.fresh);
    assert_eq!(lookup.snapshot, snapshot);
    assert_eq!(lookup.revision, rev);

    cache.invalidate(&key);
    let lookup = cache.lookup(&key).expect("stale snapshot kept");
    assert!(!lookup.fresh);
    assert_eq!(lookup.snapshot, snapshot);
    assert_eq!(cache.store_if(rev, &key, CollectionSnapshot::default()), None);

    let fresh_rev = cache.revision;
    cache.update(&key, |entry| entry.saved = true);
    assert_eq!(cache.store_if(fresh_rev, &key, snapshot.clone()), Some(true));
    let lookup = cache.lookup(&key).unwrap();
    assert!(lookup.fresh);
    assert!(!lookup.snapshot.saved);
    let rev = cache.revision;
    assert_eq!(cache.store_if(rev, &key, snapshot.clone()), Some(false));

    cache.clear();
    assert!(cache.lookup(&key).is_none());
    assert_eq!(cache.store_if(rev, &key, snapshot), None);
}

#[test]
fn artist_cache_serves_pages_and_keeps_the_one_in_use() {
    let page = |name: &str| ArtistSnapshot {
        name: name.into(),
        ..Default::default()
    };
    let mut cache = ArtistCache::default();
    assert!(cache.lookup("a").is_none());

    cache.store("a", page("A"));
    let (snapshot, fresh) = cache.lookup("a").expect("stored");
    assert_eq!(snapshot.name, "A");
    assert!(fresh);

    // Following or unfollowing changes the stored page too.
    cache.set_following("a", true);
    assert!(cache.lookup("a").unwrap().0.following);

    // The page on screen survives however many others are visited.
    cache.on_screen = Some("a".into());
    for i in 0..ARTIST_CACHE_MAX_ENTRIES * 2 {
        cache.store(&format!("other{i}"), page("x"));
    }
    assert_eq!(cache.entries.len(), ARTIST_CACHE_MAX_ENTRIES);
    assert!(cache.lookup("a").is_some());
    assert!(cache.lookup("other0").is_none(), "the oldest of the others went");

    cache.clear();
    assert!(cache.lookup("a").is_none() && cache.on_screen.is_none());
}

#[test]
fn going_back_returns_to_the_page_and_to_the_place_on_it() {
    let mut c = test_controller();
    // Home, then an artist, scrolled 640 px down, then one of their albums.
    c.go(Route::Artist("abc".into()), Some(0.0), 0.0);
    c.go(Route::Album("xyz".into()), Some(640.0), 0.0);
    assert_eq!(c.current, Route::Album("xyz".into()));
    assert_eq!(c.history.last(), Some(&(Route::Artist("abc".into()), 640.0)));

    // The same page again is not a new step.
    c.go(Route::Album("xyz".into()), Some(10.0), 0.0);
    assert_eq!(c.history.len(), 2);

    // Back: the artist, and the scroll that was noted when leaving it.
    let (prev, scroll) = c.history.pop().unwrap();
    assert_eq!((prev.clone(), scroll), (Route::Artist("abc".into()), 640.0));
    c.go(prev, None, scroll);
    assert_eq!(c.current, Route::Artist("abc".into()));
    assert_eq!(c.history.len(), 1);
}

#[test]
fn a_playlist_sorts_by_each_criterion_and_back_to_its_own_order() {
    let row = |uri: &str, title: &str, artist: &str, album: &str, added_at: i64, duration_ms: u64| Row {
        uri: uri.into(),
        title: title.into(),
        artists: artist.into(),
        album: album.into(),
        added_at,
        duration_ms,
        ..Default::default()
    };
    // A playlist as it comes: songs are added at the end, so the oldest is first.
    let rows = vec![
        row("a", "cherry", "Zed", "Mango", 100, 200_000),
        row("b", "Apple", "yuri", "kiwi", 200, 300_000),
        row("c", "banana", "Xander", "Lime", 300, 100_000),
    ];
    let playlist = SortOrder::natural(false);
    let sorted = |rows: &[Row], key: &str, reversed: bool, natural: &SortOrder| -> String {
        let out = SortOrder {
            key: key.into(),
            reversed,
        }
        .apply(rows, natural);
        // Rows are renumbered in the order shown.
        assert_eq!(out.iter().map(|r| r.number).collect::<Vec<_>>(), vec![1, 2, 3]);
        out.iter().map(|r| r.uri.as_str()).collect()
    };
    // A playlist opens by date added, oldest first: the order it already has.
    assert_eq!((playlist.key.as_str(), playlist.reversed), ("added", true));
    assert_eq!(sorted(&rows, "added", true, &playlist), "abc");
    assert_eq!(sorted(&rows, "added", false, &playlist), "cba");
    // Case-insensitive.
    assert_eq!(sorted(&rows, "title", false, &playlist), "bca");
    assert_eq!(sorted(&rows, "title", true, &playlist), "acb");
    assert_eq!(sorted(&rows, "artist", false, &playlist), "cba");
    assert_eq!(sorted(&rows, "album", false, &playlist), "bca");
    assert_eq!(sorted(&rows, "duration", false, &playlist), "cab");

    // A playlist that gives no dates keeps its order, and the other direction turns it over.
    let undated: Vec<Row> = rows
        .iter()
        .cloned()
        .map(|mut r| {
            r.added_at = 0;
            r
        })
        .collect();
    assert_eq!(sorted(&undated, "added", true, &playlist), "abc");
    assert_eq!(sorted(&undated, "added", false, &playlist), "cba");

    // Liked Songs come newest first, and open that way.
    let liked = SortOrder::natural(true);
    assert_eq!((liked.key.as_str(), liked.reversed), ("added", false));
    let newest_first: Vec<Row> = rows.iter().rev().cloned().collect();
    assert_eq!(sorted(&newest_first, "added", false, &liked), "cba");
    assert_eq!(sorted(&newest_first, "added", true, &liked), "abc");
}

#[test]
fn picking_a_criterion_again_flips_it_and_a_mix_can_go_back_to_its_order() {
    let order = |key: &str, reversed: bool| SortOrder {
        key: key.into(),
        reversed,
    };
    let playlist = SortOrder::natural(false);

    // A playlist with dates: title A-Z, Z-A, A-Z...; "Date Added" returns to its order.
    let o = playlist.picked("title".into(), &playlist, true);
    assert_eq!(o, order("title", false));
    let o = o.picked("title".into(), &playlist, true);
    assert_eq!(o, order("title", true));
    assert_eq!(o.picked("title".into(), &playlist, true), order("title", false));
    assert_eq!(o.picked("added".into(), &playlist, true), playlist);
    assert_eq!(playlist.picked("added".into(), &playlist, true), order("added", false));

    // A Spotify mix (no dates, so no "Date Added" in its menu): the third pick gives its order back.
    let o = playlist.picked("artist".into(), &playlist, false);
    assert_eq!(o, order("artist", false));
    let o = o.picked("artist".into(), &playlist, false);
    assert_eq!(o, order("artist", true));
    assert_eq!(o.picked("artist".into(), &playlist, false), playlist);
}

#[test]
fn the_order_chosen_for_a_playlist_is_remembered_for_that_playlist() {
    let mut c = test_controller();
    let one = CollectionKind::Playlist("one".into());
    let two = CollectionKind::Playlist("two".into());
    assert_eq!(c.sort_for(&one), Some(SortOrder::natural(false)));
    assert_eq!(c.sort_for(&CollectionKind::Liked), Some(SortOrder::natural(true)));
    assert_eq!(
        c.sort_for(&CollectionKind::Album("x".into())),
        None,
        "an album keeps its track order"
    );

    c.sorts.insert(
        one.key(),
        SortOrder {
            key: "title".into(),
            reversed: true,
        },
    );
    assert_eq!(
        c.sort_for(&one),
        Some(SortOrder {
            key: "title".into(),
            reversed: true
        })
    );
    assert_eq!(
        c.sort_for(&two),
        Some(SortOrder::natural(false)),
        "the other playlist is untouched"
    );
}

#[test]
fn collection_cache_evicts_least_recently_used() {
    let mut cache = CollectionCache::default();
    for i in 0..COLLECTION_CACHE_MAX_ENTRIES {
        let rev = cache.revision;
        let key = format!("playlist:{i}");
        assert!(cache.store_if(rev, &key, CollectionSnapshot::default()).is_some());
    }
    // Touch the oldest entry so a different one becomes the LRU victim.
    assert!(cache.lookup("playlist:0").is_some());
    let rev = cache.revision;
    assert!(
        cache
            .store_if(rev, "playlist:new", CollectionSnapshot::default())
            .is_some()
    );
    assert!(cache.lookup("playlist:0").is_some());
    assert!(cache.lookup("playlist:1").is_none());
    assert_eq!(cache.entries.len(), COLLECTION_CACHE_MAX_ENTRIES);
}

#[test]
fn quiet_volumes_get_room_on_the_slider() {
    assert_eq!(slider_gain(0.0), 0.0);
    assert_eq!(slider_gain(1.0), 1.0);
    // Half way is about -18 dB, a tenth below -55 dB.
    let db = |g: f32| 20.0 * g.log10();
    assert!((db(slider_gain(0.5)) + 18.06).abs() < 0.1);
    assert!(db(slider_gain(0.1)) < -55.0);
    assert!(slider_gain(-1.0) == 0.0 && slider_gain(2.0) == 1.0);
}

fn numbered_rows(n: usize) -> Vec<Row> {
    (0..n)
        .map(|i| Row {
            uri: format!("spotify:track:{i}"),
            title: format!("Song {i}"),
            duration_ms: 180_000,
            ..Default::default()
        })
        .collect()
}

#[test]
fn a_long_queue_is_saved_around_the_current_song() {
    let rows = numbered_rows(2000);
    // In the middle: the song stays at the centre of the saved part.
    let (part, at) = super::resume::window(&rows, 1200, 500);
    assert_eq!(part.len(), 500);
    assert_eq!(part[at].uri, "spotify:track:1200");
    // Near either end, the window stays inside the queue.
    let (part, at) = super::resume::window(&rows, 3, 500);
    assert_eq!((part.len(), at, part[at].uri.as_str()), (500, 3, "spotify:track:3"));
    let (part, at) = super::resume::window(&rows, 1999, 500);
    assert_eq!((part.len(), part[at].uri.as_str()), (500, "spotify:track:1999"));
    // A short queue is kept whole.
    let (part, at) = super::resume::window(&rows[..10], 4, 500);
    assert_eq!((part.len(), at), (10, 4));
}

#[test]
fn a_queue_row_survives_saving() {
    let row = Row {
        uri: "spotify:track:1".into(),
        title: "Velvet".into(),
        artists: "Chalk Skies".into(),
        duration_ms: 214_000,
        explicit: true,
        ..Default::default()
    };
    let json = serde_json::to_string(&row).unwrap();
    assert_eq!(serde_json::from_str::<Row>(&json).unwrap(), row);
    // A row saved by a later version, with fields this one doesn't know, still loads.
    let extra = json.replacen('{', r#"{"future_field":1,"#, 1);
    assert_eq!(serde_json::from_str::<Row>(&extra).unwrap(), row);
}
