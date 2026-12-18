//! Built-in and custom themes (TOML files), with an animated transition.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use slint::{Color, ComponentHandle};

use crate::config::paths;
use crate::{AppTheme, AppWindow, ThemeInfo};

#[derive(Debug, Clone, Deserialize)]
pub struct Theme {
    pub name: String,
    #[serde(default = "yes")]
    pub dark: bool,
    /// The content sheet.
    pub bg: String,
    /// The window canvas: the sidebar and the player sit directly on it.
    pub sidebar: String,
    /// Raised surfaces: menus, dialogs, tooltips.
    pub surface: String,
    pub surface_hover: String,
    pub text: String,
    pub text_muted: String,
    /// Tint for state (now playing, liked, switches). Primary buttons are monochrome.
    pub accent: String,
    #[serde(default = "white")]
    pub accent_text: String,
    pub border: String,
    /// Background glow colors and intensity (0 = no glow, flat background).
    #[serde(default = "glow_a")]
    pub glow_a: String,
    #[serde(default = "glow_b")]
    pub glow_b: String,
    #[serde(default)]
    pub glow_strength: f32,
    /// Animated scene of a living theme: snow, aurora, petals, fireflies,
    /// rain or hearts (see ui/scenes.slint). Empty = none.
    #[serde(default)]
    pub scene: String,
}

fn yes() -> bool {
    true
}
fn white() -> String {
    "#ffffff".into()
}
fn glow_a() -> String {
    "#6d6d75".into()
}
fn glow_b() -> String {
    "#4a4a52".into()
}

macro_rules! theme {
    ($name:expr, $dark:expr, $bg:expr, $sidebar:expr, $surface:expr, $hover:expr, $text:expr, $muted:expr, $accent:expr, $accent_text:expr, $border:expr, $glow_a:expr, $glow_b:expr, $glow:expr, $scene:expr) => {
        Theme {
            name: $name.into(),
            dark: $dark,
            bg: $bg.into(),
            sidebar: $sidebar.into(),
            surface: $surface.into(),
            surface_hover: $hover.into(),
            text: $text.into(),
            text_muted: $muted.into(),
            accent: $accent.into(),
            accent_text: $accent_text.into(),
            border: $border.into(),
            glow_a: $glow_a.into(),
            glow_b: $glow_b.into(),
            glow_strength: $glow,
            scene: $scene.into(),
        }
    };
}

pub fn builtin() -> Vec<Theme> {
    // Dark comes first: it is the fallback when the saved theme no longer exists.
    vec![
        theme!(
            "Dark", true, "#111217", "#0b0c10", "#1b1d24", "#24272f", "#f2f3f6", "#a3a9b5", "#8b9bff", "#0d1020",
            "#1d2027", "#6d6d75", "#4a4a52", 0.00, ""
        ),
        theme!(
            "Light", false, "#ffffff", "#ececef", "#ffffff", "#f1f1f3", "#1c1c1e", "#77777e", "#0b6bf2", "#ffffff",
            "#e3e3e7", "#d4d4d8", "#e4e4e7", 0.00, ""
        ),
        theme!(
            "Harbor", true, "#0e1322", "#070a13", "#1a2136", "#252e49", "#e9ecf6", "#8d96b4", "#f5b759", "#1c1304",
            "#1f2740", "#1b3a78", "#5a3a12", 0.35, ""
        ),
        theme!(
            "Reef", true, "#0a1c1f", "#051214", "#132b2f", "#1c3a3f", "#e1f0ee", "#7fa09d", "#ff8e72", "#2a0d05",
            "#183135", "#0e5a5f", "#5c2a20", 0.35, ""
        ),
        theme!(
            "Nocturne", true, "#150e1e", "#0c0812", "#221830", "#2e2140", "#efe8f7", "#9a8cae", "#bfe58a", "#162008",
            "#281c38", "#4a2478", "#23402e", 0.35, ""
        ),
        theme!(
            "Noir", true, "#0b0b0b", "#000000", "#181818", "#232323", "#f7f5f2", "#8f8c88", "#ff5a3c", "#ffffff",
            "#1f1f1f", "#000000", "#000000", 0.00, ""
        ),
        theme!(
            "Paper", false, "#f8f2e3", "#e9e0cd", "#fffbf2", "#efe6d2", "#2a251d", "#7c725f", "#b8432c", "#ffffff",
            "#ddd2bb", "#e6cf9f", "#d9c8a8", 0.25, ""
        ),
        theme!(
            "Blossom", false, "#fdf4f4", "#f1dcdf", "#ffffff", "#f6e4e6", "#36212a", "#8a6973", "#d2356f", "#ffffff",
            "#ecd3d7", "#f5b8c6", "#f2cdb0", 0.35, ""
        ),
        theme!(
            "Mint", false, "#f6fcf9", "#dff3ea", "#ffffff", "#e7f6ef", "#16302a", "#5f7d74", "#0c8f6a", "#ffffff",
            "#cfe8dc", "#a8e6cf", "#cdeedd", 0.35, ""
        ),
        // Living themes: the palette also colors the scene (text, accent, glow_a, glow_b).
        // Evergreen is a whole landscape (ui/scenes/valley_*.svg): its canvas and sheet
        // colors are the ones the picture was drawn with (tools/make_valley.py).
        theme!(
            "Evergreen",
            true,
            "#0e1a1e",
            "#0a1317",
            "#17282c",
            "#213539",
            "#eef4f0",
            "#a9bcb6",
            "#f3c58f",
            "#2b1a06",
            "#1a2c30",
            "#2c5a57",
            "#f0a877",
            0.00,
            "valley"
        ),
        theme!(
            "Frost", true, "#0f1826", "#090f1a", "#1a2638", "#243349", "#eaf1fa", "#8c9bb3", "#a5d4ff", "#071624",
            "#1c2a3f", "#2c4f86", "#3a4a6a", 0.30, "snow"
        ),
        theme!(
            "Aurora", true, "#0b111c", "#060a12", "#151e2d", "#1e293c", "#e6f0f2", "#8296a6", "#6df2c2", "#04231a",
            "#172232", "#1d6b5c", "#8a6bff", 0.18, "aurora"
        ),
        theme!(
            "Sakura", false, "#fffafa", "#f7e6e8", "#ffffff", "#fbecee", "#3b2530", "#98737f", "#e2557f", "#ffffff",
            "#f1d9dd", "#f9b9c9", "#f7d7b5", 0.40, "petals"
        ),
        theme!(
            "Rainfall", true, "#10141c", "#090c12", "#1b212d", "#252d3c", "#e8ecf3", "#8a93a5", "#ffb469", "#241303",
            "#1b2230", "#3a8fb0", "#c0506a", 0.00, "rain"
        ),
        theme!(
            "Bubblegum",
            false,
            "#fdfaff",
            "#efe6fb",
            "#ffffff",
            "#f5eefc",
            "#3a2a4d",
            "#8d7aa3",
            "#ff6aa9",
            "#ffffff",
            "#e8dcf6",
            "#ffc2dd",
            "#b9ecdf",
            0.50,
            "hearts"
        ),
    ]
}

const EXAMPLE_THEME: &str = r##"# Example custom theme for Spotfox.
# Copy this file, rename it to .toml, change the name and colors, then restart the app.
#
# The window is a canvas (sidebar and player) holding one raised sheet (the content).
# Hover states, separators and control fills are derived from these colors.
name = "My theme"
dark = true
sidebar = "#0c0d12"        # canvas: the window background
bg = "#161821"             # sheet: the content background
surface = "#232634"        # menus, dialogs, tooltips
surface_hover = "#2d3142"
text = "#f2f2f7"
text_muted = "#9a9db0"
accent = "#6aa5ff"         # tint: now playing, liked, switches
accent_text = "#ffffff"
border = "#232633"
# Optional ambient glow on the canvas (0 = flat).
glow_a = "#1f4f7a"
glow_b = "#26325a"
glow_strength = 0.0
# Optional animated scene: "snow", "aurora", "petals", "fireflies", "rain" or "hearts".
# ("valley" is the landscape of Evergreen; it is drawn for that theme's colors.)
# It is drawn with the colors above (text, accent, glow_a, glow_b).
scene = ""
"##;

/// Built-in themes + TOML themes from the user folder.
pub fn load_all() -> Vec<Theme> {
    let mut themes = builtin();
    let dir = &paths().themes_dir;
    let example = dir.join("example.toml.txt");
    if !example.exists() {
        let _ = std::fs::write(&example, EXAMPLE_THEME);
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            match std::fs::read_to_string(&path).map(|t| toml::from_str::<Theme>(&t)) {
                Ok(Ok(theme)) => {
                    themes.retain(|t| t.name != theme.name);
                    themes.push(theme);
                }
                Ok(Err(e)) => log::warn!("invalid theme {}: {e}", path.display()),
                Err(e) => log::warn!("reading {}: {e}", path.display()),
            }
        }
    }
    themes
}

pub fn parse_color(hex: &str) -> Color {
    let h = hex.trim().trim_start_matches('#');
    let v = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    match h.len() {
        8 => Color::from_argb_u8(v(6), v(0), v(2), v(4)),
        _ => Color::from_rgb_u8(v(0), v(2), v(4)),
    }
}

pub fn info(theme: &Theme) -> ThemeInfo {
    ThemeInfo {
        name: theme.name.clone().into(),
        canvas: parse_color(&theme.sidebar),
        bg: parse_color(&theme.bg),
        surface: parse_color(&theme.surface),
        accent: parse_color(&theme.accent),
        text: parse_color(&theme.text),
        dark: theme.dark,
        scene: theme.scene.as_str().into(),
    }
}

#[derive(Clone, Copy)]
struct Palette {
    bg: Color,
    sidebar: Color,
    surface: Color,
    surface_hover: Color,
    text: Color,
    text_muted: Color,
    accent: Color,
    accent_text: Color,
    border: Color,
    glow_a: Color,
    glow_b: Color,
    glow_strength: f32,
    /// 0..1: how present the scene is (fades in with the palette).
    scene_strength: f32,
}

impl Palette {
    fn from_theme(t: &Theme, accent_override: Option<Color>) -> Self {
        let accent = accent_override.unwrap_or_else(|| parse_color(&t.accent));
        Self {
            bg: parse_color(&t.bg),
            sidebar: parse_color(&t.sidebar),
            surface: parse_color(&t.surface),
            surface_hover: parse_color(&t.surface_hover),
            text: parse_color(&t.text),
            text_muted: parse_color(&t.text_muted),
            accent,
            accent_text: if accent_override.is_some() {
                readable_on(accent)
            } else {
                parse_color(&t.accent_text)
            },
            border: parse_color(&t.border),
            glow_a: parse_color(&t.glow_a),
            glow_b: parse_color(&t.glow_b),
            glow_strength: t.glow_strength.clamp(0.0, 1.0),
            scene_strength: if t.scene.is_empty() { 0.0 } else { 1.0 },
        }
    }

    fn read(g: &AppTheme) -> Self {
        Self {
            bg: g.get_bg(),
            sidebar: g.get_sidebar(),
            surface: g.get_surface(),
            surface_hover: g.get_surface_hover(),
            text: g.get_text(),
            text_muted: g.get_text_muted(),
            accent: g.get_accent(),
            accent_text: g.get_accent_text(),
            border: g.get_border(),
            glow_a: g.get_glow_a(),
            glow_b: g.get_glow_b(),
            glow_strength: g.get_glow_strength(),
            scene_strength: g.get_scene_strength(),
        }
    }

    fn write(&self, g: &AppTheme) {
        g.set_bg(self.bg);
        g.set_sidebar(self.sidebar);
        g.set_surface(self.surface);
        g.set_surface_hover(self.surface_hover);
        g.set_text(self.text);
        g.set_text_muted(self.text_muted);
        g.set_accent(self.accent);
        g.set_accent_text(self.accent_text);
        g.set_border(self.border);
        g.set_glow_a(self.glow_a);
        g.set_glow_b(self.glow_b);
        g.set_glow_strength(self.glow_strength);
        g.set_scene_strength(self.scene_strength);
    }

    fn mix(a: &Self, b: &Self, t: f32) -> Self {
        let m = |x: Color, y: Color| mix_color(x, y, t);
        Self {
            bg: m(a.bg, b.bg),
            sidebar: m(a.sidebar, b.sidebar),
            surface: m(a.surface, b.surface),
            surface_hover: m(a.surface_hover, b.surface_hover),
            text: m(a.text, b.text),
            text_muted: m(a.text_muted, b.text_muted),
            accent: m(a.accent, b.accent),
            accent_text: m(a.accent_text, b.accent_text),
            border: m(a.border, b.border),
            glow_a: m(a.glow_a, b.glow_a),
            glow_b: m(a.glow_b, b.glow_b),
            glow_strength: a.glow_strength + (b.glow_strength - a.glow_strength) * t,
            scene_strength: a.scene_strength + (b.scene_strength - a.scene_strength) * t,
        }
    }
}

fn mix_color(a: Color, b: Color, t: f32) -> Color {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color::from_argb_u8(
        l(a.alpha(), b.alpha()),
        l(a.red(), b.red()),
        l(a.green(), b.green()),
        l(a.blue(), b.blue()),
    )
}

fn readable_on(c: Color) -> Color {
    let lum = 0.2126 * c.red() as f32 + 0.7152 * c.green() as f32 + 0.0722 * c.blue() as f32;
    if lum > 150.0 {
        Color::from_rgb_u8(10, 10, 14)
    } else {
        Color::from_rgb_u8(255, 255, 255)
    }
}

thread_local! {
    static ANIMATION: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
}

/// Applies a theme with a color crossfade (call on the UI thread).
pub fn apply(app: &AppWindow, theme: &Theme, accent_override: Option<Color>, animate: bool) {
    let g = app.global::<AppTheme>();
    g.set_dark(theme.dark);
    // The scene itself switches at once; a new one fades in with the palette.
    let new_scene = g.get_scene() != theme.scene.as_str();
    g.set_scene(theme.scene.as_str().into());
    let target = Palette::from_theme(theme, accent_override);
    if !animate {
        target.write(&g);
        return;
    }
    let mut from = Palette::read(&g);
    if new_scene {
        from.scene_strength = 0.0;
    }
    let weak = app.as_weak();
    let start = Instant::now();
    let duration = Duration::from_millis(320);
    let timer = slint::Timer::default();
    let done = Rc::new(std::cell::Cell::new(false));
    let done2 = done.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(16), move || {
        if done2.get() {
            return;
        }
        let Some(app) = weak.upgrade() else { return };
        let t = (start.elapsed().as_secs_f32() / duration.as_secs_f32()).min(1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        Palette::mix(&from, &target, eased).write(&app.global::<AppTheme>());
        if t >= 1.0 {
            done2.set(true);
        }
    });
    ANIMATION.with(|a| *a.borrow_mut() = Some(timer));
}
