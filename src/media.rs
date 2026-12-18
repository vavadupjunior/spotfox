//! The system's media controls: media keys and the player widget (Windows'
//! volume overlay, macOS Now Playing, MPRIS on Linux).

use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::time::Duration;

pub struct Media {
    controls: Option<MediaControls>,
}

impl Media {
    /// `hwnd`: handle of the main window (required on Windows, unused elsewhere).
    pub fn new(hwnd: Option<*mut std::ffi::c_void>, on_event: impl Fn(MediaControlEvent) + Send + 'static) -> Self {
        let config = PlatformConfig {
            display_name: crate::config::APP_NAME,
            dbus_name: "spotfox",
            hwnd,
        };
        let controls = match MediaControls::new(config) {
            Ok(mut c) => match c.attach(on_event) {
                Ok(()) => Some(c),
                Err(e) => {
                    log::warn!("media controls: {e:?}");
                    None
                }
            },
            Err(e) => {
                log::warn!("media controls unavailable: {e:?}");
                None
            }
        };
        Self { controls }
    }

    pub fn set_metadata(&mut self, title: &str, artist: &str, album: &str, cover_url: &str, duration_ms: u32) {
        if let Some(c) = &mut self.controls {
            let _ = c.set_metadata(MediaMetadata {
                title: Some(title),
                artist: Some(artist),
                album: Some(album),
                cover_url: (!cover_url.is_empty()).then_some(cover_url),
                duration: Some(Duration::from_millis(duration_ms as u64)),
            });
        }
    }

    pub fn set_playing(&mut self, playing: bool, position_ms: u32) {
        if let Some(c) = &mut self.controls {
            let progress = Some(MediaPosition(Duration::from_millis(position_ms as u64)));
            let _ = c.set_playback(if playing {
                MediaPlayback::Playing { progress }
            } else {
                MediaPlayback::Paused { progress }
            });
        }
    }

    pub fn set_stopped(&mut self) {
        if let Some(c) = &mut self.controls {
            let _ = c.set_playback(MediaPlayback::Stopped);
        }
    }
}
