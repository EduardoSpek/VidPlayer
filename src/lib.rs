//! VidPlayer — player de vídeos leve para Windows.
//!
//! A biblioteca expõe o motor de reprodução e as preferências. O binário
//! (`main.rs`) adiciona a interface egui e o modo de diagnóstico headless.

pub mod engine;
pub mod icon;
pub mod playlist;
pub mod settings;

pub const APP_NAME: &str = "VidPlayer";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Tamanho padrão da janela em pontos lógicos (primeira execução e Ctrl+0).
pub const DEFAULT_WINDOW_SIZE: [f32; 2] = [1100.0, 620.0];
pub const AUTHOR: &str = "Eduardo Spek";
pub const INSTAGRAM_HANDLE: &str = "@eduardospek";
pub const INSTAGRAM_URL: &str = "https://www.instagram.com/eduardospek";
