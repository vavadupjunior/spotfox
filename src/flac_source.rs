//! FLAC decoder backed by Symphonia, with native seek for gapless playback.

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use rodio::Source;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use crate::ogg_source::{POSITION_STRIDE, SpectrumLevels, SpectrumTracker, Transport, samples_to_ms};

struct SharedFlac(Arc<Vec<u8>>);

impl AsRef<[u8]> for SharedFlac {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

type Opened = (Box<dyn FormatReader>, Box<dyn Decoder>, u32, u32, u16);

fn open_flac(data: &Arc<Vec<u8>>) -> Result<Opened, String> {
    let cursor = Cursor::new(SharedFlac(data.clone()));
    let mss = MediaSourceStream::new(Box::new(cursor), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    hint.with_extension("flac");
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| format!("FLAC probe: {e}"))?;
    let format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "FLAC: no audio track".to_string())?;
    let track_id = track.id;
    let sample_rate = track
        .codec_params
        .sample_rate
        .ok_or_else(|| "FLAC: unknown sample rate".to_string())?;
    let channels = track
        .codec_params
        .channels
        .map(|c| c.count())
        .filter(|c| *c > 0)
        .unwrap_or(2) as u16;
    let decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("FLAC decoder: {e}"))?;
    Ok((format, decoder, track_id, sample_rate, channels))
}

/// A seekable FLAC source for rodio.
pub struct FlacSource {
    data: Arc<Vec<u8>>,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    channels: u16,
    sample_rate: u32,
    current_samples: Vec<f32>,
    sample_pos: usize,
    pending_skip_frames: usize,
    /// A seek went past the end: the track is over.
    exhausted: bool,
    transport: Transport,
    anchor_ms: u64,
    emitted: u64,
    spectrum: SpectrumTracker,
    levels: Arc<SpectrumLevels>,
}

impl FlacSource {
    pub fn new(flac_data: Arc<Vec<u8>>, spectrum: Arc<SpectrumLevels>) -> Result<(Self, Transport), String> {
        let (format, decoder, track_id, sample_rate, channels) = open_flac(&flac_data)?;
        let transport = Transport::new();
        Ok((
            Self {
                data: flac_data,
                format,
                decoder,
                track_id,
                channels,
                sample_rate,
                current_samples: Vec::new(),
                sample_pos: 0,
                pending_skip_frames: 0,
                exhausted: false,
                transport: transport.clone(),
                anchor_ms: 0,
                emitted: 0,
                spectrum: SpectrumTracker::new(sample_rate, spectrum.clone()),
                levels: spectrum,
            },
            transport,
        ))
    }

    fn position_ms(&self) -> u64 {
        self.anchor_ms + samples_to_ms(self.emitted, self.channels, self.sample_rate)
    }

    fn reset_to_start(&mut self) {
        match open_flac(&self.data) {
            Ok((format, decoder, track_id, sample_rate, channels)) => {
                self.format = format;
                self.decoder = decoder;
                self.track_id = track_id;
                self.sample_rate = sample_rate;
                self.channels = channels;
                self.current_samples.clear();
                self.sample_pos = 0;
                self.pending_skip_frames = 0;
                self.exhausted = false;
                self.spectrum = SpectrumTracker::new(self.sample_rate, self.levels.clone());
                log::debug!("FLAC seek to start (reader re-created)");
            }
            Err(e) => log::warn!("FLAC reset failed: {e}"),
        }
    }

    /// Seeks to `ms` and returns where the audio really is now: `ms`, 0 when
    /// the stream had to be reopened, or `ms` with the source exhausted when
    /// the target is past the end (the track then ends normally).
    fn do_seek(&mut self, ms: u64) -> u64 {
        let target_frames = ((ms as u128 * self.sample_rate as u128) / 1000) as u64;
        if target_frames == 0 {
            self.reset_to_start();
            return 0;
        }
        let time = Time::new(ms / 1000, (ms % 1000) as f64 / 1000.0);
        match self.format.seek(
            SeekMode::Accurate,
            SeekTo::Time {
                time,
                track_id: Some(self.track_id),
            },
        ) {
            Ok(seeked) => {
                self.decoder.reset();
                self.current_samples.clear();
                self.sample_pos = 0;
                self.pending_skip_frames = target_frames.saturating_sub(seeked.actual_ts) as usize;
                self.spectrum.reset();
                log::debug!(
                    "FLAC seek to {ms}ms (actual_ts={}, skip_frames={})",
                    seeked.actual_ts,
                    self.pending_skip_frames
                );
                ms
            }
            Err(Error::SeekError(symphonia::core::errors::SeekErrorKind::OutOfRange)) => {
                log::debug!("FLAC seek to {ms}ms is past the end");
                self.exhausted = true;
                ms
            }
            Err(e) => {
                log::warn!("FLAC seek failed: {e}, re-creating reader");
                self.reset_to_start();
                0
            }
        }
    }

    fn decode_next_packet(&mut self) -> bool {
        loop {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(Error::IoError(_)) => return false,
                Err(Error::DecodeError(e)) => {
                    log::warn!("FLAC demux error: {e}");
                    return false;
                }
                Err(e) => {
                    log::warn!("FLAC demux error: {e}");
                    return false;
                }
            };
            if packet.track_id() != self.track_id {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(Error::IoError(_)) => continue,
                Err(Error::DecodeError(e)) => {
                    log::warn!("FLAC decode error: {e}");
                    continue;
                }
                Err(e) => {
                    log::warn!("FLAC decode error: {e}");
                    return false;
                }
            };
            let spec = *decoded.spec();
            let channels = spec.channels.count();

            // Plain 16-bit FLAC is decoded to S32 left-justified by Symphonia;
            // SampleBuffer<f32> normalizes every depth to [-1, 1] without
            // down-converting the 24-bit streams.
            let mut buf = SampleBuffer::<f32>::new(decoded.frames() as u64, spec);
            buf.copy_interleaved_ref(decoded);
            let samples = buf.samples();
            if samples.is_empty() {
                continue;
            }
            let ch = channels.max(1);
            let mut start = 0usize;
            if self.pending_skip_frames > 0 {
                let want = self.pending_skip_frames.saturating_mul(ch);
                let skip = want.min(samples.len());
                self.pending_skip_frames -= skip / ch;
                start = skip;
            }
            if start >= samples.len() {
                continue;
            }
            self.current_samples.clear();
            self.current_samples.extend_from_slice(&samples[start..]);
            self.sample_pos = 0;
            self.spectrum.push_f32(&self.current_samples, self.channels as usize);
            return true;
        }
    }
}

impl Iterator for FlacSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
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
            if self.exhausted {
                return None;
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

impl Source for FlacSource {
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

/// Decode a whole FLAC stream to interleaved i16 (used by Save as MP3).
pub fn decode_flac_to_i16(bytes: &[u8]) -> anyhow::Result<(Vec<i16>, u32, u8)> {
    let data = Arc::new(bytes.to_vec());
    let spectrum = Arc::new(SpectrumLevels::new());
    let (mut source, _transport) = FlacSource::new(data, spectrum).map_err(|e| anyhow::anyhow!("{e}"))?;
    let sample_rate = source.sample_rate();
    let channels = source.channels();
    let mut pcm = Vec::new();
    for sample in &mut source {
        pcm.push((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16);
    }
    if pcm.is_empty() {
        anyhow::bail!("FLAC decoding: no audio data");
    }
    Ok((pcm, sample_rate, channels as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_flac_fixture_decodes_and_seeks() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("test_tone.flac");
        let Ok(data) = std::fs::read(&path) else {
            eprintln!("skipped: no {}", path.display());
            return;
        };
        let (mut source, transport) = FlacSource::new(Arc::new(data), Arc::new(SpectrumLevels::new())).expect("FLAC");
        assert!(source.sample_rate() > 0);
        assert!(source.channels() > 0);
        let first = source.next().expect("first sample");
        assert!(first.abs() <= 1.0);
        transport.seek(1_000);
        let per_second = source.channels() as usize * source.sample_rate() as usize;
        for _ in 0..per_second {
            assert!(source.next().is_some());
        }
        let pos = transport.position_ms();
        assert!((1_985..=2_000).contains(&pos), "after seek + 1 s: {pos} ms");
    }
}
