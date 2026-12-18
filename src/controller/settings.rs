//! Settings applied while running: equalizer, theme, saving the configuration.

use super::*;

impl Controller {
    /// Speed and pitch mode to the audio: the stretcher reads the shared
    /// control, the output gets its new rate.
    pub(super) fn apply_speed(&self) {
        self.speed.set(self.config.playback_speed, self.config.keep_pitch);
        if let Some(h) = &self.audio_out {
            h.set_speed(self.speed.sink_rate());
        }
    }

    pub(super) fn eq_settings(&self) -> EqSettings {
        EqSettings {
            enabled: self.config.eq_enabled,
            preamp_db: self.config.eq_preamp,
            bands_db: eq_bands_array(&self.config.eq_bands),
        }
        .sanitized()
    }

    pub(super) fn update_eq_preset_id(&mut self) {
        self.config.eq_preset = eq::matching_preset_id(&self.eq_settings()).to_string();
    }

    pub(super) fn apply_eq(&self) {
        let settings = self.eq_settings();
        self.eq.set(settings);
        let preset = self.config.eq_preset.clone();
        let preset_label = eq::preset_label(&preset);
        self.shared.ui(move |app| {
            let s = app.global::<AppState>();
            s.set_eq_enabled(settings.enabled);
            s.set_eq_preamp(settings.preamp_db);
            s.set_eq_preset(preset.into());
            s.set_eq_preset_label(preset_label.into());
            s.set_eq_band_0(settings.bands_db[0]);
            s.set_eq_band_1(settings.bands_db[1]);
            s.set_eq_band_2(settings.bands_db[2]);
            s.set_eq_band_3(settings.bands_db[3]);
            s.set_eq_band_4(settings.bands_db[4]);
            s.set_eq_band_5(settings.bands_db[5]);
        });
    }

    /// Writes the settings shortly after the first unsaved change, so a dragged
    /// slider writes the file once rather than once per step.
    pub(super) fn save_config_soon(&mut self) {
        if self.config_save_pending {
            return;
        }
        self.config_save_pending = true;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(700)).await;
            let _ = tx.send(Cmd::FlushConfig);
        });
    }

    pub(super) fn apply_theme(&self, animate: bool) {
        let theme = self
            .themes
            .iter()
            .find(|t| t.name == self.config.theme)
            .unwrap_or(&self.themes[0])
            .clone();
        let accent = match (self.config.dynamic_accent, self.np.color) {
            (true, Some(c)) => Some(images::accent_from(c, theme.dark)),
            _ => None,
        };
        let name = theme.name.clone();
        let dynamic = self.config.dynamic_accent;
        self.shared.ui(move |app| {
            theme::apply(app, &theme, accent, animate);
            let s = app.global::<AppState>();
            s.set_current_theme(name.into());
            s.set_dynamic_accent(dynamic);
        });
    }
}
