//! Synced lyrics: loading them and following the song.

use super::*;

impl Controller {
    pub(super) fn seek_lyric(&mut self, ms: u32) {
        self.seek_audio_inner(ms, true);
    }

    pub(super) fn lyrics_loaded(
        &mut self,
        uri: String,
        seq: u64,
        result: Result<Option<crate::lyrics::Lyrics>, String>,
    ) {
        if seq != self.lyrics_seq || uri != self.lyrics_uri {
            return;
        }
        self.lyrics_loading = false;
        match result {
            Ok(found) => {
                if let Some(lyrics) = &found {
                    log::info!(
                        "lyrics: {} lines ({}) for {uri}",
                        lyrics.lines.len(),
                        if lyrics.synced { "synced" } else { "unsynced" }
                    );
                }
                self.lyrics_cache.insert(uri, found.clone());
                self.current_lyrics = found;
            }
            Err(e) => {
                log::warn!("lyrics: {uri}: {e}");
                self.current_lyrics = None;
            }
        }
        self.sync_lyrics_ui();
    }

    pub(super) fn start_track_lyrics(&mut self, uri: &str) {
        self.lyrics_active = -1;
        if self.lyrics_uri == uri && self.current_lyrics.is_some() {
            let active = self.compute_lyrics_active();
            self.lyrics_active = active;
            self.shared
                .ui(move |app| app.global::<AppState>().set_lyrics_active(active));
            return;
        }
        if self.lyrics_uri == uri && self.lyrics_loading {
            self.shared.ui(|app| app.global::<AppState>().set_lyrics_active(-1));
            return;
        }
        if crate::lyrics::track_id(uri).is_none() {
            self.lyrics_seq += 1;
            self.lyrics_uri = uri.to_string();
            self.current_lyrics = None;
            self.lyrics_loading = false;
            self.sync_lyrics_ui();
            return;
        }
        if let Some(cached) = self.lyrics_cache.get(uri).cloned() {
            self.lyrics_seq += 1;
            self.lyrics_uri = uri.to_string();
            self.current_lyrics = cached;
            self.lyrics_loading = false;
            self.sync_lyrics_ui();
            return;
        }
        let Some(sp) = self.streams.as_ref().map(|streams| streams.sp().clone()) else {
            self.lyrics_seq += 1;
            self.lyrics_uri = uri.to_string();
            self.current_lyrics = None;
            self.lyrics_loading = false;
            self.sync_lyrics_ui();
            return;
        };
        self.lyrics_seq += 1;
        let seq = self.lyrics_seq;
        let uri_owned = uri.to_string();
        self.lyrics_uri = uri_owned.clone();
        self.current_lyrics = None;
        self.lyrics_loading = true;
        self.sync_lyrics_ui();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = crate::lyrics::fetch(&sp, &uri_owned)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Cmd::LyricsLoaded {
                uri: uri_owned,
                seq,
                result,
            });
        });
    }

    pub(super) fn sync_lyrics_ui(&mut self) {
        let loading = self.lyrics_loading;
        let lyrics = if loading { None } else { self.current_lyrics.clone() };
        let active = if loading { -1 } else { self.compute_lyrics_active() };
        self.lyrics_active = active;
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_lyrics_loading(loading);
            s.set_lyrics_active(active);
            match lyrics {
                Some(lyrics) => {
                    let lines: Vec<crate::LyricLine> = lyrics
                        .lines
                        .iter()
                        .map(|line| crate::LyricLine {
                            text: line.text.as_str().into(),
                            start_ms: line.start_ms,
                            end_ms: line.end_ms,
                        })
                        .collect();
                    s.set_lyrics_available(true);
                    s.set_lyrics_synced(lyrics.synced);
                    s.set_lyrics_source(lyrics.source.as_str().into());
                    s.set_lyrics_lines(ModelRc::new(VecModel::from(lines)));
                }
                None => {
                    s.set_lyrics_available(false);
                    s.set_lyrics_synced(false);
                    s.set_lyrics_source(SharedString::new());
                    s.set_lyrics_lines(ModelRc::default());
                }
            }
        });
    }

    pub(super) fn compute_lyrics_active(&self) -> i32 {
        match &self.current_lyrics {
            Some(lyrics) if lyrics.synced => crate::lyrics::active_line(&lyrics.lines, self.np.position),
            _ => -1,
        }
    }

    pub(super) fn update_lyrics_active(&mut self) {
        if !self.current_lyrics.as_ref().is_some_and(|lyrics| lyrics.synced) {
            return;
        }
        let active = self.compute_lyrics_active();
        if active != self.lyrics_active {
            self.lyrics_active = active;
            self.shared
                .ui(move |app| app.global::<AppState>().set_lyrics_active(active));
        }
    }

    pub(super) fn reset_lyrics(&mut self, close_panel: bool) {
        self.lyrics_seq += 1;
        self.lyrics_uri.clear();
        self.current_lyrics = None;
        self.lyrics_loading = false;
        self.lyrics_active = -1;
        self.sync_lyrics_ui();
        if close_panel {
            self.shared.ui(|app| app.global::<AppState>().set_lyrics_open(false));
        }
    }
}
