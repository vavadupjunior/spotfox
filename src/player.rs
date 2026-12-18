//! Shared types for audio playback.

#[derive(Debug, Clone)]
pub struct TrackInfo {
    pub uri: String,
    pub name: String,
    pub artists: String,
    pub artist_id: String,
    pub album: String,
    pub cover_url: String,
    pub duration_ms: u32,
}
