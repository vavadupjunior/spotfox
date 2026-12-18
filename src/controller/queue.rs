//! The queue page and its edits: shuffle, add, clear.

use super::*;

impl Controller {
    pub(super) fn toggle_shuffle(&mut self) {
        let s = !self.np.shuffle;
        self.np.shuffle = s;
        self.shared.ui(move |app| app.global::<AppState>().set_np_shuffle(s));
        if self.queue.is_empty() {
            return;
        }
        let current_uri = self.queue_index.and_then(|i| self.queue.get(i)).map(|r| r.uri.clone());
        if s {
            let origin = self.queue_origin.clone();
            let current_pos = current_uri
                .as_ref()
                .and_then(|u| origin.iter().position(|r| &r.uri == u));
            let original_next = current_pos.and_then(|p| origin.get(p + 1)).map(|r| r.uri.clone());
            let mut rest = origin;
            let current = current_pos.map(|p| rest.remove(p));
            rest.shuffle(&mut rand::rng());
            if let Some(c) = current {
                rest.insert(0, c);
            }
            // Make sure the first skip doesn't land on the original next track.
            if rest.len() > 2 {
                if let Some(next_uri) = original_next.as_ref() {
                    if rest[1].uri == *next_uri {
                        if let Some(pos) = (2..rest.len()).find(|&i| rest[i].uri != *next_uri) {
                            rest.swap(1, pos);
                        }
                    }
                }
            }
            if !rest.is_empty() {
                self.queue = rest;
                self.queue_index = Some(0);
            }
        } else {
            self.queue = self.queue_origin.clone();
            if let Some(u) = current_uri {
                self.queue_index = self.queue.iter().position(|r| r.uri == u).or(self.queue_index);
            }
        }
        let next = self.queue.get(1).map(|r| r.title.as_str()).unwrap_or("-");
        log::info!(
            "shuffle {}: {} tracks, next = {}",
            if s { "on" } else { "off" },
            self.queue.len(),
            next
        );
        self.render_queue(None);
        if self.audio_out.is_some() {
            self.connect_publish();
        }
        self.refresh_prefetch();
    }

    pub(super) fn queue_snapshot(&self) -> (Vec<Row>, Vec<Row>) {
        let now: Vec<Row> = self
            .queue_index
            .and_then(|i| self.queue.get(i))
            .cloned()
            .into_iter()
            .collect();
        let next: Vec<Row> = match self.queue_index {
            Some(i) => self.queue.iter().skip(i + 1).take(100).cloned().collect(),
            None => self.queue.iter().take(100).cloned().collect(),
        };
        (now, next)
    }

    pub(super) fn render_queue(&self, epoch: Option<u64>) {
        let (mut now, mut next) = self.queue_snapshot();
        for (i, r) in now.iter_mut().enumerate() {
            r.number = i as i32 + 1;
        }
        for (i, r) in next.iter_mut().enumerate() {
            r.number = i as i32 + 1;
        }
        {
            let mut lists = self.shared.lists.lock();
            lists.queue = next.iter().map(|r| r.uri.clone()).collect();
        }
        let un: Vec<String> = now.iter().map(|r| r.cover_url.clone()).collect();
        let ux: Vec<String> = next.iter().map(|r| r.cover_url.clone()).collect();
        let apply = move |app: &AppWindow| {
            set_rows(app, Target::QueueNow, &now);
            set_rows(app, Target::QueueNext, &next);
            app.global::<AppState>().set_queue_loading(false);
        };
        match epoch {
            Some(e) => {
                self.shared.ui_if(e, apply);
                self.shared.load_covers(Target::QueueNow, un, 96, Some(e));
                self.shared.load_covers(Target::QueueNext, ux, 96, Some(e));
            }
            None => {
                self.shared.ui(apply);
                self.shared.load_covers(Target::QueueNow, un, 96, None);
                self.shared.load_covers(Target::QueueNext, ux, 96, None);
            }
        }
    }

    pub(super) fn clear_queue(&mut self) {
        self.context_seq += 1;
        self.track_seq += 1;
        self.prefetch = None;
        self.cancel_queued();
        self.current_source_seq = 0;
        self.reset_lyrics(true);
        self.lyrics_cache.clear();
        self.queue.clear();
        self.queue_origin.clear();
        self.queue_index = None;
        self.queue_context.clear();
        if let Some(h) = self.audio_out.take() {
            h.stop();
        }

        self.shared.lists.lock().queue.clear();
        self.shared.ui(|app| {
            let s = app.global::<AppState>();
            s.set_np_context_uri(SharedString::new());
            s.set_queue_now(ModelRc::default());
            s.set_queue_next(ModelRc::default());
            s.set_queue_loading(false);
        });
    }

    pub(super) fn enqueue_row(&mut self, uri: String, row: Option<Row>) {
        let mut row = row.unwrap_or_else(|| {
            let mut r = Row::default();
            r.uri = uri.clone();
            r.title = uri.clone();
            r
        });
        if row.title.is_empty() {
            row.title = uri;
        }
        if self.queue.is_empty() && self.queue_index.is_none() {
            self.start_queue(vec![row], 0, String::new());
        } else {
            row.number = self.queue.len() as i32 + 1;
            self.queue_origin.push(row.clone());
            self.queue.push(row);
            self.render_queue(None);
        }
        self.refresh_prefetch();
        self.shared.toast("Added to queue");
    }

    pub(super) fn queue_uri(&mut self, uri: String) {
        let Some(api) = self.api.clone() else { return };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let row = match api.tracks(std::slice::from_ref(&uri)).await {
                Ok(mut tracks) if !tracks.is_empty() => Some(Row::from_track(&tracks.remove(0), 1)),
                Ok(_) => None,
                Err(e) => {
                    log::warn!("queue metadata {uri}: {e:#}");
                    None
                }
            };
            let _ = tx.send(Cmd::Enqueue { uri, row });
        });
    }
}
