//! Ogg/Vorbis `rodio::Source` over `lewton`, seeking by granule position
//! (jumps straight to the right Ogg page).

use std::io::Cursor;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use lewton::inside_ogg::OggStreamReader;
use rodio::Source;

const NO_SEEK: u64 = u64::MAX;
const FFT_SIZE: usize = 512;
/// Minimum interval of the spectrum analysis (50 Hz max; long 1024/2048
/// packets keep exactly their original rate).
const SPECTRUM_INTERVAL_MS: u32 = 20;
/// How often the position is published (in interleaved samples).
pub(crate) const POSITION_STRIDE: u64 = 512;

struct SpectrumTables {
    window: [f32; FFT_SIZE],
    twiddle_re: [f32; FFT_SIZE / 2],
    twiddle_im: [f32; FFT_SIZE / 2],
}

static SPECTRUM_TABLES: LazyLock<SpectrumTables> = LazyLock::new(|| {
    let mut window = [0.0f32; FFT_SIZE];
    for (i, w) in window.iter_mut().enumerate() {
        *w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (FFT_SIZE as f32 - 1.0)).cos();
    }
    let mut twiddle_re = [0.0f32; FFT_SIZE / 2];
    let mut twiddle_im = [0.0f32; FFT_SIZE / 2];
    for k in 0..FFT_SIZE / 2 {
        let angle = -std::f32::consts::TAU * k as f32 / FFT_SIZE as f32;
        twiddle_re[k] = angle.cos();
        twiddle_im[k] = angle.sin();
    }
    SpectrumTables {
        window,
        twiddle_re,
        twiddle_im,
    }
});

/// Levels (0..1) of the 4 spectrum bands, shared between the audio decoder and the UI.
pub struct SpectrumLevels {
    bands: [AtomicU32; 4],
}

impl SpectrumLevels {
    pub fn new() -> Self {
        Self {
            bands: [
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
            ],
        }
    }

    fn set(&self, levels: [f32; 4]) {
        for (slot, value) in self.bands.iter().zip(levels) {
            slot.store(value.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn get(&self) -> [f32; 4] {
        [
            f32::from_bits(self.bands[0].load(Ordering::Relaxed)),
            f32::from_bits(self.bands[1].load(Ordering::Relaxed)),
            f32::from_bits(self.bands[2].load(Ordering::Relaxed)),
            f32::from_bits(self.bands[3].load(Ordering::Relaxed)),
        ]
    }
}

impl Default for SpectrumLevels {
    fn default() -> Self {
        Self::new()
    }
}

fn fft_radix2(re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
    let n = FFT_SIZE;
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let tables = &*SPECTRUM_TABLES;
    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let step = n / len;
        let mut start = 0;
        while start < n {
            for k in 0..half {
                let t = k * step;
                let w_re = tables.twiddle_re[t];
                let w_im = tables.twiddle_im[t];
                let u_re = re[start + k];
                let u_im = im[start + k];
                let v_re = re[start + k + half] * w_re - im[start + k + half] * w_im;
                let v_im = re[start + k + half] * w_im + im[start + k + half] * w_re;
                re[start + k] = u_re + v_re;
                im[start + k] = u_im + v_im;
                re[start + k + half] = u_re - v_re;
                im[start + k + half] = u_im - v_im;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Level in dBFS of each band from `filled` mono frames (the rest of the
/// buffer is treated as silence).
fn spectrum_from_mono(mono: &[f32; FFT_SIZE], filled: usize, sample_rate: u32) -> [f32; 4] {
    if filled == 0 || sample_rate == 0 {
        return [-120.0; 4];
    }
    let tables = &*SPECTRUM_TABLES;
    let mut re = [0.0f32; FFT_SIZE];
    let mut im = [0.0f32; FFT_SIZE];
    for i in 0..filled.min(FFT_SIZE) {
        re[i] = mono[i] * tables.window[i];
    }
    fft_radix2(&mut re, &mut im);
    let bin_hz = sample_rate as f32 / FFT_SIZE as f32;
    let edges = [(20.0, 250.0), (250.0, 1000.0), (1000.0, 4000.0), (4000.0, 16000.0)];
    let mut out = [-120.0f32; 4];
    for (b, (lo_hz, hi_hz)) in edges.iter().enumerate() {
        let lo = ((lo_hz / bin_hz).ceil() as usize).max(1).min(FFT_SIZE / 2 - 1);
        let hi = ((hi_hz / bin_hz).floor() as usize).max(lo + 1).min(FFT_SIZE / 2);
        let mut power = 0.0f32;
        for k in lo..hi {
            power += re[k] * re[k] + im[k] * im[k];
        }
        let amp = power.sqrt() * 4.0 / FFT_SIZE as f32;
        out[b] = 20.0 * amp.max(1e-6).log10();
    }
    out
}

/// Spectrum tracking: a sliding buffer of 512 mono frames plus smoothing,
/// shared by the Ogg and FLAC decoders.
pub(crate) struct SpectrumTracker {
    levels: Arc<SpectrumLevels>,
    sample_rate: u32,
    interval: u32,
    frames: u32,
    ring: [f32; FFT_SIZE],
    write: usize,
    filled: usize,
    smoothed: [f32; 4],
}

impl SpectrumTracker {
    pub(crate) fn new(sample_rate: u32, levels: Arc<SpectrumLevels>) -> Self {
        let interval = (sample_rate.saturating_mul(SPECTRUM_INTERVAL_MS) / 1000).max(1);
        Self {
            levels,
            sample_rate,
            interval,
            frames: interval,
            ring: [0.0; FFT_SIZE],
            write: 0,
            filled: 0,
            smoothed: [0.0; 4],
        }
    }

    pub(crate) fn reset(&mut self) {
        self.ring = [0.0; FFT_SIZE];
        self.write = 0;
        self.filled = 0;
        self.frames = self.interval;
    }

    fn flush(&mut self) {
        self.frames = 0;
        let start = if self.filled == FFT_SIZE { self.write } else { 0 };
        let mut mono = [0.0f32; FFT_SIZE];
        for (i, slot) in mono.iter_mut().take(self.filled).enumerate() {
            *slot = self.ring[(start + i) % FFT_SIZE];
        }
        let dbs = spectrum_from_mono(&mono, self.filled, self.sample_rate);
        const FLOOR_DB: f32 = -48.0;
        const CEIL_DB: f32 = -4.0;
        for b in 0..4 {
            let target = ((dbs[b] - FLOOR_DB) / (CEIL_DB - FLOOR_DB)).clamp(0.0, 1.0);
            let prev = self.smoothed[b];
            let factor = if target > prev { 0.6 } else { 0.22 };
            self.smoothed[b] = prev + (target - prev) * factor;
        }
        self.levels.set(self.smoothed);
    }

    fn push_samples(&mut self, frames: usize, mut mono: impl FnMut(usize) -> f32) {
        if frames == 0 {
            return;
        }
        for i in 0..frames {
            self.ring[self.write] = mono(i);
            self.write += 1;
            if self.write == FFT_SIZE {
                self.write = 0;
            }
        }
        self.filled = (self.filled + frames).min(FFT_SIZE);
        self.frames = self.frames.saturating_add(frames as u32);
        if self.frames >= self.interval {
            self.flush();
        }
    }

    pub(crate) fn push_i16(&mut self, samples: &[i16], channels: usize) {
        if channels == 0 {
            return;
        }
        let frames = samples.len() / channels;
        let ch = channels as f32;
        let mut i = 0usize;
        self.push_samples(frames, |_| {
            let mut sum = 0.0f32;
            for &s in &samples[i..i + channels] {
                sum += s as f32;
            }
            i += channels;
            sum / ch / 32768.0
        });
    }

    pub(crate) fn push_f32(&mut self, samples: &[f32], channels: usize) {
        if channels == 0 {
            return;
        }
        let frames = samples.len() / channels;
        let ch = channels as f32;
        let mut i = 0usize;
        self.push_samples(frames, |_| {
            let mut sum = 0.0f32;
            for &s in &samples[i..i + channels] {
                sum += s;
            }
            i += channels;
            sum / ch
        });
    }
}

/// Level in dBFS of each band (bass, low mids, high mids, treble).
#[cfg(test)]
fn compute_spectrum_db(samples: &[i16], channels: usize, sample_rate: u32) -> [f32; 4] {
    if channels == 0 || samples.len() < channels || sample_rate == 0 {
        return [-120.0; 4];
    }
    let frames = samples.len() / channels;
    let take = frames.min(FFT_SIZE);
    let start = frames - take;
    let mut mono = [0.0f32; FFT_SIZE];
    for i in 0..take {
        let mut sum = 0.0f32;
        let base = (start + i) * channels;
        for c in 0..channels {
            sum += samples[base + c] as f32;
        }
        mono[i] = sum / channels as f32 / 32768.0;
    }
    spectrum_from_mono(&mono, take, sample_rate)
}

/// Handle the app keeps on a playing source: its position and pending seeks.
/// The position counts the samples the audio output actually took (not a
/// stopwatch), so pausing, resuming and seeking cannot make it drift.
#[derive(Clone)]
pub struct Transport {
    seek_target: Arc<AtomicU64>,
    position_ms: Arc<AtomicU64>,
}

impl Transport {
    pub(crate) fn new() -> Self {
        Self {
            seek_target: Arc::new(AtomicU64::new(NO_SEEK)),
            position_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Asks the source to jump to `ms`. It does so the next time the output
    /// asks it for a sample (so, while paused, only once playback resumes).
    pub fn seek(&self, ms: u64) {
        self.seek_target.store(ms.min(NO_SEEK - 1), Ordering::Release);
    }

    /// Where playback is, in milliseconds. A seek the source has not carried
    /// out yet already counts: asking right after `seek(ms)` answers `ms`.
    pub fn position_ms(&self) -> u64 {
        match self.seek_target.load(Ordering::Acquire) {
            NO_SEEK => self.position_ms.load(Ordering::Acquire),
            target => target,
        }
    }

    /// The seek waiting to be carried out, if any (source side).
    pub(crate) fn pending_seek(&self) -> Option<u64> {
        match self.seek_target.load(Ordering::Acquire) {
            NO_SEEK => None,
            target => Some(target),
        }
    }

    /// Publishes the position reached, then clears the seek that led there,
    /// in that order: a reader never sees the old position with no seek
    /// pending. A newer seek asked meanwhile stays pending.
    pub(crate) fn seek_done(&self, target: u64, position_ms: u64) {
        self.position_ms.store(position_ms, Ordering::Release);
        let _ = self
            .seek_target
            .compare_exchange(target, NO_SEEK, Ordering::AcqRel, Ordering::Acquire);
    }

    pub(crate) fn set_position(&self, position_ms: u64) {
        self.position_ms.store(position_ms, Ordering::Release);
    }
}

/// Milliseconds of audio in `samples` interleaved samples.
pub(crate) fn samples_to_ms(samples: u64, channels: u16, sample_rate: u32) -> u64 {
    let per_second = channels.max(1) as u64 * sample_rate.max(1) as u64;
    samples * 1000 / per_second
}

/// OGG payload shared with the reader; cloning this cursor is an Arc bump,
/// never a copy of the whole track.
struct SharedOgg(Arc<Vec<u8>>);

impl AsRef<[u8]> for SharedOgg {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

/// A seekable OGG/Vorbis source for rodio.
pub struct OggVorbisSource {
    reader: OggStreamReader<Cursor<SharedOgg>>,
    data: Arc<Vec<u8>>,
    current_samples: Vec<i16>,
    sample_pos: usize,
    channels: u16,
    sample_rate: u32,
    transport: Transport,
    /// Position of the last seek (0 at the start), and the interleaved
    /// samples handed to the output since then.
    anchor_ms: u64,
    emitted: u64,
    spectrum: SpectrumTracker,
}

impl OggVorbisSource {
    pub fn new(ogg_data: Arc<Vec<u8>>, spectrum: Arc<SpectrumLevels>) -> Result<(Self, Transport), String> {
        let cursor = Cursor::new(SharedOgg(ogg_data.clone()));
        let reader = OggStreamReader::new(cursor).map_err(|e| format!("OGG init: {e}"))?;

        let channels = reader.ident_hdr.audio_channels as u16;
        let sample_rate = reader.ident_hdr.audio_sample_rate;

        let transport = Transport::new();

        Ok((
            Self {
                reader,
                data: ogg_data,
                current_samples: Vec::new(),
                sample_pos: 0,
                channels,
                sample_rate,
                transport: transport.clone(),
                anchor_ms: 0,
                emitted: 0,
                spectrum: SpectrumTracker::new(sample_rate, spectrum),
            },
            transport,
        ))
    }

    fn position_ms(&self) -> u64 {
        self.anchor_ms + samples_to_ms(self.emitted, self.channels, self.sample_rate)
    }

    fn reset_to_start(&mut self) {
        let cursor = Cursor::new(SharedOgg(self.data.clone()));
        match OggStreamReader::new(cursor) {
            Ok(new_reader) => {
                self.reader = new_reader;
                self.current_samples.clear();
                self.sample_pos = 0;
                self.spectrum.reset();
                log::debug!("OGG seek to start (reader re-created)");
            }
            Err(e) => log::warn!("OGG reset failed: {e}"),
        }
    }

    /// Seeks to `ms` and returns where the audio really is now (0 when the
    /// reader had to be re-created).
    fn do_seek(&mut self, ms: u64) -> u64 {
        let target_granule = (ms * self.sample_rate as u64) / 1000;
        // Going back to the very start: seek_absgp_pg(0) lands on the header
        // pages and the Vorbis decoder then fails, so just re-create the reader.
        if target_granule == 0 {
            self.reset_to_start();
            return 0;
        }

        // lewton's seek_absgp_pg does a bisection seek through OGG pages
        match self.reader.seek_absgp_pg(target_granule) {
            Ok(()) => {
                self.current_samples.clear();
                self.sample_pos = 0;
                self.spectrum.reset();
                log::debug!("OGG seek to {ms}ms (granule {target_granule})");
                ms
            }
            Err(e) => {
                log::warn!("OGG seek failed: {e}, re-creating reader");
                self.reset_to_start();
                0
            }
        }
    }

    fn decode_next_packet(&mut self) -> bool {
        match self.reader.read_dec_packet_itl() {
            Ok(Some(samples)) => {
                self.current_samples = samples;
                self.sample_pos = 0;
                self.spectrum.push_i16(&self.current_samples, self.channels as usize);
                true
            }
            Ok(None) => false,
            Err(e) => {
                log::warn!("OGG decode error: {e}");
                false
            }
        }
    }
}

impl Iterator for OggVorbisSource {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        loop {
            // Seek and position are checked at packet boundaries and every
            // POSITION_STRIDE samples instead of on every single sample.
            if self.sample_pos == 0
                || self.sample_pos >= self.current_samples.len()
                || (self.emitted & (POSITION_STRIDE - 1)) == 0
            {
                if let Some(target) = self.transport.pending_seek() {
                    let actual = self.do_seek(target);
                    self.anchor_ms = actual;
                    self.emitted = 0;
                    self.transport.seek_done(target, actual);
                    continue;
                }
                self.transport.set_position(self.position_ms());
            }

            if self.sample_pos < self.current_samples.len() {
                let sample = self.current_samples[self.sample_pos];
                self.sample_pos += 1;
                self.emitted += 1;
                return Some(sample);
            }
            if !self.decode_next_packet() {
                self.transport.set_position(self.position_ms());
                return None;
            }
        }
    }
}

impl Source for OggVorbisSource {
    fn current_frame_len(&self) -> Option<usize> {
        if self.current_samples.is_empty() {
            None
        } else {
            Some(self.current_samples.len() - self.sample_pos)
        }
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_interleaved(freq: f32, amplitude: f32, frames: usize) -> Vec<i16> {
        let mut out = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = (amplitude * (std::f32::consts::TAU * freq * i as f32 / 44_100.0).sin() * 32767.0) as i16;
            out.push(v);
            out.push(v);
        }
        out
    }

    #[test]
    fn position_follows_the_samples_played() {
        // One second of stereo at 44.1 kHz is 88 200 interleaved samples.
        assert_eq!(samples_to_ms(0, 2, 44_100), 0);
        assert_eq!(samples_to_ms(88_200, 2, 44_100), 1000);
        assert_eq!(samples_to_ms(44_100, 2, 44_100), 500);
        assert_eq!(samples_to_ms(44_100, 1, 44_100), 1000);
        // Three hours in: no overflow, no drift.
        assert_eq!(samples_to_ms(88_200 * 10_800, 2, 44_100), 10_800_000);
    }

    #[test]
    fn a_seek_counts_at_once_and_until_the_source_has_done_it() {
        let t = Transport::new();
        t.set_position(42_000);
        assert_eq!(t.position_ms(), 42_000);

        // Asked while paused: the source is not running, yet the position is already the target.
        t.seek(90_000);
        assert_eq!(t.position_ms(), 90_000);
        assert_eq!(t.pending_seek(), Some(90_000));

        // The source carries it out: same answer, nothing pending.
        t.seek_done(90_000, 90_000);
        assert_eq!(t.pending_seek(), None);
        assert_eq!(t.position_ms(), 90_000);
    }

    #[test]
    fn a_newer_seek_survives_the_end_of_an_older_one() {
        let t = Transport::new();
        t.seek(10_000);
        // The source starts on 10 s; meanwhile the user drags again.
        t.seek(70_000);
        t.seek_done(10_000, 10_000);
        assert_eq!(t.pending_seek(), Some(70_000));
        assert_eq!(t.position_ms(), 70_000);
    }

    /// End to end on a real file, when the fixture is present
    /// (`tests/fixtures/test_output.ogg`): play, "pause", seek, play again.
    #[test]
    fn the_source_reports_where_it_is() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("test_output.ogg");
        let Ok(data) = std::fs::read(&path) else {
            eprintln!("skipped: no {}", path.display());
            return;
        };
        let (mut src, transport) =
            OggVorbisSource::new(Arc::new(data), Arc::new(SpectrumLevels::new())).expect("a Vorbis file");
        let per_second = src.channels() as usize * src.sample_rate() as usize;
        let mut play = |seconds: usize| (0..per_second * seconds).all(|_| src.next().is_some());

        assert_eq!(transport.position_ms(), 0);
        if !play(2) {
            eprintln!("skipped: the file is shorter than 2 s");
            return;
        }
        let p = transport.position_ms();
        assert!((1_985..=2_000).contains(&p), "after 2 s of audio: {p} ms");

        // Paused: the output takes no samples, so the position holds, however long the pause.
        assert_eq!(transport.position_ms(), p);
        // A seek asked while paused shows at once, though the decoder has not moved yet.
        transport.seek(10_000);
        assert_eq!(transport.position_ms(), 10_000);

        // Resumed: it carries on from there.
        if !play(1) {
            eprintln!("skipped: the file is shorter than 11 s");
            return;
        }
        let p = transport.position_ms();
        assert!((10_985..=11_000).contains(&p), "1 s after seeking to 10 s: {p} ms");
    }

    #[test]
    fn spectrum_bass_dominates_low_tone() {
        let samples = sine_interleaved(80.0, 0.5, 1024);
        let b = compute_spectrum_db(&samples, 2, 44_100);
        assert!(b[0] > -15.0, "bass={:?}", b);
        assert!(b[0] > b[3] + 20.0, "bass={:?}", b);
    }

    #[test]
    fn spectrum_treble_dominates_high_tone() {
        let samples = sine_interleaved(6_000.0, 0.5, 1024);
        let b = compute_spectrum_db(&samples, 2, 44_100);
        assert!(b[3] > -15.0, "treble={:?}", b);
        assert!(b[3] > b[0] + 20.0, "treble={:?}", b);
    }
}
