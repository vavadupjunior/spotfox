//! Editing the Spotify profile (display name and picture). A chosen picture is
//! only previewed and kept here until Save sends the changes.

use super::save::pick_picture_path;
use super::*;

/// Longest display name accepted, in characters.
const MAX_NAME_CHARS: usize = 60;

impl Controller {
    /// Asks for a picture file and prepares it (square JPEG) for the profile.
    pub(super) fn pick_profile_picture(&self) {
        if self.api.is_none() || self.profile_saving {
            return;
        }
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let picked = tokio::task::spawn_blocking(|| -> Option<anyhow::Result<(Vec<u8>, Pixels)>> {
                let path = pick_picture_path()?;
                Some((|| {
                    let file = std::fs::read(&path)?;
                    let (jpeg, rgba) = crate::net::profile::prepare_picture(&file)?;
                    let pixels = Pixels::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height());
                    Ok((jpeg, pixels))
                })())
            })
            .await;
            match picked {
                Ok(Some(Ok((jpeg, pixels)))) => {
                    let _ = tx.send(Cmd::ProfilePicturePicked(jpeg));
                    shared.ui(move |app| {
                        let s = app.global::<AppState>();
                        s.set_profile_preview(Image::from_rgba8(pixels));
                        s.set_profile_picture("new".into());
                    });
                }
                Ok(Some(Err(e))) => {
                    log::warn!("profile picture: {e:#}");
                    shared.toast("Couldn't use this picture. Try a JPEG or PNG file.");
                }
                // Dialog cancelled.
                Ok(None) => {}
                Err(e) => log::error!("profile picture: {e}"),
            }
        });
    }

    /// Applies the dialog's changes: the name if it changed, then the picture
    /// (`picture`: "new" = the one chosen, "removed" = none, "" = unchanged).
    pub(super) fn save_profile(&mut self, name: String, picture: String) {
        let Some(api) = self.api.clone() else { return };
        if self.profile_saving {
            return;
        }
        let name = name.trim().to_string();
        if name.is_empty() {
            self.shared.toast("Your profile needs a name");
            return;
        }
        if name.chars().count() > MAX_NAME_CHARS {
            self.shared
                .toast(format!("A name can have up to {MAX_NAME_CHARS} characters"));
            return;
        }
        let new_name = (name != self.display_name).then_some(name);
        let new_picture = match picture.as_str() {
            "new" => self.profile_picture.clone().map(Some),
            "removed" => Some(None),
            _ => None,
        };
        if new_name.is_none() && new_picture.is_none() {
            self.shared
                .ui(|app| app.global::<AppState>().set_dialog(SharedString::new()));
            return;
        }

        self.profile_saving = true;
        self.shared.ui(|app| app.global::<AppState>().set_profile_busy(true));
        let shared = self.shared.clone();
        let tx = self.tx.clone();
        let session = shared.session_gen.load(Ordering::SeqCst);
        tokio::spawn(async move {
            let mut failed = false;
            let mut saved_name = None;
            if let Some(name) = new_name {
                match api.set_display_name(&name).await {
                    Ok(()) => saved_name = Some(name),
                    Err(e) => {
                        log::warn!("profile name: {e:#}");
                        failed = true;
                    }
                }
            }
            let mut picture_saved = false;
            if let Some(change) = &new_picture {
                let result = match change {
                    Some(jpeg) => api.set_profile_picture(jpeg.clone()).await,
                    None => api.remove_profile_picture().await,
                };
                match result {
                    Ok(()) => picture_saved = true,
                    Err(e) => {
                        log::warn!("profile picture: {e:#}");
                        failed = true;
                    }
                }
            }
            let _ = tx.send(Cmd::ProfileSaved(saved_name.clone(), picture_saved));
            // Signed out meanwhile: don't touch the UI for the previous account.
            if shared.session_gen.load(Ordering::SeqCst) != session {
                return;
            }
            if saved_name.is_some() {
                // Reload the sidebar: it shows the owner's name under each playlist.
                let _ = tx.send(Cmd::LibraryChanged);
            }
            let removed = picture_saved && matches!(new_picture, Some(None));
            shared.ui(move |app| {
                let s = app.global::<AppState>();
                s.set_profile_busy(false);
                if let Some(name) = saved_name {
                    s.set_user_name(name.into());
                }
                if picture_saved {
                    if removed {
                        s.set_user_image(Image::default());
                    } else {
                        s.set_user_image(s.get_profile_preview());
                    }
                }
                if !failed {
                    s.set_dialog(SharedString::new());
                }
            });
            shared.toast(if failed {
                "Couldn't update your profile"
            } else {
                "Profile updated"
            });
        });
    }

    pub(super) fn profile_saved(&mut self, name: Option<String>, picture_saved: bool) {
        self.profile_saving = false;
        if let Some(name) = name {
            self.display_name = name;
        }
        if picture_saved {
            self.profile_picture = None;
        }
    }
}
