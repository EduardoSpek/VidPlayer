//! Sessão de reprodução: orquestra decodificadores, relógio e fila de quadros.
//!
//! Regras principais:
//! - o áudio (quando existe) é o relógio mestre;
//! - o vídeo só aparece quando o PTS já chegou;
//! - a fila é limitada e quadros atrasados são descartados;
//! - qualquer falha de áudio degrada para vídeo silencioso em vez de travar.

use std::collections::VecDeque;
use std::path::Path;

use super::audio::{AudioEngine, PREBUFFER_SECONDS};
use super::clock::Clock;
use super::error::PlayerError;
use super::probe::{probe, MediaInfo};
use super::sync::FrameSelector;
use super::video::{VideoDecoder, VideoEvent, VideoFrame};

/// Atraso máximo tolerado antes de um quadro ser considerado perdido.
const LATE_LIMIT: f64 = 0.120;
/// Teto de quadros mantidos na sessão (além da fila interna do decodificador).
const MAX_QUEUED_FRAMES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Buffering,
    Playing,
    Paused,
    Ended,
    Error,
}

#[derive(Clone, Debug)]
pub struct OpenOptions {
    /// Altura máxima de decodificação (0 = nativa).
    pub max_height: u32,
    pub hardware: bool,
    pub volume: f32,
    pub muted: bool,
    pub autoplay: bool,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            max_height: 1080,
            hardware: true,
            volume: 1.0,
            muted: false,
            autoplay: true,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub decoded: u64,
    pub dropped: u64,
    pub underruns: u64,
    pub queue: usize,
    pub buffered: f64,
    pub drift: f64,
    pub audio: bool,
}

pub struct PlayerSession {
    pub info: MediaInfo,
    pub state: PlaybackState,
    pub error: Option<String>,
    pub audio_error: Option<String>,
    pub video_warning: Option<String>,
    pub volume: f32,
    pub muted: bool,
    pub stats: Stats,
    pub stalled: bool,
    pub current: Option<VideoFrame>,
    /// Incrementa a cada quadro novo; a UI usa para evitar reenviar textura.
    pub frame_seq: u64,

    opts: OpenOptions,
    video: Option<VideoDecoder>,
    audio: Option<AudioEngine>,
    clock: Clock,
    queue: VecDeque<VideoFrame>,
    selector: FrameSelector,
    pending_resume: bool,
    target: f64,
    video_ended: bool,
    queue_dropped: u64,
    /// Reinicia do início ao chegar ao fim da mídia.
    looping: bool,
}

impl PlayerSession {
    pub fn open(path: &Path, opts: OpenOptions) -> Result<Self, PlayerError> {
        let info = probe(path)?;
        let mut session = Self {
            info,
            state: PlaybackState::Buffering,
            error: None,
            audio_error: None,
            video_warning: None,
            volume: opts.volume.clamp(0.0, 1.0),
            muted: opts.muted,
            stats: Stats::default(),
            stalled: false,
            current: None,
            frame_seq: 0,
            opts,
            video: None,
            audio: None,
            clock: Clock::new(None),
            queue: VecDeque::new(),
            selector: FrameSelector::new(),
            pending_resume: false,
            target: 0.0,
            video_ended: false,
            queue_dropped: 0,
            looping: false,
        };
        session.start_at(0.0, session.opts.autoplay)?;
        Ok(session)
    }

    pub fn duration(&self) -> f64 {
        self.info.duration
    }

    pub fn current_time(&self) -> f64 {
        let time = self.clock.now(self.frames());
        if self.info.duration > 0.0 {
            time.clamp(0.0, self.info.duration)
        } else {
            time.max(0.0)
        }
    }

    pub fn is_playing(&self) -> bool {
        self.state == PlaybackState::Playing
    }

    pub fn gain(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            self.volume
        }
    }

    pub fn play(&mut self) {
        match self.state {
            PlaybackState::Playing | PlaybackState::Buffering => {
                self.pending_resume = true;
            }
            PlaybackState::Paused => {
                let frames = self.frames();
                if let Some(audio) = &self.audio {
                    audio.play();
                }
                self.clock.resume(frames);
                self.state = PlaybackState::Playing;
            }
            PlaybackState::Ended | PlaybackState::Error => {
                if let Err(err) = self.start_at(0.0, true) {
                    self.fail(err.to_string());
                }
            }
        }
    }

    pub fn pause(&mut self) {
        match self.state {
            PlaybackState::Playing | PlaybackState::Buffering => {
                self.clock.pause(self.frames());
                if let Some(audio) = &self.audio {
                    audio.pause();
                }
                self.state = PlaybackState::Paused;
                self.pending_resume = false;
            }
            _ => {}
        }
    }

    pub fn toggle(&mut self) {
        if self.state == PlaybackState::Playing {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn seek(&mut self, time: f64) {
        let was_playing = self.state == PlaybackState::Playing
            || (self.state == PlaybackState::Buffering && self.pending_resume);
        let time = time.clamp(0.0, self.info.duration.max(0.0));
        if let Err(err) = self.start_at(time, was_playing) {
            self.fail(err.to_string());
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(audio) = &self.audio {
            audio.set_gain(self.gain());
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if let Some(audio) = &self.audio {
            audio.set_gain(self.gain());
        }
    }

    /// Ao chegar ao fim, recomeça do início em vez de encerrar.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    pub fn reload(&mut self, max_height: u32, hardware: bool) {
        let time = self.current_time();
        let playing = self.state == PlaybackState::Playing;
        self.opts.max_height = max_height;
        self.opts.hardware = hardware;
        if let Err(err) = self.start_at(time, playing) {
            self.fail(err.to_string());
        }
    }

    /// Avança o estado da sessão. Deve ser chamado a cada quadro da UI.
    pub fn poll(&mut self) {
        self.drain_video();

        // Um erro de áudio que impediu o início não pode prender o player em
        // "carregando": descarta a saída de áudio e segue com o vídeo mudo.
        if self.state == PlaybackState::Buffering {
            let failed = self
                .audio
                .as_ref()
                .map(|audio| audio.error().is_some() && audio.buffered_seconds() < 0.02)
                .unwrap_or(false);
            if failed {
                self.audio_error = self.audio.as_ref().and_then(|audio| audio.error());
                self.audio = None;
                self.clock = Clock::new(None);
                self.clock.seek(self.target, 0);
            }
        }

        self.update_stats();

        match self.state {
            PlaybackState::Buffering => self.try_start(),
            PlaybackState::Playing => self.update_playing(),
            PlaybackState::Paused => self.update_paused(),
            PlaybackState::Ended | PlaybackState::Error => {}
        }

        self.update_stats();
    }

    fn frames(&self) -> u64 {
        self.audio
            .as_ref()
            .map(|audio| audio.frames_consumed())
            .unwrap_or(0)
    }

    pub fn audio_frames(&self) -> u64 {
        self.frames()
    }

    pub fn audio_rate(&self) -> Option<u32> {
        self.audio.as_ref().map(|audio| audio.sample_rate)
    }

    fn start_at(&mut self, time: f64, autoplay: bool) -> Result<(), PlayerError> {
        self.video = None;
        self.audio = None;
        self.queue.clear();
        self.current = None;
        self.selector = FrameSelector::new();
        self.error = None;
        self.audio_error = None;
        self.video_warning = None;
        self.video_ended = false;
        self.queue_dropped = 0;
        self.stalled = false;
        self.target = time;
        self.pending_resume = autoplay;
        self.clock = Clock::new(None);
        self.clock.seek(time, 0);

        if self.info.has_video() {
            let (width, height) = self.info.decode_size(self.opts.max_height);
            self.video = Some(VideoDecoder::spawn(
                &self.info.path,
                time,
                width,
                height,
                self.info.fps,
                self.opts.hardware,
            )?);
        }

        if self.info.audio.is_some() {
            match AudioEngine::spawn(&self.info, time, self.gain()) {
                Ok(engine) => {
                    self.clock = Clock::new(Some(engine.sample_rate));
                    self.clock.seek(time, engine.frames_consumed());
                    self.audio = Some(engine);
                }
                Err(err) => {
                    self.audio_error = Some(err.to_string());
                }
            }
        }

        self.state = PlaybackState::Buffering;
        Ok(())
    }

    fn drain_video(&mut self) {
        // Só puxa o que cabe na fila da sessão. O canal do decodificador
        // (capacidade 4) impõe backpressure ao FFmpeg; drenar tudo de uma vez
        // faria o processo decodificar o arquivo inteiro na memória.
        loop {
            if self.queue.len() >= MAX_QUEUED_FRAMES {
                break;
            }
            let Some(event) = self.video.as_ref().and_then(|video| video.try_recv()) else {
                break;
            };
            match event {
                VideoEvent::Frame(frame) => {
                    self.stats.decoded += 1;
                    self.queue.push_back(frame);
                }
                VideoEvent::Ended => self.video_ended = true,
                VideoEvent::Error(message) => {
                    if self.stats.decoded == 0 {
                        self.fail(message);
                    } else {
                        self.video_ended = true;
                        self.video_warning = Some(message);
                    }
                }
            }
        }
    }

    fn try_start(&mut self) {
        let video_ready = self.video.is_none() || !self.queue.is_empty() || self.video_ended;
        let audio_ready = if !self.pending_resume {
            true
        } else {
            match &self.audio {
                Some(audio) => {
                    audio.buffered_seconds() >= PREBUFFER_SECONDS
                        || audio.is_eos()
                        || audio.error().is_some()
                }
                None => true,
            }
        };

        if !video_ready || !audio_ready {
            return;
        }

        if self.pending_resume {
            let frames = self.frames();
            if let Some(audio) = &self.audio {
                audio.play();
            }
            self.clock.start(self.target, frames);
            self.state = PlaybackState::Playing;
        } else {
            self.clock.seek(
                self.target,
                self.audio
                    .as_ref()
                    .map(|a| a.frames_consumed())
                    .unwrap_or(0),
            );
            self.state = PlaybackState::Paused;
        }
        self.pending_resume = false;
    }

    fn update_playing(&mut self) {
        let frames = self.frames();
        let now = self.clock.now(frames);
        let tolerance = FrameSelector::early_tolerance(self.info.fps);
        if let Some(frame) = self
            .selector
            .select(&mut self.queue, now, LATE_LIMIT, tolerance)
        {
            self.current = Some(frame);
            self.frame_seq = self.frame_seq.wrapping_add(1);
        }
        self.stats.dropped = self.selector.dropped + self.queue_dropped;

        if let Some(frame) = &self.current {
            self.stats.drift = frame.pts - now;
        }

        let duration = self.info.duration;
        let video_done = self.video.is_none() || self.video_ended;
        let audio_done = self
            .audio
            .as_ref()
            .map(|audio| audio.is_eos())
            .unwrap_or(true);
        let time_done = duration <= 0.0 || now >= duration - 0.030;

        if time_done && video_done && (audio_done || self.queue.is_empty()) {
            self.finish();
        }
    }

    fn update_paused(&mut self) {
        let frames = self.frames();
        let now = self.clock.now(frames);
        // Em pausa não há "atrasado": o objetivo é mostrar o quadro exato.
        if let Some(frame) = self
            .selector
            .select(&mut self.queue, now, f64::INFINITY, 0.0)
        {
            self.current = Some(frame);
            self.frame_seq = self.frame_seq.wrapping_add(1);
        }
        self.stats.dropped = self.selector.dropped + self.queue_dropped;
    }

    fn finish(&mut self) {
        if self.looping {
            // Recomeça ainda neste poll: o estado nunca fica em "encerrado".
            if let Err(err) = self.start_at(0.0, true) {
                self.fail(err.to_string());
            }
            return;
        }
        let frames = self.frames();
        self.clock.pause(frames);
        if let Some(audio) = &self.audio {
            audio.pause();
        }
        self.state = PlaybackState::Ended;
        self.stalled = false;
    }

    fn fail(&mut self, message: String) {
        self.error = Some(message);
        self.state = PlaybackState::Error;
        self.video = None;
        self.audio = None;
        self.stalled = false;
    }

    fn update_stats(&mut self) {
        self.stats.queue = self.queue.len();
        self.stats.audio = self.audio.is_some();
        self.stats.buffered = self
            .audio
            .as_ref()
            .map(|audio| audio.buffered_seconds())
            .unwrap_or(0.0);
        self.stats.underruns = self
            .audio
            .as_ref()
            .map(|audio| audio.underruns())
            .unwrap_or(0);
        self.stalled = self.state == PlaybackState::Playing
            && self
                .audio
                .as_ref()
                .map(|audio| audio.buffered_seconds() < 0.02 && !audio.is_eos())
                .unwrap_or(false);
    }
}
