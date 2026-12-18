//! Persistent settings and the application's file locations.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const APP_NAME: &str = "Spotfox";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Name of the active theme.
    pub theme: String,
    /// The accent color follows the cover art of what's playing.
    pub dynamic_accent: bool,

    /// Audio bitrate: 96, 160 or 320 kbps.
    pub bitrate: u16,
    /// Selected streaming quality: 0 = automatic (no Lossless), 96/160/320
    /// kbps, or 1000 = Lossless (24/16-bit FLAC, falling back to Ogg).
    pub audio_quality: u16,
    /// Volume normalization.
    pub normalization: bool,
    /// Migration marker: a file without this key gets `normalization` reset to disabled.
    pub normalization_rev: u8,
    /// Volume slider position (0.0 to 1.0).
    pub volume: f32,
    /// Migration marker: a file without this key stores `volume` as a linear
    /// sound level, converted once to a position on the perceptual curve.
    pub volume_curve: u8,
    /// Maximum audio cache size in MB (0 = disabled).
    pub audio_cache_mb: u64,
    /// Spotify Connect device name.
    pub device_name: String,
    /// Equalizer enabled.
    pub eq_enabled: bool,
    /// Equalizer preamp in dB.
    pub eq_preamp: f32,
    /// Graphic equalizer gains in dB.
    pub eq_bands: Vec<f32>,
    /// Equalizer preset id or "custom".
    pub eq_preset: String,
    /// Compact track lists (no cover art, tighter rows).
    pub compact_rows: bool,
    /// Playback speed, "sped up" / "slowed" style: tempo and pitch change
    /// together (0.5 to 2.0, 1.0 = normal).
    pub playback_speed: f32,
    /// Speed changes the tempo only, not the pitch.
    pub keep_pitch: bool,
    /// The offer to add Start menu / desktop shortcuts was answered.
    pub shortcuts_offered: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "Dark".into(),
            dynamic_accent: false,

            bitrate: 320,
            audio_quality: 0,
            normalization: false,
            normalization_rev: 1,
            // Same loudness as 0.6 on a linear scale.
            volume: 0.84,
            volume_curve: 1,
            audio_cache_mb: 512,
            device_name: hostname(),
            eq_enabled: false,
            eq_preamp: 0.0,
            eq_bands: vec![0.0; crate::equalizer::BAND_COUNT],
            eq_preset: "flat".into(),
            compact_rows: false,
            playback_speed: 1.0,
            keep_pitch: false,
            shortcuts_offered: false,
        }
    }
}

/// The computer's name: the default name of the Spotify Connect device.
fn hostname() -> String {
    let from_system = if cfg!(target_os = "macos") {
        // The name set in System Settings ("John's MacBook Air").
        std::process::Command::new("scutil")
            .args(["--get", "ComputerName"])
            .output()
            .ok()
            .and_then(|out| String::from_utf8(out.stdout).ok())
    } else if cfg!(target_os = "linux") {
        std::fs::read_to_string("/etc/hostname").ok()
    } else {
        None
    };
    std::env::var("COMPUTERNAME")
        .ok()
        .or(from_system)
        .or_else(|| std::env::var("HOSTNAME").ok())
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "PC".into())
}

pub struct Paths {
    pub config_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub themes_dir: PathBuf,
}

impl Paths {
    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }
    pub fn token_file(&self) -> PathBuf {
        self.config_dir.join("token.json")
    }
    pub fn audio_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("audio")
    }
    pub fn log_file(&self) -> PathBuf {
        self.cache_dir.join("spotfox.log")
    }
}

pub fn paths() -> &'static Paths {
    static PATHS: OnceLock<Paths> = OnceLock::new();
    PATHS.get_or_init(|| {
        let dirs = directories::ProjectDirs::from("", "", APP_NAME);
        let (config_dir, cache_dir) = match dirs {
            Some(d) => (d.config_dir().to_path_buf(), d.cache_dir().to_path_buf()),
            None => {
                let base = std::env::current_dir().unwrap_or_default().join(".spotfox");
                (base.join("config"), base.join("cache"))
            }
        };
        let themes_dir = config_dir.join("themes");
        for dir in [&config_dir, &cache_dir, &themes_dir] {
            let _ = std::fs::create_dir_all(dir);
        }
        Paths {
            config_dir,
            cache_dir,
            themes_dir,
        }
    })
}

/// Slider position for a linear sound level (inverse of `slider_gain`).
fn position_for_level(level: f32) -> f32 {
    level.clamp(0.0, 1.0).cbrt()
}

impl Config {
    pub fn load() -> Self {
        let path = paths().config_file();
        let text = std::fs::read_to_string(&path).ok();
        let mut cfg = match &text {
            Some(text) => match toml::from_str(text) {
                Ok(cfg) => cfg,
                Err(e) => {
                    // Keep the user's file aside before anything overwrites it,
                    // and keep every setting that is still valid.
                    log::warn!("config.toml has an invalid value ({e}); invalid settings are reset");
                    let stamp = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let _ = std::fs::copy(&path, path.with_extension(format!("toml.bad-{stamp}")));
                    Self::lenient(text).unwrap_or_default()
                }
            },
            None => Self::default(),
        };
        // Fixed settings: maximum quality, no dynamic accent.
        cfg.bitrate = 320;
        cfg.dynamic_accent = false;
        cfg.playback_speed = crate::controller::clamp_speed(cfg.playback_speed);
        if ![0, 96, 160, 320, crate::stream::LOSSLESS_KBPS].contains(&cfg.audio_quality) {
            cfg.audio_quality = 0;
        }
        cfg.eq_bands.resize(crate::equalizer::BAND_COUNT, 0.0);
        // Neutral device name (like the desktop client), without the app name.
        if cfg.device_name.trim().is_empty() || cfg.device_name.contains(APP_NAME) {
            cfg.device_name = hostname();
        }
        // Files without the marker had a broken normalization setting: reset it.
        let has_rev = text.as_deref().is_some_and(|t| t.contains("normalization_rev"));
        if !has_rev {
            cfg.normalization = false;
            cfg.normalization_rev = 1;
        }
        // A linear volume (no marker) is converted to the perceptual curve at the same loudness.
        let has_curve = text.as_deref().is_some_and(|t| t.contains("volume_curve"));
        if text.is_some() && !has_curve {
            cfg.volume = position_for_level(cfg.volume);
        }
        cfg.volume_curve = 1;
        if text.is_none() || !has_rev || !has_curve {
            cfg.save();
        }
        cfg
    }

    /// The settings of a file that does not parse as a whole: each setting that
    /// is valid on its own is kept, the others take their default value.
    fn lenient(text: &str) -> Option<Self> {
        let user: toml::Table = toml::from_str(text).ok()?;
        let mut merged = toml::Value::try_from(Self::default()).ok()?;
        for (key, value) in user {
            let mut trial = merged.clone();
            if let Some(table) = trial.as_table_mut() {
                table.insert(key.clone(), value);
            }
            if trial.clone().try_into::<Self>().is_ok() {
                merged = trial;
            } else {
                log::warn!("config.toml: invalid value for `{key}`, using the default");
            }
        }
        merged.try_into().ok()
    }

    pub fn save(&self) {
        let path = paths().config_file();
        match toml::to_string_pretty(self) {
            Ok(text) => {
                if let Err(e) = write_atomic(&path, text.as_bytes()) {
                    log::warn!("cannot write {}: {e}", path.display());
                }
            }
            Err(e) => log::warn!("serializing config: {e}"),
        }
    }
}

/// Writes a file so that a crash or a power cut leaves either the old or the
/// new content, never a truncated one: written to a temporary file of this
/// process, flushed to disk, then renamed over the target.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let tmp = path.with_extension(format!("{ext}.{}.tmp", std::process::id()));
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
    }
    // An antivirus or the indexer can hold the target for a moment.
    let mut attempt = 0;
    loop {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && attempt < 5 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_volume_keeps_its_loudness_on_the_new_curve() {
        for level in [0.0f32, 0.05, 0.25, 0.7, 1.0] {
            let position = position_for_level(level);
            assert!((position.powi(3) - level).abs() < 1e-5, "level {level}");
        }
        // 70 % on the linear scale is ~89 % on the slider.
        assert!((position_for_level(0.7) - 0.888).abs() < 0.001);
    }
    #[test]
    fn a_config_from_an_older_version_still_loads() {
        // Unknown legacy keys (Web API client ID) are ignored and not written back.
        let old = "theme = \"Mint\"\nclient_id = \"0123456789abcdef0123456789abcdef\"\napi_shared = true\n";
        let config: Config = toml::from_str(old).unwrap();
        assert_eq!(config.theme, "Mint");
        assert!(!toml::to_string(&config).unwrap().contains("client_id"));
    }
    #[test]
    fn one_bad_setting_does_not_reset_the_others() {
        let text = "theme = \"Paper\"\nvolume = \"loud\"\ncompact_rows = true\n";
        assert!(toml::from_str::<Config>(text).is_err());
        let cfg = Config::lenient(text).expect("the valid settings");
        assert_eq!(cfg.theme, "Paper");
        assert!(cfg.compact_rows);
        assert_eq!(cfg.volume, Config::default().volume);
    }

    #[test]
    fn an_atomic_write_replaces_the_file() {
        let dir = std::env::temp_dir().join(format!("spotfox-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        let leftovers = std::fs::read_dir(&dir).unwrap().count();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(leftovers, 1, "no temporary file left behind");
    }
}
