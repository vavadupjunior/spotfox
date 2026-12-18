use anyhow::Result;
use reqwest::StatusCode;
use serde_json::Value;

use crate::net::spclient::{HttpError, SpClient};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub start_ms: i32,
    pub end_ms: i32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lyrics {
    pub synced: bool,
    pub source: String,
    pub lines: Vec<Line>,
}

pub fn track_id(uri: &str) -> Option<&str> {
    uri.strip_prefix("spotify:track:")
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

pub async fn fetch(sp: &SpClient, track_uri: &str) -> Result<Option<Lyrics>> {
    let Some(id) = track_id(track_uri) else {
        return Ok(None);
    };
    let path = format!("/color-lyrics/v2/track/{id}?format=json&vocalRemoval=false&market=from_token");
    let value = match sp.get_json(&path).await {
        Ok(value) => value,
        Err(e) if is_not_found(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(parse(&value))
}

pub fn parse(value: &Value) -> Option<Lyrics> {
    let lyrics = value.get("lyrics")?;
    let raw_lines = lyrics.get("lines")?.as_array()?;
    let sync_type = lyrics.get("syncType").and_then(Value::as_str).unwrap_or_default();
    let timed = matches!(sync_type, "LINE_SYNCED" | "SYLLABLE_SYNCED");

    let mut lines: Vec<Line> = raw_lines
        .iter()
        .map(|raw| Line {
            start_ms: if timed { parse_ms(raw.get("startTimeMs")) } else { 0 },
            end_ms: if timed { parse_ms(raw.get("endTimeMs")) } else { 0 },
            text: raw
                .get("words")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string(),
        })
        .collect();

    if lines.is_empty() || lines.iter().all(|line| line.text.is_empty()) {
        return None;
    }

    let synced = timed && lines.iter().any(|line| line.start_ms > 0);
    if synced {
        lines.sort_by_key(|line| line.start_ms);
        for i in 0..lines.len() {
            if lines[i].end_ms <= lines[i].start_ms {
                lines[i].end_ms = lines
                    .get(i + 1)
                    .map(|next| next.start_ms)
                    .filter(|&next| next > lines[i].start_ms)
                    .unwrap_or(lines[i].start_ms);
            }
        }
    }

    let source = ["providerDisplayName", "provider"]
        .iter()
        .filter_map(|key| lyrics.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("Spotify")
        .to_string();

    Some(Lyrics { synced, source, lines })
}

pub fn active_line(lines: &[Line], position_ms: u32) -> i32 {
    let position = position_ms.min(i32::MAX as u32) as i32;
    lines.partition_point(|line| line.start_ms <= position) as i32 - 1
}

fn parse_ms(value: Option<&Value>) -> i32 {
    let ms = match value {
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        _ => None,
    };
    ms.unwrap_or(0).clamp(0, i32::MAX as i64) as i32
}

fn is_not_found(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<HttpError>()
            .is_some_and(|http| http.status == StatusCode::NOT_FOUND)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_synced_lines_and_fills_end_times() {
        let value = json!({
            "lyrics": {
                "syncType": "LINE_SYNCED",
                "provider": "MusixMatch",
                "providerDisplayName": "Musixmatch",
                "lines": [
                    { "startTimeMs": "1000", "words": "first", "endTimeMs": "0" },
                    { "startTimeMs": "2500", "words": "second", "endTimeMs": "0" },
                    { "startTimeMs": "4000", "words": "third", "endTimeMs": "5200" }
                ]
            }
        });
        let lyrics = parse(&value).expect("lyrics");
        assert!(lyrics.synced);
        assert_eq!(lyrics.source, "Musixmatch");
        assert_eq!(lyrics.lines.len(), 3);
        assert_eq!(
            lyrics.lines[0],
            Line {
                start_ms: 1000,
                end_ms: 2500,
                text: "first".into()
            }
        );
        assert_eq!(
            lyrics.lines[1],
            Line {
                start_ms: 2500,
                end_ms: 4000,
                text: "second".into()
            }
        );
        assert_eq!(
            lyrics.lines[2],
            Line {
                start_ms: 4000,
                end_ms: 5200,
                text: "third".into()
            }
        );
    }

    #[test]
    fn parses_unsynced_lines() {
        let value = json!({
            "lyrics": {
                "syncType": "UNSYNCED",
                "provider": "MusixMatch",
                "lines": [
                    { "startTimeMs": "0", "words": "first" },
                    { "startTimeMs": "0", "words": "second" }
                ]
            }
        });
        let lyrics = parse(&value).expect("lyrics");
        assert!(!lyrics.synced);
        assert_eq!(lyrics.source, "MusixMatch");
        assert_eq!(lyrics.lines[0].start_ms, 0);
        assert_eq!(lyrics.lines[1].text, "second");
    }

    #[test]
    fn rejects_empty_or_missing_lyrics() {
        assert!(parse(&json!({})).is_none());
        assert!(parse(&json!({ "lyrics": { "lines": [] } })).is_none());
        assert!(parse(&json!({ "lyrics": { "lines": [{ "words": "  " }] } })).is_none());
    }

    #[test]
    fn finds_active_line() {
        let lines = vec![
            Line {
                start_ms: 1000,
                end_ms: 2000,
                text: "a".into(),
            },
            Line {
                start_ms: 2000,
                end_ms: 3000,
                text: "b".into(),
            },
            Line {
                start_ms: 3000,
                end_ms: 3000,
                text: "c".into(),
            },
        ];
        assert_eq!(active_line(&lines, 0), -1);
        assert_eq!(active_line(&lines, 999), -1);
        assert_eq!(active_line(&lines, 1000), 0);
        assert_eq!(active_line(&lines, 2999), 1);
        assert_eq!(active_line(&lines, 3000), 2);
        assert_eq!(active_line(&lines, 60_000), 2);
    }

    #[test]
    fn extracts_track_ids_only() {
        assert_eq!(
            track_id("spotify:track:69kOkLUCkxIZYexIgSG8rq"),
            Some("69kOkLUCkxIZYexIgSG8rq")
        );
        assert_eq!(track_id("spotify:album:69kOkLUCkxIZYexIgSG8rq"), None);
        assert_eq!(track_id("spotify:track:"), None);
        assert_eq!(track_id("spotify:track:../../evil"), None);
    }
}
