//! Matches the same recording across album editions (reissues, market releases)
//! that use different track ids, so a song liked on one edition shows as liked
//! on the others. Matching uses the ISRC remembered from decoded track metadata.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

static ISRC_BY_URI: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Remembers the ISRC of a track (ignored when empty).
pub fn note(uri: &str, isrc: &str) {
    if uri.is_empty() || isrc.is_empty() {
        return;
    }
    if let Ok(mut map) = ISRC_BY_URI.lock() {
        map.insert(uri.to_string(), isrc.to_ascii_uppercase());
    }
}

/// Whether the ISRC of `uri` is already known.
pub fn known(uri: &str) -> bool {
    ISRC_BY_URI.lock().map(|m| m.contains_key(uri)).unwrap_or(false)
}

/// The first of `candidates` that is the same recording as `uri` (same ISRC),
/// other than `uri` itself.
pub fn find<'a>(uri: &str, candidates: impl IntoIterator<Item = &'a String>) -> Option<&'a String> {
    let map = ISRC_BY_URI.lock().ok()?;
    let isrc = map.get(uri)?;
    candidates
        .into_iter()
        .find(|c| c.as_str() != uri && map.get(c.as_str()) == Some(isrc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_editions_of_an_album_are_the_same_song() {
        note("spotify:track:editionA", "QZAB71900083");
        note("spotify:track:editionB", "qzab71900083");
        note("spotify:track:other", "USUM70000001");
        let liked = vec!["spotify:track:other".to_string(), "spotify:track:editionA".to_string()];
        assert_eq!(
            find("spotify:track:editionB", &liked).map(String::as_str),
            Some("spotify:track:editionA")
        );
        assert_eq!(find("spotify:track:unknown", &liked), None);
        assert!(known("spotify:track:editionB"));
    }
}
