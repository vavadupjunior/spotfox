//! Library edits: likes, saves, follows and playlists.

use super::*;

impl Controller {
    pub(super) fn toggle_like(&mut self) {
        let Some(mut track) = self.np.track.clone() else { return };
        let Some(api) = self.api.clone() else { return };
        // If another edition of the song is the liked one, unlike that copy.
        let copy = self.shared.liked_copy(&track.uri);
        let target = copy.is_none();
        if let Some(copy) = copy {
            track.uri = copy;
        }
        self.np.liked = target;
        let shared = self.shared.clone();
        shared.ui(move |app| app.global::<AppState>().set_np_liked(target));
        shared.set_liked_local(&track.uri, target);
        if target {
            shared.invalidate_collection(LIKED_KEY);
        } else {
            shared.remove_liked_cache_row(&track.uri);
        }
        tokio::spawn(async move {
            match api.set_saved(&track.uri, target).await {
                Ok(()) => {
                    shared.ui(move |app| {
                        let s = app.global::<AppState>();
                        s.set_liked_count((s.get_liked_count() + if target { 1 } else { -1 }).max(0));
                        show_toast(
                            app,
                            if target {
                                "Added to Liked Songs"
                            } else {
                                "Removed from Liked Songs"
                            },
                        );
                    });
                }
                Err(e) => {
                    log::warn!("like: {e:#}");
                    shared.set_liked_local(&track.uri, !target);
                    shared.ui(move |app| {
                        app.global::<AppState>().set_np_liked(!target);
                        show_toast(app, "Can't do that right now");
                    });
                }
            }
        });
    }

    pub(super) fn like_uri(&mut self, uri: String) {
        let Some(api) = self.api.clone() else { return };
        let shared = self.shared.clone();
        let is_current = self.np.track.as_ref().map(|t| t.uri == uri).unwrap_or(false);
        if is_current {
            return self.toggle_like();
        }
        // If another edition is liked, unlike acts on that copy and like
        // doesn't add the song twice.
        let copy = shared.liked_copy(&uri);
        let saved = copy.is_some();
        let uri = copy.unwrap_or(uri);
        // Optimistic update, rolled back if the server refuses.
        shared.set_liked_local(&uri, !saved);
        if saved {
            shared.remove_liked_cache_row(&uri);
        } else {
            shared.invalidate_collection(LIKED_KEY);
        }
        tokio::spawn(async move {
            match api.set_saved(&uri, !saved).await {
                Ok(()) => shared.ui(move |app| {
                    let s = app.global::<AppState>();
                    s.set_liked_count((s.get_liked_count() + if saved { -1 } else { 1 }).max(0));
                    show_toast(
                        app,
                        if saved {
                            "Removed from Liked Songs"
                        } else {
                            "Added to Liked Songs"
                        },
                    );
                }),
                Err(e) => {
                    log::warn!("like {uri}: {e:#}");
                    shared.set_liked_local(&uri, saved);
                    shared.toast("Can't do that right now");
                }
            }
        });
    }

    // Library writes

    /// Adds the album or playlist on screen to the library, or removes it.
    /// The button flips at once and is reverted if the request fails.
    pub(super) fn toggle_coll_saved(&self) {
        let Some(api) = self.api.clone() else { return };
        let route = self.current.clone();
        let cache_key = match &route {
            Route::Album(id) => album_key(id),
            Route::Playlist(id) => playlist_key(id),
            _ => return,
        };
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        let epoch = shared.current_gen();
        // Apply the opposite of what the button shows, never "flip the server
        // state": a button showing stale state must not remove something by surprise.
        let (want_tx, want_rx) = tokio::sync::oneshot::channel::<bool>();
        shared.ui_if(epoch, move |app| {
            let s = app.global::<AppState>();
            let want = !s.get_coll_saved();
            s.set_coll_saved(want);
            let _ = want_tx.send(want);
        });
        tokio::spawn(async move {
            let Ok(want) = want_rx.await else { return };
            let result = match &route {
                Route::Album(id) => {
                    let uri = format!("spotify:album:{id}");
                    api.set_albums_saved(&[&uri], want).await.map(|()| want)
                }
                Route::Playlist(id) => {
                    if want {
                        api.follow_playlist(id).await.map(|()| true)
                    } else {
                        api.unfollow_playlist(id).await.map(|()| false)
                    }
                }
                _ => return,
            };
            match result {
                Ok(saved) => {
                    shared.invalidate_collection(&cache_key);
                    shared.update_collection(&cache_key, |snapshot| snapshot.saved = saved);
                    shared.ui_if(epoch, move |app| app.global::<AppState>().set_coll_saved(saved));
                    shared.toast(if saved {
                        "Saved to Your Library"
                    } else {
                        "Removed from Your Library"
                    });
                    let _ = tx.send(Cmd::LibraryChanged);
                }
                Err(e) => {
                    log::warn!("library save: {e:#}");
                    shared.ui_if(epoch, move |app| app.global::<AppState>().set_coll_saved(!want));
                    shared.toast("Can't do that right now");
                }
            }
        });
    }

    pub(super) fn toggle_follow_artist(&self) {
        let Some(api) = self.api.clone() else { return };
        let Route::Artist(id) = self.current.clone() else {
            return;
        };
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        let epoch = shared.current_gen();
        shared.ui_if(epoch, |app| {
            let s = app.global::<AppState>();
            s.set_artist_following(!s.get_artist_following());
        });
        tokio::spawn(async move {
            let uri = format!("spotify:artist:{id}");
            let result = match api.is_following_artist(&uri).await {
                Ok(following) => api
                    .set_following_artists(&[&uri], !following)
                    .await
                    .map(|()| !following),
                Err(e) => Err(e),
            };
            match result {
                Ok(following) => {
                    {
                        // Update the UI only if the artist page still shows this artist.
                        let mut cache = shared.artist_cache.lock();
                        cache.set_following(&id, following);
                        if cache.on_screen.as_deref() == Some(id.as_str()) {
                            shared.ui(move |app| app.global::<AppState>().set_artist_following(following));
                        }
                    }
                    let _ = tx.send(Cmd::LibraryChanged);
                }
                Err(e) => {
                    log::warn!("follow artist: {e:#}");
                    shared.ui_if(epoch, |app| {
                        let s = app.global::<AppState>();
                        s.set_artist_following(!s.get_artist_following());
                    });
                    shared.toast("Can't do that right now");
                }
            }
        });
    }

    /// Creates a playlist with the name and description entered in the dialog
    /// ("My Playlist #N" if the name is empty). Given a track, it is added to
    /// it; otherwise the playlist opens.
    pub(super) fn create_playlist(&self, name: String, description: String, track_uri: String) {
        let Some(api) = self.api.clone() else { return };
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        let mut name = name.trim().to_string();
        if name.is_empty() {
            name = format!("My Playlist #{}", shared.library.lock().owned.len() + 1);
        }
        let description = description.trim().to_string();
        shared.ui(|app| app.global::<AppState>().set_dialog(SharedString::new()));
        tokio::spawn(async move {
            match api.create_playlist(&name, &description).await {
                Ok(p) => {
                    if track_uri.is_empty() {
                        let _ = tx.send(Cmd::Navigate("playlist".into(), p.id.clone(), 0.0));
                        shared.toast(format!("Created {name}"));
                    } else {
                        match api.add_to_playlist(&p.id, &[&track_uri]).await {
                            Ok(()) => shared.toast(format!("Added to {name}")),
                            Err(e) => {
                                log::warn!("add to new playlist: {e:#}");
                                shared.toast(format!("Created {name}, but couldn't add the song"));
                            }
                        }
                    }
                    let _ = tx.send(Cmd::LibraryChanged);
                }
                Err(e) => {
                    log::warn!("create playlist: {e:#}");
                    shared.toast("Couldn't create the playlist");
                }
            }
        });
    }

    pub(super) fn save_playlist_details(&self, id: String, name: String, description: String) {
        let Some(api) = self.api.clone() else { return };
        let name = name.trim().to_string();
        let description = description.trim().to_string();
        if id.is_empty() {
            return;
        }
        if name.is_empty() {
            self.shared.toast("A playlist needs a name");
            return;
        }
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        let on_page = self.current == Route::Playlist(id.clone());
        {
            let (name, description) = (name.clone(), description.clone());
            shared.ui(move |app| {
                let s = app.global::<AppState>();
                s.set_dialog(SharedString::new());
                if on_page {
                    s.set_coll_title(name.into());
                    s.set_coll_subtitle(description.as_str().into());
                    s.set_coll_description(description.into());
                }
            });
        }
        // Send an empty description only if the original was known: a page whose
        // details never loaded must not wipe it.
        let known = self.shared.collection_cache.lock().lookup(&playlist_key(&id)).is_some();
        let description_arg = (!description.is_empty() || known).then(|| description.clone());
        tokio::spawn(async move {
            match api.edit_playlist(&id, Some(&name), description_arg.as_deref()).await {
                Ok(()) => {
                    let key = playlist_key(&id);
                    shared.invalidate_collection(&key);
                    shared.update_collection(&key, |snapshot| {
                        snapshot.title = name.clone();
                        snapshot.subtitle = description.clone();
                        snapshot.description = description.clone();
                    });
                    let _ = tx.send(Cmd::LibraryChanged);
                }
                Err(e) => {
                    log::warn!("edit playlist: {e:#}");
                    shared.toast("Couldn't save your changes");
                    let _ = tx.send(Cmd::RefreshPlaylist(id));
                }
            }
        });
    }

    /// Deletes the playlist on screen (it leaves the library, as in the official client).
    pub(super) fn delete_playlist(&self, id: String) {
        let Some(api) = self.api.clone() else { return };
        if id.is_empty() {
            return;
        }
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        // History and the open page are cleaned up by Cmd::PlaylistDeleted.
        shared.ui(|app| app.global::<AppState>().set_dialog(SharedString::new()));
        tokio::spawn(async move {
            match api.delete_playlist(&id).await {
                Ok(()) => {
                    shared.remove_collection(&playlist_key(&id));
                    shared.toast("Removed from Your Library");
                    let _ = tx.send(Cmd::LibraryChanged);
                    let _ = tx.send(Cmd::PlaylistDeleted(id.clone()));
                }
                Err(e) => {
                    log::warn!("delete playlist: {e:#}");
                    shared.toast("Couldn't delete the playlist");
                }
            }
        });
    }

    /// Unfollows someone else's playlist (a mix, a public playlist): it leaves
    /// the sidebar; its page, if on screen, stays.
    pub(super) fn remove_playlist(&self, id: String) {
        let Some(api) = self.api.clone() else { return };
        if id.is_empty() {
            return;
        }
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        let on_page = self.current == Route::Playlist(id.clone());
        let epoch = shared.current_gen();
        tokio::spawn(async move {
            match api.unfollow_playlist(&id).await {
                Ok(()) => {
                    let key = playlist_key(&id);
                    shared.invalidate_collection(&key);
                    shared.update_collection(&key, |snapshot| snapshot.saved = false);
                    if on_page {
                        shared.ui_if(epoch, |app| app.global::<AppState>().set_coll_saved(false));
                    }
                    shared.toast("Removed from Your Library");
                    let _ = tx.send(Cmd::LibraryChanged);
                }
                Err(e) => {
                    log::warn!("remove playlist: {e:#}");
                    shared.toast("Couldn't remove the playlist");
                }
            }
        });
    }

    pub(super) fn add_to_playlist(&self, uri: String, id: String) {
        let Some(api) = self.api.clone() else { return };
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        let name = shared
            .library
            .lock()
            .owned
            .iter()
            .find(|(pid, _)| *pid == id)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| "playlist".into());
        tokio::spawn(async move {
            match api.add_to_playlist(&id, &[&uri]).await {
                Ok(()) => {
                    shared.toast(format!("Added to {name}"));
                    let _ = tx.send(Cmd::RefreshPlaylist(id));
                }
                Err(e) => {
                    log::warn!("add to playlist: {e:#}");
                    shared.toast("Couldn't add to the playlist");
                }
            }
        });
    }

    /// Removes the track from the playlist on screen; the row goes away without a reload.
    pub(super) fn remove_from_playlist(&self, uri: String) {
        let Some(api) = self.api.clone() else { return };
        let Route::Playlist(id) = self.current.clone() else {
            return;
        };
        let shared = self.shared.clone();
        let epoch = shared.current_gen();
        tokio::spawn(async move {
            match api.remove_from_playlist(&id, &[&uri]).await {
                Ok(0) => shared.toast("This song is no longer in the playlist"),
                Ok(_) => {
                    let cache_key = playlist_key(&id);
                    shared.invalidate_collection(&cache_key);
                    shared.update_collection(&cache_key, |snapshot| {
                        snapshot.rows.retain(|row| row.uri != uri);
                        for (i, row) in snapshot.rows.iter_mut().enumerate() {
                            row.number = i as i32 + 1;
                        }
                    });
                    {
                        // Only while that playlist is still on screen: the play
                        // lists must match the rows shown.
                        let mut lists = shared.lists.lock();
                        if shared.current_gen() == epoch && lists.coll_context == format!("spotify:playlist:{id}") {
                            lists.coll.retain(|u| *u != uri);
                            lists.coll_rows.retain(|r| r.uri != uri);
                        }
                    }
                    shared.ui_if(epoch, move |app| {
                        let s = app.global::<AppState>();
                        let rows: Vec<TrackRow> = s
                            .get_coll_tracks()
                            .iter()
                            .filter(|r| r.uri.as_str() != uri)
                            .enumerate()
                            .map(|(i, mut r)| {
                                r.number = i as i32 + 1;
                                r
                            })
                            .collect();
                        s.set_coll_tracks(ModelRc::new(VecModel::from(rows)));
                        show_toast(app, "Removed from this playlist");
                    });
                }
                Err(e) => {
                    log::warn!("remove from playlist: {e:#}");
                    shared.toast("Couldn't remove the song");
                }
            }
        });
    }

    pub(super) fn copy_link(&self, uri: &str) {
        let Some(link) = spotify_link(uri) else {
            self.shared.toast("Couldn't copy link");
            return;
        };
        match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(link)) {
            Ok(()) => {
                log::info!("link copied: {uri}");
                self.shared.toast("Link copied");
            }
            Err(e) => {
                log::warn!("copy link: {e}");
                self.shared.toast("Couldn't copy link");
            }
        }
    }
}
