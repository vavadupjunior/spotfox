//! Playback speed. Two ways to apply it:
//! - pitch follows the speed ("sped up" / "slowed" edits): the output simply
//!   plays faster or slower, done by the rodio sink;
//! - pitch kept: the tempo alone changes, through time-stretching
//!   (Signalsmith Stretch) between the decoder and the output.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use rodio::Source;

/// The speed settings shared by the controller and every track source.
#[derive(Clone)]
pub struct SpeedControl(Arc<Shared>);

struct Shared {
    speed: AtomicU32,
    keep_pitch: AtomicBool,
}

impl SpeedControl {
    pub fn new(speed: f32, keep_pitch: bool) -> Self {
        Self(Arc::new(Shared {
            speed: AtomicU32::new(speed.to_bits()),
            keep_pitch: AtomicBool::new(keep_pitch),
        }))
    }

    pub fn set(&self, speed: f32, keep_pitch: bool) {
        self.0.speed.store(speed.to_bits(), Ordering::Relaxed);
        self.0.keep_pitch.store(keep_pitch, Ordering::Relaxed);
    }

    pub fn speed(&self) -> f32 {
        f32::from_bits(self.0.speed.load(Ordering::Relaxed))
    }

    pub fn keep_pitch(&self) -> bool {
        self.0.keep_pitch.load(Ordering::Relaxed)
    }

    /// The rate the output plays at (pitch moves with it).
    pub fn sink_rate(&self) -> f32 {
        if self.keep_pitch() { 1.0 } else { self.speed() }
    }

    /// The tempo change done by time-stretching (1 = none).
    pub fn stretch_rate(&self) -> f32 {
        if self.keep_pitch() { self.speed() } else { 1.0 }
    }
}

/// Output frames produced per stretching step (about 23 ms at 44.1 kHz).
const BLOCK_FRAMES: usize = 1024;

/// A source whose tempo follows `SpeedControl::stretch_rate`, pitch unchanged.
/// At rate 1 it passes the samples through untouched.
pub struct Stretched<S: Source<Item = f32>> {
    inner: S,
    control: SpeedControl,
    channels: usize,
    sample_rate: u32,
    stretch: Option<signalsmith_stretch::Stretch>,
    input: Vec<f32>,
    output: Vec<f32>,
    read: usize,
    /// Fraction of an input frame carried to the next step.
    carry: f64,
    /// Samples passed through since the last frame boundary: switching to
    /// stretching only happens on a whole frame, or channels would swap.
    phase: usize,
    inner_done: bool,
    finished: bool,
}

impl<S: Source<Item = f32>> Stretched<S> {
    pub fn new(inner: S, control: SpeedControl) -> Self {
        let channels = inner.channels().max(1) as usize;
        let sample_rate = inner.sample_rate();
        Self {
            inner,
            control,
            channels,
            sample_rate,
            stretch: None,
            input: Vec::new(),
            output: Vec::new(),
            read: 0,
            carry: 0.0,
            phase: 0,
            inner_done: false,
            finished: false,
        }
    }

    fn start_stretching(&mut self, rate: f32) {
        let mut stretch = signalsmith_stretch::Stretch::preset_default(self.channels as u32, self.sample_rate);
        // Pre-roll of silence: the first block comes out whole instead of
        // fading in from the stretcher's empty buffers.
        let silence = vec![0.0; stretch.input_latency() * self.channels];
        stretch.seek(&silence, rate as f64);
        self.stretch = Some(stretch);
        self.carry = 0.0;
    }

    /// The stretcher's last output (its latency), once input stops or the
    /// speed goes back to 1.
    fn flush(&mut self) {
        if let Some(mut stretch) = self.stretch.take() {
            self.output.clear();
            self.output.resize(stretch.output_latency() * self.channels, 0.0);
            stretch.flush(&mut self.output);
            self.read = 0;
        }
    }

    /// Fills `output` with the next stretched block. False when nothing is left.
    fn stretch_block(&mut self, rate: f32) -> bool {
        self.carry += BLOCK_FRAMES as f64 * rate as f64;
        let wanted = self.carry.floor() as usize;
        self.carry -= wanted as f64;

        self.input.clear();
        while self.input.len() < wanted * self.channels {
            match self.inner.next() {
                Some(sample) => self.input.push(sample),
                None => {
                    self.inner_done = true;
                    break;
                }
            }
        }
        // A partial last frame is dropped (it can't be split across channels).
        let got = self.input.len() / self.channels;
        self.input.truncate(got * self.channels);
        if got == 0 {
            self.flush();
            return !self.output.is_empty();
        }
        let out_frames = if got == wanted {
            BLOCK_FRAMES
        } else {
            ((got as f64 / rate as f64).round() as usize).max(1)
        };
        self.output.clear();
        self.output.resize(out_frames * self.channels, 0.0);
        if let Some(stretch) = self.stretch.as_mut() {
            stretch.process(&self.input, &mut self.output);
        }
        self.read = 0;
        true
    }
}

impl<S: Source<Item = f32>> Iterator for Stretched<S> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        loop {
            if self.read < self.output.len() {
                let sample = self.output[self.read];
                self.read += 1;
                return Some(sample);
            }
            if self.finished {
                return None;
            }
            if self.inner_done {
                // Input exhausted: the stretcher's tail, then the end.
                self.finished = true;
                self.flush();
                continue;
            }
            let rate = self.control.stretch_rate();
            let stretching = (rate - 1.0).abs() > 0.001;
            if !stretching {
                if self.stretch.is_some() {
                    self.flush();
                    continue;
                }
                return match self.inner.next() {
                    Some(sample) => {
                        self.phase = (self.phase + 1) % self.channels;
                        Some(sample)
                    }
                    None => {
                        self.finished = true;
                        None
                    }
                };
            }
            if self.phase != 0 {
                // Finish the current frame before switching.
                return match self.inner.next() {
                    Some(sample) => {
                        self.phase = (self.phase + 1) % self.channels;
                        Some(sample)
                    }
                    None => {
                        self.finished = true;
                        None
                    }
                };
            }
            if self.stretch.is_none() {
                self.start_stretching(rate);
            }
            if !self.stretch_block(rate) {
                self.finished = true;
                return None;
            }
        }
    }
}

impl<S: Source<Item = f32>> Source for Stretched<S> {
    fn current_frame_len(&self) -> Option<usize> {
        // Channels and sample rate never change within a track.
        None
    }

    fn channels(&self) -> u16 {
        self.channels as u16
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

    fn tone(frames: usize) -> rodio::buffer::SamplesBuffer<f32> {
        let samples: Vec<f32> = (0..frames * 2)
            .map(|i| ((i / 2) as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.5)
            .collect();
        rodio::buffer::SamplesBuffer::new(2, 44_100, samples)
    }

    #[test]
    fn at_normal_speed_samples_pass_through_untouched() {
        let source = tone(10_000);
        let original: Vec<f32> = source.clone().collect();
        let out: Vec<f32> = Stretched::new(source, SpeedControl::new(1.0, true)).collect();
        assert_eq!(out, original);
    }

    #[test]
    fn keeping_the_pitch_changes_the_length_by_the_speed() {
        let frames = 88_200; // two seconds
        for speed in [0.5f32, 0.8, 1.25, 1.5] {
            let out: Vec<f32> = Stretched::new(tone(frames), SpeedControl::new(speed, true)).collect();
            let expected = frames as f32 / speed;
            let got = (out.len() / 2) as f32;
            // Within the stretcher's latency (a few thousand frames).
            assert!((got - expected).abs() < 6_000.0, "{speed}x: {got} frames, expected about {expected}");
            assert!(out.iter().all(|s| s.is_finite()), "{speed}x: non-finite sample");
            assert!(out.iter().any(|s| s.abs() > 0.1), "{speed}x: silent output");
        }
    }

    /// Frequency of the left channel, from its zero crossings (middle half,
    /// away from the start and end transients).
    fn frequency(interleaved: &[f32]) -> f32 {
        let left: Vec<f32> = interleaved.iter().step_by(2).copied().collect();
        let part = &left[left.len() / 4..left.len() * 3 / 4];
        let crossings = part.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        crossings as f32 / 2.0 / (part.len() as f32 / 44_100.0)
    }

    #[test]
    fn keeping_the_pitch_keeps_the_frequency() {
        for speed in [0.5f32, 1.5] {
            let out: Vec<f32> = Stretched::new(tone(88_200), SpeedControl::new(speed, true)).collect();
            let hz = frequency(&out);
            assert!((hz - 440.0).abs() < 440.0 * 0.03, "{speed}x: {hz:.1} Hz instead of 440");
        }
    }

    #[test]
    fn without_keeping_the_pitch_the_stretcher_stays_out() {
        let source = tone(5_000);
        let original: Vec<f32> = source.clone().collect();
        let out: Vec<f32> = Stretched::new(source, SpeedControl::new(1.5, false)).collect();
        assert_eq!(out, original, "the sink handles this speed, not the stretcher");
    }
}
