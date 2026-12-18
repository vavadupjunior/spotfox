//! Audio engine: the rodio sink, the track sources and how a track starts.

use super::*;

pub(super) enum PpCmd {
    Stop,
    Pause,
    Resume,
    Volume(f32),
    Speed(f32),
    Append(TrackSource),
}

/// Clamps playback speed to 0.5x..2x, rounded to hundredths; 1x if not finite.
pub fn clamp_speed(speed: f32) -> f32 {
    if speed.is_finite() {
        (speed.clamp(0.5, 2.0) * 100.0).round() / 100.0
    } else {
        1.0
    }
}

pub(super) enum TrackInner {
    Ogg(eq::ProcessedSource<eq::I16ToF32<crate::ogg_source::OggVorbisSource>>),
    Flac(eq::ProcessedSource<crate::flac_source::FlacSource>),
}

impl Iterator for TrackInner {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        match self {
            TrackInner::Ogg(source) => source.next(),
            TrackInner::Flac(source) => source.next(),
        }
    }
}

impl Source for TrackInner {
    fn current_frame_len(&self) -> Option<usize> {
        match self {
            TrackInner::Ogg(source) => source.current_frame_len(),
            TrackInner::Flac(source) => source.current_frame_len(),
        }
    }

    fn channels(&self) -> u16 {
        match self {
            TrackInner::Ogg(source) => source.channels(),
            TrackInner::Flac(source) => source.channels(),
        }
    }

    fn sample_rate(&self) -> u32 {
        match self {
            TrackInner::Ogg(source) => source.sample_rate(),
            TrackInner::Flac(source) => source.sample_rate(),
        }
    }

    fn total_duration(&self) -> Option<Duration> {
        match self {
            TrackInner::Ogg(source) => source.total_duration(),
            TrackInner::Flac(source) => source.total_duration(),
        }
    }
}

pub(super) struct TrackSource {
    pub(super) inner: crate::stretch::Stretched<TrackInner>,
    pub(super) seq: u64,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) cmd_tx: UnboundedSender<Cmd>,
    pub(super) started: bool,
    pub(super) ended: bool,
}

impl Iterator for TrackSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.cancel.load(Ordering::Relaxed) {
            return None;
        }
        if !self.started {
            self.started = true;
            let _ = self.cmd_tx.send(Cmd::SourceStarted(self.seq));
        }
        match self.inner.next() {
            Some(sample) => Some(sample),
            None => {
                if !self.ended {
                    self.ended = true;
                    let _ = self.cmd_tx.send(Cmd::SourceEnded(self.seq));
                }
                None
            }
        }
    }
}

impl Source for TrackSource {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

pub(super) fn build_track_source(
    audio: Vec<u8>,
    gain: f32,
    eq: EqHandle,
    spectrum: Arc<crate::ogg_source::SpectrumLevels>,
    seq: u64,
    cancel: Arc<AtomicBool>,
    cmd_tx: UnboundedSender<Cmd>,
    speed: crate::stretch::SpeedControl,
) -> Option<(TrackSource, crate::ogg_source::Transport)> {
    let (inner, transport) = if audio.starts_with(b"fLaC") {
        let (source, transport) = match crate::flac_source::FlacSource::new(Arc::new(audio), spectrum) {
            Ok(s) => s,
            Err(e) => {
                log::error!("FLAC playback init: {e}");
                return None;
            }
        };
        (TrackInner::Flac(eq::ProcessedSource::new(source, gain, eq)), transport)
    } else {
        let (source, transport) = match crate::ogg_source::OggVorbisSource::new(Arc::new(audio), spectrum) {
            Ok(s) => s,
            Err(e) => {
                log::error!("Ogg playback init: {e}");
                return None;
            }
        };
        (
            TrackInner::Ogg(eq::ProcessedSource::new(eq::I16ToF32::new(source), gain, eq)),
            transport,
        )
    };
    Some((
        TrackSource {
            inner: crate::stretch::Stretched::new(inner, speed),
            seq,
            cancel,
            cmd_tx,
            started: false,
            ended: false,
        },
        transport,
    ))
}

/// Gain for a volume slider position (0 to 1). Cubic because hearing is
/// logarithmic: half way is about -18 dB, a tenth about -60 dB.
pub(super) fn slider_gain(position: f32) -> f32 {
    position.clamp(0.0, 1.0).powi(3)
}

/// Puts a track on a sink at the listening volume.
/// Volume is set before appending: a sink starts at full volume and only picks
/// up a new volume once it is pulling samples, so the first moments would blast.
pub(super) fn load_sink<S>(sink: &rodio::Sink, source: S, volume: f32, speed: f32)
where
    S: rodio::Source + Send + 'static,
    f32: rodio::cpal::FromSample<S::Item>,
    S::Item: rodio::Sample + Send,
{
    sink.set_volume(volume);
    // Same for speed: otherwise the start of the track plays at 1x.
    sink.set_speed(speed);
    sink.append(source);
}

pub(super) fn eq_db(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(eq::MIN_GAIN_DB, eq::MAX_GAIN_DB)
    } else {
        0.0
    }
}

pub(super) fn eq_bands_array(bands: &[f32]) -> [f32; BAND_COUNT] {
    let mut out = [0.0; BAND_COUNT];
    for (slot, value) in out.iter_mut().zip(bands.iter()) {
        *slot = eq_db(*value);
    }
    out
}

/// Spotify's volume normalization target (LUFS).
pub(super) const NORMALIZATION_TARGET_LUFS: f32 = -14.0;

/// Lead time before the end of a track when the next one is handed to the
/// sink so there is no silence between tracks.
pub(super) const GAPLESS_LEAD_MS: u32 = 3000;

pub(super) fn normalization_gain(normalize: bool, params: Option<crate::stream::NormalizationParams>) -> f32 {
    if normalize {
        match params {
            Some(params) => {
                let factor = params.gain_factor(NORMALIZATION_TARGET_LUFS);
                log::info!(
                    "normalization: loudness={:.2} LUFS, peak={:.2} dBFS -> factor {:.3}",
                    params.loudness_db,
                    params.true_peak_db,
                    factor
                );
                factor
            }
            None => 1.0,
        }
    } else {
        1.0
    }
}

pub(super) struct AudioHandle {
    pub(super) tx: std::sync::mpsc::Sender<PpCmd>,
    pub(super) done: Arc<AtomicBool>,
    /// Position and seeking of the source currently being played.
    pub(super) transport: crate::ogg_source::Transport,
    pub(super) spectrum: Arc<crate::ogg_source::SpectrumLevels>,
}

/// Why a track could not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartError {
    /// The audio data could not be decoded (corrupt or unsupported file).
    BadAudio,
    /// No audio output could be opened.
    NoOutput,
}

impl AudioHandle {
    /// Starts playing `audio` at `volume` (0..1), from its very first sample.
    /// Returns once the audio output is open, so a missing device is reported
    /// here instead of looking like a track that ended at once.
    pub(super) fn start(
        audio: Vec<u8>,
        gain: f32,
        volume: f32,
        speed: crate::stretch::SpeedControl,
        eq: EqHandle,
        seq: u64,
        cmd_tx: UnboundedSender<Cmd>,
    ) -> Result<Self, StartError> {
        let done = Arc::new(AtomicBool::new(false));
        let done2 = done.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
        let spectrum = Arc::new(crate::ogg_source::SpectrumLevels::new());
        let cancel = Arc::new(AtomicBool::new(false));
        let sink_rate = speed.sink_rate();
        let (source, transport) = build_track_source(audio, gain, eq, spectrum.clone(), seq, cancel, cmd_tx.clone(), speed)
            .ok_or(StartError::BadAudio)?;
        let thread_spectrum = spectrum.clone();

        std::thread::spawn(move || {
            let Ok((_stream, handle)) = rodio::OutputStream::try_default() else {
                log::error!("audio: no output device");
                done2.store(true, Ordering::Relaxed);
                let _ = ready_tx.send(false);
                return;
            };
            let sink = match rodio::Sink::try_new(&handle) {
                Ok(s) => s,
                Err(e) => {
                    log::error!("audio: cannot open the output: {e}");
                    done2.store(true, Ordering::Relaxed);
                    let _ = ready_tx.send(false);
                    return;
                }
            };
            load_sink(&sink, source, slider_gain(volume), sink_rate);
            let _ = ready_tx.send(true);

            let mut last_levels = [0.0f32; 4];
            'run: loop {
                use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
                let mut next = rx.recv_timeout(Duration::from_millis(40));
                loop {
                    match next {
                        Ok(PpCmd::Stop) | Err(RecvTimeoutError::Disconnected) => break 'run,
                        Ok(PpCmd::Pause) => sink.pause(),
                        Ok(PpCmd::Resume) => sink.play(),
                        Ok(PpCmd::Volume(v)) => sink.set_volume(slider_gain(v)),
                        Ok(PpCmd::Speed(s)) => sink.set_speed(s),
                        Ok(PpCmd::Append(source)) => sink.append(source),
                        Err(RecvTimeoutError::Timeout) => break,
                    }
                    next = rx.try_recv().map_err(|e| match e {
                        TryRecvError::Empty => RecvTimeoutError::Timeout,
                        TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                    });
                }

                let levels = thread_spectrum.get();
                if levels != last_levels {
                    last_levels = levels;
                    let _ = cmd_tx.send(Cmd::Spectrum(levels));
                }
                if sink.empty() {
                    break;
                }
            }
            sink.stop();
            if last_levels != [0.0f32; 4] {
                let _ = cmd_tx.send(Cmd::Spectrum([0.0; 4]));
            }
            done2.store(true, Ordering::Relaxed);
        });
        // Bounded wait: a stuck audio driver must not hang the controller.
        match ready_rx.recv_timeout(Duration::from_secs(4)) {
            Ok(true) => Ok(Self {
                tx,
                done,
                transport,
                spectrum,
            }),
            _ => {
                let _ = tx.send(PpCmd::Stop);
                Err(StartError::NoOutput)
            }
        }
    }

    pub(super) fn is_done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    /// Playback position in ms; a pending seek already counts.
    pub(super) fn position_ms(&self) -> u64 {
        self.transport.position_ms()
    }

    pub(super) fn enqueue(&self, source: TrackSource) -> bool {
        self.tx.send(PpCmd::Append(source)).is_ok()
    }

    pub(super) fn spectrum(&self) -> Arc<crate::ogg_source::SpectrumLevels> {
        self.spectrum.clone()
    }

    pub(super) fn set_transport(&mut self, transport: crate::ogg_source::Transport) {
        self.transport = transport;
    }

    pub(super) fn stop(&self) {
        let _ = self.tx.send(PpCmd::Stop);
    }

    pub(super) fn pause(&self) {
        let _ = self.tx.send(PpCmd::Pause);
    }

    pub(super) fn resume(&self) {
        let _ = self.tx.send(PpCmd::Resume);
    }

    pub(super) fn set_volume(&self, v: f32) {
        let _ = self.tx.send(PpCmd::Volume(v));
    }

    /// The output's playback rate (see `SpeedControl::sink_rate`).
    pub(super) fn set_speed(&self, sink_rate: f32) {
        let _ = self.tx.send(PpCmd::Speed(sink_rate));
    }

    pub(super) fn seek(&self, ms: u64) {
        self.transport.seek(ms);
    }
}
