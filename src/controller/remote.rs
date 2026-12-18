//! Spotify Connect and the Windows media controls.

use super::*;

impl Controller {
    pub(super) fn connect_state(&self) -> Option<Arc<crate::net::connect::ConnectState>> {
        self.api.as_ref().map(|api| api.connect_state().clone())
    }

    pub(super) fn connect_playback(&self) -> Option<LocalPlaybackState> {
        let track = self.np.track.as_ref()?;
        if !track.uri.starts_with("spotify:track:") && !track.uri.starts_with("spotify:episode:") {
            return None;
        }
        let has_handle = self.audio_out.is_some();
        let playing = has_handle && self.np.playing;
        let position_ms = self.playback_position();
        let duration_ms = if self.audio_duration_ms > 0 {
            self.audio_duration_ms
        } else {
            track.duration_ms
        };
        let position_ms = if duration_ms > 0 {
            position_ms.min(duration_ms)
        } else {
            position_ms
        };
        let next_start = self.queue_index.map(|i| i + 1).unwrap_or(0);
        let next_tracks = self
            .queue
            .iter()
            .skip(next_start)
            .take(30)
            .map(|r| r.uri.clone())
            .collect();
        Some(LocalPlaybackState {
            track_uri: track.uri.clone(),
            context_uri: self.queue_context.clone(),
            duration_ms,
            position_ms,
            playing,
            paused: has_handle && !self.np.playing,
            volume: self.config.volume.clamp(0.0, 1.0),
            shuffle: self.np.shuffle,
            repeat_context: self.np.repeat_context,
            repeat_track: self.np.repeat_track,
            track_index: self.queue_index.unwrap_or(0).min(u32::MAX as usize) as u32,
            track_instance: self.track_seq,
            next_tracks,
            active: has_handle,
        })
    }

    pub(super) fn connect_publish(&self) {
        let Some(connect) = self.connect_state() else { return };
        let Some(state) = self.connect_playback() else { return };
        if !state.active {
            return;
        }
        tokio::spawn(async move {
            if let Err(e) = connect.publish_playback(state).await {
                log::warn!("connect-state: publish: {e:#}");
            }
        });
    }

    pub(super) fn connect_deactivate(&self) {
        let Some(connect) = self.connect_state() else { return };
        tokio::spawn(async move {
            if let Err(e) = connect.deactivate().await {
                log::warn!("connect-state: deactivate: {e:#}");
            }
        });
    }

    pub(super) fn connect_volume(&self, volume: f32) {
        let Some(connect) = self.connect_state() else { return };
        if !connect.is_local_active() {
            return;
        }
        tokio::spawn(async move {
            if let Err(e) = connect.publish_volume(volume).await {
                log::warn!("connect-state: volume: {e:#}");
            }
        });
    }

    pub(super) async fn connect_delete(&mut self) {
        let Some(connect) = self.connect_state() else { return };
        match tokio::time::timeout(Duration::from_millis(1500), connect.delete_device()).await {
            Ok(Err(e)) => log::warn!("connect-state: delete: {e:#}"),
            Err(_) => log::warn!("connect-state: delete: timed out"),
            _ => {}
        }
    }

    pub(super) fn media_event(&mut self, ev: MediaControlEvent) {
        if self.queue.is_empty() && self.audio_out.is_none() {
            return;
        }
        match ev {
            MediaControlEvent::Play => {
                if self.audio_out.is_some() {
                    self.set_audio_paused(false);
                } else {
                    self.toggle_play();
                }
            }
            MediaControlEvent::Pause => self.set_audio_paused(true),
            MediaControlEvent::Toggle => self.toggle_play(),
            MediaControlEvent::Next => self.next_track(false),
            MediaControlEvent::Previous => self.prev_track(),
            MediaControlEvent::Stop => self.stop_at_end(),
            MediaControlEvent::SetPosition(pos) => {
                let ms = pos.0.as_millis().min(u32::MAX as u128) as u32;
                self.seek_audio(ms);
            }
            MediaControlEvent::SeekBy(dir, d) => {
                let delta = d.as_millis() as i64;
                let pos = match dir {
                    souvlaki::SeekDirection::Forward => self.np.position as i64 + delta,
                    souvlaki::SeekDirection::Backward => self.np.position as i64 - delta,
                };
                self.seek_audio(pos.clamp(0, u32::MAX as i64) as u32);
            }
            _ => {}
        }
    }

    /// Updates the Windows media panel's play state and position, only when the
    /// state changes or the position drifts more than 1.5 s (a seek); in between,
    /// Windows advances the time on its own.
    pub(super) fn publish_media_state(&mut self) {
        let playing = self.np.playing;
        let position = u64::from(self.np.position);
        let changed = match self.media_published {
            None => true,
            Some((was_playing, at_ms, since)) => {
                let expected = if was_playing {
                    at_ms + since.elapsed().as_millis() as u64
                } else {
                    at_ms
                };
                was_playing != playing || expected.abs_diff(position) > 1_500
            }
        };
        if !changed {
            return;
        }
        self.media_published = Some((playing, position, Instant::now()));
        let position_ms = position.min(u64::from(u32::MAX)) as u32;
        self.shared.ui(move |_| {
            MEDIA.with(|m| {
                if let Some(m) = m.borrow_mut().as_mut() {
                    m.set_playing(playing, position_ms);
                }
            });
        });
    }

    /// Tells the Windows media panel that playback stopped.
    pub(super) fn publish_media_stopped(&mut self) {
        self.media_published = None;
        self.shared.ui(|_| {
            MEDIA.with(|m| {
                if let Some(m) = m.borrow_mut().as_mut() {
                    m.set_stopped();
                }
            });
        });
    }
}
