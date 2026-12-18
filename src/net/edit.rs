//! Library writes: `playlist/v2` creation and `ListChanges` (add, remove, move,
//! attributes) on playlists and the rootlist; `socialgraph` follow/followed users.
//! Field numbers follow `spotify.playlist4.proto` and `spotify.socialgraph.*`.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use reqwest::{Method, StatusCode};

use super::library::encode_path;
use super::pb::{Msg, Writer};
use super::spclient::{HttpError, Request, SpClient};

/// `Op.Kind` (playlist4).
const OP_ADD: u64 = 2;
const OP_REM: u64 = 3;
const OP_MOV: u64 = 4;
const OP_UPDATE_LIST_ATTRIBUTES: u64 = 6;

/// `ListAttributeKind`: attribute to clear (`no_value`).
const LIST_DESCRIPTION: u64 = 2;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// One operation of a playlist4 `Delta`.
#[derive(Debug, Clone)]
pub enum Op {
    /// Append to the end of the list.
    AddLast(Vec<String>),
    /// Insert at a position (0 = at the top).
    AddAt(u32, Vec<String>),
    /// Remove `uris.len()` items starting at `index`; the server checks
    /// that the URIs match.
    Remove(u32, Vec<String>),
    /// Move `length` items from `from` to `to` (indices from before the removal).
    Move { from: u32, length: u32, to: u32 },
    /// Name and/or description; an empty description is cleared.
    Attributes {
        name: Option<String>,
        description: Option<String>,
    },
}

fn item(uri: &str, timestamp: i64) -> Writer {
    let mut attrs = Writer::new();
    attrs.int(2, timestamp);
    let mut w = Writer::new();
    w.string(1, uri).message(2, &attrs);
    w
}

fn encode_op(op: &Op, now: i64) -> Writer {
    let mut w = Writer::new();
    match op {
        Op::AddLast(uris) | Op::AddAt(_, uris) => {
            let mut add = Writer::new();
            if let Op::AddAt(index, _) = op {
                add.int(1, *index as i64);
            }
            for uri in uris {
                add.message(2, &item(uri, now));
            }
            if matches!(op, Op::AddLast(_)) {
                add.boolean(4, true);
            }
            w.varint(1, OP_ADD).message(2, &add);
        }
        Op::Remove(index, uris) => {
            let mut rem = Writer::new();
            rem.int(1, *index as i64).int(2, uris.len() as i64);
            for uri in uris {
                let mut it = Writer::new();
                it.string(1, uri);
                rem.message(3, &it);
            }
            w.varint(1, OP_REM).message(3, &rem);
        }
        Op::Move { from, length, to } => {
            let mut mov = Writer::new();
            mov.int(1, *from as i64).int(2, *length as i64).int(3, *to as i64);
            w.varint(1, OP_MOV).message(4, &mov);
        }
        Op::Attributes { name, description } => {
            let mut values = Writer::new();
            let mut state = Writer::new();
            if let Some(n) = name {
                values.string(1, n);
            }
            match description.as_deref() {
                Some("") => {
                    state.varint(2, LIST_DESCRIPTION);
                }
                Some(d) => {
                    values.string(2, d);
                }
                None => {}
            }
            let mut partial = Writer::new();
            partial.message(1, &values);
            partial.extend_raw(&state);
            let mut update = Writer::new();
            update.message(1, &partial);
            w.varint(1, OP_UPDATE_LIST_ATTRIBUTES).message(6, &update);
        }
    }
    w
}

fn change_info(username: &str, now: i64) -> Writer {
    let mut info = Writer::new();
    info.string(1, username).int(2, now);
    info
}

/// `ListChanges`: a single `Delta` carrying all the operations.
fn list_changes(base_revision: &[u8], ops: &[Op], username: &str) -> Vec<u8> {
    let now = now_ms();
    let mut delta = Writer::new();
    for op in ops {
        delta.message(2, &encode_op(op, now));
    }
    delta.message(4, &change_info(username, now));
    let mut changes = Writer::new();
    if !base_revision.is_empty() {
        changes.bytes(1, base_revision);
    }
    changes.message(2, &delta).boolean(3, true);
    changes.finish()
}

fn rootlist_path(username: &str) -> String {
    format!("/playlist/v2/user/{}/rootlist", encode_path(username))
}

fn playlist_path(id: &str) -> String {
    format!("/playlist/v2/playlist/{id}")
}

/// Current revision of a list (`SelectedListContent.revision`).
async fn revision(sp: &SpClient, list_path: &str) -> Result<Vec<u8>> {
    let body = sp
        .get_protobuf(&format!("{list_path}?decorate=revision&from=0&length=0"))
        .await?;
    Ok(Msg::new(&body).bytes(1).to_vec())
}

fn is_conflict(e: &anyhow::Error) -> bool {
    e.downcast_ref::<HttpError>()
        .is_some_and(|h| matches!(h.status, StatusCode::CONFLICT | StatusCode::PRECONDITION_FAILED))
}

/// Applies operations to a list (`.../changes`) on top of its latest revision.
/// A revision conflict (concurrent modification) is retried once.
async fn apply(sp: &SpClient, list_path: &str, username: &str, ops: &[Op]) -> Result<()> {
    for attempt in 0..2 {
        let base = revision(sp, list_path).await?;
        let body = list_changes(&base, ops, username);
        match sp.post_protobuf(&format!("{list_path}/changes"), body).await {
            Ok(_) => return Ok(()),
            Err(e) if attempt == 0 && is_conflict(&e) => continue,
            Err(e) => return Err(e),
        }
    }
    bail!("persistent revision conflict on {list_path}")
}

/// Changes the contents or attributes of a playlist.
pub async fn playlist_changes(sp: &SpClient, username: &str, id: &str, ops: &[Op]) -> Result<()> {
    apply(sp, &playlist_path(id), username, ops).await
}

/// Changes the rootlist (the library's playlists).
pub async fn rootlist_changes(sp: &SpClient, username: &str, ops: &[Op]) -> Result<()> {
    apply(sp, &rootlist_path(username), username, ops).await
}

/// Rootlist URIs, in order (folders included).
pub async fn rootlist_uris(sp: &SpClient, username: &str) -> Result<Vec<String>> {
    list_uris(sp, &rootlist_path(username)).await
}

/// A playlist's URIs, in order (including local files and unavailable tracks).
pub async fn playlist_uris(sp: &SpClient, id: &str) -> Result<Vec<String>> {
    list_uris(sp, &playlist_path(id)).await
}

async fn list_uris(sp: &SpClient, list_path: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    loop {
        let body = sp
            .get_protobuf(&format!("{list_path}?decorate=length&from={}&length=500", out.len()))
            .await?;
        let list = Msg::new(&body);
        let contents = list.message(5);
        let before = out.len();
        out.extend(contents.messages(3).map(|i| i.string(1)));
        if out.len() == before || out.len() >= list.uint(2) as usize || out.len() >= 20_000 {
            break;
        }
    }
    Ok(out)
}

/// Creates a playlist (`POST /playlist/v2/playlist`) and returns its URI.
/// As in the desktop client, the caller then adds it to the rootlist.
pub async fn create_playlist(sp: &SpClient, username: &str, name: &str, description: &str) -> Result<String> {
    let mut attrs = Writer::new();
    attrs.string(1, name).string_opt(2, description);
    let mut req = Writer::new();
    req.message(2, &attrs).message(4, &change_info(username, now_ms()));
    let body = sp.post_protobuf("/playlist/v2/playlist", req.finish()).await?;
    let uri = Msg::new(&body).string(1);
    let id = match uri.strip_prefix("spotify:playlist:") {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => bail!("playlist creation: response has no URI"),
    };
    // The creation endpoint sometimes ignores the initial attributes, so we
    // apply the name and description through an attributes delta, like editing does.
    let op = Op::Attributes {
        name: Some(name.trim().to_string()),
        description: Some(description.trim().to_string()),
    };
    playlist_changes(sp, username, &id, &[op]).await?;
    Ok(uri)
}

/// Removes every occurrence of `uris` from a playlist, by index (from the end
/// to the start so the indices stay valid within the same delta).
pub async fn remove_from_playlist(sp: &SpClient, username: &str, id: &str, uris: &[String]) -> Result<usize> {
    let current = playlist_uris(sp, id).await?;
    let mut ops: Vec<Op> = current
        .iter()
        .enumerate()
        .filter(|(_, u)| uris.contains(u))
        .map(|(i, u)| Op::Remove(i as u32, vec![u.clone()]))
        .collect();
    ops.reverse();
    if ops.is_empty() {
        return Ok(0);
    }
    playlist_changes(sp, username, id, &ops).await?;
    Ok(ops.len())
}

// socialgraph

/// Follows or unfollows users (`SocialGraphRequest.target_uris`).
pub async fn set_following_users(sp: &SpClient, user_uris: &[String], follow: bool) -> Result<()> {
    let mut req = Writer::new();
    for uri in user_uris {
        req.string(1, uri);
    }
    sp.send(Request {
        method: if follow { Method::POST } else { Method::DELETE },
        url: sp.url("/socialgraph/v2/following"),
        body: Some(req.finish()),
        content_type: "application/x-protobuf",
        accept: "application/x-protobuf",
        headers: vec![],
    })
    .await?;
    Ok(())
}

/// Usernames of followed users (`GetRelationsUsernameResponse`).
pub async fn following_users(sp: &SpClient, username: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut token = String::new();
    loop {
        let mut path = format!("/socialgraph/v4/{}/is-following?limit=1000", encode_path(username));
        if !token.is_empty() {
            path.push_str(&format!("&page_token={}", encode_path(&token)));
        }
        let body = sp.get_protobuf(&path).await?;
        let page = Msg::new(&body);
        out.extend(page.messages(1).map(|u| u.string(1)));
        token = page.string(2);
        if token.is_empty() || out.len() >= 10_000 {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_changes_layout() {
        let ops = [
            Op::AddLast(vec!["spotify:track:a".into()]),
            Op::Remove(3, vec!["spotify:track:b".into()]),
            Op::Attributes {
                name: Some("N".into()),
                description: Some(String::new()),
            },
        ];
        let raw = list_changes(b"rev", &ops, "me");
        let m = Msg::new(&raw);
        assert_eq!(m.bytes(1), b"rev");
        assert!(m.boolean(3));
        let delta = m.message(2);
        let decoded: Vec<Msg> = delta.messages(2).collect();
        assert_eq!(decoded.len(), 3);
        assert_eq!(decoded[0].uint(1), OP_ADD);
        assert!(decoded[0].message(2).boolean(4));
        assert_eq!(decoded[0].message(2).message(2).string(1), "spotify:track:a");
        assert_eq!(decoded[1].uint(1), OP_REM);
        let rem = decoded[1].message(3);
        assert_eq!((rem.uint(1), rem.uint(2)), (3, 1));
        assert_eq!(rem.message(3).string(1), "spotify:track:b");
        assert_eq!(decoded[2].uint(1), OP_UPDATE_LIST_ATTRIBUTES);
        let partial = decoded[2].message(6).message(1);
        assert_eq!(partial.message(1).string(1), "N");
        assert_eq!(partial.uint(2), LIST_DESCRIPTION);
        assert_eq!(delta.message(4).string(1), "me");
    }

    #[test]
    fn add_at_zero_is_explicit() {
        let w = encode_op(&Op::AddAt(0, vec!["spotify:playlist:x".into()]), 1);
        let raw = w.finish();
        let add = Msg::new(&raw).message(2);
        assert!(add.has(1));
        assert_eq!(add.uint(1), 0);
        assert!(!add.has(4));
    }
}
