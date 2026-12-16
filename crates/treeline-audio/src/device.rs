//! The microphone and the speaker, through the operating system's own audio.
//!
//! Each device runs on its own thread (some systems' audio streams must stay
//! on the thread that made them). The rest of the app only sees 48 kHz mono
//! samples going in and out.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

use crate::codec::{level, to_f32, to_i16, Resampler, FRAME, RATE};
use crate::AudioError;

/// Frames waiting to be read before the oldest are dropped (2 s).
const MIC_BACKLOG: usize = 100;
/// Most audio a source may have queued for the speaker; more is trimmed
/// so live voices don't fall behind.
const MAX_QUEUED_MS: usize = 600;

// ---------- Microphone ----------

/// An open microphone. Audio arrives as 20 ms frames of 48 kHz mono.
/// Closing it (dropping it) releases the device at once.
pub struct Mic {
    rx: Receiver<Vec<i16>>,
    stop: Arc<AtomicBool>,
    level: Arc<AtomicU8>,
    thread: Option<JoinHandle<()>>,
}

impl Mic {
    pub fn open() -> Result<Mic, AudioError> {
        let (tx, rx) = mpsc::sync_channel::<Vec<i16>>(MIC_BACKLOG);
        let stop = Arc::new(AtomicBool::new(false));
        let lvl = Arc::new(AtomicU8::new(0));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
        let (stop2, lvl2) = (stop.clone(), lvl.clone());
        let thread = std::thread::Builder::new()
            .name("treeline-mic".into())
            .spawn(move || {
                let stream = match build_input(tx, lvl2) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                if let Err(e) = stream.play() {
                    let _ = ready_tx.send(Err(AudioError::Device(e.to_string())));
                    return;
                }
                let _ = ready_tx.send(Ok(()));
                while !stop2.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                drop(stream);
            })
            .map_err(|e| AudioError::Device(e.to_string()))?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Mic { rx, stop, level: lvl, thread: Some(thread) }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                Err(AudioError::Device("the microphone didn't start".into()))
            }
        }
    }

    /// Every 20 ms frame captured since the last call.
    pub fn frames(&self) -> Vec<Vec<i16>> {
        self.rx.try_iter().collect()
    }

    /// Current input level, 0-100, for the meter.
    pub fn level(&self) -> u8 {
        self.level.load(Ordering::Relaxed)
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn build_input(tx: SyncSender<Vec<i16>>, lvl: Arc<AtomicU8>) -> Result<cpal::Stream, AudioError> {
    let host = cpal::default_host();
    let device = host.default_input_device().ok_or(AudioError::NoMicrophone)?;
    let supported = device.default_input_config().map_err(|e| AudioError::Device(e.to_string()))?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    match format {
        SampleFormat::F32 => input_stream::<f32>(&device, config, tx, lvl),
        SampleFormat::I16 => input_stream::<i16>(&device, config, tx, lvl),
        SampleFormat::U16 => input_stream::<u16>(&device, config, tx, lvl),
        SampleFormat::I32 => input_stream::<i32>(&device, config, tx, lvl),
        SampleFormat::U8 => input_stream::<u8>(&device, config, tx, lvl),
        SampleFormat::I8 => input_stream::<i8>(&device, config, tx, lvl),
        SampleFormat::F64 => input_stream::<f64>(&device, config, tx, lvl),
        other => Err(AudioError::Device(format!("unsupported microphone format {other:?}"))),
    }
}

fn input_stream<T>(device: &cpal::Device, config: StreamConfig, tx: SyncSender<Vec<i16>>, lvl: Arc<AtomicU8>) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    let mut resampler = Resampler::new(config.sample_rate, RATE);
    let mut mono = Vec::<f32>::new();
    let mut at48 = Vec::<f32>::new();
    let mut pending = Vec::<i16>::with_capacity(FRAME * 2);
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                mono.clear();
                mono.extend(data.chunks(channels).map(|c| c.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / c.len() as f32));
                at48.clear();
                resampler.process(&mono, &mut at48);
                pending.extend(at48.iter().map(|s| to_i16(*s)));
                while pending.len() >= FRAME {
                    let frame: Vec<i16> = pending.drain(..FRAME).collect();
                    lvl.store(level(&frame), Ordering::Relaxed);
                    let _ = tx.try_send(frame); // a full backlog drops, never blocks the device
                }
            },
            |e| eprintln!("treeline: microphone: {e}"),
            None,
        )
        .map_err(|e| AudioError::Device(e.to_string()))
}

// ---------- Speaker ----------

#[derive(Default)]
struct Mixer {
    sources: HashMap<u64, VecDeque<f32>>,
}

impl Mixer {
    fn mix(&mut self, n: usize, out: &mut Vec<f32>) {
        let start = out.len();
        out.resize(start + n, 0.0);
        for q in self.sources.values_mut() {
            for o in out[start..].iter_mut() {
                match q.pop_front() {
                    Some(s) => *o += s,
                    None => break,
                }
            }
        }
        for o in out[start..].iter_mut() {
            *o = o.clamp(-1.0, 1.0);
        }
        self.sources.retain(|_, q| !q.is_empty());
    }
}

/// An open output device. Several sources (one per voice, or a voice note)
/// can play at once; each is fed 48 kHz mono samples.
pub struct Speaker {
    mixer: Arc<Mutex<Mixer>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Speaker {
    pub fn open() -> Result<Speaker, AudioError> {
        let mixer = Arc::new(Mutex::new(Mixer::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
        let (m2, stop2) = (mixer.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("treeline-speaker".into())
            .spawn(move || {
                let stream = match build_output(m2) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                if let Err(e) = stream.play() {
                    let _ = ready_tx.send(Err(AudioError::Device(e.to_string())));
                    return;
                }
                let _ = ready_tx.send(Ok(()));
                while !stop2.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                drop(stream);
            })
            .map_err(|e| AudioError::Device(e.to_string()))?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Speaker { mixer, stop, thread: Some(thread) }),
            Ok(Err(e)) => Err(e),
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                Err(AudioError::Device("the speaker didn't start".into()))
            }
        }
    }

    /// Queues 48 kHz mono samples on a source. Live sources are kept short
    /// so voices stay in real time.
    pub fn push(&self, source: u64, pcm: &[i16], live: bool) {
        let mut m = self.mixer.lock().unwrap_or_else(|p| p.into_inner());
        let q = m.sources.entry(source).or_default();
        q.extend(pcm.iter().map(|s| to_f32(*s)));
        if live {
            let max = MAX_QUEUED_MS * RATE as usize / 1_000;
            while q.len() > max {
                q.pop_front();
            }
        }
    }

    /// Stops a source now.
    pub fn clear(&self, source: u64) {
        self.mixer.lock().unwrap_or_else(|p| p.into_inner()).sources.remove(&source);
    }

    /// Milliseconds of audio still to play on a source.
    pub fn queued_ms(&self, source: u64) -> u64 {
        let m = self.mixer.lock().unwrap_or_else(|p| p.into_inner());
        m.sources.get(&source).map(|q| q.len() as u64 * 1_000 / RATE as u64).unwrap_or(0)
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn build_output(mixer: Arc<Mutex<Mixer>>) -> Result<cpal::Stream, AudioError> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or(AudioError::NoSpeaker)?;
    let supported = device.default_output_config().map_err(|e| AudioError::Device(e.to_string()))?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    match format {
        SampleFormat::F32 => output_stream::<f32>(&device, config, mixer),
        SampleFormat::I16 => output_stream::<i16>(&device, config, mixer),
        SampleFormat::U16 => output_stream::<u16>(&device, config, mixer),
        SampleFormat::I32 => output_stream::<i32>(&device, config, mixer),
        SampleFormat::U8 => output_stream::<u8>(&device, config, mixer),
        SampleFormat::I8 => output_stream::<i8>(&device, config, mixer),
        SampleFormat::F64 => output_stream::<f64>(&device, config, mixer),
        other => Err(AudioError::Device(format!("unsupported speaker format {other:?}"))),
    }
}

fn output_stream<T>(device: &cpal::Device, config: StreamConfig, mixer: Arc<Mutex<Mixer>>) -> Result<cpal::Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels.max(1) as usize;
    let mut resampler = Resampler::new(RATE, config.sample_rate);
    let mut fifo = VecDeque::<f32>::new();
    let mut chunk = Vec::<f32>::new();
    let mut resampled = Vec::<f32>::new();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let frames = data.len() / channels;
                while fifo.len() < frames {
                    chunk.clear();
                    match mixer.try_lock() {
                        Ok(mut m) => m.mix(480, &mut chunk),
                        Err(_) => chunk.resize(480, 0.0), // never wait in the audio callback
                    }
                    resampled.clear();
                    resampler.process(&chunk, &mut resampled);
                    fifo.extend(resampled.iter().copied());
                }
                for f in data.chunks_mut(channels) {
                    let s = fifo.pop_front().unwrap_or(0.0);
                    for c in f.iter_mut() {
                        *c = T::from_sample(s);
                    }
                }
            },
            |e| eprintln!("treeline: speaker: {e}"),
            None,
        )
        .map_err(|e| AudioError::Device(e.to_string()))
}
