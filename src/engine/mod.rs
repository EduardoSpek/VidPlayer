//! Motor de reprodução do VidPlayer.
//!
//! A UI consome apenas [`PlayerSession`]; todo o resto (FFmpeg, WASAPI,
//! relógio, filas) fica encapsulado aqui e é testável sem interface gráfica.

pub mod audio;
pub mod clock;
pub mod error;
pub mod probe;
pub mod ring;
pub mod session;
pub mod sync;
pub mod tools;
pub mod video;

pub use error::PlayerError;
pub use probe::{probe, AudioInfo, MediaInfo};
pub use session::{OpenOptions, PlaybackState, PlayerSession, Stats};
pub use video::VideoFrame;
