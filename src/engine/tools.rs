//! Localização e execução silenciosa do FFmpeg.
//!
//! O VidPlayer não redistribui o FFmpeg: ele usa o executável já instalado no
//! Windows. A ordem de procura é: variável de ambiente, pasta do executável,
//! instalação comum em `C:\ffmpeg\bin` e, por fim, o `PATH`.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use super::error::PlayerError;

/// Janela de console oculta: o player é um app gráfico e não deve piscar um
/// terminal a cada abertura de vídeo.
pub fn hidden_command(program: &std::path::Path) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
}

static FFMPEG: OnceLock<Option<PathBuf>> = OnceLock::new();
static FFPROBE: OnceLock<Option<PathBuf>> = OnceLock::new();

pub fn ffmpeg() -> Result<PathBuf, PlayerError> {
    FFMPEG
        .get_or_init(|| locate("ffmpeg", "VIDPLAYER_FFMPEG"))
        .clone()
        .ok_or(PlayerError::MissingTool("ffmpeg"))
}

pub fn ffprobe() -> Result<PathBuf, PlayerError> {
    FFPROBE
        .get_or_init(|| locate("ffprobe", "VIDPLAYER_FFPROBE"))
        .clone()
        .ok_or(PlayerError::MissingTool("ffprobe"))
}

fn locate(name: &str, env_var: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(env_var) {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(format!("{name}.exe"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let common = PathBuf::from(format!(r"C:\ffmpeg\bin\{name}.exe"));
    if common.is_file() {
        return Some(common);
    }

    let bare = PathBuf::from(name);
    if runs(&bare) {
        return Some(bare);
    }

    None
}

fn runs(program: &std::path::Path) -> bool {
    hidden_command(program)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}
