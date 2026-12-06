//! Saída de áudio WASAPI e decodificação PCM.
//!
//! O FFmpeg decodifica a faixa de áudio para `f32` intercalado na taxa e no
//! número de canais do dispositivo (evitando reamostragem desnecessária). Um
//! ring buffer limitado absorve a decodificação adiantada e o consumidor
//! escreve no dispositivo em modo compartilhado por polling.
//!
//! O relógio mestre é o próprio dispositivo: o tempo de mídia avança conforme
//! os quadros são consumidos. Assim, áudio e vídeo não acumulam drift.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use wasapi::{
    initialize_mta, AudioClient, AudioRenderClient, DeviceEnumerator, Direction, SampleType,
    ShareMode, StreamMode, WaveFormat,
};

use super::error::PlayerError;
use super::probe::MediaInfo;
use super::ring::AudioRing;
use super::tools;

/// Quanto de áudio precisa estar pronto antes de iniciar a reprodução.
pub const PREBUFFER_SECONDS: f64 = 0.30;
const RING_SECONDS: f64 = 2.0;
const PRODUCER_CHUNK_FRAMES: usize = 4_096;

/// Resultado da abertura do dispositivo enviado de volta à thread de controle.
type DeviceReady = Result<(u32, u16, Arc<BufferHandle>), String>;
type ReadySender = mpsc::SyncSender<DeviceReady>;

#[derive(Default)]
pub struct AudioStats {
    frames_consumed: AtomicU64,
    underruns: AtomicU64,
}

struct SharedBuffer {
    ring: AudioRing,
    eos: bool,
    generation: u64,
}

struct BufferHandle {
    inner: Mutex<SharedBuffer>,
    changed: Condvar,
}

impl BufferHandle {
    fn lock(&self) -> std::sync::MutexGuard<'_, SharedBuffer> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn notify(&self) {
        self.changed.notify_all();
    }
}

enum AudioCommand {
    Play,
    Pause,
    Seek(f64),
    SetGain(f32),
    Stop,
}

pub struct AudioEngine {
    commands: Sender<AudioCommand>,
    stats: Arc<AudioStats>,
    buffer: Arc<BufferHandle>,
    error: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioEngine {
    pub fn spawn(info: &MediaInfo, start: f64, gain: f32) -> Result<Self, PlayerError> {
        let (command_tx, command_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let stats = Arc::new(AudioStats::default());
        let error = Arc::new(Mutex::new(None));
        let path = info.path.clone();

        let thread = {
            let stats = Arc::clone(&stats);
            let error = Arc::clone(&error);
            thread::Builder::new()
                .name("vidplayer-audio".into())
                .spawn(move || audio_thread(path, start, gain, command_rx, stats, error, ready_tx))
                .map_err(|err| PlayerError::Audio(format!("thread de áudio: {err}")))?
        };

        match ready_rx.recv() {
            Ok(Ok((rate, channels, buffer))) => Ok(Self {
                commands: command_tx,
                stats,
                buffer,
                error,
                thread: Some(thread),
                sample_rate: rate,
                channels,
            }),
            Ok(Err(message)) => {
                let _ = thread.join();
                Err(PlayerError::Audio(message))
            }
            Err(_) => {
                let _ = thread.join();
                Err(PlayerError::Audio(
                    "o dispositivo de áudio encerrou durante a inicialização".into(),
                ))
            }
        }
    }

    pub fn play(&self) {
        let _ = self.commands.send(AudioCommand::Play);
    }

    pub fn pause(&self) {
        let _ = self.commands.send(AudioCommand::Pause);
    }

    pub fn seek(&self, time: f64) {
        let _ = self.commands.send(AudioCommand::Seek(time));
    }

    pub fn set_gain(&self, gain: f32) {
        let _ = self
            .commands
            .send(AudioCommand::SetGain(gain.clamp(0.0, 2.0)));
    }

    pub fn buffered_seconds(&self) -> f64 {
        let rate = self.sample_rate.max(1) as f64;
        self.buffer.lock().ring.len_frames() as f64 / rate
    }

    pub fn frames_consumed(&self) -> u64 {
        self.stats.frames_consumed.load(Ordering::Relaxed)
    }

    pub fn underruns(&self) -> u64 {
        self.stats.underruns.load(Ordering::Relaxed)
    }

    pub fn is_eos(&self) -> bool {
        let buffer = self.buffer.lock();
        buffer.eos && buffer.ring.is_empty()
    }

    pub fn error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|message| message.clone())
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        let _ = self.commands.send(AudioCommand::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Producer {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<JoinHandle<()>>,
}

impl Producer {
    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut slot) = self.child.lock() {
            if let Some(child) = slot.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
            *slot = None;
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Producer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn open_device() -> Result<(AudioClient, AudioRenderClient, u32, u16), String> {
    let _ = initialize_mta();

    let enumerator = DeviceEnumerator::new().map_err(|err| format!("enumerar: {err}"))?;
    let device = enumerator
        .get_default_device(Direction::Render)
        .map_err(|err| format!("dispositivo padrão: {err}"))?;
    let mut client = device
        .get_iaudioclient()
        .map_err(|err| format!("abrir cliente: {err}"))?;
    let mix = client
        .get_mixformat()
        .map_err(|err| format!("formato do dispositivo: {err}"))?;

    let rate = mix.get_samplespersec();
    let channels = mix.get_nchannels();
    if rate == 0 || channels == 0 || channels > 8 {
        return Err(format!(
            "formato de áudio inválido do dispositivo ({rate} Hz, {channels} canais)"
        ));
    }

    let desired = WaveFormat::new(
        32,
        32,
        SampleType::Float,
        rate as usize,
        channels as usize,
        None,
    );
    let autoconvert = match client.is_supported(&desired, ShareMode::Shared) {
        Ok(None) => false,
        Ok(Some(_)) => true,
        Err(_) => true,
    };
    let (period, _minimum) = client.get_device_period().unwrap_or((100_000, 0));
    let mode = StreamMode::PollingShared {
        autoconvert,
        buffer_duration_hns: period,
    };

    // O produtor sempre gera f32. Se o dispositivo não aceitar esse formato
    // nem com autoconvert, é melhor reproduzir sem áudio do que escrever
    // bytes no formato errado.
    client
        .initialize_client(&desired, Direction::Render, mode, None)
        .map_err(|err| format!("inicializar saída de áudio: {err}"))?;

    let render = client
        .get_audiorenderclient()
        .map_err(|err| format!("render client: {err}"))?;
    Ok((client, render, rate, channels))
}

fn audio_thread(
    path: PathBuf,
    start: f64,
    initial_gain: f32,
    commands: Receiver<AudioCommand>,
    stats: Arc<AudioStats>,
    error: Arc<Mutex<Option<String>>>,
    ready: ReadySender,
) {
    let (client, render, rate, channels) = match open_device() {
        Ok(device) => device,
        Err(message) => {
            let _ = ready.send(Err(message));
            return;
        }
    };

    let buffer = Arc::new(BufferHandle {
        inner: Mutex::new(SharedBuffer {
            ring: AudioRing::new((rate as f64 * RING_SECONDS) as usize, channels as usize),
            eos: false,
            generation: 0,
        }),
        changed: Condvar::new(),
    });

    if ready
        .send(Ok((rate, channels, Arc::clone(&buffer))))
        .is_err()
    {
        return;
    }

    let buffer_size = client.get_buffer_size().unwrap_or(rate / 50).max(1) as usize;
    let mut scratch = vec![0.0_f32; buffer_size * channels as usize];
    let mut bytes = vec![0_u8; buffer_size * channels as usize * 4];

    let mut producer = Some(spawn_producer(
        &path,
        start,
        rate,
        channels,
        Arc::clone(&buffer),
        Arc::clone(&error),
    ));

    let mut playing = false;
    let mut gain = initial_gain.clamp(0.0, 2.0);
    let mut target_gain = gain;
    let mut starved = false;
    let gain_step = 1.0 / (0.020 * rate as f32);

    loop {
        let mut stop = false;
        loop {
            match commands.try_recv() {
                Ok(AudioCommand::Play) => {
                    if !playing {
                        if let Err(err) = client.start_stream() {
                            set_error(&error, format!("iniciar áudio: {err}"));
                        } else {
                            playing = true;
                            starved = false;
                        }
                    }
                }
                Ok(AudioCommand::Pause) => {
                    if playing {
                        let _ = client.stop_stream();
                        playing = false;
                    }
                }
                Ok(AudioCommand::Seek(time)) => {
                    if playing {
                        let _ = client.stop_stream();
                        playing = false;
                    }
                    if let Some(mut old) = producer.take() {
                        old.shutdown();
                    }
                    {
                        let mut shared = buffer.lock();
                        shared.generation = shared.generation.wrapping_add(1);
                        shared.ring.clear();
                        shared.eos = false;
                    }
                    producer = Some(spawn_producer(
                        &path,
                        time,
                        rate,
                        channels,
                        Arc::clone(&buffer),
                        Arc::clone(&error),
                    ));
                    starved = false;
                }
                Ok(AudioCommand::SetGain(value)) => {
                    target_gain = value.clamp(0.0, 2.0);
                }
                Ok(AudioCommand::Stop) => {
                    stop = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    stop = true;
                    break;
                }
            }
        }
        if stop {
            break;
        }

        if playing {
            let space = client.get_available_space_in_frames().unwrap_or(0) as usize;
            if space > 0 {
                let space = space.min(buffer_size);
                let (frames, silence) = {
                    let mut shared = buffer.lock();
                    let available = shared.ring.len_frames().min(space);
                    if available > 0 {
                        let samples = available * channels as usize;
                        let read = shared.ring.pop_into(&mut scratch[..samples]);
                        (read / channels as usize, false)
                    } else if shared.eos {
                        (space, true)
                    } else {
                        (0, false)
                    }
                };

                if frames > 0 {
                    let samples = frames * channels as usize;
                    if silence {
                        bytes[..samples * 4].fill(0);
                    } else {
                        for frame in 0..frames {
                            if gain < target_gain {
                                gain = (gain + gain_step).min(target_gain);
                            } else if gain > target_gain {
                                gain = (gain - gain_step).max(target_gain);
                            }
                            let base = frame * channels as usize;
                            for channel in 0..channels as usize {
                                let value = scratch[base + channel] * gain;
                                let offset = (base + channel) * 4;
                                bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                            }
                        }
                    }
                    if let Err(err) = render.write_to_device(&bytes[..samples * 4], None) {
                        set_error(&error, format!("escrever áudio: {err}"));
                        playing = false;
                    } else {
                        stats
                            .frames_consumed
                            .fetch_add(frames as u64, Ordering::Relaxed);
                        starved = false;
                    }
                } else if !silence && !starved {
                    stats.underruns.fetch_add(1, Ordering::Relaxed);
                    starved = true;
                }
            }
        }

        let guard = buffer.lock();
        let _ = buffer.changed.wait_timeout(guard, Duration::from_millis(4));
    }

    if playing {
        let _ = client.stop_stream();
    }
    drop(producer);
}

fn set_error(slot: &Arc<Mutex<Option<String>>>, message: String) {
    if let Ok(mut slot) = slot.lock() {
        if slot.is_none() {
            *slot = Some(message);
        }
    }
}

struct ProducerJob {
    path: PathBuf,
    start: f64,
    rate: u32,
    channels: u16,
    buffer: Arc<BufferHandle>,
    generation: u64,
    stop: Arc<AtomicBool>,
    child_slot: Arc<Mutex<Option<Child>>>,
    error: Arc<Mutex<Option<String>>>,
}

fn spawn_producer(
    path: &Path,
    start: f64,
    rate: u32,
    channels: u16,
    buffer: Arc<BufferHandle>,
    error: Arc<Mutex<Option<String>>>,
) -> Producer {
    let stop = Arc::new(AtomicBool::new(false));
    let child = Arc::new(Mutex::new(None));
    let generation = buffer.lock().generation;

    let thread = {
        let job = ProducerJob {
            path: path.to_path_buf(),
            start,
            rate,
            channels,
            buffer: Arc::clone(&buffer),
            generation,
            stop: Arc::clone(&stop),
            child_slot: Arc::clone(&child),
            error: Arc::clone(&error),
        };
        match thread::Builder::new()
            .name("vidplayer-audio-decode".into())
            .spawn(move || produce_audio(job))
        {
            Ok(handle) => Some(handle),
            Err(err) => {
                set_error(&error, format!("thread de áudio: {err}"));
                finish(&buffer, generation);
                None
            }
        }
    };

    Producer {
        stop,
        child,
        thread,
    }
}

fn produce_audio(job: ProducerJob) {
    let ProducerJob {
        path,
        start,
        rate,
        channels,
        buffer,
        generation,
        stop,
        child_slot,
        error,
    } = job;

    let ffmpeg = match tools::ffmpeg() {
        Ok(path) => path,
        Err(err) => {
            set_error(&error, err.to_string());
            finish(&buffer, generation);
            return;
        }
    };

    let mut command = tools::hidden_command(&ffmpeg);
    command
        .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
        .arg("-ss")
        .arg(format!("{start:.3}"))
        .arg("-i")
        .arg(&path)
        .args(["-map", "0:a:0", "-vn", "-sn", "-dn"])
        .args(["-f", "f32le"])
        .args(["-ac", &channels.to_string()])
        .args(["-ar", &rate.to_string()])
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            set_error(&error, format!("abrir áudio: {err}"));
            finish(&buffer, generation);
            return;
        }
    };

    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        set_error(&error, "FFmpeg sem saída de áudio".into());
        finish(&buffer, generation);
        return;
    };
    let stderr = child.stderr.take();
    if let Ok(mut slot) = child_slot.lock() {
        *slot = Some(child);
    }

    let stderr_buffer = Arc::new(Mutex::new(String::new()));
    let stderr_thread = stderr.map(|mut stderr| {
        let buffer = Arc::clone(&stderr_buffer);
        thread::spawn(move || {
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            if let Ok(mut slot) = buffer.lock() {
                *slot = text;
            }
        })
    });

    let chunk_bytes = PRODUCER_CHUNK_FRAMES * channels as usize * 4;
    let mut raw = vec![0_u8; chunk_bytes];
    let mut carry: Vec<u8> = Vec::with_capacity(chunk_bytes + 4);

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let read = match stdout.read(&mut raw) {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => break,
        };
        carry.extend_from_slice(&raw[..read]);
        let usable = carry.len() - carry.len() % 4;
        if usable == 0 {
            continue;
        }

        let mut samples = Vec::with_capacity(usable / 4);
        let (chunks, _) = carry[..usable].as_chunks::<4>();
        for chunk in chunks {
            samples.push(f32::from_le_bytes(*chunk));
        }
        carry.drain(..usable);

        let mut offset = 0;
        while offset < samples.len() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let written = {
                let mut shared = buffer.lock();
                if shared.generation != generation {
                    return;
                }
                shared.ring.push(&samples[offset..])
            };
            if written == 0 {
                thread::sleep(Duration::from_millis(2));
                continue;
            }
            offset += written;
            buffer.notify();
        }
    }

    drop(stdout);
    let status = {
        let mut slot = match child_slot.lock() {
            Ok(slot) => slot,
            Err(_) => return,
        };
        slot.take().and_then(|mut child| child.wait().ok())
    };
    if let Some(handle) = stderr_thread {
        let _ = handle.join();
    }

    if !stop.load(Ordering::Relaxed) {
        let success = status.map(|status| status.success()).unwrap_or(false);
        if !success {
            let detail = stderr_buffer
                .lock()
                .map(|text| last_line(&text))
                .unwrap_or_default();
            if !detail.is_empty() {
                set_error(&error, detail);
            }
        }
        finish(&buffer, generation);
    }
}

fn finish(buffer: &Arc<BufferHandle>, generation: u64) {
    {
        let mut shared = buffer.lock();
        if shared.generation == generation {
            shared.eos = true;
        }
    }
    buffer.notify();
}

fn last_line(text: &str) -> String {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_survives_many_seek_generations() {
        let handle = BufferHandle {
            inner: Mutex::new(SharedBuffer {
                ring: AudioRing::new(100, 2),
                eos: false,
                generation: 0,
            }),
            changed: Condvar::new(),
        };
        {
            let mut shared = handle.lock();
            shared.generation += 1;
            shared.ring.clear();
        }
        assert_eq!(handle.lock().generation, 1);
        assert!(handle.lock().ring.is_empty());
    }

    #[test]
    fn last_line_ignores_blank_trailing_lines() {
        assert_eq!(last_line("a\n\nb\n\n"), "b");
    }
}
