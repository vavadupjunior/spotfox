//! Playing: starting tracks, the queue order, gapless chaining, prefetch.

use super::*;

impl Controller {
    pub(super) fn next_source_seq(&mut self) -> u64 {
        self.source_seq += 1;
        self.source_seq
    }

    /// Current track position in ms. While a track is loaded it comes from the
    /// audio output (samples consumed), the only reliable source; `np.position`
    /// is just the last value shown.
    pub(super) fn playback_position(&self) -> u32 {
        let Some(h) = &self.audio_out else {
            return self.np.position;
        };
        let ms = h.position_ms().min(u32::MAX as u64) as u32;
        if self.audio_duration_ms > 0 {
            ms.min(self.audio_duration_ms)
        } else {
            ms
        }
    }

    /// Pushes the real audio position to the UI (after a pause, a resume, a tick).
    pub(super) fn sync_position(&mut self) {
        let pos = self.playback_position();
        if pos == self.np.position {
            return;
        }
        self.np.position = pos;
        self.update_lyrics_active();
        self.shared
            .ui(move |app| app.global::<AppState>().set_np_position(pos as i32));
    }

    pub(super) fn seek_audio(&mut self, ms: u32) {
        self.seek_audio_inner(ms, false);
    }

    pub(super) fn seek_audio_inner(&mut self, ms: u32, resume: bool) {
        self.np.position = ms;
        self.update_lyrics_active();
        let Some(ref h) = self.audio_out else { return };
        // Use `np.playing`, not the audio thread's state: it applies a pause a moment later.
        let resumed = resume && !self.np.playing;
        h.seek(ms as u64);
        if resumed {
            h.resume();
            self.np.playing = true;
        }
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_np_position(ms as i32);
            if resumed {
                s.set_np_playing(true);
            }
        });
        self.connect_publish();
    }

    // Playback

    pub(super) fn play_in_list(&mut self, list: &str, index: usize) {
        match list {
            "queue" => {
                let base = self.queue_index.map(|i| i + 1).unwrap_or(0);
                let target = base + index;
                if target < self.queue.len() {
                    self.play_queue_index(target);
                }
            }
            "coll" | "home" | "search" | "artist" => {
                if list == "search" {
                    self.remember_search();
                }
                let (rows, context) = {
                    let lists = self.shared.lists.lock();
                    match list {
                        "coll" => (ordered_collection_rows(&lists), lists.coll_context.clone()),
                        "home" => (lists.home_rows.clone(), String::new()),
                        "artist" => (lists.artist_rows.clone(), String::new()),
                        _ => (lists.search_rows.clone(), String::new()),
                    }
                };
                if rows.is_empty() || index >= rows.len() {
                    self.shared.toast("The player isn't ready yet");
                    return;
                }
                self.start_queue(rows, index, context);
            }
            _ => {}
        }
    }

    pub(super) fn play_item(&mut self, uri: &str) {
        if uri.is_empty() {
            return;
        }
        if self.current == Route::Search {
            self.remember_search();
        }
        if uri.starts_with("spotify:track:") {
            let mut row = Row::default();
            row.uri = uri.to_string();
            row.number = 1;
            self.start_queue(vec![row], 0, String::new());
            return;
        }
        let cached = {
            let lists = self.shared.lists.lock();
            // Reuse the on-screen list only when unfiltered: a collection search
            // must not shorten what "Play" plays.
            if lists.coll_context == uri && !lists.coll.is_empty() && lists.coll_filter.trim().is_empty() {
                Some(ordered_collection_rows(&lists))
            } else {
                None
            }
        };
        if let Some(rows) = cached {
            self.start_queue(rows, 0, uri.to_string());
            return;
        }
        let Some(api) = self.api.clone() else {
            self.shared.toast("The player isn't ready yet");
            return;
        };
        self.context_seq += 1;
        let seq = self.context_seq;
        let tx = self.tx.clone();
        let context = uri.to_string();
        log::info!("loading context {context}");
        self.shared.ui(|app| app.global::<AppState>().set_np_loading(true));
        tokio::spawn(async move {
            match load_context_rows(&api, &context).await {
                Ok(rows) => {
                    let _ = tx.send(Cmd::PlayQueue {
                        context,
                        rows,
                        index: 0,
                        seq,
                    });
                }
                Err(e) => {
                    let _ = tx.send(Cmd::PlayContextFailed(format!("{e:#}"), seq));
                }
            }
        });
    }

    pub(super) fn toggle_play(&mut self) {
        if self.audio_out.is_some() {
            // Toggle the shown state, not the audio thread's: two quick presses
            // are a pause then a resume even if the first isn't applied yet.
            self.set_audio_paused(self.np.playing);
            return;
        }
        if let Some(i) = self.queue_index {
            if i < self.queue.len() {
                self.play_queue_index(i);
                return;
            }
        }
        // No stream client yet: the player is still starting up.
        if self.streams.is_none() {
            self.shared.toast("The player isn't ready yet");
        }
    }

    pub(super) fn start_queue(&mut self, rows: Vec<Row>, index: usize, context: String) {
        if rows.is_empty() {
            self.shared.ui(|app| app.global::<AppState>().set_np_loading(false));
            self.shared.toast("This playlist is empty");
            return;
        }
        let index = index.min(rows.len() - 1);
        let mut origin = rows;
        for (i, r) in origin.iter_mut().enumerate() {
            r.number = i as i32 + 1;
        }
        self.queue_origin = origin.clone();
        let mut queue = origin;
        let mut idx = index;
        if self.np.shuffle {
            let current = queue.remove(index);
            let mut rest = queue;
            rest.shuffle(&mut rand::rng());
            rest.insert(0, current);
            queue = rest;
            idx = 0;
        }
        self.queue = queue;
        self.queue_index = None;
        self.queue_context = context.clone();
        self.shared
            .ui(move |app| app.global::<AppState>().set_np_context_uri(context.into()));
        log::info!("queue: {} tracks (context {})", self.queue.len(), self.queue_context);
        self.play_queue_index(idx);
    }

    pub(super) fn play_queue_index(&mut self, index: usize) {
        if index >= self.queue.len() {
            return;
        }
        self.context_seq += 1;
        self.track_seq += 1;
        let seq = self.track_seq;
        self.queue_index = Some(index);
        let row = self.queue[index].clone();
        let prefetched = self.take_prefetch_for(&row.uri);
        self.cancel_queued();
        self.current_source_seq = 0;
        log::info!(
            "playing {}/{}: {} — {}",
            index + 1,
            self.queue.len(),
            row.artists,
            row.title
        );
        if let Some(h) = self.audio_out.take() {
            h.stop();
        }

        self.audio_duration_ms = 0;
        self.np.playing = false;
        let start = self.start_position_for(&row.uri);
        self.np.position = start;
        self.start_track_lyrics(&row.uri);

        if !row.title.is_empty() && !self.np.track.as_ref().is_some_and(|t| t.uri == row.uri) {
            let info = TrackInfo {
                uri: row.uri.clone(),
                name: row.title.clone(),
                artists: row.artists.clone(),
                artist_id: row.artist_id.clone(),
                album: row.album.clone(),
                cover_url: row.cover_url.clone(),
                duration_ms: row.duration_ms.min(u32::MAX as u64) as u32,
            };
            self.on_track(info);
        }
        self.render_queue(None);
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_np_playing(false);
            s.set_np_position(start as i32);
            s.set_np_loading(true);
        });
        self.try_fallback_uri(&row.uri, seq, prefetched);
        self.save_playback();
    }

    pub(super) fn next_track(&mut self, natural: bool) {
        if self.queue.is_empty() {
            return;
        }
        let Some(i) = self.queue_index else { return };
        if i + 1 < self.queue.len() {
            self.play_queue_index(i + 1);
        } else if self.np.repeat_context {
            self.play_queue_index(0);
        } else if natural {
            self.stop_at_end();
        }
    }

    pub(super) fn prev_track(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let Some(i) = self.queue_index else { return };
        if self.np.position > 3000 || i == 0 {
            if i == 0 && self.np.position <= 3000 && self.np.repeat_context && self.queue.len() > 1 {
                self.play_queue_index(self.queue.len() - 1);
            } else {
                self.play_queue_index(i);
            }
        } else {
            self.play_queue_index(i - 1);
        }
    }

    pub(super) fn handle_track_end(&mut self) {
        self.cancel_queued();
        self.current_source_seq = 0;
        self.audio_out = None;

        if self.np.repeat_track {
            if let Some(i) = self.queue_index {
                self.play_queue_index(i);
            }
        } else {
            self.next_track(true);
        }
    }

    /// URI of the queue entry being played.
    pub(super) fn current_uri(&self) -> Option<String> {
        self.queue_index.and_then(|i| self.queue.get(i)).map(|r| r.uri.clone())
    }

    /// The current song can't play: toast and skip to the next one, stopping
    /// after `min(queue length, 10)` failures in a row.
    pub(super) fn skip_unplayable(&mut self, message: &str) {
        self.failed_in_row += 1;
        self.np.playing = false;
        self.shared.ui(|app| {
            let s = app.global::<AppState>();
            s.set_np_playing(false);
            s.set_np_loading(false);
        });
        self.shared.toast(message);
        if self.failed_in_row < self.queue.len().min(10) {
            self.next_track(true);
        } else {
            self.failed_in_row = 0;
            self.stop_at_end();
        }
    }

    pub(super) fn stop_at_end(&mut self) {
        // Bump the sequences so a track still loading doesn't start after the stop.
        self.track_seq += 1;
        self.context_seq += 1;
        self.prefetch = None;
        self.publish_media_stopped();
        self.cancel_queued();
        self.current_source_seq = 0;
        if let Some(h) = self.audio_out.take() {
            h.stop();
        }
        self.connect_deactivate();

        self.np.playing = false;
        self.np.position = 0;
        self.update_lyrics_active();
        self.shared.ui(|app| {
            let s = app.global::<AppState>();
            s.set_np_playing(false);
            s.set_np_position(0);
            s.set_np_loading(false);
        });
    }

    pub(super) fn set_audio_paused(&mut self, paused: bool) {
        let Some(ref h) = self.audio_out else { return };
        // Already in that state (e.g. a repeated media key).
        if self.np.playing != paused {
            return;
        }
        if paused {
            h.pause();
        } else {
            h.resume();
        }
        self.np.playing = !paused;
        self.shared
            .ui(move |app| app.global::<AppState>().set_np_playing(!paused));
        self.sync_position();
        self.connect_publish();
        if paused {
            self.save_playback();
        }
    }

    pub(super) fn on_track(&mut self, mut info: TrackInfo) {
        log::info!("track: {} — {}", info.name, info.artists);
        info.cover_url = crate::api::hd_image(&info.cover_url);
        self.np.track = Some(info.clone());
        self.np.liked = false;
        // Fill in the queue row's blanks (it may have come from a bare URI).
        if let Some(i) = self.queue_index {
            if let Some(row) = self.queue.get_mut(i) {
                if row.uri == info.uri {
                    if row.title.is_empty() {
                        row.title = info.name.clone();
                    }
                    if row.artists.is_empty() {
                        row.artists = info.artists.clone();
                    }
                    if row.artist_id.is_empty() {
                        row.artist_id = info.artist_id.clone();
                    }
                    if row.album.is_empty() {
                        row.album = info.album.clone();
                    }
                    if row.cover_url.is_empty() {
                        row.cover_url = info.cover_url.clone();
                    }
                    if row.duration_ms == 0 {
                        row.duration_ms = info.duration_ms as u64;
                        row.duration = format_time(info.duration_ms);
                    }
                }
            }
        }
        if self.current == Route::Queue {
            self.render_queue(None);
        }
        let context = self.queue_context.clone();
        let i = info.clone();
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_np_has_track(true);
            s.set_np_title(i.name.as_str().into());
            s.set_np_artists(i.artists.as_str().into());
            s.set_np_artist_id(i.artist_id.as_str().into());
            s.set_np_uri(i.uri.as_str().into());
            s.set_np_duration(i.duration_ms as i32);
            s.set_np_liked(false);
            s.set_np_album_id(SharedString::new());
            s.set_np_context_uri(context.into());
            MEDIA.with(|m| {
                if let Some(m) = m.borrow_mut().as_mut() {
                    m.set_metadata(&i.name, &i.artists, &i.album, &i.cover_url, i.duration_ms);
                }
            });
        });

        let shared = self.shared.clone();
        let cover = info.cover_url.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if let Some(l) = shared.images.load(&cover, 640).await {
                let header = images::header_color(l.color);
                let color = l.color;
                shared.ui(move |app| {
                    let s = app.global::<AppState>();
                    s.set_np_cover(Image::from_rgba8(l.pixels));
                    s.set_np_color(header);
                });
                let _ = tx.send(Cmd::NpColor(color));
            }
        });

        let Some(api) = self.api.clone() else { return };
        // Liked status, album and high-resolution cover from the API.
        let shared = self.shared.clone();
        let uri = info.uri.clone();
        let initial_cover = info.cover_url.clone();
        tokio::spawn(async move {
            let (saved, state) = tokio::join!(api.is_saved(&uri), api.playback_state());
            let saved = saved.unwrap_or(false) || shared.liked_copy(&uri).is_some();
            let state = state.ok().flatten();
            let album = state
                .as_ref()
                .and_then(|s| s.item.as_ref())
                .filter(|t| t.uri == uri)
                .and_then(|t| t.album.as_ref());
            let album_id = album.map(|a| a.id.clone()).unwrap_or_default();
            let large_cover = album.map(|a| pick_image(&a.images, 640)).unwrap_or_default();
            let uri_ui = uri.clone();
            shared.ui(move |app| {
                let s = app.global::<AppState>();
                if s.get_np_uri().as_str() == uri_ui {
                    s.set_np_liked(saved);
                    s.set_np_album_id(album_id.into());
                }
            });
            if !large_cover.is_empty() && large_cover != initial_cover {
                if let Some(l) = shared.images.load(&large_cover, 640).await {
                    let header = images::header_color(l.color);
                    let uri_ui = uri.clone();
                    shared.ui(move |app| {
                        let s = app.global::<AppState>();
                        if s.get_np_uri().as_str() == uri_ui {
                            s.set_np_cover(Image::from_rgba8(l.pixels));
                            s.set_np_color(header);
                        }
                    });
                }
            }
        });
    }

    pub(super) fn upcoming_queue_index(&self) -> Option<usize> {
        let i = self.queue_index?;
        if self.queue.is_empty() || i >= self.queue.len() {
            return None;
        }
        if self.np.repeat_track {
            Some(i)
        } else if i + 1 < self.queue.len() {
            Some(i + 1)
        } else if self.np.repeat_context {
            Some(0)
        } else {
            None
        }
    }

    pub(super) fn next_prefetch_uri(&self) -> Option<String> {
        let i = self.queue_index?;
        let next = self.upcoming_queue_index()?;
        let current = self.queue.get(i).map(|r| r.uri.as_str());
        let uri = self.queue.get(next)?.uri.as_str();
        if uri.is_empty() || !uri.starts_with("spotify:track:") || (!self.np.repeat_track && Some(uri) == current) {
            return None;
        }
        Some(uri.to_string())
    }

    pub(super) fn cancel_queued(&mut self) {
        if let Some(q) = self.queued.take() {
            q.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn sync_queued_gapless(&mut self) {
        let expected = self
            .upcoming_queue_index()
            .and_then(|i| self.queue.get(i).map(|r| (i, r.uri.clone())));
        let stale = self.queued.as_ref().is_some_and(|q| {
            !expected
                .as_ref()
                .is_some_and(|(index, uri)| *index == q.row_index && *uri == q.uri)
        });
        if stale {
            self.cancel_queued();
        }
    }

    pub(super) fn maybe_enqueue_gapless(&mut self) {
        if self.queued.is_some() {
            return;
        }
        let Some(next_index) = self.upcoming_queue_index() else {
            return;
        };
        let Some(row) = self.queue.get(next_index).cloned() else {
            return;
        };
        let uri = row.uri.clone();
        if !uri.starts_with("spotify:track:") {
            return;
        }
        let audio = match self
            .prefetch
            .as_ref()
            .filter(|p| p.uri == uri)
            .and_then(|p| p.cell.get())
        {
            Some(Ok(audio)) => audio.clone(),
            _ => return,
        };
        if self.audio_duration_ms == 0 {
            return;
        }
        let remaining = self.audio_duration_ms.saturating_sub(self.playback_position());
        if remaining > GAPLESS_LEAD_MS {
            return;
        }
        if self.audio_out.as_ref().is_none_or(|handle| handle.is_done()) {
            return;
        }
        let spectrum = match self.audio_out.as_ref() {
            Some(handle) => handle.spectrum(),
            None => return,
        };
        if self.gapless_failed.as_deref() == Some(uri.as_str()) {
            return;
        }
        let gain = normalization_gain(self.config.normalization, audio.normalization);
        let seq = self.next_source_seq();
        let cancel = Arc::new(AtomicBool::new(false));
        let Some((source, transport)) = build_track_source(
            audio.ogg.clone(),
            gain,
            self.eq.clone(),
            spectrum,
            seq,
            cancel.clone(),
            self.tx.clone(),
            self.speed.clone(),
        ) else {
            // Don't retry every tick; the track will start the normal (non-gapless) way.
            self.gapless_failed = Some(uri);
            return;
        };
        let sent = self.audio_out.as_ref().is_some_and(|handle| handle.enqueue(source));
        if !sent {
            return;
        }
        log::info!("gapless: next track ready ({uri})");
        self.queued = Some(QueuedNext {
            seq,
            row_index: next_index,
            uri,
            transport,
            duration_ms: row.duration_ms.min(u32::MAX as u64) as u32,
            cancel,
        });
    }

    pub(super) fn on_source_started(&mut self, seq: u64) {
        if self.queued.as_ref().is_some_and(|q| q.seq == seq) {
            self.advance_to_queued(seq);
        }
    }

    pub(super) fn on_source_ended(&mut self, seq: u64) {
        if seq == 0 || seq != self.current_source_seq {
            return;
        }
        if self.queued.is_some() {
            return;
        }
        log::info!("playback finished");
        self.handle_track_end();
    }

    pub(super) fn advance_to_queued(&mut self, seq: u64) {
        let Some(q) = self.queued.take() else { return };
        if q.seq != seq {
            self.queued = Some(q);
            return;
        }
        self.current_source_seq = seq;
        self.track_seq += 1;
        self.queue_index = Some(q.row_index);
        if let Some(handle) = self.audio_out.as_mut() {
            handle.set_transport(q.transport);
        }
        self.audio_duration_ms = q.duration_ms;
        let row = self.queue.get(q.row_index).cloned().unwrap_or_default();
        log::info!(
            "playing {}/{}: {} - {}",
            q.row_index + 1,
            self.queue.len(),
            row.artists,
            row.title
        );
        self.np.position = 0;
        self.start_track_lyrics(&row.uri);
        if !row.title.is_empty() && !self.np.track.as_ref().is_some_and(|t| t.uri == row.uri) {
            let info = TrackInfo {
                uri: row.uri.clone(),
                name: row.title.clone(),
                artists: row.artists.clone(),
                artist_id: row.artist_id.clone(),
                album: row.album.clone(),
                cover_url: row.cover_url.clone(),
                duration_ms: row.duration_ms.min(u32::MAX as u64) as u32,
            };
            self.on_track(info);
        }
        let dur = if q.duration_ms > 0 {
            q.duration_ms
        } else {
            self.np.track.as_ref().map(|t| t.duration_ms).unwrap_or(0)
        };
        self.audio_duration_ms = dur;
        self.render_queue(None);
        let playing = self.np.playing;
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_np_playing(playing);
            s.set_np_loading(false);
            s.set_np_position(0);
            s.set_np_duration(dur as i32);
        });
        let label = if row.title.is_empty() {
            q.uri.as_str()
        } else {
            row.title.as_str()
        };
        log::info!("playback started (gapless) - {label}");
        self.connect_publish();
        self.refresh_prefetch();
    }

    pub(super) fn take_prefetch_for(&mut self, uri: &str) -> Option<PrefetchCell> {
        match self.prefetch.take() {
            Some(p) if p.uri == uri => Some(p.cell),
            _ => None,
        }
    }

    pub(super) fn prefetch_uri(&mut self, uri: Option<String>) {
        let Some(uri) = uri else {
            self.prefetch = None;
            return;
        };
        if self.prefetch.as_ref().is_some_and(|p| p.uri == uri) {
            return;
        }
        let Some(streams) = self.streams.clone() else {
            self.prefetch = None;
            return;
        };
        let bitrate = self.config.audio_quality;
        let cell: PrefetchCell = Arc::new(tokio::sync::OnceCell::new());
        let task_cell = cell.clone();
        let task_uri = uri.clone();
        let cmd_tx = self.tx.clone();
        log::info!("prefetching next track: {uri}");
        tokio::spawn(async move {
            let started = Instant::now();
            let result = task_cell
                .get_or_init(|| async {
                    streams.get_audio(&task_uri, bitrate)
                        .await
                        .map(Arc::new)
                        .map_err(|e| format!("{e:#}"))
                })
                .await;
            match result {
                Ok(audio) => {
                    log::info!(
                        "prefetch ready: {task_uri} ({} bytes, {:.2}s)",
                        audio.ogg.len(),
                        started.elapsed().as_secs_f64()
                    );
                    let _ = cmd_tx.send(Cmd::PrefetchReady(task_uri.clone()));
                }
                Err(e) => log::warn!("prefetch failed: {task_uri}: {e}"),
            }
        });
        self.prefetch = Some(Prefetch { uri, cell });
    }

    pub(super) fn refresh_prefetch(&mut self) {
        if self.audio_out.is_none() {
            self.cancel_queued();
            self.prefetch = None;
            return;
        }
        self.sync_queued_gapless();
        let target = self.next_prefetch_uri();
        self.prefetch_uri(target);
        self.maybe_enqueue_gapless();
    }

    pub(super) fn try_fallback_uri(&mut self, uri: &str, seq: u64, prefetched: Option<PrefetchCell>) {
        let Some(streams) = self.streams.clone() else {
            log::warn!("stream client not initialized");
            self.shared.ui(|app| app.global::<AppState>().set_np_loading(false));
            self.connect_deactivate();
            self.shared.toast("This song isn't available");
            return;
        };
        let tx = self.tx.clone();
        let bitrate = self.config.audio_quality;
        let normalize = self.config.normalization;
        let uri = uri.to_string();
        log::info!("trying another version of {uri}");
        self.shared.ui(|app| app.global::<AppState>().set_np_loading(true));

        let need_info = self.np.track.is_none() || self.np.track.as_ref().map(|t| &t.uri) != Some(&uri);
        let sp = streams.sp().clone();

        tokio::spawn(async move {
            let mut duration_ms = 0u32;

            // Track metadata from spclient metadata/4 (protobuf), not the Web API.
            if need_info {
                let track_id = uri.rsplit(':').next().unwrap_or(&uri);
                if let Ok(gid) = crate::net::codec::base62_to_gid(track_id) {
                    let gid_hex = crate::net::codec::hex_encode(&gid);
                    match sp
                        .get_protobuf(&format!("/metadata/4/track/{gid_hex}?market=from_token"))
                        .await
                    {
                        Ok(md_raw) => {
                            let md = crate::net::pb::Msg::new(&md_raw);
                            let name = md.string(2).to_string();
                            let dur = md.sint(7).max(0) as u32;
                            duration_ms = dur;
                            // Track fields: 2 = name, 7 = duration, 4 = artists (repeated), 3 = album.
                            let artist_name: String = md
                                .messages(4)
                                .map(|a| a.string(2).to_string())
                                .collect::<Vec<_>>()
                                .join(", ");
                            let artist_id_bytes =
                                md.messages(4).next().map(|a| a.bytes(1).to_vec()).unwrap_or_default();
                            let album = md.message(3);
                            let album_name = album.string(2).to_string();
                            // Album covers: field 9 (repeated images) or field 17 (image group, images in field 1).
                            let mut cover_url = String::new();
                            let mut cover_width = 0u32;
                            for img in album.messages(9).chain(album.message(17).messages(1)) {
                                let fid = img.bytes(1);
                                if fid.is_empty() {
                                    continue;
                                }
                                let width = match img.sint(3) {
                                    w if w > 0 => w as u32,
                                    _ => match img.uint(2) {
                                        1 => 64,
                                        2 => 640,
                                        _ => 300,
                                    },
                                };
                                if width > cover_width {
                                    cover_width = width;
                                    cover_url = crate::net::metadata::image_url(fid);
                                }
                            }
                            let cover_url = crate::api::hd_image(&cover_url);

                            let artist_id = if artist_id_bytes.len() == 16 {
                                crate::net::codec::gid_to_base62(&artist_id_bytes)
                            } else {
                                String::new()
                            };
                            let info = crate::player::TrackInfo {
                                uri: uri.clone(),
                                name,
                                artists: artist_name,
                                artist_id,
                                album: album_name,
                                cover_url: cover_url.clone(),
                                duration_ms: dur,
                            };
                            let _ = tx.send(Cmd::TrackMeta(info, seq));
                        }
                        Err(e) => log::warn!("metadata fetch failed: {e}"),
                    }
                }
            }

            let audio = match prefetched {
                Some(cell) => cell
                    .get_or_init(|| async {
                        streams.get_audio(&uri, bitrate)
                            .await
                            .map(Arc::new)
                            .map_err(|e| format!("{e:#}"))
                    })
                    .await
                    .clone(),
                None => streams
                    .get_audio(&uri, bitrate)
                    .await
                    .map(Arc::new)
                    .map_err(|e| format!("{e:#}")),
            };
            match audio {
                Ok(audio) => {
                    let gain = normalization_gain(normalize, audio.normalization);
                    let _ = tx.send(Cmd::AudioReady(audio.ogg.clone(), duration_ms, seq, gain));
                }
                Err(e) => {
                    let _ = tx.send(Cmd::AudioFailed(e, seq));
                }
            }
        });
    }

    pub(super) fn play_audio(&mut self, audio: Vec<u8>, duration_ms: u32, gain: f32) {
        self.cancel_queued();
        if let Some(h) = self.audio_out.take() {
            h.stop();
        }
        let volume = self.config.volume.clamp(0.0, 1.0);
        let source_seq = self.next_source_seq();
        let handle = match AudioHandle::start(
            audio,
            gain,
            volume,
            self.speed.clone(),
            self.eq.clone(),
            source_seq,
            self.tx.clone(),
        ) {
            Ok(handle) => handle,
            Err(StartError::NoOutput) => {
                // No output device: stop instead of skipping through the whole queue.
                self.stop_at_end();
                self.shared.toast("No audio output available");
                return;
            }
            Err(StartError::BadAudio) => {
                // Unreadable file: evict it so the next try downloads it again, then skip.
                if let (Some(streams), Some(uri)) = (self.streams.as_ref(), self.current_uri()) {
                    streams.cache_evict(&uri);
                }
                self.skip_unplayable("Couldn't play this song");
                return;
            }
        };
        self.failed_in_row = 0;

        self.current_source_seq = source_seq;
        self.audio_out = Some(handle);
        self.np.position = 0;

        let dur = if duration_ms > 0 {
            duration_ms
        } else {
            self.np.track.as_ref().map(|t| t.duration_ms).unwrap_or(0)
        };
        self.audio_duration_ms = dur;

        self.np.playing = true;
        let has_track = self.np.track.is_some();
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_np_playing(true);
            s.set_np_loading(false);
            s.set_np_position(0);
            s.set_np_duration(dur as i32);
            if has_track {
                s.set_np_has_track(true);
            }
        });
        self.apply_resume_position();
        self.connect_publish();
        let track_name = self.np.track.as_ref().map(|t| t.name.as_str()).unwrap_or("?");
        log::info!("playback started — {track_name} — {dur}ms");

        if !self.tick_running {
            self.tick_running = true;
            let tx = self.tx.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    if tx.send(Cmd::AudioTick).is_err() {
                        break;
                    }
                }
            });
        }
        self.refresh_prefetch();
    }

    pub(super) fn audio_tick(&mut self) {
        if self.audio_out.is_none() {
            return;
        }
        if self.audio_out.as_ref().is_some_and(|h| h.is_done()) {
            log::info!("playback finished");
            self.handle_track_end();
            return;
        }
        self.sync_queued_gapless();
        self.maybe_enqueue_gapless();
        // A no-op while paused: the audio position doesn't move.
        self.sync_position();
        self.publish_media_state();
        self.save_playback_now_and_then();
    }
}
