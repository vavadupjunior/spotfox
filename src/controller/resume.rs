//! Resume: the queue, current song and position are saved while listening and
//! restored (paused) at the next launch; Play continues from that position.

use super::*;

/// Longer queues are saved as a window around the current song.
const MAX_SAVED_ROWS: usize = 500;
/// Save interval while playing: a crash loses at most this much position.
const SAVE_EVERY: Duration = Duration::from_secs(15);
const FILE_VERSION: u8 = 1;

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct SavedPlayback {
    version: u8,
    context: String,
    queue: Vec<Row>,
    /// The unshuffled queue, restored when shuffle is turned off.
    origin: Vec<Row>,
    index: usize,
    position_ms: u32,
    shuffle: bool,
    repeat_context: bool,
    repeat_track: bool,
}

fn playback_file() -> std::path::PathBuf {
    paths().config_dir.join("playback.json")
}

/// At most `max` rows of `rows` around `index`, and where `index` lands in them.
pub(super) fn window(rows: &[Row], index: usize, max: usize) -> (Vec<Row>, usize) {
    if rows.len() <= max {
        return (rows.to_vec(), index);
    }
    let start = index.saturating_sub(max / 2).min(rows.len() - max);
    (rows[start..start + max].to_vec(), index - start)
}

impl Controller {
    /// Saves the queue and the position in the current song.
    pub(super) fn save_playback(&mut self) {
        self.playback_saved = Instant::now();
        let Some(index) = self.queue_index.filter(|&i| i < self.queue.len()) else {
            return;
        };
        let (queue, index) = window(&self.queue, index, MAX_SAVED_ROWS);
        let uri = &queue[index].uri;
        let origin_at = self.queue_origin.iter().position(|r| &r.uri == uri).unwrap_or(0);
        let (origin, _) = window(&self.queue_origin, origin_at, MAX_SAVED_ROWS);
        let saved = SavedPlayback {
            version: FILE_VERSION,
            context: self.queue_context.clone(),
            queue,
            origin,
            index,
            position_ms: self.np.position,
            shuffle: self.np.shuffle,
            repeat_context: self.np.repeat_context,
            repeat_track: self.np.repeat_track,
        };
        match serde_json::to_vec(&saved) {
            Ok(data) => {
                if let Err(e) = crate::config::write_atomic(&playback_file(), &data) {
                    log::warn!("saving the playback state: {e}");
                }
            }
            Err(e) => log::warn!("saving the playback state: {e}"),
        }
    }

    /// While playing, saves every `SAVE_EVERY`.
    pub(super) fn save_playback_now_and_then(&mut self) {
        if self.np.playing && self.playback_saved.elapsed() >= SAVE_EVERY {
            self.save_playback();
        }
    }

    /// On sign-out, so the next account starts with an empty player.
    pub(super) fn forget_playback(&mut self) {
        self.resume_at = None;
        let _ = std::fs::remove_file(playback_file());
    }

    /// At startup: puts the last song back in the player, paused at its position.
    pub(super) fn restore_playback(&mut self) {
        // Only into an idle player: a session reopened after a network error
        // must not replace what is playing.
        if self.audio_out.is_some() || !self.queue.is_empty() {
            return;
        }
        let Ok(data) = std::fs::read(playback_file()) else {
            return;
        };
        let saved = match serde_json::from_slice::<SavedPlayback>(&data) {
            Ok(s) if s.version == FILE_VERSION && s.index < s.queue.len() => s,
            Ok(_) => return,
            Err(e) => {
                log::warn!("playback state unreadable, ignored: {e}");
                return;
            }
        };
        let row = saved.queue[saved.index].clone();
        let duration_ms = row.duration_ms.min(u32::MAX as u64) as u32;
        // Within 3 s of the end, start the song over instead.
        let position = if saved.position_ms + 3_000 >= duration_ms {
            0
        } else {
            saved.position_ms
        };
        log::info!("resuming {} - {} at {} s", row.artists, row.title, position / 1000);

        self.queue_origin = if saved.origin.is_empty() {
            saved.queue.clone()
        } else {
            saved.origin
        };
        self.queue = saved.queue;
        self.queue_index = Some(saved.index);
        self.queue_context = saved.context.clone();
        self.np.shuffle = saved.shuffle;
        self.np.repeat_context = saved.repeat_context;
        self.np.repeat_track = saved.repeat_track;
        self.resume_at = Some((row.uri.clone(), position));

        self.on_track(TrackInfo {
            uri: row.uri.clone(),
            name: row.title.clone(),
            artists: row.artists.clone(),
            artist_id: row.artist_id.clone(),
            album: row.album.clone(),
            cover_url: row.cover_url.clone(),
            duration_ms,
        });
        self.np.playing = false;
        self.np.position = position;
        self.audio_duration_ms = duration_ms;
        self.start_track_lyrics(&row.uri);
        self.render_queue(None);

        let (shuffle, context) = (saved.shuffle, saved.context);
        let repeat = if saved.repeat_track {
            2
        } else if saved.repeat_context {
            1
        } else {
            0
        };
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_np_has_track(true);
            s.set_np_playing(false);
            s.set_np_loading(false);
            s.set_np_position(position as i32);
            s.set_np_duration(duration_ms as i32);
            s.set_np_context_uri(context.into());
            s.set_np_shuffle(shuffle);
            s.set_np_repeat(repeat);
        });
    }

    /// Start position for a song: the saved one if it is the song restored at
    /// startup, else 0 (and the saved position is dropped).
    pub(super) fn start_position_for(&mut self, uri: &str) -> u32 {
        match &self.resume_at {
            Some((saved, ms)) if saved == uri => *ms,
            Some(_) => {
                self.resume_at = None;
                0
            }
            None => 0,
        }
    }

    /// Once the restored song is actually playing, seeks to its saved position.
    pub(super) fn apply_resume_position(&mut self) {
        let Some((uri, ms)) = self.resume_at.take() else { return };
        if ms > 0 && self.current_uri().as_deref() == Some(uri.as_str()) {
            self.seek_audio(ms);
        }
    }
}
