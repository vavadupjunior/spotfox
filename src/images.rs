//! Downloading, decoding and in-memory caching of cover art.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use parking_lot::Mutex;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use tokio::sync::Semaphore;

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

const MAX_CACHE_BYTES: usize = 48 * 1024 * 1024;

#[derive(Clone)]
pub struct Loaded {
    pub pixels: Pixels,
    /// Dominant color (r, g, b).
    pub color: (u8, u8, u8),
}

struct Cache {
    map: HashMap<String, Loaded>,
    order: VecDeque<String>,
    bytes: usize,
}

pub struct ImageLoader {
    http: reqwest::Client,
    cache: Mutex<Cache>,
    permits: Semaphore,
}

impl ImageLoader {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .expect("HTTP client"),
            cache: Mutex::new(Cache {
                map: HashMap::new(),
                order: VecDeque::new(),
                bytes: 0,
            }),
            permits: Semaphore::new(8),
        })
    }

    /// An image already decoded in memory, without waiting or sending a new request.
    pub fn cached(&self, url: &str, size: u32) -> Option<Loaded> {
        if url.is_empty() {
            return None;
        }
        let key = format!("{size}|{url}");
        self.cache.lock().map.get(&key).cloned()
    }

    /// Loads an image scaled down to at most `size` pixels per side.
    pub async fn load(&self, url: &str, size: u32) -> Option<Loaded> {
        if url.is_empty() {
            return None;
        }
        let key = format!("{size}|{url}");
        if let Some(hit) = self.cache.lock().map.get(&key) {
            return Some(hit.clone());
        }
        let _permit = self.permits.acquire().await.ok()?;
        if let Some(hit) = self.cache.lock().map.get(&key) {
            return Some(hit.clone());
        }
        let bytes = match self.http.get(url).send().await.and_then(|r| r.error_for_status()) {
            Ok(r) => r.bytes().await.ok()?,
            Err(e) => {
                log::debug!("image {url}: {e}");
                return None;
            }
        };
        let loaded = tokio::task::spawn_blocking(move || decode(&bytes, size))
            .await
            .ok()
            .flatten()?;

        let mut cache = self.cache.lock();
        let cost = (loaded.pixels.width() * loaded.pixels.height() * 4) as usize;
        cache.bytes += cost;
        // Two loads of the same image can finish together: the second replaces
        // the first, which must leave the byte count (and appear once in order).
        match cache.map.insert(key.clone(), loaded.clone()) {
            Some(old) => cache.bytes -= (old.pixels.width() * old.pixels.height() * 4) as usize,
            None => cache.order.push_back(key),
        }
        while cache.bytes > MAX_CACHE_BYTES {
            let Some(old) = cache.order.pop_front() else { break };
            if let Some(img) = cache.map.remove(&old) {
                cache.bytes -= (img.pixels.width() * img.pixels.height() * 4) as usize;
            }
        }
        Some(loaded)
    }
}

fn decode(bytes: &[u8], size: u32) -> Option<Loaded> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > size || img.height() > size {
        img.resize(size, size, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let color = dominant_color(&rgba);
    let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height());
    Some(Loaded { pixels, color })
}

/// Dominant color: a weighted average that favors saturated hues.
fn dominant_color(img: &image::RgbaImage) -> (u8, u8, u8) {
    let (mut r, mut g, mut b, mut w) = (0f64, 0f64, 0f64, 0f64);
    let step = ((img.width() * img.height()) / 4096).max(1) as usize;
    for px in img.pixels().step_by(step) {
        let [pr, pg, pb, _] = px.0;
        let (h_max, h_min) = (pr.max(pg).max(pb) as f64, pr.min(pg).min(pb) as f64);
        let sat = if h_max > 0.0 { (h_max - h_min) / h_max } else { 0.0 };
        let lum = h_max / 255.0;
        // Near-black and near-white pixels are left out.
        let weight = 0.05 + sat * sat * 3.0 * (1.0 - (lum - 0.55).abs());
        r += pr as f64 * weight;
        g += pg as f64 * weight;
        b += pb as f64 * weight;
        w += weight;
    }
    if w == 0.0 {
        return (60, 60, 80);
    }
    ((r / w) as u8, (g / w) as u8, (b / w) as u8)
}

/// Darkens/adjusts a color into a header background that stays readable with white text.
pub fn header_color((r, g, b): (u8, u8, u8)) -> slint::Color {
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let (r, g, b) = hsl_to_rgb(h, (s * 0.9).min(0.75), l.clamp(0.22, 0.38));
    slint::Color::from_rgb_u8(r, g, b)
}

/// A vivid accent derived from a color, suited to a dark or light background.
pub fn accent_from((r, g, b): (u8, u8, u8), dark_theme: bool) -> slint::Color {
    let (h, s, _) = rgb_to_hsl(r, g, b);
    let s = if s < 0.12 { 0.0 } else { s.max(0.55) };
    let l = if dark_theme { 0.66 } else { 0.42 };
    let (r, g, b) = hsl_to_rgb(h, s, l);
    slint::Color::from_rgb_u8(r, g, b)
}

pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f64::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

pub fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };
    (f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
}
