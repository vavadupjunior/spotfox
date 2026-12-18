//! Start menu / desktop shortcuts: the one-time offer after sign-in and the
//! switches in Settings.

use super::*;
use crate::shortcuts::{self, Location, Shortcuts};

impl Controller {
    /// After sign-in, until answered: the dialog offering shortcuts.
    pub(super) fn offer_shortcuts(&mut self) {
        if !shortcuts::supported() || self.config.shortcuts_offered {
            return;
        }
        let current = shortcuts::status();
        if current.menu || current.desktop {
            // Already added from Settings: nothing to offer.
            self.config.shortcuts_offered = true;
            self.config.save();
            return;
        }
        self.shared.ui(|app| {
            let s = app.global::<AppState>();
            if s.get_dialog().is_empty() {
                s.set_dialog("add-shortcuts".into());
            }
        });
    }

    /// "Not Now": the offer doesn't come back, except when Spotfox runs from
    /// a temporary folder (the dialog asked to move it first).
    pub(super) fn dismiss_shortcuts(&mut self) {
        if shortcuts::location() != Location::Temporary {
            self.config.shortcuts_offered = true;
            self.config.save();
        }
    }

    pub(super) fn set_shortcuts(&mut self, wanted: Shortcuts, from_offer: bool) {
        if from_offer {
            self.config.shortcuts_offered = true;
            self.config.save();
        }
        let shared = self.shared.clone();
        tokio::task::spawn_blocking(move || {
            let before = shortcuts::status();
            let result = shortcuts::apply(wanted);
            let now = shortcuts::status();
            shared.ui(move |app| {
                let s = app.global::<AppState>();
                s.set_shortcut_menu(now.menu);
                s.set_shortcut_desktop(now.desktop);
            });
            match result {
                Ok(()) if from_offer && (now.menu || now.desktop) => shared.toast("Spotfox added to your computer"),
                Ok(()) if !from_offer && now != before => {
                    let added = (now.menu && !before.menu) || (now.desktop && !before.desktop);
                    shared.toast(if added { "Shortcut added" } else { "Shortcut removed" });
                }
                Ok(()) => {}
                Err(e) => {
                    log::warn!("shortcuts: {e:#}");
                    shared.toast("Couldn't change the shortcuts");
                }
            }
        });
    }
}
