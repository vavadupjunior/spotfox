//! Search: results, pages of results and recent searches.

use super::*;

pub(super) const SEARCH_FIRST_PAGE: usize = 10;

pub(super) const SEARCH_NEXT_PAGE: usize = 20;

/// One page of search results, ready for the UI.
pub(super) struct SearchPage {
    pub(super) tracks: Vec<Row>,
    pub(super) artists: Vec<Card>,
    pub(super) albums: Vec<Card>,
    pub(super) playlists: Vec<Card>,
    /// Whether more results exist, in order: tracks, artists, albums, playlists.
    pub(super) more: [bool; 4],
    pub(super) totals: [u32; 4],
    pub(super) limit: usize,
}

impl SearchPage {
    /// `numbered_from`: how many tracks are already listed (track numbering continues from there).
    pub(super) fn new(r: api::SearchResults, numbered_from: usize, limit: usize) -> Self {
        let totals = [
            r.tracks.as_ref().map_or(0, |p| p.total),
            r.artists.as_ref().map_or(0, |p| p.total),
            r.albums.as_ref().map_or(0, |p| p.total),
            r.playlists.as_ref().map_or(0, |p| p.total),
        ];
        let tracks: Vec<Row> = r
            .tracks
            .map(|p| p.items)
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(i, t)| Row::from_track(t, numbered_from + i + 1))
            .collect();
        let artists: Vec<Card> = r
            .artists
            .map(|p| p.items)
            .unwrap_or_default()
            .iter()
            .map(Card::artist)
            .collect();
        let albums: Vec<Card> = r
            .albums
            .map(|p| p.items)
            .unwrap_or_default()
            .iter()
            .map(Card::album)
            .collect();
        let playlists: Vec<Card> = r
            .playlists
            .map(|p| p.items)
            .unwrap_or_default()
            .iter()
            .flatten()
            .map(Card::playlist)
            .collect();
        let mut page = Self {
            tracks,
            artists,
            albums,
            playlists,
            more: [false; 4],
            totals,
            limit,
        };
        page.count_from([0; 4]);
        page
    }

    /// Recomputes `more`, given how many results of each type were already listed.
    pub(super) fn count_from(&mut self, have: [usize; 4]) {
        let got = [
            self.tracks.len(),
            self.artists.len(),
            self.albums.len(),
            self.playlists.len(),
        ];
        for i in 0..4 {
            // A total above the page size is a real match count; otherwise
            // a full page is the only hint that more exist.
            self.more[i] = if self.totals[i] as usize > got[i] {
                have[i] + got[i] < self.totals[i] as usize && got[i] > 0
            } else {
                got[i] >= self.limit
            };
        }
    }

    pub(super) fn cover_urls(&self) -> (Vec<String>, Vec<String>, Vec<String>, Vec<String>) {
        (
            self.tracks.iter().map(|r| r.cover_url.clone()).collect(),
            self.artists.iter().map(|c| c.cover_url.clone()).collect(),
            self.albums.iter().map(|c| c.cover_url.clone()).collect(),
            self.playlists.iter().map(|c| c.cover_url.clone()).collect(),
        )
    }
}

pub(super) fn set_search_more(s: &AppState, more: [bool; 4]) {
    s.set_search_more_tracks(more[0]);
    s.set_search_more_artists(more[1]);
    s.set_search_more_albums(more[2]);
    s.set_search_more_playlists(more[3]);
}

pub(super) fn recent_file() -> std::path::PathBuf {
    paths().config_dir.join("recent_searches.json")
}

pub(super) fn load_recent() -> Vec<String> {
    std::fs::read_to_string(recent_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

impl Controller {
    /// Runs a search. `now` skips the typing delay (the user pressed Enter).
    pub(super) fn search(&mut self, q: String, now: bool) {
        let epoch = self.search_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let search_gen = self.search_gen.clone();
        let shared = self.shared.clone();
        let query = q.trim().to_string();
        self.search_query = query.clone();
        let q2 = q.clone();
        shared.ui(move |app| app.global::<AppState>().set_search_query(q2.into()));
        if query.is_empty() {
            {
                let mut lists = shared.lists.lock();
                lists.search.clear();
                lists.search_rows.clear();
                lists.search_next = 0;
            }
            shared.ui(|app| {
                let s = app.global::<AppState>();
                s.set_search_loading(false);
                s.set_search_loading_more(false);
                s.set_search_top(ModelRc::default());
                s.set_search_tracks(ModelRc::default());
                s.set_search_artists(ModelRc::default());
                s.set_search_albums(ModelRc::default());
                s.set_search_playlists(ModelRc::default());
                set_search_more(&s, [false; 4]);
            });
            return;
        }
        let Some(api) = self.api.clone() else { return };
        tokio::spawn(async move {
            if !now {
                tokio::time::sleep(Duration::from_millis(280)).await;
            }
            if search_gen.load(Ordering::SeqCst) != epoch {
                return;
            }
            shared.ui(|app| app.global::<AppState>().set_search_loading(true));
            let res = api.search_page(&query, 0, SEARCH_FIRST_PAGE).await;
            if search_gen.load(Ordering::SeqCst) != epoch {
                return;
            }
            match res {
                Ok(r) => {
                    let top: Vec<Card> = r.top.iter().map(Card::top_result).collect();
                    let page = SearchPage::new(r, 0, SEARCH_FIRST_PAGE);
                    {
                        let mut lists = shared.lists.lock();
                        lists.search = page.tracks.iter().map(|r| r.uri.clone()).collect();
                        lists.search_rows = page.tracks.clone();
                        lists.search_next = SEARCH_FIRST_PAGE;
                        lists.search_cards = [page.artists.len(), page.albums.len(), page.playlists.len()];
                    }
                    let utop = top.iter().map(|c| c.cover_url.clone()).collect();
                    let (ut, ua, ub, up) = page.cover_urls();
                    let more = page.more;
                    shared.ui(move |app| {
                        set_cards(app, Target::SearchTop, &top);
                        set_rows(app, Target::SearchTracks, &page.tracks);
                        set_cards(app, Target::SearchArtists, &page.artists);
                        set_cards(app, Target::SearchAlbums, &page.albums);
                        set_cards(app, Target::SearchPlaylists, &page.playlists);
                        let s = app.global::<AppState>();
                        set_search_more(&s, more);
                        s.set_search_loading(false);
                        s.set_search_loading_more(false);
                    });
                    shared.load_covers(Target::SearchTop, utop, 300, None);
                    shared.load_covers(Target::SearchTracks, ut, 96, None);
                    shared.load_covers(Target::SearchArtists, ua, 300, None);
                    shared.load_covers(Target::SearchAlbums, ub, 300, None);
                    shared.load_covers(Target::SearchPlaylists, up, 300, None);
                }
                Err(e) => {
                    log::warn!("search: {e:#}");
                    // Clear the previous query's results so they don't show under the new one.
                    {
                        let mut lists = shared.lists.lock();
                        lists.search.clear();
                        lists.search_rows.clear();
                        lists.search_next = 0;
                    }
                    shared.ui(|app| {
                        let s = app.global::<AppState>();
                        s.set_search_loading(false);
                        s.set_search_loading_more(false);
                        s.set_search_tracks(ModelRc::default());
                        s.set_search_artists(ModelRc::default());
                        s.set_search_albums(ModelRc::default());
                        s.set_search_playlists(ModelRc::default());
                        s.set_search_top(ModelRc::default());
                    });
                    shared.toast("Search failed");
                }
            }
        });
    }

    /// "Show More": the next page of the current search, added to every list.
    pub(super) fn search_more(&self) {
        let Some(api) = self.api.clone() else { return };
        let query = self.search_query.clone();
        let offset = self.shared.lists.lock().search_next;
        if query.is_empty() || offset == 0 {
            return;
        }
        let epoch = self.search_gen.load(Ordering::SeqCst);
        let search_gen = self.search_gen.clone();
        let shared = self.shared.clone();
        shared.ui(|app| app.global::<AppState>().set_search_loading_more(true));
        tokio::spawn(async move {
            let res = api.search_page(&query, offset, SEARCH_NEXT_PAGE).await;
            if search_gen.load(Ordering::SeqCst) != epoch {
                return;
            }
            match res {
                Ok(r) => {
                    let have = {
                        let lists = shared.lists.lock();
                        [
                            lists.search_rows.len(),
                            lists.search_cards[0],
                            lists.search_cards[1],
                            lists.search_cards[2],
                        ]
                    };
                    let mut page = SearchPage::new(r, have[0], SEARCH_NEXT_PAGE);
                    page.count_from(have);
                    {
                        let mut lists = shared.lists.lock();
                        lists.search.extend(page.tracks.iter().map(|r| r.uri.clone()));
                        lists.search_rows.extend(page.tracks.iter().cloned());
                        lists.search_next = offset + SEARCH_NEXT_PAGE;
                        lists.search_cards[0] += page.artists.len();
                        lists.search_cards[1] += page.albums.len();
                        lists.search_cards[2] += page.playlists.len();
                    }
                    let (ut, ua, ub, up) = page.cover_urls();
                    let more = page.more;
                    shared.ui(move |app| {
                        append_rows(app, Target::SearchTracks, &page.tracks);
                        append_cards(app, Target::SearchArtists, &page.artists);
                        append_cards(app, Target::SearchAlbums, &page.albums);
                        append_cards(app, Target::SearchPlaylists, &page.playlists);
                        let s = app.global::<AppState>();
                        set_search_more(&s, more);
                        s.set_search_loading_more(false);
                    });
                    shared.load_covers(Target::SearchTracks, ut, 96, None);
                    shared.load_covers(Target::SearchArtists, ua, 300, None);
                    shared.load_covers(Target::SearchAlbums, ub, 300, None);
                    shared.load_covers(Target::SearchPlaylists, up, 300, None);
                }
                Err(e) => {
                    log::warn!("search (more): {e:#}");
                    shared.ui(|app| app.global::<AppState>().set_search_loading_more(false));
                    shared.toast("Couldn't load more results");
                }
            }
        });
    }

    // Recent searches

    /// Puts the current query at the head of the recent searches (max 8, case-insensitive dedup).
    pub(super) fn remember_search(&mut self) {
        let q = self.search_query.trim().to_string();
        if q.is_empty() || self.recent.first() == Some(&q) {
            return;
        }
        self.recent.retain(|r| !r.eq_ignore_ascii_case(&q));
        self.recent.insert(0, q);
        self.recent.truncate(8);
        self.save_recent();
    }

    /// Writes the recent searches to disk and shows them.
    pub(super) fn save_recent(&self) {
        match serde_json::to_string(&self.recent) {
            Ok(json) => {
                if let Err(e) = crate::config::write_atomic(&recent_file(), json.as_bytes()) {
                    log::warn!("recent searches: {e}");
                }
            }
            Err(e) => log::warn!("recent searches: {e}"),
        }
        self.show_recent();
    }

    pub(super) fn show_recent(&self) {
        let list: Vec<SharedString> = self.recent.iter().map(|r| r.as_str().into()).collect();
        self.shared.ui(move |app| {
            app.global::<AppState>()
                .set_recent_searches(ModelRc::new(VecModel::from(list)))
        });
    }
}
