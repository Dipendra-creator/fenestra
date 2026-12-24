//! The microphone and the speaker, for the assistant's voice.
//!
//! Recording stops by itself a moment after the person stops talking. The
//! recording is kept in memory and handed to Whisper; nothing is saved.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// Above this level (RMS) counts as speech.
const SPEECH_LEVEL: f32 = 0.018;

struct Shared {
    samples: Mutex<Vec<f32>>,
    level: AtomicU32,
    /// Milliseconds after the start when speech was last heard; 0 = never.
    last_voice_ms: AtomicU64,
}

pub struct Recorder {
    _stream: cpal::Stream,
    shared: Arc<Shared>,
    rate: u32,
    started: Instant,
}

impl Recorder {
    /// Starts listening on the default microphone.
    pub fn start() -> anyhow::Result<Recorder> {
        Self::open().map_err(|e| {
            log::warn!("microphone: {e:#}");
            let text = e.to_string();
            if text.starts_with("No microphone") || text.starts_with("The microphone") {
                e
            } else {
                anyhow::anyhow!(
                    "Fenestra couldn't open your microphone. Check that one is plugged in and that Fenestra is allowed to use it."
                )
            }
        })
    }

    fn open() -> anyhow::Result<Recorder> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| anyhow::anyhow!("No microphone was found on this computer."))?;
        let config = device.default_input_config()?;
        let rate = config.sample_rate().0;
        let channels = config.channels() as usize;
        let shared = Arc::new(Shared {
            samples: Mutex::new(Vec::with_capacity(rate as usize * 20)),
            level: AtomicU32::new(0),
            last_voice_ms: AtomicU64::new(0),
        });
        let started = Instant::now();
        let s2 = shared.clone();
        let push = move |mono: Vec<f32>| {
            if mono.is_empty() {
                return;
            }
            let rms = (mono.iter().map(|v| v * v).sum::<f32>() / mono.len() as f32).sqrt();
            s2.level.store(rms.to_bits(), Ordering::Relaxed);
            if rms > SPEECH_LEVEL {
                let ms = started.elapsed().as_millis() as u64;
                s2.last_voice_ms.store(ms.max(1), Ordering::Relaxed);
            }
            if let Ok(mut buf) = s2.samples.lock() {
                // At most five minutes.
                if buf.len() < rate as usize * 300 {
                    buf.extend_from_slice(&mono);
                }
            }
        };
        let err = |e| log::warn!("microphone: {e}");
        let cfg: cpal::StreamConfig = config.clone().into();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &cfg,
                move |d: &[f32], _| push(downmix(d, channels, |v| v)),
                err,
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_input_stream(
                &cfg,
                move |d: &[i16], _| push(downmix(d, channels, |v| v as f32 / i16::MAX as f32)),
                err,
                None,
            )?,
            cpal::SampleFormat::U16 => device.build_input_stream(
                &cfg,
                move |d: &[u16], _| push(downmix(d, channels, |v| (v as f32 - 32768.0) / 32768.0)),
                err,
                None,
            )?,
            other => anyhow::bail!("The microphone uses a format Fenestra can't read ({other})."),
        };
        stream.play()?;
        Ok(Recorder {
            _stream: stream,
            shared,
            rate,
            started,
        })
    }

    /// How loud it is right now, 0.0 to about 1.0.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Whether any speech has been heard yet.
    pub fn heard_speech(&self) -> bool {
        self.shared.last_voice_ms.load(Ordering::Relaxed) > 0
    }

    /// How long it has been quiet since the last speech.
    pub fn quiet_for(&self) -> Duration {
        let last = self.shared.last_voice_ms.load(Ordering::Relaxed);
        let now = self.started.elapsed().as_millis() as u64;
        Duration::from_millis(now.saturating_sub(last))
    }

    /// Stops and returns the recording as a WAV file (about 16 kHz mono).
    pub fn finish(self) -> Vec<u8> {
        let samples = std::mem::take(&mut *self.shared.samples.lock().unwrap());
        let (samples, rate) = downsample(samples, self.rate);
        fenestra_core::voice::wav_from_samples(&samples, rate)
    }
}

fn downmix<T: Copy>(data: &[T], channels: usize, f: impl Fn(T) -> f32) -> Vec<f32> {
    let channels = channels.max(1);
    data.chunks(channels)
        .map(|c| c.iter().map(|v| f(*v)).sum::<f32>() / c.len() as f32)
        .collect()
}

/// Brings audio down to about 16 kHz by averaging, which keeps the upload
/// small. Whisper works at 16 kHz anyway.
fn downsample(samples: Vec<f32>, rate: u32) -> (Vec<f32>, u32) {
    let factor = (rate / 16_000).max(1) as usize;
    if factor == 1 {
        return (samples, rate);
    }
    let out = samples
        .chunks(factor)
        .map(|c| c.iter().sum::<f32>() / c.len() as f32)
        .collect();
    (out, rate / factor as u32)
}

/// Plays a WAV file on the default speaker, on its own thread.
pub struct Player {
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}

impl Player {
    pub fn play(wav: Vec<u8>) -> Player {
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (s, d) = (stop.clone(), done.clone());
        std::thread::spawn(move || {
            if let Err(e) = play_blocking(wav, &s) {
                log::warn!("speaker: {e}");
            }
            d.store(true, Ordering::Relaxed);
        });
        Player { stop, done }
    }

    pub fn is_playing(&self) -> bool {
        !self.done.load(Ordering::Relaxed)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

fn play_blocking(wav: Vec<u8>, stop: &AtomicBool) -> anyhow::Result<()> {
    let (_stream, handle) = rodio::OutputStream::try_default()?;
    let sink = rodio::Sink::try_new(&handle)?;
    sink.append(rodio::Decoder::new(std::io::Cursor::new(wav))?);
    while !sink.empty() {
        if stop.load(Ordering::Relaxed) {
            sink.stop();
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_and_downsample() {
        let stereo = [1.0f32, 0.0, 0.5, 0.5];
        assert_eq!(downmix(&stereo, 2, |v| v), vec![0.5, 0.5]);
        let (s, r) = downsample(vec![1.0; 48_000], 48_000);
        assert_eq!(r, 16_000);
        assert_eq!(s.len(), 16_000);
        let (s, r) = downsample(vec![1.0; 10], 16_000);
        assert_eq!((s.len(), r), (10, 16_000));
    }
}
