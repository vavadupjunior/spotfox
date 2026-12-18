use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::RwLock;
use rodio::Source;

pub const BAND_COUNT: usize = 6;
pub const BAND_HZ: [f32; BAND_COUNT] = [60.0, 150.0, 400.0, 1_000.0, 2_400.0, 15_000.0];
pub const MIN_GAIN_DB: f32 = -12.0;
pub const MAX_GAIN_DB: f32 = 12.0;
const BAND_Q: f32 = 1.4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqSettings {
    pub enabled: bool,
    pub preamp_db: f32,
    pub bands_db: [f32; BAND_COUNT],
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands_db: [0.0; BAND_COUNT],
        }
    }
}

impl EqSettings {
    pub fn sanitized(mut self) -> Self {
        self.preamp_db = clamp_db(self.preamp_db);
        for band in &mut self.bands_db {
            *band = clamp_db(*band);
        }
        self
    }

    pub fn preamp_gain(&self) -> f32 {
        10.0f32.powf(clamp_db(self.preamp_db) / 20.0)
    }
}

fn clamp_db(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(MIN_GAIN_DB, MAX_GAIN_DB)
    } else {
        0.0
    }
}

pub struct EqPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub preamp_db: f32,
    pub bands_db: [f32; BAND_COUNT],
}

pub const PRESETS: &[EqPreset] = &[
    EqPreset {
        id: "flat",
        label: "No adjustment",
        preamp_db: 0.0,
        bands_db: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    EqPreset {
        id: "acoustic",
        label: "Acoustic",
        preamp_db: 0.0,
        bands_db: [3.0, 3.0, 1.0, 1.0, 2.5, 2.0],
    },
    EqPreset {
        id: "bass_booster",
        label: "Bass booster",
        preamp_db: 0.0,
        bands_db: [6.0, 5.0, 3.0, 1.0, 0.0, 0.0],
    },
    EqPreset {
        id: "bass_reducer",
        label: "Bass reducer",
        preamp_db: 0.0,
        bands_db: [-6.0, -5.0, -3.0, -1.0, 0.0, 0.0],
    },
    EqPreset {
        id: "classical",
        label: "Classical",
        preamp_db: 0.0,
        bands_db: [4.0, 3.0, 1.0, 0.0, 2.0, 3.0],
    },
    EqPreset {
        id: "dance",
        label: "Dance",
        preamp_db: 0.0,
        bands_db: [4.0, 3.0, 0.0, 1.0, 3.0, 4.0],
    },
    EqPreset {
        id: "deep",
        label: "Deep",
        preamp_db: 0.0,
        bands_db: [5.0, 4.0, 2.0, 0.0, -1.0, -1.0],
    },
    EqPreset {
        id: "electronic",
        label: "Electronic",
        preamp_db: 0.0,
        bands_db: [4.0, 3.0, 1.0, 0.0, 2.0, 4.0],
    },
    EqPreset {
        id: "hip_hop",
        label: "Hip-hop",
        preamp_db: 0.0,
        bands_db: [5.0, 4.0, 0.0, 1.0, 2.0, 2.0],
    },
    EqPreset {
        id: "jazz",
        label: "Jazz",
        preamp_db: 0.0,
        bands_db: [3.0, 2.0, 0.0, 1.0, 2.0, 3.0],
    },
    EqPreset {
        id: "latin",
        label: "Latin",
        preamp_db: 0.0,
        bands_db: [3.0, 2.0, 0.0, 0.0, 2.0, 3.0],
    },
    EqPreset {
        id: "loudness",
        label: "Loudness",
        preamp_db: 0.0,
        bands_db: [5.0, 3.0, 0.0, 0.0, 2.0, 4.0],
    },
    EqPreset {
        id: "lounge",
        label: "Lounge",
        preamp_db: 0.0,
        bands_db: [3.0, 2.0, 0.0, 1.0, 2.0, 2.0],
    },
    EqPreset {
        id: "piano",
        label: "Piano",
        preamp_db: 0.0,
        bands_db: [2.0, 2.0, 1.0, 1.0, 3.0, 3.0],
    },
    EqPreset {
        id: "pop",
        label: "Pop",
        preamp_db: 0.0,
        bands_db: [-1.0, 1.0, 3.0, 4.0, 2.0, -1.0],
    },
    EqPreset {
        id: "rnb",
        label: "R&B",
        preamp_db: 0.0,
        bands_db: [4.0, 3.0, 1.0, 0.0, 2.0, 3.0],
    },
    EqPreset {
        id: "rock",
        label: "Rock",
        preamp_db: 0.0,
        bands_db: [5.0, 4.0, 1.0, -1.0, 2.0, 4.0],
    },
    EqPreset {
        id: "small_speakers",
        label: "Small speakers",
        preamp_db: 0.0,
        bands_db: [5.0, 4.0, 2.0, 0.0, 3.0, 4.0],
    },
    EqPreset {
        id: "spoken_word",
        label: "Spoken word",
        preamp_db: 0.0,
        bands_db: [-3.0, -2.0, 0.0, 3.0, 4.0, 2.0],
    },
    EqPreset {
        id: "treble_booster",
        label: "Treble booster",
        preamp_db: 0.0,
        bands_db: [0.0, 0.0, 0.0, 2.0, 4.0, 6.0],
    },
];

pub fn preset_by_id(id: &str) -> Option<(f32, [f32; BAND_COUNT])> {
    PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(id))
        .map(|p| (p.preamp_db, p.bands_db))
}

pub fn preset_label(id: &str) -> &'static str {
    PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(id))
        .map(|p| p.label)
        .unwrap_or("Custom")
}

pub fn matching_preset_id(settings: &EqSettings) -> &'static str {
    PRESETS
        .iter()
        .find(|p| {
            (p.preamp_db - settings.preamp_db).abs() < 0.05
                && p.bands_db
                    .iter()
                    .zip(settings.bands_db.iter())
                    .all(|(a, b)| (a - b).abs() < 0.05)
        })
        .map(|p| p.id)
        .unwrap_or("custom")
}

struct EqShared {
    settings: RwLock<EqSettings>,
    revision: AtomicU64,
}

#[derive(Clone)]
pub struct EqHandle(Arc<EqShared>);

impl EqHandle {
    pub fn new(settings: EqSettings) -> Self {
        Self(Arc::new(EqShared {
            settings: RwLock::new(settings.sanitized()),
            revision: AtomicU64::new(1),
        }))
    }

    pub fn set(&self, settings: EqSettings) {
        *self.0.settings.write() = settings.sanitized();
        self.0.revision.fetch_add(1, Ordering::Release);
    }

    pub fn settings(&self) -> EqSettings {
        *self.0.settings.read()
    }

    fn revision(&self) -> u64 {
        self.0.revision.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy)]
struct BiquadCoefs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl BiquadCoefs {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    fn peaking(freq: f32, sample_rate: f32, gain_db: f32, q: f32) -> Self {
        if gain_db.abs() < 0.001 || freq <= 0.0 || freq >= sample_rate * 0.48 {
            return Self::identity();
        }
        let a = 10.0f32.powf(gain_db / 40.0);
        let w0 = std::f32::consts::TAU * freq / sample_rate;
        let (sin_w0, cos_w0) = w0.sin_cos();
        let alpha = sin_w0 / (2.0 * q);
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    #[inline]
    fn process(&self, x: f32, state: &mut BiquadState) -> f32 {
        let y = self.b0 * x + state.z1;
        state.z1 = self.b1 * x - self.a1 * y + state.z2;
        state.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

/// Adapts the i16 Ogg decoder to the normalized f32 pipeline shared with the
/// FLAC decoder.
pub struct I16ToF32<S> {
    inner: S,
}

impl<S> I16ToF32<S> {
    pub fn new(inner: S) -> Self {
        Self { inner }
    }
}

impl<S: Iterator<Item = i16>> Iterator for I16ToF32<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        self.inner.next().map(|s| s as f32 / 32768.0)
    }
}

impl<S: Source<Item = i16>> Source for I16ToF32<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.inner.total_duration()
    }
}

pub struct ProcessedSource<S> {
    inner: S,
    channels: usize,
    sample_rate: f32,
    gain: f32,
    eq: EqHandle,
    eq_revision: u64,
    eq_active: bool,
    preamp_gain: f32,
    coeffs: [BiquadCoefs; BAND_COUNT],
    states: Vec<[BiquadState; BAND_COUNT]>,
    channel: usize,
}

impl<S: Source<Item = f32>> ProcessedSource<S> {
    pub fn new(inner: S, gain: f32, eq: EqHandle) -> Self {
        let channels = inner.channels().max(1) as usize;
        let sample_rate = inner.sample_rate().max(1) as f32;
        let gain = if gain.is_finite() && gain > 0.0 { gain } else { 1.0 };
        let mut source = Self {
            inner,
            channels,
            sample_rate,
            gain,
            eq,
            eq_revision: 0,
            eq_active: false,
            preamp_gain: 1.0,
            coeffs: [BiquadCoefs::identity(); BAND_COUNT],
            states: vec![[BiquadState::default(); BAND_COUNT]; channels],
            channel: 0,
        };
        let settings = source.eq.settings();
        let revision = source.eq.revision();
        source.apply_settings(settings, revision);
        source
    }

    fn apply_settings(&mut self, settings: EqSettings, revision: u64) {
        let was_active = self.eq_active;
        let settings = settings.sanitized();
        let has_gain = settings.preamp_db.abs() > 0.001 || settings.bands_db.iter().any(|g| g.abs() > 0.001);
        self.eq_active = settings.enabled && has_gain;
        self.preamp_gain = settings.preamp_gain();
        for (i, coefs) in self.coeffs.iter_mut().enumerate() {
            *coefs = BiquadCoefs::peaking(BAND_HZ[i], self.sample_rate, settings.bands_db[i], BAND_Q);
        }
        if self.eq_active != was_active {
            for channel in &mut self.states {
                *channel = [BiquadState::default(); BAND_COUNT];
            }
        }
        self.eq_revision = revision;
    }
}

impl<S: Source<Item = f32>> Iterator for ProcessedSource<S> {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        let sample = self.inner.next()?;
        let revision = self.eq.revision();
        if revision != self.eq_revision {
            let settings = self.eq.settings();
            self.apply_settings(settings, revision);
        }
        let mut out = sample * self.gain;
        if self.eq_active {
            out *= self.preamp_gain;
            let channel = self.channel;
            for (coefs, state) in self.coeffs.iter().zip(self.states[channel].iter_mut()) {
                out = coefs.process(out, state);
            }
        }
        self.channel += 1;
        if self.channel >= self.channels {
            self.channel = 0;
        }
        Some(out.clamp(-1.0, 1.0))
    }
}

impl<S: Source<Item = f32>> Source for ProcessedSource<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.channels as u16
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate as u32
    }

    fn total_duration(&self) -> Option<std::time::Duration> {
        self.inner.total_duration()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    fn sine_rms_after(coefs: &[BiquadCoefs], freq: f32, input: &[f32]) -> f32 {
        let mut states = vec![BiquadState::default(); coefs.len()];
        let mut sum = 0.0f32;
        let mut count = 0usize;
        for &x in input.iter().skip(4096) {
            let mut y = x;
            for (c, s) in coefs.iter().zip(states.iter_mut()) {
                y = c.process(y, s);
            }
            sum += y * y;
            count += 1;
        }
        let _ = freq;
        (sum / count.max(1) as f32).sqrt()
    }

    #[test]
    fn peaking_band_boosts_center_frequency() {
        let sr = 44_100.0;
        let input: Vec<f32> = (0..10_000)
            .map(|i| (std::f32::consts::TAU * 1_000.0 * i as f32 / sr).sin() * 0.25)
            .collect();
        let flat = [BiquadCoefs::identity()];
        let boosted = [BiquadCoefs::peaking(1_000.0, sr, 6.0, BAND_Q)];
        let dry = sine_rms_after(&flat, 1_000.0, &input);
        let wet = sine_rms_after(&boosted, 1_000.0, &input);
        let db = 20.0 * (wet / dry).log10();
        assert!((5.5..=6.5).contains(&db), "boost was {db} dB");
    }

    #[test]
    fn presets_and_sanitizing_work() {
        let (preamp, bands) = preset_by_id("bass_booster").unwrap();
        let settings = EqSettings {
            enabled: true,
            preamp_db: preamp,
            bands_db: bands,
        };
        assert_eq!(matching_preset_id(&settings), "bass_booster");
        let clamped = EqSettings {
            enabled: true,
            preamp_db: 99.0,
            bands_db: [f32::NAN; BAND_COUNT],
        }
        .sanitized();
        assert_eq!(clamped.preamp_db, MAX_GAIN_DB);
        assert!(clamped.bands_db.iter().all(|g| *g == 0.0));
    }

    #[test]
    fn flat_source_is_transparent() {
        let samples = vec![-0.5f32, 0.0, 0.5, 0.1234];
        let inner = SamplesBuffer::new(1, 44_100, samples.clone());
        let mut out = ProcessedSource::new(inner, 1.0, EqHandle::new(EqSettings::default()));
        let values: Vec<f32> = out.by_ref().collect();
        for (src, got) in samples.iter().zip(values.iter()) {
            assert!((*got - *src).abs() < 1e-6);
        }
    }
}
