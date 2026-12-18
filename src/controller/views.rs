//! Fills the UI's list models from Rust data, covers included.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Target {
    Sidebar,
    HomeShortcuts,
    HomeRecent,
    HomeArtists,
    HomeTracks,
    HomePlaylists,
    HomeMixes1,
    HomeMixes2,
    HomeMixes3,
    SearchTracks,
    SearchArtists,
    SearchAlbums,
    SearchPlaylists,
    SearchTop,
    Library,
    Coll,
    ArtistTracks,
    ArtistAlbums,
    ArtistSingles,
    ArtistRelated,
    QueueNow,
    QueueNext,
}

pub(super) trait Covered: Clone + 'static {
    fn url(&self) -> &str;
    fn empty(&self) -> bool;
    fn set(&mut self, img: Image);
}

impl Covered for TrackRow {
    fn url(&self) -> &str {
        &self.cover_url
    }
    fn empty(&self) -> bool {
        self.cover.size().width == 0
    }
    fn set(&mut self, img: Image) {
        self.cover = img;
    }
}

impl Covered for CardItem {
    fn url(&self) -> &str {
        &self.cover_url
    }
    fn empty(&self) -> bool {
        self.cover.size().width == 0
    }
    fn set(&mut self, img: Image) {
        self.cover = img;
    }
}

impl Covered for NavEntry {
    fn url(&self) -> &str {
        &self.cover_url
    }
    fn empty(&self) -> bool {
        self.cover.size().width == 0
    }
    fn set(&mut self, img: Image) {
        self.cover = img;
    }
}

pub(super) fn fill_covers<T: Covered>(model: ModelRc<T>, map: &HashMap<String, Image>) {
    for i in 0..model.row_count() {
        if let Some(mut row) = model.row_data(i) {
            if row.empty() {
                if let Some(img) = map.get(row.url()) {
                    row.set(img.clone());
                    model.set_row_data(i, row);
                }
            }
        }
    }
}

pub(super) fn apply_covers(app: &AppWindow, target: Target, map: &HashMap<String, Image>) {
    let s = app.global::<AppState>();
    match target {
        Target::Sidebar => fill_covers(s.get_playlists(), map),
        Target::HomeShortcuts => fill_covers(s.get_home_shortcuts(), map),
        Target::HomeRecent => fill_covers(s.get_home_recent(), map),
        Target::HomeArtists => fill_covers(s.get_home_artists(), map),
        Target::HomeTracks => fill_covers(s.get_home_tracks(), map),
        Target::HomePlaylists => fill_covers(s.get_home_playlists(), map),
        Target::HomeMixes1 => fill_covers(s.get_home_mixes_1(), map),
        Target::HomeMixes2 => fill_covers(s.get_home_mixes_2(), map),
        Target::HomeMixes3 => fill_covers(s.get_home_mixes_3(), map),
        Target::SearchTracks => fill_covers(s.get_search_tracks(), map),
        Target::SearchArtists => fill_covers(s.get_search_artists(), map),
        Target::SearchAlbums => fill_covers(s.get_search_albums(), map),
        Target::SearchPlaylists => fill_covers(s.get_search_playlists(), map),
        Target::SearchTop => fill_covers(s.get_search_top(), map),
        Target::Library => fill_covers(s.get_library_items(), map),
        Target::Coll => fill_covers(s.get_coll_tracks(), map),
        Target::ArtistTracks => fill_covers(s.get_artist_tracks(), map),
        Target::ArtistAlbums => fill_covers(s.get_artist_albums(), map),
        Target::ArtistSingles => fill_covers(s.get_artist_singles(), map),
        Target::ArtistRelated => fill_covers(s.get_artist_related(), map),
        Target::QueueNow => fill_covers(s.get_queue_now(), map),
        Target::QueueNext => fill_covers(s.get_queue_next(), map),
    }
}

pub(super) fn set_rows(app: &AppWindow, target: Target, rows: &[Row]) {
    let s = app.global::<AppState>();
    let model = ModelRc::new(VecModel::from(rows.iter().map(Row::to_slint).collect::<Vec<_>>()));
    match target {
        Target::HomeTracks => s.set_home_tracks(model),
        Target::SearchTracks => s.set_search_tracks(model),
        Target::Coll => s.set_coll_tracks(model),
        Target::ArtistTracks => s.set_artist_tracks(model),
        Target::QueueNow => s.set_queue_now(model),
        Target::QueueNext => s.set_queue_next(model),
        _ => log::error!("set_rows: invalid target {target:?}"),
    }
}

pub(super) fn append_rows(app: &AppWindow, target: Target, rows: &[Row]) {
    let s = app.global::<AppState>();
    let model = match target {
        Target::Coll => s.get_coll_tracks(),
        Target::SearchTracks => s.get_search_tracks(),
        _ => return set_rows(app, target, rows),
    };
    if let Some(vec) = model.as_any().downcast_ref::<VecModel<TrackRow>>() {
        vec.extend(rows.iter().map(Row::to_slint));
    } else {
        set_rows(app, target, rows);
    }
}

/// Appends cards to a list on screen (more search results) without dropping
/// the covers already loaded.
pub(super) fn append_cards(app: &AppWindow, target: Target, cards: &[Card]) {
    let s = app.global::<AppState>();
    let model = match target {
        Target::SearchArtists => s.get_search_artists(),
        Target::SearchAlbums => s.get_search_albums(),
        Target::SearchPlaylists => s.get_search_playlists(),
        _ => return,
    };
    if let Some(vec) = model.as_any().downcast_ref::<VecModel<CardItem>>() {
        vec.extend(cards.iter().map(Card::to_slint));
    }
}

pub(super) fn set_cards(app: &AppWindow, target: Target, cards: &[Card]) {
    let s = app.global::<AppState>();
    if target == Target::Sidebar {
        s.set_playlists(ModelRc::new(VecModel::from(
            cards.iter().map(Card::to_nav).collect::<Vec<_>>(),
        )));
        return;
    }
    let model = ModelRc::new(VecModel::from(cards.iter().map(Card::to_slint).collect::<Vec<_>>()));
    match target {
        Target::HomeShortcuts => s.set_home_shortcuts(model),
        Target::HomeRecent => s.set_home_recent(model),
        Target::HomeArtists => s.set_home_artists(model),
        Target::HomePlaylists => s.set_home_playlists(model),
        Target::HomeMixes1 => s.set_home_mixes_1(model),
        Target::HomeMixes2 => s.set_home_mixes_2(model),
        Target::HomeMixes3 => s.set_home_mixes_3(model),
        Target::SearchArtists => s.set_search_artists(model),
        Target::SearchAlbums => s.set_search_albums(model),
        Target::SearchPlaylists => s.set_search_playlists(model),
        Target::SearchTop => s.set_search_top(model),
        Target::Library => s.set_library_items(model),
        Target::ArtistAlbums => s.set_artist_albums(model),
        Target::ArtistSingles => s.set_artist_singles(model),
        Target::ArtistRelated => s.set_artist_related(model),
        _ => log::error!("set_cards: invalid target {target:?}"),
    }
}
