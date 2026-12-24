//! Audio output. The worker resamples game audio to the device rate with
//! mGBA's sinc resampler; this side only buffers interleaved stereo i16 and plays it.

use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use pokebrute::Result;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

/// Owns the device stream; it must stay on the thread that created it.
pub struct Output {
    _stream: cpal::Stream,
    pub rate: u32,
}

/// Producer side of the playback queue, shared with the supervisor thread.
#[derive(Clone)]
pub struct Sink {
    queue: Arc<Mutex<VecDeque<i16>>>,
    /// Maximum buffered stereo frames; older audio is dropped beyond it.
    capacity: usize,
}

impl Sink {
    pub fn push(&self, samples: &[i16]) {
        let mut queue = self.queue.lock().unwrap();
        queue.extend(samples);
        let excess = queue.len().saturating_sub(self.capacity * 2);
        queue.drain(..excess);
    }

    pub fn buffered_frames(&self) -> usize {
        self.queue.lock().unwrap().len() / 2
    }

    pub fn clear(&self) {
        self.queue.lock().unwrap().clear();
    }
}

fn fill<T: SizedSample + FromSample<f32>>(
    output: &mut [T],
    channels: usize,
    queue: &Mutex<VecDeque<i16>>,
) {
    let mut queue = queue.lock().unwrap();
    for frame in output.chunks_mut(channels) {
        // Underruns play silence rather than stale or repeated audio.
        let (left, right) = match (queue.pop_front(), queue.pop_front()) {
            (Some(left), Some(right)) => (left, right),
            _ => (0, 0),
        };
        for (channel, sample) in frame.iter_mut().enumerate() {
            let value = match channel {
                0 => left,
                1 => right,
                _ => 0,
            };
            *sample = T::from_sample(f32::from(value) / 32768.0);
        }
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    queue: Arc<Mutex<VecDeque<i16>>>,
) -> Result<cpal::Stream> {
    let channels = usize::from(config.channels);
    Ok(device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| fill(data, channels, &queue),
        |error| eprintln!("Audio stream error: {error}"),
        None,
    )?)
}

/// Open the default output and report its name and sample rate.
pub fn probe_output() -> Result<(String, u32)> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or("No audio output device")?;
    let name = device.description()?.name().to_owned();
    let (output, _sink) = Output::start()?;
    Ok((name, output.rate))
}

impl Output {
    /// Open the default output device. Failure leaves the game playable silently.
    pub fn start() -> Result<(Self, Sink)> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("No audio output device")?;
        let supported = device.default_output_config()?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        if config.channels == 0 {
            return Err("Audio device reports no channels".into());
        }
        let rate = config.sample_rate;
        if !(8_000..=192_000).contains(&rate) {
            return Err(format!("Unsupported audio sample rate {rate} Hz").into());
        }
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, config, Arc::clone(&queue))?,
            SampleFormat::I16 => build::<i16>(&device, config, Arc::clone(&queue))?,
            SampleFormat::I32 => build::<i32>(&device, config, Arc::clone(&queue))?,
            other => return Err(format!("Unsupported audio sample format {other}").into()),
        };
        stream.play()?;
        let sink = Sink {
            queue,
            capacity: usize::try_from(rate / 4)?,
        };
        Ok((
            Self {
                _stream: stream,
                rate,
            },
            sink,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_drops_oldest_audio_and_underruns_are_silent() {
        let sink = Sink {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            capacity: 2,
        };
        sink.push(&[1, 1, 2, 2, 3, 3]);
        assert_eq!(sink.buffered_frames(), 2);
        let mut output = [9.0f32; 8];
        fill(&mut output, 2, &sink.queue);
        let scale = 1.0 / 32768.0;
        assert_eq!(
            output,
            [
                2.0 * scale,
                2.0 * scale,
                3.0 * scale,
                3.0 * scale,
                0.0,
                0.0,
                0.0,
                0.0
            ]
        );
        sink.push(&[4, 5]);
        let mut surround = [9i16; 4];
        fill(&mut surround, 4, &sink.queue);
        assert_eq!(surround[2..], [0, 0]);
    }
}
