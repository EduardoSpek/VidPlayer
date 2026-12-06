//! Relógio mestre da reprodução.
//!
//! Quando existe áudio, o relógio é o dispositivo WASAPI: o tempo de mídia
//! avança conforme os quadros de áudio são consumidos. Isso elimina drift de
//! longo prazo entre áudio e vídeo. Sem áudio, usa-se o relógio monotônico.

use std::time::Instant;

pub struct Clock {
    audio_rate: Option<u32>,
    base_media: f64,
    base_frames: u64,
    base_instant: Instant,
    running: bool,
    paused_at: f64,
}

impl Clock {
    pub fn new(audio_rate: Option<u32>) -> Self {
        Self {
            audio_rate: audio_rate.filter(|rate| *rate > 0),
            base_media: 0.0,
            base_frames: 0,
            base_instant: Instant::now(),
            running: false,
            paused_at: 0.0,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn start(&mut self, media: f64, frames: u64) {
        self.base_media = media.max(0.0);
        self.base_frames = frames;
        self.base_instant = Instant::now();
        self.paused_at = self.base_media;
        self.running = true;
    }

    pub fn pause(&mut self, frames: u64) {
        if self.running {
            self.paused_at = self.now(frames);
            self.running = false;
        }
    }

    pub fn resume(&mut self, frames: u64) {
        if !self.running {
            self.base_media = self.paused_at;
            self.base_frames = frames;
            self.base_instant = Instant::now();
            self.running = true;
        }
    }

    pub fn seek(&mut self, media: f64, frames: u64) {
        let media = media.max(0.0);
        self.base_media = media;
        self.base_frames = frames;
        self.base_instant = Instant::now();
        self.paused_at = media;
    }

    pub fn now(&self, frames: u64) -> f64 {
        if !self.running {
            return self.paused_at.max(0.0);
        }
        match self.audio_rate {
            Some(rate) => media_at(
                self.base_media,
                self.base_frames,
                frames,
                rate,
                self.base_instant.elapsed().as_secs_f64(),
            ),
            None => (self.base_media + self.base_instant.elapsed().as_secs_f64()).max(0.0),
        }
    }
}

fn media_at(base_media: f64, base_frames: u64, frames: u64, rate: u32, _elapsed: f64) -> f64 {
    let delta = frames.saturating_sub(base_frames) as f64 / rate as f64;
    (base_media + delta).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_clock_advances_by_consumed_frames() {
        let mut clock = Clock::new(Some(48_000));
        clock.start(10.0, 1_000);
        assert!((clock.now(1_000) - 10.0).abs() < 1e-9);
        assert!((clock.now(49_000) - 11.0).abs() < 1e-9);
        // Quadros não podem retroceder o tempo.
        assert!((clock.now(1_000) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn pause_and_resume_keep_position_without_jump() {
        let mut clock = Clock::new(Some(1_000));
        clock.start(0.0, 0);
        clock.pause(2_500);
        let paused = clock.now(99_999);
        assert!((paused - 2.5).abs() < 1e-9);

        // O dispositivo pode drenar alguns quadros durante a pausa.
        clock.resume(2_700);
        assert!((clock.now(2_700) - paused).abs() < 1e-9);
        assert!((clock.now(3_700) - (paused + 1.0)).abs() < 1e-9);
    }

    #[test]
    fn seek_resets_the_reference() {
        let mut clock = Clock::new(Some(1_000));
        clock.start(0.0, 0);
        clock.seek(30.0, 5_000);
        assert!((clock.now(5_000) - 30.0).abs() < 1e-9);
        assert!((clock.now(6_000) - 31.0).abs() < 1e-9);
    }

    #[test]
    fn silent_clock_stays_frozen() {
        let mut clock = Clock::new(None);
        clock.start(4.0, 0);
        clock.pause(0);
        let frozen = clock.now(123_456);
        assert!((4.0..4.1).contains(&frozen));
    }
}
