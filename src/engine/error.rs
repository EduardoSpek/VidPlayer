//! Tipos de erro do motor de reprodução.
//!
//! O motor é deliberadamente independente da interface: qualquer falha de
//! ferramenta externa, container ou decodificação chega à UI como texto claro.

use std::fmt;

#[derive(Debug)]
pub enum PlayerError {
    /// `ffmpeg`/`ffprobe` não foram encontrados.
    MissingTool(&'static str),
    Io(std::io::Error),
    Probe(String),
    Decode(String),
    Audio(String),
    /// O arquivo não possui faixa de vídeo.
    NoVideo,
}

impl fmt::Display for PlayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayerError::MissingTool(tool) => write!(
                f,
                "{tool} não foi encontrado. Instale o FFmpeg e deixe ffmpeg.exe/ffprobe.exe \
                 no PATH ou ao lado do VidPlayer."
            ),
            PlayerError::Io(err) => write!(f, "falha de entrada/saída: {err}"),
            PlayerError::Probe(msg) => write!(f, "não foi possível ler o arquivo: {msg}"),
            PlayerError::Decode(msg) => write!(f, "falha ao decodificar: {msg}"),
            PlayerError::Audio(msg) => write!(f, "falha no áudio: {msg}"),
            PlayerError::NoVideo => write!(f, "este arquivo não possui faixa de vídeo"),
        }
    }
}

impl std::error::Error for PlayerError {}

impl From<std::io::Error> for PlayerError {
    fn from(value: std::io::Error) -> Self {
        PlayerError::Io(value)
    }
}
