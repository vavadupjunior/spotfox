//! Signing in and out, and opening the session with Spotify.

use super::*;

impl Controller {
    pub(super) fn set_status(&self, page: Option<&'static str>, status: impl Into<String>, busy: bool) {
        let status = status.into();
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            if let Some(p) = page {
                s.set_page(p.into());
            }
            s.set_login_status(status.into());
            s.set_login_busy(busy);
        });
    }

    pub(super) async fn startup(&mut self) {
        self.set_status(Some("loading"), "Connecting to Spotify…", true);
        match Auth::restore().await {
            Ok(Some(auth)) => {
                self.auth = Some(Arc::new(auth));
                self.continue_setup().await;
            }
            Ok(None) => self.set_status(Some("login"), "", false),
            Err(e) if crate::auth::is_sign_in_revoked(&e) => {
                log::warn!("restoring session: {e:#}");
                self.set_status(Some("login"), "Your session has expired. Please sign in again.", false);
            }
            Err(e) => {
                // Offline or Spotify not answering: the saved sign-in is still
                // valid, so retry instead of asking to sign in again.
                log::warn!("restoring session: {e:#}");
                self.retry_startup_later();
            }
        }
    }

    /// Startup could not reach Spotify: tells the user and retries after
    /// 6 s, 12 s, 24 s, 48 s, then every minute.
    pub(super) fn retry_startup_later(&mut self) {
        self.startup_attempts = self.startup_attempts.saturating_add(1);
        let delay = (3u64 << self.startup_attempts.min(5)).min(60);
        self.set_status(
            Some("loading"),
            format!("Can't reach Spotify. Trying again in {delay} seconds."),
            true,
        );
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            let _ = tx.send(Cmd::RetryStartup);
        });
    }

    /// Starts the browser sign-in. The wait runs in a separate task so the app
    /// stays responsive and can still shut down cleanly.
    pub(super) fn login(&mut self) {
        if self.login_pending {
            return;
        }
        self.login_pending = true;
        self.set_status(None, "Finish signing in in your browser.", true);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = Auth::login().await.map_err(|e| format!("{e:#}"));
            let _ = tx.send(Cmd::LoginFinished(result));
        });
    }

    pub(super) async fn login_finished(&mut self, result: std::result::Result<Auth, String>) {
        self.login_pending = false;
        match result {
            Ok(auth) => {
                // New sign-in: drop stored session credentials, which may belong to another account.
                let _ = std::fs::remove_file(paths().config_dir.join("credentials.json"));
                let _ = std::fs::remove_file(paths().cache_dir.join("session").join("credentials.json"));
                self.streams = None;
                self.shared.clear_collection_cache();
                self.auth = Some(Arc::new(auth));
                self.continue_setup().await;
            }
            Err(e) => {
                log::error!("sign-in: {e:#}");
                self.set_status(Some("login"), format!("Sign-in failed: {e}"), false);
            }
        }
    }

    /// Once signed in: opens the native session (talks to Spotify's services
    /// the way the desktop client does).
    pub(super) async fn continue_setup(&mut self) {
        self.set_status(Some("loading"), "Loading your music…", true);
        self.start_session().await;
    }

    pub(super) async fn start_session(&mut self) {
        let api = match Api::connect(self.auth.clone()).await {
            Ok(a) => Arc::new(a),
            Err(e) => {
                log::error!("native session: {e:#}");
                if crate::auth::is_sign_in_revoked(&e) {
                    self.set_status(Some("login"), "Your session has expired. Please sign in again.", false);
                } else if page_error_kind(&e) == "offline" {
                    self.retry_startup_later();
                } else {
                    self.set_status(
                        Some("login"),
                        format!("Couldn't connect to Spotify services: {e}"),
                        false,
                    );
                }
                return;
            }
        };
        self.startup_attempts = 0;
        let user = match api.me().await {
            Ok(u) => u,
            Err(e) => {
                log::warn!("profile: {e:#} — continuing with a default profile");
                api::User::default()
            }
        };
        self.user_id = user.id.clone();
        self.api = Some(api.clone());

        let name = user.display_name.clone().unwrap_or_else(|| user.id.clone());
        self.display_name = name.clone();
        // The UI shows a neutral silhouette until (or unless) the avatar loads.
        let avatar_url = pick_image(&user.images, 96);
        if avatar_url.is_empty() {
            log::info!("profile picture: the account has none");
        } else {
            let shared = self.shared.clone();
            tokio::spawn(async move {
                match shared.images.load(&avatar_url, 96).await {
                    Some(l) => {
                        log::info!("profile picture: loaded");
                        shared.ui(move |app| app.global::<AppState>().set_user_image(Image::from_rgba8(l.pixels)));
                    }
                    None => log::warn!("profile picture: couldn't load {avatar_url}"),
                }
            });
        }
        let device = self.config.device_name.clone();
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_user_name(name.into());
            s.set_device_name(device.into());
            s.set_login_busy(false);
        });

        {
            let shared = self.shared.clone();
            let api = api.clone();
            tokio::spawn(async move { shared.sync_likes(&api).await });
        }
        self.show_recent();
        {
            // Account plan shown in Settings.
            let shared = self.shared.clone();
            let api = api.clone();
            tokio::spawn(async move {
                match api.product().await {
                    Ok(product) => {
                        let plan = match product.as_str() {
                            "premium" => "Premium".to_string(),
                            "free" | "open" => "Free".to_string(),
                            other => other.to_string(),
                        };
                        log::info!("account plan: {plan}");
                        shared.ui(move |app| app.global::<AppState>().set_account_plan(plan.into()));
                    }
                    Err(e) => log::warn!("account plan: {e:#}"),
                }
            });
        }
        self.load_sidebar();
        self.init_stream();
        self.restore_playback();
        self.navigate(Route::Home, false);
        self.offer_shortcuts();
    }

    pub(super) fn init_stream(&mut self) {
        if self.streams.is_some() {
            return;
        }
        let sp = match &self.api {
            Some(api) => api.sp().clone(),
            None => {
                log::warn!("session not ready: stream client init deferred");
                return;
            }
        };
        log::info!("stream client ready");
        self.streams = Some(Arc::new(StreamClient::new(sp)));
    }

    pub(super) async fn shutdown(&mut self) {
        // Save the exact position: the next launch resumes there.
        self.sync_position();
        self.save_playback();
        if let Some(h) = self.audio_out.take() {
            h.stop();
        }
        self.connect_delete().await;
        self.config.save();
    }

    pub(super) async fn logout(&mut self) {
        if let Some(h) = self.audio_out.take() {
            h.stop();
        }
        self.publish_media_stopped();

        self.connect_delete().await;
        self.clear_queue();
        self.forget_playback();
        Auth::logout();
        self.auth = None;
        self.api = None;
        self.streams = None;
        self.display_name.clear();
        self.profile_picture = None;
        self.history.clear();
        self.np = NowPlaying::default();
        *self.shared.library.lock() = LibraryCache::default();
        self.shared.liked.lock().clear();
        self.shared.clear_collection_cache();
        *self.shared.lists.lock() = Lists::default();
        // Results still loading for the previous account are dropped on arrival.
        self.shared.nav_gen.fetch_add(1, Ordering::SeqCst);
        self.shared.session_gen.fetch_add(1, Ordering::SeqCst);
        self.current = Route::Home;
        // Recent searches belong to the account that made them.
        self.recent.clear();
        self.save_recent();
        self.shared.ui(|app| {
            let s = app.global::<AppState>();
            s.set_np_has_track(false);
            s.set_np_playing(false);
            s.set_likes_rev(s.get_likes_rev().wrapping_add(1));
            s.set_account_plan(SharedString::new());
            s.set_user_image(Image::default());
            s.set_playlists(ModelRc::default());
            s.set_my_playlists(ModelRc::default());
            s.set_liked_count(0);
            s.set_home_shortcuts(ModelRc::default());
            s.set_home_recent(ModelRc::default());
            s.set_home_artists(ModelRc::default());
            s.set_home_tracks(ModelRc::default());
            s.set_home_playlists(ModelRc::default());
            s.set_home_mixes_1(ModelRc::default());
            s.set_home_mixes_2(ModelRc::default());
            s.set_home_mixes_3(ModelRc::default());
            s.set_search_query(SharedString::new());
            s.set_search_tracks(ModelRc::default());
            s.set_search_artists(ModelRc::default());
            s.set_search_albums(ModelRc::default());
            s.set_search_playlists(ModelRc::default());
            s.set_search_top(ModelRc::default());
            s.set_library_items(ModelRc::default());
            s.set_coll_tracks(ModelRc::default());
            s.set_artist_tracks(ModelRc::default());
            s.set_queue_now(ModelRc::default());
            s.set_queue_next(ModelRc::default());
            s.set_page_error(SharedString::new());
            s.set_page("login".into());
            s.set_login_status("You're signed out.".into());
            s.set_login_busy(false);
        });
    }
}
